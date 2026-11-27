//! Multilingual "is this a verification email?" scoring.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::OwnedEmail;
use crate::parse::{Body, normalize};

const EN: &[&str] = &[
    "verification code",
    "verify your email",
    "verify your account",
    "verify your identity",
    "verify",
    "one-time",
    "one time password",
    "otp",
    "security code",
    "sign in",
    "sign-in",
    "signin",
    "log in",
    "login code",
    "confirm your email",
    "confirmation code",
    "authentication code",
    "passcode",
    "access code",
    "your code",
    "two-factor",
    "steam guard",
    "access from new",
];
const AR: &[&str] = &[
    "رمز التحقق",
    "كود التفعيل",
    "رمز الدخول",
    "رمز التفعيل",
    "كود التحقق",
    "كود الدخول",
    "رمز التأكيد",
    "رمز الأمان",
    "رمز لمرة واحدة",
    "كلمة المرور لمرة واحدة",
    "تسجيل الدخول",
    "تأكيد بريدك الإلكتروني",
];
const ES: &[&str] = &[
    "código de verificación",
    "codigo de verificacion",
    "código de seguridad",
    "código de acceso",
    "código de confirmación",
    "código de un solo uso",
    "contraseña de un solo uso",
    "iniciar sesión",
    "inicio de sesión",
    "verifica tu correo",
    "confirma tu correo",
    "tu código",
];
const FR: &[&str] = &[
    "code de vérification",
    "code de verification",
    "code de sécurité",
    "code de confirmation",
    "code à usage unique",
    "mot de passe à usage unique",
    "code d'accès",
    "se connecter",
    "connexion",
    "confirmez votre adresse",
    "vérifiez votre adresse",
    "votre code",
];
const DE: &[&str] = &[
    "bestätigungscode",
    "verifizierungscode",
    "sicherheitscode",
    "anmeldecode",
    "einmalcode",
    "einmalpasswort",
    "anmelden",
    "anmeldung",
    "bestätige deine e-mail",
    "bestätigen sie ihre e-mail",
    "dein code",
    "ihr code",
];
const PT: &[&str] = &[
    "código de verificação",
    "codigo de verificacao",
    "código de segurança",
    "código de acesso",
    "código de confirmação",
    "senha de uso único",
    "fazer login",
    "iniciar sessão",
    "confirme seu e-mail",
    "verifique seu e-mail",
    "seu código",
    "o seu código",
];
const TR: &[&str] = &[
    "doğrulama kodu",
    "dogrulama kodu",
    "güvenlik kodu",
    "onay kodu",
    "giriş kodu",
    "tek kullanımlık",
    "oturum aç",
    "giriş yap",
    "e-postanızı doğrulayın",
    "e-posta adresinizi onaylayın",
    "kodunuz",
    "doğrulama",
];

/// Promotional phrases: a "code" here is a coupon, not a login code.
const PROMO: &[&str] = &[
    "promo code",
    "promotional code",
    "discount code",
    "coupon",
    "voucher",
    "gift card",
    "referral code",
    "% off",
    "código promocional",
    "cupom",
    "code promo",
    "gutscheincode",
    "rabattcode",
    "indirim kodu",
    "كود خصم",
    "كوبون",
    "رمز ترويجي",
    "invitation",
    "is inviting you",
    "meeting id",
];

/// Words that mark the number next to them as a code (proximity ranking).
/// Also the anchor a number needs before it can be auto-copied.
const CODE_WORDS: &str = "code|codes|otp|pin|passcode|password|código|codigo|kod|kodu|kodunuz|\
    senha|contraseña|passwort|şifre|bestätigungscode|verifizierungscode|sicherheitscode|\
    anmeldecode|einmalcode|einmalpasswort|رمز|كود|الرمز|الكود|كلمة المرور لمرة واحدة|كلمة السر";

const SENDER_HINTS: &[&str] = &["no-reply", "noreply", "security", "account", "verify"];

static VERIFY_RE: LazyLock<Regex> =
    LazyLock::new(|| phrase_regex([EN, AR, ES, FR, DE, PT, TR].concat()));
/// "Your Apple ID Code", "your Instagram code": a possessive, up to three
/// words, then "code". Only used when no listed phrase matched.
static YOUR_CODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\byour\s+(?:\w+\s+){1,3}(?:code|otp)\b").expect("your-code regex")
});
static PROMO_RE: LazyLock<Regex> = LazyLock::new(|| phrase_regex(PROMO.to_vec()));
pub(crate) static CODE_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| phrase_regex(CODE_WORDS.split('|').collect()));

