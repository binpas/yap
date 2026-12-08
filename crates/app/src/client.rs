//! Every network: its session, socket, send queue and buffers.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use indexmap::IndexMap;
use yap_core::command::{self, Command};
use yap_core::config::{AuthMethod, Config, NetworkConfig};
use yap_core::format;
use yap_core::proto::{Message, Source};
use yap_core::session::{AuthState, Event, MsgKind, Secrets, Session};
use yap_core::throttle::Throttle;

use crate::buffer::{Buffer, BufferId, BufferKind, Line, LineKind};
use crate::media;
use crate::net::{self, ConnectTarget, Connection, NetEvent};
use crate::secrets::{self, SecretKind};
use crate::storage;

const SERVICES_LOG: usize = 200;
const RETRY_DELAYS: [u64; 6] = [2, 4, 8, 16, 32, 60];

pub fn now_ms() -> u64 {
    Utc::now().timestamp_millis() as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Disconnected,
    Connecting,
    Connected,
    Registered,
}

pub struct Network {
    pub id: usize,
    pub cfg: NetworkConfig,
    pub session: Session,
    conn: Option<Connection>,
    pub status: Status,
    queue: VecDeque<Message>,
    throttle: Throttle,
    pub buffers: IndexMap<String, Entity<Buffer>>,
    retry: u32,
    user_disconnect: bool,
    generation: u64,
    registered_at: Option<u64>,
    pub services_log: VecDeque<SharedString>,
    /// Secrets of the last connect, for reconnects (TOTP codes are single-use).
    secrets: Secrets,
    tasks: Vec<Task<()>>,
    reconnect: Option<Task<()>>,
}

impl Network {
    pub fn server_buffer(&self) -> &Entity<Buffer> {
        &self.buffers[""]
    }

    pub fn fold(&self, name: &str) -> String {
        self.session.isupport().casemapping.fold(name)
    }

    pub fn is_connected(&self) -> bool {
        self.conn.is_some()
    }
}

pub enum ClientEvent {
    BufferOpened(BufferId),
    BufferClosed(BufferId),
    NetworksChanged,
    /// The reconnect delay passed; the workspace runs the connect flow (it may ask for a TOTP code).
    Reconnect(usize),
    /// A message for a notification.
    Notify(SharedString),
}

/// What the composer asks of the window.
pub enum UiRequest {
    OpenBuffer(BufferId),
    LoginDialog(usize),
    Connect(usize),
}

pub struct Client {
    pub config: Config,
    pub networks: Vec<Network>,
    next_id: usize,
    session_secrets: HashMap<(String, SecretKind), String>,
    pub active: Option<BufferId>,
}

impl EventEmitter<ClientEvent> for Client {}

pub struct GlobalClient(pub Entity<Client>);

impl Global for GlobalClient {}

pub fn client(cx: &App) -> Entity<Client> {
    cx.global::<GlobalClient>().0.clone()
}

impl Client {
    pub fn new(config: Config, cx: &mut Context<Self>) -> Client {
        let mut client = Client {
            config: Config {
                networks: Vec::new(),
                ..config.clone()
            },
            networks: Vec::new(),
            next_id: 1,
            session_secrets: HashMap::new(),
            active: None,
        };
        for cfg in config.networks {
            client.insert_network(cfg, cx);
        }
        client
    }

    fn insert_network(&mut self, cfg: NetworkConfig, cx: &mut Context<Self>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let server =
            cx.new(|cx| Buffer::new((id, String::new()), &cfg.name, BufferKind::Server, cx));
        let mut buffers = IndexMap::new();
        buffers.insert(String::new(), server);
        self.config.networks.push(cfg.clone());
        self.networks.push(Network {
            id,
            session: Session::new(cfg.session_config(), Secrets::default()),
            cfg,
            conn: None,
            status: Status::Disconnected,
            queue: VecDeque::new(),
            throttle: Throttle::new(4, 2000),
            buffers,
            retry: 0,
            user_disconnect: false,
            generation: 0,
            registered_at: None,
            services_log: VecDeque::new(),
            secrets: Secrets::default(),
            tasks: Vec::new(),
            reconnect: None,
        });
        id
    }

    pub fn network(&self, id: usize) -> Option<&Network> {
        self.networks.iter().find(|n| n.id == id)
    }

    fn network_mut(&mut self, id: usize) -> Option<&mut Network> {
        self.networks.iter_mut().find(|n| n.id == id)
    }

