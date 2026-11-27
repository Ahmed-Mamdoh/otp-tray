//! RFC 822 parsing, text normalization, and HTML-to-text rendering.

use std::borrow::Cow;
use std::ops::Range;

use mail_parser::{MessageParser, PartKind};
use tl::{Node, NodeHandle, Parser};

use crate::OwnedEmail;

/// Parses a raw message, keeping the first text/plain and text/html bodies.
pub fn parse_rfc822(raw: &[u8]) -> Option<OwnedEmail> {
    let message = MessageParser::new().parse(raw)?;
    let mailbox = message.from().and_then(|list| list.first());
    let text = message
        .text_body()
        .find(|part| matches!(part.kind(), PartKind::Text))
        .and_then(|part| part.text())
        .map(Cow::into_owned);
    let html = message
        .html_body()
        .find(|part| matches!(part.kind(), PartKind::Html))
        .and_then(|part| part.text())
        .map(Cow::into_owned);
    Some(OwnedEmail {
        from_name: mailbox.and_then(|m| m.name()).map(str::to_string),
        from_addr: mailbox
            .and_then(|m| m.address())
            .unwrap_or_default()
            .to_string(),
        subject: message.subject().unwrap_or_default().to_string(),
        text,
        html,
    })
}

/// Maps Arabic-Indic, Eastern Arabic-Indic and full-width digits to ASCII,
/// exotic spaces to ' ', and drops zero-width and bidi control characters.
pub(crate) fn normalize(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\u{0660}'..='\u{0669}' => digit(c as u32 - 0x0660),
            '\u{06F0}'..='\u{06F9}' => digit(c as u32 - 0x06F0),
            '\u{FF10}'..='\u{FF19}' => digit(c as u32 - 0xFF10),
            '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => {
                Some(' ')
            }
            '\u{00AD}' | '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' => None,
            '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' => None,
            _ => Some(c),
        })
        .collect()
}

fn digit(n: u32) -> Option<char> {
    char::from_digit(n, 10)
}

/// Input beyond this many bytes per body is ignored: codes sit near the top,
/// and the cap bounds the work on huge mails.
const MAX_INPUT: usize = 256 * 1024;

