//! Sans-IO IRC session: registration, CAP/SASL, services login, keepalive.
//! The only time input is `now_ms` (milliseconds since the Unix epoch).

use chrono::{DateTime, Utc};

use crate::isupport::Isupport;
use crate::proto::{Message, Source};
use crate::services::{self, ServiceAction, ServicesFlavor};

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

const WANTED_CAPS: [&str; 10] = [
    "sasl",
    "server-time",
    "message-tags",
    "multi-prefix",
    "away-notify",
    "account-notify",
    "extended-join",
    "chghost",
    "cap-notify",
    "userhost-in-names",
];
const PING_AFTER_MS: u64 = 60_000;
const TIMEOUT_MS: u64 = 150_000;
const AUTOJOIN_WAIT_MS: u64 = 10_000;
const GHOST_WAIT_MS: u64 = 3_000;
const MAX_NICK_CHARS: usize = 30;
const Q_LOGIN: &str = "Q@CServe.quakenet.org";
const Q_HOST: &str = "CServe.quakenet.org";
const X_HOSTS: [&str; 2] = ["channels.undernet.org", "undernet.org"];
const SERVICE_NICKS: [&str; 4] = ["nickserv", "chanserv", "x", "q"];

/// One IRC connection's protocol state. Feed it lines and ticks; send what it returns.
#[derive(Clone, Debug)]
pub struct Session {
    cfg: SessionConfig,
    secrets: Secrets,
    st: State,
}

/// Per-connection state; reset on every `on_connected`.
#[derive(Clone, Debug)]
struct State {
    nick: String,
    isupport: Isupport,
    registered: bool,
    auth: AuthState,
    /// Account of the login in progress (or done).
    account: String,
    user_modes: String,
    caps_offered: Vec<String>,
    caps: Vec<String>,
    cap_ended: bool,
    /// SASL PLAIN was not possible: IDENTIFY with NickServ after 001.
    identify_fallback: bool,
    nick_tries: usize,
    autojoin_at: Option<u64>,
    ghost_nick_at: Option<u64>,
    regain_sent: bool,
    /// (username, password) while a Q CHALLENGE is outstanding.
    q_login: Option<(String, String)>,
    last_rx_ms: u64,
    pinged: bool,
    timed_out: bool,
}

impl Session {
    pub fn new(cfg: SessionConfig, secrets: Secrets) -> Session {
        let st = State::new(&cfg, &secrets, 0);
        Session { cfg, secrets, st }
    }

    pub fn config(&self) -> &SessionConfig {
        &self.cfg
    }

    pub fn nick(&self) -> &str {
        &self.st.nick
    }

    pub fn isupport(&self) -> &Isupport {
        &self.st.isupport
    }

    pub fn registered(&self) -> bool {
        self.st.registered
    }

    pub fn auth_state(&self) -> &AuthState {
        &self.st.auth
    }

    /// Own user modes without the `+` (from 221 and MODE on the own nick).
    pub fn user_modes(&self) -> &str {
        &self.st.user_modes
    }

    pub fn is_me(&self, nick: &str) -> bool {
        self.st.isupport.casemapping.eq(nick, &self.st.nick)
    }

    pub fn on_connected(&mut self, now_ms: u64) -> Outbox {
        self.st = State::new(&self.cfg, &self.secrets, now_ms);
        let mut out = Outbox::default();
        if self.st.auth != AuthState::NotConfigured {
            out.events.push(Event::Auth(self.st.auth.clone()));
        }
        out.send.push(Message::new("CAP", ["LS", "302"]));
        let pass = match (&self.cfg.auth, &self.secrets.auth_password) {
            (AuthConfig::UndernetLoc { username, mode }, Some(password)) => {
                let totp = self.secrets.totp.as_deref().map(|t| format!(" {t}")).unwrap_or_default();
                Some(format!("{} {username} {password}{totp}", mode.literal()))
            }
            _ => self.secrets.server_password.clone(),
        };
        if let Some(pass) = pass {
            out.send.push(Message::new("PASS", [pass]));
        }
        out.send.push(Message::new("NICK", [&self.cfg.nick]));
        out.send.push(Message::new("USER", [&self.cfg.username, "0", "*", &self.cfg.realname]));
        out
    }

