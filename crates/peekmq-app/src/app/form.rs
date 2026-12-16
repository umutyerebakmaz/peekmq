//! Pieces shared by the dialogs' forms.

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

/// A labelled form field with an optional short hint after the label.
pub fn field(
    label: impl Into<SharedString>,
    hint: Option<SharedString>,
    input: impl IntoElement,
    cx: &App,
) -> Div {
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(label.into())
                .children(hint.map(|h| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(h)
                })),
        )
        .child(input)
}
