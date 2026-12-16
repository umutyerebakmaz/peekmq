//! The Admin page: users, virtual hosts and policies, each with a list and a
//! panel for the selected one, cluster-wide settings (name, feature flags,
//! deprecated features), and the dialogs that change them. Its data is read when the page opens and after
//! every change, not on every poll: it rarely changes.

use std::cmp::Ordering;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    notification::Notification,
    table::{DataTable, TableEvent, TableState},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    AccessData, ClusterSettings, ConnectionProfile, CoreError, LimitKind, LimitTarget, Limits,
    Permission, PolicyInfo, PolicyKind, TopicPermission, UserInfo, VhostInfo,
};
use rust_i18n::t;

use super::FormDone;
use super::access_forms::{
    ClusterNameForm, Fixed, LimitsForm, PermissionForm, PolicyForm, TopicPermissionForm, UserForm,
    VhostDefaults, VhostForm, policy_kind_label,
};
use super::detail_panel::{PANEL_WIDTH, message, rows, section_title, stat, text};
use crate::client_tables::{Cell, ColumnSpec, ListRow, ListTable};
use crate::i18n::limit_label;
use crate::{error_text, format, runtime};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Users,
    Vhosts,
    Policies,
    Cluster,
}

/// A change the user confirms in an alert first.
#[derive(Clone)]
enum Action {
    DeleteUser(String),
    ClearPermission {
        vhost: String,
        user: String,
    },
    ClearTopic {
        vhost: String,
        user: String,
        exchange: String,
    },
    DeleteVhost(String),
    RestartVhost {
        vhost: String,
        node: String,
    },
    DeletePolicy {
        kind: PolicyKind,
        vhost: String,
        name: String,
    },
    EnableFlag {
        name: String,
        experimental: bool,
    },
}

impl Action {
    async fn run(self, profile: ConnectionProfile) -> Result<(), CoreError> {
        match self {
            Self::DeleteUser(name) => peekmq_core::delete_user(&profile, &name).await,
            Self::ClearPermission { vhost, user } => {
                peekmq_core::clear_permission(&profile, &vhost, &user).await
            }
            Self::ClearTopic {
                vhost,
                user,
                exchange,
            } => peekmq_core::clear_topic_permission(&profile, &vhost, &user, &exchange).await,
            Self::DeleteVhost(name) => peekmq_core::delete_vhost(&profile, &name).await,
            Self::RestartVhost { vhost, node } => {
                peekmq_core::restart_vhost(&profile, &vhost, &node).await
            }
            Self::DeletePolicy { kind, vhost, name } => {
                peekmq_core::delete_policy(&profile, kind, &vhost, &name).await
            }
            Self::EnableFlag { name, .. } => {
                peekmq_core::enable_feature_flag(&profile, &name).await
            }
        }
    }

    fn done_text(&self) -> String {
        match self {
            Self::DeleteUser(name) => t!("user.deleted", name = name),
            Self::ClearPermission { vhost, user } => {
                t!("permission.removed", user = user, vhost = vhost)
            }
            Self::ClearTopic {
                vhost, exchange, ..
            } => t!("topic.removed", exchange = exchange, vhost = vhost),
            Self::DeleteVhost(name) => t!("vhost.deleted", name = name),
            Self::RestartVhost { vhost, node } => {
                t!("vhost.restarted", name = vhost, node = node)
            }
            Self::DeletePolicy { name, .. } => t!("policy.deleted", name = name),
            Self::EnableFlag { name, .. } => t!("flag.enabled", name = name),
        }
        .into()
    }
}

