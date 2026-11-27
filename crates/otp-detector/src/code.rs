//! Code candidates: extraction, rejection of look-alike numbers, ranking.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::keywords::{CODE_WORD_RE, VERIFY_RE, phrase_regex};
use crate::parse::{Rendered, normalize, render_html};

/// A surviving code candidate. Higher `score` ranks first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub value: String,
    pub score: u32,
    pub start: usize,
}

#[derive(Debug, PartialEq)]
enum Kind {
    Numeric,
    Alnum,
    Boxes,
}

struct Raw {
    value: String,
    range: Range<usize>,
    kind: Kind,
}

impl Raw {
    fn new(value: String, range: Range<usize>, kind: Kind) -> Self {
        Raw { value, range, kind }
    }
}

fn words(list: &str) -> Regex {
    phrase_regex(list.split('|').collect())
}

static RUN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:[ \-][0-9]+)*").unwrap());
static ALNUM_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Z0-9]{6,8}\b").unwrap());
static PHONE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\+?\(?[0-9](?:\)?[ .\-]?\(?[0-9])*").unwrap());
static LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:https?://|www\.)\S+|[^\s@<>]+@[^\s@<>]+\.[a-z]{2,}").unwrap()
});
static FOOTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    words(
        "unsubscribe|privacy policy|إلغاء الاشتراك|opt out|opt-out|darse de baja|\
         cancelar suscripción|se désabonner|se désinscrire|désinscription|abbestellen|\
         newsletter abmelden|cancelar inscrição|descadastrar|abonelikten çık",
    )
});
static ORDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    words(
        "order|invoice|receipt|tracking|#|№|رقم الطلب|رقم الفاتورة|فاتورة|número de pedido|\
         número do pedido|tu pedido|su pedido|seu pedido|commande|facture|bestellung|\
         bestellnummer|rechnung|factura|fatura|sipariş",
    )
});
static PHONE_WORD_RE: LazyLock<Regex> = LazyLock::new(|| {
    words("call|tel|tel.|fax|whatsapp|hotline|telefon|teléfono|téléphone|telefone|اتصل|هاتف")
});
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    words(
        "january|february|march|april|may|june|july|august|september|october|november|\
         december|jan|feb|mar|apr|jun|jul|aug|sep|sept|oct|nov|dec|\
         يناير|فبراير|مارس|أبريل|ابريل|مايو|يونيو|يوليو|أغسطس|اغسطس|سبتمبر|أكتوبر|اكتوبر|\
         نوفمبر|ديسمبر|enero|febrero|marzo|abril|mayo|junio|julio|agosto|septiembre|octubre|\
         noviembre|diciembre|janvier|février|mars|avril|mai|juin|juillet|août|septembre|\
         octobre|novembre|décembre|januar|februar|märz|juni|juli|oktober|dezember|janeiro|\
         fevereiro|março|maio|junho|julho|setembro|outubro|novembro|dezembro|ocak|şubat|mart|\
         nisan|mayıs|haziran|temmuz|ağustos|eylül|ekim|kasım|aralık|\
         ©|(c)|copyright|year|years|date|dated|edition|since|est.|established|season|today|\
         yesterday|tomorrow|عام|سنة|التاريخ|año|fecha|année|jahr|datum|ano|data|yıl|tarih",
    )
});

const CURRENCY_SYMBOLS: &[&str] = &["$", "€", "£", "¥", "₹", "₺", "﷼", "ج.م", "ر.س", "د.إ"];
/// Lowercase currency codes and names; must not touch another letter.
const CURRENCY_WORDS: &str = "egp sar usd eur gbp aed جنيه ريال دولار";