pub(crate) fn capped(s: &str) -> &str {
    let mut end = s.len().min(MAX_INPUT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Both bodies, capped, normalized and (for HTML) rendered once.
#[derive(Debug, Default)]
pub(crate) struct Body {
    pub html: Option<Rendered>,
    pub text: Option<Rendered>,
}

impl Body {
    pub(crate) fn new(text: Option<&str>, html: Option<&str>) -> Self {
        Body {
            html: html.map(|h| render_html(capped(h))),
            text: text.map(|t| Rendered {
                text: normalize(capped(t)),
                ..Rendered::default()
            }),
        }
    }

    /// The text used for keyword scoring: the rendered HTML when it has
    /// text, else the plain-text part.
    pub(crate) fn scoring_text(&self) -> &str {
        let html = self.html.as_ref().map(|r| r.text.as_str());
        match html.filter(|t| !t.trim().is_empty()) {
            Some(t) => t,
            None => self.text.as_ref().map_or("", |r| r.text.as_str()),
        }
    }
}

/// HTML rendered to normalized text. Ranges and positions are byte offsets
/// into `text`.
#[derive(Debug, Default)]
pub(crate) struct Rendered {
    pub text: String,
    /// Text inside `<b>`, `<strong>`, or a font size of at least 20px:
    /// the outermost such ranges, sorted and disjoint.
    pub emphasis: Vec<Range<usize>>,
    /// Position of the digit of each `<td>`/`<span>`/`<div>` whose whole
    /// text is one digit, in document order.
    pub digit_cells: Vec<usize>,
}

const MAX_DEPTH: usize = 256;
const SKIP: &[&str] = &["head", "title", "style", "script", "template", "noscript"];
/// Elements rendered on their own lines.
const BLOCK: &str = "address article aside blockquote body center dd div dl dt figcaption figure \
    footer form h1 h2 h3 h4 h5 h6 header hr html li main nav ol p pre section table tbody \
    tfoot thead tr ul";

/// Converts HTML to text, keeping block boundaries as newlines and table
/// cells apart with a space.
pub(crate) fn render_html(html: &str) -> Rendered {
    let mut out = Rendered::default();
    let Ok(dom) = tl::parse(html, tl::ParserOptions::default()) else {
        return out;
    };
    let parser = dom.parser();
    for handle in dom.children() {
        walk(*handle, parser, &mut out, 0);
    }
    // Elements nest or are disjoint, so the outermost ranges cover the rest.
    out.emphasis
        .sort_by_key(|e| (e.start, std::cmp::Reverse(e.end)));
    let mut outermost: Vec<Range<usize>> = Vec::new();
    for e in out.emphasis.drain(..) {
        if outermost.last().is_none_or(|o| e.start >= o.end) {
            outermost.push(e);
        }
    }
    out.emphasis = outermost;
    out
}

impl Rendered {
    /// Whether `r` lies inside one emphasized range.
    pub(crate) fn emphasized(&self, r: &Range<usize>) -> bool {
        let i = self.emphasis.partition_point(|e| e.start <= r.start);
        i > 0 && r.end <= self.emphasis[i - 1].end
    }
}

fn walk(handle: NodeHandle, parser: &Parser, out: &mut Rendered, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let Some(node) = handle.get(parser) else {
        return;
    };
    let tag = match node {
        Node::Raw(bytes) => {
            push_text(&mut out.text, &bytes.as_utf8_str());
            return;
        }
        Node::Comment(_) => return,
        Node::Tag(tag) => tag,
    };
    let name = tag.name().as_utf8_str().to_ascii_lowercase();
    let name = name.as_str();
    if SKIP.contains(&name) {
        return;
    }
    if name == "br" {
        out.text.push('\n');
        return;
    }
    let block = BLOCK.split_ascii_whitespace().any(|b| b == name);
    let cell = matches!(name, "td" | "th");
    separate(&mut out.text, block, cell);
    let start = out.text.len();
    for child in tag.children().top().iter() {
        walk(*child, parser, out, depth + 1);
    }
    let end = out.text.len();
    if end > start && is_emphasized(tag, name) {
        out.emphasis.push(start..end);
    }
    if matches!(name, "td" | "span" | "div")
        && let Some(pos) = single_digit(&out.text, start, end)
        && out.digit_cells.last() != Some(&pos)
    {
        out.digit_cells.push(pos);
    }
    separate(&mut out.text, block, cell);
}

fn separate(text: &mut String, block: bool, cell: bool) {
    let last = text.chars().next_back();
    if block && last.is_some_and(|c| c != '\n') {
        text.push('\n');
    } else if cell && last.is_some_and(|c| !c.is_whitespace()) {
        text.push(' ');
    }
}

/// Appends decoded, normalized text with whitespace runs collapsed.
fn push_text(text: &mut String, raw: &str) {
    for c in normalize(&decode_entities(raw)).chars() {
        if c.is_whitespace() {
            if text.chars().next_back().is_some_and(|l| !l.is_whitespace()) {
                text.push(' ');
            }
        } else {
            text.push(c);
        }
    }
}

fn single_digit(text: &str, start: usize, end: usize) -> Option<usize> {
    let mut chars = text[start..end]
        .char_indices()
        .filter(|(_, c)| !c.is_whitespace());
    match (chars.next(), chars.next()) {
        (Some((i, c)), None) if c.is_ascii_digit() => Some(start + i),
        _ => None,
    }
}

fn is_emphasized(tag: &tl::HTMLTag, name: &str) -> bool {
    if matches!(name, "b" | "strong") {
        return true;
    }
    let attr = |key: &str| {
        tag.attributes()
            .get(key)
            .flatten()
            .map(|v| v.as_utf8_str().to_ascii_lowercase())
    };
    if name == "font"
        && let Some(size) = attr("size")
        && size.trim().parse::<u32>().is_ok_and(|s| s >= 5)
    {
        return true;
    }
    attr("style").is_some_and(|style| large_font(&style))
}

/// Whether a lowercased inline style sets a font size of at least 20px.
fn large_font(style: &str) -> bool {
    style.match_indices("font-size").any(|(i, _)| {
        let rest = style[i + "font-size".len()..].trim_start();
        let Some(rest) = rest.strip_prefix(':') else {
            return false;
        };
        let rest = rest.trim_start();
        let num_len = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let Ok(value) = rest[..num_len].parse::<f32>() else {
            return false;
        };
        let px = match rest[num_len..].trim_start() {
            u if u.starts_with("px") => value,
            u if u.starts_with("pt") => value * 4.0 / 3.0,
            u if u.starts_with("em") || u.starts_with("rem") => value * 16.0,
            _ => return false,
        };
        px >= 20.0
    })
}

const ENTITIES: &[(&str, &str)] = &[
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", "\u{00A0}"),
    ("ensp", " "),
    ("emsp", " "),
    ("thinsp", " "),
    ("zwnj", "\u{200C}"),
    ("zwj", "\u{200D}"),
    ("shy", "\u{00AD}"),
    ("copy", "©"),
    ("reg", "®"),
    ("trade", "™"),
    ("euro", "€"),
    ("pound", "£"),
    ("yen", "¥"),
    ("cent", "¢"),
    ("dollar", "$"),
    ("num", "#"),
    ("hellip", "…"),
    ("mdash", "—"),
    ("ndash", "–"),
    ("lsquo", "‘"),
    ("rsquo", "’"),
    ("ldquo", "“"),
    ("rdquo", "”"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("middot", "·"),
    ("bull", "•"),
    ("aacute", "á"),
    ("agrave", "à"),
    ("acirc", "â"),
    ("atilde", "ã"),
    ("auml", "ä"),
    ("ccedil", "ç"),
    ("eacute", "é"),
    ("egrave", "è"),
    ("ecirc", "ê"),
    ("iacute", "í"),
    ("icirc", "î"),
    ("ntilde", "ñ"),
    ("oacute", "ó"),
    ("ocirc", "ô"),
    ("otilde", "õ"),
    ("ouml", "ö"),
    ("uacute", "ú"),
    ("uuml", "ü"),
    ("szlig", "ß"),
    ("Eacute", "É"),
    ("Uuml", "Ü"),
    ("Ouml", "Ö"),
    ("Auml", "Ä"),
];

/// Decodes numeric and common named character references.
pub(crate) fn decode_entities(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let semi = rest[1..].find(';').map(|j| j + 1).filter(|&j| j <= 10);
        let decoded = semi.and_then(|j| decode_one(&rest[1..j]).map(|d| (d, j)));
        match decoded {
            Some((text, j)) => {
                out.push_str(&text);
                rest = &rest[j + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn decode_one(name: &str) -> Option<String> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code).map(String::from);
    }
    ENTITIES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_arabic_digits_and_spaces() {
        assert_eq!(normalize("٤٨٢\u{00A0}۹۱۳\u{200B}"), "482 913");
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(
            decode_entities("a&amp;b&nbsp;&#52;&#x38; &bogus; &"),
            "a&b\u{00A0}48 &bogus; &"
        );
    }

    #[test]
    fn renders_blocks_cells_and_skips_style() {
        let r = render_html(
            "<html><head><style>p{font-size:30px}</style></head>\
             <body><p>Hello</p><p>World <b>482913</b></p>\
             <table><tr><td>a</td><td>b</td></tr></table></body></html>",
        );
        assert_eq!(r.text.trim(), "Hello\nWorld 482913\na b");
        let bold = r.emphasis.first().cloned().expect("emphasis");
        assert_eq!(&r.text[bold], "482913");
    }

    #[test]
    fn records_digit_cells_once_when_nested() {
        let r = render_html("<td><span>4</span></td><td>8</td><div>x</div>");
        assert_eq!(r.digit_cells.len(), 2);
    }

    #[test]
    fn large_font_units() {
        assert!(large_font("color:red; font-size: 24px"));
        assert!(large_font("font-size:16pt"));
        assert!(!large_font("font-size:14px"));
        assert!(!large_font("font-weight:bold"));
    }

    #[test]
    fn parses_multipart_message() {
        let raw = concat!(
            "From: Netflix <info@account.netflix.com>\r\n",
            "Subject: =?utf-8?q?Your_sign-in_code?=\r\n",
            "Content-Type: multipart/alternative; boundary=\"b\"\r\n",
            "\r\n",
            "--b\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "Your code is 482913\r\n",
            "--b\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "\r\n",
            "<p>Your code is <b>482913</b></p>\r\n",
            "--b--\r\n",
        );
        let e = parse_rfc822(raw.as_bytes()).expect("parsed");
        assert_eq!(e.from_name.as_deref(), Some("Netflix"));
        assert_eq!(e.from_addr, "info@account.netflix.com");
        assert_eq!(e.subject, "Your sign-in code");
        assert!(e.text.as_deref().unwrap().contains("482913"));
        assert!(e.html.as_deref().unwrap().contains("<b>482913</b>"));
    }

    #[test]
    fn text_only_message_has_no_html() {
        let raw = "From: a@b.com\r\nSubject: Hi\r\n\r\nJust text\r\n";
        let e = parse_rfc822(raw.as_bytes()).expect("parsed");
        assert_eq!(e.html, None);
        assert_eq!(e.text.as_deref().map(str::trim), Some("Just text"));
    }
}