    pub fn buffer(&self, id: &BufferId) -> Option<Entity<Buffer>> {
        self.network(id.0)?.buffers.get(&id.1).cloned()
    }

    pub fn save_config(&self, cx: &mut Context<Self>) {
        if let Err(error) = storage::save_config(&self.config) {
            cx.emit(ClientEvent::Notify(
                format!("Config not saved: {error}").into(),
            ));
        }
    }

    pub fn add_network(&mut self, cfg: NetworkConfig, cx: &mut Context<Self>) -> usize {
        let id = self.insert_network(cfg, cx);
        self.save_config(cx);
        cx.emit(ClientEvent::NetworksChanged);
        cx.notify();
        id
    }

    pub fn update_network(&mut self, id: usize, cfg: NetworkConfig, cx: &mut Context<Self>) {
        let Some(ix) = self.networks.iter().position(|n| n.id == id) else {
            return;
        };
        let old_name = self.networks[ix].cfg.name.clone();
        if old_name != cfg.name {
            self.move_secrets(&old_name, &cfg.name, cx);
        }
        self.config.networks[ix] = cfg.clone();
        let net = &mut self.networks[ix];
        net.cfg = cfg;
        let name: SharedString = net.cfg.name.clone().into();
        net.server_buffer().update(cx, |b, cx| {
            b.display_name = name;
            cx.notify();
        });
        self.save_config(cx);
        cx.emit(ClientEvent::NetworksChanged);
        cx.notify();
    }

    pub fn remove_network(&mut self, id: usize, cx: &mut Context<Self>) {
        self.disconnect(id, None, cx);
        let Some(ix) = self.networks.iter().position(|n| n.id == id) else {
            return;
        };
        let net = self.networks.remove(ix);
        self.config.networks.remove(ix);
        if self.active.as_ref().is_some_and(|active| active.0 == id) {
            self.active = None;
        }
        for kind in [SecretKind::Auth, SecretKind::Server] {
            self.session_secrets.remove(&(net.cfg.name.clone(), kind));
            if let Err(error) = secrets::delete(&net.cfg.name, kind) {
                cx.emit(ClientEvent::Notify(format!("Keyring: {error}").into()));
            }
        }
        for key in net.buffers.keys() {
            cx.emit(ClientEvent::BufferClosed((id, key.clone())));
        }
        self.save_config(cx);
        cx.emit(ClientEvent::NetworksChanged);
        cx.notify();
    }

    fn move_secrets(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        for kind in [SecretKind::Auth, SecretKind::Server] {
            if let Some(value) = self.session_secrets.remove(&(old.to_string(), kind)) {
                self.session_secrets.insert((new.to_string(), kind), value);
            }
            if let Ok(Some(value)) = secrets::get(old, kind) {
                let moved =
                    secrets::set(new, kind, &value).and_then(|_| secrets::delete(old, kind));
                if let Err(error) = moved {
                    cx.emit(ClientEvent::Notify(format!("Keyring: {error}").into()));
                }
            }
        }
    }

    /// A password from this session, else the keyring.
    pub fn secret(
        &self,
        network: &str,
        kind: SecretKind,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if let Some(value) = self.session_secrets.get(&(network.to_string(), kind)) {
            return Some(value.clone());
        }
        match secrets::get(network, kind) {
            Ok(value) => value,
            Err(error) => {
                cx.emit(ClientEvent::Notify(
                    format!("System keyring unavailable: {error}").into(),
                ));
                None
            }
        }
    }

    /// Keeps a password: in the keyring when asked and possible, else until yap quits.
    pub fn set_secret(
        &mut self,
        network: &str,
        kind: SecretKind,
        value: String,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        if value.is_empty() {
            self.session_secrets.remove(&(network.to_string(), kind));
            let _ = secrets::delete(network, kind);
            return;
        }
        if keep && secrets::KEYRING {
            match secrets::set(network, kind, &value) {
                Ok(()) => {
                    self.session_secrets.remove(&(network.to_string(), kind));
                    return;
                }
                Err(error) => cx.emit(ClientEvent::Notify(
                    format!("System keyring unavailable: {error}. yap keeps the password until you quit.").into(),
                )),
            }
        }
        self.session_secrets
            .insert((network.to_string(), kind), value);
    }

    pub fn needs_auth_password(cfg: &NetworkConfig) -> bool {
        cfg.auth.method.needs_password()
    }

