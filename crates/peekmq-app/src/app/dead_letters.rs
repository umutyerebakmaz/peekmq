//! The Dead letters page: queues that collect dead letters, why each message
//! ended up there, and sending messages back, as they are or edited.
//!
//! Classic and quorum queues can only be read by taking messages off them,
//! so opening one asks first and then *holds* the messages: they stay on the
//! broker, unacknowledged, until they are sent or released.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    notification::Notification,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    AmqpOptions, ConnectionProfile, CoreError, DeadLetterQueue, Death, DeathReason, HeldMessage,
    Hold, MAX_HOLD, QueueKey, Resend,
};
use rust_i18n::t;
use tokio::sync::Mutex;

use super::detail_panel::message;
use super::message_filter::{MessageFilter, Query};
use super::message_view::{MessageView, message_card};
use super::overview::uptime;
use super::resend_form::{ResendForm, Sent};
use crate::{error_text, format, runtime};

/// A hold that the page and a running send share.
pub(super) type SharedHold = Arc<Mutex<Option<Hold>>>;

/// Releases the hold when dropped, after a send that is still running.
struct HoldGuard(SharedHold);

impl HoldGuard {
    fn new(hold: Hold) -> Self {
        Self(Arc::new(Mutex::new(Some(hold))))
    }

    /// `false` once the broker took the messages back. A hold that is busy
    /// sending counts as alive; the send itself reports a loss.
    fn is_alive(&self) -> bool {
        self.0
            .try_lock()
            .map_or(true, |hold| hold.as_ref().is_some_and(Hold::is_alive))
    }
}

impl Drop for HoldGuard {
    fn drop(&mut self) {
        let hold = self.0.clone();
        runtime().spawn(async move {
            let hold = hold.lock().await.take();
            if let Some(hold) = hold {
                hold.release().await;
            }
        });
    }
}

struct Held {
    id: u64,
    deaths: Vec<Death>,
    view: Rc<MessageView>,
}

impl Held {
    fn new(held: HeldMessage) -> Self {
        let mut view = MessageView::from_peek(held.message);
        view.redelivered = held.redelivered;
        Self {
            id: held.id,
            deaths: held.deaths,
            view: view.into(),
        }
    }

    /// Back to the queue it came from, unchanged.
    fn way_back(&self) -> Option<Resend> {
        Some(Resend {
            exchange: String::new(),
            routing_key: self.deaths.first()?.queue.clone(),
            body: None,
        })
    }
}

enum HoldState {
    Idle,
    Loading,
    Held {
        guard: HoldGuard,
        messages: Vec<Held>,
    },
    Failed(String),
}

pub struct DeadLettersPage {
    profile: Option<ConnectionProfile>,
    queues: Option<Vec<DeadLetterQueue>>,
    error: Option<String>,
    selected: Option<QueueKey>,
    count: Entity<InputState>,
    hold: HoldState,
    picked: BTreeSet<u64>,
    /// Searches the held messages.
    filter: Entity<MessageFilter>,
    sending: bool,
    _load: Option<Task<()>>,
    /// Takes the messages, then watches whether the broker wants them back.
    _hold: Option<Task<()>>,
    _form_events: Option<Subscription>,
}

