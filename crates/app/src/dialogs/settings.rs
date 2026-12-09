//! Settings: timestamps, previews, the video player and the web gateway.

use yap_core::config::Config;

use super::{Field, Prompt, prompt};
use gpui_kit::{App, SharedString, Window};

/// Opens Settings; `note` explains why it opened (e.g. a missing gateway URL).
pub fn open(
    config: &Config,
    note: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
    on_save: impl FnOnce(Config, &mut Window, &mut App) + 'static,
) {
    let web = cfg!(target_family = "wasm");
    let mut fields = vec![
        Field::text(
            "Time stamp format (strftime)",
            config.ui.timestamp_format.clone(),
        ),
        Field::text(
            "Always load previews from (sites, separated by spaces)",
            config.media.autoload_hosts.join(" "),
        ),
        Field::text(
            "Largest image to load (MB)",
            (config.media.max_image_bytes / (1024 * 1024)).to_string(),
        ),
    ];
    fields.push(if web {
        Field::text(
            "yap-gateway URL (https://…)",
            config.web.gateway_url.clone(),
        )
    } else {
        Field::text(
            "Video player command (empty = system default)",
            config.media.player.clone(),
        )
    });
    let base = config.clone();
    prompt(
        Prompt {
            title: "Settings".into(),
            message: note,
            fields,
            check: (!web).then(|| {
                (
                    "Check for updates automatically".into(),
                    config.ui.check_updates,
                )
            }),
            ok: "Save".into(),
            danger: false,
        },
        window,
        cx,
        move |values, check_updates, window, cx| {
            let mut config = base;
            let format = values[0].trim();
            config.ui.timestamp_format = if format.is_empty() {
                "%H:%M".into()
            } else {
                format.to_string()
            };
            config.media.autoload_hosts = values[1]
                .split([' ', ','])
                .filter(|s| !s.is_empty())
                .map(|s| s.trim().to_ascii_lowercase())
                .collect();
            if let Ok(mb) = values[2].trim().parse::<u64>() {
                config.media.max_image_bytes = mb.clamp(1, 512) * 1024 * 1024;
            }
            if web {
                config.web.gateway_url = values[3].trim().trim_end_matches('/').to_string();
            } else {
                config.media.player = values[3].trim().to_string();
                config.ui.check_updates = check_updates;
            }
            on_save(config, window, cx);
        },
    );
}
