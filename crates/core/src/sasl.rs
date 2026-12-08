//! SASL PLAIN payload framing.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::proto::Message;

const CHUNK: usize = 400;

/// The `AUTHENTICATE` lines answering `AUTHENTICATE +` for PLAIN: base64 of
/// `\0account\0password` in 400-byte chunks, plus `AUTHENTICATE +` when the
/// last chunk is exactly 400 bytes.
pub fn plain_lines(account: &str, password: &str) -> Vec<Message> {
    let payload = STANDARD.encode(format!("\0{account}\0{password}"));
    let mut lines: Vec<Message> = (0..payload.len())
        .step_by(CHUNK)
        .map(|i| Message::new("AUTHENTICATE", [&payload[i..(i + CHUNK).min(payload.len())]]))
        .collect();
    if payload.len() % CHUNK == 0 {
        lines.push(Message::new("AUTHENTICATE", ["+"]));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(account: &str, password: &str) -> Vec<String> {
        plain_lines(account, password).iter().map(Message::to_line).collect()
    }

    #[test]
    fn short_payload() {
        assert_eq!(lines("acct", "pw"), ["AUTHENTICATE AGFjY3QAcHc="]);
    }

    #[test]
    fn exact_400_bytes_adds_plus() {
        // 2 NULs + "acct" + 294 bytes = 300 bytes -> 400 base64 chars.
        let out = lines("acct", &"p".repeat(294));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].len(), "AUTHENTICATE ".len() + 400);
        assert_eq!(out[1], "AUTHENTICATE +");
    }

    #[test]
    fn long_payload_splits() {
        let out = lines("acct", &"p".repeat(400));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].len(), "AUTHENTICATE ".len() + 400);
        assert_ne!(out[1], "AUTHENTICATE +");
    }
}