    pub fn on_message(&mut self, msg: &Message, now_ms: u64) -> Outbox {
        let mut out = Outbox::default();
        self.st.last_rx_ms = now_ms;
        self.st.pinged = false;
        let from = msg.source_nick();
        match msg.command.as_str() {
            "PING" => out.send.push(Message::new("PONG", msg.params.iter().cloned())),
            "PONG" => {}
            "CAP" => self.on_cap(msg, &mut out),
            "AUTHENTICATE" if msg.param(0) == "+" => match (&self.cfg.auth, &self.secrets.auth_password) {
                (AuthConfig::SaslPlain { account }, Some(password)) => {
                    out.send.extend(crate::sasl::plain_lines(account, password));
                }
                (AuthConfig::SaslExternal, _) => out.send.push(Message::new("AUTHENTICATE", ["+"])),
                _ => {}
            },
            "001" => self.on_welcome(msg, now_ms, &mut out),
            "005" => self.st.isupport.apply(msg.params.get(1..).unwrap_or_default()),
            "221" => self.st.user_modes = msg.param(1).trim_start_matches('+').to_string(),
            "332" => out.events.push(Event::Topic {
                channel: msg.param(1).to_string(),
                topic: msg.param(2).to_string(),
                by: None,
            }),
            "353" => {
                let members = msg
                    .param(3)
                    .split_whitespace()
                    .map(|entry| {
                        let (prefixes, rest) = self.st.isupport.split_prefixes(entry);
                        (prefixes, rest.split('!').next().unwrap_or(rest).to_string())
                    })
                    .collect();
                out.events.push(Event::Names { channel: msg.param(2).to_string(), members });
            }
            "366" => out.events.push(Event::NamesEnd { channel: msg.param(1).to_string() }),
            "433" if !self.st.registered => {
                out.events.push(server_text(msg));
                self.next_nick(&mut out);
            }
            "900" => self.logged_in(msg.param(2).to_string(), now_ms, &mut out),
            "903" => self.cap_end(&mut out),
            "902" | "904" | "905" | "906" | "908" => {
                if !self.st.registered && !self.st.cap_ended {
                    self.login_failed(msg.params.last().cloned().unwrap_or_default(), &mut out);
                    self.st.identify_fallback = self.plain_password().is_some();
                    self.cap_end(&mut out);
                }
            }
            "NICK" => {
                let new = msg.param(0).to_string();
                if self.is_me(from) {
                    self.st.nick = new.clone();
                }
                out.events.push(Event::NickChanged { old: from.to_string(), new });
            }
            "JOIN" => out.events.push(Event::Joined {
                channel: msg.param(0).to_string(),
                nick: from.to_string(),
                user_host: msg.source.as_ref().and_then(Source::user_host),
                account: (msg.params.len() >= 3 && msg.param(1) != "*").then(|| msg.param(1).to_string()),
            }),
            "PART" => out.events.push(Event::Parted {
                channel: msg.param(0).to_string(),
                nick: from.to_string(),
                reason: non_empty(msg.param(1)),
            }),
            "QUIT" => out.events.push(Event::Quit { nick: from.to_string(), reason: non_empty(msg.param(0)) }),
            "KICK" => out.events.push(Event::Kicked {
                channel: msg.param(0).to_string(),
                nick: msg.param(1).to_string(),
                by: from.to_string(),
                reason: non_empty(msg.param(2)),
            }),
            "TOPIC" => out.events.push(Event::Topic {
                channel: msg.param(0).to_string(),
                topic: msg.param(1).to_string(),
                by: Some(from.to_string()),
            }),
            "MODE" => {
                if self.is_me(msg.param(0)) {
                    apply_user_modes(&mut self.st.user_modes, msg.param(1));
                }
                out.events.push(Event::Mode {
                    target: msg.param(0).to_string(),
                    by: from.to_string(),
                    modes: msg.param(1).to_string(),
                    args: msg.params.get(2..).unwrap_or_default().to_vec(),
                });
            }
            "PRIVMSG" | "NOTICE" => self.on_text(msg, now_ms, &mut out),
            "INVITE" => out.events.push(Event::ServerText { text: format!("{from} invites you to {}", msg.param(1)) }),
            "ERROR" => out.events.push(Event::Error { text: msg.param(0).to_string() }),
            cmd if cmd.len() == 3 && cmd.bytes().all(|b| b.is_ascii_digit()) => out.events.push(server_text(msg)),
            _ => {}
        }
        out
    }

    pub fn on_tick(&mut self, now_ms: u64) -> Outbox {
        let mut out = Outbox::default();
        if self.st.autojoin_at.is_some_and(|at| now_ms >= at) {
            self.st.autojoin_at = None;
            self.autojoin(&mut out);
        }
        if self.st.ghost_nick_at.is_some_and(|at| now_ms >= at) {
            self.st.ghost_nick_at = None;
            if !self.is_me(&self.cfg.nick) {
                out.send.push(Message::new("NICK", [&self.cfg.nick]));
            }
        }
        let idle = now_ms.saturating_sub(self.st.last_rx_ms);
        if idle >= TIMEOUT_MS {
            if !self.st.timed_out {
                self.st.timed_out = true;
                out.events.push(Event::TimedOut);
            }
        } else if idle >= PING_AFTER_MS && !self.st.pinged {
            self.st.pinged = true;
            out.send.push(Message::new("PING", ["yap"]));
        }
        out
    }

    /// A login the user starts after connecting: X LOGIN (Undernet), the Q CHALLENGE
    /// flow (QuakeNet) or NickServ IDENTIFY.
    pub fn service_login(&mut self, username: &str, password: &str, totp: Option<&str>, now_ms: u64) -> Outbox {
        let mut out = Outbox::default();
        if !self.st.registered {
            out.events.push(Event::Error { text: "Connect before you log in".into() });
            return out;
        }
        match self.cfg.services {
            ServicesFlavor::Undernet => out.send.push(services::x_login(username, password, totp)),
            ServicesFlavor::QuakeNet => {
                self.st.q_login = Some((username.to_string(), password.to_string()));
                out.send.push(services::privmsg(Q_LOGIN, "CHALLENGE".into()));
            }
            ServicesFlavor::Atheme | ServicesFlavor::Anope | ServicesFlavor::Generic => {
                out.send.push(services::nickserv_identify(username, password));
            }
            ServicesFlavor::None => {
                out.events.push(Event::Error { text: "This network has no services to log in to".into() });
                return out;
            }
        }
        self.st.account = username.to_string();
        self.set_auth(AuthState::Pending, &mut out);
        if self.st.autojoin_at.is_some() {
            self.st.autojoin_at = Some(now_ms + AUTOJOIN_WAIT_MS);
        }
        out
    }

