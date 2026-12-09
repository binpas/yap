extern crate gpui_kit as gpui;

mod buffer;
mod client;
mod dialogs;
mod media;
mod net;
mod secrets;
mod storage;
mod theme;
#[cfg(not(target_family = "wasm"))]
mod update;
mod workspace;

mod panels {
    mod buffer;
    mod media;
    mod networks;
    mod services;
    mod users;

    pub(crate) use buffer::BufferPanel;
    pub(crate) use media::MediaPanel;
    pub(crate) use networks::NetworksPanel;
    pub(crate) use services::ServicesPanel;
    pub(crate) use users::UsersPanel;
}

#[cfg(all(test, feature = "test-support", not(target_family = "wasm")))]
mod tests;

use std::rc::Rc;

use gpui_kit::*;
use yap_core::config::Config;

use client::{Client, GlobalClient};
use net::{Connector, GlobalConnector};
use workspace::Workspace;

gpui_kit::actions!(
    yap,
    [
        AddNetwork,
        Settings,
        Quit,
        Connect,
        Disconnect,
        EditNetwork,
        RemoveNetwork,
        ShowNetworks,
        ShowUsers,
        ShowServices,
        ShowMedia,
        ResetLayout,
        About,
        CompleteNick,
        HistoryPrev,
        HistoryNext
    ]
);

#[cfg(not(target_family = "wasm"))]
gpui_kit::actions!(yap, [CheckForUpdates]);

fn initialize(config: Config, connector: Rc<dyn Connector>, cx: &mut App) {
    gpui_kit::init(cx);
    theme::apply(cx);
    cx.bind_keys([
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-q"
            } else {
                "ctrl-q"
            },
            Quit,
            None,
        ),
        KeyBinding::new("tab", CompleteNick, Some("YapComposer > Input")),
        KeyBinding::new("up", HistoryPrev, Some("YapComposer > Input")),
        KeyBinding::new("down", HistoryNext, Some("YapComposer > Input")),
    ]);
    workspace::register(cx);
    cx.set_global(GlobalConnector(connector));
    media::init(workspace::fetch_settings(&config), cx);
    let client = cx.new(|cx| Client::new(config, cx));
    cx.set_global(GlobalClient(client));
}

fn boot(cx: &mut App) {
    #[cfg(target_family = "wasm")]
    load_fonts(cx);
    #[cfg(not(target_family = "wasm"))]
    let connector = Rc::new(net::native::NativeConnector::new());
    #[cfg(target_family = "wasm")]
    let connector = Rc::new(net::web::WebConnector);
    let (config, warning) = storage::load_config();
    let layout = storage::load_layout();
    initialize(config, connector, cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("yap".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1200.), px(800.)),
            cx,
        ))),
        app_id: Some("io.github.binpas.Yap".into()),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(layout, warning, window, cx));
        let on_close = workspace.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(workspace) = on_close.upgrade()
                && let Err(error) = workspace.read(cx).save_layout(cx)
            {
                eprintln!("yap: layout not saved: {error}");
            }
            cx.quit();
            true
        });
        workspace::with_workspace(window, cx, |workspace, window, cx| {
            workspace.autoconnect(window, cx);
            #[cfg(not(target_family = "wasm"))]
            workspace.check_updates_at_startup(window, cx);
        });
        workspace
    });
    match opened {
        Ok(_) => cx.activate(true),
        Err(error) => {
            eprintln!("yap: cannot open the main window: {error}");
            cx.quit();
        }
    }
}

#[cfg(not(target_family = "wasm"))]
pub fn run() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(boot);
}

#[cfg(target_family = "wasm")]
fn load_fonts(cx: &App) {
    use std::borrow::Cow;
    let fonts: [&[u8]; 6] = [
        include_bytes!("../fonts/IBMPlexSans-Regular.ttf"),
        include_bytes!("../fonts/IBMPlexSans-Bold.ttf"),
        include_bytes!("../fonts/IBMPlexSans-Italic.ttf"),
        include_bytes!("../fonts/IBMPlexSans-BoldItalic.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Regular.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Bold.ttf"),
    ];
    cx.text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
        .expect("load IBM Plex fonts");
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    use gpui_kit::platform::WebBackendPreference;
    gpui_kit::platform::web_init();
    let renderer = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .and_then(|q| web_sys::UrlSearchParams::new_with_str(&q).ok())
        .and_then(|p| p.get("renderer"));
    let backend = match renderer.as_deref() {
        Some("webgl") => WebBackendPreference::WebGl,
        Some("webgpu") => WebBackendPreference::WebGpu,
        _ => WebBackendPreference::Auto,
    };
    gpui_kit::platform::application_with_web_backend(backend)
        .with_assets(gpui_kit::assets::Assets::new("."))
        .run(boot);
}
