use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _,
    dock::{BasePanel, Panel, PanelEvent},
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use yap_core::proto::Message;
use yap_core::services::{self, ActionKind, ServiceAction};

use crate::buffer::{Buffer, BufferId, BufferKind, Member};
use crate::client::{Network, Status, client};
use crate::workspace::with_workspace;

pub struct UsersPanel {
    focus: FocusHandle,
    _client_subscription: Subscription,
}

impl UsersPanel {
    pub const NAME: &'static str = "yap.users";

    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            _client_subscription: cx.observe(&client(cx), |_, _, cx| cx.notify()),
        }
    }
}

impl EventEmitter<PanelEvent> for UsersPanel {}

impl Focusable for UsersPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for UsersPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for UsersPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Users".into())
    }
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Users"
    }
}

impl Render for UsersPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let client = client(cx);
        let state = client.read(cx);
        let active = state.active.as_ref().and_then(|id| {
            let network = state.network(id.0)?;
            let entity = network.buffers.get(&id.1)?;
            (entity.read(cx).kind == BufferKind::Channel).then_some((network, entity))
        });
        let muted = cx.theme().muted_foreground;
        let body = div()
            .id("users-panel")
            .size_full()
            .flex()
            .flex_col()
            .text_sm();
        let body = match active {
            None => body.child(
                div()
                    .p_3()
                    .text_color(muted)
                    .child("Select a channel to see its users."),
            ),
            Some((network, entity)) => {
                let buffer = entity.read(cx);
                let isupport = network.session.isupport();
                let mut order: Vec<_> = buffer
                    .members
                    .values()
                    .enumerate()
                    .map(|(i, member)| (isupport.best_rank(&member.prefixes), i))
                    .collect();
                order.sort_unstable_by(|(rank_a, a), (rank_b, b)| {
                    rank_a.cmp(rank_b).then_with(|| {
                        let (folded_a, _) = buffer.members.get_index(*a).expect("member index");
                        let (folded_b, _) = buffer.members.get_index(*b).expect("member index");
                        folded_a.cmp(folded_b)
                    })
                });
                let id = Rc::new(buffer.id.clone());
                let name = buffer.display_name.clone();
                let count = order.len();
                let entity = entity.clone();
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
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
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(muted)
                                .child(count.to_string()),
                        ),
                )
                .when(count == 0, |this| {
                    this.child(
                        div()
                            .p_3()
                            .text_color(muted)
                            .child("No users in this channel."),
                    )
                })
                .when(count > 0, |this| {
                    let list_id = format!("users-{}-{}", id.0, id.1);
                    this.child(
                        uniform_list(list_id, count, move |range, _, cx| {
                            let buffer = entity.read(cx);
                            order[range]
                                .iter()
                                .map(|&(_, index)| {
                                    let (key, member) =
                                        buffer.members.get_index(index).expect("member index");
                                    user_row(&id, key, member, cx)
                                })
                                .collect()
                        })
                        .flex_1()
                        .min_h_0(),
                    )
                })
            }
        };
        body.test_support().track_focus(&self.focus)
    }
}

fn user_row(id: &Rc<BufferId>, key: &str, member: &Member, cx: &App) -> impl IntoElement + use<> {
    let hover = cx.theme().list_hover;
    let row_id = format!("user-{}-{}-{key}", id.0, id.1);
    let id = Rc::clone(id);
    let nick = member.nick.clone();
    div()
        .id(row_id)
        .h(px(28.))
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .hover(move |this| this.bg(hover))
        .child(
            div()
                .min_w(px(16.))
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().link)
                .child(member.prefixes.clone()),
        )
        .child(div().min_w_0().truncate().child(member.nick.clone()))
        .test_support()
        .context_menu(move |menu, _, cx| user_menu(menu, &id, &nick, cx))
}

