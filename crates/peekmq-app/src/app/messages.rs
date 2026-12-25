//! Publishing, reading ("Get messages"), bindings and moving for the selected
//! queue: the dialogs that start them and the Messages tab that shows reads.
//!
//! "Get messages" consumes and requeues, so it is only run after the user
//! has read what that does and confirmed.

use gpui_kit::base::animation::ease_in_out_cubic;
use gpui_kit::base::motion::MotionReveal;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::Input,
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    AmqpOptions, BindingInfo, CoreError, MAX_GET, MAX_PEEK, PeekedMessage, QueueKey, StreamStart,
};
use rust_i18n::t;
use std::rc::Rc;
use std::time::Duration;

use super::binding_form::BindingForm;
use super::message_filter::Query;
use super::message_view::{MessageView, file_name, message_card, messages_json};
use super::move_form::MoveForm;
use super::publish_form::{PublishForm, PublishTarget};
use super::save_file::save_file;
use super::{DetailState, FormDone, MessagesState, PeekFrom, PeekMq};
use crate::i18n::message_error_text;
use crate::{error_text, runtime};

impl PeekMq {
    /// Opens `form` in a dialog; when it reports done, closes the dialog,
    /// shows the outcome and refreshes the data.
    pub(super) fn open_form<F: Render + EventEmitter<FormDone>>(
        &mut self,
        title: String,
        width: f32,
        form: Entity<F>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription =
            cx.subscribe_in(&form, window, |this, _, done: &FormDone, window, cx| {
                window.close_dialog(cx);
                let note = if done.warning {
                    Notification::warning(done.message.clone())
                } else {
                    Notification::success(done.message.clone())
                };
                window.push_notification(note, cx);
                this.start_polling(cx);
            });
        // Replaced by the next dialog; dropped with the view.
        self._form_events = Some(subscription);
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title.clone()).w(px(width)).child(form.clone())
        });
    }

    pub(super) fn open_publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        let form =
            cx.new(|cx| PublishForm::new(profile, PublishTarget::Queue(key.clone()), window, cx));
        let title = t!("publish.title", name = key.name).to_string();
        self.open_form(title, 560., form, window, cx);
    }

    pub(super) fn open_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), DetailState::Ready(detail)) = (self.profile.clone(), &self.detail)
        else {
            return;
        };
        let key = detail.key.clone();
        let messages = detail.messages;
        let title = t!("move.title", name = key.name).to_string();
        let form = cx.new(|cx| MoveForm::new(profile, key, messages, window, cx));
        self.open_form(title, 500., form, window, cx);
    }

    pub(super) fn open_add_binding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        // Load the exchanges first so the form opens with a real list.
        cx.spawn_in(window, async move |this, cx| {
            let request = profile.clone();
            let vhost = key.vhost.clone();
            let exchanges = runtime()
                .spawn(async move { peekmq_core::list_exchanges(&request, &vhost).await })
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let title = t!("binding_form.title", name = key.name).to_string();
                let form = cx.new(|cx| BindingForm::new(profile, key, exchanges, window, cx));
                this.open_form(title, 520., form, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn confirm_remove_binding(
        &mut self,
        binding: BindingInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        let routing_key = if binding.routing_key.is_empty() {
            t!("binding.empty_key").to_string()
        } else {
            binding.routing_key.clone()
        };
        let title = t!("unbind.title").to_string();
        let description = t!(
            "unbind.description",
            exchange = binding.source,
            queue = key.name,
            key = routing_key
        )
        .to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let binding = binding.clone();
            let key = key.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("unbind.ok"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (binding, key) = (binding.clone(), key.clone());
                    let _ =
                        view.update(cx, |this, cx| this.remove_binding(key, binding, window, cx));
                    true
                })
        });
    }

    fn remove_binding(
        &mut self,
        key: QueueKey,
        binding: BindingInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let exchange = binding.source.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::remove_binding(&profile, &key, &binding).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                let note = match result {
                    Ok(()) => Notification::success(t!("unbind.done", exchange = exchange)),
                    Err(err) => Notification::error(error_text(&err)),
                };
                window.push_notification(note, cx);
                this.start_polling(cx);
            });
        })
        .detach();
    }

    /// "Get messages" changes the queue, so say how before doing it.
    pub(super) fn confirm_get_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        let count = self
            .get_count
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        if !(1..=MAX_GET).contains(&count) {
            self.messages = MessagesState::Failed(message_error_text(
                &peekmq_core::MessageInputError::InvalidCount,
            ));
            cx.notify();
            return;
        }
        let title = t!("get.confirm_title", name = key.name).to_string();
        let description = t!("get.confirm_description", count = count).to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let key = key.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("get.confirm_ok"))
                .ok_variant(ButtonVariant::Warning)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let key = key.clone();
                    let _ = view.update(cx, |this, cx| this.get_messages(key, count, cx));
                    true
                })
        });
    }

    fn get_messages(&mut self, key: QueueKey, count: u32, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        self.messages = MessagesState::Loading;
        cx.notify();
        self._messages_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::get_messages(&profile, &request, count).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key) {
                    return;
                }
                this.messages = match result {
                    Ok(messages) => MessagesState::Ready(
                        messages
                            .iter()
                            .map(|m| MessageView::from_read(m).into())
                            .collect(),
                    ),
                    Err(err) => MessagesState::Failed(error_text(&err)),
                };
                this.start_polling(cx);
            });
        }));
    }

    fn selected_is_stream(&self) -> bool {
        matches!(&self.detail, DetailState::Ready(d) if d.kind == "stream")
    }

    /// Reads a stream from the chosen offset. Streams keep their messages,
    /// so this changes nothing and needs no confirmation.
    fn peek_messages(&mut self, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        let count = self
            .get_count
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .unwrap_or(0);
        if !(1..=MAX_PEEK).contains(&count) {
            self.messages = MessagesState::Failed(t!("get.error.count", max = MAX_PEEK).into());
            cx.notify();
            return;
        }
        let start = match self.peek_from {
            PeekFrom::First => StreamStart::First,
            PeekFrom::Last => StreamStart::Last,
            PeekFrom::Offset => match self.peek_offset.read(cx).value().trim().parse::<u64>() {
                Ok(offset) => StreamStart::Offset(offset),
                Err(_) => {
                    self.messages = MessagesState::Failed(t!("peek.error.offset").into());
                    cx.notify();
                    return;
                }
            },
        };
        self.messages = MessagesState::Loading;
        cx.notify();
        self._messages_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move {
                    peekmq_core::peek_stream(
                        &profile,
                        &request,
                        start,
                        count,
                        AmqpOptions::default(),
                    )
                    .await
                })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key) {
                    return;
                }
                this.messages = match result {
                    Ok(messages) => MessagesState::Ready(
                        messages
                            .into_iter()
                            .map(|m| MessageView::from_peek(m).into())
                            .collect(),
                    ),
                    Err(err) => MessagesState::Failed(error_text(&err)),
                };
                cx.notify();
            });
        }));
    }

    /// Starts watching live. Showing messages sent straight to the queue
    /// turns on the virtual host's tracing, so that is confirmed first.
    fn confirm_start_tap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        if !self.tap_direct {
            self.start_tap(false, cx);
            return;
        }
        let title = t!("tap.direct_confirm_title", vhost = key.vhost).to_string();
        let description = t!("tap.direct_confirm_description").to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("tap.direct_confirm_ok"))
                .ok_variant(ButtonVariant::Warning)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.start_tap(true, cx));
                    true
                })
        });
    }

    /// Starts copying new messages routed to the selected queue into a
    /// temporary queue of our own. The selected queue is not touched.
    fn start_tap(&mut self, direct: bool, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        self.messages = MessagesState::Loading;
        cx.notify();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<TapEvent>(256);
        let request = key.clone();
        let io = runtime().spawn(async move {
            let mut tap =
                match peekmq_core::start_tap(&profile, &request, AmqpOptions::default(), direct)
                    .await
                {
                    Ok(tap) => tap,
                    Err(err) => {
                        let _ = tx.send(TapEvent::Failed(err)).await;
                        return;
                    }
                };
            if tx
                .send(TapEvent::Started(tap.bindings.len(), tap.direct))
                .await
                .is_err()
            {
                tap.stop().await;
                return;
            }
            loop {
                tokio::select! {
                    // The view dropped the receiver: stop and delete the tap queue.
                    _ = tx.closed() => break,
                    next = tap.next() => match next {
                        Some(Ok(message)) => {
                            if tx.send(TapEvent::Message(Box::new(message))).await.is_err() {
                                break;
                            }
                        }
                        Some(Err(err)) => {
                            let _ = tx.send(TapEvent::Failed(err)).await;
                            break;
                        }
                        None => break,
                    },
                }
            }
            tap.stop().await;
        });
        self._messages_load = Some(cx.spawn(async move |this, cx| {
            // Aborting is a backstop; dropping `rx` already ends the loop.
            let _io = AbortOnDrop(io);
            while let Some(event) = rx.recv().await {
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.selected.as_ref() != Some(&key) {
                            return false;
                        }
                        let go = this.on_tap_event(event);
                        cx.notify();
                        go
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    /// Applies one tap event; `false` once the tap has ended.
    fn on_tap_event(&mut self, event: TapEvent) -> bool {
        match event {
            TapEvent::Started(bindings, direct) => {
                self.messages = MessagesState::Live {
                    messages: Vec::new(),
                    received: 0,
                    bindings,
                    direct,
                };
                true
            }
            TapEvent::Message(message) => {
                if let MessagesState::Live {
                    messages, received, ..
                } = &mut self.messages
                {
                    messages.insert(0, MessageView::from_peek(*message).into());
                    messages.truncate(TAP_KEEP);
                    *received += 1;
                }
                // The newest message opens at the top of the list. Bring it
                // into view unless the user has scrolled well down to read
                // older ones.
                let offset = self.detail_scroll.offset();
                if -offset.y < px(KEEP_TOP) {
                    self.detail_scroll.set_offset(point(offset.x, px(0.)));
                }
                true
            }
            TapEvent::Failed(err) => {
                self.messages = MessagesState::Failed(error_text(&err));
                false
            }
        }
    }

    /// Stops the tap and keeps what it showed.
    fn stop_tap(&mut self, cx: &mut Context<Self>) {
        self._messages_load = None;
        if let MessagesState::Live { messages, .. } = &mut self.messages {
            let kept = std::mem::take(messages);
            self.messages = MessagesState::Ready(kept);
        }
        cx.notify();
    }

    /// Saves the messages on screen, those a search found, as one JSON array.
    fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (MessagesState::Ready(messages) | MessagesState::Live { messages, .. }) =
            &self.messages
        else {
            return;
        };
        let query = self.message_filter.read(cx).query();
        let found = messages.iter().filter(|m| query.matches(m));
        let text = messages_json(found.map(|m| m.export().to_json()).collect());
        let name = self.selected.as_ref().map_or("messages", |key| &key.name);
        save_file(
            &file_name(name, "messages", "json"),
            text.into_bytes(),
            window,
            cx,
        );
    }

    pub(super) fn render_messages_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let loading = matches!(self.messages, MessagesState::Loading);
        let stream = self.selected_is_stream();
        let publish = Button::new("publish-message")
            .label(t!("publish.open"))
            .small()
            .primary()
            .on_click(cx.listener(|this, _, window, cx| this.open_publish(window, cx)));
        let count = div().w(px(56.)).child(
            Input::new(&self.get_count)
                .small()
                .aria_label(t!("get.count")),
        );

        let (controls, notice): (AnyElement, _) = if stream {
            let from = |id: &'static str, label: String, choice: PeekFrom| {
                let button = Button::new(id).label(label).small();
                let button = if self.peek_from == choice {
                    button.primary()
                } else {
                    button.ghost()
                };
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.peek_from = choice;
                    cx.notify();
                }))
            };
            let start = h_flex()
                .gap_1()
                .items_center()
                .child(from(
                    "peek-first",
                    t!("peek.from_first").into(),
                    PeekFrom::First,
                ))
                .child(from(
                    "peek-last",
                    t!("peek.from_last").into(),
                    PeekFrom::Last,
                ))
                .child(from(
                    "peek-offset",
                    t!("peek.from_offset").into(),
                    PeekFrom::Offset,
                ))
                .when(self.peek_from == PeekFrom::Offset, |this| {
                    this.child(
                        div().w(px(96.)).child(
                            Input::new(&self.peek_offset)
                                .small()
                                .aria_label(t!("peek.offset")),
                        ),
                    )
                });
            let controls = v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(publish)
                        .child(div().flex_1())
                        .child(count)
                        .child(
                            Button::new("peek-messages")
                                .label(t!("peek.open"))
                                .small()
                                .primary()
                                .loading(loading)
                                .on_click(cx.listener(|this, _, _, cx| this.peek_messages(cx))),
                        ),
                )
                .child(start);
            // One line once there is something to read, to leave room for it.
            let notice = match &self.messages {
                MessagesState::Ready(messages) if !messages.is_empty() => {
                    Alert::info("peek-info", t!("peek.info_title").to_string()).small()
                }
                _ => Alert::info("peek-info", t!("peek.info").to_string())
                    .title(t!("peek.info_title"))
                    .small(),
            };
            (controls.into_any_element(), notice)
        } else {
            let live = matches!(self.messages, MessagesState::Live { .. });
            let tap_button = if live {
                Button::new("tap-stop")
                    .label(t!("tap.stop"))
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.stop_tap(cx)))
            } else {
                Button::new("tap-start")
                    .label(t!("tap.start"))
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_start_tap(window, cx)))
            };
            let direct = Checkbox::new("tap-direct")
                .label(t!("tap.direct").to_string())
                .checked(self.tap_direct)
                .disabled(live)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.tap_direct = *checked;
                    cx.notify();
                }));
            let controls = v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(publish)
                        .child(div().flex_1())
                        .child(tap_button),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(direct)
                        .child(div().flex_1())
                        .child(count)
                        .child(
                            Button::new("get-messages")
                                .label(t!("get.open"))
                                .small()
                                .warning()
                                .loading(loading)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_get_messages(window, cx)
                                })),
                        ),
                );
            let notice = if let MessagesState::Live {
                bindings,
                direct,
                received,
                ..
            } = &self.messages
            {
                let title = t!("tap.info_title", bindings = bindings).to_string();
                if *received == 0 {
                    let info = if *direct {
                        t!("tap.info_direct")
                    } else {
                        t!("tap.info")
                    };
                    Alert::info("tap-info", info.to_string())
                        .title(title)
                        .small()
                } else {
                    // Once messages arrive, one line, so the newest stays in
                    // view right under the controls.
                    Alert::info("tap-info", title).small()
                }
            } else {
                Alert::warning("get-warning", t!("get.warning").to_string())
                    .title(t!("get.warning_title"))
                    .small()
            };
            (controls.into_any_element(), notice)
        };

        let query = self.message_filter.read(cx).query();
        let (shown, found) = match &self.messages {
            MessagesState::Ready(messages) | MessagesState::Live { messages, .. } => (
                messages.len(),
                messages.iter().filter(|m| query.matches(m)).count(),
            ),
            _ => (0, 0),
        };

        let body: AnyElement = match &self.messages {
            MessagesState::Idle => muted(&t!("get.idle"), cx),
            MessagesState::Loading => muted(&t!("detail.loading"), cx),
            MessagesState::Failed(err) => div()
                .text_sm()
                .text_color(theme.danger)
                .child(err.clone())
                .into_any_element(),
            MessagesState::Ready(messages) if messages.is_empty() => {
                if stream {
                    muted(&t!("peek.empty"), cx)
                } else {
                    muted(&t!("get.empty"), cx)
                }
            }
            MessagesState::Live { messages, .. } if messages.is_empty() => {
                muted(&t!("tap.waiting"), cx)
            }
            _ if shown > 0 && found == 0 => muted(&t!("filter.none"), cx),
            MessagesState::Live {
                messages, received, ..
            } => {
                let highlight = theme.success;
                v_flex()
                    .children(found_in(messages, query).map(|(pos, m)| {
                        let seq = received - 1 - pos;
                        arriving(message_card(seq, m, query, cx), seq, highlight)
                    }))
                    .into_any_element()
            }
            MessagesState::Ready(messages) => v_flex()
                .gap_2()
                .children(found_in(messages, query).map(|(ix, m)| message_card(ix, m, query, cx)))
                .into_any_element(),
        };

        let (summary, save_label) = if query.is_empty() {
            (t!("view.shown", count = shown), t!("view.save_all"))
        } else {
            (
                t!("filter.found", count = found, total = shown),
                t!("filter.save"),
            )
        };
        let save_all = (shown > 0).then(|| {
            h_flex()
                .items_center()
                .justify_between()
                .child(muted(&summary, cx))
                .child(
                    Button::new("save-all")
                        .label(save_label)
                        .xsmall()
                        .outline()
                        .disabled(found == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.save_all(window, cx))),
                )
        });

        v_flex()
            .gap_3()
            .child(controls)
            .child(notice)
            .children((shown > 0).then(|| self.message_filter.clone()))
            .children(save_all)
            .child(body)
            .into_any_element()
    }
}

