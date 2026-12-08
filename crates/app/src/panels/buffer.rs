//! Docked transcript and message composer for a conversation.

use std::ops::Range;

use chrono::format::{Item, StrftimeItems};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::message_scroller::MessageScroller;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontStyle, FontWeight, HighlightStyle, Hsla, InteractiveElement as _, InteractiveText,
    IntoElement as _, MouseButton, ParentElement as _, Render, SharedString, StrikethroughStyle,
    StyleRefinement, Styled as _, StyledText, Subscription, UnderlineStyle, Window, div, px,
};
use yap_core::casemap::CaseMapping;

use crate::buffer::{Buffer, BufferId, BufferKind, Line, LineKind};
use crate::client::{Client, ClientEvent, Network, client};
use crate::{AddNetwork, CompleteNick, HistoryNext, HistoryPrev, media, theme, workspace};

const DEFAULT_TIMESTAMP: &str = "%H:%M";

struct HistoryCursor {
    index: usize,
    draft: SharedString,
}

struct NickCompletion {
    range: Range<usize>,
    candidates: Vec<SharedString>,
    next: usize,
}

pub struct BufferPanel {
    saved: Option<(String, String)>,
    network_id: Option<usize>,
    binding: Option<(Entity<Buffer>, Subscription)>,
    displayed: bool,
    focus: FocusHandle,
    composer: Entity<InputState>,
    history: Option<HistoryCursor>,
    completion: Option<NickCompletion>,
    completing: bool,
    timestamp_format: SharedString,
    _client_events: Subscription,
    _settings: Subscription,
    _media: Subscription,
    _input: Subscription,
    _focus: Subscription,
}

impl BufferPanel {
    pub const NAME: &'static str = "yap.buffer";

