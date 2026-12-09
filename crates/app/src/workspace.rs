use std::time::Duration;

#[cfg(not(target_family = "wasm"))]
mod updates;

use gpui_kit::component::dock::{
    DockArea, DockAreaState, DockEvent, DockLayout, DockPlacement, DockSkin, InsertTarget, PanelId,
    PanelInfo, panel_handle, register_panel,
};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::{ActiveTheme, Placement, WindowExt as _, v_flex};
use gpui_kit::*;
use yap_core::config::Config;
use yap_core::services::ServicesFlavor;
use yap_core::session::Secrets;

use crate::buffer::{BufferId, BufferKind};
use crate::client::{Client, ClientEvent, UiRequest, client};
use crate::dialogs::{self, Field, Prompt};
use crate::media::{self, FetchSettings, MediaId};
use crate::panels::{BufferPanel, MediaPanel, NetworksPanel, ServicesPanel, UsersPanel};
use crate::secrets::{self, SecretKind};
use crate::storage;
use crate::{
    About, AddNetwork, Connect, Disconnect, EditNetwork, Quit, RemoveNetwork, ResetLayout,
    Settings, ShowMedia, ShowNetworks, ShowServices, ShowUsers,
};

const VERSION: Option<usize> = Some(1);
const REGIONS: [DockPlacement; 4] = [
    DockPlacement::Center,
    DockPlacement::Left,
    DockPlacement::Right,
    DockPlacement::Bottom,
];

pub(crate) struct Workspace {
    dock: Entity<DockArea>,
    menu_bar: Entity<AppMenuBar>,
    client: Entity<Client>,
    /// Keeps action dispatch inside the workspace when no panel or input has focus. macOS shows no in-window menu
    /// bar, so after launch nothing else in the window is focused and menu actions would reach no listener.
    focus: FocusHandle,
    save_task: Option<Task<()>>,
    #[cfg(not(target_family = "wasm"))]
    updates: updates::UpdateStatus,
    _subscriptions: [Subscription; 2],
}

struct GlobalWorkspace(WeakEntity<Workspace>);
impl Global for GlobalWorkspace {}

pub(crate) fn with_workspace(
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    let Some(view) = cx.try_global::<GlobalWorkspace>().map(|g| g.0.clone()) else {
        return;
    };
    window.defer(cx, move |window, cx| {
        let _ = view.update(cx, |this, cx| f(this, window, cx));
    });
}

pub(crate) fn register(cx: &mut App) {
    register_panel(cx, BufferPanel::NAME, |state, window, cx| {
        let saved = if let PanelInfo::Panel(data) = state.info() {
            data.get("network")
                .and_then(|n| n.as_str())
                .zip(data.get("target").and_then(|t| t.as_str()))
                .map(|(n, t)| (n.to_owned(), t.to_owned()))
        } else {
            None
        };
        panel_handle(cx.new(|cx| BufferPanel::new(saved, window, cx)))
    });
    register_panel(cx, NetworksPanel::NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| NetworksPanel::new(window, cx)))
    });
    register_panel(cx, UsersPanel::NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| UsersPanel::new(window, cx)))
    });
    register_panel(cx, ServicesPanel::NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| ServicesPanel::new(window, cx)))
    });
    register_panel(cx, MediaPanel::NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| MediaPanel::new(window, cx)))
    });
}