pub struct AccessPage {
    profile: Option<ConnectionProfile>,
    data: Option<AccessData>,
    loading: bool,
    error: Option<String>,
    section: Section,
    users: Entity<TableState<ListTable<UserInfo>>>,
    vhosts: Entity<TableState<ListTable<VhostInfo>>>,
    policy_table: Entity<TableState<ListTable<PolicyInfo>>>,
    policies: Option<Vec<PolicyInfo>>,
    cluster: Option<ClusterSettings>,
    selected_user: Option<String>,
    selected_vhost: Option<String>,
    /// [`PolicyInfo::id`] of the selected policy.
    selected_policy: Option<String>,
    _load: Option<Task<()>>,
    _form_events: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl AccessPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let users = cx.new(|cx| TableState::new(ListTable::default(), window, cx));
        let vhosts = cx.new(|cx| TableState::new(ListTable::default(), window, cx));
        let policy_table = cx.new(|cx| TableState::new(ListTable::default(), window, cx));
        let policy_events = cx.subscribe(&policy_table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event {
                this.selected_policy = table.read(cx).delegate().key_at(*row);
                cx.notify();
            }
        });
        let user_events = cx.subscribe(&users, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event {
                this.selected_user = table.read(cx).delegate().key_at(*row);
                cx.notify();
            }
        });
        let vhost_events = cx.subscribe(&vhosts, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event {
                this.selected_vhost = table.read(cx).delegate().key_at(*row);
                cx.notify();
            }
        });
        Self {
            profile: None,
            data: None,
            loading: false,
            error: None,
            section: Section::Users,
            users,
            vhosts,
            policy_table,
            policies: None,
            cluster: None,
            selected_user: None,
            selected_vhost: None,
            selected_policy: None,
            _load: None,
            _form_events: None,
            _subscriptions: vec![user_events, vhost_events, policy_events],
        }
    }

    /// Connecting reads the data the next time the page shows; disconnecting
    /// forgets it.
    pub fn set_profile(&mut self, profile: Option<ConnectionProfile>, cx: &mut Context<Self>) {
        self.profile = profile;
        self.data = None;
        self.policies = None;
        self.cluster = None;
        self.error = None;
        self.selected_user = None;
        self.selected_vhost = None;
        self.selected_policy = None;
        self._load = None;
        self.loading = false;
        self.fill_tables(cx);
        cx.notify();
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        self.loading = true;
        cx.notify();
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = runtime()
                .spawn(async move {
                    tokio::join!(
                        peekmq_core::load_access(&profile),
                        peekmq_core::load_policies(&profile),
                        peekmq_core::load_cluster_settings(&profile),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.error = None;
                // Each part shows what it could read; the first error is shown.
                let fail = |err: &CoreError, this: &mut Self| {
                    this.error.get_or_insert_with(|| error_text(err));
                };
                match result {
                    Ok((access, policies, cluster)) => {
                        match access {
                            Ok(data) => this.data = Some(data),
                            Err(err) => fail(&err, this),
                        }
                        match policies {
                            Ok(p) => this.policies = Some(p),
                            Err(err) => fail(&err, this),
                        }
                        match cluster {
                            Ok(c) => this.cluster = Some(c),
                            Err(err) => fail(&err, this),
                        }
                    }
                    Err(join) => this.error = Some(t!("error.task", reason = join).into()),
                }
                this.fill_tables(cx);
                cx.notify();
            });
        }));
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.users.update(cx, |table, cx| {
            table.delegate_mut().set_query(query.clone());
            table.refresh(cx);
        });
        self.vhosts.update(cx, |table, cx| {
            table.delegate_mut().set_query(query.clone());
            table.refresh(cx);
        });
        self.policy_table.update(cx, |table, cx| {
            table.delegate_mut().set_query(query);
            table.refresh(cx);
        });
        cx.notify();
    }

    /// Column titles follow the interface language.
    pub fn refresh_tables(&mut self, cx: &mut Context<Self>) {
        self.users.update(cx, |table, cx| table.refresh(cx));
        self.vhosts.update(cx, |table, cx| table.refresh(cx));
        self.policy_table.update(cx, |table, cx| table.refresh(cx));
    }

    fn fill_tables(&mut self, cx: &mut Context<Self>) {
        let (users, vhosts) = match &self.data {
            Some(d) => (d.users.clone(), d.vhosts.clone()),
            None => (Vec::new(), Vec::new()),
        };
        // A selection that no longer exists closes its panel.
        if let Some(name) = &self.selected_user
            && !users.iter().any(|u| &u.name == name)
        {
            self.selected_user = None;
        }
        if let Some(name) = &self.selected_vhost
            && !vhosts.iter().any(|v| &v.name == name)
        {
            self.selected_vhost = None;
        }
        let user = self.selected_user.clone();
        self.users.update(cx, |table, cx| {
            table.delegate_mut().set_items(users);
            table.refresh(cx);
            match user.and_then(|u| table.delegate().row_of(&u)) {
                Some(row) => table.set_selected_row(row, cx),
                None => table.clear_selection(cx),
            }
        });
        let vhost = self.selected_vhost.clone();
        self.vhosts.update(cx, |table, cx| {
            table.delegate_mut().set_items(vhosts);
            table.refresh(cx);
            match vhost.and_then(|v| table.delegate().row_of(&v)) {
                Some(row) => table.set_selected_row(row, cx),
                None => table.clear_selection(cx),
            }
        });
        let policies = self.policies.clone().unwrap_or_default();
        if let Some(id) = &self.selected_policy
            && !policies.iter().any(|p| &p.id() == id)
        {
            self.selected_policy = None;
        }
        let policy = self.selected_policy.clone();
        self.policy_table.update(cx, |table, cx| {
            table.delegate_mut().set_items(policies);
            table.refresh(cx);
            match policy.and_then(|p| table.delegate().row_of(&p)) {
                Some(row) => table.set_selected_row(row, cx),
                None => table.clear_selection(cx),
            }
        });
    }

    fn user(&self) -> Option<&UserInfo> {
        let name = self.selected_user.as_ref()?;
        self.data.as_ref()?.users.iter().find(|u| &u.name == name)
    }

    fn vhost(&self) -> Option<&VhostInfo> {
        let name = self.selected_vhost.as_ref()?;
        self.data.as_ref()?.vhosts.iter().find(|v| &v.name == name)
    }

    fn policy(&self) -> Option<&PolicyInfo> {
        let id = self.selected_policy.as_ref()?;
        self.policies.as_ref()?.iter().find(|p| &p.id() == id)
    }

    fn own_user(&self) -> Option<&str> {
        self.profile.as_ref().map(|p| p.username.as_str())
    }

    // ------------------------------------------------------------ dialogs

    fn open_form<F: Render + EventEmitter<FormDone>>(
        &mut self,
        title: String,
        form: Entity<F>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription =
            cx.subscribe_in(&form, window, |this, _, done: &FormDone, window, cx| {
                window.close_dialog(cx);
                window.push_notification(Notification::success(done.message.clone()), cx);
                this.load(cx);
            });
        self._form_events = Some(subscription);
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title.clone()).w(px(520.)).child(form.clone())
        });
    }

    fn open_user_form(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let existing = match edit {
            true => match self.user() {
                Some(u) => Some((u.name.clone(), u.tags.clone())),
                None => return,
            },
            false => None,
        };
        let title = match &existing {
            Some((name, _)) => t!("user.edit_title", name = name),
            None => t!("user.new"),
        }
        .to_string();
        let form = cx.new(|cx| UserForm::new(profile, existing, window, cx));
        self.open_form(title, form, window, cx);
    }

    fn open_permission(
        &mut self,
        fixed: Fixed,
        existing: Option<Permission>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(profile), Some(data)) = (self.profile.clone(), self.data.as_ref()) else {
            return;
        };
        // Only the ones without a permission yet; editing keeps its choice.
        let options: Vec<String> = match &fixed {
            Fixed::User(user) => data
                .vhosts
                .iter()
                .map(|v| v.name.clone())
                .filter(|v| !data.permissions_of_user(user).any(|p| &p.vhost == v))
                .collect(),
            Fixed::Vhost(vhost) => data
                .users
                .iter()
                .map(|u| u.name.clone())
                .filter(|u| !data.permissions_in_vhost(vhost).any(|p| &p.user == u))
                .collect(),
        };
        let title = match (&fixed, &existing) {
            (_, Some(p)) => t!("permission.edit_title", user = p.user, vhost = p.vhost),
            (Fixed::User(user), None) => t!("permission.add_for_user", user = user),
            (Fixed::Vhost(vhost), None) => t!("permission.add_for_vhost", vhost = vhost),
        }
        .to_string();
        let form = cx.new(|cx| PermissionForm::new(profile, fixed, options, existing, window, cx));
        self.open_form(title, form, window, cx);
    }

    fn open_topic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(data), Some(user)) = (
            self.profile.clone(),
            self.data.as_ref(),
            self.selected_user.clone(),
        ) else {
            return;
        };
        let vhosts = data.vhosts.iter().map(|v| v.name.clone()).collect();
        let title = t!("topic.add_title", user = user).to_string();
        let form = cx.new(|cx| TopicPermissionForm::new(profile, user, vhosts, window, cx));
        self.open_form(title, form, window, cx);
    }

    fn open_limits(&mut self, target: LimitTarget, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let current = match &target {
            LimitTarget::User(_) => self.user().map(|u| u.limits.clone()),
            LimitTarget::Vhost(_) => self.vhost().map(|v| v.limits.clone()),
        }
        .unwrap_or_default();
        let title = match &target {
            LimitTarget::User(name) => t!("limit.user_title", name = name),
            LimitTarget::Vhost(name) => t!("limit.vhost_title", name = name),
        }
        .to_string();
        let form = cx.new(|cx| LimitsForm::new(profile, target, &current, window, cx));
        self.open_form(title, form, window, cx);
    }

    fn open_vhost_form(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let existing = match edit {
            true => match self.vhost() {
                Some(v) => Some(VhostDefaults {
                    name: v.name.clone(),
                    description: v.description.clone(),
                    tags: v.tags.clone(),
                    default_queue_type: v.default_queue_type.clone(),
                    tracing: v.tracing,
                }),
                None => return,
            },
            false => None,
        };
        let title = match &existing {
            Some(d) => t!("vhost.edit_title", name = d.name),
            None => t!("vhost.new"),
        }
        .to_string();
        let form = cx.new(|cx| VhostForm::new(profile, existing, window, cx));
        self.open_form(title, form, window, cx);
    }

    fn open_policy_form(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let existing = match edit {
            true => match self.policy() {
                Some(p) => Some(p.clone()),
                None => return,
            },
            false => None,
        };
        let vhosts = self
            .data
            .as_ref()
            .map(|d| d.vhosts.iter().map(|v| v.name.clone()).collect())
            .unwrap_or_else(|| vec!["/".to_string()]);
        let title = match &existing {
            Some(p) => t!("policy.edit_title", name = p.name),
            None => t!("policy.new"),
        }
        .to_string();
        let form = cx.new(|cx| PolicyForm::new(profile, vhosts, existing, window, cx));
        self.open_form(title, form, window, cx);
    }

    fn open_cluster_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(cluster)) = (self.profile.clone(), self.cluster.as_ref()) else {
            return;
        };
        let current = cluster.cluster_name.clone();
        let form = cx.new(|cx| ClusterNameForm::new(profile, &current, window, cx));
        self.open_form(t!("cluster.rename").into(), form, window, cx);
    }

    /// Shows what `action` will do and runs it once confirmed.
    fn confirm(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.own_user().unwrap_or_default().to_string();
        let (title, mut description, ok, danger) = match &action {
            Action::DeleteUser(name) => (
                t!("user.delete_title", name = name),
                t!("user.delete_description").to_string(),
                t!("user.delete_ok"),
                true,
            ),
            Action::ClearPermission { vhost, user } => (
                t!("permission.remove_title", user = user, vhost = vhost),
                t!("permission.remove_description").to_string(),
                t!("permission.remove_ok"),
                true,
            ),
            Action::ClearTopic {
                vhost, exchange, ..
            } => (
                t!("topic.remove_title", exchange = exchange, vhost = vhost),
                t!("topic.remove_description").to_string(),
                t!("permission.remove_ok"),
                true,
            ),
            Action::DeleteVhost(name) => {
                let messages = self
                    .data
                    .as_ref()
                    .and_then(|d| d.vhosts.iter().find(|v| &v.name == name))
                    .map_or(0, |v| v.messages);
                (
                    t!("vhost.delete_title", name = name),
                    format!(
                        "{} {}",
                        t!("vhost.delete_description"),
                        t!("vhost.delete_messages", count = format::count(messages))
                    ),
                    t!("vhost.delete_ok"),
                    true,
                )
            }
            Action::RestartVhost { vhost, node } => (
                t!("vhost.restart_title", name = vhost, node = node),
                t!("vhost.restart_description").to_string(),
                t!("vhost.restart_ok"),
                false,
            ),
            Action::DeletePolicy { kind, vhost, name } => (
                match kind {
                    PolicyKind::User => t!("policy.delete_title", name = name, vhost = vhost),
                    PolicyKind::Operator => {
                        t!("policy.delete_operator_title", name = name, vhost = vhost)
                    }
                },
                t!("policy.delete_description").to_string(),
                t!("policy.delete_ok"),
                true,
            ),
            Action::EnableFlag { name, experimental } => (
                t!("flag.enable_title", name = name),
                match experimental {
                    true => format!(
                        "{} {}",
                        t!("flag.enable_description"),
                        t!("flag.experimental_warning")
                    ),
                    false => t!("flag.enable_description").to_string(),
                },
                t!("flag.enable_ok"),
                true,
            ),
        };
        let locks_out = match &action {
            Action::DeleteUser(name) => *name == own,
            Action::ClearPermission { user, .. } => *user == own,
            _ => false,
        };
        if locks_out {
            description = format!("{description} {}", t!("access.own_warning"));
        }
        let (title, ok) = (title.to_string(), ok.to_string());
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let action = action.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(ok.clone())
                .ok_variant(if danger {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Primary
                })
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let action = action.clone();
                    let _ = view.update(cx, |this, cx| this.run(action, window, cx));
                    true
                })
        });
    }

    fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let done = action.done_text();
        cx.spawn_in(window, async move |this, cx| {
            let result = runtime()
                .spawn(action.run(profile))
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                let note = match &result {
                    Ok(()) => Notification::success(done),
                    Err(err) => Notification::error(error_text(err)),
                };
                window.push_notification(note, cx);
                this.load(cx);
            });
        })
        .detach();
    }

    // ------------------------------------------------------------ rendering

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self.section;
        let tab = |id: &'static str, label: String, value: Section| {
            Button::new(id)
                .label(label)
                .small()
                .outline()
                .selected(section == value)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.section = value;
                    cx.notify();
                }))
        };
        let new = match section {
            Section::Users => Some(("new-user", t!("user.new"))),
            Section::Vhosts => Some(("new-vhost", t!("vhost.new"))),
            Section::Policies => Some(("new-policy", t!("policy.new"))),
            Section::Cluster => None,
        };
        h_flex()
            .gap_2()
            .justify_between()
            .child(
                h_flex()
                    .gap_1()
                    .child(tab("users", t!("admin.users").into(), Section::Users))
                    .child(tab("vhosts", t!("admin.vhosts").into(), Section::Vhosts))
                    .child(tab(
                        "policies",
                        t!("admin.policies").into(),
                        Section::Policies,
                    ))
                    .child(tab("cluster", t!("admin.cluster").into(), Section::Cluster)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("reload-access")
                            .label(t!("admin.reload"))
                            .small()
                            .outline()
                            .loading(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .children(new.map(|(id, label)| {
                        Button::new(id)
                            .label(label)
                            .small()
                            .primary()
                            .disabled(self.data.is_none())
                            .on_click(cx.listener(move |this, _, window, cx| match section {
                                Section::Users => this.open_user_form(false, window, cx),
                                Section::Vhosts => this.open_vhost_form(false, window, cx),
                                Section::Policies => this.open_policy_form(false, window, cx),
                                Section::Cluster => {}
                            }))
                    })),
            )
    }

    fn panel(
        &self,
        title: String,
        subtitle: Option<String>,
        actions: Vec<AnyElement>,
        body: AnyElement,
        on_close: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let header = h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(title),
                    )
                    .children(
                        subtitle
                            .map(|s| div().text_xs().text_color(theme.muted_foreground).child(s)),
                    ),
            )
            .child(
                h_flex().flex_none().gap_1().children(actions).child(
                    Button::new("close-admin-panel")
                        .ghost()
                        .xsmall()
                        .label("✕")
                        .tooltip(t!("detail.close"))
                        .on_click(cx.listener(move |this, _, _, cx| on_close(this, cx))),
                ),
            );
        v_flex()
            .w(px(PANEL_WIDTH))
            .h_full()
            .flex_none()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id("admin-panel-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(body),
            )
            .into_any_element()
    }

    /// A section title with a small button on the right.
    fn titled(
        title: String,
        id: &'static str,
        label: String,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .justify_between()
            .items_end()
            .child(section_title(&title, cx))
            .child(
                Button::new(id)
                    .label(label)
                    .xsmall()
                    .outline()
                    .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx))),
            )
    }

    fn limit_rows(limits: &Limits, kinds: [LimitKind; 2], cx: &App) -> impl IntoElement {
        rows(
            kinds
                .into_iter()
                .map(|kind| {
                    let value = match limits.get(&kind) {
                        Some(n) => format::count(*n),
                        None => t!("limit.none").into(),
                    };
                    (limit_label(kind), text(value))
                })
                .collect(),
            cx,
        )
    }

    /// One permission as a bordered card: what it is about, the three
    /// patterns, and edit / remove buttons.
    fn permission_card(
        &self,
        ix: usize,
        heading: String,
        p: &Permission,
        fixed_user: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let edit = p.clone();
        let (vhost, user) = (p.vhost.clone(), p.user.clone());
        let pattern = |label: String, value: &str| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().min_w_0().child(show_pattern(value)))
        };
        v_flex()
            .p_3()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(heading),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new(("edit-permission", ix))
                                    .label(t!("admin.edit"))
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let fixed = match fixed_user {
                                            true => Fixed::User(edit.user.clone()),
                                            false => Fixed::Vhost(edit.vhost.clone()),
                                        };
                                        this.open_permission(fixed, Some(edit.clone()), window, cx)
                                    })),
                            )
                            .child(
                                Button::new(("remove-permission", ix))
                                    .label(t!("admin.remove"))
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let action = Action::ClearPermission {
                                            vhost: vhost.clone(),
                                            user: user.clone(),
                                        };
                                        this.confirm(action, window, cx)
                                    })),
                            ),
                    ),
            )
            .child(pattern(t!("permission.configure").into(), &p.configure))
            .child(pattern(t!("permission.write").into(), &p.write))
            .child(pattern(t!("permission.read").into(), &p.read))
            .into_any_element()
    }

    fn topic_card(&self, ix: usize, p: &TopicPermission, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let action = Action::ClearTopic {
            vhost: p.vhost.clone(),
            user: p.user.clone(),
            exchange: p.exchange.clone(),
        };
        v_flex()
            .p_3()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{}  ·  {}", p.exchange, p.vhost)),
                    )
                    .child(
                        Button::new(("remove-topic", ix))
                            .label(t!("admin.remove"))
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm(action.clone(), window, cx)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_4()
                    .text_sm()
                    .child(format!(
                        "{}: {}",
                        t!("permission.write"),
                        show_pattern(&p.write)
                    ))
                    .child(format!(
                        "{}: {}",
                        t!("permission.read"),
                        show_pattern(&p.read)
                    )),
            )
            .into_any_element()
    }

    fn render_user_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let user = self.user()?.clone();
        let data = self.data.as_ref()?;
        let own = self.own_user() == Some(user.name.as_str());
        let permissions: Vec<Permission> = data.permissions_of_user(&user.name).cloned().collect();
        let topics: Vec<TopicPermission> = data
            .topic_permissions_of_user(&user.name)
            .cloned()
            .collect();

        let yes_no = |value: bool| {
            text(if value {
                t!("common.yes")
            } else {
                t!("common.no")
            })
        };
        let tags = match user.tags.is_empty() {
            true => text(t!("user.no_tags")),
            false => h_flex()
                .gap_1()
                .justify_end()
                .flex_wrap()
                .children(
                    user.tags
                        .iter()
                        .map(|t| Tag::secondary().xsmall().child(t.clone())),
                )
                .into_any_element(),
        };
        let name = user.name.clone();
        let target = LimitTarget::User(user.name.clone());
        let body = v_flex()
            .gap_3()
            .child(section_title(&t!("detail.section.details"), cx))
            .child(rows(
                vec![
                    (t!("user.tags").into(), tags),
                    (t!("user.has_password").into(), yes_no(user.has_password)),
                ],
                cx,
            ))
            .child(Self::titled(
                t!("permission.section").into(),
                "add-permission",
                t!("admin.add").into(),
                {
                    let name = name.clone();
                    move |this, window, cx| {
                        this.open_permission(Fixed::User(name.clone()), None, window, cx)
                    }
                },
                cx,
            ))
            .child(match permissions.is_empty() {
                true => message(&t!("permission.none_for_user"), cx),
                false => v_flex()
                    .gap_2()
                    .children(
                        permissions
                            .iter()
                            .enumerate()
                            .map(|(ix, p)| self.permission_card(ix, p.vhost.clone(), p, true, cx)),
                    )
                    .into_any_element(),
            })
            .child(Self::titled(
                t!("topic.section").into(),
                "add-topic",
                t!("admin.add").into(),
                |this, window, cx| this.open_topic(window, cx),
                cx,
            ))
            .child(match topics.is_empty() {
                true => message(&t!("topic.none"), cx),
                false => v_flex()
                    .gap_2()
                    .children(
                        topics
                            .iter()
                            .enumerate()
                            .map(|(ix, p)| self.topic_card(ix, p, cx)),
                    )
                    .into_any_element(),
            })
            .child(Self::titled(
                t!("limit.section").into(),
                "edit-user-limits",
                t!("admin.edit").into(),
                move |this, window, cx| this.open_limits(target.clone(), window, cx),
                cx,
            ))
            .child(Self::limit_rows(&user.limits, LimitKind::USER, cx))
            .into_any_element();

        let delete = name.clone();
        let actions = vec![
            Button::new("edit-user")
                .label(t!("admin.edit"))
                .xsmall()
                .outline()
                .on_click(cx.listener(|this, _, window, cx| this.open_user_form(true, window, cx)))
                .into_any_element(),
            Button::new("delete-user")
                .label(t!("detail.delete"))
                .xsmall()
                .danger()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.confirm(Action::DeleteUser(delete.clone()), window, cx)
                }))
                .into_any_element(),
        ];
        let subtitle = own.then(|| t!("user.signed_in").to_string());
        Some(self.panel(
            user.name.clone(),
            subtitle,
            actions,
            body,
            |this, cx| {
                this.selected_user = None;
                this.users.update(cx, |t, cx| t.clear_selection(cx));
                cx.notify();
            },
            cx,
        ))
    }

    fn render_vhost_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let vhost = self.vhost()?.clone();
        let data = self.data.as_ref()?;
        let permissions: Vec<Permission> =
            data.permissions_in_vhost(&vhost.name).cloned().collect();
        let theme = cx.theme().clone();
        let yes_no = |value: bool| {
            text(if value {
                t!("common.yes")
            } else {
                t!("common.no")
            })
        };
        let dash = |s: &str| match s.is_empty() {
            true => "—".to_string(),
            false => s.to_string(),
        };
        let name = vhost.name.clone();
        let target = LimitTarget::Vhost(vhost.name.clone());
        let nodes = v_flex()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .children(vhost.nodes.iter().enumerate().map(|(ix, (node, state))| {
                let running = state == "running";
                let action = Action::RestartVhost {
                    vhost: name.clone(),
                    node: node.clone(),
                };
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .justify_between()
                    .text_sm()
                    .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                    .child(div().min_w_0().overflow_hidden().child(node.clone()))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(match running {
                                        true => theme.success,
                                        false => theme.danger,
                                    })
                                    .child(state.clone()),
                            )
                            .when(!running, |this| {
                                this.child(
                                    Button::new(("restart-vhost", ix))
                                        .label(t!("vhost.restart"))
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm(action.clone(), window, cx)
                                        })),
                                )
                            }),
                    )
            }));

        let body = v_flex()
            .gap_3()
            .child(h_flex().gap_2().child(stat(
                &t!("column.messages"),
                format::count(vhost.messages),
                cx,
            )))
            .child(section_title(&t!("detail.section.details"), cx))
            .child(rows(
                vec![
                    (
                        t!("vhost.description").into(),
                        text(dash(&vhost.description)),
                    ),
                    (t!("vhost.tags").into(), text(dash(&vhost.tags.join(", ")))),
                    (
                        t!("vhost.default_queue_type").into(),
                        text(dash(&vhost.default_queue_type)),
                    ),
                    (t!("vhost.tracing").into(), yes_no(vhost.tracing)),
                    (t!("vhost.protected").into(), yes_no(vhost.protected)),
                ],
                cx,
            ))
            .child(section_title(&t!("vhost.nodes"), cx))
            .child(nodes)
            .child(Self::titled(
                t!("permission.section").into(),
                "add-vhost-permission",
                t!("admin.add").into(),
                {
                    let name = name.clone();
                    move |this, window, cx| {
                        this.open_permission(Fixed::Vhost(name.clone()), None, window, cx)
                    }
                },
                cx,
            ))
            .child(match permissions.is_empty() {
                true => message(&t!("permission.none_in_vhost"), cx),
                false => v_flex()
                    .gap_2()
                    .children(
                        permissions
                            .iter()
                            .enumerate()
                            .map(|(ix, p)| self.permission_card(ix, p.user.clone(), p, false, cx)),
                    )
                    .into_any_element(),
            })
            .child(Self::titled(
                t!("limit.section").into(),
                "edit-vhost-limits",
                t!("admin.edit").into(),
                move |this, window, cx| this.open_limits(target.clone(), window, cx),
                cx,
            ))
            .child(Self::limit_rows(&vhost.limits, LimitKind::VHOST, cx))
            .into_any_element();

        let delete = name.clone();
        let actions = vec![
            Button::new("edit-vhost")
                .label(t!("admin.edit"))
                .xsmall()
                .outline()
                .on_click(cx.listener(|this, _, window, cx| this.open_vhost_form(true, window, cx)))
                .into_any_element(),
            Button::new("delete-vhost")
                .label(t!("detail.delete"))
                .xsmall()
                .danger()
                .disabled(vhost.protected)
                .tooltip(if vhost.protected {
                    t!("vhost.protected_tooltip")
                } else {
                    t!("vhost.delete_tooltip")
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.confirm(Action::DeleteVhost(delete.clone()), window, cx)
                }))
                .into_any_element(),
        ];
        let subtitle = (!vhost.description.is_empty()).then(|| vhost.description.clone());
        Some(self.panel(
            vhost.name.clone(),
            subtitle,
            actions,
            body,
            |this, cx| {
                this.selected_vhost = None;
                this.vhosts.update(cx, |t, cx| t.clear_selection(cx));
                cx.notify();
            },
            cx,
        ))
    }

    fn render_policy_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.policy()?.clone();
        let theme = cx.theme().clone();
        let definition = v_flex()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .children(p.definition.iter().enumerate().map(|(ix, (key, value))| {
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_3()
                    .justify_between()
                    .text_sm()
                    .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(key.clone()),
                    )
                    .child(div().min_w_0().text_right().child(value.clone()))
            }));
        let body = v_flex()
            .gap_3()
            .child(section_title(&t!("detail.section.details"), cx))
            .child(rows(
                vec![
                    (
                        t!("policy.kind_label").into(),
                        text(policy_kind_label(p.kind)),
                    ),
                    (t!("policy.pattern").into(), text(p.pattern.clone())),
                    (t!("policy.apply_to").into(), text(p.apply_to.clone())),
                    (t!("policy.priority").into(), text(p.priority.to_string())),
                ],
                cx,
            ))
            .child(section_title(&t!("policy.definition"), cx))
            .child(definition)
            .when(p.kind == PolicyKind::Operator, |this| {
                this.child(message(&t!("policy.kind.operator_hint"), cx))
            })
            .into_any_element();
        let action = Action::DeletePolicy {
            kind: p.kind,
            vhost: p.vhost.clone(),
            name: p.name.clone(),
        };
        let actions =
            vec![
                Button::new("edit-policy")
                    .label(t!("admin.edit"))
                    .xsmall()
                    .outline()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_policy_form(true, window, cx)),
                    )
                    .into_any_element(),
                Button::new("delete-policy")
                    .label(t!("detail.delete"))
                    .xsmall()
                    .danger()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm(action.clone(), window, cx)
                    }))
                    .into_any_element(),
            ];
        Some(self.panel(
            p.name.clone(),
            Some(t!("detail.vhost", vhost = p.vhost).to_string()),
            actions,
            body,
            |this, cx| {
                this.selected_policy = None;
                this.policy_table.update(cx, |t, cx| t.clear_selection(cx));
                cx.notify();
            },
            cx,
        ))
    }

    /// Cluster name, feature flags and deprecated features, one scrolling
    /// column.
    fn render_cluster(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(c) = self.cluster.clone() else {
            return message(&t!("admin.loading"), cx);
        };
        let theme = cx.theme().clone();
        let card = || v_flex().rounded_md().border_1().border_color(theme.border);
        let name = h_flex()
            .p_3()
            .gap_3()
            .justify_between()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("cluster.name")),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(c.cluster_name.clone()),
                    ),
            )
            .child(
                Button::new("rename-cluster")
                    .label(t!("cluster.rename"))
                    .xsmall()
                    .outline()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_cluster_name(window, cx)),
                    ),
            );

        let flags =
            card().children(c.feature_flags.iter().enumerate().map(|(ix, f)| {
                let action = Action::EnableFlag {
                    name: f.name.clone(),
                    experimental: f.experimental(),
                };
                let state = match f.state.as_str() {
                    "enabled" => Tag::success().xsmall().child(t!("flag.state.enabled")),
                    "disabled" => Tag::warning().xsmall().child(t!("flag.state.disabled")),
                    other => Tag::secondary().xsmall().child(other.to_string()),
                };
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .justify_between()
                    .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(h_flex().gap_2().text_sm().child(f.name.clone()).when(
                                f.experimental(),
                                |this| {
                                    this.child(Tag::secondary().xsmall().child(f.stability.clone()))
                                },
                            ))
                            .when(!f.description.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(f.description.clone()),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(state)
                            .when(f.can_enable(), |this| {
                                this.child(
                                    Button::new(("enable-flag", ix))
                                        .label(t!("flag.enable"))
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm(action.clone(), window, cx)
                                        })),
                                )
                            }),
                    )
            }));

        let deprecated = match c.deprecated_features.is_empty() {
            true => message(&t!("deprecated.none"), cx),
            false => card()
                .children(c.deprecated_features.iter().enumerate().map(|(ix, d)| {
                    let state = match d.state.as_str() {
                        "permitted" => Tag::secondary().xsmall().child(t!("deprecated.permitted")),
                        _ => Tag::secondary().xsmall().child(t!("deprecated.denied")),
                    };
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_3()
                        .justify_between()
                        .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().text_sm().child(d.name.clone()))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(d.phase.replace('_', " ")),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_2()
                                .when(d.in_use, |this| {
                                    this.child(
                                        Tag::danger().xsmall().child(t!("deprecated.in_use")),
                                    )
                                })
                                .child(state),
                        )
                }))
                .into_any_element(),
        };

        div()
            .id("cluster-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                h_flex().w_full().justify_center().child(
                    v_flex()
                        .w(px(760.))
                        .gap_3()
                        .pb_6()
                        .child(name)
                        .child(section_title(&t!("flag.section"), cx))
                        .child(help(&t!("flag.help"), cx))
                        .child(flags)
                        .child(section_title(&t!("deprecated.section"), cx))
                        .child(help(&t!("deprecated.help"), cx))
                        .child(deprecated),
                ),
            )
            .into_any_element()
    }
}