    pub fn new(
        saved: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let client = client(cx);
        let composer = cx.new(|cx| InputState::new(window, cx).placeholder("Message or /command"));
        let focus = cx.focus_handle();
        let mut panel = Self {
            saved,
            network_id: None,
            binding: None,
            displayed: false,
            focus: focus.clone(),
            composer: composer.clone(),
            history: None,
            completion: None,
            completing: false,
            timestamp_format: client.read(cx).config.ui.timestamp_format.clone().into(),
            _client_events: cx.subscribe_in(&client, window, |panel, client, event, window, cx| {
                if matches!(
                    event,
                    ClientEvent::BufferOpened(_)
                        | ClientEvent::BufferClosed(_)
                        | ClientEvent::NetworksChanged
                ) && panel.rebind(cx)
                    && panel.displayed
                    && (panel.focus.contains_focused(window, cx)
                        || client.read(cx).active.is_none())
                {
                    panel.activate(cx);
                }
            }),
            _settings: cx.observe(&client, |panel, client, cx| {
                let format = &client.read(cx).config.ui.timestamp_format;
                if format.as_str() != panel.timestamp_format.as_ref() {
                    panel.timestamp_format = format.clone().into();
                    cx.notify();
                }
            }),
            _media: cx.observe(&media::store(cx), |_, _, cx| cx.notify()),
            _input: cx.subscribe_in(
                &composer,
                window,
                |panel, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => panel.submit(window, cx),
                    InputEvent::Change => {
                        panel.history = None;
                        // InputState::replace emits Change even for our own tab completion.
                        if !std::mem::take(&mut panel.completing) {
                            panel.completion = None;
                        }
                    }
                    _ => {}
                },
            ),
            _focus: cx.on_focus_in(&focus, window, |panel, _, cx| panel.activate(cx)),
        };
        panel.rebind(cx);
        panel
    }

    fn network<'a>(&self, client: &'a Client) -> Option<&'a Network> {
        let (name, _) = self.saved.as_ref()?;
        self.network_id
            .and_then(|id| client.network(id))
            .or_else(|| {
                client
                    .networks
                    .iter()
                    .find(|network| network.cfg.name == *name)
            })
    }

    fn resolve<'a>(&self, cx: &'a App) -> Option<&'a Entity<Buffer>> {
        let (name, target) = self.saved.as_ref()?;
        let client = client(cx);
        let network = self.network(client.read(cx))?;
        if target == name {
            return Some(network.server_buffer());
        }
        if let Some((bound, _)) = &self.binding {
            let (network_id, key) = &bound.read(cx).id;
            if *network_id == network.id
                && let Some(buffer) = network.buffers.get(key)
            {
                return Some(buffer);
            }
        }
        network.buffers.get(&network.fold(target))
    }

    pub fn buffer_id(&self, cx: &App) -> Option<BufferId> {
        self.resolve(cx).map(|buffer| buffer.read(cx).id.clone())
    }

    pub(crate) fn bound_id<'a>(&self, cx: &'a App) -> Option<&'a BufferId> {
        self.binding.as_ref().map(|(buffer, _)| &buffer.read(cx).id)
    }

    // The saved name allows restoring closed channels; the live ID also lets
    // the panel follow a network rename without losing its composer or log.
    fn rebind(&mut self, cx: &mut Context<Self>) -> bool {
        let binding = self.resolve(cx).cloned();
        let client = client(cx);
        if let Some(network) = self.network(client.read(cx)) {
            self.network_id = Some(network.id);
            if let Some((name, target)) = &mut self.saved
                && *name != network.cfg.name
            {
                if *target == *name {
                    target.clone_from(&network.cfg.name);
                }
                name.clone_from(&network.cfg.name);
                cx.notify();
            }
        }
        if self.binding.as_ref().map(|(buffer, _)| buffer) == binding.as_ref() {
            return false;
        }
        self.binding = binding.map(|buffer| {
            let subscription = cx.observe(&buffer, |_, _, cx| cx.notify());
            (buffer, subscription)
        });
        self.history = None;
        self.completion = None;
        cx.notify();
        true
    }

    fn activate(&self, cx: &mut Context<Self>) {
        let id = self.buffer_id(cx);
        cx.defer(move |cx| client(cx).update(cx, |client, cx| client.set_active(id, cx)));
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.buffer_id(cx) else { return };
        let input = self.composer.read(cx).value();
        if input.trim().is_empty() {
            return;
        }
        self.history = None;
        self.completion = None;
        self.composer
            .update(cx, |input, cx| input.set_value("", window, cx));
        let request = client(cx).update(cx, |client, cx| client.submit(&id, &input, cx));
        if let Some(request) = request {
            workspace::with_workspace(window, cx, move |workspace, window, cx| {
                workspace.ui_request(request, window, cx);
            });
        }
    }

    fn walk_history(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.resolve(cx) else {
            return;
        };
        let entries = &buffer.read(cx).history;
        let index = self
            .history
            .as_ref()
            .map_or(entries.len(), |cursor| cursor.index);
        let next = if older {
            index.saturating_sub(1)
        } else {
            (index + 1).min(entries.len())
        };
        if index == next {
            return;
        }
        let value = if let Some(entry) = entries.get(next) {
            self.history
                .get_or_insert_with(|| HistoryCursor {
                    index,
                    draft: self.composer.read(cx).value(),
                })
                .index = next;
            SharedString::from(entry.clone())
        } else if let Some(cursor) = self.history.take() {
            cursor.draft
        } else {
            return;
        };
        self.completion = None;
        self.composer
            .update(cx, |input, cx| input.set_value(value, window, cx));
    }

    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let input = self.composer.read(cx);
        if !input.selected_range().is_empty() {
            self.completion = None;
            return false;
        }
        let caret = input.cursor();
        if self
            .completion
            .as_ref()
            .is_none_or(|state| state.range.end != caret)
        {
            self.completion = None;
            let Some(buffer) = self.resolve(cx).map(|buffer| buffer.read(cx)) else {
                return false;
            };
            let model = client(cx);
            let Some(network) = self.network(model.read(cx)) else {
                return false;
            };
            let value = input.value();
            let start = value[..caret]
                .char_indices()
                .rev()
                .find_map(|(index, ch)| {
                    (!ch.is_alphanumeric() && !"[]\\`^_~-{|}".contains(ch))
                        .then_some(index + ch.len_utf8())
                })
                .unwrap_or(0);
            if start == caret {
                return false;
            }
            let prefix = network.fold(&value[start..caret]);
            let mut matches: Vec<_> = buffer
                .members
                .iter()
                .filter(|(key, _)| key.starts_with(&prefix))
                .collect();
            if matches.is_empty() {
                return false;
            }
            matches.sort_unstable_by(|a, b| a.0.cmp(b.0));
            self.completion = Some(NickCompletion {
                range: start..caret,
                candidates: matches
                    .into_iter()
                    .map(|(_, member)| member.nick.clone())
                    .collect(),
                next: 0,
            });
        }
        let state = self.completion.as_mut().unwrap();
        let nick = &state.candidates[state.next];
        let replacement = if state.range.start == 0 {
            format!("{nick}: ").into()
        } else {
            nick.clone()
        };
        let range = state.range.clone();
        state.range.end = range.start + replacement.len();
        state.next = (state.next + 1) % state.candidates.len();
        self.history = None;
        self.completing = true;
        self.composer.update(cx, |input, cx| {
            input.set_selected_range(range, cx);
            input.replace(replacement, window, cx);
        });
        true
    }

    fn display_name(&self, cx: &App) -> SharedString {
        self.resolve(cx)
            .map(|buffer| buffer.read(cx).display_name.clone())
            .or_else(|| self.saved.as_ref().map(|(_, target)| target.clone().into()))
            .unwrap_or_else(|| "Welcome".into())
    }
}

