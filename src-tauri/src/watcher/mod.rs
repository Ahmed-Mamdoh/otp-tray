//! IMAP watcher: one task per account, watching INBOX and the junk folder
//! with IDLE (or polling), delivering the raw bytes of each new message.
//!
//! Rules enforced here: only messages that arrive after the watcher starts
//! (uid above the baseline taken at first SELECT) and whose INTERNALDATE is
//! at most ten minutes old are delivered; bodies are fetched with
//! `BODY.PEEK[]` so nothing is marked read; logs carry only the account id,
//! folder, uids and status, never bodies, codes or passwords.

mod helpers;
mod session;

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::settings::AccountConfig;

use helpers::slept_between_ticks;
pub use helpers::{backoff, connect_error_message, pick_junk_folder, select_new};
pub use session::{ImapConnector, test_login};

/// How long one IDLE lasts before it is ended and a NOOP heartbeat is sent.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Poll interval for INBOX on servers that are polled (no IDLE, or Gmail,
/// whose IDLE push lags 10-60 s while any command sees new mail in a few
/// seconds). One small UID FETCH per tick.
pub const INBOX_POLL: Duration = Duration::from_secs(2);
/// Poll interval for the junk folder on polled servers.
pub const JUNK_POLL: Duration = Duration::from_secs(4);
/// A connection that stayed in Watching this long resets the backoff.
pub const STABLE_AFTER: Duration = Duration::from_secs(60);
/// How often the wake detector compares the wall and monotonic clocks.
pub const RESUME_TICK: Duration = Duration::from_secs(15);
/// A clock gap above this between two ticks means the PC was asleep.
pub const RESUME_JUMP: Duration = Duration::from_secs(30);

/// Wall clock source; tests inject a fake one to simulate sleep/resume.
type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderKind {
    Inbox,
    Junk,
}

impl FolderKind {
    fn index(self) -> usize {
        match self {
            FolderKind::Inbox => 0,
            FolderKind::Junk => 1,
        }
    }

