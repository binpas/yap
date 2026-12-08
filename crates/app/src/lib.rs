use gpui_kit::*;

struct Hello;

impl Render for Hello {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(0x16161a)).text_color(rgb(0xffffff)).text_3xl().font_family("IBM Plex Sans").child("yap")
    }
}

fn boot(cx: &mut App) {
    #[cfg(target_family = "wasm")]
    cx.text_system()
        .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!("../fonts/IBMPlexSans-Regular.ttf").as_slice())])
        .expect("font");
    gpui_kit::init(cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions { title: Some("yap".into()), ..Default::default() }),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            true
        });
        cx.new(|_| Hello)
    })
    .expect("open window");
}

#[cfg(not(target_family = "wasm"))]
pub fn run() {
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(boot);
}

#[cfg(target_family = "wasm")]
pub fn run() {}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    use gpui_kit::platform::WebBackendPreference;
    gpui_kit::platform::web_init();
    // `?renderer=webgl` forces WebGL2 for browsers whose WebGPU does not draw.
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
