//! Sans-IO IRC session: registration, CAP/SASL, services login, keepalive.
//! The only time input is `now_ms` (milliseconds since the Unix epoch).

use chrono::{DateTime, Utc};

use crate::proto::{Message, Source};
use crate::services::ServicesFlavor;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    pub nick: String,
    pub alt_nicks: Vec<String>,
    pub username: String,
    pub realname: String,
    pub autojoin: Vec<String>,
    pub auth: AuthConfig,
    pub services: ServicesFlavor,
    /// NickServ / X / Q login: wait for the login (max 10 s) before autojoin.
    pub join_after_auth: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthConfig {
    None,
    SaslPlain { account: String },
    SaslExternal,
    NickServ { account: String },
    UndernetLoc { username: String, mode: LocMode },
    UndernetLogin { username: String },
    /// QuakeNet Q CHALLENGEAUTH (HMAC-SHA-256); `hide_host` sends `MODE <nick> +x` after login.
    QuakeNet { username: String, hide_host: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocMode {
    /// `+x!`: connect only if X is online, hide the host.
    #[default]
    HideRequired,
    /// `-x!`: connect anyway, no +x.
    NoHide,
    /// `-!+x`: always connect, try +x.
    HideIfPossible,
}

impl LocMode {
    pub fn literal(self) -> &'static str {
        match self {
            LocMode::HideRequired => "+x!",
            LocMode::NoHide => "-x!",
            LocMode::HideIfPossible => "-!+x",
        }
    }

    pub fn from_literal(s: &str) -> Option<LocMode> {
        match s {
            "+x!" => Some(LocMode::HideRequired),
            "-x!" => Some(LocMode::NoHide),
            "-!+x" => Some(LocMode::HideIfPossible),
            _ => None,
        }
    }
}

/// Never serialized.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secrets {
    pub server_password: Option<String>,
    pub auth_password: Option<String>,
    pub totp: Option<String>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secrets(..)")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outbox {
    pub send: Vec<Message>,
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    NotConfigured,
    Pending,
    LoggedIn { account: String },
    Failed { reason: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Privmsg,
    Action,
    Notice,
}

/// What the UI hears from a session.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Registered { nick: String },
    NickChanged { old: String, new: String },
    Joined { channel: String, nick: String, user_host: Option<String>, account: Option<String> },
    Parted { channel: String, nick: String, reason: Option<String> },
    Quit { nick: String, reason: Option<String> },
    Kicked { channel: String, nick: String, by: String, reason: Option<String> },
    Message { target: String, from: Source, text: String, time: Option<DateTime<Utc>>, kind: MsgKind },
    Topic { channel: String, topic: String, by: Option<String> },
    /// (prefixes, nick)
    Names { channel: String, members: Vec<(String, String)> },
    NamesEnd { channel: String },
    Mode { target: String, by: String, modes: String, args: Vec<String> },
    /// Numerics and notices with no other home.
    ServerText { text: String },
    ServicesNotice { service: String, text: String },
    Auth(AuthState),
    Error { text: String },
    TimedOut,
}
