//! QuakeNet Q CHALLENGEAUTH (HMAC-SHA-256), per quakenet.org/development/challengeauth.

use std::fmt::Write;

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::casemap::CaseMapping;

/// HMAC-SHA256(key, challenge) as hex, with
/// key = hex(sha256(rfc1459_lower(username) + ":" + hex(sha256(password[..10 chars])))).
pub fn challenge_response(username: &str, password: &str, challenge: &str) -> String {
    let end = password.char_indices().nth(10).map_or(password.len(), |(i, _)| i);
    let password_hash = hex(&Sha256::digest(&password.as_bytes()[..end]));
    let key = hex(&Sha256::digest(format!("{}:{password_hash}", CaseMapping::Rfc1459.fold(username))));
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC takes any key length");
    mac.update(challenge.as_bytes());
    hex(&mac.finalize().into_bytes())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHALLENGE: &str = "12345678901234567890123456789012";

    #[test]
    fn official_vectors() {
        assert_eq!(
            challenge_response("fishking", "ZZZZZZZZZZ", CHALLENGE),
            "504056d53b2fc4fd783dc4f086dabc59f845d201e650b96dfa95dacc8cac2892"
        );
        assert_eq!(
            challenge_response("mooking", "0000000000", CHALLENGE),
            "f6eced34321a69c270472d06c50e959c48e9fd323b2c5d3194f44b50a118a7ea"
        );
    }

    #[test]
    fn folds_username_and_truncates_password() {
        assert_eq!(
            challenge_response("FishKing", "ZZZZZZZZZZextra", CHALLENGE),
            challenge_response("fishking", "ZZZZZZZZZZ", CHALLENGE)
        );
    }
}
