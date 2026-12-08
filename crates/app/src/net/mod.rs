//! Transports: one line-oriented connection per network.

#[cfg(not(target_family = "wasm"))]
pub mod native;
#[cfg(target_family = "wasm")]
pub mod web;

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{App, Global};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetEvent {
    Connected,
    Line(String),
    Closed(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectTarget {
    Tcp {
        host: String,
        port: u16,
        tls: bool,
        tls_verify: bool,
        client_cert: Option<PathBuf>,
    },
    WebSocket {
        url: String,
    },
}

/// Lines to send. Dropping the last clone closes the socket.
#[derive(Clone)]
pub struct Connection {
    tx: async_channel::Sender<String>,
}

impl Connection {
    pub fn new(tx: async_channel::Sender<String>) -> Self {
        Connection { tx }
    }

    pub fn send(&self, line: String) {
        let _ = self.tx.try_send(line);
    }

    pub fn close(&self) {
        self.tx.close();
    }
}

pub trait Connector: 'static {
    fn connect(&self, target: ConnectTarget, events: async_channel::Sender<NetEvent>)
    -> Connection;
}

pub struct GlobalConnector(pub Rc<dyn Connector>);

impl Global for GlobalConnector {}

pub fn connector(cx: &App) -> Rc<dyn Connector> {
    cx.global::<GlobalConnector>().0.clone()
}
