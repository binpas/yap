//! IRC message lines (RFC 1459 framing with IRCv3 message tags).

use std::fmt;

/// Lines longer than this are dropped by every reader.
pub const MAX_LINE_BYTES: usize = 16 * 1024;

const MAX_PARAMS: usize = 15;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub tags: Vec<(String, Option<String>)>,
    pub source: Option<Source>,
    pub command: String,
    pub params: Vec<String>,
}

/// The `:prefix` of a line. A server name goes in `nick`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub nick: String,
    pub user: Option<String>,
    pub host: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Empty,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Empty => f.write_str("empty line or no command"),
        }
    }
}

impl std::error::Error for ParseError {}

impl Source {
    pub fn parse(text: &str) -> Source {
        let (rest, host) = match text.split_once('@') {
            Some((rest, host)) => (rest, Some(host.to_string())),
            None => (text, None),
        };
        let (nick, user) = match rest.split_once('!') {
            Some((nick, user)) => (nick.to_string(), Some(user.to_string())),
            None => (rest.to_string(), None),
        };
        Source { nick, user, host }
    }

    pub fn user_host(&self) -> Option<String> {
        match (&self.user, &self.host) {
            (Some(u), Some(h)) => Some(format!("{u}@{h}")),
            _ => None,
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.nick)?;
        if let Some(user) = &self.user {
            write!(f, "!{user}")?;
        }
        if let Some(host) = &self.host {
            write!(f, "@{host}")?;
        }
        Ok(())
    }
}

impl Message {
    pub fn new(command: &str, params: impl IntoIterator<Item = impl Into<String>>) -> Message {
        Message {
            tags: Vec::new(),
            source: None,
            command: command.to_ascii_uppercase(),
            params: params.into_iter().map(Into::into).collect(),
        }
    }

    pub fn parse(line: &str) -> Result<Message, ParseError> {
        let mut rest = line.trim_end_matches(['\r', '\n']).trim_start_matches(' ');
        let mut tags = Vec::new();
        if let Some(stripped) = rest.strip_prefix('@') {
            let (raw, after) = stripped.split_once(' ').unwrap_or((stripped, ""));
            for tag in raw.split(';').filter(|t| !t.is_empty()) {
                match tag.split_once('=') {
                    Some((key, value)) => tags.push((key.to_string(), Some(unescape_tag(value)))),
                    None => tags.push((tag.to_string(), None)),
                }
            }
            rest = after.trim_start_matches(' ');
        }
        let mut source = None;
        if let Some(stripped) = rest.strip_prefix(':') {
            let (raw, after) = stripped.split_once(' ').unwrap_or((stripped, ""));
            source = Some(Source::parse(raw));
            rest = after.trim_start_matches(' ');
        }
        let (command, mut rest) = rest.split_once(' ').unwrap_or((rest, ""));
        if command.is_empty() {
            return Err(ParseError::Empty);
        }
        let mut params = Vec::new();
        loop {
            rest = rest.trim_start_matches(' ');
            if rest.is_empty() {
                break;
            }
            if params.len() == MAX_PARAMS - 1 {
                params.push(rest.strip_prefix(':').unwrap_or(rest).to_string());
                break;
            }
            if let Some(trailing) = rest.strip_prefix(':') {
                params.push(trailing.to_string());
                break;
            }
            let (param, after) = rest.split_once(' ').unwrap_or((rest, ""));
            params.push(param.to_string());
            rest = after;
        }
        Ok(Message { tags, source, command: command.to_ascii_uppercase(), params })
    }

    /// The line without CRLF. CR, LF and NUL in parameters become spaces, so a
    /// parameter can never start a second command.
    pub fn to_line(&self) -> String {
        let mut out = String::new();
        if !self.tags.is_empty() {
            out.push('@');
            for (i, (key, value)) in self.tags.iter().enumerate() {
                if i > 0 {
                    out.push(';');
                }
                out.push_str(&clean(key));
                if let Some(value) = value {
                    out.push('=');
                    escape_tag(value, &mut out);
                }
            }
            out.push(' ');
        }
        if let Some(source) = &self.source {
            out.push(':');
            out.push_str(&clean(&source.to_string()));
            out.push(' ');
        }
        out.push_str(&clean(&self.command));
        let last = self.params.len().saturating_sub(1);
        for (i, param) in self.params.iter().enumerate() {
            out.push(' ');
            let param = clean(param);
            if i == last && (param.is_empty() || param.contains(' ') || param.starts_with(':')) {
                out.push(':');
            }
            out.push_str(&param);
        }
        out
    }

    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.as_deref())
    }

    pub fn param(&self, ix: usize) -> &str {
        self.params.get(ix).map(String::as_str).unwrap_or("")
    }

    pub fn source_nick(&self) -> &str {
        self.source.as_ref().map(|s| s.nick.as_str()).unwrap_or("")
    }
}

