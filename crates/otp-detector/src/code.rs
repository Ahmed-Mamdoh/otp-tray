//! Code candidates: extraction, rejection of look-alike numbers, ranking.
//!
//! Every lookup against context spans is a binary search over sorted,
//! disjoint spans with a bounded distance, so the work stays linear.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::keywords::{CODE_WORD_RE, phrase_regex};
use crate::parse::{Body, Rendered};

/// A surviving code candidate. Higher `score` ranks first. `evidence` means
/// it sits right next to a code word, or is emphasized or boxed: only such
/// a candidate may be auto-copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub value: String,
    pub score: u32,
    pub start: usize,
    pub evidence: bool,
}

#[derive(Debug, PartialEq)]
enum Kind {
    Numeric,
    Alnum,
    /// Letters only, split by one dash into 3-4 letter halves ("LUP-UXJ",
    /// Slack). Kept only with evidence: plain words look the same.
    Letters,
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
static ALNUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z0-9]{2,8}(?:-[A-Z0-9]{2,8})?\b").unwrap());
static YEAR_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[A-Z]+(?:19|20)[0-9]{2}|(?:19|20)[0-9]{2}[A-Z]+)$").unwrap());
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
/// Order phrases that reject any number within 25 chars.
static ORDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    words(
        "order number|order no|order id|order #|your order|invoice|receipt|tracking|№|\
         رقم الطلب|رقم الفاتورة|فاتورة|número de pedido|número do pedido|tu pedido|su pedido|\
         seu pedido|votre commande|numéro de commande|bestellnummer|ihre bestellung|\
         deine bestellung|rechnung|factura|facture|fatura|siparişiniz|sipariş numarası",
    )
});
/// A bare order-like word directly before the number ("Order #48291").
static ORDER_TIGHT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:\b(?:order|invoice|ticket|case|ref|reference|pedido|commande|bestellung|sipariş)|طلب)\s*(?:#|№|no\.?|nr\.?|number|num\.?|id)?\s*[:.]?\s*$",
    )
    .unwrap()
});
/// "ending 4829", "last 4: 4829", "****4829": card and account tails.
static CARD_TAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:\b(?:ending|ends|last\s+(?:four|4)|terminada|terminando|finissant|endend|sonu)(?:\s+(?:in|with|en|por|avec|auf|ile))?|[*•]{2,}|\bx{2,}|المنتهية\s+ب[ـ]?|ينتهي\s+ب[ـ]?)\s*[:#]?\s*$",
    )
    .unwrap()
});
/// A US state code right before a ZIP ("San Francisco, CA 94105"): company
/// addresses in transactional footers that carry no unsubscribe line.
static US_STATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:AL|AK|AZ|AR|CA|CO|CT|DE|DC|FL|GA|HI|ID|IL|IN|IA|KS|KY|LA|ME|MD|MA|MI|MN|MS|MO|MT|NE|NV|NH|NJ|NM|NY|NC|ND|OH|OK|OR|PA|RI|SC|SD|TN|TX|UT|VT|VA|WA|WV|WI|WY|PR)\.?,?\s*$",
    )
    .unwrap()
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
/// Max chars between a code word and the number for it to count as evidence.
const ANCHOR: usize = 24;

/// Ranked, de-duplicated candidates. The rendered HTML is used when it
/// yields any; otherwise the plain-text body.
pub(crate) fn candidates(body: &Body) -> Vec<Candidate> {
    if let Some(html) = &body.html {
        let found = from_rendered(html);
        if !found.is_empty() {
            return found;
        }
    }
    body.text.as_ref().map(from_rendered).unwrap_or_default()
}

