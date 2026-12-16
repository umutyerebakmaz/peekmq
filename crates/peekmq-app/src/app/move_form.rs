//! The "Move messages" dialog. Moving is destructive for the source queue, so
//! the dialog says what will happen before the danger button does it.
//!
//! The broker does the move with a dynamic shovel, which needs the shovel
//! plugins; the dialog checks for them when it opens.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{ConnectionProfile, CoreError, QueueKey};
use rust_i18n::t;

use super::FormDone;
use super::form::field;
use crate::i18n::move_error_text;
use crate::{error_text, format, runtime};

pub struct MoveForm {
    profile: ConnectionProfile,
    source: QueueKey,
    messages: u64,
    /// `None` while checking for the shovel plugins.
    shovel: Option<bool>,
    destination: Entity<InputState>,
    error: Option<String>,
    moving: bool,
    _check: Task<()>,
    _move: Option<Task<()>>,
}

impl EventEmitter<FormDone> for MoveForm {}

impl MoveForm {
    pub fn new(
        profile: ConnectionProfile,
        source: QueueKey,
        messages: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let destination = cx
            .new(|cx| InputState::new(window, cx).placeholder(t!("move.destination_placeholder")));
        destination.update(cx, |input, cx| input.focus(window, cx));
        // Re-render as the user types: the description names the destination.
        cx.observe(&destination, |_, _, cx| cx.notify()).detach();

        let request = profile.clone();
        let check = cx.spawn(async move |this, cx| {
            let available = runtime()
                .spawn(async move { peekmq_core::shovel_available(&request).await })
                .await
                .ok()
                .and_then(Result::ok)
                // If the check itself fails, let the move try and report.
                .unwrap_or(true);
            let _ = this.update(cx, |this, cx| {
                this.shovel = Some(available);
                cx.notify();
            });
        });

        Self {
            profile,
            source,
            messages,
            shovel: None,
            destination,
            error: None,
            moving: false,
            _check: check,
            _move: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let destination = self.destination.read(cx).value().trim().to_string();
        if let Err(err) = peekmq_core::validate_move(&self.source, &destination) {
            self.error = Some(move_error_text(err));
            cx.notify();
            return;
        }
        self.moving = true;
        self.error = None;
        cx.notify();

        let profile = self.profile.clone();
        let source = self.source.clone();
        self._move = Some(cx.spawn(async move |this, cx| {
            let to = destination.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::move_messages(&profile, &source, &to).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                this.moving = false;
                match result {
                    Ok(()) => cx.emit(FormDone::success(t!(
                        "move.started",
                        destination = destination
                    ))),
                    Err(err) => this.error = Some(error_text(&err)),
                }
                cx.notify();
            });
        }));
    }
}

impl Render for MoveForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        if self.shovel == Some(false) {
            return v_flex()
                .gap_3()
                .child(
                    Alert::warning("no-shovel", t!("move.no_shovel").to_string())
                        .title(t!("move.no_shovel_title")),
                )
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(theme.secondary)
                        .font_family("monospace")
                        .text_sm()
                        .child(
                            "rabbitmq-plugins enable rabbitmq_shovel rabbitmq_shovel_management",
                        ),
                )
                .child(
                    h_flex().justify_end().child(
                        Button::new("close")
                            .label(t!("common.close"))
                            .small()
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                );
        }

        let destination = self.destination.read(cx).value().trim().to_string();
        let description = t!(
            "move.description",
            count = format::count(self.messages),
            source = self.source.name,
            destination = if destination.is_empty() {
                "…".to_string()
            } else {
                destination
            }
        );

        v_flex()
            .gap_3()
            .child(field(
                t!("move.destination"),
                Some(t!("move.destination_hint", vhost = self.source.vhost).into()),
                Input::new(&self.destination).aria_label(t!("move.destination")),
                cx,
            ))
            .child(
                Alert::warning("move-warning", description.to_string())
                    .title(t!("move.what_happens")),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(theme.danger).child(error)),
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
                        Button::new("move")
                            .label(t!("move.submit"))
                            .small()
                            .danger()
                            .loading(self.moving || self.shovel.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
