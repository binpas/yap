//! Services commands (NickServ/ChanServ, Undernet X, QuakeNet Q) as single PRIVMSGs.

use serde::{Deserialize, Serialize};

use crate::proto::Message;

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

/// Undernet X login target.
pub(crate) const X_LOGIN: &str = "x@channels.undernet.org";

pub(crate) fn privmsg(target: &str, text: String) -> Message {
    Message::new("PRIVMSG", [target.to_string(), text])
}

pub(crate) fn nickserv_identify(account: &str, password: &str) -> Message {
    privmsg("NickServ", format!("IDENTIFY {account} {password}"))
}

pub(crate) fn x_login(username: &str, password: &str, totp: Option<&str>) -> Message {
    privmsg(X_LOGIN, format!("LOGIN {username} {password}{}", opt(totp.unwrap_or(""))))
}

/// `" text"`, or nothing for an empty optional argument.
fn opt(text: &str) -> String {
    if text.is_empty() { String::new() } else { format!(" {text}") }
}

impl ServiceAction {
    pub fn kind(&self) -> ActionKind {
        match self {
            ServiceAction::Identify { .. } => ActionKind::Identify,
            ServiceAction::Register { .. } => ActionKind::Register,
            ServiceAction::Verify { .. } => ActionKind::Verify,
            ServiceAction::NickInfo { .. } => ActionKind::NickInfo,
            ServiceAction::Regain { .. } => ActionKind::Regain,
            ServiceAction::XLogin { .. } => ActionKind::XLogin,
            ServiceAction::Op { .. } => ActionKind::Op,
            ServiceAction::Deop { .. } => ActionKind::Deop,
            ServiceAction::Voice { .. } => ActionKind::Voice,
            ServiceAction::Devoice { .. } => ActionKind::Devoice,
            ServiceAction::Topic { .. } => ActionKind::Topic,
            ServiceAction::ChanInfo { .. } => ActionKind::ChanInfo,
            ServiceAction::AccessList { .. } => ActionKind::AccessList,
            ServiceAction::AccessAdd { .. } => ActionKind::AccessAdd,
            ServiceAction::ChanRegister { .. } => ActionKind::ChanRegister,
            ServiceAction::Invite { .. } => ActionKind::Invite,
            ServiceAction::Unban { .. } => ActionKind::Unban,
            ServiceAction::Ban { .. } => ActionKind::Ban,
            ServiceAction::Kick { .. } => ActionKind::Kick,
        }
    }

    /// An action of `kind` with empty fields.
    fn sample(kind: ActionKind) -> ServiceAction {
        let s = String::new;
        match kind {
            ActionKind::Identify => ServiceAction::Identify { account: s(), password: s() },
            ActionKind::Register => ServiceAction::Register { password: s(), email: s() },
            ActionKind::Verify => ServiceAction::Verify { account: s(), code: s() },
            ActionKind::NickInfo => ServiceAction::NickInfo { nick: s() },
            ActionKind::Regain => ServiceAction::Regain { nick: s() },
            ActionKind::XLogin => ServiceAction::XLogin { username: s(), password: s(), totp: None },
            ActionKind::Op => ServiceAction::Op { channel: s(), nick: s() },
            ActionKind::Deop => ServiceAction::Deop { channel: s(), nick: s() },
            ActionKind::Voice => ServiceAction::Voice { channel: s(), nick: s() },
            ActionKind::Devoice => ServiceAction::Devoice { channel: s(), nick: s() },
            ActionKind::Topic => ServiceAction::Topic { channel: s(), text: s() },
            ActionKind::ChanInfo => ServiceAction::ChanInfo { channel: s() },
            ActionKind::AccessList => ServiceAction::AccessList { channel: s() },
            ActionKind::AccessAdd => ServiceAction::AccessAdd { channel: s(), account: s(), level: s() },
            ActionKind::ChanRegister => ServiceAction::ChanRegister { channel: s() },
            ActionKind::Invite => ServiceAction::Invite { channel: s() },
            ActionKind::Unban => ServiceAction::Unban { channel: s(), mask: s() },
            ActionKind::Ban => ServiceAction::Ban { channel: s(), mask: s(), duration: s(), level: s(), reason: s() },
            ActionKind::Kick => ServiceAction::Kick { channel: s(), mask: s(), reason: s() },
        }
    }
}

/// Whether `build` supports actions of `kind` for `flavor`.
pub fn supports(flavor: ServicesFlavor, kind: ActionKind) -> bool {
    build(flavor, &ServiceAction::sample(kind)).is_ok()
}

