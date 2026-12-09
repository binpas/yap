//! Native update checks and the user-confirmed install flow.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::{AnyElement, App, Context, IntoElement, ParentElement, Styled, Window, div, px};

use super::{Workspace, with_workspace};
use crate::dialogs;
use crate::net::native::RUNTIME;
use crate::storage;
use crate::update::{self, Installer, Release};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const DAILY_SECONDS: u64 = 86_400;

#[derive(Default)]
pub(super) struct UpdateStatus {
    checking: bool,
    show_result: bool,
    available: Option<Release>,
    received: Option<Arc<AtomicU64>>,
}

impl Workspace {
    pub(crate) fn check_updates_at_startup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = now();
        if self.client.read(cx).config.ui.check_updates
            && storage::last_update_check()
                .is_none_or(|last| last > at || at - last >= DAILY_SECONDS)
        {
            self.check_updates(false, window, cx);
        }
    }

    pub(super) fn manual_update_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.updates.received.is_some() {
            window.push_notification("An update is already installing.", cx);
            return;
        }
        self.check_updates(true, window, cx);
    }

    fn check_updates(&mut self, manual: bool, window: &mut Window, cx: &mut Context<Self>) {
        if manual && !self.updates.show_result {
            self.updates.show_result = true;
            window.push_notification("Checking for updates…", cx);
        }
        if std::mem::replace(&mut self.updates.checking, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = RUNTIME
                .spawn(update::check(CURRENT))
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result);
            let _ = this.update_in(cx, |this, window, cx| {
                this.updates.checking = false;
                let manual = std::mem::take(&mut this.updates.show_result);
                match result {
                    Ok(release) => {
                        let _ = storage::save_update_check(now());
                        this.updates.available = release;
                        if manual {
                            this.update_dialog(window, cx);
                        }
                    }
                    Err(error) if manual => {
                        window.push_notification(format!("Update check failed: {error}"), cx)
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_dialog(&self, window: &mut Window, cx: &mut App) {
        let Some(release) = self.updates.available.clone() else {
            dialogs::info(
                "yap is up to date",
                format!("You have version {CURRENT}."),
                window,
                cx,
            );
            return;
        };
        let installer = update::installer();
        let manual_reason = match &installer {
            Installer::Manual(reason) => Some(*reason),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            _ => None,
        };
        window.open_dialog(cx, move |dialog, _, _| {
            let notes = release.notes.clone();
            let actions = h_flex().gap_2().justify_end().child(
                Button::new("update-notes")
                    .label("Release notes")
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| cx.open_url(notes.as_str())),
            );
            let (notice, actions) = match (manual_reason, &release.asset) {
                (_, None) => (
                    Some("This release has no package for this platform."),
                    actions,
                ),
                (Some(reason), Some(asset)) => {
                    let url = asset.url().clone();
                    (
                        Some(reason),
                        actions.child(
                            Button::new("update-download")
                                .label("Download")
                                .small()
                                .primary()
                                .on_click(move |_, _, cx| cx.open_url(url.as_str())),
                        ),
                    )
                }
                (None, Some(asset)) => {
                    let (asset, installer) = (asset.clone(), installer.clone());
                    (
                        None,
                        actions.child(
                            Button::new("update-install")
                                .label("Update and Restart")
                                .small()
                                .primary()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let (asset, installer) = (asset.clone(), installer.clone());
                                    with_workspace(window, cx, move |this, window, cx| {
                                        this.install_update(installer, asset, window, cx);
                                    });
                                }),
                        ),
                    )
                }
            };
            dialog
                .title(format!("yap {} is available", release.version))
                .width(px(465.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(format!("You have version {CURRENT}."))
                        .children(notice.map(|text| div().text_sm().child(text)))
                        .child(actions),
                )
        });
    }

    fn install_update(
        &mut self,
        installer: Installer,
        asset: update::Asset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.updates.received.is_some() || self.updates.checking {
            return;
        }
        if let Err(error) = self.save_layout(cx) {
            window.push_notification(
                format!("Update not started: layout could not be saved: {error}"),
                cx,
            );
            return;
        }
        let progress = Arc::new(AtomicU64::new(0));
        self.updates.received = Some(progress.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = RUNTIME
                .spawn(update::install(installer, asset, progress))
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result);
            let _ = this.update_in(cx, |this, window, cx| {
                this.updates.received = None;
                match result {
                    Ok(()) => {
                        if let Err(error) = this.save_layout(cx) {
                            eprintln!("yap: layout not saved before restart: {error}");
                        }
                        cx.quit();
                    }
                    Err(error) => {
                        window.push_notification(format!("Update not installed: {error}"), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if !matches!(
                    this.update(cx, |this, cx| {
                        let downloading = this.updates.received.is_some();
                        if downloading {
                            cx.notify();
                        }
                        downloading
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn update_status(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let release = self.updates.available.as_ref()?;
        let content = if let Some(received) = &self.updates.received {
            let size = release.asset.as_ref().map_or(1, |a| a.size.max(1));
            let percent = received.load(Ordering::Relaxed).saturating_mul(100) / size;
            let text = if percent >= 100 {
                "Verifying and installing update…".into()
            } else {
                format!("Downloading yap {}… {percent}%", release.version)
            };
            div().text_sm().child(text).into_any_element()
        } else if self.updates.checking {
            div()
                .text_sm()
                .child("Checking for updates…")
                .into_any_element()
        } else {
            Button::new("update-available")
                .label(format!("yap {} available", release.version))
                .xsmall()
                .on_click(cx.listener(|this, _, window, cx| this.update_dialog(window, cx)))
                .into_any_element()
        };
        Some(
            h_flex()
                .flex_none()
                .h(px(29.))
                .px_2()
                .justify_end()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(content)
                .into_any_element(),
        )
    }
}

fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}
