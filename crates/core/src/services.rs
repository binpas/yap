//! Services commands (NickServ/ChanServ, Undernet X, QuakeNet Q) as single PRIVMSGs.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServicesFlavor {
    #[default]
    Atheme,
    Anope,
    Undernet,
    #[serde(rename = "quakenet")]
    QuakeNet,
    Generic,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    Identify { account: String, password: String },
    Register { password: String, email: String },
    Verify { account: String, code: String },
    NickInfo { nick: String },
    Regain { nick: String },
    XLogin { username: String, password: String, totp: Option<String> },
    Op { channel: String, nick: String },
    Deop { channel: String, nick: String },
    Voice { channel: String, nick: String },
    Devoice { channel: String, nick: String },
    Topic { channel: String, text: String },
    ChanInfo { channel: String },
    AccessList { channel: String },
    AccessAdd { channel: String, account: String, level: String },
    ChanRegister { channel: String },
    Invite { channel: String },
    Unban { channel: String, mask: String },
    Ban { channel: String, mask: String, duration: String, level: String, reason: String },
    Kick { channel: String, mask: String, reason: String },
}

/// `ServiceAction` without fields, for hiding unsupported controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionKind {
    Identify,
    Register,
    Verify,
    NickInfo,
    Regain,
    XLogin,
    Op,
    Deop,
    Voice,
    Devoice,
    Topic,
    ChanInfo,
    AccessList,
    AccessAdd,
    ChanRegister,
    Invite,
    Unban,
    Ban,
    Kick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsupported;

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not supported by this network's services")
    }
}

impl std::error::Error for Unsupported {}
