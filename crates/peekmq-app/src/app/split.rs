//! A list with a detail panel on its right, whose width the user drags.
//! Queues, exchanges, connections and channels share one width, and it is
//! remembered.

use std::time::Duration;

use gpui_kit::component::{h_flex, resizable::resize_handle};
use gpui_kit::*;

use super::PeekMq;

/// Narrower than this the panel's buttons and tabs no longer fit.
const PANEL_MIN: f32 = 360.;
/// What the list keeps, however wide the panel is dragged.
const LIST_MIN: f32 = 320.;
/// Space between the list and the panel; the handle sits in it.
pub(super) const GAP: f32 = 12.;
/// Padding around a page.
pub(super) const PAGE_PADDING: f32 = 12.;

/// The payload of a drag on the handle. Nothing follows the pointer.
struct PanelEdge;

impl Render for PanelEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// `width`, kept within what a page of `page` pixels has room for.
fn clamp_panel(width: f32, page: f32) -> f32 {
    width.min(page - GAP - LIST_MIN).max(PANEL_MIN)
}

impl PeekMq {
    /// The width between the page's paddings.
    pub(super) fn page_width(&self) -> f32 {
        self.viewport_width - 2. * PAGE_PADDING
    }

    pub(super) fn panel_width(&self) -> f32 {
        clamp_panel(self.store.settings.panel_width as f32, self.page_width())
    }

    pub(super) fn split(
        &self,
        list: impl IntoElement,
        panel: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = h_flex()
            .size_full()
            .child(div().flex_1().min_w_0().h_full().child(list));
        let Some(panel) = panel else {
            return row;
        };
        row.on_drag_move(
            cx.listener(|this, event: &DragMoveEvent<PanelEdge>, _, cx| {
                let width = event.bounds.right() - event.event.position.x - px(GAP / 2.);
                this.resize_panel(width.into(), cx);
            }),
        )
        .child(
            div().relative().flex_none().w(px(GAP)).h_full().child(
                div().absolute().left(px(GAP / 2.)).top_0().h_full().child(
                    resize_handle::<PanelEdge, PanelEdge>("panel-edge", Axis::Horizontal)
                        .on_drag(PanelEdge, |_, _, _, cx| cx.new(|_| PanelEdge)),
                ),
            ),
        )
        .child(
            div()
                .flex_none()
                .w(px(self.panel_width()))
                .h_full()
                .child(panel),
        )
    }

    fn resize_panel(&mut self, width: f32, cx: &mut Context<Self>) {
        let width = clamp_panel(width, self.page_width()).round() as u32;
        if width == self.store.settings.panel_width {
            return;
        }
        self.store.settings.panel_width = width;
        // Written once the edge has rested, not on every pixel of the drag.
        self._panel_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |this, _| this.save_store());
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_panel;

    #[test]
    fn the_panel_leaves_room_for_the_list() {
        assert_eq!(clamp_panel(440., 1216.), 440.);
        assert_eq!(clamp_panel(100., 1216.), 360.);
        assert_eq!(clamp_panel(2000., 1216.), 884.);
        assert_eq!(clamp_panel(500., 600.), 360., "the panel stays usable");
    }
}
