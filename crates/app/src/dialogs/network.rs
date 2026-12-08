//! Add or edit a network.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};
use yap_core::config::{AuthMethod, AuthSection, NetworkConfig, presets};
use yap_core::services::ServicesFlavor;

use super::choice;
use crate::secrets;

/// What Save hands back: the network, new passwords (None = unchanged) and "keep in keyring".
pub struct Saved {
    pub network: NetworkConfig,
    pub auth_password: Option<String>,
    pub server_password: Option<String>,
    pub keep: bool,
}

type OnSave = Box<dyn Fn(Saved, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Preset {
    Libera,
    Oftc,
    Undernet,
    QuakeNet,
    Custom,
}

struct Inputs {
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    websocket: Entity<InputState>,
    client_cert: Entity<InputState>,
    nick: Entity<InputState>,
    alt_nicks: Entity<InputState>,
    username: Entity<InputState>,
    realname: Entity<InputState>,
    autojoin: Entity<InputState>,
    autoload_channels: Entity<InputState>,
    account: Entity<InputState>,
    auth_password: Entity<InputState>,
    server_password: Entity<InputState>,
}

pub struct NetworkForm {
    editing: bool,
    preset: Preset,
    inputs: Inputs,
    services: ServicesFlavor,
    method: AuthMethod,
    loc_mode: &'static str,
    tls: bool,
    tls_verify: bool,
    join_after_auth: bool,
    autoconnect: bool,
    totp: bool,
    hide_host: bool,
    keep: bool,
    taken_names: Vec<String>,
    error: Option<SharedString>,
    on_save: OnSave,
}

fn list(items: &[String]) -> String {
    items.join(" ")
}

fn parse_list(text: &str) -> Vec<String> {
    text.split([' ', ','])
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl NetworkForm {
    fn new(
        existing: Option<NetworkConfig>,
        taken_names: Vec<String>,
        on_save: OnSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editing = existing.is_some();
        let base = existing.unwrap_or_else(|| presets().remove(0));
        let mut input = |value: String, masked: bool, placeholder: &'static str| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx)
                    .masked(masked)
                    .placeholder(placeholder);
                state.set_value(value, window, cx);
                state
            })
        };
        let pw_hint = if editing { "unchanged" } else { "" };
        let inputs = Inputs {
            name: input(base.name.clone(), false, "Network name"),
            host: input(base.host.clone(), false, "irc.example.org"),
            port: input(base.port.to_string(), false, "6697"),
            websocket: input(
                base.websocket.clone(),
                false,
                "wss://… (web only, optional)",
            ),
            client_cert: input(
                base.client_cert.clone(),
                false,
                "PEM file with certificate and key",
            ),
            nick: input(base.nick.clone(), false, "nick"),
            alt_nicks: input(list(&base.alt_nicks), false, "nick_ nick__"),
            username: input(base.username.clone(), false, "user"),
            realname: input(base.realname.clone(), false, "Real name"),
            autojoin: input(list(&base.autojoin), false, "#channel #other"),
            autoload_channels: input(list(&base.autoload_channels), false, "#pics"),
            account: input(base.auth.account.clone(), false, "account (empty = nick)"),
            auth_password: input(String::new(), true, pw_hint),
            server_password: input(String::new(), true, pw_hint),
        };
        let preset = if editing {
            Preset::Custom
        } else {
            Preset::Libera
        };
        NetworkForm {
            editing,
            preset,
            services: base.services,
            method: base.auth.method,
            loc_mode: match base.auth.loc_mode.as_str() {
                "-x!" => "-x!",
                "-!+x" => "-!+x",
                _ => "+x!",
            },
            tls: base.tls,
            tls_verify: base.tls_verify,
            join_after_auth: base.join_after_auth,
            autoconnect: base.autoconnect,
            totp: base.auth.totp,
            hide_host: base.auth.hide_host,
            keep: secrets::KEYRING,
            inputs,
            taken_names,
            error: None,
            on_save,
        }
    }

    fn apply_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        self.preset = preset;
        let ix = match preset {
            Preset::Libera => 0,
            Preset::Oftc => 1,
            Preset::Undernet => 2,
            Preset::QuakeNet => 3,
            Preset::Custom => return,
        };
        let net = presets().remove(ix);
        for (input, value) in [
            (&self.inputs.name, net.name.clone()),
            (&self.inputs.host, net.host.clone()),
            (&self.inputs.port, net.port.to_string()),
        ] {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.services = net.services;
        self.method = net.auth.method;
        self.tls = net.tls;
        self.hide_host = net.auth.hide_host;
        self.loc_mode = "+x!";
        cx.notify();
    }

    fn value(&self, input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let i = &self.inputs;
        let name = self.value(&i.name, cx);
        let host = self.value(&i.host, cx);
        let port = self
            .value(&i.port, cx)
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0);
        self.error = if name.is_empty() {
            Some("Enter a network name.".into())
        } else if self
            .taken_names
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&name))
        {
            Some(format!("A network named {name} exists already.").into())
        } else if host.is_empty() {
            Some("Enter the server host.".into())
        } else if port.is_none() {
            Some("The port must be a number from 1 to 65535.".into())
        } else {
            None
        };
        if self.error.is_some() {
            cx.notify();
            return;
        }
        let network = NetworkConfig {
            name,
            host,
            port: port.unwrap_or(6697),
            tls: self.tls,
            tls_verify: self.tls_verify,
            client_cert: self.value(&i.client_cert, cx),
            websocket: self.value(&i.websocket, cx),
            nick: self.value(&i.nick, cx),
            alt_nicks: parse_list(&self.value(&i.alt_nicks, cx)),
            username: self.value(&i.username, cx),
            realname: self.value(&i.realname, cx),
            autojoin: parse_list(&self.value(&i.autojoin, cx)),
            autoload_channels: parse_list(&self.value(&i.autoload_channels, cx)),
            services: self.services,
            join_after_auth: self.join_after_auth,
            autoconnect: self.autoconnect,
            auth: AuthSection {
                method: self.method,
                account: self.value(&i.account, cx),
                loc_mode: self.loc_mode.to_string(),
                totp: self.totp,
                hide_host: self.hide_host,
            },
        };
        let password = |input: &Entity<InputState>| {
            let value = input.read(cx).value().to_string();
            (!value.is_empty() || !self.editing).then_some(value)
        };
        let saved = Saved {
            network,
            auth_password: password(&i.auth_password),
            server_password: password(&i.server_password),
            keep: self.keep,
        };
        window.close_dialog(cx);
        (self.on_save)(saved, window, cx);
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut Self, bool),
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(on)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                set(this, *checked);
                cx.notify();
            }))
    }
}

