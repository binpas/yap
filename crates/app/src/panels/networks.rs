use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent},
    menu::{ContextMenuExt as _, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::buffer::{Buffer, BufferKind};
use crate::client::{ClientEvent, Network, Status, client};
use crate::theme;
use crate::workspace::with_workspace;

pub struct NetworksPanel {
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl NetworksPanel {
    pub const NAME: &'static str = "yap.networks";

    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let client = client(cx);
        Self {
            focus: cx.focus_handle(),
            _subscriptions: [
                cx.observe(&client, |_, _, cx| cx.notify()),
                cx.subscribe(&client, |_, _, event: &ClientEvent, cx| {
                    if matches!(event, ClientEvent::BufferOpened(_)) {
                        cx.notify();
                    }
                }),
            ],
        }
    }
}

impl EventEmitter<PanelEvent> for NetworksPanel {}

impl Focusable for NetworksPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for NetworksPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for NetworksPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Networks".into())
    }
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Networks"
    }
}

impl Render for NetworksPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let client = client(cx);
        let networks = &client.read(cx).networks;
        div()
            .id("networks-tree")
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .overflow_y_scroll()
            .text_sm()
            .children(networks.iter().map(|network| network_tree(network, cx)))
            .child(
                Button::new("networks-add")
                    .small()
                    .outline()
                    .label("Add Network…")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::AddNetwork), cx)
                    }),
            )
            .test_support()
            .track_focus(&self.focus)
    }
}

fn network_tree(network: &Network, cx: &App) -> impl IntoElement {
    let server = network.server_buffer().read(cx);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_shrink_0()
        .child(network_row(network, server.display_name.clone(), cx))
        .child(
            div()
                .flex()
                .flex_col()
                .ml_2()
                .pl_2()
                .border_l_1()
                .border_color(cx.theme().border)
                .child(buffer_row(server, cx))
                .children(
                    [BufferKind::Channel, BufferKind::Query]
                        .into_iter()
                        .flat_map(|kind| {
                            network.buffers.values().filter_map(move |entity| {
                                let buffer = entity.read(cx);
                                (buffer.kind == kind).then(|| buffer_row(buffer, cx))
                            })
                        }),
                ),
        )
}

fn network_row(network: &Network, name: SharedString, cx: &App) -> impl IntoElement {
    let id = network.id;
    let tls = network.cfg.tls;
    let (color, status) = match network.status {
        Status::Disconnected => (theme::status_off(), "Disconnected"),
        Status::Connecting => (theme::status_pending(), "Connecting"),
        Status::Connected => (theme::status_pending(), "Registering"),
        Status::Registered => (theme::status_ok(), "Connected"),
    };
    let hover = cx.theme().list_hover;
    div()
        .id(format!("network-{id}"))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .hover(move |this| this.bg(hover))
        .child(
            div()
                .id(format!("network-{id}-status"))
                .size(px(7.))
                .flex_shrink_0()
                .rounded_full()
                .bg(color)
                .tooltip(move |window, cx| Tooltip::new(status).build(window, cx))
                .test_support(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(
            div()
                .id(format!("network-{id}-security"))
                .flex_shrink_0()
                .text_xs()
                .when(!tls, |this| {
                    this.px_1()
                        .rounded_sm()
                        .bg(cx.theme().secondary)
                        .text_color(theme::warning())
                })
                .child(if tls { "🔒" } else { "⚠ Unencrypted" })
                .tooltip(move |window, cx| {
                    Tooltip::new(if tls { "TLS enabled" } else { "TLS disabled" }).build(window, cx)
                })
                .test_support(),
        )
        .on_click(move |_, window, cx| {
            with_workspace(window, cx, move |workspace, window, cx| {
                workspace.open_buffer((id, String::new()), false, window, cx);
            });
        })
        .test_support()
        .context_menu(move |menu, _, cx| {
            let client = client(cx);
            let Some(network) = client.read(cx).network(id) else {
                return menu;
            };
            let connected = network.is_connected();
            menu.item(PopupMenuItem::new("Connect").disabled(connected).on_click(
                move |_, window, cx| {
                    with_workspace(window, cx, move |workspace, window, cx| {
                        workspace.connect(id, window, cx)
                    });
                },
            ))
            // Disconnect remains available while waiting for a reconnect.
            .item(PopupMenuItem::new("Disconnect").on_click(move |_, _, cx| {
                client.update(cx, |client, cx| client.disconnect(id, None, cx));
            }))
            .item(
                PopupMenuItem::new("Edit Network…").on_click(move |_, window, cx| {
                    with_workspace(window, cx, move |workspace, window, cx| {
                        workspace.network_dialog(Some(id), window, cx)
                    });
                }),
            )
        })
}

fn buffer_row(buffer: &Buffer, cx: &App) -> impl IntoElement {
    let hover = cx.theme().list_hover;
    let active = cx.theme().accent;
    let kind = buffer.kind;
    let id = &buffer.id;
    let open = id.clone();
    let menu_id = id.clone();
    let row_id: SharedString = format!("network-buffer-{}-{}", id.0, id.1).into();
    div()
        .id(row_id.clone())
        .w_full()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .when(buffer.active, |this| this.bg(active))
        .when(!buffer.active, |this| {
            this.hover(move |this| this.bg(hover))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(buffer.parted, |this| {
                    this.text_color(cx.theme().muted_foreground)
                })
                .child(match kind {
                    BufferKind::Server => "Server".into(),
                    _ => buffer.display_name.clone(),
                }),
        )
        .when(buffer.unread > 0, |this| {
            this.child(
                div()
                    .id(format!("{row_id}-unread"))
                    .flex_shrink_0()
                    .px_1()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .text_xs()
                    .child(buffer.unread.to_string())
                    .test_support(),
            )
        })
        .when(buffer.highlights > 0, |this| {
            this.child(
                div()
                    .id(format!("{row_id}-highlights"))
                    .flex_shrink_0()
                    .px_1()
                    .rounded_sm()
                    .bg(active)
                    .text_color(cx.theme().link)
                    .text_xs()
                    .child(buffer.highlights.to_string())
                    .test_support(),
            )
        })
        .on_click(move |_, window, cx| {
            let id = open.clone();
            with_workspace(window, cx, move |workspace, window, cx| {
                workspace.open_buffer(id, false, window, cx)
            });
        })
        .test_support()
        .context_menu(move |menu, _, _| {
            let split = menu_id.clone();
            let menu = menu.item(PopupMenuItem::new("Open in Split").on_click(
                move |_, window, cx| {
                    let id = split.clone();
                    with_workspace(window, cx, move |workspace, window, cx| {
                        workspace.open_buffer(id, true, window, cx)
                    });
                },
            ));
            if kind == BufferKind::Server {
                return menu;
            }
            let close = menu_id.clone();
            menu.item(PopupMenuItem::new("Close").on_click(move |_, _, cx| {
                client(cx).update(cx, |client, cx| client.close_buffer(&close, cx));
            }))
        })
}