/// Case-insensitive alternation, longest phrase first so overlapping
/// phrases count once. Latin phrases get word boundaries; Arabic ones do
/// not, because Arabic attaches prefixes such as "ل" and "و".
pub(crate) fn phrase_regex(mut phrases: Vec<&str>) -> Regex {
    phrases.sort_by_key(|p| std::cmp::Reverse(p.chars().count()));
    let latin_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() && !is_arabic(c));
    let alternatives: Vec<String> = phrases
        .iter()
        .map(|p| {
            let start = if latin_word(p.chars().next()) {
                r"\b"
            } else {
                ""
            };
            let end = if latin_word(p.chars().next_back()) {
                r"\b"
            } else {
                ""
            };
            format!("{start}{}{end}", regex::escape(p))
        })
        .collect();
    Regex::new(&format!("(?i){}", alternatives.join("|"))).expect("keyword regex")
}

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{FB50}'..='\u{FEFF}')
}

/// Verification score: distinct keywords in the subject weigh 3, in the
/// first 600 characters of the body 1; a no-reply style sender adds 1.
/// Promotional phrases subtract with the same weights.
#[cfg(test)]
pub(crate) fn score(email: &OwnedEmail) -> u32 {
    score_body(
        email,
        &Body::new(email.text.as_deref(), email.html.as_deref()),
    )
}

/// [`score`] with the bodies already rendered.
pub(crate) fn score_body(email: &OwnedEmail, body: &Body) -> u32 {
    let subject = normalize(&email.subject);
    let head: String = body.scoring_text().chars().take(600).collect();
    let positive = 3 * verify_hits(&subject) + verify_hits(&head) + sender_bonus(&email.from_addr);
    let negative = 3 * distinct(&PROMO_RE, &subject) + distinct(&PROMO_RE, &head);
    positive.saturating_sub(negative)
}

/// Distinct listed phrases; failing any, the open-ended "your ... code".
fn verify_hits(text: &str) -> u32 {
    match distinct(&VERIFY_RE, text) {
        0 => u32::from(YOUR_CODE_RE.is_match(text)),
        n => n,
    }
}

fn distinct(re: &Regex, text: &str) -> u32 {
    let found: HashSet<String> = re
        .find_iter(text)
        .map(|m| m.as_str().to_lowercase())
        .collect();
    found.len() as u32
}

fn sender_bonus(from_addr: &str) -> u32 {
    let local = from_addr
        .trim()
        .trim_start_matches('<')
        .split('@')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    u32::from(SENDER_HINTS.contains(&local.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn email(from: &str, subject: &str, text: &str) -> OwnedEmail {
        OwnedEmail {
            from_addr: from.into(),
            subject: subject.into(),
            text: Some(text.into()),
            ..Default::default()
        }
    }

    #[test]
    fn tables_have_at_least_eight_phrases() {
        for table in [EN, AR, ES, FR, DE, PT, TR] {
            assert!(table.len() >= 8);
        }
    }

    #[test]
    fn subject_weighs_three_body_one_sender_one() {
        assert_eq!(score(&email("a@x.com", "Your verification code", "")), 3);
        assert_eq!(score(&email("a@x.com", "Hi", "Your verification code")), 1);
        assert_eq!(score(&email("no-reply@x.com", "Hi", "nothing")), 1);
        assert_eq!(score(&email("no-reply@x.com", "Sign in", "sign in")), 5);
    }

    #[test]
    fn overlapping_phrases_count_once() {
        // "verify your email" must not also count as "verify".
        assert_eq!(score(&email("a@x.com", "Verify your email", "")), 3);
    }

    #[test]
    fn word_boundaries_for_latin_not_arabic() {
        assert_eq!(score(&email("a@x.com", "hotpot", "")), 0);
        assert_eq!(score(&email("a@x.com", "ورمز التحقق", "")), 3);
    }

    #[test]
    fn every_language_scores() {
        for subject in [
            "Your OTP",
            "رمز التحقق",
            "Tu código de verificación",
            "Votre code de vérification",
            "Ihr Bestätigungscode",
            "Seu código de verificação",
            "Doğrulama kodu",
        ] {
            assert!(score(&email("a@x.com", subject, "")) >= 3, "{subject}");
        }
    }

    #[test]
    fn promo_codes_subtract() {
        assert_eq!(score(&email("a@x.com", "Your code: 20% off", "")), 0);
    }
}