impl DeadLettersPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let count = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("20")
                .validate(|text, _| text.chars().all(|c| c.is_ascii_digit()))
        });
        let filter = cx.new(|cx| MessageFilter::new(window, cx));
        cx.observe(&filter, |this, _, cx| this.unpick_hidden(cx))
            .detach();
        Self {
            profile: None,
            queues: None,
            error: None,
            selected: None,
            count,
            hold: HoldState::Idle,
            picked: BTreeSet::new(),
            filter,
            sending: false,
            _load: None,
            _hold: None,
            _form_events: None,
        }
    }

    pub fn set_profile(&mut self, profile: Option<ConnectionProfile>, cx: &mut Context<Self>) {
        self.profile = profile;
        self.queues = None;
        self.error = None;
        self.selected = None;
        self._load = None;
        self.release(cx);
    }

    /// Puts the field hints into the language chosen now.
    pub fn relabel(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.relabel(window, cx));
    }

    /// Messages held right now, for the status bar.
    pub fn held(&self) -> usize {
        match &self.hold {
            HoldState::Held { messages, .. } => messages.len(),
            _ => 0,
        }
    }

    /// (Re)reads which queues collect dead letters.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = runtime()
                .spawn(async move { peekmq_core::load_dead_letter_queues(&profile).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(queues) => {
                        this.queues = Some(queues);
                        this.error = None;
                    }
                    Err(err) => this.error = Some(error_text(&err)),
                }
                cx.notify();
            });
        }));
    }

    fn select(&mut self, key: QueueKey, cx: &mut Context<Self>) {
        if self.selected.as_ref() != Some(&key) {
            self.selected = Some(key);
            self.release(cx);
        }
    }

    /// Puts held messages back. Dropping the guard does the work.
    fn release(&mut self, cx: &mut Context<Self>) {
        self.hold = HoldState::Idle;
        self._hold = None;
        self.picked.clear();
        cx.notify();
    }

    fn confirm_hold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        let count = self.count.read(cx).value().trim().parse().unwrap_or(0);
        if !(1..=MAX_HOLD).contains(&count) {
            self.hold = HoldState::Failed(t!("get.error.count", max = MAX_HOLD).into());
            cx.notify();
            return;
        }
        let title = t!("dead.confirm_title", name = key.name).to_string();
        let description = t!("dead.confirm_description", count = count).to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, key) = (view.clone(), key.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("dead.confirm_ok"))
                .ok_variant(ButtonVariant::Warning)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let key = key.clone();
                    let _ = view.update(cx, |this, cx| this.take(key, count, cx));
                    true
                })
        });
    }

    fn take(&mut self, key: QueueKey, count: usize, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        if self.selected.as_ref() != Some(&key) {
            return;
        }
        self.release(cx);
        self.hold = HoldState::Loading;
        self._hold = Some(cx.spawn(async move |this, cx| {
            let result = runtime()
                .spawn(async move {
                    // Guarded inside the task: if nobody waits for the
                    // result any more, the messages still go back at once.
                    peekmq_core::hold_messages(&profile, &key, count, AmqpOptions::default())
                        .await
                        .map(|(hold, messages)| (HoldGuard::new(hold), messages))
                })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                this.hold = match result {
                    Ok((guard, messages)) => HoldState::Held {
                        guard,
                        messages: messages.into_iter().map(Held::new).collect(),
                    },
                    Err(err) => HoldState::Failed(error_text(&err)),
                };
                cx.notify();
            });
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let watching = this.update(cx, |this, cx| {
                    let HoldState::Held { guard, .. } = &this.hold else {
                        return false;
                    };
                    let alive = guard.is_alive();
                    if !alive {
                        this.hold = HoldState::Failed(error_text(&CoreError::HoldLost));
                        this.picked.clear();
                        cx.notify();
                    }
                    alive
                });
                if !watching.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    fn pick_all(&mut self, all: bool, cx: &mut Context<Self>) {
        self.picked.clear();
        if all && let HoldState::Held { messages, .. } = &self.hold {
            self.picked = messages.iter().map(|m| m.id).collect();
        }
        self.unpick_hidden(cx);
    }

    /// Only messages in sight can be picked: a send never includes one that
    /// the search hides.
    fn unpick_hidden(&mut self, cx: &mut Context<Self>) {
        if let HoldState::Held { messages, .. } = &self.hold {
            let query = self.filter.read(cx).query();
            for m in messages.iter().filter(|m| !query.matches(&m.view)) {
                self.picked.remove(&m.id);
            }
        }
        cx.notify();
    }

    fn confirm_resend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let HoldState::Held { messages, .. } = &self.hold else {
            return;
        };
        let picked = messages.iter().filter(|m| self.picked.contains(&m.id));
        let mut sends = Vec::new();
        let mut per_queue: BTreeMap<String, usize> = BTreeMap::new();
        let mut unknown = 0;
        for m in picked {
            match m.way_back() {
                Some(target) => {
                    *per_queue.entry(target.routing_key.clone()).or_default() += 1;
                    sends.push((m.id, target));
                }
                None => unknown += 1,
            }
        }
        let mut lines = vec![t!("dead.resend_description").to_string()];
        lines.extend(per_queue.iter().map(|(queue, n)| format!("{queue}: {n}")));
        if unknown > 0 {
            lines.push(t!("dead.resend_unknown", count = unknown).to_string());
        }
        if sends.is_empty() {
            window.push_notification(Notification::warning(lines.pop().unwrap_or_default()), cx);
            return;
        }
        let description = lines.join("\n");
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, sends) = (view.clone(), sends.clone());
            alert
                .title(t!("dead.resend_title").to_string())
                .description(description.clone())
                .ok_text(t!("dead.resend_ok"))
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let sends = sends.clone();
                    let _ = view.update(cx, |this, cx| this.resend(sends, window, cx));
                    true
                })
        });
    }

    fn resend(&mut self, sends: Vec<(u64, Resend)>, window: &mut Window, cx: &mut Context<Self>) {
        let HoldState::Held { guard, .. } = &self.hold else {
            return;
        };
        let hold = guard.0.clone();
        let total = sends.len();
        self.sending = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            // Detached on purpose: a send that has begun runs to its end.
            let (gone, problem) = runtime()
                .spawn(async move { send_all(&hold, sends).await })
                .await
                .unwrap_or_else(|join| {
                    let err = CoreError::Http(t!("error.task", reason = join).into());
                    (Vec::new(), Some(err))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                let sent = gone.len();
                let note = match problem {
                    None => Notification::success(t!("dead.sent", count = sent)),
                    Some(err) => Notification::warning(t!(
                        "dead.sent_partly",
                        count = sent,
                        total = total,
                        reason = error_text(&err)
                    )),
                };
                window.push_notification(note, cx);
                this.forget(&gone, cx);
            });
        })
        .detach();
    }

    /// Takes sent messages off the page; without any left the hold ends.
    fn forget(&mut self, gone: &[u64], cx: &mut Context<Self>) {
        if let HoldState::Held { messages, .. } = &mut self.hold {
            messages.retain(|m| !gone.contains(&m.id));
            self.picked.retain(|id| !gone.contains(id));
            if messages.is_empty() {
                self.release(cx);
            }
        }
        self.load(cx);
        cx.notify();
    }

    fn open_edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let HoldState::Held { guard, messages } = &self.hold else {
            return;
        };
        let Some(held) = messages.iter().find(|m| m.id == id) else {
            return;
        };
        let (hold, death, raw) = (
            guard.0.clone(),
            held.deaths.first().cloned(),
            held.view.raw.clone(),
        );
        let form = cx.new(|cx| ResendForm::new(hold, id, death, raw, window, cx));
        let events = cx.subscribe_in(&form, window, |this, _, sent: &Sent, window, cx| {
            window.close_dialog(cx);
            let note = match &sent.warning {
                None => Notification::success(t!("dead.sent", count = 1)),
                Some(warning) => Notification::warning(warning.clone()),
            };
            window.push_notification(note, cx);
            this.forget(&[sent.id], cx);
        });
        self._form_events = Some(events);
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t!("dead.edit_title").to_string())
                .w(px(560.))
                .child(form.clone())
        });
    }

    // ------------------------------------------------------------ rendering

    fn render_queue_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(queues) = &self.queues else {
            let text = match &self.error {
                Some(error) => error.clone(),
                None => t!("detail.loading").into(),
            };
            return message(&text, cx);
        };
        if queues.is_empty() {
            return message(&t!("dead.none"), cx);
        }
        let theme = cx.theme();
        v_flex()
            .children(queues.iter().enumerate().map(|(ix, q)| {
                let selected = self.selected.as_ref() == Some(&q.key);
                let key = q.key.clone();
                v_flex()
                    .id(("dead-queue", ix))
                    .px_3()
                    .py_2()
                    .gap_0p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .when(selected, |this| this.bg(theme.accent))
                    .when(!selected, |this| {
                        this.hover(|this| this.bg(theme.accent.opacity(0.5)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.select(key.clone(), cx)))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_between()
                            .text_sm()
                            .child(
                                div()
                                    .min_w_0()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(q.key.name.clone()),
                            )
                            .child(format::count(q.messages)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{}   {}", q.key.vhost, q.kind)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("dead.sources", names = q.sources.join(", "))),
                    )
            }))
            .into_any_element()
    }

    fn render_messages(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(key) = &self.selected else {
            return message(&t!("dead.choose"), cx);
        };
        let queue = self.queues.iter().flatten().find(|queue| queue.key == *key);
        if queue.is_some_and(|q| q.kind == "stream") {
            return div()
                .p_4()
                .child(Alert::info("dead-stream", t!("dead.stream").to_string()).small())
                .into_any_element();
        }
        let theme = cx.theme();
        let loading = matches!(self.hold, HoldState::Loading);
        let holding = matches!(self.hold, HoldState::Held { .. });

        let controls = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(key.name.clone()),
            )
            .when(!holding, |this| {
                this.child(
                    div()
                        .w(px(56.))
                        .child(Input::new(&self.count).small().aria_label(t!("get.count"))),
                )
                .child(
                    Button::new("dead-hold")
                        .label(t!("dead.open"))
                        .small()
                        .warning()
                        .loading(loading)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_hold(window, cx))),
                )
            })
            .when(holding, |this| {
                this.child(
                    Button::new("dead-release")
                        .label(t!("dead.release"))
                        .small()
                        .outline()
                        .disabled(self.sending)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.release(cx);
                            this.load(cx);
                        })),
                )
            });

        let body: AnyElement =
            match &self.hold {
                HoldState::Idle => Alert::warning("dead-warning", t!("dead.warning").to_string())
                    .title(t!("dead.warning_title"))
                    .small()
                    .into_any_element(),
                HoldState::Loading => message(&t!("detail.loading"), cx),
                HoldState::Failed(error) => div()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error.clone())
                    .into_any_element(),
                HoldState::Held { messages, .. } if messages.is_empty() => {
                    message(&t!("get.empty"), cx)
                }
                HoldState::Held { messages, .. } => {
                    let query = self.filter.read(cx).query().clone();
                    let found: Vec<_> = messages
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| query.matches(&m.view))
                        .collect();
                    let all = !found.is_empty() && self.picked.len() == found.len();
                    let toolbar = h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            Checkbox::new("dead-all")
                                .label(t!("dead.select_all").to_string())
                                .checked(all)
                                .disabled(self.sending)
                                .on_click(
                                    cx.listener(|this, all: &bool, _, cx| this.pick_all(*all, cx)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(t!(
                                    "dead.selected",
                                    count = self.picked.len(),
                                    total = found.len()
                                )),
                        )
                        .child(
                            Button::new("dead-resend")
                                .label(t!("dead.resend"))
                                .small()
                                .primary()
                                .loading(self.sending)
                                .disabled(self.picked.is_empty() || self.sending)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_resend(window, cx)
                                })),
                        );
                    v_flex()
                        .gap_3()
                        .child(Alert::info("dead-held", t!("dead.held").to_string()).small())
                        .child(self.filter.clone())
                        .when(!query.is_empty(), |this| {
                            this.child(div().text_sm().text_color(theme.muted_foreground).child(
                                t!("filter.found", count = found.len(), total = messages.len()),
                            ))
                        })
                        .child(toolbar)
                        .children(
                            found
                                .into_iter()
                                .map(|(ix, m)| self.render_held(ix, m, &query, cx)),
                        )
                        .into_any_element()
                }
            };

        v_flex()
            .id("dead-messages")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(controls)
            .child(body)
            .into_any_element()
    }

    /// One held message: why it is here, then the message itself.
    fn render_held(
        &self,
        ix: usize,
        m: &Held,
        query: &Query,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = m.id;
        let why = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(m.deaths.is_empty(), |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(t!("dead.no_death")),
                )
            })
            .children(m.deaths.iter().map(|death| {
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .text_sm()
                    .child(
                        Tag::warning()
                            .outline()
                            .xsmall()
                            .child(reason_label(&death.reason)),
                    )
                    .child(t!("dead.from_queue", name = death.queue).to_string())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(death_details(death)),
                    )
            }));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        Checkbox::new(("dead-pick", ix))
                            .checked(self.picked.contains(&id))
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                if *checked {
                                    this.picked.insert(id);
                                } else {
                                    this.picked.remove(&id);
                                }
                                cx.notify();
                            })),
                    )
                    .child(why)
                    .child(
                        Button::new(("dead-edit", ix))
                            .label(t!("dead.edit"))
                            .xsmall()
                            .outline()
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_edit(id, window, cx)
                            })),
                    ),
            )
            .child(message_card(ix, &m.view, query, cx))
            .into_any_element()
    }
}