/// The one PRIVMSG that performs `action` with `flavor` services.
pub fn build(flavor: ServicesFlavor, action: &ServiceAction) -> Result<Message, Unsupported> {
    use ServiceAction as A;
    use ServicesFlavor as F;
    let (target, text) = match flavor {
        F::None => return Err(Unsupported),
        F::Atheme | F::Anope | F::Generic => {
            let anope = flavor == F::Anope;
            match action {
                A::Identify { account, password } => return Ok(nickserv_identify(account, password)),
                A::Register { password, email } => ("NickServ", format!("REGISTER {password} {email}")),
                A::Verify { code, .. } if anope => ("NickServ", format!("CONFIRM {code}")),
                A::Verify { account, code } if flavor == F::Atheme => {
                    ("NickServ", format!("VERIFY REGISTER {account} {code}"))
                }
                A::NickInfo { nick } => ("NickServ", format!("INFO {nick}")),
                A::Regain { nick } => match flavor {
                    F::Atheme => ("NickServ", format!("REGAIN {nick}")),
                    F::Anope => ("NickServ", format!("RECOVER {nick}")),
                    _ => ("NickServ", format!("GHOST {nick}")),
                },
                A::Op { channel, nick } => ("ChanServ", format!("OP {channel} {nick}")),
                A::Deop { channel, nick } => ("ChanServ", format!("DEOP {channel} {nick}")),
                A::Voice { channel, nick } => ("ChanServ", format!("VOICE {channel} {nick}")),
                A::Devoice { channel, nick } => ("ChanServ", format!("DEVOICE {channel} {nick}")),
                A::Topic { channel, text } => ("ChanServ", format!("TOPIC {channel} {text}")),
                A::ChanInfo { channel } => ("ChanServ", format!("INFO {channel}")),
                A::AccessList { channel } if anope => ("ChanServ", format!("ACCESS {channel} LIST")),
                A::AccessList { channel } => ("ChanServ", format!("FLAGS {channel}")),
                A::AccessAdd { channel, account, level } if anope => {
                    ("ChanServ", format!("ACCESS {channel} ADD {account} {level}"))
                }
                A::AccessAdd { channel, account, level } => ("ChanServ", format!("FLAGS {channel} {account} {level}")),
                A::ChanRegister { channel } => ("ChanServ", format!("REGISTER {channel}")),
                A::Invite { channel } => ("ChanServ", format!("INVITE {channel}")),
                A::Unban { channel, .. } => ("ChanServ", format!("UNBAN {channel}")),
                A::Verify { .. } | A::XLogin { .. } | A::Ban { .. } | A::Kick { .. } => return Err(Unsupported),
            }
        }
        F::Undernet => match action {
            A::XLogin { username, password, totp } => return Ok(x_login(username, password, totp.as_deref())),
            A::NickInfo { nick } => ("X", format!("info {nick}")),
            A::Op { channel, nick } => ("X", format!("op {channel} {nick}")),
            A::Deop { channel, nick } => ("X", format!("deop {channel} {nick}")),
            A::Voice { channel, nick } => ("X", format!("voice {channel} {nick}")),
            A::Devoice { channel, nick } => ("X", format!("devoice {channel} {nick}")),
            A::Topic { channel, text } => ("X", format!("topic {channel} {text}")),
            A::ChanInfo { channel } => ("X", format!("chaninfo {channel}")),
            A::AccessList { channel } => ("X", format!("access {channel} *")),
            A::AccessAdd { channel, account, level } => ("X", format!("adduser {channel} {account} {level}")),
            A::Invite { channel } => ("X", format!("invite {channel}")),
            A::Unban { channel, mask } => ("X", format!("unban {channel} {mask}")),
            A::Ban { channel, mask, duration, level, reason } => {
                ("X", format!("ban {channel} {mask}{}{}{}", opt(duration), opt(level), opt(reason)))
            }
            A::Kick { channel, mask, reason } => ("X", format!("kick {channel} {mask}{}", opt(reason))),
            A::Identify { .. } | A::Register { .. } | A::Verify { .. } | A::Regain { .. } | A::ChanRegister { .. } => {
                return Err(Unsupported);
            }
        },
        F::QuakeNet => match action {
            A::Register { email, .. } => ("Q", format!("HELLO {email} {email}")),
            A::NickInfo { nick } => ("Q", format!("WHOIS {nick}")),
            A::Op { channel, nick } => ("Q", format!("OP {channel} {nick}")),
            A::Deop { channel, nick } => ("Q", format!("DEOP {channel} {nick}")),
            A::Voice { channel, nick } => ("Q", format!("VOICE {channel} {nick}")),
            A::Devoice { channel, nick } => ("Q", format!("DEVOICE {channel} {nick}")),
            A::Topic { channel, text } => ("Q", format!("SETTOPIC {channel} {text}")),
            A::ChanInfo { channel } => ("Q", format!("CHANFLAGS {channel}")),
            A::AccessList { channel } => ("Q", format!("CHANLEV {channel}")),
            A::AccessAdd { channel, account, level } => {
                let hash = if account.starts_with('#') { "" } else { "#" };
                ("Q", format!("CHANLEV {channel} {hash}{account} {level}"))
            }
            A::Invite { channel } => ("Q", format!("INVITE {channel}")),
            A::Unban { channel, mask } => ("Q", format!("UNBANMASK {channel} {mask}")),
            A::Ban { channel, mask, duration, reason, .. } if duration.is_empty() => {
                ("Q", format!("PERMBAN {channel} {mask}{}", opt(reason)))
            }
            A::Ban { channel, mask, duration, reason, .. } => {
                ("Q", format!("TEMPBAN {channel} {mask} {duration}{}", opt(reason)))
            }
            A::Identify { .. }
            | A::Verify { .. }
            | A::Regain { .. }
            | A::XLogin { .. }
            | A::ChanRegister { .. }
            | A::Kick { .. } => return Err(Unsupported),
        },
    };
    Ok(privmsg(target, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn table() {
        use ServiceAction as A;
        // Expected lines for [Atheme, Anope, Undernet, QuakeNet, Generic]; None flavor never supports.
        let rows: Vec<(A, [Option<&str>; 5])> = vec![
            (
                A::Identify { account: s("a"), password: s("p") },
                [Some("PRIVMSG NickServ :IDENTIFY a p"), Some("PRIVMSG NickServ :IDENTIFY a p"), None, None, Some("PRIVMSG NickServ :IDENTIFY a p")],
            ),
            (
                A::Register { password: s("p"), email: s("e@x") },
                [Some("PRIVMSG NickServ :REGISTER p e@x"), Some("PRIVMSG NickServ :REGISTER p e@x"), None, Some("PRIVMSG Q :HELLO e@x e@x"), Some("PRIVMSG NickServ :REGISTER p e@x")],
            ),
            (
                A::Verify { account: s("a"), code: s("c") },
                [Some("PRIVMSG NickServ :VERIFY REGISTER a c"), Some("PRIVMSG NickServ :CONFIRM c"), None, None, None],
            ),
            (
                A::NickInfo { nick: s("n") },
                [Some("PRIVMSG NickServ :INFO n"), Some("PRIVMSG NickServ :INFO n"), Some("PRIVMSG X :info n"), Some("PRIVMSG Q :WHOIS n"), Some("PRIVMSG NickServ :INFO n")],
            ),
            (
                A::Regain { nick: s("n") },
                [Some("PRIVMSG NickServ :REGAIN n"), Some("PRIVMSG NickServ :RECOVER n"), None, None, Some("PRIVMSG NickServ :GHOST n")],
            ),
            (
                A::XLogin { username: s("u"), password: s("p"), totp: Some(s("123456")) },
                [None, None, Some("PRIVMSG x@channels.undernet.org :LOGIN u p 123456"), None, None],
            ),
            (
                A::XLogin { username: s("u"), password: s("p"), totp: None },
                [None, None, Some("PRIVMSG x@channels.undernet.org :LOGIN u p"), None, None],
            ),
            (
                A::Op { channel: s("#c"), nick: s("n") },
                [Some("PRIVMSG ChanServ :OP #c n"), Some("PRIVMSG ChanServ :OP #c n"), Some("PRIVMSG X :op #c n"), Some("PRIVMSG Q :OP #c n"), Some("PRIVMSG ChanServ :OP #c n")],
            ),
            (
                A::Deop { channel: s("#c"), nick: s("n") },
                [Some("PRIVMSG ChanServ :DEOP #c n"), Some("PRIVMSG ChanServ :DEOP #c n"), Some("PRIVMSG X :deop #c n"), Some("PRIVMSG Q :DEOP #c n"), Some("PRIVMSG ChanServ :DEOP #c n")],
            ),
            (
                A::Voice { channel: s("#c"), nick: s("n") },
                [Some("PRIVMSG ChanServ :VOICE #c n"), Some("PRIVMSG ChanServ :VOICE #c n"), Some("PRIVMSG X :voice #c n"), Some("PRIVMSG Q :VOICE #c n"), Some("PRIVMSG ChanServ :VOICE #c n")],
            ),
            (
                A::Devoice { channel: s("#c"), nick: s("n") },
                [Some("PRIVMSG ChanServ :DEVOICE #c n"), Some("PRIVMSG ChanServ :DEVOICE #c n"), Some("PRIVMSG X :devoice #c n"), Some("PRIVMSG Q :DEVOICE #c n"), Some("PRIVMSG ChanServ :DEVOICE #c n")],
            ),
            (
                A::Topic { channel: s("#c"), text: s("t u") },
                [Some("PRIVMSG ChanServ :TOPIC #c t u"), Some("PRIVMSG ChanServ :TOPIC #c t u"), Some("PRIVMSG X :topic #c t u"), Some("PRIVMSG Q :SETTOPIC #c t u"), Some("PRIVMSG ChanServ :TOPIC #c t u")],
            ),
            (
                A::ChanInfo { channel: s("#c") },
                [Some("PRIVMSG ChanServ :INFO #c"), Some("PRIVMSG ChanServ :INFO #c"), Some("PRIVMSG X :chaninfo #c"), Some("PRIVMSG Q :CHANFLAGS #c"), Some("PRIVMSG ChanServ :INFO #c")],
            ),
            (
                A::AccessList { channel: s("#c") },
                [Some("PRIVMSG ChanServ :FLAGS #c"), Some("PRIVMSG ChanServ :ACCESS #c LIST"), Some("PRIVMSG X :access #c *"), Some("PRIVMSG Q :CHANLEV #c"), Some("PRIVMSG ChanServ :FLAGS #c")],
            ),
            (
                A::AccessAdd { channel: s("#c"), account: s("a"), level: s("l") },
                [Some("PRIVMSG ChanServ :FLAGS #c a l"), Some("PRIVMSG ChanServ :ACCESS #c ADD a l"), Some("PRIVMSG X :adduser #c a l"), Some("PRIVMSG Q :CHANLEV #c #a l"), Some("PRIVMSG ChanServ :FLAGS #c a l")],
            ),
            (
                A::AccessAdd { channel: s("#c"), account: s("#a"), level: s("+o") },
                [Some("PRIVMSG ChanServ :FLAGS #c #a +o"), Some("PRIVMSG ChanServ :ACCESS #c ADD #a +o"), Some("PRIVMSG X :adduser #c #a +o"), Some("PRIVMSG Q :CHANLEV #c #a +o"), Some("PRIVMSG ChanServ :FLAGS #c #a +o")],
            ),
            (
                A::ChanRegister { channel: s("#c") },
                [Some("PRIVMSG ChanServ :REGISTER #c"), Some("PRIVMSG ChanServ :REGISTER #c"), None, None, Some("PRIVMSG ChanServ :REGISTER #c")],
            ),
            (
                A::Invite { channel: s("#c") },
                [Some("PRIVMSG ChanServ :INVITE #c"), Some("PRIVMSG ChanServ :INVITE #c"), Some("PRIVMSG X :invite #c"), Some("PRIVMSG Q :INVITE #c"), Some("PRIVMSG ChanServ :INVITE #c")],
            ),
            (
                A::Unban { channel: s("#c"), mask: s("*!*@h") },
                [Some("PRIVMSG ChanServ :UNBAN #c"), Some("PRIVMSG ChanServ :UNBAN #c"), Some("PRIVMSG X :unban #c *!*@h"), Some("PRIVMSG Q :UNBANMASK #c *!*@h"), Some("PRIVMSG ChanServ :UNBAN #c")],
            ),
            (
                A::Ban { channel: s("#c"), mask: s("*!*@h"), duration: s("1h"), level: s("75"), reason: s("go away") },
                [None, None, Some("PRIVMSG X :ban #c *!*@h 1h 75 go away"), Some("PRIVMSG Q :TEMPBAN #c *!*@h 1h go away"), None],
            ),
            (
                A::Ban { channel: s("#c"), mask: s("*!*@h"), duration: s(""), level: s(""), reason: s("") },
                [None, None, Some("PRIVMSG X :ban #c *!*@h"), Some("PRIVMSG Q :PERMBAN #c *!*@h"), None],
            ),
            (
                A::Kick { channel: s("#c"), mask: s("n!*@*"), reason: s("bye") },
                [None, None, Some("PRIVMSG X :kick #c n!*@* bye"), None, None],
            ),
            (
                A::Kick { channel: s("#c"), mask: s("n!*@*"), reason: s("") },
                [None, None, Some("PRIVMSG X :kick #c n!*@*"), None, None],
            ),
        ];
        let flavors = [ServicesFlavor::Atheme, ServicesFlavor::Anope, ServicesFlavor::Undernet, ServicesFlavor::QuakeNet, ServicesFlavor::Generic];
        for (action, expected) in &rows {
            for (flavor, want) in flavors.iter().zip(expected) {
                let got = build(*flavor, action).ok().map(|m| m.to_line());
                assert_eq!(got.as_deref(), *want, "{flavor:?} {action:?}");
                assert_eq!(supports(*flavor, action.kind()), want.is_some(), "{flavor:?} {action:?}");
            }
            assert_eq!(build(ServicesFlavor::None, action), Err(Unsupported));
            assert!(!supports(ServicesFlavor::None, action.kind()));
        }
    }
}
