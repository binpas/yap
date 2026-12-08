//! Link previews in transcripts and the active conversation's media gallery.

use std::{collections::HashSet, sync::Arc};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Image, Img, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, Window, div, img, px,
};
use yap_core::casemap::CaseMapping;

use crate::buffer::Buffer;
use crate::client::{Client, ClientEvent, client};
use crate::media::{self, MediaId, MediaItem, MediaState};
use crate::workspace;

pub struct MediaPanel {
    focus: FocusHandle,
    selected: Option<MediaId>,
    binding: Option<(Entity<Buffer>, Subscription)>,
    _client: Subscription,
    _media: Subscription,
}

impl MediaPanel {
    pub const NAME: &'static str = "yap.media";

    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = client(cx);
        let mut panel = Self {
            focus: cx.focus_handle(),
            selected: None,
            binding: None,
            _client: cx.observe(&model, |panel, client, cx| {
                let buffer = active_buffer(client.read(cx));
                panel.bind(buffer, cx);
            }),
            _media: cx.observe(&media::store(cx), |_, _, cx| cx.notify()),
        };
        let buffer = active_buffer(model.read(cx));
        panel.bind(buffer, cx);
        panel
    }

    pub fn select(&mut self, id: MediaId, cx: &mut Context<Self>) {
        // A split can become active immediately before opening a preview.
        let buffer = active_buffer(client(cx).read(cx));
        self.bind(buffer, cx);
        if self.selected != Some(id) {
            self.selected = Some(id);
            cx.notify();
        }
    }

    fn bind(&mut self, buffer: Option<Entity<Buffer>>, cx: &mut Context<Self>) {
        if self.binding.as_ref().map(|(buffer, _)| buffer) == buffer.as_ref() {
            return;
        }
        self.binding = buffer.map(|buffer| {
            let subscription = cx.observe(&buffer, |_, _, cx| cx.notify());
            (buffer, subscription)
        });
        self.selected = None;
        cx.notify();
    }

    fn details(
        &self,
        id: MediaId,
        item: &MediaItem,
        cx: &Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let back = Button::new("media-back")
            .label("← Gallery")
            .small()
            .ghost()
            .on_click(cx.listener(|panel, _, _, cx| {
                panel.selected = None;
                cx.notify();
            }));
        let url: SharedString = item.url.as_str().to_owned().into();
        let open = url.clone();
        let copy = url.clone();
        let colors = cx.theme();
        let art = match &item.state {
            MediaState::Loading => loading(cx).into_any_element(),
            MediaState::Failed(reason) => failure(id, reason.clone(), cx).into_any_element(),
            MediaState::ClickToLoad => Button::new("reload-preview")
                .label("Load preview")
                .small()
                .on_click(move |_, _, cx| load_preview(id, cx))
                .into_any_element(),
            _ => artwork(&item.state, true, cx),
        };
        div()
            .id("media-details")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .child(div().child(back))
            .child(art)
            .when_some(card_title(&item.state), |this, title| {
                this.child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            })
            .child(
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .text_ellipsis()
                    .child(url),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("media-open")
                            .label("Open Link")
                            .small()
                            .on_click(move |_, _, cx| cx.open_url(&open)),
                    )
                    .child(
                        Button::new("media-copy")
                            .label("Copy Link")
                            .small()
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                            }),
                    )
                    .when(
                        matches!(item.state, MediaState::Card { video: true, .. }),
                        |row| {
                            row.child(
                                Button::new("media-play")
                                    .label("Play video")
                                    .small()
                                    .on_click(move |_, _, cx| open_preview(id, cx)),
                            )
                        },
                    ),
            )
    }
}

fn active_buffer(client: &Client) -> Option<Entity<Buffer>> {
    client.active.as_ref().and_then(|id| client.buffer(id))
}

impl EventEmitter<PanelEvent> for MediaPanel {}

impl Focusable for MediaPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for MediaPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for MediaPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        "Media"
    }

    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Media".into())
    }
}

impl Render for MediaPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let media = media::store(cx);
        let media = media.read(cx);
        let root = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .track_focus(&self.focus);
        if let Some((id, item)) = self
            .selected
            .and_then(|id| media.get(id).map(|item| (id, item)))
        {
            return root.child(self.details(id, item, cx));
        }
        let mut seen = HashSet::new();
        let gallery = div()
            .id("media-gallery")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .content_start()
            .gap_2()
            .p_3()
            .children(
                self.binding
                    .as_ref()
                    .into_iter()
                    .flat_map(|(buffer, _)| buffer.read(cx).lines.iter().rev())
                    .flat_map(|line| line.media.iter().rev())
                    .filter_map(|&id| {
                        let item = media.get(id)?;
                        if !matches!(item.state, MediaState::Image(_) | MediaState::Card { .. })
                            || !seen.insert(id)
                        {
                            return None;
                        }
                        Some(
                            thumbnail(id, item, cx)
                                .on_click(cx.listener(move |panel, _, _, cx| panel.select(id, cx))),
                        )
                    }),
            );
        if seen.is_empty() {
            root.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.binding.is_some() {
                        "No loaded previews in this conversation."
                    } else {
                        "Select a conversation to see its media."
                    }),
            )
        } else {
            root.child(gallery)
        }
    }
}

fn thumbnail(id: MediaId, item: &MediaItem, cx: &App) -> Button {
    let title = card_title(&item.state)
        .cloned()
        .unwrap_or_else(|| item.url.host_str().unwrap_or("Image").to_owned().into());
    Button::new(("media-thumbnail", id))
        .ghost()
        .w(px(160.))
        .max_w_full()
        .h_auto()
        .p_1()
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(artwork(&item.state, false, cx))
                .child(div().text_sm().text_ellipsis().child(title)),
        )
}