/// Ranked, de-duplicated candidates. The rendered HTML is used when it
/// yields any; otherwise the plain-text body.
pub(crate) fn candidates(text: Option<&str>, html: Option<&str>) -> Vec<Candidate> {
    if let Some(html) = html {
        let found = from_rendered(&render_html(html));
        if !found.is_empty() {
            return found;
        }
    }
    text.map(|t| {
        from_rendered(&Rendered {
            text: normalize(t),
            ..Rendered::default()
        })
    })
    .unwrap_or_default()
}

fn from_rendered(r: &Rendered) -> Vec<Candidate> {
    let text = r.text.as_str();
    let cutoff = FOOTER_RE.find(text).map_or(text.len(), |m| m.start());
    let mut raw = Vec::new();
    numeric_runs(text, &mut raw);
    alnum_tokens(text, &mut raw);
    digit_boxes(r, &mut raw);
    let context = Context::new(text);
    raw.retain(|c| c.range.end <= cutoff && !context.rejects(text, c));

    let mut scores: Vec<u32> = raw.iter().map(|c| base_score(r, c)).collect();
    let anchors = VERIFY_RE
        .find_iter(&text[..cutoff])
        .chain(CODE_WORD_RE.find_iter(&text[..cutoff]));
    for anchor in anchors {
        let nearest = raw
            .iter()
            .enumerate()
            .map(|(i, c)| (gap(text, &anchor.range(), &c.range), i))
            .filter(|(d, _)| *d <= 40)
            .min();
        if let Some((_, i)) = nearest {
            scores[i] += 2;
        }
    }

    let mut out: Vec<Candidate> = Vec::new();
    for (c, score) in raw.into_iter().zip(scores) {
        match out.iter_mut().find(|o| o.value == c.value) {
            Some(o) => {
                o.score = o.score.max(score);
                o.start = o.start.min(c.range.start);
            }
            None => out.push(Candidate {
                value: c.value,
                score,
                start: c.range.start,
            }),
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score).then(a.start.cmp(&b.start)));
    out
}

/// `\b\d{4,8}\b`, and 2-3 equal digit groups split by one space or dash
/// ("482 913", "4829-1374", "48 29 13") joined into one candidate.
fn numeric_runs(text: &str, out: &mut Vec<Raw>) {
    for m in RUN_RE.find_iter(text) {
        if glued(text, m.start(), m.end()) {
            continue;
        }
        let s = m.as_str();
        // The regex guarantees exactly one separator between digit groups.
        let mut groups: Vec<(usize, &str)> = Vec::new();
        let mut offset = m.start();
        for group in s.split([' ', '-']) {
            groups.push((offset, group));
            offset += group.len() + 1;
        }
        let has_dash = s.contains('-');
        let len = groups[0].1.len();
        let same = groups.iter().all(|g| g.1.len() == len);
        let joinable = same
            && match groups.len() {
                2 => (3..=4).contains(&len),
                3 => len == 2 && !has_dash,
                _ => false,
            };
        if groups.len() == 1 || joinable {
            if (4..=8).contains(&s.chars().filter(char::is_ascii_digit).count()) {
                let value = groups.iter().map(|g| g.1).collect();
                out.push(Raw::new(value, m.range(), Kind::Numeric));
            }
        } else if !has_dash {
            for (start, g) in groups {
                if (4..=8).contains(&g.len()) {
                    let range = start..start + g.len();
                    out.push(Raw::new(g.to_string(), range, Kind::Numeric));
                }
            }
        }
    }
}

/// Whether a digit run is part of a word, an identifier, a decimal, a date
/// or a time.
fn glued(text: &str, start: usize, end: usize) -> bool {
    let mut before = text[..start].chars().rev();
    let mut after = text[end..].chars();
    let (b1, b2) = (before.next(), before.next());
    let (a1, a2) = (after.next(), after.next());
    let joiner = |c: Option<char>| c.is_some_and(|c| ".,/:".contains(c));
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let id = |sep: Option<char>, next: Option<char>| {
        sep.is_some_and(|c| c == '-' || c == '_') && next.is_some_and(char::is_alphanumeric)
    };
    b1.is_some_and(char::is_alphanumeric)
        || a1.is_some_and(|c| c.is_alphanumeric() || c == '%')
        || (joiner(b1) && digit(b2))
        || (joiner(a1) && digit(a2))
        || id(b1, b2)
        || id(a1, a2)
}