impl Render for AccessPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (table, panel) = match self.section {
            Section::Users => (
                DataTable::new(&self.users).stripe(false).into_any_element(),
                self.render_user_panel(cx),
            ),
            Section::Vhosts => (
                DataTable::new(&self.vhosts)
                    .stripe(false)
                    .into_any_element(),
                self.render_vhost_panel(cx),
            ),
            Section::Policies => (
                DataTable::new(&self.policy_table)
                    .stripe(false)
                    .into_any_element(),
                self.render_policy_panel(cx),
            ),
            Section::Cluster => (self.render_cluster(cx), None),
        };
        let error = self.error.clone().map(|e| {
            div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(t!("admin.load_failed", reason = e))
        });
        v_flex()
            .size_full()
            .gap_3()
            .child(self.render_toolbar(cx))
            .children(error)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(div().flex_1().min_w_0().h_full().child(table))
                    .children(panel),
            )
    }
}

/// A short muted explanation under a section title.
fn help(text: &str, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_string())
}

/// An empty pattern matches nothing; say so instead of showing a blank.
fn show_pattern(pattern: &str) -> String {
    match pattern {
        "" => t!("permission.nothing").into(),
        p => p.to_string(),
    }
}

// ------------------------------------------------------------ list rows

fn spec(key: &'static str, title: impl Into<String>, width: f32, numeric: bool) -> ColumnSpec {
    ColumnSpec {
        key,
        title: title.into(),
        width,
        numeric,
        sortable: true,
    }
}