/// The messages a search found, with their place among all of them.
fn found_in<'a>(
    messages: &'a [Rc<MessageView>],
    query: &'a Query,
) -> impl Iterator<Item = (usize, &'a Rc<MessageView>)> {
    messages
        .iter()
        .enumerate()
        .filter(|(_, m)| query.matches(m))
}

fn muted(text: &str, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

/// The live view keeps this many copies; older ones scroll away.
const TAP_KEEP: usize = 500;

enum TapEvent {
    /// Bindings copied, and whether direct messages are copied too.
    Started(usize, bool),
    Message(Box<PeekedMessage>),
    Failed(CoreError),
}

/// Aborts a tokio task when the GPUI task holding it is dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Scrolled less than this far down, a new live message scrolls the panel
/// back to the top so it is seen.
const KEEP_TOP: f32 = 240.;

/// How long a newly arrived message takes to open, then to lose its tint.
const ARRIVE: Duration = Duration::from_millis(1600);
/// The share of [`ARRIVE`] spent opening downwards.
const ARRIVE_OPEN: f32 = 0.3;

/// A live message that opens downwards from zero height (ease in and out),
/// tinted at first so the eye finds it. The animation is keyed by the
/// message's sequence number, so it plays once per message and not again
/// when newer ones push it down.
fn arriving(card: impl IntoElement, seq: usize, tint: Hsla) -> impl IntoElement {
    Arriving {
        seq,
        delta: 0.,
        tint,
        card: card.into_any_element(),
    }
    .with_animation(
        ("tap-arrive", seq),
        Animation::new(ARRIVE),
        |mut this, delta| {
            this.delta = delta;
            this
        },
    )
}

#[derive(IntoElement)]
struct Arriving {
    seq: usize,
    /// Linear progress of the whole animation, 0 to 1.
    delta: f32,
    tint: Hsla,
    card: AnyElement,
}

impl RenderOnce for Arriving {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let open = ease_in_out_cubic((self.delta / ARRIVE_OPEN).min(1.));
        let fade = ((self.delta - ARRIVE_OPEN) / (1. - ARRIVE_OPEN)).clamp(0., 1.);
        // The gap below the card is part of what opens, so nothing jumps.
        let content = div().pb_2().child(
            div()
                .rounded_md()
                .opacity(open)
                .bg(self.tint.opacity(0.18 * (1. - fade)))
                .child(self.card),
        );
        MotionReveal::new(("tap-open", self.seq), open, content.into_any_element())
    }
}