    fn on_cap(&mut self, msg: &Message, out: &mut Outbox) {
        let list = msg.params.last().map(String::as_str).unwrap_or("");
        let names = list.split_whitespace().map(|cap| cap.split('=').next().unwrap_or(cap));
        match msg.param(1).to_ascii_uppercase().as_str() {
            "LS" if !self.st.cap_ended => {
                self.st.caps_offered.extend(names.map(str::to_string));
                if msg.param(2) != "*" || msg.params.len() < 4 {
                    self.request_caps(out);
                }
            }
            "NEW" => {
                let new: Vec<&str> = names
                    .filter(|cap| *cap != "sasl" && WANTED_CAPS.contains(cap) && !self.st.caps.iter().any(|c| c == cap))
                    .collect();
                self.st.caps_offered.extend(new.iter().map(|c| c.to_string()));
                if !new.is_empty() {
                    out.send.push(Message::new("CAP", ["REQ".to_string(), new.join(" ")]));
                }
            }
            "ACK" => {
                let mut sasl = false;
                for cap in names {
                    match cap.strip_prefix('-') {
                        Some(gone) => self.st.caps.retain(|c| c != gone),
                        None => {
                            sasl |= cap == "sasl";
                            self.st.caps.push(cap.to_string());
                        }
                    }
                }
                if !self.st.registered && !self.st.cap_ended {
                    match self.sasl_mechanism() {
                        Some(mech) if sasl => out.send.push(Message::new("AUTHENTICATE", [mech])),
                        _ => self.cap_end(out),
                    }
                }
            }
            "NAK" if !self.st.registered => {
                if self.sasl_mechanism().is_some() {
                    self.sasl_unavailable(out);
                }
                self.cap_end(out);
            }
            "DEL" => {
                for cap in names {
                    self.st.caps.retain(|c| c != cap);
                    self.st.caps_offered.retain(|c| c != cap);
                }
            }
            _ => {}
        }
    }

    fn request_caps(&mut self, out: &mut Outbox) {
        let sasl = self.sasl_mechanism().is_some();
        let offered = |cap: &&str| self.st.caps_offered.iter().any(|c| c == cap);
        let want: Vec<&str> = WANTED_CAPS.iter().filter(|cap| (**cap != "sasl" || sasl) && offered(cap)).copied().collect();
        if sasl && !want.contains(&"sasl") {
            self.sasl_unavailable(out);
        }
        if want.is_empty() {
            self.cap_end(out);
        } else {
            out.send.push(Message::new("CAP", ["REQ".to_string(), want.join(" ")]));
        }
    }