fn limits_text(limits: &Limits) -> String {
    limits
        .iter()
        .map(|(kind, n)| format!("{} {}", limit_label(*kind), format::count(*n)))
        .collect::<Vec<_>>()
        .join(", ")
}

impl ListRow for UserInfo {
    fn columns() -> Vec<ColumnSpec> {
        vec![
            spec("name", t!("column.user"), 240., false),
            spec("tags", t!("user.tags"), 260., false),
            spec("password", t!("user.has_password"), 110., false),
            spec("limits", t!("limit.section"), 300., false),
        ]
    }

    fn cell(&self, col: usize) -> Cell {
        match col {
            0 => Cell::Text(self.name.clone()),
            1 => Cell::Muted(self.tags.join(", ")),
            2 => Cell::Muted(
                if self.has_password {
                    t!("common.yes")
                } else {
                    t!("common.no")
                }
                .into(),
            ),
            _ => Cell::Muted(limits_text(&self.limits)),
        }
    }

    fn compare(&self, other: &Self, col: usize) -> Ordering {
        match col {
            0 => self.name.cmp(&other.name),
            1 => self.tags.cmp(&other.tags),
            2 => self.has_password.cmp(&other.has_password),
            _ => self.limits.len().cmp(&other.limits.len()),
        }
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.tags.iter().any(|t| t.to_lowercase().contains(&query))
    }