fn user_menu(menu: PopupMenu, id: &Rc<BufferId>, nick: &SharedString, cx: &App) -> PopupMenu {
    let client_entity = client(cx);
    let Some(network) = client_entity.read(cx).network(id.0) else {
        return menu;
    };
    let Some(entity) = network.buffers.get(&id.1) else {
        return menu;
    };
    let buffer = entity.read(cx);
    let registered = network.status == Status::Registered;
    let joined = registered && !buffer.parted;
    let operator = can_set_privileges(network, buffer);
    let query_nick = nick.clone();
    let net_id = id.0;
    let mut menu = menu
        .item(PopupMenuItem::new("Query").on_click(move |_, window, cx| {
            let query = client(cx).update(cx, |client, cx| {
                client
                    .ensure_buffer(net_id, &query_nick, cx)
                    .map(|buffer| buffer.read(cx).id.clone())
            });
            if let Some(id) = query {
                with_workspace(window, cx, move |workspace, window, cx| {
                    workspace.open_buffer(id, false, window, cx)
                });
            }
        }))
        .item(command_item(
            "Whois",
            id,
            nick,
            UserAction::Whois,
            registered,
        ));
    for (label, privilege) in [
        ("Op", Privilege::Op),
        ("Deop", Privilege::Deop),
        ("Voice", Privilege::Voice),
        ("Devoice", Privilege::Devoice),
    ] {
        if operator || services::supports(network.cfg.services, privilege.kind()) {
            menu = menu.item(command_item(
                label,
                id,
                nick,
                UserAction::Privilege(privilege),
                joined,
            ));
        }
    }
    menu.item(PopupMenuItem::separator())
        .item(command_item("Kick", id, nick, UserAction::Kick, joined))
        .item(command_item("Ban", id, nick, UserAction::Ban, joined))
}

#[derive(Clone, Copy)]
enum UserAction {
    Whois,
    Privilege(Privilege),
    Kick,
    Ban,
}

fn command_item(
    label: &'static str,
    id: &Rc<BufferId>,
    nick: &SharedString,
    action: UserAction,
    enabled: bool,
) -> PopupMenuItem {
    let id = Rc::clone(id);
    let nick = nick.clone();
    PopupMenuItem::new(label)
        .disabled(!enabled)
        .on_click(move |_, _, cx| {
            client(cx).update(cx, |client, cx| {
                let Some(network) = client
                    .network(id.0)
                    .filter(|network| network.status == Status::Registered)
                else {
                    return;
                };
                if matches!(action, UserAction::Whois) {
                    client.send(id.0, Message::new("WHOIS", [nick.as_ref()]));
                    return;
                }
                let Some(entity) = network.buffers.get(&id.1) else {
                    return;
                };
                let buffer = entity.read(cx);
                if buffer.parted {
                    return;
                }
                let channel = buffer.display_name.as_ref();
                let message = match action {
                    UserAction::Whois => unreachable!(),
                    UserAction::Privilege(privilege) => privilege.message(network, buffer, &nick),
                    UserAction::Kick => Some(Message::new("KICK", [channel, nick.as_ref()])),
                    UserAction::Ban => {
                        let host = buffer
                            .members
                            .get(&network.fold(&nick))
                            .and_then(|member| member.user_host.as_deref())
                            .and_then(|user_host| user_host.split_once('@'))
                            .map(|(_, host)| host)
                            .filter(|host| !host.is_empty());
                        let mask = host
                            .map_or_else(|| format!("{nick}!*@*"), |host| format!("*!*@{host}"));
                        Some(Message::new("MODE", [channel, "+b", &mask]))
                    }
                };
                if let Some(message) = message {
                    client.send(id.0, message);
                }
            });
        })
}

fn can_set_privileges(network: &Network, buffer: &Buffer) -> bool {
    let isupport = network.session.isupport();
    let Some(operator) = isupport.symbol_for_mode('o') else {
        return false;
    };
    buffer
        .members
        .get(&network.fold(network.session.nick()))
        .is_some_and(|me| isupport.best_rank(&me.prefixes) <= isupport.rank(operator))
}

#[derive(Clone, Copy)]
enum Privilege {
    Op,
    Deop,
    Voice,
    Devoice,
}

impl Privilege {
    fn kind(self) -> ActionKind {
        match self {
            Self::Op => ActionKind::Op,
            Self::Deop => ActionKind::Deop,
            Self::Voice => ActionKind::Voice,
            Self::Devoice => ActionKind::Devoice,
        }
    }

    fn message(self, network: &Network, buffer: &Buffer, nick: &str) -> Option<Message> {
        if can_set_privileges(network, buffer) {
            let mode = match self {
                Self::Op => "+o",
                Self::Deop => "-o",
                Self::Voice => "+v",
                Self::Devoice => "-v",
            };
            return Some(Message::new(
                "MODE",
                [buffer.display_name.as_ref(), mode, nick],
            ));
        }
        let channel = buffer.display_name.to_string();
        let nick = nick.to_owned();
        let action = match self {
            Self::Op => ServiceAction::Op { channel, nick },
            Self::Deop => ServiceAction::Deop { channel, nick },
            Self::Voice => ServiceAction::Voice { channel, nick },
            Self::Devoice => ServiceAction::Devoice { channel, nick },
        };
        services::build(network.cfg.services, &action).ok()
    }
}
