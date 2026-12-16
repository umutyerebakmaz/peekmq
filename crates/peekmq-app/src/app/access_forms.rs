//! Dialogs of the Admin page: users, permissions, topic permissions, limits
//! and virtual hosts. Each validates locally, saves, then emits [`FormDone`].

use std::future::Future;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    ApplyTo, ConnectionProfile, CoreError, KNOWN_USER_TAGS, LimitKind, LimitTarget, Limits,
    Permission, PolicyInfo, PolicyInput, PolicyKind, QueueType, TopicPermission, UserInput,
    VhostInput, clean_tags,
};
use rust_i18n::t;

use super::FormDone;
use super::form::field;
use crate::i18n::{access_error_text, limit_label, policy_error_text};
use crate::{error_text, runtime};

/// Saving state every form shares.
#[derive(Default)]
struct Status {
    error: Option<String>,
    saving: bool,
    _save: Option<Task<()>>,
}

trait HasStatus: EventEmitter<FormDone> + Sized + 'static {
    fn status(&mut self) -> &mut Status;

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        let status = self.status();
        status.error = Some(error);
        status.saving = false;
        cx.notify();
    }

    /// Runs `work` on the I/O runtime; on success the dialog closes with
    /// `done` as a notification, on failure the error shows in the form.
    fn save<F>(&mut self, work: F, done: String, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), CoreError>> + Send + 'static,
    {
        let status = self.status();
        status.saving = true;
        status.error = None;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = runtime().spawn(work).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(())) => {
                    this.status().saving = false;
                    cx.emit(FormDone::success(done));
                }
                Ok(Err(err)) => this.fail(error_text(&err), cx),
                Err(join) => this.fail(t!("error.task", reason = join).into(), cx),
            });
        });
        self.status()._save = Some(task);
    }
}

fn input(
    window: &mut Window,
    cx: &mut App,
    value: &str,
    placeholder: String,
) -> Entity<InputState> {
    let value = value.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    })
}

fn value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

/// The error line and the Cancel / submit buttons.
fn footer<V: HasStatus>(
    this: &mut V,
    submit: String,
    on_submit: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> Div {
    let status = this.status();
    let (error, saving) = (status.error.clone(), status.saving);
    v_flex()
        .gap_3()
        .children(error.map(|e| div().text_sm().text_color(cx.theme().danger).child(e)))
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
                    Button::new("submit")
                        .label(submit)
                        .small()
                        .primary()
                        .loading(saving)
                        .on_click(cx.listener(move |this, _, _, cx| on_submit(this, cx))),
                ),
        )
}

/// One button per choice, the chosen one selected.
fn choices<V: 'static>(
    id: &'static str,
    items: &[String],
    chosen: &str,
    set: fn(&mut V, String),
    cx: &mut Context<V>,
) -> Div {
    h_flex()
        .gap_1()
        .flex_wrap()
        .children(items.iter().enumerate().map(|(ix, item)| {
            let value = item.clone();
            Button::new((id, ix))
                .label(item.clone())
                .xsmall()
                .outline()
                .selected(item == chosen)
                .on_click(cx.listener(move |this, _, _, cx| {
                    set(this, value.clone());
                    cx.notify();
                }))
        }))
}

fn split_tags(text: &str) -> Vec<String> {
    clean_tags(text.split(',').map(String::from))
}

// ------------------------------------------------------------ user

pub struct UserForm {
    profile: ConnectionProfile,
    /// `None` for a new user.
    existing: Option<String>,
    /// The user PeekMQ is signed in as.
    own: bool,
    name: Entity<InputState>,
    password: Entity<InputState>,
    known: Vec<String>,
    other: Entity<InputState>,
    status: Status,
}

impl EventEmitter<FormDone> for UserForm {}