    pub fn needs_totp(cfg: &NetworkConfig) -> bool {
        cfg.auth.totp
            && matches!(
                cfg.auth.method,
                AuthMethod::UndernetLoc | AuthMethod::UndernetLogin
            )
    }

    pub fn connect_target(&self, cfg: &NetworkConfig) -> Result<ConnectTarget, String> {
        if cfg!(target_family = "wasm") {
            if !cfg.websocket.trim().is_empty() {
                return Ok(ConnectTarget::WebSocket {
                    url: cfg.websocket.trim().to_string(),
                });
            }
            let gateway = self.config.web.gateway_url.trim().trim_end_matches('/');
            if gateway.is_empty() {
                return Err(format!(
                    "Set the yap-gateway URL to connect to {}.",
                    cfg.name
                ));
            }
            let ws = if let Some(rest) = gateway.strip_prefix("https://") {
                format!("wss://{rest}")
            } else if let Some(rest) = gateway.strip_prefix("http://") {
                format!("ws://{rest}")
            } else {
                gateway.to_string()
            };
            let host: String = url::form_urlencoded::byte_serialize(cfg.host.as_bytes()).collect();
            return Ok(ConnectTarget::WebSocket {
                url: format!(
                    "{ws}/irc?host={host}&port={}&tls={}",
                    cfg.port,
                    u8::from(cfg.tls)
                ),
            });
        }
        Ok(ConnectTarget::Tcp {
            host: cfg.host.clone(),
            port: cfg.port,
            tls: cfg.tls,
            tls_verify: cfg.tls_verify,
            client_cert: (!cfg.client_cert.trim().is_empty())
                .then(|| cfg.client_cert.trim().into()),
        })
    }

    /// The secrets a connect would use, without TOTP.
    pub fn stored_secrets(&self, id: usize, cx: &mut Context<Self>) -> Secrets {
        let Some(net) = self.network(id) else {
            return Secrets::default();
        };
        let name = net.cfg.name.clone();
        let auth = Self::needs_auth_password(&net.cfg)
            .then(|| self.secret(&name, SecretKind::Auth, cx))
            .flatten();
        Secrets {
            server_password: self.secret(&name, SecretKind::Server, cx),
            auth_password: auth,
            totp: None,
        }
    }

