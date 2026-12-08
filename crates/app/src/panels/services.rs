use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent},
};
use gpui_kit::{
    App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use yap_core::services::{self, ActionKind, ServiceAction, ServicesFlavor};
use yap_core::session::AuthState;

use crate::buffer::BufferKind;
use crate::client::{Status, UiRequest, client};
use crate::dialogs::{self, Field, Prompt};
use crate::theme;
use crate::workspace::with_workspace;

pub struct ServicesPanel {
    focus: FocusHandle,
    _client_subscription: Subscription,
}

impl ServicesPanel {
    pub const NAME: &'static str = "yap.services";

    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            _client_subscription: cx.observe(&client(cx), |_, _, cx| cx.notify()),
        }
    }
}

impl EventEmitter<PanelEvent> for ServicesPanel {}

impl Focusable for ServicesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for ServicesPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for ServicesPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Services".into())
    }
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Services"
    }
}

impl Render for ServicesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = client(cx);
        let state = state.read(cx);
        let muted = cx.theme().muted_foreground;
        let body = div()
            .id("services-panel")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .text_sm();
        let body = if let Some(network) = state.active_network() {
            let flavor = network.cfg.services;
            let ready = network.status == Status::Registered;
            let active = state
                .active
                .as_ref()
                .and_then(|id| network.buffers.get(&id.1))
                .map(|entity| entity.read(cx));
            let channel = active.filter(|buffer| buffer.kind == BufferKind::Channel);
            let name = network.server_buffer().read(cx).display_name.clone();
            let (status, color) = if network.status == Status::Disconnected {
                (SharedString::from("Disconnected"), muted)
            } else {
                match network.session.auth_state() {
                    AuthState::NotConfigured => ("Not logged in".into(), muted),
                    AuthState::Pending => ("Authenticating…".into(), theme::status_pending()),
                    AuthState::LoggedIn { account } => {
                        (format!("Logged in as {account}").into(), theme::status_ok())
                    }
                    AuthState::Failed { reason } => {
                        (format!("Login failed: {reason}").into(), cx.theme().danger)
                    }
                }
            };
            let mut body = body.child(
                div()
                    .id("services-status")
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(div().text_color(color).child(status))
                    .when(
                        matches!(flavor, ServicesFlavor::Undernet | ServicesFlavor::QuakeNet),
                        |this| {
                            let hidden = ready && network.session.user_modes().contains('x');
                            this.child(div().text_xs().text_color(muted).child(if !ready {
                                "Host hiding (+x): not connected"
                            } else if hidden {
                                "Host hiding (+x): on"
                            } else {
                                "Host hiding (+x): off"
                            }))
                        },
                    )
                    .test_support(),
            );
            if flavor == ServicesFlavor::None {
                body = body.child(
                    div()
                        .text_color(muted)
                        .child("This network has no configured services."),
                );
            } else {
                let heading = match flavor {
                    ServicesFlavor::Undernet => "Undernet X",
                    ServicesFlavor::QuakeNet => "QuakeNet Q",
                    _ => "NickServ",
                };
                let mut account = section(heading, cx).child(
                    button_row().children(
                        ACCOUNT_CONTROLS
                            .iter()
                            .copied()
                            .filter(|control| services::supports(flavor, control.kind))
                            .map(|control| control.button(network.id, None, ready)),
                    ),
                );
                if flavor == ServicesFlavor::Undernet {
                    account = account.child(account_link(
                        "services-register-x",
                        "Register an X account",
                        "https://cservice.undernet.org/live/",
                    ));
                } else if flavor == ServicesFlavor::QuakeNet {
                    account = account
                        .child(
                            button_row().child(
                                Button::new("services-q-login")
                                    .small()
                                    .outline()
                                    .label("Q Login…")
                                    .disabled(!ready)
                                    .on_click(login_click(network.id, ServicesFlavor::QuakeNet)),
                            ),
                        )
                        .child(account_link(
                            "services-register-q",
                            "Create a Q account",
                            "https://www.quakenet.org/",
                        ));
                }
                body = body.child(account);
                if let Some(channel) = channel {
                    let name = &channel.display_name;
                    body = body.child(
                        section(format!("Channel · {name}"), cx).child(
                            button_row().children(
                                CHANNEL_CONTROLS
                                    .iter()
                                    .copied()
                                    .filter(|control| services::supports(flavor, control.kind))
                                    .map(|control| {
                                        control.button(network.id, Some(name.clone()), ready)
                                    }),
                            ),
                        ),
                    );
                }
            }
            body.child(
                section("Service log", cx)
                    .when(network.services_log.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("No service messages yet."),
                        )
                    })
                    .children(
                        network
                            .services_log
                            .iter()
                            .rev()
                            .map(|text| div().py_1().text_xs().child(text.clone())),
                    ),
            )
        } else {
            body.child(
                div()
                    .text_color(muted)
                    .child("Select a network buffer to use its services."),
            )
        };
        body.test_support().track_focus(&self.focus)
    }
}

