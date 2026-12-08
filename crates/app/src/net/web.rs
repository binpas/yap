use wasm_bindgen::{JsCast as _, closure::Closure};
use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};
use yap_core::proto::{MAX_LINE_BYTES, decode_line};

use super::{ConnectTarget, Connection, Connector, NetEvent};

pub struct WebConnector;

impl Connector for WebConnector {
    fn connect(
        &self,
        target: ConnectTarget,
        events: async_channel::Sender<NetEvent>,
    ) -> Connection {
        let (tx, rx) = async_channel::unbounded();
        let result = match target {
            ConnectTarget::WebSocket { url } => {
                WebSocket::new_with_str(&url, "text.ircv3.net").map_err(|_| "Cannot open WebSocket")
            }
            ConnectTarget::Tcp { .. } => Err("The browser needs a WebSocket"),
        };
        let ws = match result {
            Ok(ws) => ws,
            Err(reason) => {
                let _ = events.try_send(NetEvent::Closed(Some(reason.into())));
                return Connection::new(tx);
            }
        };
        ws.set_binary_type(BinaryType::Arraybuffer);
        let opened = {
            let events = events.clone();
            Closure::<dyn FnMut(Event)>::new(move |_| {
                let _ = events.try_send(NetEvent::Connected);
            })
        };
        let message = {
            let events = events.clone();
            Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
                let data = event.data();
                if let Some(text) = data.as_string() {
                    deliver(&text, &events);
                } else if let Ok(data) = data.dyn_into::<js_sys::ArrayBuffer>() {
                    let bytes = js_sys::Uint8Array::new(&data);
                    if bytes.length() as usize <= MAX_LINE_BYTES + 2 {
                        deliver(&decode_line(&bytes.to_vec()), &events);
                    }
                }
            })
        };
        let closed = {
            let events = events.clone();
            let rx = rx.clone();
            Closure::<dyn FnMut(CloseEvent)>::new(move |event: CloseEvent| {
                let reason = event.reason();
                let reason = if reason.is_empty() {
                    format!("WebSocket closed ({})", event.code())
                } else {
                    reason
                };
                let _ = events.try_send(NetEvent::Closed(Some(reason)));
                rx.close();
            })
        };
        let error = {
            let events = events.clone();
            let rx = rx.clone();
            Closure::<dyn FnMut(Event)>::new(move |_| {
                let _ =
                    events.try_send(NetEvent::Closed(Some("WebSocket connection failed".into())));
                rx.close();
            })
        };
        ws.set_onopen(Some(opened.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(closed.as_ref().unchecked_ref()));
        ws.set_onerror(Some(error.as_ref().unchecked_ref()));
        wasm_bindgen_futures::spawn_local(async move {
            while let Ok(line) = rx.recv().await {
                if ws.ready_state() != WebSocket::OPEN || ws.send_with_str(&line).is_err() {
                    let _ = events.try_send(NetEvent::Closed(Some(
                        "Cannot send to the WebSocket".into(),
                    )));
                    break;
                }
            }
            ws.set_onopen(None);
            ws.set_onmessage(None);
            ws.set_onclose(None);
            ws.set_onerror(None);
            let _ = ws.close();
            drop((opened, message, closed, error));
        });
        Connection::new(tx)
    }
}

fn deliver(text: &str, events: &async_channel::Sender<NetEvent>) {
    let line = text.trim_end_matches(['\r', '\n']);
    if !line.is_empty() && line.len() <= MAX_LINE_BYTES {
        let _ = events.try_send(NetEvent::Line(line.into()));
    }
}
