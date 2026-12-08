//! Passwords. The desktop keeps them in the system keyring; the browser keeps them only in memory.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// The account password (SASL, NickServ, X, Q).
    Auth,
    /// The server (PASS) password.
    Server,
}

impl SecretKind {
    #[cfg(not(target_family = "wasm"))]
    fn key(self) -> &'static str {
        match self {
            SecretKind::Auth => "auth",
            SecretKind::Server => "server",
        }
    }
}

/// Whether passwords can outlive the session.
pub const KEYRING: bool = cfg!(not(target_family = "wasm"));

#[cfg(not(target_family = "wasm"))]
fn entry(network: &str, kind: SecretKind) -> Result<keyring::Entry, String> {
    keyring::Entry::new("yap", &format!("{network}/{}", kind.key())).map_err(|e| e.to_string())
}

#[cfg(not(target_family = "wasm"))]
pub fn get(network: &str, kind: SecretKind) -> Result<Option<String>, String> {
    match entry(network, kind)?.get_password() {
        Ok(password) => Ok(Some(password)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(not(target_family = "wasm"))]
pub fn set(network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
    entry(network, kind)?
        .set_password(value)
        .map_err(|e| e.to_string())
}

#[cfg(not(target_family = "wasm"))]
pub fn delete(network: &str, kind: SecretKind) -> Result<(), String> {
    match entry(network, kind)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(target_family = "wasm")]
pub fn get(_: &str, _: SecretKind) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(target_family = "wasm")]
pub fn set(_: &str, _: SecretKind, _: &str) -> Result<(), String> {
    Err("The browser keeps passwords only until you close the tab".into())
}

#[cfg(target_family = "wasm")]
pub fn delete(_: &str, _: SecretKind) -> Result<(), String> {
    Ok(())
}