/// `[A-Z0-9]{6,8}` with at least one digit and one letter, not part of a
/// longer identifier, path or address.
fn alnum_tokens(text: &str, out: &mut Vec<Raw>) {
    let id_char = |c: char| "-./_=@&?#%+".contains(c);
    for m in ALNUM_RE.find_iter(text) {
        let s = m.as_str();
        if !s.chars().any(|c| c.is_ascii_digit()) || !s.chars().any(|c| c.is_ascii_uppercase()) {
            continue;
        }
        let before = text[..m.start()].chars().next_back();
        let mut after = text[m.end()..].chars();
        let (a1, a2) = (after.next(), after.next());
        if before.is_some_and(id_char)
            || (a1.is_some_and(id_char) && a2.is_some_and(char::is_alphanumeric))
        {
            continue;
        }
        out.push(Raw::new(s.to_string(), m.range(), Kind::Alnum));
    }
}

/// Runs of 4-8 single-digit cells with only whitespace between them.
fn digit_boxes(r: &Rendered, out: &mut Vec<Raw>) {
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for &pos in &r.digit_cells {
        let extends = runs.last().and_then(|run| run.last()).is_some_and(|&prev| {
            prev < pos && r.text[prev + 1..pos].chars().all(char::is_whitespace)
        });
        match runs.last_mut() {
            Some(run) if extends => run.push(pos),
            _ => runs.push(vec![pos]),
        }
    }
    for run in runs.into_iter().filter(|run| (4..=8).contains(&run.len())) {
        let value = run.iter().map(|&p| &r.text[p..p + 1]).collect();
        let range = run[0]..run[run.len() - 1] + 1;
        out.push(Raw::new(value, range, Kind::Boxes));
    }
}

/// Spans of look-alike context, found once per body.
struct Context {
    phones: Vec<Range<usize>>,
    phone_words: Vec<Range<usize>>,
    dates: Vec<Range<usize>>,
    orders: Vec<Range<usize>>,
    links: Vec<Range<usize>>,
}

impl Context {
    fn new(text: &str) -> Self {
        let spans = |re: &Regex| re.find_iter(text).map(|m| m.range()).collect();
        let phones = PHONE_RE
            .find_iter(text)
            .filter(|m| {
                let digits = m.as_str().chars().filter(char::is_ascii_digit).count();
                m.as_str().starts_with('+') || digits >= 10
            })
            .map(|m| m.range())
            .collect();
        Context {
            phones,
            phone_words: spans(&PHONE_WORD_RE),
            dates: spans(&DATE_RE),
            orders: spans(&ORDER_RE),
            links: spans(&LINK_RE),
        }
    }

    /// Year near a date word, price, phone number, order number, or a
    /// number inside a link or address.
    fn rejects(&self, text: &str, c: &Raw) -> bool {
        let r = &c.range;
        let overlaps = |s: &Range<usize>| s.start < r.end && r.start < s.end;
        let near =
            |spans: &[Range<usize>], max: usize| spans.iter().any(|s| gap(text, s, r) <= max);
        let phone_word = self
            .phone_words
            .iter()
            .any(|s| s.end <= r.start && gap(text, s, r) <= 12);
        let year = c.kind != Kind::Alnum
            && c.value.len() == 4
            && (c.value.starts_with("19") || c.value.starts_with("20"))
            && near(&self.dates, 20);
        year || phone_word
            || self.phones.iter().any(overlaps)
            || self.links.iter().any(overlaps)
            || near(&self.orders, 25)
            || next_to_currency(text, r)
    }
}