impl HasStatus for UserForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl UserForm {
    pub fn new(
        profile: ConnectionProfile,
        existing: Option<(String, Vec<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (name, tags) = existing.clone().unwrap_or_default();
        let own = existing.is_some() && name == profile.username;
        let (known, other): (Vec<String>, Vec<String>) = tags
            .into_iter()
            .partition(|t| KNOWN_USER_TAGS.contains(&t.as_str()));
        let name_input = input(window, cx, &name, t!("user.name_placeholder").into());
        let password_placeholder = match existing {
            Some(_) => t!("user.password_keep"),
            None => t!("user.password"),
        };
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(password_placeholder)
                .masked(true)
        });
        let other = input(
            window,
            cx,
            &other.join(", "),
            t!("user.other_tags_placeholder").into(),
        );
        if existing.is_none() {
            name_input.update(cx, |input, cx| input.focus(window, cx));
        } else {
            password.update(cx, |input, cx| input.focus(window, cx));
        }
        Self {
            profile,
            existing: existing.map(|(name, _)| name),
            own,
            name: name_input,
            password,
            known,
            other,
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let new = self.existing.is_none();
        let password = value(&self.password, cx);
        let mut tags = self.known.clone();
        tags.extend(split_tags(&value(&self.other, cx)));
        let user = UserInput {
            name: match &self.existing {
                Some(name) => name.clone(),
                None => value(&self.name, cx).trim().to_string(),
            },
            password: (new || !password.is_empty()).then_some(password),
            tags: clean_tags(tags),
        };
        if let Err(err) = user.validate(new) {
            return self.fail(access_error_text(err), cx);
        }
        let done = match new {
            true => t!("user.created", name = user.name),
            false => t!("user.saved", name = user.name),
        }
        .to_string();
        let profile = self.profile.clone();
        self.save(
            async move { peekmq_core::save_user(&profile, &user, new).await },
            done,
            cx,
        );
    }
}

impl Render for UserForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let new = self.existing.is_none();
        let tag_boxes = h_flex()
            .gap_3()
            .flex_wrap()
            .children(KNOWN_USER_TAGS.iter().map(|tag| {
                let tag = tag.to_string();
                let checked = self.known.contains(&tag);
                Checkbox::new(SharedString::from(format!("tag-{tag}")))
                    .label(tag.clone())
                    .checked(checked)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.known.retain(|t| *t != tag);
                        if *checked {
                            this.known.push(tag.clone());
                        }
                        cx.notify();
                    }))
            }));
        let submit = match new {
            true => t!("user.create"),
            false => t!("common.save"),
        };
        v_flex()
            .gap_3()
            .when(new, |this| {
                this.child(field(
                    t!("user.name"),
                    None,
                    Input::new(&self.name).aria_label(t!("user.name")),
                    cx,
                ))
            })
            .child(field(
                t!("user.password"),
                (!new).then(|| t!("user.password_hint").into()),
                Input::new(&self.password)
                    .mask_toggle()
                    .aria_label(t!("user.password")),
                cx,
            ))
            .when(self.own, |this| {
                this.child(
                    Alert::warning("own-user", t!("user.own_warning").to_string())
                        .title(t!("user.own_title").to_string()),
                )
            })
            .child(field(
                t!("user.tags"),
                Some(t!("user.tags_hint").into()),
                tag_boxes,
                cx,
            ))
            .child(field(
                t!("user.other_tags"),
                Some(t!("common.optional").into()),
                Input::new(&self.other),
                cx,
            ))
            .child(footer(self, submit.into(), Self::submit, cx))
    }
}

// ------------------------------------------------------------ permission

/// Which side of a permission is fixed: a user's panel picks the vhost, a
/// vhost's panel picks the user.
pub enum Fixed {
    User(String),
    Vhost(String),
}

pub struct PermissionForm {
    profile: ConnectionProfile,
    fixed: Fixed,
    /// The other side's choices and the chosen one.
    options: Vec<String>,
    chosen: String,
    /// Editing an existing permission: the choice cannot change.
    editing: bool,
    configure: Entity<InputState>,
    write: Entity<InputState>,
    read: Entity<InputState>,
    status: Status,
}

impl EventEmitter<FormDone> for PermissionForm {}

