//! Pure detection of email verification codes (and links as a fallback). No I/O.
//!
//! Precision over recall: copying a wrong number is the worst failure, so
//! every rule here prefers `Medium` or `None` over a doubtful `High`.

mod code;
mod keywords;
mod link;
mod parse;

pub use parse::parse_rfc822;

/// An email reduced to the fields the detector reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OwnedEmail {
    pub from_name: Option<String>,
    pub from_addr: String,
    pub subject: String,
    pub text: Option<String>,
    pub html: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectionKind {
    Code(String),
    Link(String),
}

/// `High` means auto-copy; `Medium` means notify with a "Copy" button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub kind: DetectionKind,
    pub sender: String,
    pub confidence: Confidence,
}

/// Finds the verification code in `email`, else a verification link, if it
/// is a verification email.
pub fn detect(email: &OwnedEmail) -> Option<Detection> {
    let body = parse::Body::new(email.text.as_deref(), email.html.as_deref());
    let score = keywords::score_body(email, &body);
    if score < 2 {
        return None;
    }
    let candidates = code::candidates(&body);
    let Some(top) = candidates.first() else {
        let (url, confidence) = link::find(email, score)?;
        return Some(Detection {
            kind: DetectionKind::Link(url),
            sender: sender_name(email),
            confidence,
        });
    };
    let clear_winner = match candidates.get(1) {
        None => true,
        Some(next) => top.score >= 2 * next.score,
    };
    // High also needs the number itself vouched for (code word, emphasis,
    // digit boxes): a keyword-heavy mail with a stray number stays Medium.
    let confidence = if score >= 3 && clear_winner && top.evidence {
        Confidence::High
    } else {
        Confidence::Medium
    };
    Some(Detection {
        kind: DetectionKind::Code(top.value.clone()),
        sender: sender_name(email),
        confidence,
    })
}

/// The display name from `From`, else the registrable domain ("netflix.com").
pub fn sender_name(email: &OwnedEmail) -> String {
    if let Some(name) = email.from_name.as_deref().map(str::trim)
        && !name.is_empty()
        && !name.contains('@')
    {
        return name.to_string();
    }
    let addr = email.from_addr.trim();
    let host = addr.rsplit_once('@').map_or(addr, |(_, host)| host);
    registrable_domain(&host.trim_end_matches('>').to_ascii_lowercase())
}

/// Second-level labels that, under a two-letter country TLD, form a public
/// suffix ("co.uk", "com.eg"). A small heuristic instead of the full PSL.
const SECOND_LEVEL: &[&str] = &[
    "co", "com", "net", "org", "gov", "edu", "ac", "ne", "or", "go", "gob", "gouv",
];

fn registrable_domain(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    let n = labels.len();
    let keep = if n >= 3 && labels[n - 1].len() == 2 && SECOND_LEVEL.contains(&labels[n - 2]) {
        3
    } else {
        2
    };
    labels[n.saturating_sub(keep)..].join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registrable_domain_handles_country_suffixes() {
        assert_eq!(registrable_domain("accounts.netflix.com"), "netflix.com");
        assert_eq!(registrable_domain("mail.bank.com.eg"), "bank.com.eg");
        assert_eq!(registrable_domain("id.example.co.uk"), "example.co.uk");
        assert_eq!(registrable_domain("example.io"), "example.io");
        assert_eq!(registrable_domain("localhost"), "localhost");
    }

    #[test]
    fn confidence_orders_medium_below_high() {
        assert!(Confidence::Medium < Confidence::High);
    }
}