/// Sends one after the other. Returns what left the queue and the first
/// problem; problems that would hit every message end the run.
async fn send_all(hold: &SharedHold, sends: Vec<(u64, Resend)>) -> (Vec<u64>, Option<CoreError>) {
    let mut guard = hold.lock().await;
    let Some(hold) = guard.as_mut() else {
        return (Vec::new(), Some(CoreError::HoldLost));
    };
    let mut gone = Vec::new();
    let mut problem = None;
    for (id, target) in sends {
        match hold.resend(id, &target).await {
            Ok(()) => gone.push(id),
            Err(err) => {
                let only_this = matches!(err, CoreError::NotRouted | CoreError::NotConfirmed);
                problem.get_or_insert(err);
                if !only_this {
                    break;
                }
            }
        }
    }
    (gone, problem)
}

fn reason_label(reason: &DeathReason) -> String {
    match reason {
        DeathReason::Rejected => t!("dead.reason.rejected"),
        DeathReason::Expired => t!("dead.reason.expired"),
        DeathReason::MaxLen => t!("dead.reason.maxlen"),
        DeathReason::DeliveryLimit => t!("dead.reason.delivery_limit"),
        DeathReason::Other(name) => return name.clone(),
    }
    .into()
}

/// How often, how long ago, and where the message had been published.
fn death_details(death: &Death) -> String {
    let mut parts = vec![t!("dead.times", count = death.count).to_string()];
    if let Some(time) = death.time {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let age = uptime(now.saturating_sub(time) * 1000);
        parts.push(t!("dead.ago", age = age).to_string());
    }
    let exchange = match death.exchange.as_str() {
        "" => t!("common.default_exchange").to_string(),
        name => name.to_string(),
    };
    parts.push(format!("{}: {exchange}", t!("get.exchange")));
    parts.push(format!(
        "{}: {}",
        t!("publish.routing_key"),
        death.routing_keys.join(", ")
    ));
    parts.join("   ")
}

impl Render for DeadLettersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.render_queue_list(cx);
        let messages = self.render_messages(cx);
        let theme = cx.theme();
        let card = || {
            div()
                .h_full()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
        };
        h_flex()
            .size_full()
            .gap_3()
            .items_start()
            .child(
                card().w(px(320.)).flex_none().child(
                    div()
                        .id("dead-queues")
                        .size_full()
                        .overflow_y_scroll()
                        .child(list),
                ),
            )
            .child(card().flex_1().min_w_0().child(messages))
    }
}
