//! Real `MailSession` over `async-imap` (tokio) + `tokio-rustls` with the
//! webpki root store. Implicit TLS only (port 993 by default); the only
//! network peer is the configured IMAP host.

use std::sync::Arc;
use std::time::Duration;

use async_imap::error::Error as ImapError;
use async_imap::extensions::idle::IdleResponse;
use async_imap::types::{Fetch, NameAttribute, UnsolicitedResponse};
use async_imap::{Client, Session};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use super::helpers::MAX_AGE_SECS;
use super::{Connector, IdleOutcome, ImapErr, MailSession, unix_now};
use crate::settings::AccountConfig;

type Stream = TlsStream<TcpStream>;

/// Limit for connect, TLS, greeting, login and short commands. Also what
/// catches a dead socket after sleep/resume when the NOOP heartbeat hangs.
const NET_TIMEOUT: Duration = Duration::from_secs(30);
/// Limit for fetching message bodies.
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);
/// Largest part of a message the watcher downloads. The text and html parts
/// sit before any attachment in practice and mail-parser copes with a
/// truncated message, so a huge attachment never gets pulled.
const MAX_BODY_BYTES: u32 = 512 * 1024;

/// FETCH items for the body step. `BODY.PEEK` never sets `\Seen`.
fn body_fetch_query() -> String {
    format!("(UID INTERNALDATE BODY.PEEK[]<0.{MAX_BODY_BYTES}>)")
}

/// TCP keepalive: first probe after this much silence...
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
/// ...then one probe this often until the peer answers or the OS gives up.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// Opens logged-in sessions for one account. Holds the password, so it
/// deliberately has no `Debug` impl.
pub struct ImapConnector {
    host: String,
    port: u16,
    email: String,
    password: String,
}

impl ImapConnector {
    pub fn new(cfg: &AccountConfig, password: String) -> Self {
        Self {
            host: cfg.host.clone(),
            port: cfg.port,
            email: cfg.email.clone(),
            password,
        }
    }

    async fn open(&self) -> Result<ImapSession, ImapErr> {
        let tcp = timed(
            NET_TIMEOUT,
            TcpStream::connect((self.host.as_str(), self.port)),
        )
        .await?
        .map_err(|e| ImapErr::Network(e.to_string()))?;
        if let Err(e) = set_keepalive(&tcp) {
            // Not fatal: the IDLE timeout and wake detector still apply.
            tracing::warn!(error = %e, "could not enable TCP keepalive");
        }
        let name = ServerName::try_from(self.host.clone())
            .map_err(|_| ImapErr::Network("invalid server name".into()))?;
        let tls = timed(NET_TIMEOUT, tls_connector()?.connect(name, tcp))
            .await?
            .map_err(|e| ImapErr::Network(e.to_string()))?;

        let mut client = Client::new(tls);
        timed(NET_TIMEOUT, client.read_response())
            .await?
            .map_err(|e| ImapErr::Network(e.to_string()))?
            .ok_or_else(|| ImapErr::Network("closed before greeting".into()))?;

        let mut session = timed(NET_TIMEOUT, client.login(&self.email, &self.password))
            .await?
            .map_err(|(e, _client)| login_err(e))?;
        let caps = timed(NET_TIMEOUT, session.capabilities())
            .await?
            .map_err(map_err)?;
        Ok(ImapSession {
            session: Some(session),
            has_idle: use_idle(&self.host, caps.has_str("IDLE")),
        })
    }
}

/// Whether to wait with IDLE or poll. Gmail advertises IDLE, but measured
/// against the same messages its `EXISTS` push arrived 10-56 s after
/// delivery, while NOOP, STATUS or FETCH saw the message within 3-7 s.
/// A code that shows up a minute late is useless, so Gmail is polled.
fn use_idle(host: &str, advertised: bool) -> bool {
    let host = host.to_ascii_lowercase();
    let gmail = host == "imap.gmail.com" || host == "imap.googlemail.com";
    advertised && !gmail
}

#[async_trait]
impl Connector for ImapConnector {
    async fn connect(&self) -> Result<Box<dyn MailSession>, ImapErr> {
        Ok(Box::new(self.open().await?))
    }
}

/// Connection test for the settings UI: connect, LOGIN, SELECT INBOX,
/// LOGOUT. A failing LOGOUT after a successful SELECT still counts as Ok.
pub async fn test_login(cfg: &AccountConfig, password: &str) -> Result<(), ImapErr> {
    let connector = ImapConnector::new(cfg, password.to_string());
    let mut session = connector.open().await?;
    session.select("INBOX").await?;
    session.logout().await;
    Ok(())
}