fn row(label: &'static str, field: impl IntoElement) -> impl IntoElement {
    h_flex()
        .gap_2()
        .child(div().w(px(130.)).flex_shrink_0().text_sm().child(label))
        .child(div().flex_1().child(field))
}

impl Render for NetworkForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let i = &self.inputs;
        let web = cfg!(target_family = "wasm");
        let presets = [
            (Preset::Libera, "Libera.Chat"),
            (Preset::Oftc, "OFTC"),
            (Preset::Undernet, "Undernet"),
            (Preset::QuakeNet, "QuakeNet"),
            (Preset::Custom, "Custom"),
        ];
        let preset_buttons =
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(presets.iter().enumerate().map(|(ix, (preset, label))| {
                    use gpui_kit::component::Selectable as _;
                    let preset = *preset;
                    Button::new(("preset", ix))
                        .label(*label)
                        .xsmall()
                        .selected(self.preset == preset)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_preset(preset, window, cx)
                        }))
                }));
        let services = choice(
            "services",
            &[
                (ServicesFlavor::Atheme, "Atheme"),
                (ServicesFlavor::Anope, "Anope"),
                (ServicesFlavor::Undernet, "Undernet X"),
                (ServicesFlavor::QuakeNet, "QuakeNet Q"),
                (ServicesFlavor::Generic, "Generic"),
                (ServicesFlavor::None, "None"),
            ],
            self.services,
            cx,
            |this: &mut Self, v, _| this.services = v,
        );
        let mut methods = vec![
            (AuthMethod::None, "None"),
            (AuthMethod::SaslPlain, "SASL PLAIN"),
            (AuthMethod::NickServ, "NickServ"),
            (AuthMethod::UndernetLoc, "X LoC"),
            (AuthMethod::UndernetLogin, "X LOGIN"),
            (AuthMethod::QuakeNet, "Q CHALLENGEAUTH"),
        ];
        if !web {
            methods.insert(2, (AuthMethod::SaslExternal, "SASL EXTERNAL"));
        }
        let method = choice(
            "method",
            &methods,
            self.method,
            cx,
            |this: &mut Self, v, _| this.method = v,
        );
        let loc = choice(
            "loc",
            &[
                ("+x!", "+x! hide host, X must be up"),
                ("-x!", "-x! no hiding"),
                ("-!+x", "-!+x always connect"),
            ],
            self.loc_mode,
            cx,
            |this: &mut Self, v, _| this.loc_mode = v,
        );
        let undernet = matches!(
            self.method,
            AuthMethod::UndernetLoc | AuthMethod::UndernetLogin
        );
        v_flex()
            .id("network-form")
            .gap_2()
            .max_h(px(560.))
            .overflow_y_scroll()
            .child(row("Preset", preset_buttons))
            .child(row("Name", Input::new(&i.name)))
            .child(row("Host", Input::new(&i.host)))
            .child(row("Port", Input::new(&i.port)))
            .child(row(
                "Security",
                h_flex()
                    .gap_3()
                    .child(self.toggle("tls", "TLS", self.tls, |t, v| t.tls = v, cx))
                    .child(self.toggle(
                        "tls-verify",
                        "Verify certificate",
                        self.tls_verify,
                        |t, v| t.tls_verify = v,
                        cx,
                    )),
            ))
            .children((!self.tls).then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(if self.method == AuthMethod::QuakeNet {
                        "Unencrypted chat. Q login uses a challenge response."
                    } else {
                        "Unencrypted connection. Passwords can cross the network in plain text."
                    })
            }))
            .children((!web).then(|| row("Client cert", Input::new(&i.client_cert))))
            .children(web.then(|| row("WebSocket", Input::new(&i.websocket))))
            .child(row("Nick", Input::new(&i.nick)))
            .child(row("Other nicks", Input::new(&i.alt_nicks)))
            .child(row("Username", Input::new(&i.username)))
            .child(row("Real name", Input::new(&i.realname)))
            .child(row("Join", Input::new(&i.autojoin)))
            .child(row("Auto previews in", Input::new(&i.autoload_channels)))
            .child(row("Services", services))
            .child(row("Login", method))
            .children(web.then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Client certificates are not available in the browser")
            }))
            .children((self.method == AuthMethod::UndernetLoc).then(|| row("LoC mode", loc)))
            .children(
                (self.method != AuthMethod::None && self.method != AuthMethod::SaslExternal).then(
                    || {
                        v_flex()
                            .gap_2()
                            .child(row("Account", Input::new(&i.account)))
                            .child(row("Password", Input::new(&i.auth_password)))
                    },
                ),
            )
            .children(undernet.then(|| {
                self.toggle(
                    "totp",
                    "Ask for a TOTP code on connect",
                    self.totp,
                    |t, v| t.totp = v,
                    cx,
                )
            }))
            .children((self.method == AuthMethod::QuakeNet).then(|| {
                self.toggle(
                    "hide-host",
                    "Hide my host (+x) after login",
                    self.hide_host,
                    |t, v| t.hide_host = v,
                    cx,
                )
            }))
            .child(row("Server password", Input::new(&i.server_password)))
            .child(
                h_flex()
                    .gap_3()
                    .child(self.toggle(
                        "join-after-auth",
                        "Join after login",
                        self.join_after_auth,
                        |t, v| t.join_after_auth = v,
                        cx,
                    ))
                    .child(self.toggle(
                        "autoconnect",
                        "Connect at start",
                        self.autoconnect,
                        |t, v| t.autoconnect = v,
                        cx,
                    )),
            )
            .children(secrets::KEYRING.then(|| {
                self.toggle(
                    "keep",
                    "Save passwords in the system keyring",
                    self.keep,
                    |t, v| t.keep = v,
                    cx,
                )
            }))
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_sm().text_color(danger).child(e)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("net-cancel")
                            .label("Cancel")
                            .small()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("net-save")
                            .label("Save")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

/// Opens the dialog for a new network (`existing` None) or an edit.
pub fn open(
    existing: Option<NetworkConfig>,
    taken_names: Vec<String>,
    window: &mut Window,
    cx: &mut App,
    on_save: impl Fn(Saved, &mut Window, &mut App) + 'static,
) {
    let title: SharedString = match &existing {
        Some(net) => format!("Edit {}", net.name).into(),
        None => "Add Network".into(),
    };
    let form = cx.new(|cx| NetworkForm::new(existing, taken_names, Box::new(on_save), window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .width(px(620.))
            .child(form.clone())
    });
}