fn section(label: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .pt_2()
        .child(
            div()
                .truncate()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
}

fn button_row() -> Div {
    div().flex().flex_wrap().gap_1()
}

fn account_link(id: &'static str, label: &'static str, url: &'static str) -> Button {
    Button::new(id)
        .small()
        .outline()
        .label(label)
        .on_click(move |_, _, cx| cx.open_url(url))
}

fn login_click(
    id: usize,
    flavor: ServicesFlavor,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| {
        with_workspace(window, cx, move |workspace, window, cx| {
            if client(cx)
                .read(cx)
                .network(id)
                .is_some_and(|network| network.cfg.services == flavor)
            {
                workspace.ui_request(UiRequest::LoginDialog(id), window, cx);
            }
        });
    }
}

#[derive(Clone, Copy)]
struct Control {
    kind: ActionKind,
    id: &'static str,
    label: &'static str,
}

impl Control {
    const fn new(kind: ActionKind, id: &'static str, label: &'static str) -> Self {
        Self { kind, id, label }
    }

    fn button(self, id: usize, channel: Option<SharedString>, ready: bool) -> Button {
        let button = Button::new(self.id)
            .small()
            .outline()
            .label(self.label)
            .disabled(!ready);
        if self.kind == ActionKind::XLogin {
            button.on_click(login_click(id, ServicesFlavor::Undernet))
        } else {
            button
                .on_click(move |_, window, cx| run_control(id, self, channel.as_ref(), window, cx))
        }
    }
}

use ActionKind as K;

const ACCOUNT_CONTROLS: &[Control] = &[
    Control::new(K::Identify, "services-identify", "Identify…"),
    Control::new(K::XLogin, "services-x-login", "X Login…"),
    Control::new(K::Register, "services-register-account", "Register…"),
    Control::new(K::Verify, "services-verify", "Verify…"),
    Control::new(K::NickInfo, "services-nick-info", "Account Info…"),
    Control::new(K::Regain, "services-regain", "Regain Nick…"),
];

const CHANNEL_CONTROLS: &[Control] = &[
    Control::new(K::Op, "services-op", "Op…"),
    Control::new(K::Deop, "services-deop", "Deop…"),
    Control::new(K::Voice, "services-voice", "Voice…"),
    Control::new(K::Devoice, "services-devoice", "Devoice…"),
    Control::new(K::Topic, "services-topic", "Set Topic…"),
    Control::new(K::ChanInfo, "services-channel-info", "Info"),
    Control::new(K::AccessList, "services-list-access", "Access List"),
    Control::new(K::AccessAdd, "services-add-access", "Add Access…"),
    Control::new(
        K::ChanRegister,
        "services-register-channel",
        "Register Channel",
    ),
    Control::new(K::Invite, "services-invite", "Invite Me"),
    Control::new(K::Unban, "services-unban", "Unban…"),
    Control::new(K::Ban, "services-ban", "Ban…"),
    Control::new(K::Kick, "services-kick", "Kick…"),
];

fn run_control(
    id: usize,
    control: Control,
    channel: Option<&SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = client(cx);
    let Some(network) = state.read(cx).network(id) else {
        return;
    };
    let flavor = network.cfg.services;
    if network.status != Status::Registered || !services::supports(flavor, control.kind) {
        window.push_notification(
            "This service command is not available on the current connection.",
            cx,
        );
        return;
    }
    let command = ServiceCommand {
        id,
        flavor,
        control,
    };
    let channel = channel.map(SharedString::to_string);
    let account = &network.cfg.auth.account;
    match (control.kind, channel) {
        (K::Identify, None) => command.prompt(
            [Arg::word("Account", account), Arg::secret("Password")],
            window,
            cx,
            |[account, password]| ServiceAction::Identify { account, password },
        ),
        (K::Register, None) if flavor == ServicesFlavor::QuakeNet => {
            command.prompt([Arg::email()], window, cx, |[email]| {
                ServiceAction::Register {
                    password: String::new(),
                    email,
                }
            })
        }
        (K::Register, None) => command.prompt(
            [Arg::secret("Password"), Arg::email()],
            window,
            cx,
            |[password, email]| ServiceAction::Register { password, email },
        ),
        (K::Verify, None) if flavor == ServicesFlavor::Anope => command.prompt(
            [Arg::word("Verification code", "")],
            window,
            cx,
            |[code]| ServiceAction::Verify {
                account: String::new(),
                code,
            },
        ),
        (K::Verify, None) => command.prompt(
            [
                Arg::word("Account", account),
                Arg::word("Verification code", ""),
            ],
            window,
            cx,
            |[account, code]| ServiceAction::Verify { account, code },
        ),
        (K::NickInfo, None) => command.prompt(
            [Arg::word("Nick or account", network.session.nick())],
            window,
            cx,
            |[nick]| ServiceAction::NickInfo { nick },
        ),
        (K::Regain, None) => command.prompt(
            [Arg::word("Nick", &network.cfg.nick)],
            window,
            cx,
            |[nick]| ServiceAction::Regain { nick },
        ),
        (kind @ (K::Op | K::Deop | K::Voice | K::Devoice), Some(channel)) => command.prompt(
            [Arg::word("Nick", network.session.nick())],
            window,
            cx,
            move |[nick]| match kind {
                K::Op => ServiceAction::Op { channel, nick },
                K::Deop => ServiceAction::Deop { channel, nick },
                K::Voice => ServiceAction::Voice { channel, nick },
                K::Devoice => ServiceAction::Devoice { channel, nick },
                _ => unreachable!(),
            },
        ),
        (K::Topic, Some(channel)) => {
            let topic = network
                .buffers
                .get(&network.fold(&channel))
                .and_then(|entity| entity.read(cx).topic.as_deref())
                .unwrap_or("");
            command.prompt(
                [Arg::text("Topic", topic, false)],
                window,
                cx,
                move |[text]| ServiceAction::Topic { channel, text },
            );
        }
        (K::ChanInfo, Some(channel)) => {
            command.send(ServiceAction::ChanInfo { channel }, window, cx)
        }
        (K::AccessList, Some(channel)) => {
            command.send(ServiceAction::AccessList { channel }, window, cx)
        }
        (K::AccessAdd, Some(channel)) => command.prompt(
            [
                Arg::word("Account", ""),
                Arg::word(
                    if flavor == ServicesFlavor::QuakeNet {
                        "Flags"
                    } else {
                        "Access level or flags"
                    },
                    "",
                ),
            ],
            window,
            cx,
            move |[account, level]| ServiceAction::AccessAdd {
                channel,
                account,
                level,
            },
        ),
        (K::ChanRegister, Some(channel)) => {
            command.send(ServiceAction::ChanRegister { channel }, window, cx)
        }
        (K::Invite, Some(channel)) => command.send(ServiceAction::Invite { channel }, window, cx),
        (K::Unban, Some(channel)) => {
            command.prompt([Arg::word("Mask", "")], window, cx, move |[mask]| {
                ServiceAction::Unban { channel, mask }
            })
        }
        (K::Ban, Some(channel)) if flavor == ServicesFlavor::QuakeNet => command.prompt(
            [
                Arg::word("Mask", ""),
                Arg::optional_word("Duration (blank for permanent)"),
                Arg::text("Reason (optional)", "", true),
            ],
            window,
            cx,
            move |[mask, duration, reason]| ServiceAction::Ban {
                channel,
                mask,
                duration,
                level: String::new(),
                reason,
            },
        ),
        (K::Ban, Some(channel)) => command.prompt(
            [
                Arg::word("Mask", ""),
                Arg::word("Duration", ""),
                Arg::word("Level", ""),
                Arg::text("Reason (optional)", "", true),
            ],
            window,
            cx,
            move |[mask, duration, level, reason]| ServiceAction::Ban {
                channel,
                mask,
                duration,
                level,
                reason,
            },
        ),
        (K::Kick, Some(channel)) => command.prompt(
            [
                Arg::word("Nick or mask", ""),
                Arg::text("Reason (optional)", "", true),
            ],
            window,
            cx,
            move |[mask, reason]| ServiceAction::Kick {
                channel,
                mask,
                reason,
            },
        ),
        _ => unreachable!("service control in the wrong section"),
    }
}

struct ServiceCommand {
    id: usize,
    flavor: ServicesFlavor,
    control: Control,
}

impl ServiceCommand {
    fn prompt<const N: usize>(
        self,
        args: [Arg; N],
        window: &mut Window,
        cx: &mut App,
        action: impl FnOnce([String; N]) -> ServiceAction + 'static,
    ) {
        let rules = args
            .each_ref()
            .map(|arg| (arg.field.label.clone(), arg.rule, arg.field.masked));
        let prompt = Prompt {
            title: self.control.label.trim_end_matches('…').into(),
            message: None,
            fields: args.into_iter().map(|arg| arg.field).collect(),
            check: None,
            ok: "Send".into(),
            danger: matches!(self.control.kind, K::Ban | K::Kick),
        };
        dialogs::prompt(prompt, window, cx, move |values, _, window, cx| {
            let mut values: [String; N] = values.try_into().expect("one value per field");
            for ((label, rule, masked), value) in rules.into_iter().zip(&mut values) {
                if !masked {
                    value.truncate(value.trim_end().len());
                    let start = value.len() - value.trim_start().len();
                    if start != 0 {
                        value.drain(..start);
                    }
                }
                if !rule.accepts(value) {
                    window.push_notification(format!("{label}: {}", rule.error()), cx);
                    return;
                }
            }
            self.send(action(values), window, cx);
        });
    }

    fn send(self, action: ServiceAction, window: &mut Window, cx: &mut App) {
        let result = client(cx).update(cx, |client, _| {
            let Some(network) = client.network(self.id) else {
                return Err("The network is no longer available.");
            };
            if network.status != Status::Registered || network.cfg.services != self.flavor {
                return Err("The connection or services changed. Open the command again.");
            }
            let message = services::build(self.flavor, &action)
                .map_err(|_| "This command is not supported by these services.")?;
            client.send(self.id, message);
            Ok(())
        });
        if let Err(error) = result {
            window.push_notification(error, cx);
        }
    }
}

struct Arg {
    field: Field,
    rule: Rule,
}

impl Arg {
    fn word(label: &'static str, value: &str) -> Self {
        Self {
            field: Field::text(label, value),
            rule: Rule::Word,
        }
    }

    fn optional_word(label: &'static str) -> Self {
        Self {
            field: Field::text(label, ""),
            rule: Rule::OptionalWord,
        }
    }

    fn secret(label: &'static str) -> Self {
        Self {
            field: Field::secret(label),
            rule: Rule::Word,
        }
    }

    fn email() -> Self {
        Self {
            field: Field::text("Email", ""),
            rule: Rule::Email,
        }
    }

    fn text(label: &'static str, value: &str, optional: bool) -> Self {
        Self {
            field: Field::text(label, value),
            rule: if optional {
                Rule::OptionalText
            } else {
                Rule::Text
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Rule {
    Word,
    OptionalWord,
    Email,
    Text,
    OptionalText,
}

impl Rule {
    fn accepts(self, value: &str) -> bool {
        if value.contains(['\r', '\n', '\0']) {
            return false;
        }
        match self {
            Self::Word => !value.is_empty() && !value.chars().any(char::is_whitespace),
            Self::OptionalWord => !value.chars().any(char::is_whitespace),
            Self::Email => {
                Self::Word.accepts(value)
                    && value.split_once('@').is_some_and(|(local, domain)| {
                        !local.is_empty() && !domain.is_empty() && !domain.contains('@')
                    })
            }
            Self::Text => !value.is_empty(),
            Self::OptionalText => true,
        }
    }

    fn error(self) -> &'static str {
        match self {
            Self::Word => "enter a value without spaces.",
            Self::OptionalWord => "use a single value without spaces, or leave blank.",
            Self::Email => "enter an email address.",
            Self::Text => "enter text on one line.",
            Self::OptionalText => "use a single line of text.",
        }
    }
}