impl HasStatus for PermissionForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl PermissionForm {
    pub fn new(
        profile: ConnectionProfile,
        fixed: Fixed,
        options: Vec<String>,
        existing: Option<Permission>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let all = ".*".to_string();
        let (chosen, configure, write, read) = match &existing {
            Some(p) => (
                match fixed {
                    Fixed::User(_) => p.vhost.clone(),
                    Fixed::Vhost(_) => p.user.clone(),
                },
                p.configure.clone(),
                p.write.clone(),
                p.read.clone(),
            ),
            None => (
                options.first().cloned().unwrap_or_default(),
                all.clone(),
                all.clone(),
                all,
            ),
        };
        let regex = || t!("permission.regex_placeholder").to_string();
        Self {
            profile,
            fixed,
            options,
            chosen,
            editing: existing.is_some(),
            configure: input(window, cx, &configure, regex()),
            write: input(window, cx, &write, regex()),
            read: input(window, cx, &read, regex()),
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let (user, vhost) = match &self.fixed {
            Fixed::User(user) => (user.clone(), self.chosen.clone()),
            Fixed::Vhost(vhost) => (self.chosen.clone(), vhost.clone()),
        };
        let permission = Permission {
            user,
            vhost,
            configure: value(&self.configure, cx),
            write: value(&self.write, cx),
            read: value(&self.read, cx),
        };
        if let Err(err) = permission.validate() {
            return self.fail(access_error_text(err), cx);
        }
        let done = t!(
            "permission.saved",
            user = permission.user,
            vhost = permission.vhost
        )
        .to_string();
        let profile = self.profile.clone();
        self.save(
            async move { peekmq_core::set_permission(&profile, &permission).await },
            done,
            cx,
        );
    }
}

impl Render for PermissionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.fixed {
            Fixed::User(_) => t!("column.vhost"),
            Fixed::Vhost(_) => t!("column.user"),
        };
        let picker = match self.editing {
            true => div().text_sm().child(self.chosen.clone()),
            false if self.options.is_empty() => div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t!("permission.none_left")),
            false => choices(
                "choice",
                &self.options,
                &self.chosen,
                |this: &mut Self, v| this.chosen = v,
                cx,
            ),
        };
        v_flex()
            .gap_3()
            .child(field(label, None, picker, cx))
            .child(field(
                t!("permission.configure"),
                Some(t!("permission.configure_hint").into()),
                Input::new(&self.configure),
                cx,
            ))
            .child(field(
                t!("permission.write"),
                Some(t!("permission.write_hint").into()),
                Input::new(&self.write),
                cx,
            ))
            .child(field(
                t!("permission.read"),
                Some(t!("permission.read_hint").into()),
                Input::new(&self.read),
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("permission.regex_help")),
            )
            .child(footer(self, t!("common.save").into(), Self::submit, cx))
    }
}

// ------------------------------------------------------------ topic permission

pub struct TopicPermissionForm {
    profile: ConnectionProfile,
    user: String,
    vhosts: Vec<String>,
    vhost: String,
    exchange: Entity<InputState>,
    write: Entity<InputState>,
    read: Entity<InputState>,
    status: Status,
}

impl EventEmitter<FormDone> for TopicPermissionForm {}

impl HasStatus for TopicPermissionForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl TopicPermissionForm {
    pub fn new(
        profile: ConnectionProfile,
        user: String,
        vhosts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let regex = || t!("permission.regex_placeholder").to_string();
        Self {
            profile,
            user,
            vhost: vhosts.first().cloned().unwrap_or_default(),
            vhosts,
            exchange: input(window, cx, "amq.topic", "amq.topic".into()),
            write: input(window, cx, ".*", regex()),
            read: input(window, cx, ".*", regex()),
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let permission = TopicPermission {
            user: self.user.clone(),
            vhost: self.vhost.clone(),
            exchange: value(&self.exchange, cx).trim().to_string(),
            write: value(&self.write, cx),
            read: value(&self.read, cx),
        };
        if let Err(err) = permission.validate() {
            return self.fail(access_error_text(err), cx);
        }
        let done = t!(
            "topic.saved",
            exchange = permission.exchange,
            vhost = permission.vhost
        )
        .to_string();
        let profile = self.profile.clone();
        self.save(
            async move { peekmq_core::set_topic_permission(&profile, &permission).await },
            done,
            cx,
        );
    }
}

impl Render for TopicPermissionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vhosts = choices(
            "vhost",
            &self.vhosts,
            &self.vhost,
            |this: &mut Self, v| this.vhost = v,
            cx,
        );
        v_flex()
            .gap_3()
            .child(field(t!("column.vhost"), None, vhosts, cx))
            .child(field(
                t!("topic.exchange"),
                Some(t!("topic.exchange_hint").into()),
                Input::new(&self.exchange),
                cx,
            ))
            .child(field(
                t!("permission.write"),
                Some(t!("topic.write_hint").into()),
                Input::new(&self.write),
                cx,
            ))
            .child(field(
                t!("permission.read"),
                Some(t!("topic.read_hint").into()),
                Input::new(&self.read),
                cx,
            ))
            .child(footer(self, t!("common.save").into(), Self::submit, cx))
    }
}