fn tls_connector() -> Result<TlsConnector, ImapErr> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| ImapErr::Network(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

async fn timed<F: Future>(limit: Duration, fut: F) -> Result<F::Output, ImapErr> {
    tokio::time::timeout(limit, fut)
        .await
        .map_err(|_| ImapErr::Network("timed out".into()))
}

/// Maps library errors without ever echoing response bytes (parse errors
/// can carry message data).
fn map_err(e: ImapError) -> ImapErr {
    match e {
        ImapError::Io(e) => ImapErr::Network(e.to_string()),
        ImapError::ConnectionLost => ImapErr::Network("connection lost".into()),
        ImapError::No(m) | ImapError::Bad(m) => ImapErr::Protocol(m),
        ImapError::Parse(_) => ImapErr::Protocol("unparseable server response".into()),
        ImapError::Validate(_) => ImapErr::Protocol("invalid characters in command".into()),
        _ => ImapErr::Protocol("imap error".into()),
    }
}

fn login_err(e: ImapError) -> ImapErr {
    match e {
        ImapError::No(m) => classify_login_no(m),
        // CR/LF in the email or password can never log in.
        ImapError::Validate(_) => ImapErr::Auth,
        other => map_err(other),
    }
}

/// Classifies a LOGIN `NO`:
/// - IMAP disabled for the account (e.g. Gmail's "Your account is not
///   enabled for IMAP use") is `Protocol`;
/// - `[UNAVAILABLE]` is transient whatever the text says;
/// - only explicit credential failures (`[AUTHENTICATIONFAILED]`, `[AUTH]`,
///   "Invalid credentials", "authentication failed") are `Auth`, which
///   stops the account;
/// - anything else (too many connections, rate limits, server trouble) is
///   a retryable `Network` error so the watcher backs off and tries again.
fn classify_login_no(msg: String) -> ImapErr {
    let lower = msg.to_ascii_lowercase();
    let imap_off = lower.contains("imap")
        && (lower.contains("enable")
            || lower.contains("disabled")
            || lower.contains("turned off")
            || lower.contains("not allowed"));
    if imap_off {
        return ImapErr::Protocol(msg);
    }
    if lower.contains("[unavailable]") {
        return ImapErr::Network(format!("login refused: {msg}"));
    }
    // "authenticationfailed" also matches the parsed form
    // `code: Some(AuthenticationFailed)`.
    let bad_credentials = lower.contains("authenticationfailed")
        || lower.contains("[auth]")
        || lower.contains("invalid credentials")
        || lower.contains("authentication failed");
    if bad_credentials {
        ImapErr::Auth
    } else {
        ImapErr::Network(format!("login refused: {msg}"))
    }
}

/// Turns on TCP keepalive so a peer that vanished (e.g. during sleep) is
/// noticed even while IDLE is quiet.
fn set_keepalive(tcp: &TcpStream) -> std::io::Result<()> {
    let params = socket2::TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL);
    socket2::SockRef::from(tcp).set_tcp_keepalive(&params)
}

fn attr_name(a: &NameAttribute<'_>) -> String {
    match a {
        NameAttribute::Junk => "\\Junk".to_string(),
        NameAttribute::Extension(s) => s.to_string(),
        other => format!("\\{other:?}"),
    }
}

fn uid_and_date(f: &Fetch) -> Option<(u32, i64)> {
    // A message without INTERNALDATE counts as old: never delivered, but
    // its uid still advances the baseline.
    let date = f.internal_date().map(|d| d.timestamp()).unwrap_or(0);
    f.uid.map(|uid| (uid, date))
}

pub struct ImapSession {
    /// `None` only after an IDLE broke mid-way; every call then fails with
    /// a network error and the watcher reconnects.
    session: Option<Session<Stream>>,
    has_idle: bool,
}

impl ImapSession {
    fn live(&mut self) -> Result<&mut Session<Stream>, ImapErr> {
        self.session
            .as_mut()
            .ok_or_else(|| ImapErr::Network("session closed".into()))
    }

    /// True if the server already announced new mail outside IDLE.
    fn pending_new_mail(&mut self) -> bool {
        let Some(s) = self.session.as_mut() else {
            return false;
        };
        let mut found = false;
        while let Ok(r) = s.unsolicited_responses.try_recv() {
            if matches!(
                r,
                UnsolicitedResponse::Exists(_) | UnsolicitedResponse::Recent(_)
            ) {
                found = true;
            }
        }
        found
    }