impl Workspace {
    pub(crate) fn new(
        layout: Option<String>,
        warning: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        cx.set_global(GlobalWorkspace(weak));
        let (dock, skin) = DockSkin::dock_area("yap", VERSION, window, cx);
        skin.set_close_button_visible(true, cx);
        let client = client(cx);
        #[cfg(target_os = "macos")]
        cx.set_menus(menus());
        gpui_kit::component::GlobalState::global_mut(cx)
            .set_app_menus(menus().into_iter().map(Menu::owned).collect());
        let menu_bar = AppMenuBar::new(cx);
        let dock_changed =
            cx.subscribe_in(&dock, window, |this, _, event: &DockEvent, window, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.schedule_save(window, cx);
                }
            });
        let events = cx.subscribe_in(&client, window, |this, _, event, window, cx| {
            this.handle_event(event, window, cx)
        });
        let this = Self {
            dock,
            menu_bar,
            client,
            focus: cx.focus_handle(),
            save_task: None,
            #[cfg(not(target_family = "wasm"))]
            updates: updates::UpdateStatus::default(),
            _subscriptions: [dock_changed, events],
        };
        let restored = layout.map(|text| -> Result<(), String> {
            let state: DockAreaState = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            if state.version != VERSION {
                return Err("incompatible version".into());
            }
            this.dock
                .update(cx, |dock, cx| dock.load(state, window, cx))
                .map_err(|e| e.to_string())
        });
        if !matches!(restored, Some(Ok(()))) {
            this.default_layout(window, cx);
        }
        if warning.is_some() || matches!(restored, Some(Err(_))) {
            window.defer(cx, move |window, cx| {
                if let Some(Err(error)) = restored {
                    window.push_notification(format!("Layout reset: {error}"), cx);
                }
                if let Some(warning) = warning {
                    window.push_notification(warning, cx);
                }
            });
        }
        this
    }

    pub(crate) fn autoconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let networks: Vec<_> = self
            .client
            .read(cx)
            .networks
            .iter()
            .filter(|n| n.cfg.autoconnect)
            .map(|n| n.id)
            .collect();
        for id in networks {
            self.connect(id, window, cx);
        }
    }

    fn default_layout(&self, window: &mut Window, cx: &mut App) {
        let saved = self
            .client
            .read(cx)
            .networks
            .first()
            .map(|n| (n.cfg.name.clone(), n.cfg.name.clone()));
        let networks = panel_handle(cx.new(|cx| NetworksPanel::new(window, cx)));
        let buffer = panel_handle(cx.new(|cx| BufferPanel::new(saved, window, cx)));
        let users = panel_handle(cx.new(|cx| UsersPanel::new(window, cx)));
        let services = panel_handle(cx.new(|cx| ServicesPanel::new(window, cx)));
        let media = panel_handle(cx.new(|cx| MediaPanel::new(window, cx)));
        self.dock.update(cx, |dock, cx| {
            for region in [
                DockPlacement::Left,
                DockPlacement::Right,
                DockPlacement::Bottom,
            ] {
                dock.remove_dock(region, window, cx);
            }
            dock.set_version(VERSION, cx);
            dock.set_center(DockLayout::tabs().panel_view(buffer, cx), window, cx);
            dock.set_dock(
                DockPlacement::Left,
                DockLayout::tabs().panel_view(networks, cx),
                window,
                cx,
            );
            dock.set_dock_size(DockPlacement::Left, px(220.), window, cx);
            let right = DockLayout::tabs()
                .panel_view(users, cx)
                .panel_view(services, cx)
                .panel_view(media, cx);
            dock.set_dock(DockPlacement::Right, right, window, cx);
            dock.set_dock_size(DockPlacement::Right, px(280.), window, cx);
        });
    }

    pub(crate) fn save_layout(&self, cx: &App) -> Result<(), String> {
        let json =
            serde_json::to_string(&self.dock.read(cx).dump(cx)).map_err(|e| e.to_string())?;
        storage::save_layout(&json)
    }

    fn schedule_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = this.save_layout(cx) {
                    window.push_notification(format!("Layout not saved: {error}"), cx);
                }
            });
        }));
    }

    fn find<P: 'static>(
        &self,
        cx: &App,
        matches: impl Fn(&P) -> bool,
    ) -> Option<(DockPlacement, PanelId, Entity<P>)> {
        let dock = self.dock.read(cx);
        for region in REGIONS {
            if let Some(tree) = dock.layout(region) {
                for id in tree.panels() {
                    if let Some(view) = dock.panel(id).and_then(|p| p.view().downcast::<P>().ok())
                        && matches(view.read(cx))
                    {
                        return Some((region, id, view));
                    }
                }
            }
        }
        None
    }

    fn show<P: gpui_kit::component::dock::Panel>(
        &self,
        region: DockPlacement,
        new: impl FnOnce(&mut Window, &mut Context<P>) -> P,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<P> {
        let (region, id, view) = self.find(cx, |_: &P| true).unwrap_or_else(|| {
            let view = cx.new(|cx| new(window, cx));
            let id = PanelId::from(view.entity_id());
            self.dock.update(cx, |dock, cx| {
                dock.add_panel_view(panel_handle(view.clone()), region, None, window, cx)
            });
            (region, id, view)
        });
        self.reveal(region, id, window, cx);
        view
    }

    fn reveal(&self, region: DockPlacement, id: PanelId, window: &mut Window, cx: &mut App) {
        self.dock.update(cx, |d, cx| {
            if region != DockPlacement::Center && !d.is_dock_open(region) {
                d.toggle_dock(region, window, cx);
            }
            d.select_panel(id, window, cx);
        });
    }

    pub(crate) fn open_buffer(
        &mut self,
        id: BufferId,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, target) = {
            let client = self.client.read(cx);
            let Some(net) = client.network(id.0) else {
                return;
            };
            let Some(buffer) = client.buffer(&id) else {
                return;
            };
            (
                net.cfg.name.clone(),
                buffer.read(cx).display_name.to_string(),
            )
        };
        if !split
            && let Some((region, panel, _)) =
                self.find(cx, |p: &BufferPanel| p.buffer_id(cx).as_ref() == Some(&id))
        {
            self.reveal(region, panel, window, cx);
        } else {
            let active = self.client.read(cx).active.clone();
            let anchor = self
                .find(cx, |p: &BufferPanel| p.buffer_id(cx) == active)
                .map(|(r, p, _)| (r, p));
            let panel = cx.new(|cx| BufferPanel::new(Some((name, target)), window, cx));
            let panel_id = PanelId::from(panel.entity_id());
            self.dock.update(cx, |dock, cx| {
                let node = anchor.and_then(|(region, id)| dock.layout(region)?.find_panel_node(id));
                dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
                if split && let Some(node) = node {
                    dock.move_panel(
                        panel_id,
                        InsertTarget::Split {
                            node,
                            placement: Placement::Right,
                            size: None,
                        },
                        window,
                        cx,
                    );
                }
                dock.select_panel(panel_id, window, cx);
            });
        }
        self.client
            .update(cx, |client, cx| client.set_active(Some(id), cx));
    }

    pub(crate) fn show_media(&mut self, id: MediaId, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.show(DockPlacement::Right, MediaPanel::new, window, cx);
        panel.update(cx, |media, cx| media.select(id, cx));
    }

    fn handle_event(&mut self, event: &ClientEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ClientEvent::BufferOpened(id) => {
                let is_channel = self
                    .client
                    .read(cx)
                    .buffer(id)
                    .is_some_and(|b| b.read(cx).kind == BufferKind::Channel);
                if is_channel
                    && self
                        .find(cx, |p: &BufferPanel| p.buffer_id(cx).as_ref() == Some(id))
                        .is_none()
                {
                    self.open_buffer(id.clone(), false, window, cx);
                }
            }
            ClientEvent::BufferClosed(id) => {
                while let Some((_, _, panel)) =
                    self.find(cx, |p: &BufferPanel| p.bound_id(cx) == Some(id))
                {
                    self.dock
                        .update(cx, |dock, cx| dock.remove_panel(panel, window, cx));
                }
                if self.dock.read(cx).is_empty(DockPlacement::Center, cx) {
                    let welcome = cx.new(|cx| BufferPanel::new(None, window, cx));
                    self.dock.update(cx, |dock, cx| {
                        dock.set_center(
                            DockLayout::tabs().panel_view(panel_handle(welcome), cx),
                            window,
                            cx,
                        );
                    });
                }
            }
            ClientEvent::NetworksChanged => cx.notify(),
            ClientEvent::Reconnect(id) => {
                if let Some(secrets) = self.client.read(cx).reconnect_secrets(*id) {
                    self.start(*id, secrets, window, cx);
                } else {
                    self.connect(*id, window, cx);
                }
            }
            ClientEvent::Notify(note) => {
                window.push_notification(note.clone(), cx);
            }
        }
    }

    pub(crate) fn ui_request(
        &mut self,
        request: UiRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            UiRequest::OpenBuffer(id) => self.open_buffer(id, false, window, cx),
            UiRequest::Connect(id) => self.connect(id, window, cx),
            UiRequest::LoginDialog(id) => self.login(id, window, cx),
        }
    }

    fn selected_network(&self, cx: &App) -> Option<usize> {
        let client = self.client.read(cx);
        client
            .active_network()
            .or_else(|| client.networks.first())
            .map(|n| n.id)
    }

    pub(crate) fn connect(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.read(cx);
        let Some(network) = client.network(id) else {
            return;
        };
        if network.is_connected() {
            return;
        }
        if let Err(error) = client.connect_target(&network.cfg) {
            self.settings(Some(error.into()), Some(id), window, cx);
            return;
        }
        let cfg = network.cfg.clone();
        let secrets = self
            .client
            .update(cx, |client, cx| client.stored_secrets(id, cx));
        if Client::needs_auth_password(&cfg) && secrets.auth_password.is_none() {
            let title = format!("Password for {}", cfg.name);
            dialogs::prompt(
                Prompt {
                    title: title.into(),
                    message: None,
                    fields: vec![Field::secret("Account password")],
                    check: secrets::KEYRING.then(|| ("Save in system keyring".into(), true)),
                    ok: "Continue".into(),
                    danger: false,
                },
                window,
                cx,
                move |mut values, keep, window, cx| {
                    let password = values.remove(0);
                    if password.is_empty() {
                        window.push_notification("Enter the account password to connect.", cx);
                        return;
                    }
                    with_workspace(window, cx, move |this, window, cx| {
                        if this.client.read(cx).network(id).is_none() {
                            return;
                        }
                        this.client.update(cx, |client, cx| {
                            client.set_secret(
                                &cfg.name,
                                SecretKind::Auth,
                                password.clone(),
                                keep,
                                cx,
                            )
                        });
                        this.connect_with_secrets(
                            id,
                            Secrets {
                                auth_password: Some(password),
                                ..secrets
                            },
                            window,
                            cx,
                        );
                    });
                },
            );
        } else {
            self.connect_with_secrets(id, secrets, window, cx);
        }
    }

    fn connect_with_secrets(
        &mut self,
        id: usize,
        secrets: Secrets,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .client
            .read(cx)
            .network(id)
            .is_some_and(|n| Client::needs_totp(&n.cfg))
        {
            ask_totp(id, secrets, window, cx);
        } else {
            self.start(id, secrets, window, cx);
        }
    }

    fn start(&mut self, id: usize, secrets: Secrets, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self
            .client
            .update(cx, |client, cx| client.start(id, secrets, cx))
        {
            window.push_notification(error, cx);
        }
    }

    pub(crate) fn network_dialog(
        &mut self,
        id: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.read(cx);
        let existing = id.and_then(|id| client.network(id)).map(|n| n.cfg.clone());
        let names = client
            .networks
            .iter()
            .filter(|n| Some(n.id) != id)
            .map(|n| n.cfg.name.clone())
            .collect();
        dialogs::network::open(existing, names, window, cx, move |saved, window, cx| {
            with_workspace(window, cx, move |this, window, cx| {
                let name = saved.network.name.clone();
                let connect = saved.network.autoconnect;
                let network = this.client.update(cx, |client, cx| {
                    let network = if let Some(id) = id {
                        client.update_network(id, saved.network, cx);
                        id
                    } else {
                        client.add_network(saved.network, cx)
                    };
                    for (kind, password) in [
                        (SecretKind::Auth, saved.auth_password),
                        (SecretKind::Server, saved.server_password),
                    ] {
                        if let Some(password) = password {
                            client.set_secret(&name, kind, password, saved.keep, cx);
                        }
                    }
                    network
                });
                this.open_buffer((network, String::new()), false, window, cx);
                if connect {
                    this.connect(network, window, cx);
                }
            });
        });
    }

    fn settings(
        &mut self,
        note: Option<SharedString>,
        connect: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = self.client.read(cx).config.clone();
        dialogs::settings::open(&config, note, window, cx, move |config, window, cx| {
            media::store(cx).update(cx, |store, _| store.settings = fetch_settings(&config));
            client(cx).update(cx, |client, cx| {
                client.config.ui = config.ui;
                client.config.media = config.media;
                client.config.web = config.web;
                client.save_config(cx);
                cx.notify();
            });
            if let Some(id) = connect {
                if !client(cx).read(cx).config.web.gateway_url.is_empty() {
                    with_workspace(window, cx, move |this, window, cx| {
                        this.connect(id, window, cx)
                    });
                }
            }
        });
    }

    fn remove_network(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(network) = self.client.read(cx).network(id) else {
            return;
        };
        dialogs::prompt(
            Prompt {
                title: format!("Remove {}?", network.cfg.name).into(),
                message: Some("This removes the network and its saved passwords.".into()),
                fields: Vec::new(),
                check: None,
                ok: "Remove".into(),
                danger: true,
            },
            window,
            cx,
            move |_, _, _, cx| {
                client(cx).update(cx, |client, cx| client.remove_network(id, cx));
            },
        );
    }

    fn login(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(network) = self.client.read(cx).network(id) else {
            return;
        };
        if !network.session.registered() || !network.is_connected() {
            window.push_notification("Connect to the network before logging in.", cx);
            return;
        }
        let title = match network.cfg.services {
            ServicesFlavor::Undernet => "X Login",
            ServicesFlavor::QuakeNet => "Q Login",
            ServicesFlavor::None => {
                window.push_notification("This network has no services.", cx);
                return;
            }
            _ => "NickServ Identify",
        };
        let mut fields = vec![
            Field::text("Account", &network.cfg.auth.account),
            Field::secret("Password"),
        ];
        if network.cfg.services == ServicesFlavor::Undernet {
            fields.push(Field::text("TOTP (if enabled)", ""));
        }
        dialogs::prompt(
            Prompt {
                title: title.into(),
                message: None,
                fields,
                check: None,
                ok: "Log In".into(),
                danger: false,
            },
            window,
            cx,
            move |values, _, window, cx| {
                let account = values[0].trim();
                let totp = values.get(2).map(|s| s.trim()).filter(|s| !s.is_empty());
                if account.is_empty()
                    || values[1].is_empty()
                    || totp.is_some_and(|code| !valid_totp(code))
                {
                    window.push_notification(
                        "Enter an account, a password, and a valid TOTP code if required.",
                        cx,
                    );
                    return;
                }
                client(cx).update(cx, |client, cx| {
                    client.service_login(id, account, &values[1], totp, cx)
                });
            },
        );
    }
}