// ------------------------------------------------------------ limits

pub struct LimitsForm {
    profile: ConnectionProfile,
    target: LimitTarget,
    fields: Vec<(LimitKind, Entity<InputState>)>,
    status: Status,
}

impl EventEmitter<FormDone> for LimitsForm {}

impl HasStatus for LimitsForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl LimitsForm {
    pub fn new(
        profile: ConnectionProfile,
        target: LimitTarget,
        current: &Limits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kinds = match target {
            LimitTarget::User(_) => LimitKind::USER,
            LimitTarget::Vhost(_) => LimitKind::VHOST,
        };
        let fields = kinds
            .into_iter()
            .map(|kind| {
                let value = current.get(&kind).map(u64::to_string).unwrap_or_default();
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(t!("limit.none"))
                        .default_value(value)
                        .validate(|text, _| text.chars().all(|c| c.is_ascii_digit()))
                });
                (kind, input)
            })
            .collect();
        Self {
            profile,
            target,
            fields,
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let mut values = Vec::new();
        for (kind, input) in &self.fields {
            let text = value(input, cx);
            let text = text.trim();
            let parsed = match text.is_empty() {
                true => None,
                false => match text.parse::<u64>() {
                    Ok(n) => Some(n),
                    Err(_) => return self.fail(t!("limit.error.number").into(), cx),
                },
            };
            values.push((*kind, parsed));
        }
        let profile = self.profile.clone();
        let target = self.target.clone();
        self.save(
            async move {
                for (kind, value) in values {
                    peekmq_core::set_limit(&profile, &target, kind, value).await?;
                }
                Ok(())
            },
            t!("limit.saved").into(),
            cx,
        );
    }
}

impl Render for LimitsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields: Vec<_> = self
            .fields
            .iter()
            .map(|(kind, input)| field(limit_label(*kind), None, Input::new(input), cx))
            .collect();
        v_flex()
            .gap_3()
            .children(fields)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("limit.help")),
            )
            .child(footer(self, t!("common.save").into(), Self::submit, cx))
    }
}

// ------------------------------------------------------------ virtual host

/// What the virtual host form starts with when editing.
pub struct VhostDefaults {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub default_queue_type: String,
    pub tracing: bool,
}

pub struct VhostForm {
    profile: ConnectionProfile,
    /// `None` for a new virtual host.
    existing: Option<String>,
    name: Entity<InputState>,
    description: Entity<InputState>,
    tags: Entity<InputState>,
    queue_type: QueueType,
    tracing: bool,
    status: Status,
}

impl EventEmitter<FormDone> for VhostForm {}

impl HasStatus for VhostForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl VhostForm {
    pub fn new(
        profile: ConnectionProfile,
        existing: Option<VhostDefaults>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let d = existing.as_ref();
        let name = input(
            window,
            cx,
            d.map_or("", |d| &d.name),
            t!("vhost.name_placeholder").into(),
        );
        let description = input(
            window,
            cx,
            d.map_or("", |d| &d.description),
            t!("common.optional").into(),
        );
        let tags = input(
            window,
            cx,
            &d.map(|d| d.tags.join(", ")).unwrap_or_default(),
            t!("vhost.tags_placeholder").into(),
        );
        let queue_type = QueueType::ALL
            .into_iter()
            .find(|q| d.is_some_and(|d| d.default_queue_type == q.as_str()))
            .unwrap_or(QueueType::Classic);
        if existing.is_none() {
            name.update(cx, |input, cx| input.focus(window, cx));
        }
        Self {
            profile,
            tracing: d.is_some_and(|d| d.tracing),
            existing: existing.map(|d| d.name),
            name,
            description,
            tags,
            queue_type,
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let vhost = VhostInput {
            name: match &self.existing {
                Some(name) => name.clone(),
                None => value(&self.name, cx).trim().to_string(),
            },
            description: value(&self.description, cx),
            tags: split_tags(&value(&self.tags, cx)),
            default_queue_type: self.queue_type,
            tracing: self.tracing,
        };
        if let Err(err) = vhost.validate() {
            return self.fail(access_error_text(err), cx);
        }
        let done = match self.existing {
            None => t!("vhost.created", name = vhost.name),
            Some(_) => t!("vhost.saved", name = vhost.name),
        }
        .to_string();
        let profile = self.profile.clone();
        self.save(
            async move { peekmq_core::save_vhost(&profile, &vhost).await },
            done,
            cx,
        );
    }
}

impl Render for VhostForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let new = self.existing.is_none();
        let types = h_flex()
            .gap_1()
            .children(QueueType::ALL.into_iter().map(|kind| {
                Button::new(kind.as_str())
                    .label(kind.as_str())
                    .xsmall()
                    .outline()
                    .selected(kind == self.queue_type)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.queue_type = kind;
                        cx.notify();
                    }))
            }));
        let submit = match new {
            true => t!("vhost.create"),
            false => t!("common.save"),
        };
        v_flex()
            .gap_3()
            .when(new, |this| {
                this.child(field(
                    t!("vhost.name"),
                    None,
                    Input::new(&self.name).aria_label(t!("vhost.name")),
                    cx,
                ))
            })
            .child(field(
                t!("vhost.description"),
                None,
                Input::new(&self.description),
                cx,
            ))
            .child(field(
                t!("vhost.tags"),
                Some(t!("vhost.tags_hint").into()),
                Input::new(&self.tags),
                cx,
            ))
            .child(field(
                t!("vhost.default_queue_type"),
                Some(t!("vhost.default_queue_type_hint").into()),
                types,
                cx,
            ))
            .child(
                Checkbox::new("tracing")
                    .label(t!("vhost.tracing").to_string())
                    .checked(self.tracing)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.tracing = *checked;
                        cx.notify();
                    })),
            )
            .child(footer(self, submit.into(), Self::submit, cx))
    }
}