    async fn logout(&mut self) {
        if let Ok(s) = self.live() {
            let _ = timed(NET_TIMEOUT, s.logout()).await;
        }
    }
}

#[async_trait]
impl MailSession for ImapSession {
    async fn select(&mut self, folder: &str) -> Result<u32, ImapErr> {
        let s = self.live()?;
        let mbox = timed(NET_TIMEOUT, s.select(folder))
            .await?
            .map_err(map_err)?;
        if let Some(next) = mbox.uid_next {
            return Ok(next.saturating_sub(1));
        }
        if mbox.exists == 0 {
            return Ok(0);
        }
        // No UIDNEXT in the SELECT reply: ask for the highest uid instead.
        let top = timed(NET_TIMEOUT, async {
            s.uid_fetch("*", "(UID)")
                .await?
                .try_collect::<Vec<_>>()
                .await
        })
        .await?
        .map_err(map_err)?;
        Ok(top.iter().filter_map(|f| f.uid).max().unwrap_or(0))
    }

    async fn idle_wait(&mut self, timeout: Duration) -> Result<IdleOutcome, ImapErr> {
        if self.pending_new_mail() {
            return Ok(IdleOutcome::NewData);
        }
        let session = self
            .session
            .take()
            .ok_or_else(|| ImapErr::Network("session closed".into()))?;
        let mut handle = session.idle();
        timed(NET_TIMEOUT, handle.init()).await?.map_err(map_err)?;
        let response = {
            let (wait, _interrupt) = handle.wait_with_timeout(timeout);
            // Outer cap too: the library's timer restarts on every
            // keepalive, but the IDLE must end so the heartbeat runs.
            match tokio::time::timeout(timeout, wait).await {
                Err(_) => IdleResponse::Timeout,
                Ok(r) => r.map_err(map_err)?,
            }
        };
        let session = timed(NET_TIMEOUT, handle.done()).await?.map_err(map_err)?;
        self.session = Some(session);
        Ok(match response {
            IdleResponse::NewData(_) => IdleOutcome::NewData,
            IdleResponse::Timeout | IdleResponse::ManualInterrupt => IdleOutcome::Timeout,
        })
    }

    /// Two steps: `(UID INTERNALDATE)` for everything above `uid`, then
    /// `(UID INTERNALDATE BODY.PEEK[]<0.524288>)` only for messages young enough to
    /// be delivered. Older ones come back with an empty body (they are
    /// filtered out by the watcher anyway). Never sets `\Seen`.
    async fn fetch_since(&mut self, uid: u32) -> Result<Vec<(u32, i64, Vec<u8>)>, ImapErr> {
        let s = self.live()?;
        let range = format!("{}:*", uid.saturating_add(1));
        let meta = timed(NET_TIMEOUT, async {
            s.uid_fetch(&range, "(UID INTERNALDATE)")
                .await?
                .try_collect::<Vec<_>>()
                .await
        })
        .await?
        .map_err(map_err)?;

        let now = unix_now();
        let mut out: Vec<(u32, i64, Vec<u8>)> = meta
            .iter()
            .filter_map(uid_and_date)
            .filter(|(u, _)| *u > uid)
            .map(|(u, d)| (u, d, Vec::new()))
            .collect();
        let young: Vec<String> = out
            .iter()
            .filter(|(_, d, _)| now - *d <= MAX_AGE_SECS)
            .map(|(u, _, _)| u.to_string())
            .collect();
        if young.is_empty() {
            return Ok(out);
        }

        let set = young.join(",");
        let query = body_fetch_query();
        let bodies = timed(FETCH_TIMEOUT, async {
            s.uid_fetch(&set, &query)
                .await?
                .try_collect::<Vec<_>>()
                .await
        })
        .await?
        .map_err(map_err)?;
        for f in &bodies {
            let (Some(u), Some(body)) = (f.uid, f.body()) else {
                continue;
            };
            if let Some(entry) = out.iter_mut().find(|(ou, _, _)| *ou == u) {
                entry.2 = body.to_vec();
            }
        }
        Ok(out)
    }