    fn key(&self) -> String {
        self.name.clone()
    }

    fn empty_text() -> String {
        t!("admin.loading").into()
    }
}

impl ListRow for VhostInfo {
    fn columns() -> Vec<ColumnSpec> {
        vec![
            spec("name", t!("column.vhost"), 200., false),
            spec("description", t!("vhost.description"), 260., false),
            spec("type", t!("vhost.default_queue_type"), 180., false),
            spec("messages", t!("column.messages"), 110., true),
            spec("state", t!("column.state"), 110., false),
            spec("limits", t!("limit.section"), 260., false),
        ]
    }

    fn cell(&self, col: usize) -> Cell {
        match col {
            0 => Cell::Text(self.name.clone()),
            1 => Cell::Muted(self.description.clone()),
            2 => Cell::Muted(self.default_queue_type.clone()),
            3 => Cell::Number {
                text: format::count(self.messages),
                zero: self.messages == 0,
            },
            4 => Cell::State(vhost_state(self)),
            _ => Cell::Muted(limits_text(&self.limits)),
        }
    }

    fn compare(&self, other: &Self, col: usize) -> Ordering {
        match col {
            0 => self.name.cmp(&other.name),
            1 => self.description.cmp(&other.description),
            2 => self.default_queue_type.cmp(&other.default_queue_type),
            3 => self.messages.cmp(&other.messages),
            4 => vhost_state(self).cmp(&vhost_state(other)),
            _ => self.limits.len().cmp(&other.limits.len()),
        }
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.description.to_lowercase().contains(&query)
            || self.tags.iter().any(|t| t.to_lowercase().contains(&query))
    }

