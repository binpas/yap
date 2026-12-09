use std::{cell::RefCell, rc::Rc};

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, WindowOptions};
use yap_core::config::{Config, NetworkConfig};
use yap_core::session::Secrets;

use crate::client::client;
use crate::media::{self, MediaState};
use crate::net::{ConnectTarget, Connection, Connector, NetEvent};
use crate::{Workspace, initialize};

#[derive(Default)]
struct FakeConnector {
    events: RefCell<Option<async_channel::Sender<NetEvent>>>,
    sent: RefCell<Option<async_channel::Receiver<String>>>,
}

impl Connector for FakeConnector {
    fn connect(&self, _: ConnectTarget, events: async_channel::Sender<NetEvent>) -> Connection {
        let (send, sent) = async_channel::unbounded();
        self.events.replace(Some(events));
        self.sent.replace(Some(sent));
        Connection::new(send)
    }
}

#[gpui_kit::test]
fn joins_channel_and_lists_an_unloaded_image(cx: &mut TestAppContext) {
    let fake = Rc::new(FakeConnector::default());
    let network = NetworkConfig {
        name: "T".into(),
        host: "irc.example.org".into(),
        nick: "me".into(),
        autojoin: vec!["#yap".into()],
        ..NetworkConfig::default()
    };
    let (window, _workspace) = cx.update(|cx| {
        initialize(
            Config {
                networks: vec![network],
                ..Config::default()
            },
            fake.clone(),
            cx,
        );
        let opened = gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(None, None, window, cx))
        })
        .unwrap();
        client(cx)
            .update(cx, |client, cx| client.start(1, Secrets::default(), cx))
            .unwrap();
        opened
    });
    let events = fake.events.borrow().as_ref().unwrap().clone();
    events.try_send(NetEvent::Connected).unwrap();
    for line in [
        ":s 001 me :hi",
        ":me!u@h JOIN #yap",
        ":a!b@c PRIVMSG #yap :see https://img.test/a.png",
    ] {
        events.try_send(NetEvent::Line(line.into())).unwrap();
    }
    cx.run_until_parked();
    let mut sent = Vec::new();
    while let Ok(line) = fake.sent.borrow().as_ref().unwrap().try_recv() {
        sent.push(line);
    }
    assert!(sent.iter().any(|line| line == "JOIN #yap"), "sent {sent:?}");
    cx.update_window(window, |_, window, cx| {
        let buffer = client(cx).read(cx).buffer(&(1, "#yap".into())).unwrap();
        let lines = &buffer.read(cx).lines;
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].text.as_ref(), "see https://img.test/a.png");
        let [id] = lines[1].media.as_slice() else {
            panic!("expected one preview")
        };
        assert!(matches!(
            media::store(cx).read(cx).get(*id).unwrap().state,
            MediaState::ClickToLoad
        ));
        window.render_frame(cx);
        let row = window
            .try_find("network-buffer-1-#yap")
            .expect("channel row");
        assert!(row.visible() && row.bounds().size.height > gpui_kit::px(0.));
    })
    .unwrap();
}

/// macOS has no in-window menu bar, so nothing in the window has focus after launch. Actions from the native
/// menus and from buttons must still reach the workspace.
#[gpui_kit::test]
fn add_network_opens_a_dialog_without_focus(cx: &mut TestAppContext) {
    let (window, _workspace) = cx.update(|cx| {
        initialize(Config::default(), Rc::new(FakeConnector::default()), cx);
        let opened = gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(None, None, window, cx))
        })
        .unwrap();
        opened
    });
    for id in ["welcome-add-network", "networks-add"] {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.blur(cx);
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            assert!(window.has_active_dialog(cx), "{id} opened no dialog");
            window.close_all_dialogs(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(window, |_, window, cx| {
        window.blur(cx);
        window.render_frame(cx);
        window.dispatch_action(Box::new(crate::AddNetwork), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "menu action opened no dialog")
    })
    .unwrap();
}
