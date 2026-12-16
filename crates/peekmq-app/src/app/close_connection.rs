//! The "Close connection" dialog: says what closing does, takes an optional
//! reason for the client, then closes.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{ConnectionProfile, CoreError};
use rust_i18n::t;

use super::FormDone;
use super::form::field;
use crate::i18n::close_reason_text;
use crate::{error_text, runtime};

pub struct CloseConnectionForm {
    profile: ConnectionProfile,
    /// The broker's name for the connection.
    name: String,
    label: String,
    channels: u64,
    reason: Entity<InputState>,
    error: Option<String>,
    closing: bool,
    _close: Option<Task<()>>,
}

impl EventEmitter<FormDone> for CloseConnectionForm {}

impl CloseConnectionForm {
    pub fn new(
        profile: ConnectionProfile,
        name: String,
        label: String,
        channels: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reason =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("close.reason_placeholder")));
        reason.update(cx, |input, cx| input.focus(window, cx));
        Self {
            profile,
            name,
            label,
            channels,
            reason,
            error: None,
            closing: false,
            _close: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).value().trim().to_string();
        if let Err(err) = peekmq_core::validate_close_reason(&reason) {
            self.error = Some(close_reason_text(err));
            cx.notify();
            return;
        }
        self.closing = true;
        self.error = None;
        cx.notify();

        let profile = self.profile.clone();
        let name = self.name.clone();
        let label = self.label.clone();
        self._close = Some(cx.spawn(async move |this, cx| {
            let result = runtime()
                .spawn(async move { peekmq_core::close_connection(&profile, &name, &reason).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                this.closing = false;
                match result {
                    Ok(()) => cx.emit(FormDone::success(t!("close.done", name = label))),
                    Err(CoreError::CloseReason(err)) => this.error = Some(close_reason_text(err)),
                    Err(err) => this.error = Some(error_text(&err)),
                }
                cx.notify();
            });
        }));
    }
}

impl Render for CloseConnectionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(
                Alert::warning(
                    "close-warning",
                    t!("close.description", channels = self.channels).to_string(),
                )
                .title(t!("close.what_happens").to_string()),
            )
            .child(field(
                t!("close.reason"),
                Some(t!("close.reason_hint").into()),
                Input::new(&self.reason).aria_label(t!("close.reason")),
                cx,
            ))
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            )
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel")
                            .label(t!("common.cancel"))
                            .small()
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("close-connection")
                            .label(t!("close.submit"))
                            .small()
                            .danger()
                            .loading(self.closing)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