fn ask_totp(id: usize, secrets: Secrets, window: &mut Window, cx: &mut App) {
    dialogs::prompt(
        Prompt {
            title: "Authenticator code".into(),
            message: Some("Enter the six digits from your authenticator.".into()),
            fields: vec![Field::secret("TOTP code")],
            check: None,
            ok: "Connect".into(),
            danger: false,
        },
        window,
        cx,
        move |mut values, _, window, cx| {
            let code = values.remove(0);
            with_workspace(window, cx, move |this, window, cx| {
                if valid_totp(&code) {
                    this.start(
                        id,
                        Secrets {
                            totp: Some(code),
                            ..secrets
                        },
                        window,
                        cx,
                    );
                } else {
                    ask_totp(id, secrets, window, cx);
                }
            });
        },
    );
}

fn valid_totp(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn fetch_settings(config: &Config) -> FetchSettings {
    FetchSettings {
        max_bytes: config.media.max_image_bytes,
        gateway_url: config.web.gateway_url.clone(),
    }
}

fn menus() -> Vec<Menu> {
    fn action(name: &'static str, action: impl Action) -> MenuItem {
        MenuItem::action(name, action)
    }
    vec![
        Menu::new("File").items(vec![
            action("Add Network…", AddNetwork),
            action("Settings…", Settings),
            MenuItem::separator(),
            action("Quit", Quit),
        ]),
        Menu::new("Network").items(vec![
            action("Connect", Connect),
            action("Disconnect", Disconnect),
            action("Edit Network…", EditNetwork),
            action("Remove Network…", RemoveNetwork),
        ]),
        Menu::new("View").items(vec![
            action("Networks", ShowNetworks),
            action("Users", ShowUsers),
            action("Services", ShowServices),
            action("Media", ShowMedia),
            MenuItem::separator(),
            action("Reset Layout", ResetLayout),
        ]),
        Menu::new("Help").items(vec![
            #[cfg(not(target_family = "wasm"))]
            action("Check for Updates…", crate::CheckForUpdates),
            action("About yap", About),
        ]),
    ]
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let theme = cx.theme();
        let root = v_flex()
            .id("yap-workspace")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone());
        #[cfg(not(target_family = "wasm"))]
        let root = root.on_action(cx.listener(|this, _: &crate::CheckForUpdates, window, cx| {
            this.manual_update_check(window, cx);
        }));
        let root = root
            .children((!cfg!(target_os = "macos")).then(|| {
                div()
                    .w_full()
                    .h(px(28.))
                    .flex_none()
                    .child(self.menu_bar.clone())
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.dock.clone()),
            );
        #[cfg(not(target_family = "wasm"))]
        let root = root.children(self.update_status(cx));
        root.on_action(
            cx.listener(|this, _: &AddNetwork, window, cx| this.network_dialog(None, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &Settings, window, cx| this.settings(None, None, window, cx)),
        )
        .on_action(cx.listener(|this, _: &Quit, window, cx| {
            if let Err(error) = this.save_layout(cx) {
                window.push_notification(format!("Layout not saved: {error}"), cx);
            }
            if cfg!(target_family = "wasm") {
                window.push_notification("Close this tab to quit yap.", cx);
            } else {
                cx.quit();
            }
        }))
        .on_action(cx.listener(|this, _: &Connect, window, cx| {
            if let Some(id) = this.selected_network(cx) {
                this.connect(id, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &Disconnect, _, cx| {
            if let Some(id) = this.selected_network(cx) {
                this.client
                    .update(cx, |client, cx| client.disconnect(id, None, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &EditNetwork, window, cx| {
            if let Some(id) = this.selected_network(cx) {
                this.network_dialog(Some(id), window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &RemoveNetwork, window, cx| {
            if let Some(id) = this.selected_network(cx) {
                this.remove_network(id, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ShowNetworks, window, cx| {
            this.show(DockPlacement::Left, NetworksPanel::new, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowUsers, window, cx| {
            this.show(DockPlacement::Right, UsersPanel::new, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowServices, window, cx| {
            this.show(DockPlacement::Right, ServicesPanel::new, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowMedia, window, cx| {
            this.show(DockPlacement::Right, MediaPanel::new, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ResetLayout, window, cx| {
            this.default_layout(window, cx);
            this.schedule_save(window, cx);
        }))
        .on_action(cx.listener(|_, _: &About, window, cx| {
            dialogs::info(
                concat!("yap ", env!("CARGO_PKG_VERSION")),
                "An IRC client. Licensed under GNU GPL version 3 only.",
                window,
                cx,
            )
        }))
    }
}