    fn sasl_mechanism(&self) -> Option<&'static str> {
        match self.cfg.auth {
            AuthConfig::SaslPlain { .. } if self.secrets.auth_password.is_some() => Some("PLAIN"),
            AuthConfig::SaslExternal => Some("EXTERNAL"),
            _ => None,
        }
    }

    fn sasl_unavailable(&mut self, out: &mut Outbox) {
        if self.plain_password().is_some() {
            self.st.identify_fallback = true;
        } else {
            self.login_failed("The server does not offer SASL".into(), out);
        }
    }

    /// The account password when the auth method is SASL PLAIN.
    fn plain_password(&self) -> Option<&str> {
        match self.cfg.auth {
            AuthConfig::SaslPlain { .. } => self.secrets.auth_password.as_deref(),
            _ => None,
        }
    }

    fn cap_end(&mut self, out: &mut Outbox) {
        if !self.st.cap_ended {
            self.st.cap_ended = true;
            out.send.push(Message::new("CAP", ["END"]));
        }
    }

    fn next_nick(&mut self, out: &mut Outbox) {
        let tries = self.st.nick_tries;
        self.st.nick_tries += 1;
        let next = match self.cfg.alt_nicks.get(tries) {
            Some(alt) => alt.clone(),
            None if self.st.nick.chars().count() < MAX_NICK_CHARS => format!("{}_", self.st.nick),
            None => {
                let head: String = self.st.nick.chars().take(MAX_NICK_CHARS - 1).collect();
                format!("{head}{}", tries % 10)
            }
        };
        out.send.push(Message::new("NICK", [&next]));
        self.st.nick = next;
    }

    fn on_welcome(&mut self, msg: &Message, now_ms: u64, out: &mut Outbox) {
        self.st.registered = true;
        self.st.nick = msg.param(0).to_string();
        out.events.push(Event::Registered { nick: self.st.nick.clone() });
        out.events.push(server_text(msg));
        let login = match (&self.cfg.auth, self.secrets.auth_password.as_deref()) {
            (AuthConfig::NickServ { account }, Some(password)) => Some((account, services::nickserv_identify(account, password))),
            (AuthConfig::SaslPlain { account }, Some(password)) if self.st.identify_fallback => {
                Some((account, services::nickserv_identify(account, password)))
            }
            (AuthConfig::UndernetLogin { username }, Some(password)) => {
                Some((username, services::x_login(username, password, self.secrets.totp.as_deref())))
            }
            (AuthConfig::QuakeNet { username, .. }, Some(password)) => {
                self.st.q_login = Some((username.clone(), password.to_string()));
                Some((username, services::privmsg(Q_LOGIN, "CHALLENGE".into())))
            }
            _ => None,
        };
        let sent_login = login.is_some();
        if let Some((account, line)) = login {
            self.st.account = account.clone();
            out.send.push(line);
            self.set_auth(AuthState::Pending, out);
        }
        if sent_login && self.cfg.join_after_auth && self.st.auth == AuthState::Pending {
            self.st.autojoin_at = Some(now_ms + AUTOJOIN_WAIT_MS);
        } else {
            self.autojoin(out);
        }
        self.regain(now_ms, out);
    }

    fn autojoin(&self, out: &mut Outbox) {
        for entry in &self.cfg.autojoin {
            match entry.split_once(' ') {
                Some((channel, key)) => out.send.push(Message::new("JOIN", [channel, key])),
                None => out.send.push(Message::new("JOIN", [entry])),
            }
        }
    }

    fn regain(&mut self, now_ms: u64, out: &mut Outbox) {
        if !self.st.registered
            || self.st.regain_sent
            || self.is_me(&self.cfg.nick)
            || !matches!(self.st.auth, AuthState::LoggedIn { .. })
        {
            return;
        }
        let Ok(line) = services::build(self.cfg.services, &ServiceAction::Regain { nick: self.cfg.nick.clone() }) else {
            return;
        };
        out.send.push(line);
        self.st.regain_sent = true;
        if self.cfg.services == ServicesFlavor::Generic {
            self.st.ghost_nick_at = Some(now_ms + GHOST_WAIT_MS);
        }
    }

    fn set_auth(&mut self, state: AuthState, out: &mut Outbox) {
        if self.st.auth != state {
            self.st.auth = state.clone();
            out.events.push(Event::Auth(state));
        }
    }

    fn logged_in(&mut self, account: String, now_ms: u64, out: &mut Outbox) {
        if matches!(&self.st.auth, AuthState::LoggedIn { account: a } if *a == account) {
            return;
        }
        self.set_auth(AuthState::LoggedIn { account }, out);
        self.st.q_login = None;
        if self.st.registered && matches!(self.cfg.auth, AuthConfig::QuakeNet { hide_host: true, .. }) {
            out.send.push(Message::new("MODE", [self.st.nick.as_str(), "+x"]));
        }
        if self.st.autojoin_at.take().is_some() {
            self.autojoin(out);
        }
        self.regain(now_ms, out);
    }

    fn login_failed(&mut self, reason: String, out: &mut Outbox) {
        self.set_auth(AuthState::Failed { reason }, out);
        self.st.q_login = None;
        if self.st.autojoin_at.take().is_some() {
            self.autojoin(out);
        }
    }

    fn on_text(&mut self, msg: &Message, now_ms: u64, out: &mut Outbox) {
        let notice = msg.command == "NOTICE";
        let text = msg.param(1);
        let from = match &msg.source {
            Some(src) if src.user.is_some() || src.host.is_some() => src,
            _ => {
                out.events.push(Event::ServerText { text: text.to_string() });
                return;
            }
        };
        let folded = self.st.isupport.casemapping.fold(&from.nick);
        if self.is_me(msg.param(0)) && SERVICE_NICKS.contains(&folded.as_str()) && (notice || is_q(from)) {
            self.on_service_text(&folded, from, text, now_ms, out);
            out.events.push(Event::ServicesNotice { service: from.nick.clone(), text: text.to_string() });
            return;
        }
        let time = msg.tag("time").and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
        let message = |text: &str, kind| Event::Message {
            target: msg.param(0).to_string(),
            from: from.clone(),
            text: text.to_string(),
            time,
            kind,
        };
        let Some(ctcp) = text.strip_prefix('\x01') else {
            out.events.push(message(text, if notice { MsgKind::Notice } else { MsgKind::Privmsg }));
            return;
        };
        let ctcp = ctcp.strip_suffix('\x01').unwrap_or(ctcp);
        let (command, arg) = ctcp.split_once(' ').unwrap_or((ctcp, ""));
        let command = command.to_ascii_uppercase();
        let nick = &from.nick;
        if command == "ACTION" {
            out.events.push(message(arg, MsgKind::Action));
        } else if notice {
            out.events.push(Event::ServerText { text: format!("CTCP {command} reply from {nick}: {arg}") });
        } else {
            let reply = match command.as_str() {
                "VERSION" => Some("\x01VERSION yap\x01".to_string()),
                "PING" if arg.is_empty() => Some("\x01PING\x01".to_string()),
                "PING" => Some(format!("\x01PING {arg}\x01")),
                _ => None,
            };
            if let Some(reply) = reply {
                out.send.push(Message::new("NOTICE", [nick.clone(), reply]));
            }
            out.events.push(Event::ServerText { text: format!("CTCP {command} from {nick}") });
        }
    }

    /// Login results from NickServ, Undernet X and QuakeNet Q.
    fn on_service_text(&mut self, folded: &str, from: &Source, text: &str, now_ms: u64, out: &mut Outbox) {
        match folded {
            "q" if is_q(from) => {
                if let Some(rest) = text.strip_prefix("CHALLENGE ") {
                    let Some((username, password)) = &self.st.q_login else { return };
                    let mut words = rest.split_whitespace();
                    let challenge = words.next().unwrap_or("");
                    if words.any(|algo| algo == "HMAC-SHA-256") {
                        let response = crate::qauth::challenge_response(username, password, challenge);
                        let line = format!("CHALLENGEAUTH {username} {response} HMAC-SHA-256");
                        out.send.push(services::privmsg(Q_LOGIN, line));
                    } else {
                        self.login_failed("Q does not offer HMAC-SHA-256".into(), out);
                    }
                } else if let Some(account) = text.strip_prefix("You are now logged in as ") {
                    self.logged_in(account.trim_end_matches('.').to_string(), now_ms, out);
                } else if text.starts_with("Username or password incorrect") {
                    self.login_failed(text.to_string(), out);
                } else if text.contains("not available once you have authed")
                    && !matches!(self.st.auth, AuthState::LoggedIn { .. })
                {
                    self.logged_in(self.st.account.clone(), now_ms, out);
                }
            }
            "x" if from.host.as_deref().is_none_or(|h| X_HOSTS.iter().any(|x| h.eq_ignore_ascii_case(x))) => {
                if text.starts_with("AUTHENTICATION SUCCESSFUL") {
                    self.logged_in(self.st.account.clone(), now_ms, out);
                } else if text.starts_with("AUTHENTICATION FAILED") {
                    self.login_failed(text.to_string(), out);
                }
            }
            "nickserv" => {
                let lower = text.to_lowercase();
                if lower.contains("you are now identified") || lower.contains("you are successfully identified") {
                    let account = if self.st.account.is_empty() { self.st.nick.clone() } else { self.st.account.clone() };
                    self.logged_in(account, now_ms, out);
                } else if self.st.auth == AuthState::Pending
                    && (lower.contains("invalid password") || lower.contains("password incorrect"))
                {
                    self.login_failed(text.to_string(), out);
                }
            }
            _ => {}
        }
    }
}

