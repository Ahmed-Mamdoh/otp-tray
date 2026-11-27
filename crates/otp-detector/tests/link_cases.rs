use otp_detector::{Confidence, DetectionKind, OwnedEmail, detect};

fn email(subject: &str, text: Option<&str>, html: Option<&str>) -> OwnedEmail {
    OwnedEmail {
        from_name: None,
        from_addr: "hello@example.com".to_string(),
        subject: subject.to_string(),
        text: text.map(str::to_string),
        html: html.map(str::to_string),
    }
}

const VERIFY_HTML: &str = r#"<a href="https://notion.so/verify?t=abc">Verify email</a><a href="https://notion.so/unsubscribe">Unsubscribe</a>"#;

#[test]
fn verify_link_found() {
    let d = detect(&email("Confirm your email", None, Some(VERIFY_HTML))).expect("detection");
    assert_eq!(
        d.kind,
        DetectionKind::Link("https://notion.so/verify?t=abc".to_string())
    );
    assert_eq!(d.confidence, Confidence::High);
}

#[test]
fn http_link_ignored() {
    let html = VERIFY_HTML.replace("https://", "http://");
    assert_eq!(
        detect(&email("Confirm your email", None, Some(&html))),
        None
    );
}

#[test]
fn code_beats_link() {
    let html = format!("<p>Your code is 482913</p>{VERIFY_HTML}");
    let d = detect(&email("Your verification code", None, Some(&html))).expect("detection");
    assert_eq!(d.kind, DetectionKind::Code("482913".to_string()));
}

#[test]
fn marketing_links_none() {
    let html = r#"<a href="https://shop.com/new">Learn more</a><a href="https://shop.com/unsubscribe">Unsubscribe</a>"#;
    assert_eq!(detect(&email("New features!", None, Some(html))), None);
}

#[test]
fn plain_text_verify_url_found() {
    let text = "Click https://notion.so/verify?t=abc&x=1, then continue.";
    let d = detect(&email("Confirm your email", Some(text), None)).expect("detection");
    assert_eq!(
        d.kind,
        DetectionKind::Link("https://notion.so/verify?t=abc&x=1".to_string())
    );
}

#[test]
fn entities_decoded_and_mixed_hosts_medium() {
    let html = r#"<a href="https://a.com/verify?x=1&amp;y=2">Verify</a><a href="https://b.com/confirm">Confirm</a>"#;
    let d = detect(&email("Confirm your email", None, Some(html))).expect("detection");
    assert_eq!(
        d.kind,
        DetectionKind::Link("https://a.com/verify?x=1&y=2".to_string())
    );
    assert_eq!(d.confidence, Confidence::Medium);
}

#[test]
fn unsafe_schemes_rejected() {
    let html = r#"<a href="javascript:verify()">Verify</a><a href="/verify">Verify</a><a href="mailto:a@b.com?subject=verify">Verify</a><a href="https:///verify">Verify</a>"#;
    assert_eq!(detect(&email("Confirm your email", None, Some(html))), None);
}

#[test]
fn most_hits_wins_ties_go_first() {
    let html = r#"<a href="https://a.com/verify">Go</a><a href="https://a.com/verify-confirm">Go</a><a href="https://a.com/login">Go</a>"#;
    let d = detect(&email("Confirm your email", None, Some(html))).expect("detection");
    assert_eq!(
        d.kind,
        DetectionKind::Link("https://a.com/verify-confirm".to_string())
    );
}