fn next_to_currency(text: &str, range: &Range<usize>) -> bool {
    let lo = text[..range.start]
        .char_indices()
        .rev()
        .nth(15)
        .map_or(0, |(i, _)| i);
    let before = text[lo..range.start].trim_end().to_lowercase();
    let after: String = text[range.end..].chars().take(16).collect();
    let after = after.trim_start().to_lowercase();
    let letter = |c: Option<char>| c.is_some_and(char::is_alphabetic);
    CURRENCY_SYMBOLS
        .iter()
        .any(|s| before.ends_with(s) || after.starts_with(s))
        || CURRENCY_WORDS.split(' ').any(|w| {
            (before.ends_with(w) && !letter(before[..before.len() - w.len()].chars().next_back()))
                || (after.starts_with(w) && !letter(after[w.len()..].chars().next()))
        })
}

fn base_score(r: &Rendered, c: &Raw) -> u32 {
    let mut score = 1;
    if r.emphasis
        .iter()
        .any(|e| e.start <= c.range.start && c.range.end <= e.end)
    {
        score += 2;
    }
    if c.kind == Kind::Boxes {
        score += 3;
    } else {
        let line_start = r.text[..c.range.start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = r.text[c.range.end..]
            .find('\n')
            .map_or(r.text.len(), |i| c.range.end + i);
        if r.text[line_start..line_end].trim() == &r.text[c.range.clone()] {
            score += 1;
        }
    }
    score
}

/// Characters between two spans; 0 when they overlap.
fn gap(text: &str, a: &Range<usize>, b: &Range<usize>) -> usize {
    if a.end <= b.start {
        text[a.end..b.start].chars().count()
    } else if b.end <= a.start {
        text[b.end..a.start].chars().count()
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<String> {
        candidates(Some(text), None)
            .into_iter()
            .map(|c| c.value)
            .collect()
    }

    #[test]
    fn plain_spaced_dashed_and_alnum() {
        assert_eq!(values("Code: 482913"), ["482913"]);
        assert_eq!(values("Code: 482 913"), ["482913"]);
        assert_eq!(values("Code: 4829-1374"), ["48291374"]);
        assert_eq!(values("Code: 48 29 13"), ["482913"]);
        assert_eq!(values("Use AB12CD now"), ["AB12CD"]);
    }

    #[test]
    fn rejects_look_alikes() {
        assert!(values("Total $4829 or 4829 USD or EGP 5000").is_empty());
        assert!(values("Order 48291 shipped").is_empty());
        assert!(values("Call +20 100 123 4567 or 0100 123 4567").is_empty());
        assert!(values("Call us: 0800 1234").is_empty());
        assert!(values("On 12 March 2026 we updated").is_empty());
        assert!(values("Paid 1234.56 on 27/11/2026 at 10:30").is_empty());
        assert!(values("See https://x.com/v/482913 or a482913@x.com").is_empty());
        assert!(values("Dated 2026-11-27, ref KEY12-AB34CD").is_empty());
        assert!(values("Hi\nUnsubscribe here. Code 482913").is_empty());
        assert!(values("Account ID-482913 or 482913_x").is_empty());
    }

    #[test]
    fn ranks_emphasis_and_keyword_proximity() {
        let html = "<p>Ticket 5521 opened.</p><p>Your code is</p><p><b>482913</b></p>";
        let found = candidates(None, Some(html));
        assert_eq!(found[0].value, "482913");
        assert!(found[0].score >= 2 * found[1].score);
    }

    #[test]
    fn digit_boxes_need_four_to_eight() {
        let html = |n: usize| "<td>7</td>".repeat(n);
        assert_eq!(candidates(None, Some(&html(6)))[0].value, "777777");
        assert!(candidates(None, Some(&html(3))).is_empty());
        assert!(candidates(None, Some(&html(9))).is_empty());
    }

    #[test]
    fn duplicates_merge() {
        assert_eq!(values("Code 482913. Again: 482913"), ["482913"]);
    }
}