    fn poll_interval(self) -> Duration {
        match self {
            FolderKind::Inbox => INBOX_POLL,
            FolderKind::Junk => JUNK_POLL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnStatus {
    Connecting,
    Watching,
    Retrying {
        in_secs: u64,
    },
    AuthFailed,
    /// Reserved for the app layer (e.g. no network); the watcher itself
    /// reports `Retrying` while it cannot reach the server.
    Offline,
}

impl ConnStatus {
    /// Severity used to report the worse of an account's two folders:
    /// AuthFailed > Offline > Retrying > Connecting > Watching.
    fn severity(&self) -> u8 {
        match self {
            ConnStatus::Watching => 0,
            ConnStatus::Connecting => 1,
            ConnStatus::Retrying { .. } => 2,
            ConnStatus::Offline => 3,
            ConnStatus::AuthFailed => 4,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum WatchEvent {
    Status {
        account_id: String,
        status: ConnStatus,
    },
    NewMessage {
        account_id: String,
        folder: FolderKind,
        raw: Vec<u8>,
    },
}

/// Debug never prints message bytes, so events are safe to log.
impl fmt::Debug for WatchEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WatchEvent::Status { account_id, status } => f
                .debug_struct("Status")
                .field("account_id", account_id)
                .field("status", status)
                .finish(),
            WatchEvent::NewMessage {
                account_id,
                folder,
                raw,
            } => f
                .debug_struct("NewMessage")
                .field("account_id", account_id)
                .field("folder", folder)
                .field("raw_len", &raw.len())
                .finish(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleOutcome {
    NewData,
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImapErr {
    /// Login rejected (wrong email or app password).
    Auth,
    /// TCP/TLS failure, timeout or dropped connection.
    Network(String),
    /// The server refused a command (e.g. IMAP disabled, folder missing).
    Protocol(String),
}

impl fmt::Display for ImapErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImapErr::Auth => f.write_str("authentication failed"),
            ImapErr::Network(m) => write!(f, "network: {m}"),
            ImapErr::Protocol(m) => write!(f, "protocol: {m}"),
        }
    }
}

impl std::error::Error for ImapErr {}

/// One logged-in IMAP connection.
#[async_trait]
pub trait MailSession: Send {
    /// Selects `folder` and returns `UIDNEXT - 1`.
    async fn select(&mut self, folder: &str) -> Result<u32, ImapErr>;
    /// Runs one IDLE of at most `timeout`.
    async fn idle_wait(&mut self, timeout: Duration) -> Result<IdleOutcome, ImapErr>;
    /// `UID FETCH <uid+1>:* (UID INTERNALDATE BODY.PEEK[])` as
    /// `(uid, internaldate unix secs, raw message)`. May include uids <= `uid`.
    async fn fetch_since(&mut self, uid: u32) -> Result<Vec<(u32, i64, Vec<u8>)>, ImapErr>;
    /// LIST "" "*" as `(name, attributes)`.
    async fn list(&mut self) -> Result<Vec<(String, Vec<String>)>, ImapErr>;
    async fn noop(&mut self) -> Result<(), ImapErr>;
    /// Whether the server advertised IDLE; without it the watcher polls.
    fn has_idle(&self) -> bool {
        true
    }
}

/// Opens and logs in a new session. The real one is [`ImapConnector`].
#[async_trait]
pub trait Connector: Send + Sync + 'static {
    async fn connect(&self) -> Result<Box<dyn MailSession>, ImapErr>;
}

/// Starts watching one account. Cancel the returned token to stop it.
/// Works both inside a Tokio runtime and from plain (non-async) Tauri code.
pub fn spawn_account(
    cfg: AccountConfig,
    password: String,
    tx: mpsc::Sender<WatchEvent>,
) -> CancellationToken {
    let account_id = cfg.id.clone();
    let connector = ImapConnector::new(&cfg, password);
    let cancel = CancellationToken::new();
    let fut = run_account(
        account_id,
        Arc::new(connector),
        tx,
        cancel.clone(),
        Arc::new(SystemTime::now),
    );
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(fut);
        }
        Err(_) => {
            tauri::async_runtime::spawn(fut);
        }
    }
    cancel
}

/// Same as [`spawn_account`] but with any [`Connector`]; must be called
/// inside a Tokio runtime.
pub fn spawn_with_connector<C: Connector>(
    account_id: String,
    connector: Arc<C>,
    tx: mpsc::Sender<WatchEvent>,
) -> CancellationToken {
    spawn_with_clock(account_id, connector, tx, Arc::new(SystemTime::now))
}

fn spawn_with_clock<C: Connector>(
    account_id: String,
    connector: Arc<C>,
    tx: mpsc::Sender<WatchEvent>,
    wall: WallClock,
) -> CancellationToken {
    let cancel = CancellationToken::new();
    tokio::spawn(run_account(account_id, connector, tx, cancel.clone(), wall));
    cancel
}

const INBOX: &str = "INBOX";

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Reports the worse of an account's folder states, emitting only changes.
struct StatusHub {
    account_id: String,
    tx: mpsc::Sender<WatchEvent>,
    state: AsyncMutex<HubState>,
}

#[derive(Default)]
struct HubState {
    folders: [Option<ConnStatus>; 2],
    last: Option<ConnStatus>,
}

impl StatusHub {
    async fn set(&self, kind: FolderKind, status: ConnStatus) {
        // Held across the send so status events leave in decision order.
        let mut st = self.state.lock().await;
        st.folders[kind.index()] = Some(status);
        let worst = st
            .folders
            .iter()
            .flatten()
            .max_by_key(|s| s.severity())
            .cloned();
        if worst == st.last {
            return;
        }
        st.last = worst.clone();
        if let Some(status) = worst {
            tracing::info!(account = %self.account_id, ?status, "account status");
            let _ = self
                .tx
                .send(WatchEvent::Status {
                    account_id: self.account_id.clone(),
                    status,
                })
                .await;
        }
    }
}

/// Why a watching session ended.
enum Stop {
    /// The event receiver was dropped; nothing left to do.
    ReceiverGone,
    /// The PC woke from sleep; the socket is presumed dead.
    Resumed,
    Failed(ImapErr),
}

impl From<ImapErr> for Stop {
    fn from(e: ImapErr) -> Self {
        Stop::Failed(e)
    }
}

struct Ctx<C> {
    account_id: String,
    connector: Arc<C>,
    hub: StatusHub,
    tx: mpsc::Sender<WatchEvent>,
    /// Child of the caller's token; also cancelled on an auth failure so
    /// the sibling folder loop stops too.
    stop: CancellationToken,
    /// Bumped by the wake detector each time the PC resumes from sleep.
    resumed: watch::Sender<u64>,
}

impl<C: Connector> Ctx<C> {
    async fn retry_wait(&self, kind: FolderKind, attempt: &mut u32) {
        let delay = backoff(*attempt);
        *attempt = attempt.saturating_add(1);
        let in_secs = delay.as_secs();
        self.hub.set(kind, ConnStatus::Retrying { in_secs }).await;
        tokio::time::sleep(delay).await;
    }

    async fn auth_failed(&self, kind: FolderKind, folder: &str) {
        tracing::warn!(
            account = %self.account_id,
            folder,
            "login rejected; account stopped until settings change"
        );
        self.hub.set(kind, ConnStatus::AuthFailed).await;
        self.stop.cancel();
    }

    /// Fetches everything above the baseline, delivers the fresh messages
    /// in uid order and advances the baseline to the highest uid seen.
    async fn fetch_new(
        &self,
        kind: FolderKind,
        folder: &str,
        session: &mut dyn MailSession,
        baseline: &mut u32,
    ) -> Result<(), Stop> {
        let base = *baseline;
        let mut msgs = session.fetch_since(base).await?;
        msgs.retain(|(uid, _, _)| *uid > base);
        msgs.sort_by_key(|(uid, _, _)| *uid);
        let meta: Vec<(u32, i64)> = msgs.iter().map(|(uid, date, _)| (*uid, *date)).collect();
        let fresh = select_new(&meta, base, unix_now());
        if let Some((max, _)) = meta.last() {
            *baseline = *max;
        }
        for (uid, _, raw) in msgs {
            if !fresh.contains(&uid) {
                tracing::debug!(account = %self.account_id, folder, uid, "skipped: older than 10 min");
                continue;
            }
            if raw.is_empty() {
                tracing::warn!(account = %self.account_id, folder, uid, "skipped: server returned no body");
                continue;
            }
            tracing::info!(account = %self.account_id, folder, uid, "new message");
            self.tx
                .send(WatchEvent::NewMessage {
                    account_id: self.account_id.clone(),
                    folder: kind,
                    raw,
                })
                .await
                .map_err(|_| Stop::ReceiverGone)?;
        }
        Ok(())
    }
}

async fn run_account<C: Connector>(
    account_id: String,
    connector: Arc<C>,
    tx: mpsc::Sender<WatchEvent>,
    cancel: CancellationToken,
    wall: WallClock,
) {
    let ctx = Ctx {
        hub: StatusHub {
            account_id: account_id.clone(),
            tx: tx.clone(),
            state: AsyncMutex::new(HubState::default()),
        },
        account_id,
        connector,
        tx,
        stop: cancel.child_token(),
        resumed: watch::Sender::new(0),
    };
    tokio::select! {
        _ = ctx.stop.cancelled() => {}
        _ = account_loop(&ctx) => {}
        _ = wake_detector(&ctx, wall) => {}
    }
    tracing::info!(account = %ctx.account_id, "watcher stopped");
}

/// Every [`RESUME_TICK`], compares how far the wall clock and the monotonic
/// clock moved. A gap over [`RESUME_JUMP`] means the PC slept: the IDLE
/// sockets are almost certainly dead, so the folder loops are told to drop
/// them and reconnect now instead of waiting up to [`IDLE_TIMEOUT`].
/// Never returns.
async fn wake_detector<C>(ctx: &Ctx<C>, wall: WallClock) {
    let mut last_mono = Instant::now();
    let mut last_wall = wall();
    loop {
        tokio::time::sleep(RESUME_TICK).await;
        let (now_mono, now_wall) = (Instant::now(), wall());
        let mono = now_mono.duration_since(last_mono);
        // A wall clock set backwards is not a sleep.
        let wall_moved = now_wall.duration_since(last_wall).unwrap_or_default();
        if slept_between_ticks(mono, wall_moved, RESUME_TICK, RESUME_JUMP) {
            tracing::info!(account = %ctx.account_id, "wake from sleep detected; reconnecting");
            ctx.resumed.send_modify(|n| *n = n.wrapping_add(1));
        }
        (last_mono, last_wall) = (now_mono, now_wall);
    }
}

/// The first login doubles as folder discovery; that session then serves
/// INBOX while the junk folder gets its own connection.
async fn account_loop<C: Connector>(ctx: &Ctx<C>) {
    let mut attempt = 0;
    ctx.hub.set(FolderKind::Inbox, ConnStatus::Connecting).await;
    let (session, junk) = loop {
        let res = match ctx.connector.connect().await {
            Ok(mut s) => s.list().await.map(|l| (s, pick_junk_folder(&l))),
            Err(e) => Err(e),
        };
        match res {
            Ok(found) => break found,
            Err(ImapErr::Auth) => return ctx.auth_failed(FolderKind::Inbox, INBOX).await,
            Err(e) => {
                tracing::warn!(account = %ctx.account_id, folder = INBOX, error = %e, "connect failed");
                ctx.retry_wait(FolderKind::Inbox, &mut attempt).await;
                ctx.hub.set(FolderKind::Inbox, ConnStatus::Connecting).await;
            }
        }
    };
    let inbox = run_folder(
        ctx,
        FolderKind::Inbox,
        INBOX.to_string(),
        Some(session),
        attempt,
    );
    match junk {
        Some(name) => {
            tracing::info!(account = %ctx.account_id, folder = %name, "junk folder found");
            ctx.hub.set(FolderKind::Junk, ConnStatus::Connecting).await;
            let junk = run_folder(ctx, FolderKind::Junk, name, None, 0);
            tokio::join!(inbox, junk);
        }
        None => {
            tracing::info!(account = %ctx.account_id, "no junk folder found; watching INBOX only");
            inbox.await;
        }
    }
}

/// Keeps one folder watched: connect, watch until the session fails, back
/// off, reconnect. Returns only on auth failure or when the receiver is gone.
async fn run_folder<C: Connector>(
    ctx: &Ctx<C>,
    kind: FolderKind,
    folder: String,
    mut session: Option<Box<dyn MailSession>>,
    mut attempt: u32,
) {
    // Taken at the first SELECT and kept across reconnects, so mail that
    // arrives while disconnected is still picked up (subject to the age cap).
    let mut baseline: Option<u32> = None;
    loop {
        let mut s = match session.take() {
            Some(s) => s,
            None => {
                ctx.hub.set(kind, ConnStatus::Connecting).await;
                match ctx.connector.connect().await {
                    Ok(s) => s,
                    Err(ImapErr::Auth) => return ctx.auth_failed(kind, &folder).await,
                    Err(e) => {
                        tracing::warn!(account = %ctx.account_id, folder = %folder, error = %e, "connect failed");
                        ctx.retry_wait(kind, &mut attempt).await;
                        continue;
                    }
                }
            }
        };
        let mut watching_since: Option<Instant> = None;
        let outcome = watch(
            ctx,
            kind,
            &folder,
            &mut *s,
            &mut baseline,
            &mut watching_since,
        )
        .await;
        drop(s);
        let err = match outcome {
            Err(Stop::Failed(e)) => e,
            Err(Stop::ReceiverGone) => return,
            Err(Stop::Resumed) => {
                // Reconnect at once; if the network is not back yet, the
                // backoff starts over from its shortest delay.
                attempt = 0;
                continue;
            }
            Ok(never) => match never {},
        };
        if err == ImapErr::Auth {
            return ctx.auth_failed(kind, &folder).await;
        }
        if watching_since.is_some_and(|t| t.elapsed() >= STABLE_AFTER) {
            attempt = 0;
        }
        tracing::warn!(account = %ctx.account_id, folder = %folder, error = %err, "connection lost");
        ctx.retry_wait(kind, &mut attempt).await;
    }
}

/// Selects the folder and watches it until the session fails.
async fn watch<C: Connector>(
    ctx: &Ctx<C>,
    kind: FolderKind,
    folder: &str,
    s: &mut dyn MailSession,
    baseline: &mut Option<u32>,
    watching_since: &mut Option<Instant>,
) -> Result<std::convert::Infallible, Stop> {
    // Subscribing marks the current value seen: only wakes from now on count.
    let mut woke = ctx.resumed.subscribe();
    let top = s.select(folder).await?;
    let reconnect = baseline.is_some();
    let mut base = match *baseline {
        // UIDNEXT never shrinks within one UIDVALIDITY; a smaller value
        // means the folder was reset, so start over from the new top.
        Some(b) if b <= top => b,
        _ => top,
    };
    *baseline = Some(base);
    tracing::info!(account = %ctx.account_id, folder, baseline = base, "folder selected");
    if reconnect {
        // Catch up on mail that arrived while disconnected.
        ctx.fetch_new(kind, folder, s, &mut base).await?;
        *baseline = Some(base);
    }
    ctx.hub.set(kind, ConnStatus::Watching).await;
    *watching_since = Some(Instant::now());
    loop {
        // Only the wait is interrupted by a wake, never `fetch_new`, so a
        // message is not lost between advancing the baseline and sending.
        // A wake during a fetch is still seen here on the next pass.
        tokio::select! {
            r = wait_for_mail(kind, s) => r?,
            Ok(()) = woke.changed() => return Err(Stop::Resumed),
        }
        // Also after a heartbeat: mail that lands between two IDLEs is
        // announced outside IDLE and would otherwise wait for the next one.
        ctx.fetch_new(kind, folder, s, &mut base).await?;
        *baseline = Some(base);
    }
}

/// Waits until there may be new mail: one IDLE (with a NOOP heartbeat when
/// it times out), or one poll interval on servers without IDLE.
async fn wait_for_mail(kind: FolderKind, s: &mut dyn MailSession) -> Result<(), ImapErr> {
    if s.has_idle() {
        match s.idle_wait(IDLE_TIMEOUT).await? {
            IdleOutcome::NewData => Ok(()),
            IdleOutcome::Timeout => s.noop().await,
        }
    } else {
        tokio::time::sleep(kind.poll_interval()).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    #[derive(Default)]
    struct FakeState {
        connect_plan: VecDeque<Result<(), ImapErr>>,
        folders: Vec<(String, Vec<String>)>,
        mail: HashMap<String, Vec<(u32, i64, Vec<u8>)>>,
        idle_plan: HashMap<String, VecDeque<Result<IdleOutcome, ImapErr>>>,
        noop_plan: VecDeque<Result<(), ImapErr>>,
        no_idle: bool,
        /// Folders whose next IDLE never returns (a socket that died silently).
        hang_idle_once: HashSet<String>,
    }

    /// A scripted IMAP server shared by every `FakeSession` it hands out.
    #[derive(Default)]
    struct FakeServer {
        state: Mutex<FakeState>,
        connects: AtomicUsize,
        wake: Mutex<HashMap<String, Arc<Notify>>>,
    }

    impl FakeServer {
        fn new(folders: &[(&str, &[&str])]) -> Arc<Self> {
            let server = FakeServer::default();
            server.state.lock().unwrap().folders = folders
                .iter()
                .map(|(n, a)| (n.to_string(), a.iter().map(|s| s.to_string()).collect()))
                .collect();
            Arc::new(server)
        }

        fn notify(&self, folder: &str) -> Arc<Notify> {
            self.wake
                .lock()
                .unwrap()
                .entry(folder.to_string())
                .or_default()
                .clone()
        }

        fn plan_connect(&self, plan: Vec<Result<(), ImapErr>>) {
            self.state.lock().unwrap().connect_plan = plan.into();
        }

        fn plan_idle(&self, folder: &str, plan: Vec<Result<IdleOutcome, ImapErr>>) {
            self.state
                .lock()
                .unwrap()
                .idle_plan
                .insert(folder.to_string(), plan.into());
        }

        fn hang_next_idle(&self, folder: &str) {
            self.state
                .lock()
                .unwrap()
                .hang_idle_once
                .insert(folder.to_string());
        }

        fn plan_noop(&self, plan: Vec<Result<(), ImapErr>>) {
            self.state.lock().unwrap().noop_plan = plan.into();
        }

        fn store(&self, folder: &str, uid: u32, date: i64, raw: &[u8]) {
            self.state
                .lock()
                .unwrap()
                .mail
                .entry(folder.to_string())
                .or_default()
                .push((uid, date, raw.to_vec()));
        }

        /// Stores a fresh message and wakes the folder's IDLE.
        fn deliver(&self, folder: &str, uid: u32, raw: &[u8]) {
            self.store(folder, uid, unix_now(), raw);
            self.notify(folder).notify_one();
        }

        /// Wakes the folder's IDLE without adding mail.
        fn poke(&self, folder: &str) {
            self.notify(folder).notify_one();
        }

        fn connects(&self) -> usize {
            self.connects.load(Ordering::SeqCst)
        }
    }

    struct FakeSession {
        server: Arc<FakeServer>,
        selected: Option<String>,
        has_idle: bool,
    }

    #[async_trait]
    impl MailSession for FakeSession {
        async fn select(&mut self, folder: &str) -> Result<u32, ImapErr> {
            let st = self.server.state.lock().unwrap();
            if !st.folders.iter().any(|(n, _)| n == folder) {
                return Err(ImapErr::Protocol(format!("no folder {folder}")));
            }
            self.selected = Some(folder.to_string());
            let top = st
                .mail
                .get(folder)
                .and_then(|m| m.iter().map(|(u, _, _)| *u).max())
                .unwrap_or(0);
            Ok(top)
        }

        async fn idle_wait(&mut self, timeout: Duration) -> Result<IdleOutcome, ImapErr> {
            let folder = self.selected.clone().expect("idle without select");
            let (hang, planned) = {
                let mut st = self.server.state.lock().unwrap();
                let hang = st.hang_idle_once.remove(&folder);
                (
                    hang,
                    st.idle_plan.get_mut(&folder).and_then(|p| p.pop_front()),
                )
            };
            if hang {
                return std::future::pending().await;
            }
            if let Some(step) = planned {
                return step;
            }
            let wake = self.server.notify(&folder);
            match tokio::time::timeout(timeout, wake.notified()).await {
                Ok(()) => Ok(IdleOutcome::NewData),
                Err(_) => Ok(IdleOutcome::Timeout),
            }
        }

        /// Deliberately returns every stored message (overlapping results),
        /// like a server answering `n:*` with the last message.
        async fn fetch_since(&mut self, _uid: u32) -> Result<Vec<(u32, i64, Vec<u8>)>, ImapErr> {
            let folder = self.selected.clone().expect("fetch without select");
            let st = self.server.state.lock().unwrap();
            Ok(st.mail.get(&folder).cloned().unwrap_or_default())
        }

        async fn list(&mut self) -> Result<Vec<(String, Vec<String>)>, ImapErr> {
            Ok(self.server.state.lock().unwrap().folders.clone())
        }

        async fn noop(&mut self) -> Result<(), ImapErr> {
            let step = self.server.state.lock().unwrap().noop_plan.pop_front();
            step.unwrap_or(Ok(()))
        }

        fn has_idle(&self) -> bool {
            self.has_idle
        }
    }

    struct FakeConnector(Arc<FakeServer>);

    #[async_trait]
    impl Connector for FakeConnector {
        async fn connect(&self) -> Result<Box<dyn MailSession>, ImapErr> {
            self.0.connects.fetch_add(1, Ordering::SeqCst);
            let (step, no_idle) = {
                let mut st = self.0.state.lock().unwrap();
                (st.connect_plan.pop_front(), st.no_idle)
            };
            step.unwrap_or(Ok(()))?;
            Ok(Box::new(FakeSession {
                server: self.0.clone(),
                selected: None,
                has_idle: !no_idle,
            }))
        }
    }

    const ACCT: &str = "acct-1";

    fn start(server: &Arc<FakeServer>) -> (mpsc::Receiver<WatchEvent>, CancellationToken) {
        let (tx, rx) = mpsc::channel(64);
        let cancel = spawn_with_connector(
            ACCT.to_string(),
            Arc::new(FakeConnector(server.clone())),
            tx,
        );
        (rx, cancel)
    }

    /// Wall clock that follows tokio's (paused) clock, plus manual jumps.
    struct FakeWall {
        base: SystemTime,
        start: Instant,
        jumped: Mutex<Duration>,
    }

    impl FakeWall {
        fn new() -> Arc<Self> {
            Arc::new(FakeWall {
                base: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
                start: Instant::now(),
                jumped: Mutex::new(Duration::ZERO),
            })
        }

        fn now(&self) -> SystemTime {
            self.base + self.start.elapsed() + *self.jumped.lock().unwrap()
        }

        /// The wall clock moves while the monotonic clock does not, as on
        /// Linux/macOS when the machine sleeps.
        fn jump(&self, by: Duration) {
            *self.jumped.lock().unwrap() += by;
        }
    }

    fn start_with_wall(
        server: &Arc<FakeServer>,
        wall: &Arc<FakeWall>,
    ) -> (mpsc::Receiver<WatchEvent>, CancellationToken) {
        let (tx, rx) = mpsc::channel(64);
        let wall = wall.clone();
        let cancel = spawn_with_clock(
            ACCT.to_string(),
            Arc::new(FakeConnector(server.clone())),
            tx,
            Arc::new(move || wall.now()),
        );
        (rx, cancel)
    }

    fn status(s: ConnStatus) -> WatchEvent {
        WatchEvent::Status {
            account_id: ACCT.to_string(),
            status: s,
        }
    }

    fn message(folder: FolderKind, raw: &[u8]) -> WatchEvent {
        WatchEvent::NewMessage {
            account_id: ACCT.to_string(),
            folder,
            raw: raw.to_vec(),
        }
    }

    /// Receives events until `want` arrives; returns everything seen.
    async fn until(rx: &mut mpsc::Receiver<WatchEvent>, want: &WatchEvent) -> Vec<WatchEvent> {
        let mut seen = Vec::new();
        loop {
            let ev = tokio::time::timeout(Duration::from_secs(3600), rx.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {want:?}; saw {seen:?}"))
                .unwrap_or_else(|| panic!("channel closed waiting for {want:?}; saw {seen:?}"));
            let done = &ev == want;
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }

    /// Everything received within `window` (or until the channel closes).
    async fn drain(rx: &mut mpsc::Receiver<WatchEvent>, window: Duration) -> Vec<WatchEvent> {
        let mut seen = Vec::new();
        let deadline = Instant::now() + window;
        while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
            seen.push(ev);
        }
        seen
    }

    fn new_messages(events: &[WatchEvent]) -> Vec<WatchEvent> {
        events
            .iter()
            .filter(|e| matches!(e, WatchEvent::NewMessage { .. }))
            .cloned()
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn auth_failure_stops_retrying() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        server.plan_connect(vec![Err(ImapErr::Auth)]);
        let (mut rx, _cancel) = start(&server);

        let events = drain(&mut rx, Duration::from_secs(2)).await;
        assert_eq!(
            events,
            vec![
                status(ConnStatus::Connecting),
                status(ConnStatus::AuthFailed)
            ]
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(server.connects(), 1);
        // The account task has ended, so the channel is closed.
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn idle_heartbeat_forces_reconnect_on_dead_socket() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        server.plan_idle("INBOX", vec![Ok(IdleOutcome::Timeout)]);
        server.plan_noop(vec![Err(ImapErr::Network("connection reset".into()))]);
        let (mut rx, _cancel) = start(&server);

        until(&mut rx, &status(ConnStatus::Watching)).await;
        let after = until(&mut rx, &status(ConnStatus::Watching)).await;
        assert_eq!(
            after,
            vec![
                status(ConnStatus::Retrying { in_secs: 1 }),
                status(ConnStatus::Connecting),
                status(ConnStatus::Watching),
            ]
        );
        assert_eq!(server.connects(), 2);

        server.deliver("INBOX", 1, b"after reconnect");
        until(&mut rx, &message(FolderKind::Inbox, b"after reconnect")).await;
    }

    #[tokio::test(start_paused = true)]
    async fn new_message_delivered_once() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        // Already in the mailbox before the watcher starts: never delivered.
        server.store("INBOX", 1, unix_now(), b"before start");
        let (mut rx, _cancel) = start(&server);
        until(&mut rx, &status(ConnStatus::Watching)).await;

        server.deliver("INBOX", 2, b"two");
        until(&mut rx, &message(FolderKind::Inbox, b"two")).await;
        server.deliver("INBOX", 3, b"three");
        until(&mut rx, &message(FolderKind::Inbox, b"three")).await;
        // A further NewData whose fetch overlaps everything seen so far.
        server.poke("INBOX");

        let rest = drain(&mut rx, Duration::from_secs(1200)).await;
        assert_eq!(new_messages(&rest), vec![]);
    }

    #[tokio::test(start_paused = true)]
    async fn old_messages_are_not_delivered() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        let (mut rx, _cancel) = start(&server);
        until(&mut rx, &status(ConnStatus::Watching)).await;

        server.store("INBOX", 1, unix_now() - 700, b"stale");
        server.deliver("INBOX", 2, b"fresh");
        let seen = until(&mut rx, &message(FolderKind::Inbox, b"fresh")).await;
        assert_eq!(
            new_messages(&seen),
            vec![message(FolderKind::Inbox, b"fresh")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn junk_folder_is_watched_with_shared_discovery_login() {
        let server = FakeServer::new(&[("INBOX", &[]), ("[Gmail]/Spam", &["\\Junk"])]);
        let (mut rx, _cancel) = start(&server);
        let seen = until(&mut rx, &status(ConnStatus::Watching)).await;
        assert_eq!(seen.first(), Some(&status(ConnStatus::Connecting)));
        // One login for discovery+INBOX, one for the junk folder.
        assert_eq!(server.connects(), 2);

        server.deliver("[Gmail]/Spam", 1, b"spam code");
        until(&mut rx, &message(FolderKind::Junk, b"spam code")).await;
        server.deliver("INBOX", 1, b"inbox code");
        until(&mut rx, &message(FolderKind::Inbox, b"inbox code")).await;
    }

    #[tokio::test(start_paused = true)]
    async fn network_errors_back_off_exponentially() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        server.plan_connect(vec![
            Err(ImapErr::Network("refused".into())),
            Err(ImapErr::Network("refused".into())),
        ]);
        let (mut rx, _cancel) = start(&server);
        let t0 = Instant::now();
        let seen = until(&mut rx, &status(ConnStatus::Watching)).await;
        assert_eq!(
            seen,
            vec![
                status(ConnStatus::Connecting),
                status(ConnStatus::Retrying { in_secs: 1 }),
                status(ConnStatus::Connecting),
                status(ConnStatus::Retrying { in_secs: 2 }),
                status(ConnStatus::Connecting),
                status(ConnStatus::Watching),
            ]
        );
        assert_eq!(t0.elapsed(), Duration::from_secs(3));
        assert_eq!(server.connects(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_resets_after_stable_watching() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        server.plan_connect(vec![Ok(()), Err(ImapErr::Network("refused".into()))]);
        // First session dies on its first IDLE (attempt 0 -> 1 s), the
        // reconnect fails once (attempt 1 -> 2 s), then a session lives for
        // a full IDLE timeout (> 60 s) before its heartbeat fails: back to 1 s.
        server.plan_idle("INBOX", vec![Err(ImapErr::Network("reset".into()))]);
        server.plan_noop(vec![Err(ImapErr::Network("dead".into()))]);
        let (mut rx, _cancel) = start(&server);

        until(&mut rx, &status(ConnStatus::Retrying { in_secs: 1 })).await;
        until(&mut rx, &status(ConnStatus::Retrying { in_secs: 2 })).await;
        until(&mut rx, &status(ConnStatus::Watching)).await;
        let seen = until(&mut rx, &status(ConnStatus::Watching)).await;
        assert_eq!(seen[0], status(ConnStatus::Retrying { in_secs: 1 }));
    }

    #[tokio::test(start_paused = true)]
    async fn polls_when_server_lacks_idle() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        server.state.lock().unwrap().no_idle = true;
        let (mut rx, _cancel) = start(&server);
        until(&mut rx, &status(ConnStatus::Watching)).await;

        let t0 = Instant::now();
        server.store("INBOX", 1, unix_now(), b"polled");
        until(&mut rx, &message(FolderKind::Inbox, b"polled")).await;
        assert!(t0.elapsed() <= INBOX_POLL, "took {:?}", t0.elapsed());
    }

    /// Polling is what Gmail gets (its IDLE push lags 10-60 s), so a code
    /// must surface within a couple of seconds, in INBOX and in spam.
    #[tokio::test(start_paused = true)]
    async fn polled_mail_surfaces_within_seconds() {
        let server = FakeServer::new(&[("INBOX", &[]), ("[Gmail]/Spam", &["\\Junk"])]);
        server.state.lock().unwrap().no_idle = true;
        let (mut rx, _cancel) = start(&server);
        until(&mut rx, &status(ConnStatus::Watching)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;

        let t0 = Instant::now();
        server.store("INBOX", 1, unix_now(), b"inbox code");
        until(&mut rx, &message(FolderKind::Inbox, b"inbox code")).await;
        assert!(
            t0.elapsed() <= Duration::from_secs(2),
            "inbox took {:?}",
            t0.elapsed()
        );

        let t0 = Instant::now();
        server.store("[Gmail]/Spam", 1, unix_now(), b"spam code");
        until(&mut rx, &message(FolderKind::Junk, b"spam code")).await;
        assert!(
            t0.elapsed() <= Duration::from_secs(5),
            "spam took {:?}",
            t0.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_stops_the_account() {
        let server = FakeServer::new(&[("INBOX", &[]), ("Junk", &[])]);
        let (mut rx, cancel) = start(&server);
        until(&mut rx, &status(ConnStatus::Watching)).await;
        cancel.cancel();
        let rest = drain(&mut rx, Duration::from_secs(3600)).await;
        assert!(rest.is_empty(), "{rest:?}");
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn wall_clock_jump_forces_reconnect() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        let wall = FakeWall::new();
        let (mut rx, _cancel) = start_with_wall(&server, &wall);
        until(&mut rx, &status(ConnStatus::Watching)).await;

        // Clocks in step: several IDLE timeouts and many ticks, no reconnect.
        let quiet = drain(&mut rx, Duration::from_secs(900)).await;
        assert_eq!(quiet, vec![]);
        assert_eq!(server.connects(), 1);

        // The PC slept for an hour; only the wall clock moved.
        wall.jump(Duration::from_secs(3600));
        let t0 = Instant::now();
        let seen = until(&mut rx, &status(ConnStatus::Watching)).await;
        assert_eq!(
            seen,
            vec![status(ConnStatus::Connecting), status(ConnStatus::Watching)]
        );
        assert!(t0.elapsed() <= RESUME_TICK, "took {:?}", t0.elapsed());
        assert_eq!(server.connects(), 2);

        server.deliver("INBOX", 1, b"after wake");
        until(&mut rx, &message(FolderKind::Inbox, b"after wake")).await;
    }

    #[tokio::test(start_paused = true)]
    async fn hung_idle_recovers_after_resume() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        // The socket dies during sleep: this IDLE never returns, not even
        // a timeout.
        server.hang_next_idle("INBOX");
        let wall = FakeWall::new();
        let (mut rx, _cancel) = start_with_wall(&server, &wall);
        until(&mut rx, &status(ConnStatus::Watching)).await;

        // Two minutes of sleep that the monotonic clock also counts (as on
        // Windows): both clocks jump together and the tick fires late.
        tokio::time::advance(Duration::from_secs(120)).await;
        let t0 = Instant::now();
        let seen = until(&mut rx, &status(ConnStatus::Watching)).await;
        assert_eq!(
            seen,
            vec![status(ConnStatus::Connecting), status(ConnStatus::Watching)]
        );
        assert!(t0.elapsed() <= RESUME_TICK, "took {:?}", t0.elapsed());
        assert_eq!(server.connects(), 2);

        server.deliver("INBOX", 1, b"after resume");
        until(&mut rx, &message(FolderKind::Inbox, b"after resume")).await;
    }

    #[tokio::test(start_paused = true)]
    async fn message_without_body_is_skipped() {
        let server = FakeServer::new(&[("INBOX", &[])]);
        let (mut rx, _cancel) = start(&server);
        until(&mut rx, &status(ConnStatus::Watching)).await;

        server.store("INBOX", 1, unix_now(), b"");
        server.deliver("INBOX", 2, b"with body");
        let seen = until(&mut rx, &message(FolderKind::Inbox, b"with body")).await;
        assert_eq!(
            new_messages(&seen),
            vec![message(FolderKind::Inbox, b"with body")]
        );
    }

    #[test]
    fn debug_never_prints_message_bytes() {
        let ev = message(FolderKind::Inbox, b"Your code is 482913");
        let text = format!("{ev:?}");
        assert!(!text.contains("482913"));
        assert!(text.contains("raw_len"));
    }
}