impl EventEmitter<PanelEvent> for BufferPanel {}

impl Focusable for BufferPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.binding.is_some() {
            self.composer.read(cx).focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }
}

impl BasePanel for BufferPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.displayed = active;
        if active {
            self.activate(cx);
        }
    }

    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(Self::NAME);
        if let Some((name, target)) = &self.saved {
            let model = client(cx);
            let name = self
                .network(model.read(cx))
                .map_or(name.as_str(), |network| network.cfg.name.as_str());
            let target = self.resolve(cx).map_or(target.as_str(), |buffer| {
                buffer.read(cx).display_name.as_ref()
            });
            state.info = PanelInfo::Panel(serde_json::json!({"network": name, "target": target}));
        }
        state
    }
}

impl Panel for BufferPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        self.display_name(cx)
    }

    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(self.display_name(cx))
    }
}

impl Render for BufferPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let colors = cx.theme();
        let root = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .bg(colors.background)
            .text_color(colors.foreground);
        let Some((entity, _)) = &self.binding else {
            return root
                .items_center()
                .justify_center()
                .gap_3()
                .p_4()
                .when_some(self.saved.as_ref(), |root, (network, target)| {
                    root.child(format!("{target} on {network} is closed"))
                })
                .when(self.saved.is_none(), |root| {
                    root.child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child("Welcome to yap"),
                    )
                    .child("Add an IRC network to start chatting.")
                    .child(
                        Button::new("welcome-add-network")
                            .label("Add Network…")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(AddNetwork), cx)
                            }),
                    )
                });
        };
        let buffer = entity.read(cx);
        let model = client(cx);
        let casemap = self
            .network(model.read(cx))
            .map_or(CaseMapping::default(), |network| {
                network.session.isupport().casemapping
            });
        let timestamp =
            if StrftimeItems::new(&self.timestamp_format).any(|item| item == Item::Error) {
                DEFAULT_TIMESTAMP.into()
            } else {
                self.timestamp_format.clone()
            };
        let entity = entity.clone();
        let store = media::store(cx);
        let transcript = MessageScroller::new(
            "transcript",
            buffer.scroller.clone(),
            move |index, _, cx| {
                let buffer = entity.read(cx);
                transcript_row(index, buffer, &timestamp, casemap, store.read(cx), cx)
            },
        )
        .with_row_style(StyleRefinement::default().pb_0());
        let border = colors.border;
        let muted = colors.muted_foreground;
        root.child(
            div()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_sm()
                .text_color(muted)
                .whitespace_nowrap()
                .text_ellipsis()
                .flex_shrink_0()
                .child(
                    buffer
                        .topic
                        .clone()
                        .unwrap_or_else(|| buffer.display_name.clone()),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|panel, _, _, cx| panel.activate(cx)),
                )
                .child(transcript),
        )
        .when(buffer.parted, |root| {
            root.child(
                div()
                    .px_3()
                    .text_sm()
                    .text_color(muted)
                    .child("You left this channel."),
            )
        })
        .child(
            div()
                .key_context("YapComposer")
                .p_2()
                .border_t_1()
                .border_color(border)
                .flex_shrink_0()
                .on_action(cx.listener(|panel, _: &CompleteNick, window, cx| {
                    if !panel.complete(window, cx) {
                        cx.propagate();
                    }
                }))
                .on_action(cx.listener(|panel, _: &HistoryPrev, window, cx| {
                    panel.walk_history(true, window, cx)
                }))
                .on_action(cx.listener(|panel, _: &HistoryNext, window, cx| {
                    panel.walk_history(false, window, cx)
                }))
                .child(Input::new(&self.composer)),
        )
    }
}

