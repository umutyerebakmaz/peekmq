//! Create, purge and delete: the dialogs around them and what happens after.
//!
//! Destructive actions always say what will happen and ask first.

use gpui_kit::component::{WindowExt as _, button::ButtonVariant, notification::Notification};
use gpui_kit::*;
use peekmq_core::{CoreError, QueueKey};

use super::new_queue::{NewQueueForm, QueueCreated};
use super::{DetailState, PeekMq};
use crate::{format, runtime};

#[derive(Clone, Copy)]
enum QueueAction {
    Purge,
    Delete,
}

impl PeekMq {
    pub(super) fn open_new_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        // Load the vhosts first so the form opens with a real list.
        cx.spawn_in(window, async move |this, cx| {
            let request = profile.clone();
            let vhosts = runtime()
                .spawn(async move { peekmq_core::list_vhosts(&request).await })
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let form = cx.new(|cx| NewQueueForm::new(profile, vhosts, window, cx));
                let subscription =
                    cx.subscribe_in(&form, window, |this, _, QueueCreated(key), window, cx| {
                        window.close_dialog(cx);
                        window.push_notification(
                            Notification::success(format!("Queue \"{}\" created.", key.name)),
                            cx,
                        );
                        this.select_queue(key.clone(), cx);
                        this.start_polling(cx);
                    });
                // Replaced by the next dialog; dropped with the view.
                this._form_events = Some(subscription);
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog.title("New queue").w(px(520.)).child(form.clone())
                });
            });
        })
        .detach();
    }

    pub(super) fn confirm_purge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(QueueAction::Purge, window, cx);
    }

    pub(super) fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(QueueAction::Delete, window, cx);
    }

    fn confirm(&mut self, action: QueueAction, window: &mut Window, cx: &mut Context<Self>) {
        let DetailState::Ready(detail) = &self.detail else {
            return;
        };
        let key = detail.key.clone();
        let ready = format::count(detail.ready);
        let unacked = detail.unacked;
        let consumers = detail.consumers.len();

        let (title, description, ok) = match action {
            QueueAction::Purge => (
                format!("Purge \"{}\"?", key.name),
                format!(
                    "{ready} ready messages will be removed permanently.{}",
                    if unacked > 0 {
                        format!(
                            " {} unacknowledged messages stay with their consumers.",
                            format::count(unacked)
                        )
                    } else {
                        String::new()
                    }
                ),
                "Purge messages",
            ),
            QueueAction::Delete => (
                format!("Delete \"{}\"?", key.name),
                format!(
                    "The queue, its bindings and all {} messages will be deleted permanently.{}",
                    format::count(detail.messages),
                    if consumers > 0 {
                        format!(" {consumers} consumers will be cancelled.")
                    } else {
                        String::new()
                    }
                ),
                "Delete queue",
            ),
        };

        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let key = key.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(ok)
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let key = key.clone();
                    let _ = view.update(cx, |this, cx| this.run(action, key, window, cx));
                    true
                })
        });
    }

    fn run(
        &mut self,
        action: QueueAction,
        key: QueueKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move {
                    match action {
                        QueueAction::Purge => peekmq_core::purge_queue(&profile, &request).await,
                        QueueAction::Delete => peekmq_core::delete_queue(&profile, &request).await,
                    }
                })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(format!("background task failed: {join}")))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                let note = match (&result, action) {
                    (Ok(()), QueueAction::Purge) => {
                        Notification::success(format!("Purged \"{}\".", key.name))
                    }
                    (Ok(()), QueueAction::Delete) => {
                        if this.selected.as_ref() == Some(&key) {
                            this.close_detail(cx);
                        }
                        Notification::success(format!("Deleted \"{}\".", key.name))
                    }
                    (Err(err), _) => Notification::error(err.to_string()),
                };
                window.push_notification(note, cx);
                this.start_polling(cx);
            });
        })
        .detach();
    }
}
