use otp_detector::{Confidence, DetectionKind, OwnedEmail, detect, sender_name};

fn email(from_addr: &str, subject: &str, text: Option<&str>, html: Option<&str>) -> OwnedEmail {
    OwnedEmail {
        from_name: None,
        from_addr: from_addr.to_string(),
        subject: subject.to_string(),
        text: text.map(str::to_string),
        html: html.map(str::to_string),
    }
}

fn code(value: &str) -> DetectionKind {
    DetectionKind::Code(value.to_string())
}

#[test]
fn plain_text_code_high() {
    let e = email(
        "hello@example.com",
        "Your verification code",
        Some("Your code is 482913."),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
    assert_eq!(d.confidence, Confidence::High);
}

#[test]
fn spaced_code_joined() {
    let e = email(
        "hello@example.com",
        "Your sign-in code",
        Some("Code: 482 913"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
}

#[test]
fn alnum_code() {
    let e = email(
        "hello@figma.com",
        "Sign in to Figma",
        Some("Use AB12CD to sign in"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("AB12CD"));
}

#[test]
fn arabic_indic_digits_normalized() {
    let e = email(
        "hello@example.com",
        "رمز التحقق",
        Some("رمز التحقق الخاص بك هو ٤٨٢٩١٣"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
    assert_eq!(d.confidence, Confidence::High);
}

#[test]
fn digit_boxes_joined() {
    let html =
        "<table><tr><td>4</td><td>8</td><td>2</td><td>9</td><td>1</td><td>3</td></tr></table>";
    let e = email("hello@example.com", "Verify your email", None, Some(html));
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
}

#[test]
fn year_rejected() {
    let e = email(
        "hello@example.com",
        "Your code",
        Some("© 2026 Acme. Your code is 7731"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("7731"));
}

#[test]
fn receipt_is_none() {
    let e = email(
        "orders@shop.example.com",
        "Your order #48291 receipt",
        Some("Total $129.00, order 48291"),
        None,
    );
    assert_eq!(detect(&e), None);
}

#[test]
fn newsletter_is_none() {
    let e = email(
        "news@example.com",
        "Weekly digest",
        Some("Top 10 tips, 2026 edition, call +1 555 0100"),
        None,
    );
    assert_eq!(detect(&e), None);
}

#[test]
fn sender_name_fallback() {
    let e = email("no-reply@accounts.netflix.com", "Your code", None, None);
    assert_eq!(sender_name(&e), "netflix.com");
}

#[test]
fn sender_name_prefers_display_name() {
    let mut e = email("no-reply@accounts.netflix.com", "Your code", None, None);
    e.from_name = Some("Netflix".to_string());
    assert_eq!(sender_name(&e), "Netflix");
}

#[test]
fn detection_carries_sender() {
    let mut e = email(
        "no-reply@accounts.netflix.com",
        "Your verification code",
        Some("Your code is 482913."),
        None,
    );
    e.from_name = Some("Netflix".to_string());
    let d = detect(&e).expect("detection");
    assert_eq!(d.sender, "Netflix");
}

#[test]
fn two_close_candidates_are_medium() {
    let e = email(
        "hello@example.com",
        "Your verification code",
        Some("Your code is 482913. Your backup code is 551023."),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
    assert_eq!(d.confidence, Confidence::Medium);
}

#[test]
fn promo_code_is_none() {
    let e = email(
        "deals@shop.example.com",
        "Your code: 20% off this weekend",
        Some("Use SAVE20 at checkout."),
        None,
    );
    assert_eq!(detect(&e), None);
}

#[test]
fn parsed_html_email_end_to_end() {
    let raw = concat!(
        "From: Acme <no-reply@id.acme.co.uk>\r\n",
        "Subject: Your security code\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<p>Order 48291 is unrelated.</p>",
        "<p>Your security code:</p><p style=\"font-size:28px\">731 904</p>",
        "<p>&copy; 2026 Acme &middot; <a href=\"https://acme.co.uk/u\">Unsubscribe</a> 555123</p>\r\n",
    );
    let e = otp_detector::parse_rfc822(raw.as_bytes()).expect("parsed");
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("731904"));
    assert_eq!(d.confidence, Confidence::High);
    assert_eq!(d.sender, "Acme");
}

fn confidence_of(e: &OwnedEmail) -> Option<Confidence> {
    detect(e).map(|d| d.confidence)
}

#[test]
fn dashed_alnum_joined() {
    let e = email(
        "hello@figma.com",
        "Sign in to Figma",
        Some("Your code: AB12-CD"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("AB12CD"));
}

#[test]
fn address_number_not_high() {
    let e = email(
        "hello@example.com",
        "New sign-in to your account",
        Some("We noticed a new sign-in near 1234 Main St."),
        None,
    );
    assert_ne!(confidence_of(&e), Some(Confidence::High));
}

#[test]
fn points_not_high() {
    let e = email(
        "hello@example.com",
        "New sign-in to your account",
        Some("Welcome back! You now have 2500 points."),
        None,
    );
    assert_ne!(confidence_of(&e), Some(Confidence::High));
}

#[test]
fn bare_year_not_high() {
    let e = email(
        "hello@example.com",
        "Verify your email",
        Some("Verify. Sent 2026"),
        None,
    );
    assert_ne!(confidence_of(&e), Some(Confidence::High));
}

#[test]
fn alnum_with_year_rejected() {
    let e = email(
        "hello@example.com",
        "Sign in to Shop",
        Some("Sign in with code MAY2026"),
        None,
    );
    assert_eq!(detect(&e), None);
}

#[test]
fn in_order_to_keeps_code() {
    let e = email(
        "hello@example.com",
        "Your verification code",
        Some("In order to sign in, enter 482913"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
}

#[test]
fn hash_code_kept() {
    let e = email(
        "hello@example.com",
        "Your verification code",
        Some("Code #482913"),
        None,
    );
    let d = detect(&e).expect("detection");
    assert_eq!(d.kind, code("482913"));
    assert_eq!(d.confidence, Confidence::High);
}

#[test]
fn large_html_is_fast() {
    let row = "<tr><td>Order 4821</td><td>May 2026</td><td><b>7731</b></td>\
               <td>call 0800 1234</td><td>AB12CD 5521 9034</td><td>4</td><td>8</td></tr>";
    let mut html = String::from("<table>");
    while html.len() < 1_000_000 {
        html.push_str(row);
    }
    html.push_str("</table>");
    let e = email(
        "no-reply@example.com",
        "Your verification code",
        None,
        Some(&html),
    );
    let start = std::time::Instant::now();
    let _ = detect(&e);
    let elapsed = start.elapsed();
    assert!(elapsed.as_secs_f64() < 2.0, "detect took {elapsed:?}");
}
