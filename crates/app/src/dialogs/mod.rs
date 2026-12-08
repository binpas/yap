//! Dialogs: a small form prompt (passwords, TOTP, logins, confirmations), networks and settings.

pub mod network;
pub mod settings;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div, px,
};

pub struct Field {
    pub label: SharedString,
    pub value: String,
    pub masked: bool,
}

impl Field {
    pub fn text(label: impl Into<SharedString>, value: impl Into<String>) -> Field {
        Field {
            label: label.into(),
            value: value.into(),
            masked: false,
        }
    }

    pub fn secret(label: impl Into<SharedString>) -> Field {
        Field {
            label: label.into(),
            value: String::new(),
            masked: true,
        }
    }
}

pub struct Prompt {
    pub title: SharedString,
    pub message: Option<SharedString>,
    pub fields: Vec<Field>,
    /// A checkbox and its initial state.
    pub check: Option<(SharedString, bool)>,
    pub ok: SharedString,
    pub danger: bool,
}

type OnOk = Box<dyn FnOnce(Vec<String>, bool, &mut Window, &mut App)>;

pub struct PromptForm {
    message: Option<SharedString>,
    inputs: Vec<(SharedString, Entity<InputState>)>,
    check: Option<(SharedString, bool)>,
    ok: SharedString,
    danger: bool,
    on_ok: Option<OnOk>,
    _subscriptions: Vec<Subscription>,
}

impl PromptForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on_ok) = self.on_ok.take() else {
            return;
        };
        let values = self
            .inputs
            .iter()
            .map(|(_, input)| input.read(cx).value().to_string())
            .collect();
        let checked = self.check.as_ref().is_some_and(|(_, on)| *on);
        window.close_dialog(cx);
        on_ok(values, checked, window, cx);
    }
}

impl Render for PromptForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .children(
                self.message
                    .clone()
                    .map(|m| div().text_sm().text_color(muted).child(m)),
            )
            .children(self.inputs.iter().map(|(label, input)| {
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(label.clone()))
                    .child(Input::new(input))
            }))
            .children(self.check.clone().map(|(label, on)| {
                Checkbox::new("prompt-check")
                    .label(label)
                    .checked(on)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        if let Some((_, on)) = &mut this.check {
                            *on = *checked;
                        }
                        cx.notify();
                    }))
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("prompt-cancel")
                            .label("Cancel")
                            .small()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child({
                        let ok = Button::new("prompt-ok").label(self.ok.clone()).small();
                        let ok = if self.danger {
                            ok.danger()
                        } else {
                            ok.primary()
                        };
                        ok.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    }),
            )
    }
}

/// Opens a form; `on_ok` gets the field values (in order) and the checkbox state.
pub fn prompt(
    prompt: Prompt,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl FnOnce(Vec<String>, bool, &mut Window, &mut App) + 'static,
) {
    let form = cx.new(|cx| {
        let inputs: Vec<_> = prompt
            .fields
            .into_iter()
            .map(|field| {
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx).masked(field.masked);
                    state.set_value(field.value, window, cx);
                    state
                });
                (field.label, input)
            })
            .collect();
        let subscriptions = inputs
            .iter()
            .map(|(_, input)| {
                cx.subscribe_in(
                    input,
                    window,
                    |this: &mut PromptForm, _, event: &InputEvent, window, cx| {
                        if let InputEvent::PressEnter { .. } = event {
                            this.submit(window, cx);
                        }
                    },
                )
            })
            .collect();
        PromptForm {
            message: prompt.message,
            inputs,
            check: prompt.check,
            ok: prompt.ok,
            danger: prompt.danger,
            on_ok: Some(Box::new(on_ok)),
            _subscriptions: subscriptions,
        }
    });
    let first = form.read(cx).inputs.first().map(|(_, input)| input.clone());
    let title = prompt.title;
    let dialog_form = form.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .width(px(420.))
            .child(dialog_form.clone())
    });
    if let Some(first) = first {
        window.defer(cx, move |window, cx| {
            first.update(cx, |input, cx| input.focus(window, cx))
        });
    }
}

/// A one-button information dialog.
pub fn info(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, body) = (title.into(), body.into());
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .width(px(420.))
            .child(body.clone())
    });
}

/// Segmented choice buttons.
pub fn choice<T: Copy + PartialEq + 'static, V: 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    cx: &mut Context<V>,
    set: impl Fn(&mut V, T, &mut Context<V>) + Clone + 'static,
) -> gpui_kit::Div {
    use gpui_kit::component::Selectable as _;
    h_flex()
        .flex_wrap()
        .gap_1()
        .children(options.iter().enumerate().map(|(ix, (value, label))| {
            let (value, set) = (*value, set.clone());
            Button::new((id, ix))
                .label(*label)
                .xsmall()
                .selected(value == current)
                .on_click(cx.listener(move |this, _, _, cx| {
                    set(this, value, cx);
                    cx.notify();
                }))
        }))
}