impl State {
    fn new(cfg: &SessionConfig, secrets: &Secrets, now_ms: u64) -> State {
        let auth = match cfg.auth {
            AuthConfig::None => AuthState::NotConfigured,
            AuthConfig::SaslExternal => AuthState::Pending,
            _ if secrets.auth_password.is_none() => AuthState::Failed { reason: "No password set".into() },
            _ => AuthState::Pending,
        };
        let account = match &cfg.auth {
            AuthConfig::SaslPlain { account } | AuthConfig::NickServ { account } => account.clone(),
            AuthConfig::UndernetLoc { username, .. }
            | AuthConfig::UndernetLogin { username }
            | AuthConfig::QuakeNet { username, .. } => username.clone(),
            AuthConfig::None | AuthConfig::SaslExternal => String::new(),
        };
        State {
            nick: cfg.nick.clone(),
            isupport: Isupport::default(),
            registered: false,
            auth,
            account,
            user_modes: String::new(),
            caps_offered: Vec::new(),
            caps: Vec::new(),
            cap_ended: false,
            identify_fallback: false,
            nick_tries: 0,
            autojoin_at: None,
            ghost_nick_at: None,
            regain_sent: false,
            q_login: None,
            last_rx_ms: now_ms,
            pinged: false,
            timed_out: false,
        }
    }
}

fn is_q(from: &Source) -> bool {
    from.nick.eq_ignore_ascii_case("Q") && from.host.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(Q_HOST))
}