// ------------------------------------------------------------ policy

pub struct PolicyForm {
    profile: ConnectionProfile,
    /// Editing keeps the kind, vhost and name.
    editing: bool,
    kind: PolicyKind,
    vhosts: Vec<String>,
    vhost: String,
    name: Entity<InputState>,
    pattern: Entity<InputState>,
    apply_to: ApplyTo,
    priority: Entity<InputState>,
    definition: Entity<TextareaState>,
    status: Status,
}

impl EventEmitter<FormDone> for PolicyForm {}

impl HasStatus for PolicyForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl PolicyForm {
    pub fn new(
        profile: ConnectionProfile,
        vhosts: Vec<String>,
        existing: Option<PolicyInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let e = existing.as_ref();
        let vhost =
            e.map(|p| p.vhost.clone())
                .unwrap_or_else(|| match vhosts.iter().any(|v| v == "/") {
                    true => "/".into(),
                    false => vhosts.first().cloned().unwrap_or_default(),
                });
        let name = input(
            window,
            cx,
            e.map_or("", |p| &p.name),
            t!("policy.name_placeholder").into(),
        );
        let pattern = input(
            window,
            cx,
            e.map_or("", |p| &p.pattern),
            t!("policy.pattern_placeholder").into(),
        );
        let priority_text = e.map_or("0".to_string(), |p| p.priority.to_string());
        let priority = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(priority_text)
                .validate(|text, _| {
                    text.chars()
                        .enumerate()
                        .all(|(i, c)| c.is_ascii_digit() || (i == 0 && c == '-'))
                })
        });
        let definition_text = e.map(|p| p.definition_json.clone()).unwrap_or_default();
        let definition = cx.new(|cx| {
            let mut state =
                TextareaState::new(window, cx).placeholder(t!("policy.definition_placeholder"));
            state.set_value(definition_text, window, cx);
            state
        });
        if existing.is_none() {
            name.update(cx, |input, cx| input.focus(window, cx));
        }
        Self {
            profile,
            editing: existing.is_some(),
            kind: e.map_or(PolicyKind::User, |p| p.kind),
            vhosts,
            vhost,
            name,
            pattern,
            apply_to: e
                .and_then(|p| ApplyTo::parse(&p.apply_to))
                .unwrap_or(ApplyTo::Queues),
            priority,
            definition,
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let priority = match value(&self.priority, cx).trim() {
            "" => 0,
            text => match text.parse::<i64>() {
                Ok(n) => n,
                Err(_) => return self.fail(t!("policy.error.priority").into(), cx),
            },
        };
        let policy = PolicyInput {
            kind: self.kind,
            vhost: self.vhost.clone(),
            name: value(&self.name, cx).trim().to_string(),
            pattern: value(&self.pattern, cx),
            apply_to: self.apply_to,
            priority,
            definition: self.definition.read(cx).value().to_string(),
        };
        if let Err(err) = policy.validate() {
            return self.fail(policy_error_text(err), cx);
        }
        let done = t!("policy.saved", name = policy.name).to_string();
        let profile = self.profile.clone();
        self.save(
            async move { peekmq_core::save_policy(&profile, &policy).await },
            done,
            cx,
        );
    }
}

