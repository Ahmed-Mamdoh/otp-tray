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

fn link_of(html: &str) -> Option<DetectionKind> {
    detect(&email("Confirm your email", None, Some(html))).map(|d| d.kind)
}

#[test]
fn deactivate_link_not_verification() {
    let html = r#"<a href="https://x.com/account/deactivate">Deactivate account</a>"#;
    assert_eq!(link_of(html), None);
}

#[test]
fn author_link_not_verification() {
    let html = r#"<a href="https://x.com/blog/author/jane">Meet the author</a>"#;
    assert_eq!(link_of(html), None);
}

#[test]
fn verify_email_path_token_matches() {
    let html = r#"<a href="https://x.com/account/verify-email?t=1">Go</a>"#;
    assert_eq!(
        link_of(html),
        Some(DetectionKind::Link(
            "https://x.com/account/verify-email?t=1".to_string()
        ))
    );
}

#[test]
fn keyword_in_host_only_ignored() {
    let html = r#"<a href="https://auth0.com/blog/news">Read more</a><a href="https://verify.example.com/news">News</a>"#;
    assert_eq!(link_of(html), None);
}

#[test]
fn tracking_redirect_with_verify_qualifies() {
    let url = "https://click.sendgrid.net/ls/click?upn=https%3A%2F%2Fapp.com%2Fverify%3Ft%3D1";
    let html = format!(r#"<a href="{url}">Go</a>"#);
    assert_eq!(link_of(&html), Some(DetectionKind::Link(url.to_string())));
}

#[test]
fn uppercase_https_scheme_accepted() {
    let html = r#"<a href="HTTPS://x.com/verify?t=1">Go</a>"#;
    assert!(link_of(html).is_some());
}

#[test]
fn sign_in_forms_match() {
    for href in [
        "https://x.com/sign-in?t=1",
        "https://x.com/signin",
        "https://x.com/sign_in",
    ] {
        assert!(
            link_of(&format!(r#"<a href="{href}">Go</a>"#)).is_some(),
            "{href}"
        );
    }
}

#[test]
fn concatenated_verify_paths_match() {
    for path in [
        "verifyemail",
        "magiclink",
        "activateaccount",
        "confirmEmail",
        "verifyEmail",
    ] {
        let html = format!(r#"<a href="https://x.com/{path}?t=1">Go</a>"#);
        assert!(link_of(&html).is_some(), "{path}");
    }
    let html = r#"<a href="https://x.com/deactivateaccount">Go</a><a href="https://x.com/authority">Go</a>"#;
    assert_eq!(link_of(html), None);
}