fn server_text(msg: &Message) -> Event {
    Event::ServerText { text: msg.params.get(1..).unwrap_or_default().join(" ") }
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn apply_user_modes(modes: &mut String, change: &str) {
    let mut adding = true;
    for c in change.chars() {
        match c {
            '+' => adding = true,
            '-' => adding = false,
            c if adding => {
                if !modes.contains(c) {
                    modes.push(c);
                }
            }
            c => modes.retain(|m| m != c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(auth: AuthConfig, services: ServicesFlavor) -> SessionConfig {
        SessionConfig {
            nick: "nick".into(),
            alt_nicks: vec!["alt1".into()],
            username: "u".into(),
            realname: "r".into(),
            autojoin: vec!["#a".into()],
            auth,
            services,
            join_after_auth: true,
        }
    }

    fn session(auth: AuthConfig, services: ServicesFlavor, password: Option<&str>) -> Session {
        let secrets = Secrets { auth_password: password.map(str::to_string), ..Secrets::default() };
        Session::new(config(auth, services), secrets)
    }

    fn feed(s: &mut Session, line: &str, now_ms: u64) -> Outbox {
        s.on_message(&Message::parse(line).unwrap(), now_ms)
    }

    fn msgs(lines: &[&str]) -> Vec<Message> {
        lines.iter().map(|l| Message::parse(l).unwrap()).collect()
    }

    fn sasl_plain() -> AuthConfig {
        AuthConfig::SaslPlain { account: "acct".into() }
    }

    #[test]
    fn cap_flow_sasl_plain() {
        let mut s = session(sasl_plain(), ServicesFlavor::Atheme, Some("pw"));
        let out = s.on_connected(0);
        assert_eq!(out.send, msgs(&["CAP LS 302", "NICK nick", "USER u 0 * r"]));
        assert!(feed(&mut s, "CAP * LS * :sasl=PLAIN server-time", 1).send.is_empty());
        let out = feed(&mut s, "CAP * LS :multi-prefix", 2);
        assert_eq!(out.send.iter().map(Message::to_line).collect::<Vec<_>>(), ["CAP REQ :sasl server-time multi-prefix"]);
        let out = feed(&mut s, ":srv CAP * ACK :sasl server-time multi-prefix", 3);
        assert_eq!(out.send, msgs(&["AUTHENTICATE PLAIN"]));
        let out = feed(&mut s, "AUTHENTICATE +", 4);
        assert_eq!(out.send, msgs(&["AUTHENTICATE AGFjY3QAcHc="]));
        let out = feed(&mut s, ":srv 900 nick nick!u@h acct :You are now logged in as acct", 5);
        assert_eq!(out.events, [Event::Auth(AuthState::LoggedIn { account: "acct".into() })]);
        assert_eq!(feed(&mut s, ":srv 903 nick :SASL authentication successful", 6).send, msgs(&["CAP END"]));
        let out = feed(&mut s, ":srv 001 nick :Welcome", 7);
        assert_eq!(out.send, msgs(&["JOIN #a"]));
        assert!(s.registered());
    }

    #[test]
    fn sasl_failure_falls_back_to_nickserv() {
        let mut s = session(sasl_plain(), ServicesFlavor::Atheme, Some("pw"));
        s.on_connected(0);
        feed(&mut s, "CAP * LS :sasl", 1);
        feed(&mut s, "CAP * ACK :sasl", 2);
        let out = feed(&mut s, ":srv 904 nick :SASL authentication failed", 3);
        assert_eq!(out.send, msgs(&["CAP END"]));
        assert_eq!(s.auth_state(), &AuthState::Failed { reason: "SASL authentication failed".into() });
        assert!(feed(&mut s, ":srv 908 nick PLAIN :are available SASL mechanisms", 4).send.is_empty());
        let out = feed(&mut s, ":srv 001 nick :Welcome", 5);
        assert_eq!(out.send, msgs(&["PRIVMSG NickServ :IDENTIFY acct pw"]));
        assert_eq!(s.auth_state(), &AuthState::Pending);
    }

    #[test]
    fn sasl_not_offered_falls_back_to_nickserv() {
        let mut s = session(sasl_plain(), ServicesFlavor::Atheme, Some("pw"));
        s.on_connected(0);
        assert_eq!(feed(&mut s, "CAP * LS :away-notify", 1).send, msgs(&["CAP REQ away-notify"]));
        assert_eq!(feed(&mut s, "CAP * ACK :away-notify", 2).send, msgs(&["CAP END"]));
        assert_eq!(feed(&mut s, ":srv 001 nick :Welcome", 3).send, msgs(&["PRIVMSG NickServ :IDENTIFY acct pw"]));
    }

    #[test]
    fn undernet_loc_pass() {
        let auth = AuthConfig::UndernetLoc { username: "u".into(), mode: LocMode::HideRequired };
        let secrets = Secrets { auth_password: Some("p".into()), totp: Some("123456".into()), ..Secrets::default() };
        let mut s = Session::new(config(auth, ServicesFlavor::Undernet), secrets);
        let out = s.on_connected(0);
        assert_eq!(out.send, msgs(&["CAP LS 302", "PASS :+x! u p 123456", "NICK nick", "USER u 0 * r"]));
        assert_eq!(out.send[1].to_line(), "PASS :+x! u p 123456");
        // No CAP support: 001 alone registers and joins at once.
        assert_eq!(feed(&mut s, ":srv 001 nick :Welcome", 1).send, msgs(&["JOIN #a"]));
        assert!(s.registered());
        let out = feed(&mut s, ":X!cservice@undernet.org NOTICE nick :AUTHENTICATION SUCCESSFUL as u!", 2);
        assert_eq!(s.auth_state(), &AuthState::LoggedIn { account: "u".into() });
        assert!(out.events.contains(&Event::ServicesNotice { service: "X".into(), text: "AUTHENTICATION SUCCESSFUL as u!".into() }));
    }

    #[test]
    fn undernet_login_after_welcome() {
        let auth = AuthConfig::UndernetLogin { username: "u".into() };
        let mut s = session(auth, ServicesFlavor::Undernet, Some("p"));
        s.on_connected(0);
        let out = feed(&mut s, ":srv 001 nick :Welcome", 1);
        assert_eq!(out.send, msgs(&["PRIVMSG x@channels.undernet.org :LOGIN u p"]));
        let out = feed(&mut s, ":X!cservice@undernet.org NOTICE nick :AUTHENTICATION FAILED as u", 2);
        assert_eq!(out.send, msgs(&["JOIN #a"]));
        assert_eq!(s.auth_state(), &AuthState::Failed { reason: "AUTHENTICATION FAILED as u".into() });
    }

    #[test]
    fn nickserv_autojoin_waits_for_login() {
        let auth = || AuthConfig::NickServ { account: "acct".into() };
        let mut s = session(auth(), ServicesFlavor::Atheme, Some("pw"));
        s.on_connected(0);
        let out = feed(&mut s, ":srv 001 nick :Welcome", 1000);
        assert_eq!(out.send, msgs(&["PRIVMSG NickServ :IDENTIFY acct pw"]));
        let out = feed(&mut s, ":srv 900 nick nick!u@h acct :You are now logged in as acct", 2000);
        assert_eq!(out.send, msgs(&["JOIN #a"]));
        assert!(s.on_tick(11_000).send.is_empty());

        let mut s = session(auth(), ServicesFlavor::Atheme, Some("pw"));
        s.on_connected(0);
        feed(&mut s, ":srv 001 nick :Welcome", 1000);
        assert!(s.on_tick(10_999).send.is_empty());
        assert_eq!(s.on_tick(11_000).send, msgs(&["JOIN #a"]));
        assert!(s.on_tick(12_000).send.is_empty());
    }

    #[test]
    fn nick_in_use_before_registration() {
        let mut s = session(AuthConfig::None, ServicesFlavor::Atheme, None);
        s.on_connected(0);
        assert_eq!(feed(&mut s, ":srv 433 * nick :Nickname is already in use", 1).send, msgs(&["NICK alt1"]));
        assert_eq!(feed(&mut s, ":srv 433 * alt1 :Nickname is already in use", 2).send, msgs(&["NICK alt1_"]));
        assert_eq!(feed(&mut s, ":srv 433 * alt1_ :Nickname is already in use", 3).send, msgs(&["NICK alt1__"]));
        assert_eq!(s.nick(), "alt1__");
        feed(&mut s, ":srv 001 alt1__ :Welcome", 4);
        assert!(feed(&mut s, ":srv 433 alt1__ x :Nickname is already in use", 5).send.is_empty());
    }

    #[test]
    fn nick_suffix_stays_within_30_chars() {
        let mut cfg = config(AuthConfig::None, ServicesFlavor::None);
        cfg.nick = "n".repeat(30);
        cfg.alt_nicks.clear();
        let mut s = Session::new(cfg, Secrets::default());
        s.on_connected(0);
        let out = feed(&mut s, ":srv 433 * x :in use", 1);
        assert_eq!(out.send, msgs(&[&format!("NICK {}0", "n".repeat(29))]));
    }

    fn regain_lines(flavor: ServicesFlavor) -> (Session, Vec<Message>) {
        let mut s = session(sasl_plain(), flavor, Some("pw"));
        s.on_connected(0);
        feed(&mut s, ":srv 433 * nick :Nickname is already in use", 1);
        feed(&mut s, ":srv 900 alt1 alt1!u@h acct :You are now logged in as acct", 2);
        let out = feed(&mut s, ":srv 001 alt1 :Welcome", 3);
        (s, out.send)
    }

    #[test]
    fn regain_per_flavor() {
        assert_eq!(regain_lines(ServicesFlavor::Atheme).1, msgs(&["JOIN #a", "PRIVMSG NickServ :REGAIN nick"]));
        assert_eq!(regain_lines(ServicesFlavor::Anope).1, msgs(&["JOIN #a", "PRIVMSG NickServ :RECOVER nick"]));
        assert_eq!(regain_lines(ServicesFlavor::Undernet).1, msgs(&["JOIN #a"]));
        let (mut s, sent) = regain_lines(ServicesFlavor::Generic);
        assert_eq!(sent, msgs(&["JOIN #a", "PRIVMSG NickServ :GHOST nick"]));
        assert!(s.on_tick(3002).send.is_empty());
        assert_eq!(s.on_tick(3003).send, msgs(&["NICK nick"]));
    }

    fn quakenet(hide_host: bool) -> Session {
        let auth = AuthConfig::QuakeNet { username: "fishking".into(), hide_host };
        let mut s = session(auth, ServicesFlavor::QuakeNet, Some("ZZZZZZZZZZ"));
        s.on_connected(0);
        let out = feed(&mut s, ":srv 001 nick :Welcome", 1);
        assert_eq!(out.send, msgs(&["PRIVMSG Q@CServe.quakenet.org :CHALLENGE"]));
        s
    }

    const Q_CHALLENGE: &str =
        ":Q!TheQBot@CServe.quakenet.org NOTICE nick :CHALLENGE 12345678901234567890123456789012 HMAC-MD5 HMAC-SHA-1 HMAC-SHA-256 LEGACY-MD5";

    #[test]
    fn quakenet_challenge_login() {
        let mut s = quakenet(true);
        let out = feed(&mut s, Q_CHALLENGE, 2);
        assert_eq!(
            out.send,
            msgs(&["PRIVMSG Q@CServe.quakenet.org :CHALLENGEAUTH fishking 504056d53b2fc4fd783dc4f086dabc59f845d201e650b96dfa95dacc8cac2892 HMAC-SHA-256"])
        );
        let out = feed(&mut s, ":Q!TheQBot@CServe.quakenet.org NOTICE nick :You are now logged in as fishking.", 3);
        assert_eq!(out.send, msgs(&["MODE nick +x", "JOIN #a"]));
        assert_eq!(s.auth_state(), &AuthState::LoggedIn { account: "fishking".into() });
        assert!(s.on_tick(20_000).send.is_empty());
    }

    #[test]
    fn quakenet_failures_and_spoofs() {
        let mut s = quakenet(false);
        let spoof = Q_CHALLENGE.replace("CServe.quakenet.org", "evil.example");
        assert!(feed(&mut s, &spoof, 2).send.is_empty());
        let out = feed(&mut s, ":Q!x@evil.example NOTICE nick :You are now logged in as fishking.", 3);
        assert!(out.send.is_empty());
        assert_eq!(s.auth_state(), &AuthState::Pending);

        let out = feed(&mut s, ":Q!TheQBot@CServe.quakenet.org NOTICE nick :CHALLENGE 1234 HMAC-MD5 LEGACY-MD5", 4);
        assert_eq!(out.send, msgs(&["JOIN #a"]));
        assert_eq!(s.auth_state(), &AuthState::Failed { reason: "Q does not offer HMAC-SHA-256".into() });

        let mut s = quakenet(false);
        feed(&mut s, Q_CHALLENGE, 2);
        let out = feed(&mut s, ":Q!TheQBot@CServe.quakenet.org NOTICE nick :Username or password incorrect.", 3);
        assert_eq!(out.send, msgs(&["JOIN #a"]));
        assert_eq!(s.auth_state(), &AuthState::Failed { reason: "Username or password incorrect.".into() });
    }

    #[test]
    fn service_login_quakenet() {
        let mut s = session(AuthConfig::None, ServicesFlavor::QuakeNet, None);
        s.on_connected(0);
        feed(&mut s, ":srv 001 nick :Welcome", 1);
        let out = s.service_login("fishking", "ZZZZZZZZZZ", None, 2);
        assert_eq!(out.send, msgs(&["PRIVMSG Q@CServe.quakenet.org :CHALLENGE"]));
        assert_eq!(feed(&mut s, Q_CHALLENGE, 3).send.len(), 1);
        feed(&mut s, ":Q!TheQBot@CServe.quakenet.org PRIVMSG nick :CHALLENGEAUTH is not available once you have authed.", 4);
        assert_eq!(s.auth_state(), &AuthState::LoggedIn { account: "fishking".into() });
    }

    #[test]
    fn keepalive() {
        let mut s = session(AuthConfig::None, ServicesFlavor::None, None);
        s.on_connected(0);
        assert_eq!(feed(&mut s, "PING :abc", 1000).send, msgs(&["PONG abc"]));
        assert!(s.on_tick(60_999).send.is_empty());
        assert_eq!(s.on_tick(61_000).send, msgs(&["PING yap"]));
        assert!(s.on_tick(62_000).send.is_empty());
        assert!(s.on_tick(150_999).events.is_empty());
        assert_eq!(s.on_tick(151_000).events, [Event::TimedOut]);
    }

    #[test]
    fn events() {
        let mut s = session(AuthConfig::None, ServicesFlavor::Atheme, None);
        s.on_connected(0);
        feed(&mut s, ":srv 001 me :Welcome", 1);
        let out = feed(&mut s, "@time=2026-01-01T00:00:00.000Z :a!b@c PRIVMSG #yap :\x01ACTION waves\x01", 2);
        let Event::Message { target, from, text, time, kind } = &out.events[0] else { panic!("{out:?}") };
        assert_eq!((target.as_str(), from.nick.as_str(), text.as_str(), *kind), ("#yap", "a", "waves", MsgKind::Action));
        assert_eq!(time.unwrap().to_rfc3339(), "2026-01-01T00:00:00+00:00");

        let out = feed(&mut s, ":a!b@c PRIVMSG me :\x01VERSION\x01", 3);
        assert_eq!(out.send, msgs(&["NOTICE a :\x01VERSION yap\x01"]));

        let out = feed(&mut s, ":srv 353 me = #yap :@+op!u@h v", 4);
        assert_eq!(
            out.events,
            [Event::Names { channel: "#yap".into(), members: vec![("@+".into(), "op".into()), (String::new(), "v".into())] }]
        );
        let out = feed(&mut s, ":a!b@c JOIN #yap acct :Real Name", 5);
        assert_eq!(
            out.events,
            [Event::Joined { channel: "#yap".into(), nick: "a".into(), user_host: Some("b@c".into()), account: Some("acct".into()) }]
        );
        feed(&mut s, ":me MODE me :+iw", 6);
        feed(&mut s, ":me MODE me :-w+x", 7);
        assert_eq!(s.user_modes(), "ix");
        feed(&mut s, ":ME!u@h NICK :me2", 8);
        assert_eq!(s.nick(), "me2");
        assert!(s.is_me("ME2"));
        let out = feed(&mut s, ":srv 372 me2 :- motd line", 9);
        assert_eq!(out.events, [Event::ServerText { text: "- motd line".into() }]);
        let out = feed(&mut s, ":irc.srv NOTICE * :*** Looking up your hostname", 10);
        assert_eq!(out.events, [Event::ServerText { text: "*** Looking up your hostname".into() }]);
    }
}