fn clean(text: &str) -> String {
    text.replace(['\r', '\n', '\0'], " ")
}

fn unescape_tag(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(':') => out.push(';'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn escape_tag(value: &str, out: &mut String) {
    for c in value.chars() {
        match c {
            ';' => out.push_str("\\:"),
            ' ' => out.push_str("\\s"),
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\0' => {}
            c => out.push(c),
        }
    }
}

/// UTF-8 when valid, else ISO-8859-1 (each byte is one char).
pub fn decode_line(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Splits `text` into PRIVMSG bodies so each line `PRIVMSG <target> :<body>` stays
/// within `max_bytes` (the body budget is `max_bytes - target.len() - 10`, at least 1 char).
/// Splits on UTF-8 boundaries and prefers the last space.
pub fn split_privmsg(target: &str, text: &str, max_bytes: usize) -> Vec<String> {
    let budget = max_bytes.saturating_sub(target.len() + 10).max(4);
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > budget {
        let mut cut = budget;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut == 0 {
            cut = rest.chars().next().map(char::len_utf8).unwrap_or(rest.len());
        }
        let (head, tail) = match rest[..cut].rfind(' ') {
            Some(space) if space > 0 => (&rest[..space], &rest[space + 1..]),
            _ => (&rest[..cut], &rest[cut..]),
        };
        out.push(head.to_string());
        rest = tail;
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(rest.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tags_source_and_trailing() {
        let line = "@time=2026-01-01T00:00:00.000Z;x=a\\sb :n!u@h PRIVMSG #c :hi there";
        let msg = Message::parse(line).unwrap();
        assert_eq!(msg.tag("x"), Some("a b"));
        assert_eq!(msg.tag("time"), Some("2026-01-01T00:00:00.000Z"));
        let source = msg.source.as_ref().unwrap();
        assert_eq!(source.nick, "n");
        assert_eq!(source.user.as_deref(), Some("u"));
        assert_eq!(source.host.as_deref(), Some("h"));
        assert_eq!(msg.command, "PRIVMSG");
        assert_eq!(msg.params, vec!["#c", "hi there"]);
        assert_eq!(msg.to_line(), line);
        assert_eq!(Message::parse(&msg.to_line()).unwrap(), msg);
    }

    #[test]
    fn to_line_blocks_injection() {
        assert_eq!(Message::new("PRIVMSG", ["#c", "a\r\nQUIT"]).to_line(), "PRIVMSG #c :a  QUIT");
        assert_eq!(Message::new("NICK", ["a\nb"]).to_line(), "NICK :a b");
    }

    #[test]
    fn trailing_rules() {
        assert_eq!(Message::new("PRIVMSG", ["#c", ""]).to_line(), "PRIVMSG #c :");
        assert_eq!(Message::new("PRIVMSG", ["#c", ":)"]).to_line(), "PRIVMSG #c ::)");
        assert_eq!(Message::new("JOIN", ["#c"]).to_line(), "JOIN #c");
    }

    #[test]
    fn empty_and_case() {
        assert_eq!(Message::parse(""), Err(ParseError::Empty));
        assert_eq!(Message::parse(":src"), Err(ParseError::Empty));
        assert_eq!(Message::parse("ping :x").unwrap().command, "PING");
    }

    #[test]
    fn tag_escapes() {
        let msg = Message::parse("@a=\\:\\\\\\r\\q;b TAGMSG #c").unwrap();
        assert_eq!(msg.tag("a"), Some(";\\\rq"));
        assert_eq!(msg.tags[1], ("b".to_string(), None));
    }

    #[test]
    fn fifteen_params_max() {
        let line = format!("CMD {}", (1..=17).map(|i| i.to_string()).collect::<Vec<_>>().join(" "));
        let msg = Message::parse(&line).unwrap();
        assert_eq!(msg.params.len(), 15);
        assert_eq!(msg.params[14], "15 16 17");
    }

    #[test]
    fn splits_long_text() {
        let text = "word ".repeat(200);
        let parts = split_privmsg("#c", text.trim_end(), 400);
        assert!(parts.len() > 2);
        assert!(parts.iter().all(|p| p.len() <= 400 - 12 && !p.starts_with(' ')));
        assert_eq!(parts.join(" "), text.trim_end());
        let wide = "é".repeat(300);
        let parts = split_privmsg("#c", &wide, 400);
        assert_eq!(parts.concat(), wide);
        assert_eq!(split_privmsg("#c", "hi", 400), vec!["hi"]);
    }

    #[test]
    fn decodes_latin1() {
        assert_eq!(decode_line("héllo".as_bytes()), "héllo");
        assert_eq!(decode_line(&[0x68, 0xe9]), "hé");
    }
}