    pub fn start(
        &mut self,
        id: usize,
        secrets: Secrets,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let target = {
            let net = self.network(id).ok_or("No such network")?;
            self.connect_target(&net.cfg)?
        };
        self.drop_connection(id, cx);
        let connector = net::connector(cx);
        let net = self.network_mut(id).ok_or("No such network")?;
        net.generation += 1;
        let generation = net.generation;
        net.user_disconnect = false;
        net.reconnect = None;
        net.session = Session::new(net.cfg.session_config(), secrets.clone());
        net.secrets = Secrets {
            totp: None,
            ..secrets
        };
        net.queue.clear();
        net.throttle = Throttle::new(4, 2000);
        net.status = Status::Connecting;
        let (events_tx, events_rx) = async_channel::unbounded();
        net.conn = Some(connector.connect(target, events_tx));
        let address = format!(
            "Connecting to {}:{}{}…",
            net.cfg.host,
            net.cfg.port,
            if net.cfg.tls { " (TLS)" } else { "" }
        );
        net.server_buffer().update(cx, |b, cx| {
            b.push_line(Line::info(LineKind::Info, address), cx)
        });

        let reader = cx.spawn(async move |this, cx| {
            while let Ok(event) = events_rx.recv().await {
                let alive = this.update(cx, |client, cx| {
                    client.on_net_event(id, generation, event, cx)
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |client, cx| client.tick(id, generation, cx));
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        let drain = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let alive = this.update(cx, |client, _| client.drain(id, generation));
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        if let Some(net) = self.network_mut(id) {
            net.tasks = vec![reader, ticker, drain];
        }
        cx.notify();
        Ok(())
    }

    fn drop_connection(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(net) = self.network_mut(id) else {
            return;
        };
        if let Some(conn) = net.conn.take() {
            conn.close();
        }
        net.tasks.clear();
        net.generation += 1;
        net.queue.clear();
        net.status = Status::Disconnected;
        net.registered_at = None;
        let parted: Vec<_> = net.buffers.values().cloned().collect();
        for buffer in parted {
            buffer.update(cx, |b, cx| {
                b.parted = b.kind == BufferKind::Channel;
                b.members.clear();
                cx.notify();
            });
        }
    }

    /// User disconnect: QUIT when connected, no reconnect.
    pub fn disconnect(&mut self, id: usize, quit: Option<Message>, cx: &mut Context<Self>) {
        let Some(net) = self.network_mut(id) else {
            return;
        };
        net.user_disconnect = true;
        net.reconnect = None;
        if let Some(conn) = &net.conn {
            let quit = quit.unwrap_or_else(|| Message::new("QUIT", ["yap"]));
            conn.send(quit.to_line());
        }
        let was_connected = net.conn.is_some();
        self.drop_connection(id, cx);
        if was_connected && let Some(net) = self.network(id) {
            net.server_buffer().update(cx, |b, cx| {
                b.push_line(Line::info(LineKind::Info, "Disconnected"), cx)
            });
        }
        cx.notify();
    }

    pub fn send(&mut self, id: usize, msg: Message) {
        let Some(net) = self.network_mut(id) else {
            return;
        };
        let Some(conn) = &net.conn else { return };
        if matches!(msg.command.as_str(), "PONG" | "PING") {
            conn.send(msg.to_line());
        } else {
            net.queue.push_back(msg);
            let generation = net.generation;
            self.drain(id, generation);
        }
    }

    fn drain(&mut self, id: usize, generation: u64) -> bool {
        let Some(net) = self.network_mut(id) else {
            return false;
        };
        if net.generation != generation {
            return false;
        }
        let Some(conn) = &net.conn else { return false };
        let now = now_ms();
        while !net.queue.is_empty() && net.throttle.take(now) {
            if let Some(msg) = net.queue.pop_front() {
                conn.send(msg.to_line());
            }
        }
        true
    }

    fn tick(&mut self, id: usize, generation: u64, cx: &mut Context<Self>) -> bool {
        let now = now_ms();
        let Some(net) = self.network_mut(id) else {
            return false;
        };
        if net.generation != generation || net.conn.is_none() {
            return false;
        }
        if net.status == Status::Connecting {
            return true;
        }
        if net
            .registered_at
            .is_some_and(|at| now.saturating_sub(at) >= 60_000)
        {
            net.retry = 0;
        }
        let outbox = net.session.on_tick(now);
        self.apply(id, outbox.send, outbox.events, cx);
        true
    }

    fn on_net_event(
        &mut self,
        id: usize,
        generation: u64,
        event: NetEvent,
        cx: &mut Context<Self>,
    ) {
        let now = now_ms();
        let Some(net) = self.network_mut(id) else {
            return;
        };
        if net.generation != generation {
            return;
        }
        match event {
            NetEvent::Connected => {
                net.status = Status::Connected;
                let outbox = net.session.on_connected(now);
                self.apply(id, outbox.send, outbox.events, cx);
            }
            NetEvent::Line(line) => {
                let Ok(msg) = Message::parse(&line) else {
                    return;
                };
                let outbox = net.session.on_message(&msg, now);
                self.apply(id, outbox.send, outbox.events, cx);
            }
            NetEvent::Closed(reason) => {
                let text = match reason {
                    Some(reason) => format!("Disconnected: {reason}"),
                    None => "Disconnected".to_string(),
                };
                net.server_buffer().clone().update(cx, |b, cx| {
                    b.push_line(Line::info(LineKind::Error, text), cx)
                });
                self.connection_lost(id, cx);
            }
        }
        cx.notify();
    }

    fn connection_lost(&mut self, id: usize, cx: &mut Context<Self>) {
        self.drop_connection(id, cx);
        let Some(net) = self.network_mut(id) else {
            return;
        };
        if net.user_disconnect {
            return;
        }
        let delay = RETRY_DELAYS[(net.retry as usize).min(RETRY_DELAYS.len() - 1)];
        net.retry += 1;
        let note = format!("Reconnecting in {delay} s…");
        net.server_buffer().clone().update(cx, |b, cx| {
            b.push_line(Line::info(LineKind::Info, note), cx)
        });
        net.reconnect = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(delay))
                .await;
            let _ = this.update(cx, |_, cx| cx.emit(ClientEvent::Reconnect(id)));
        }));
    }

    /// Secrets for a reconnect, or None when a fresh TOTP code is needed.
    pub fn reconnect_secrets(&self, id: usize) -> Option<Secrets> {
        let net = self.network(id)?;
        (!Self::needs_totp(&net.cfg)).then(|| net.secrets.clone())
    }

