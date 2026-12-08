//! mIRC formatting codes, links and mentions.

use std::ops::Range;

use linkify::{LinkFinder, LinkKind};
use url::Url;

use crate::casemap::CaseMapping;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrcColor {
    /// mIRC palette index 0–98.
    Index(u8),
    Rgb(u8, u8, u8),
}

/// A styled byte range of the stripped text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub mono: bool,
    pub reverse: bool,
    pub fg: Option<IrcColor>,
    pub bg: Option<IrcColor>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    mono: bool,
    reverse: bool,
    fg: Option<IrcColor>,
    bg: Option<IrcColor>,
}

impl Style {
    fn span(self, range: Range<usize>) -> Span {
        Span {
            range,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strike: self.strike,
            mono: self.mono,
            reverse: self.reverse,
            fg: self.fg,
            bg: self.bg,
        }
    }
}

/// Strips mIRC control codes. Returns the plain text and the spans that carry a style.
pub fn parse(text: &str) -> (String, Vec<Span>) {
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut cur = Style::default();
    let mut open = Style::default();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        match b {
            0x02 => cur.bold = !cur.bold,
            0x1d => cur.italic = !cur.italic,
            0x1f => cur.underline = !cur.underline,
            0x1e => cur.strike = !cur.strike,
            0x11 => cur.mono = !cur.mono,
            0x16 => cur.reverse = !cur.reverse,
            0x0f => cur = Style::default(),
            0x03 => match index_color(bytes, &mut i) {
                None => (cur.fg, cur.bg) = (None, None),
                Some(fg) => {
                    cur.fg = fg;
                    if bytes.get(i) == Some(&b',') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                        cur.bg = index_color(bytes, &mut i).flatten();
                    }
                }
            },
            0x04 => match rgb_color(bytes, &mut i) {
                None => (cur.fg, cur.bg) = (None, None),
                Some(fg) => {
                    cur.fg = Some(fg);
                    if bytes.get(i) == Some(&b',') {
                        let mut j = i + 1;
                        if let Some(bg) = rgb_color(bytes, &mut j) {
                            cur.bg = Some(bg);
                            i = j;
                        }
                    }
                }
            },
            _ => {
                let end = bytes[i..].iter().position(is_control).map_or(bytes.len(), |p| i + p);
                if cur != open {
                    if open != Style::default() && start < out.len() {
                        spans.push(open.span(start..out.len()));
                    }
                    open = cur;
                    start = out.len();
                }
                out.push_str(&text[i - 1..end]);
                i = end;
            }
        }
    }
    if open != Style::default() && start < out.len() {
        spans.push(open.span(start..out.len()));
    }
    (out, spans)
}

fn is_control(b: &u8) -> bool {
    matches!(b, 0x02 | 0x03 | 0x04 | 0x0f | 0x11 | 0x16 | 0x1d | 0x1e | 0x1f)
}

/// 1–2 digits after `\x03`. `None` = no digits; `Some(None)` = 99 (default color).
fn index_color(bytes: &[u8], i: &mut usize) -> Option<Option<IrcColor>> {
    let digits = bytes[*i..].iter().take(2).take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let value = bytes[*i..*i + digits].iter().fold(0u8, |n, d| n * 10 + (d - b'0'));
    *i += digits;
    Some((value != 99).then_some(IrcColor::Index(value)))
}

/// Six hex digits after `\x04` or a comma.
fn rgb_color(bytes: &[u8], i: &mut usize) -> Option<IrcColor> {
    let hex = bytes.get(*i..*i + 6)?;
    if !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let value = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
    *i += 6;
    Some(IrcColor::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

/// http/https links with their byte ranges.
pub fn links(stripped: &str) -> Vec<(Range<usize>, Url)> {
    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url]);
    finder
        .links(stripped)
        .filter_map(|link| {
            let url = Url::parse(link.as_str()).ok()?;
            matches!(url.scheme(), "http" | "https").then(|| (link.start()..link.end(), url))
        })
        .collect()
}

/// True when `nick` appears in `stripped` as a whole word.
pub fn mentions(stripped: &str, nick: &str, cm: CaseMapping) -> bool {
    if nick.is_empty() {
        return false;
    }
    // Folding maps ASCII to ASCII only, so byte offsets stay valid.
    let text = cm.fold(stripped);
    let nick = cm.fold(nick);
    let word_char = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || "[]\\`^_-{|}".contains(c));
    text.match_indices(&nick).any(|(at, _)| {
        !word_char(text[..at].chars().next_back()) && !word_char(text[at + nick.len()..].chars().next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(range: Range<usize>) -> Span {
        Style::default().span(range)
    }

    #[test]
    fn strips_codes() {
        let (text, spans) = parse("\x02b\x02 \x0304,01red");
        assert_eq!(text, "b red");
        assert_eq!(
            spans,
            [
                Span { bold: true, ..style(0..1) },
                Span { fg: Some(IrcColor::Index(4)), bg: Some(IrcColor::Index(1)), ..style(2..5) },
            ]
        );
    }

    #[test]
    fn colors() {
        let (text, spans) = parse("\x0304,05a\x0399b\x03c");
        assert_eq!(text, "abc");
        assert_eq!(
            spans,
            [
                Span { fg: Some(IrcColor::Index(4)), bg: Some(IrcColor::Index(5)), ..style(0..1) },
                Span { bg: Some(IrcColor::Index(5)), ..style(1..2) },
            ]
        );
        let (text, spans) = parse("\x04ff0000hé\x0f!");
        assert_eq!(text, "hé!");
        assert_eq!(spans, [Span { fg: Some(IrcColor::Rgb(255, 0, 0)), ..style(0..3) }]);
        let (text, spans) = parse("\x034,x");
        assert_eq!(text, ",x");
        assert_eq!(spans, [Span { fg: Some(IrcColor::Index(4)), ..style(0..2) }]);
    }

    #[test]
    fn finds_links() {
        let found = links("see https://img.test/a.png, or ftp://x/y");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 4..26);
        assert_eq!(found[0].1.as_str(), "https://img.test/a.png");
    }

    #[test]
    fn whole_word_mentions() {
        let cm = CaseMapping::Rfc1459;
        assert!(mentions("hey Bob[a], hi", "bob{a}", cm));
        assert!(mentions("bob: hi", "bob", cm));
        assert!(!mentions("bobby hi", "bob", cm));
        assert!(!mentions("bob_ hi", "bob", cm));
        assert!(mentions("é bob é", "bob", cm));
    }
}