fn transcript_row(
    index: usize,
    buffer: &Buffer,
    timestamp: &str,
    casemap: CaseMapping,
    store: &media::MediaStore,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let mut row = div()
        .id(("message", index))
        .flex()
        .flex_col()
        .py_0p5()
        .px_1()
        .min_w_0();
    let Some(line) = buffer.lines.get(index) else {
        return row;
    };
    let colors = cx.theme();
    let fg = match line.kind {
        kind if kind.is_status() => colors.muted_foreground,
        LineKind::Error => colors.danger,
        _ => colors.foreground,
    };
    let nick = line.nick.as_ref().map(|nick| {
        let label = match line.kind {
            LineKind::Action => format!("* {nick}"),
            LineKind::Notice => format!("-{nick}-"),
            _ => format!("<{nick}>"),
        };
        div()
            .flex_shrink_0()
            .text_color(theme::nick_color(nick, casemap))
            .child(label)
    });
    row = row
        .when(line.highlight, |row| {
            row.bg(theme::highlight_bg()).rounded_sm()
        })
        .child(
            div()
                .flex()
                .gap_2()
                .text_sm()
                .min_w_0()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(colors.muted_foreground)
                        .child(format!("[{}]", line.time.format(timestamp))),
                )
                .children(nick)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(fg)
                        .child(styled_body(line, fg, cx)),
                ),
        );
    if !line.media.is_empty() {
        let channel = (buffer.kind == BufferKind::Channel).then_some(&buffer.display_name);
        row = row.child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .pt_1()
                .pl_4()
                .min_w_0()
                .children(line.media.iter().enumerate().filter_map(|(index, &id)| {
                    let item = store.get(id)?;
                    Some(
                        div()
                            .id(("preview", index))
                            .w_full()
                            .max_w(px(360.))
                            .flex()
                            .flex_col()
                            .items_start()
                            .child(super::media::inline_preview(
                                id,
                                item,
                                buffer.id.0,
                                channel,
                                cx,
                            )),
                    )
                })),
        );
    }
    row
}

fn styled_body(line: &Line, fg: Hsla, cx: &App) -> AnyElement {
    if line.spans.is_empty() && line.links.is_empty() {
        return line.text.clone().into_any_element();
    }
    let colors = cx.theme();
    let mut spans = line.spans.as_slice();
    let mut links = line.links.as_slice();
    let mut at = 0;
    let highlights = std::iter::from_fn(|| {
        loop {
            if spans.first().is_some_and(|span| span.range.end == at) {
                spans = &spans[1..];
            }
            if links.first().is_some_and(|(range, _)| range.end == at) {
                links = &links[1..];
            }
            let span = spans.first();
            let link = links.first().map(|(range, _)| range);
            let boundary = |range: &Range<usize>| {
                if at < range.start {
                    range.start
                } else {
                    range.end
                }
            };
            let end = span
                .map(|span| boundary(&span.range))
                .into_iter()
                .chain(link.map(boundary))
                .min()?;
            let span = span.filter(|span| span.range.start <= at);
            let is_link = link.is_some_and(|range| range.start <= at);
            let range = at..end;
            at = end;
            if span.is_none() && !is_link {
                continue;
            }
            let mut style = HighlightStyle::default();
            if let Some(span) = span {
                style.color = span.fg.and_then(theme::irc_color);
                style.background_color = span.bg.and_then(theme::irc_color);
                if span.reverse {
                    (style.color, style.background_color) = (
                        style.background_color.or(Some(colors.background)),
                        style.color.or(Some(fg)),
                    );
                }
                style.font_weight = span.bold.then_some(FontWeight::BOLD);
                style.font_style = span.italic.then_some(FontStyle::Italic);
                style.strikethrough = span.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                });
            }
            if is_link {
                style.color = style.color.or(Some(colors.link));
            }
            if is_link || span.is_some_and(|span| span.underline) {
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                });
            }
            return Some((range, style));
        }
    });
    let text = StyledText::new(line.text.clone())
        .with_highlights(highlights)
        .with_font_family_overrides(
            line.spans
                .iter()
                .filter(|span| span.mono)
                .map(|span| (span.range.clone(), colors.mono_font_family.clone())),
        );
    if line.links.is_empty() {
        text.into_any_element()
    } else {
        let (ranges, urls): (Vec<_>, Vec<_>) = line
            .links
            .iter()
            .map(|(range, url)| (range.clone(), url.to_string()))
            .unzip();
        InteractiveText::new("body", text)
            .on_click(ranges, move |index, _, cx| cx.open_url(&urls[index]))
            .into_any_element()
    }
}