    async fn list(&mut self) -> Result<Vec<(String, Vec<String>)>, ImapErr> {
        let s = self.live()?;
        let names = timed(NET_TIMEOUT, async {
            s.list(Some(""), Some("*"))
                .await?
                .try_collect::<Vec<_>>()
                .await
        })
        .await?
        .map_err(map_err)?;
        Ok(names
            .iter()
            .map(|n| {
                let attrs = n.attributes().iter().map(attr_name).collect();
                (n.name().to_string(), attrs)
            })
            .collect())
    }

    async fn noop(&mut self) -> Result<(), ImapErr> {
        let s = self.live()?;
        timed(NET_TIMEOUT, s.noop()).await?.map_err(map_err)
    }

    fn has_idle(&self) -> bool {
        self.has_idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gmail_polls_instead_of_idle() {
        assert!(!use_idle("imap.gmail.com", true));
        assert!(!use_idle("IMAP.GMAIL.COM", true));
        assert!(!use_idle("imap.googlemail.com", true));
        assert!(use_idle("outlook.office365.com", true));
        assert!(!use_idle("mail.example.com", false));
    }

    #[test]
    fn body_fetch_is_a_peek_capped_at_512_kib() {
        let q = body_fetch_query();
        assert!(q.contains("BODY.PEEK[]<0.524288>"), "{q}");
        assert!(!q.contains("BODY["), "never a non-peek fetch: {q}");
    }

    #[test]
    fn gmail_imap_disabled_is_protocol_error() {
        let msg = "code: Some(Alert), info: Some(\"Your account is not enabled for IMAP use. \
                   Please visit your Gmail settings page and enable your account for IMAP access.\")";
        assert!(matches!(
            classify_login_no(msg.to_string()),
            ImapErr::Protocol(_)
        ));
    }

    fn no(info: &str) -> ImapErr {
        classify_login_no(format!("code: None, info: Some({info:?})"))
    }

    #[test]
    fn invalid_credentials_is_auth() {
        let msg = "code: Some(AuthenticationFailed), info: Some(\"Invalid credentials (Failure)\")";
        assert_eq!(classify_login_no(msg.to_string()), ImapErr::Auth);
        assert_eq!(
            no("[AUTHENTICATIONFAILED] Invalid credentials (Failure)"),
            ImapErr::Auth
        );
        assert_eq!(no("[AUTH] Authentication failed."), ImapErr::Auth);
        assert_eq!(no("LOGIN Invalid credentials"), ImapErr::Auth);
        assert_eq!(no("Authentication failed."), ImapErr::Auth);
        assert_eq!(
            login_err(ImapError::Validate(async_imap::error::ValidateError('\n'))),
            ImapErr::Auth
        );
    }

    #[test]
    fn too_many_connections_is_retryable() {
        let gmail =
            "code: Some(Alert), info: Some(\"Too many simultaneous connections. (Failure)\")";
        assert!(matches!(
            classify_login_no(gmail.to_string()),
            ImapErr::Network(_)
        ));
        assert!(matches!(
            no("Maximum number of connections from user+IP exceeded"),
            ImapErr::Network(_)
        ));
        assert!(matches!(
            no("Rate limit hit, try later"),
            ImapErr::Network(_)
        ));
    }

    #[test]
    fn unavailable_is_retryable() {
        assert!(matches!(
            no("[UNAVAILABLE] Temporary authentication failure."),
            ImapErr::Network(_)
        ));
        // A transient code wins even if the text reads like bad credentials.
        assert!(matches!(
            no("[UNAVAILABLE] Authentication failed, backend down"),
            ImapErr::Network(_)
        ));
        assert!(matches!(
            no("[SERVERBUG] Internal error occurred."),
            ImapErr::Network(_)
        ));
    }

    #[tokio::test]
    async fn keepalive_is_enabled_on_socket() {
        // Loopback only; no outside network.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        assert!(!socket2::SockRef::from(&tcp).keepalive().unwrap());
        set_keepalive(&tcp).unwrap();
        assert!(socket2::SockRef::from(&tcp).keepalive().unwrap());
    }

    #[test]
    fn transport_errors_are_network_errors() {
        assert!(matches!(
            map_err(ImapError::ConnectionLost),
            ImapErr::Network(_)
        ));
        let io = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
        assert!(matches!(map_err(ImapError::Io(io)), ImapErr::Network(_)));
    }

    #[test]
    fn junk_attribute_name_matches_picker() {
        assert_eq!(attr_name(&NameAttribute::Junk), "\\Junk");
        assert_eq!(attr_name(&NameAttribute::NoSelect), "\\NoSelect");
    }
}