    fn key(&self) -> String {
        self.name.clone()
    }

    fn empty_text() -> String {
        t!("admin.loading").into()
    }
}

impl ListRow for PolicyInfo {
    fn columns() -> Vec<ColumnSpec> {
        vec![
            spec("name", t!("policy.name"), 200., false),
            spec("vhost", t!("column.vhost"), 130., false),
            spec("kind", t!("policy.kind_label"), 150., false),
            spec("pattern", t!("policy.pattern"), 180., false),
            spec("apply", t!("policy.apply_to"), 130., false),
            spec("priority", t!("policy.priority"), 90., true),
            spec("definition", t!("policy.definition"), 320., false),
        ]
    }

    fn cell(&self, col: usize) -> Cell {
        match col {
            0 => Cell::Text(self.name.clone()),
            1 => Cell::Muted(self.vhost.clone()),
            2 => Cell::Muted(policy_kind_label(self.kind)),
            3 => Cell::Muted(self.pattern.clone()),
            4 => Cell::Muted(self.apply_to.clone()),
            5 => Cell::Number {
                text: self.priority.to_string(),
                zero: self.priority == 0,
            },
            _ => Cell::Muted(
                self.definition
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        }
    }

    fn compare(&self, other: &Self, col: usize) -> Ordering {
        match col {
            0 => self.name.cmp(&other.name),
            1 => self.vhost.cmp(&other.vhost),
            2 => self.kind.cmp(&other.kind),
            3 => self.pattern.cmp(&other.pattern),
            4 => self.apply_to.cmp(&other.apply_to),
            5 => self.priority.cmp(&other.priority),
            _ => self.definition.cmp(&other.definition),
        }
    }

    fn matches(&self, query: &str) -> bool {
        PolicyInfo::matches(self, query)
    }

    fn key(&self) -> String {
        self.id()
    }

    fn empty_text() -> String {
        t!("policy.none").into()
    }
}

/// `running` when every node runs it, else the first other state
/// (`stopped`, …), which the state dot shows in red.
fn vhost_state(v: &VhostInfo) -> String {
    v.nodes
        .iter()
        .map(|(_, state)| state.clone())
        .find(|s| s != "running")
        .unwrap_or_else(|| "running".into())
}