    /// UI-started services login (X LOGIN, Q CHALLENGEAUTH or IDENTIFY).
    pub fn service_login(
        &mut self,
        id: usize,
        username: &str,
        password: &str,
        totp: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(net) = self.network_mut(id) else {
            return;
        };
        let outbox = net
            .session
            .service_login(username, password, totp, now_ms());
        self.apply(id, outbox.send, outbox.events, cx);
        cx.notify();
    }

    fn apply(&mut self, id: usize, send: Vec<Message>, events: Vec<Event>, cx: &mut Context<Self>) {
        for msg in send {
            self.send(id, msg);
        }
        for event in events {
            self.route(id, event, cx);
        }
    }

    /// The buffer for a target, created when missing.
    pub fn ensure_buffer(
        &mut self,
        id: usize,
        target: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Buffer>> {
        let net = self.network_mut(id)?;
        let key = net.fold(target);
        if let Some(buffer) = net.buffers.get(&key) {
            return Some(buffer.clone());
        }
        let kind = if net.session.isupport().is_channel(target) {
            BufferKind::Channel
        } else {
            BufferKind::Query
        };
        let buffer = cx.new(|cx| Buffer::new((id, key.clone()), target, kind, cx));
        net.buffers.insert(key.clone(), buffer.clone());
        cx.emit(ClientEvent::BufferOpened((id, key)));
        Some(buffer)
    }

    fn server_line(&self, id: usize, line: Line, cx: &mut Context<Self>) {
        if let Some(net) = self.network(id) {
            net.server_buffer()
                .clone()
                .update(cx, |b, cx| b.push_line(line, cx));
        }
    }

    fn route(&mut self, id: usize, event: Event, cx: &mut Context<Self>) {
        let Some(net) = self.network(id) else { return };
        let cm = net.session.isupport().casemapping;
        match event {
            Event::Registered { nick } => {
                if let Some(net) = self.network_mut(id) {
                    net.status = Status::Registered;
                    net.registered_at = Some(now_ms());
                }
                self.server_line(
                    id,
                    Line::info(LineKind::Info, format!("Registered as {nick}")),
                    cx,
                );
            }
            Event::NickChanged { old, new } => {
                let text = format!("{old} is now known as {new}");
                let me = net.session.is_me(&new);
                let buffers: Vec<_> = net.buffers.values().cloned().collect();
                let old_key = cm.fold(&old);
                let new_key = cm.fold(&new);
                let Some(net) = self.network_mut(id) else {
                    return;
                };
                let can_move = old_key != new_key && !net.buffers.contains_key(&new_key);
                if can_move && let Some(query) = net.buffers.shift_remove(&old_key) {
                    net.buffers.insert(new_key.clone(), query);
                    if let Some(active) = self.active.as_mut()
                        && active.0 == id
                        && active.1 == old_key
                    {
                        active.1.clone_from(&new_key);
                    }
                }
                for buffer in buffers {
                    buffer.update(cx, |b, cx| {
                        let query = b.kind == BufferKind::Query && cm.eq(&b.display_name, &old);
                        if b.rename_member(cm, &old, &new) || query {
                            if query && (can_move || old_key == new_key) {
                                b.display_name = new.clone().into();
                                b.id.1.clone_from(&new_key);
                            }
                            b.push_line(Line::info(LineKind::Nick, text.clone()), cx);
                        }
                    });
                }
                cx.emit(ClientEvent::NetworksChanged);
                if me {
                    self.server_line(
                        id,
                        Line::info(LineKind::Nick, format!("You are now known as {new}")),
                        cx,
                    );
                }
            }
            Event::Joined {
                channel,
                nick,
                user_host,
                ..
            } => {
                let me = net.session.is_me(&nick);
                let Some(buffer) = self.ensure_buffer(id, &channel, cx) else {
                    return;
                };
                buffer.update(cx, |b, cx| {
                    if me {
                        b.parted = false;
                        b.members.clear();
                    }
                    let who = match &user_host {
                        Some(uh) => format!("{nick} ({uh}) joined"),
                        None => format!("{nick} joined"),
                    };
                    b.add_member(cm, &nick, "", user_host);
                    b.push_line(Line::info(LineKind::Join, who), cx);
                });
                cx.emit(ClientEvent::NetworksChanged);
            }
            Event::Parted {
                channel,
                nick,
                reason,
            } => {
                let me = net.session.is_me(&nick);
                let Some(buffer) = net.buffers.get(&cm.fold(&channel)).cloned() else {
                    return;
                };
                buffer.update(cx, |b, cx| {
                    if me {
                        b.parted = true;
                        b.members.clear();
                    } else {
                        b.remove_member(cm, &nick);
                    }
                    b.push_line(
                        Line::info(
                            LineKind::Part,
                            with_reason(format!("{nick} left"), reason.as_deref()),
                        ),
                        cx,
                    );
                });
            }
            Event::Kicked {
                channel,
                nick,
                by,
                reason,
            } => {
                let me = net.session.is_me(&nick);
                let Some(buffer) = net.buffers.get(&cm.fold(&channel)).cloned() else {
                    return;
                };
                buffer.update(cx, |b, cx| {
                    if me {
                        b.parted = true;
                        b.members.clear();
                    } else {
                        b.remove_member(cm, &nick);
                    }
                    b.push_line(
                        Line::info(
                            LineKind::Kick,
                            with_reason(format!("{by} kicked {nick}"), reason.as_deref()),
                        ),
                        cx,
                    );
                });
            }
            Event::Quit { nick, reason } => {
                let text = with_reason(format!("{nick} quit"), reason.as_deref());
                let buffers: Vec<_> = net.buffers.values().cloned().collect();
                for buffer in buffers {
                    buffer.update(cx, |b, cx| {
                        let query = b.kind == BufferKind::Query && cm.eq(&b.display_name, &nick);
                        if b.remove_member(cm, &nick) || query {
                            b.push_line(Line::info(LineKind::Quit, text.clone()), cx);
                        }
                    });
                }
            }
            Event::Message {
                target,
                from,
                text,
                time,
                kind,
            } => self.route_message(id, target, from, text, time, kind, cx),
            Event::Topic { channel, topic, by } => {
                let Some(buffer) = self.ensure_buffer(id, &channel, cx) else {
                    return;
                };
                buffer.update(cx, |b, cx| {
                    b.topic = Some(format::parse(&topic).0.into());
                    let text = match by {
                        Some(by) => format!("{by} changed the topic to: {topic}"),
                        None => format!("Topic: {topic}"),
                    };
                    b.push_line(Line::info(LineKind::Topic, text), cx);
                });
            }
            Event::Names { channel, members } => {
                if let Some(buffer) = net.buffers.get(&cm.fold(&channel)).cloned() {
                    buffer.update(cx, |b, _| b.names_chunk(cm, &members));
                }
            }
            Event::NamesEnd { channel } => {
                if let Some(buffer) = net.buffers.get(&cm.fold(&channel)).cloned() {
                    buffer.update(cx, |b, cx| {
                        b.names_end();
                        cx.notify();
                    });
                }
            }
            Event::Mode {
                target,
                by,
                modes,
                args,
            } => {
                let is = net.session.isupport().clone();
                let text = format!(
                    "{by} sets mode {modes}{}{}",
                    if args.is_empty() { "" } else { " " },
                    args.join(" ")
                );
                match net
                    .buffers
                    .get(&cm.fold(&target))
                    .cloned()
                    .filter(|_| is.is_channel(&target))
                {
                    Some(buffer) => buffer.update(cx, |b, cx| {
                        b.apply_modes(&is, &modes, &args);
                        b.push_line(Line::info(LineKind::Mode, text), cx);
                    }),
                    None => self.server_line(id, Line::info(LineKind::Mode, text), cx),
                }
            }
            Event::ServerText { text } => {
                self.server_line(id, Line::info(LineKind::Info, text), cx)
            }
            Event::ServicesNotice { service, text } => {
                if let Some(net) = self.network_mut(id) {
                    net.services_log
                        .push_back(format!("{service}: {}", format::parse(&text).0).into());
                    while net.services_log.len() > SERVICES_LOG {
                        net.services_log.pop_front();
                    }
                }
                self.server_line(
                    id,
                    Line::new(LineKind::Notice, Some(&service), &text, Local::now()),
                    cx,
                );
            }
            Event::Auth(state) => {
                let text = match state {
                    AuthState::LoggedIn { account } => format!("Logged in as {account}"),
                    AuthState::Failed { reason } => format!("Login failed: {reason}"),
                    AuthState::Pending | AuthState::NotConfigured => return,
                };
                self.server_line(id, Line::info(LineKind::Info, text), cx);
            }
            Event::Error { text } => self.server_line(id, Line::info(LineKind::Error, text), cx),
            Event::TimedOut => {
                self.server_line(id, Line::info(LineKind::Error, "Connection timed out"), cx);
                self.connection_lost(id, cx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn route_message(
        &mut self,
        id: usize,
        target: String,
        from: Source,
        text: String,
        time: Option<DateTime<Utc>>,
        kind: MsgKind,
        cx: &mut Context<Self>,
    ) {
        let Some(net) = self.network(id) else { return };
        let is_channel = net.session.isupport().is_channel(&target);
        let from_server = from.user.is_none() && (from.nick.contains('.') || from.nick.is_empty());
        let own_nick = net.session.nick().to_string();
        let cm = net.session.isupport().casemapping;
        let buffer = if is_channel {
            self.ensure_buffer(id, &target, cx)
        } else if from_server || !net.session.registered() {
            Some(net.server_buffer().clone())
        } else if kind == MsgKind::Notice && net.buffers.get(&cm.fold(&from.nick)).is_none() {
            Some(net.server_buffer().clone())
        } else {
            self.ensure_buffer(id, &from.nick, cx)
        };
        let Some(buffer) = buffer else { return };
        let line_kind = match kind {
            MsgKind::Privmsg => LineKind::Msg,
            MsgKind::Action => LineKind::Action,
            MsgKind::Notice => LineKind::Notice,
        };
        let time = time
            .map(|t| t.with_timezone(&Local))
            .unwrap_or_else(Local::now);
        let mut line = Line::new(line_kind, Some(&from.nick), &text, time);
        line.highlight =
            !cm.eq(&from.nick, &own_nick) && format::mentions(&line.text, &own_nick, cm);
        let channel = is_channel.then_some(target.as_str());
        self.attach_media(id, channel, &mut line, cx);
        buffer.update(cx, |b, cx| b.push_line(line, cx));
        cx.emit(ClientEvent::NetworksChanged);
    }

    fn attach_media(
        &self,
        id: usize,
        channel: Option<&str>,
        line: &mut Line,
        cx: &mut Context<Self>,
    ) {
        let Some(net) = self.network(id) else { return };
        let store = media::store(cx);
        for (_, url) in &line.links {
            let mid = store.update(cx, |m, _| m.id_for(url));
            line.media.push(mid);
            let host = url.host_str().unwrap_or("");
            if yap_core::media::autoload(&self.config.media, &net.cfg, channel, host) {
                store.update(cx, |m, cx| m.load(mid, cx));
            }
        }
    }

    /// Your own message, shown where it went (servers do not echo it back).
    fn echo(&mut self, id: usize, msg: &Message, cx: &mut Context<Self>) {
        let kind = match msg.command.as_str() {
            "PRIVMSG" => LineKind::Msg,
            "NOTICE" => LineKind::Notice,
            _ => return,
        };
        let (target, text) = (msg.param(0).to_string(), msg.param(1));
        let Some(net) = self.network(id) else { return };
        let nick = net.session.nick().to_string();
        let channel_target = net.session.isupport().is_channel(&target);
        let (kind, text) = match text.strip_prefix("\u{1}ACTION ") {
            Some(action) => (
                LineKind::Action,
                action.trim_end_matches('\u{1}').to_string(),
            ),
            None => (kind, text.to_string()),
        };
        let services = [
            "nickserv",
            "chanserv",
            "x",
            "q",
            "x@channels.undernet.org",
            "q@cserve.quakenet.org",
        ];
        let buffer = if !channel_target && services.contains(&target.to_ascii_lowercase().as_str())
        {
            net.server_buffer().clone()
        } else {
            match self.ensure_buffer(id, &target, cx) {
                Some(buffer) => buffer,
                None => return,
            }
        };
        let mut line = Line::new(kind, Some(&nick), &text, Local::now());
        self.attach_media(id, channel_target.then_some(target.as_str()), &mut line, cx);
        buffer.update(cx, |b, cx| b.push_line(line, cx));
    }

    /// Runs what the user typed in a buffer.
    pub fn submit(
        &mut self,
        buffer: &BufferId,
        input: &str,
        cx: &mut Context<Self>,
    ) -> Option<UiRequest> {
        let id = buffer.0;
        let entity = self.buffer(buffer)?;
        let target = {
            let b = entity.read(cx);
            (b.kind != BufferKind::Server).then(|| b.display_name.to_string())
        };
        let net = self.network(id)?;
        let command = command::parse_input(input, target.as_deref(), net.session.isupport());
        let connected = net.conn.is_some();
        let sensitive =
            matches!(&command, Command::Send(messages) if messages.iter().any(sensitive_message));
        if !sensitive && !input.trim().is_empty() {
            entity.update(cx, |b, _| b.push_history(input));
        }
        match command {
            Command::Send(messages) => {
                if !connected && !messages.is_empty() {
                    entity.update(cx, |b, cx| {
                        b.push_line(Line::info(LineKind::Error, "Not connected"), cx)
                    });
                    return None;
                }
                for msg in messages {
                    if !sensitive_message(&msg) {
                        self.echo(id, &msg, cx);
                    }
                    self.send(id, msg);
                }
                None
            }
            Command::Quit(msg) => {
                self.disconnect(id, Some(msg), cx);
                None
            }
            Command::OpenQuery(nick) => {
                let buffer = self.ensure_buffer(id, &nick, cx)?;
                Some(UiRequest::OpenBuffer(buffer.read(cx).id.clone()))
            }
            Command::Close => {
                self.close_buffer(buffer, cx);
                None
            }
            Command::Connect => Some(UiRequest::Connect(id)),
            Command::Disconnect => {
                self.disconnect(id, None, cx);
                None
            }
            Command::LoginDialog => Some(UiRequest::LoginDialog(id)),
            Command::Error(text) => {
                entity.update(cx, |b, cx| {
                    b.push_line(Line::info(LineKind::Error, text), cx)
                });
                None
            }
        }
    }

    /// PART a joined channel, else forget the buffer. The server buffer stays.
    pub fn close_buffer(&mut self, buffer: &BufferId, cx: &mut Context<Self>) {
        let Some(entity) = self.buffer(buffer) else {
            return;
        };
        let (kind, parted, name) = {
            let b = entity.read(cx);
            (b.kind, b.parted, b.display_name.to_string())
        };
        match kind {
            BufferKind::Server => {}
            BufferKind::Channel
                if !parted && self.network(buffer.0).is_some_and(Network::is_connected) =>
            {
                self.send(buffer.0, Message::new("PART", [name]));
                self.forget_buffer(buffer, cx);
            }
            _ => self.forget_buffer(buffer, cx),
        }
    }

    fn forget_buffer(&mut self, buffer: &BufferId, cx: &mut Context<Self>) {
        if let Some(net) = self.network_mut(buffer.0) {
            net.buffers.shift_remove(&buffer.1);
        }
        if self.active.as_ref() == Some(buffer) {
            self.active = None;
        }
        cx.emit(ClientEvent::BufferClosed(buffer.clone()));
        cx.emit(ClientEvent::NetworksChanged);
        cx.notify();
    }

    pub fn set_active(&mut self, buffer: Option<BufferId>, cx: &mut Context<Self>) {
        if self.active == buffer {
            return;
        }
        if let Some(old) = self.active.take().and_then(|id| self.buffer(&id)) {
            old.update(cx, |b, cx| b.set_active(false, cx));
        }
        if let Some(new) = buffer.as_ref().and_then(|id| self.buffer(id)) {
            new.update(cx, |b, cx| b.set_active(true, cx));
        }
        self.active = buffer;
        cx.notify();
    }

    pub fn active_network(&self) -> Option<&Network> {
        self.network(self.active.as_ref()?.0)
    }
}

fn sensitive_message(message: &Message) -> bool {
    match message.command.as_str() {
        "PASS" | "AUTH" | "AUTHENTICATE" | "WEBIRC" | "OPER" => true,
        "PRIVMSG" | "NOTICE" => {
            let service = message.param(0).split('@').next().unwrap_or("");
            if !["nickserv", "chanserv", "x", "q"]
                .iter()
                .any(|name| service.eq_ignore_ascii_case(name))
            {
                return false;
            }
            message
                .param(1)
                .split_ascii_whitespace()
                .next()
                .is_some_and(|command| {
                    [
                        "IDENTIFY",
                        "ID",
                        "REGISTER",
                        "VERIFY",
                        "CONFIRM",
                        "GHOST",
                        "RECOVER",
                        "LOGIN",
                        "AUTH",
                        "CHALLENGEAUTH",
                        "NEWPASS",
                        "SETPASS",
                        "SET",
                    ]
                    .iter()
                    .any(|name| command.eq_ignore_ascii_case(name))
                })
        }
        _ => false,
    }
}

fn with_reason(text: String, reason: Option<&str>) -> String {
    match reason.filter(|r| !r.is_empty()) {
        Some(reason) => format!("{text} ({reason})"),
        None => text,
    }
}