pub fn policy_kind_label(kind: PolicyKind) -> String {
    match kind {
        PolicyKind::User => t!("policy.kind.user"),
        PolicyKind::Operator => t!("policy.kind.operator"),
    }
    .into()
}

impl Render for PolicyForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.editing;
        let kinds = h_flex()
            .gap_1()
            .children(PolicyKind::ALL.into_iter().map(|kind| {
                Button::new(SharedString::from(format!("kind-{kind:?}")))
                    .label(policy_kind_label(kind))
                    .xsmall()
                    .outline()
                    .selected(kind == self.kind)
                    .disabled(editing)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = kind;
                        if !kind.targets().contains(&this.apply_to) {
                            this.apply_to = ApplyTo::Queues;
                        }
                        cx.notify();
                    }))
            }));
        let targets = h_flex()
            .gap_1()
            .flex_wrap()
            .children(self.kind.targets().iter().map(|target| {
                let target = *target;
                Button::new(target.as_str())
                    .label(target.as_str())
                    .xsmall()
                    .outline()
                    .selected(target == self.apply_to)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_to = target;
                        cx.notify();
                    }))
            }));
        let vhosts = match editing {
            true => div().text_sm().child(self.vhost.clone()),
            false => choices(
                "vhost",
                &self.vhosts,
                &self.vhost,
                |this: &mut Self, v| this.vhost = v,
                cx,
            ),
        };
        let kind_hint = match self.kind {
            PolicyKind::User => t!("policy.kind.user_hint"),
            PolicyKind::Operator => t!("policy.kind.operator_hint"),
        };
        v_flex()
            .gap_3()
            .child(field(
                t!("policy.kind_label"),
                None,
                v_flex().gap_1().child(kinds).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(kind_hint),
                ),
                cx,
            ))
            .child(field(t!("column.vhost"), None, vhosts, cx))
            .child(field(
                t!("policy.name"),
                None,
                match editing {
                    true => div().text_sm().child(value(&self.name, cx)),
                    false => div().child(Input::new(&self.name).aria_label(t!("policy.name"))),
                },
                cx,
            ))
            .child(field(
                t!("policy.pattern"),
                Some(t!("policy.pattern_hint").into()),
                Input::new(&self.pattern),
                cx,
            ))
            .child(field(t!("policy.apply_to"), None, targets, cx))
            .child(field(
                t!("policy.priority"),
                Some(t!("policy.priority_hint").into()),
                Input::new(&self.priority),
                cx,
            ))
            .child(field(
                t!("policy.definition"),
                Some(t!("policy.definition_hint").into()),
                Textarea::new(&self.definition).h(px(110.)),
                cx,
            ))
            .child(footer(self, t!("common.save").into(), Self::submit, cx))
    }
}

// ------------------------------------------------------------ cluster name

pub struct ClusterNameForm {
    profile: ConnectionProfile,
    name: Entity<InputState>,
    status: Status,
}

impl EventEmitter<FormDone> for ClusterNameForm {}

impl HasStatus for ClusterNameForm {
    fn status(&mut self) -> &mut Status {
        &mut self.status
    }
}

impl ClusterNameForm {
    pub fn new(
        profile: ConnectionProfile,
        current: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = input(window, cx, current, String::new());
        name.update(cx, |input, cx| input.focus(window, cx));
        Self {
            profile,
            name,
            status: Status::default(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = value(&self.name, cx).trim().to_string();
        if name.is_empty() {
            return self.fail(t!("access.error.empty_name").into(), cx);
        }
        let done = t!("cluster.renamed", name = name).to_string();
        let profile = self.profile.clone();
        self.save(
            async move { peekmq_core::set_cluster_name(&profile, &name).await },
            done,
            cx,
        );
    }
}

impl Render for ClusterNameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(field(
                t!("cluster.name"),
                Some(t!("cluster.name_hint").into()),
                Input::new(&self.name).aria_label(t!("cluster.name")),
                cx,
            ))
            .child(footer(self, t!("common.save").into(), Self::submit, cx))
    }
}