fn card_title(state: &MediaState) -> Option<&SharedString> {
    match state {
        MediaState::Card { title, .. } => Some(title),
        _ => None,
    }
}

fn fitted_image(image: &Arc<Image>) -> Stateful<Img> {
    img(image.clone())
        .id("preview-image")
        .object_fit(ObjectFit::Contain)
}

fn artwork(state: &MediaState, details: bool, cx: &App) -> AnyElement {
    let (image, glyph) = match state {
        MediaState::Image(image) => (Some(image), ""),
        MediaState::Card { poster, video, .. } => (poster.as_ref(), if *video { "▶" } else { "↗" }),
        _ => unreachable!("artwork requires a loaded preview"),
    };
    if let Some(image) = image {
        fitted_image(image)
            .w_full()
            .rounded_sm()
            .when(details, |image| image.max_h(px(640.)))
            .when(!details, |image| image.h(px(110.)))
            .into_any_element()
    } else {
        div()
            .w_full()
            .h(px(110.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .bg(cx.theme().muted)
            .text_color(cx.theme().muted_foreground)
            .text_2xl()
            .child(glyph)
            .into_any_element()
    }
}

pub(super) fn inline_preview(
    id: MediaId,
    item: &MediaItem,
    network: usize,
    channel: Option<&SharedString>,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme();
    match &item.state {
        MediaState::ClickToLoad => {
            let host = item.url.host_str().unwrap_or_default();
            let channel = channel.cloned();
            div()
                .id("load-preview")
                .max_w_full()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(colors.border)
                .text_sm()
                .text_color(colors.link)
                .cursor_pointer()
                .hover(|chip| chip.bg(colors.accent))
                .on_click(move |_, _, cx| load_preview(id, cx))
                .child(format!("▸ Load preview · {host}"))
                .context_menu(move |mut menu, _, cx| {
                    let media = media::store(cx);
                    if let Some(host) = media.read(cx).get(id).and_then(|item| item.url.host_str())
                    {
                        let label = format!("Always load from {host}");
                        let host = host.to_owned();
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            allow_host(&host, cx);
                            load_preview(id, cx);
                        }));
                    }
                    if let Some(channel) = &channel {
                        let label = format!("Always load in {channel}");
                        let channel = channel.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            allow_channel(network, &channel, cx);
                            load_preview(id, cx);
                        }));
                    }
                    menu
                })
                .into_any_element()
        }
        MediaState::Loading => loading(cx).into_any_element(),
        MediaState::Image(image) => fitted_image(image)
            .max_w_full()
            .max_h(px(240.))
            .rounded_sm()
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                workspace::with_workspace(window, cx, move |workspace, window, cx| {
                    workspace.show_media(id, window, cx);
                });
            })
            .into_any_element(),
        MediaState::Card {
            title,
            site,
            poster,
            video,
        } => div()
            .id("preview-card")
            .max_w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(colors.border)
            .rounded_md()
            .cursor_pointer()
            .hover(|card| card.bg(colors.accent))
            .on_click(move |_, _, cx| open_preview(id, cx))
            .when_some(poster.as_ref(), |card, image| {
                card.child(
                    fitted_image(image)
                        .max_w_full()
                        .max_h(px(180.))
                        .rounded_sm(),
                )
            })
            .when(poster.is_none(), |card| {
                card.child(if *video { "▶" } else { "↗" })
            })
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child(title.clone()),
            )
            .when_some(site.as_ref(), |card, site| {
                card.child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(colors.muted_foreground)
                        .text_ellipsis()
                        .child(site.clone()),
                )
            })
            .into_any_element(),
        MediaState::Failed(reason) => failure(id, reason.clone(), cx).into_any_element(),
    }
}

fn loading(cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .text_color(muted)
        .child(Spinner::new().small().color(muted))
        .child("Loading preview…")
}

fn failure(id: MediaId, reason: SharedString, cx: &App) -> Div {
    let colors = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_sm()
        .text_color(colors.muted_foreground)
        .child(div().min_w_0().text_ellipsis().child(reason))
        .child(
            Button::new("retry-preview")
                .label("Retry")
                .small()
                .link()
                .flex_shrink_0()
                .on_click(move |_, _, cx| load_preview(id, cx)),
        )
}

fn load_preview(id: MediaId, cx: &mut App) {
    media::store(cx).update(cx, |store, cx| store.load(id, cx));
}

fn open_preview(id: MediaId, cx: &mut App) {
    let media = media::store(cx);
    let Some(item) = media.read(cx).get(id) else {
        return;
    };
    let url = item.url.clone();
    if matches!(item.state, MediaState::Card { video: true, .. }) {
        let model = client(cx);
        let player = model.read(cx).config.media.player.clone();
        if let Err(error) = media::play(&url, &player, cx) {
            model.update(cx, |_, cx| cx.emit(ClientEvent::Notify(error.into())));
        }
    } else {
        cx.open_url(url.as_str());
    }
}

fn allow_host(host: &str, cx: &mut App) {
    client(cx).update(cx, |client, cx| {
        let hosts = &mut client.config.media.autoload_hosts;
        if !hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
        {
            hosts.push(host.to_owned());
            client.save_config(cx);
            cx.notify();
        }
    });
}

fn allow_channel(network: usize, channel: &str, cx: &mut App) {
    client(cx).update(cx, |client, cx| {
        let Some(network) = client.network(network) else {
            return;
        };
        if network
            .cfg
            .autoload_channels
            .iter()
            .any(|allowed| CaseMapping::Rfc1459.eq(allowed, channel))
        {
            return;
        }
        let mut cfg = network.cfg.clone();
        cfg.autoload_channels.push(channel.to_owned());
        client.update_network(network.id, cfg, cx);
    });
}
