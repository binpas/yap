//! `config.toml`: user settings and networks. Every struct takes defaults for missing keys.

use serde::{Deserialize, Serialize};

use crate::services::ServicesFlavor;
use crate::session::{AuthConfig, LocMode, SessionConfig};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub ui: UiConfig,
    pub media: MediaConfig,
    pub web: WebConfig,
    #[serde(rename = "network")]
    pub networks: Vec<NetworkConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Config { version: 1, ui: UiConfig::default(), media: MediaConfig::default(), web: WebConfig::default(), networks: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub timestamp_format: String,
    pub check_updates: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig { timestamp_format: "%H:%M".into(), check_updates: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaConfig {
    pub autoload_hosts: Vec<String>,
    pub max_image_bytes: u64,
    /// Native: command that opens videos (e.g. "mpv"); empty = the system URL handler.
    pub player: String,
}

impl Default for MediaConfig {
    fn default() -> Self {
        MediaConfig { autoload_hosts: Vec::new(), max_image_bytes: 20 * 1024 * 1024, player: String::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    /// e.g. "https://gw.example.org"; empty = ask on the first web connect.
    pub gateway_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// Unique; also the keyring key prefix.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub tls_verify: bool,
    /// PEM with certificate and key, for sasl_external (native only).
    pub client_cert: String,
    /// Web: wss:// URL for a direct connection; empty = through the gateway.
    pub websocket: String,
    pub nick: String,
    pub alt_nicks: Vec<String>,
    pub username: String,
    pub realname: String,
    pub autojoin: Vec<String>,
    pub autoload_channels: Vec<String>,
    pub services: ServicesFlavor,
    pub join_after_auth: bool,
    pub autoconnect: bool,
    pub auth: AuthSection,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        NetworkConfig {
            name: String::new(),
            host: String::new(),
            port: 6697,
            tls: true,
            tls_verify: true,
            client_cert: String::new(),
            websocket: String::new(),
            nick: "yapper".into(),
            alt_nicks: Vec::new(),
            username: "yap".into(),
            realname: "yap".into(),
            autojoin: Vec::new(),
            autoload_channels: Vec::new(),
            services: ServicesFlavor::Atheme,
            join_after_auth: true,
            autoconnect: true,
            auth: AuthSection::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    #[default]
    None,
    SaslPlain,
    SaslExternal,
    #[serde(rename = "nickserv")]
    NickServ,
    UndernetLoc,
    UndernetLogin,
    #[serde(rename = "quakenet")]
    QuakeNet,
}

impl AuthMethod {
    /// Whether connecting needs the account password.
    pub fn needs_password(self) -> bool {
        !matches!(self, AuthMethod::None | AuthMethod::SaslExternal)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthSection {
    pub method: AuthMethod,
    /// Account / X username / Q username.
    pub account: String,
    /// undernet_loc: "+x!" | "-x!" | "-!+x"
    pub loc_mode: String,
    /// Undernet: ask for a TOTP code on each connect.
    pub totp: bool,
    /// QuakeNet: set +x after the Q login.
    pub hide_host: bool,
}

impl Default for AuthSection {
    fn default() -> Self {
        AuthSection { method: AuthMethod::None, account: String::new(), loc_mode: "+x!".into(), totp: false, hide_host: true }
    }
}

impl NetworkConfig {
    pub fn auth_config(&self) -> AuthConfig {
        let account = if self.auth.account.is_empty() { self.nick.clone() } else { self.auth.account.clone() };
        match self.auth.method {
            AuthMethod::None => AuthConfig::None,
            AuthMethod::SaslPlain => AuthConfig::SaslPlain { account },
            AuthMethod::SaslExternal => AuthConfig::SaslExternal,
            AuthMethod::NickServ => AuthConfig::NickServ { account },
            AuthMethod::UndernetLoc => AuthConfig::UndernetLoc {
                username: account,
                mode: LocMode::from_literal(&self.auth.loc_mode).unwrap_or_default(),
            },
            AuthMethod::UndernetLogin => AuthConfig::UndernetLogin { username: account },
            AuthMethod::QuakeNet => AuthConfig::QuakeNet { username: account, hide_host: self.auth.hide_host },
        }
    }

    pub fn session_config(&self) -> SessionConfig {
        SessionConfig {
            nick: self.nick.clone(),
            alt_nicks: self.alt_nicks.clone(),
            username: self.username.clone(),
            realname: self.realname.clone(),
            autojoin: self.autojoin.clone(),
            auth: self.auth_config(),
            services: self.services,
            join_after_auth: self.join_after_auth,
        }
    }
}

impl Config {
    pub fn from_toml(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("config serializes")
    }

    pub fn network(&self, name: &str) -> Option<&NetworkConfig> {
        self.networks.iter().find(|n| n.name == name)
    }
}

pub fn presets() -> Vec<NetworkConfig> {
    vec![
        NetworkConfig {
            name: "Libera.Chat".into(),
            host: "irc.libera.chat".into(),
            port: 6697,
            tls: true,
            services: ServicesFlavor::Atheme,
            auth: AuthSection { method: AuthMethod::SaslPlain, ..AuthSection::default() },
            ..NetworkConfig::default()
        },
        NetworkConfig {
            name: "OFTC".into(),
            host: "irc.oftc.net".into(),
            port: 6697,
            tls: true,
            services: ServicesFlavor::Generic,
            auth: AuthSection { method: AuthMethod::NickServ, ..AuthSection::default() },
            ..NetworkConfig::default()
        },
        NetworkConfig {
            name: "Undernet".into(),
            host: "irc.undernet.org".into(),
            port: 6667,
            tls: false,
            services: ServicesFlavor::Undernet,
            auth: AuthSection { method: AuthMethod::UndernetLoc, loc_mode: "+x!".into(), ..AuthSection::default() },
            ..NetworkConfig::default()
        },
        NetworkConfig {
            name: "QuakeNet".into(),
            host: "irc.quakenet.org".into(),
            port: 6667,
            tls: false,
            services: ServicesFlavor::QuakeNet,
            auth: AuthSection { method: AuthMethod::QuakeNet, hide_host: true, ..AuthSection::default() },
            ..NetworkConfig::default()
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let cfg = Config::default();
        assert_eq!(Config::from_toml(&cfg.to_toml()).unwrap(), cfg);
        assert_eq!(Config::from_toml("").unwrap(), cfg);
    }

    #[test]
    fn presets_serialize() {
        let cfg = Config { networks: presets(), ..Config::default() };
        let text = cfg.to_toml();
        assert!(text.contains("[[network]]"));
        assert!(text.contains("method = \"undernet_loc\""));
        assert!(text.contains("services = \"quakenet\""));
        assert_eq!(Config::from_toml(&text).unwrap(), cfg);
    }

    #[test]
    fn partial_network_takes_defaults() {
        let cfg = Config::from_toml("[[network]]\nname = \"T\"\nhost = \"h\"\n[network.auth]\nmethod = \"nickserv\"\n").unwrap();
        let net = &cfg.networks[0];
        assert_eq!(net.port, 6697);
        assert_eq!(net.auth.method, AuthMethod::NickServ);
        assert_eq!(net.auth_config(), AuthConfig::NickServ { account: "yapper".into() });
    }

    #[test]
    fn bad_toml_is_an_error() {
        assert!(Config::from_toml("version = \"x\"").is_err());
    }
}