fn from_rendered(r: &Rendered) -> Vec<Candidate> {
    let text = r.text.as_str();
    let cutoff = FOOTER_RE.find(text).map_or(text.len(), |m| m.start());
    let mut raw = Vec::new();
    numeric_runs(text, &mut raw);
    alnum_tokens(text, &mut raw);
    digit_boxes(r, &mut raw);
    let ctx = Context::new(text, cutoff);
    raw.retain(|c| c.range.end <= cutoff && !ctx.rejects(text, c));
    raw.sort_by_key(|c| c.range.start);

    let mut scores: Vec<u32> = raw.iter().map(|c| base_score(r, c)).collect();
    for anchor in &ctx.code_words {
        // Only the few candidates around the anchor can be the nearest.
        let i = raw.partition_point(|c| c.range.start < anchor.end);
        let nearest = (i.saturating_sub(2)..(i + 2).min(raw.len()))
            .filter_map(|j| gap(text, anchor, &raw[j].range, 40).map(|d| (d, j)))
            .min();
        if let Some((_, j)) = nearest {
            scores[j] += 2;
        }
    }

    let mut out: Vec<Candidate> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (c, score) in raw.into_iter().zip(scores) {
        let evidence = c.kind == Kind::Boxes
            || r.emphasized(&c.range)
            || near(text, &ctx.code_words, &c.range, ANCHOR);
        if c.kind == Kind::Letters && !evidence {
            continue;
        }
        match seen.get(&c.value) {
            Some(&i) => {
                let o = &mut out[i];
                o.score = o.score.max(score);
                o.evidence |= evidence;
            }
            None => {
                seen.insert(c.value.clone(), out.len());
                let start = c.range.start;
                out.push(Candidate {
                    value: c.value,
                    score,
                    start,
                    evidence,
                });
            }
        }
    }
    // A mail with an unsubscribe footer is a newsletter or notice: a bare
    // number in it with no code word, emphasis or boxes is not a code.
    if cutoff < text.len() {
        out.retain(|c| c.evidence);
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

/// `[A-Z0-9]{6,8}`, possibly split by one dash into balanced halves
/// ("AB12-CD"), with at least
/// one digit and one letter, not part of a longer identifier, path or
/// address.
fn alnum_tokens(text: &str, out: &mut Vec<Raw>) {
    let id_char = |c: char| "-./_=@&?#%+".contains(c);
    for m in ALNUM_RE.find_iter(text) {
        let value: String = m.as_str().chars().filter(|&c| c != '-').collect();
        // Dashed halves are balanced ("AB12-CD"), unlike "ID-482913".
        let balanced = m
            .as_str()
            .split_once('-')
            .is_none_or(|(x, y)| x.len().abs_diff(y.len()) <= 2);
        if !balanced
            || !(6..=8).contains(&value.len())
            || !value.chars().any(|c| c.is_ascii_uppercase())
        {
            continue;
        }
        let has_digit = value.chars().any(|c| c.is_ascii_digit());
        let letter_halves = m.as_str().split_once('-').is_some_and(|(x, y)| {
            [x, y]
                .iter()
                .all(|h| (3..=4).contains(&h.len()) && h.chars().all(|c| c.is_ascii_uppercase()))
        });
        if !has_digit && !letter_halves {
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
        let kind = if has_digit {
            Kind::Alnum
        } else {
            Kind::Letters
        };
        out.push(Raw::new(value, m.range(), kind));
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

/// Sorted, disjoint spans of context, found once per body.
struct Context {
    code_words: Vec<Range<usize>>,
    phones: Vec<Range<usize>>,
    phone_words: Vec<Range<usize>>,
    dates: Vec<Range<usize>>,
    orders: Vec<Range<usize>>,
    links: Vec<Range<usize>>,
}

impl Context {
    fn new(text: &str, cutoff: usize) -> Self {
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
            code_words: CODE_WORD_RE
                .find_iter(&text[..cutoff])
                .map(|m| m.range())
                .collect(),
            phones,
            phone_words: spans(&PHONE_WORD_RE),
            dates: spans(&DATE_RE),
            orders: spans(&ORDER_RE),
            links: spans(&LINK_RE),
        }
    }

    /// Years, prices, phone numbers, order numbers, and numbers inside a
    /// link or address.
    fn rejects(&self, text: &str, c: &Raw) -> bool {
        let r = &c.range;
        let is_year = |v: &str| v.len() == 4 && (v.starts_with("19") || v.starts_with("20"));
        let year = match c.kind {
            // A bare year is only kept when a code word vouches for it.
            Kind::Numeric | Kind::Boxes => {
                is_year(&c.value)
                    && (near(text, &self.dates, r, 20) || !near(text, &self.code_words, r, ANCHOR))
            }
            Kind::Alnum => YEAR_TAG_RE.is_match(&c.value),
            Kind::Letters => false,
        };
        year || near_before(text, &self.phone_words, r, 12)
            || overlaps(&self.phones, r)
            || overlaps(&self.links, r)
            || near(text, &self.orders, r, 25)
            || ORDER_TIGHT_RE.is_match(prefix(text, r.start, 40))
            || CARD_TAIL_RE.is_match(prefix(text, r.start, 40))
            || us_zip(text, c)
            || next_to_currency(text, r)
    }
}

/// A 5-digit ZIP (or ZIP+4, read as its first five digits) after a state
/// code. Only plain numeric runs: boxes are always a code.
fn us_zip(text: &str, c: &Raw) -> bool {
    c.kind == Kind::Numeric
        && c.value.len() == 5
        && US_STATE_RE.is_match(prefix(text, c.range.start, 8))
}

/// Up to `max_chars` chars of `text` ending at byte `end`.
fn prefix(text: &str, end: usize, max_chars: usize) -> &str {
    let lo = text[..end]
        .char_indices()
        .rev()
        .nth(max_chars - 1)
        .map_or(0, |(i, _)| i);
    &text[lo..end]
}

fn next_to_currency(text: &str, range: &Range<usize>) -> bool {
    let before = prefix(text, range.start, 16).trim_end().to_lowercase();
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
    if r.emphasized(&c.range) {
        score += 2;
    }
    if c.kind == Kind::Boxes {
        score += 3;
    } else if own_line(&r.text, &c.range) {
        score += 1;
    }
    score
}

/// Whether only spaces separate the span from the line breaks around it.
fn own_line(text: &str, r: &Range<usize>) -> bool {
    let blank = [' ', '\t', '\r'];
    let before = text[..r.start].trim_end_matches(blank);
    let after = text[r.end..].trim_start_matches(blank);
    (before.is_empty() || before.ends_with('\n')) && (after.is_empty() || after.starts_with('\n'))
}

/// Chars between two spans (0 when they overlap), or `None` beyond `max`.
fn gap(text: &str, a: &Range<usize>, b: &Range<usize>, max: usize) -> Option<usize> {
    let (lo, hi) = if a.end <= b.start {
        (a.end, b.start)
    } else if b.end <= a.start {
        (b.end, a.start)
    } else {
        return Some(0);
    };
    // A char is at most 4 bytes, so a wider byte gap is over `max` chars.
    if hi - lo > 4 * max {
        return None;
    }
    let chars = text[lo..hi].chars().count();
    (chars <= max).then_some(chars)
}

/// Whether a span in sorted, disjoint `spans` is within `max` chars of `r`.
fn near(text: &str, spans: &[Range<usize>], r: &Range<usize>, max: usize) -> bool {
    let reach = 4 * max;
    let first = spans.partition_point(|s| s.end + reach < r.start);
    spans[first..]
        .iter()
        .take_while(|s| s.start <= r.end + reach)
        .any(|s| gap(text, s, r, max).is_some())
}

/// [`near`], counting only spans that end before `r` starts.
fn near_before(text: &str, spans: &[Range<usize>], r: &Range<usize>, max: usize) -> bool {
    let first = spans.partition_point(|s| s.end + 4 * max < r.start);
    spans[first..]
        .iter()
        .take_while(|s| s.end <= r.start)
        .any(|s| gap(text, s, r, max).is_some())
}

fn overlaps(spans: &[Range<usize>], r: &Range<usize>) -> bool {
    let i = spans.partition_point(|s| s.end <= r.start);
    spans.get(i).is_some_and(|s| s.start < r.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<String> {
        candidates(&Body::new(Some(text), None))
            .into_iter()
            .map(|c| c.value)
            .collect()
    }

    fn html_candidates(html: &str) -> Vec<Candidate> {
        candidates(&Body::new(None, Some(html)))
    }

    #[test]
    fn plain_spaced_dashed_and_alnum() {
        assert_eq!(values("Code: 482913"), ["482913"]);
        assert_eq!(values("Code: 482 913"), ["482913"]);
        assert_eq!(values("Code: 4829-1374"), ["48291374"]);
        assert_eq!(values("Code: 48 29 13"), ["482913"]);
        assert_eq!(values("Use AB12CD now"), ["AB12CD"]);
        assert_eq!(values("Use AB12-CD now"), ["AB12CD"]);
    }

    #[test]
    fn rejects_look_alikes() {
        assert!(values("Total $4829 or 4829 USD or EGP 5000").is_empty());
        assert!(values("Order 48291 shipped. Order #55120. Order no. 77310").is_empty());
        assert!(values("Your order is on its way: 48291").is_empty());
        assert!(values("Call +20 100 123 4567 or 0100 123 4567").is_empty());
        assert!(values("Call us: 0800 1234").is_empty());
        assert!(values("On 12 March 2026 we updated").is_empty());
        assert!(values("Paid 1234.56 on 27/11/2026 at 10:30").is_empty());
        assert!(values("See https://x.com/v/482913 or a482913@x.com").is_empty());
        assert!(values("Dated 2026-11-27, ref KEY12-AB34CD, key AB12-CD34-EF56").is_empty());
        assert!(values("Hi\nUnsubscribe here. Code 482913").is_empty());
        assert!(values("Account ID-482913 or 482913_x").is_empty());
        assert!(values("Sent 2026. Promo MAY2026 or 2026SALE").is_empty());
        assert_eq!(
            values("Slack, 500 Howard St, San Francisco, CA 94105"),
            Vec::<String>::new()
        );
        assert!(values("Austin TX 78701-1234").is_empty());
    }

    #[test]
    fn letter_only_dashed_codes_need_evidence() {
        assert_eq!(values("Your confirmation code: LUP-UXJ"), ["LUPUXJ"]);
        assert!(html_candidates("<p>Enter this:</p><p><b>LUP-UXJ</b></p>")[0].evidence);
        // Without a code word or emphasis, a dashed word pair is not a code.
        assert!(values("Read our FAQ-HELP page or OPT-OUT").is_empty());
        // Only 3-4 letter halves; no undashed letter runs.
        assert!(values("Your code: SIGN-UP or VERIFY").is_empty());
    }

    #[test]
    fn zip_rule_keeps_real_codes() {
        // A state-like word that is not right before the number is ignored.
        assert_eq!(values("Your CA code is: 94105"), ["94105"]);
        assert_eq!(values("Code: 482913, CA"), ["482913"]);
    }

    #[test]
    fn keeps_anchored_year_shaped_code() {
        assert_eq!(values("Your code is 2047"), ["2047"]);
    }

    #[test]
    fn evidence_needs_code_word_or_emphasis() {
        let found = |t: &str| candidates(&Body::new(Some(t), None))[0].evidence;
        assert!(found("Your code is 482913"));
        assert!(!found("We saw a sign-in near 1234 Main St"));
        assert!(html_candidates("<p>Enter <b>482913</b></p>")[0].evidence);
    }

    #[test]
    fn ranks_emphasis_and_keyword_proximity() {
        let found =
            html_candidates("<p>Room 5521 booked.</p><p>Your code is</p><p><b>482913</b></p>");
        assert_eq!(found[0].value, "482913");
        assert!(found[0].score >= 2 * found[1].score);
    }

    #[test]
    fn digit_boxes_need_four_to_eight() {
        let html = |n: usize| "<td>7</td>".repeat(n);
        assert_eq!(html_candidates(&html(6))[0].value, "777777");
        assert!(html_candidates(&html(3)).is_empty());
        assert!(html_candidates(&html(9)).is_empty());
    }

    #[test]
    fn duplicates_merge() {
        assert_eq!(values("Code 482913. Again: 482913"), ["482913"]);
    }

    #[test]
    fn gap_is_bounded_and_counts_chars() {
        let text = "ab   ٤٤cd";
        assert_eq!(gap(text, &(0..2), &(9..11), 10), Some(5));
        assert_eq!(gap(text, &(0..2), &(9..11), 4), None);
        assert_eq!(gap(text, &(0..4), &(2..6), 0), Some(0));
    }
}
