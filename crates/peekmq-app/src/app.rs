//! The main window: title bar with search, tabs, page content and status bar.

mod detail_panel;
mod new_queue;
mod queue_actions;

use std::time::Instant;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    status_bar::StatusBar,
    tab::{Tab, TabBar},
    table::{DataTable, TableEvent, TableState},
    theme::{Theme, ThemeMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{ConnectionProfile, CoreError, QueueDetail, QueueKey, Snapshot};

use crate::metrics::{self, Histories};
use crate::queue_table::QueueTable;
use crate::settings::{Appearance, Refresh, Settings};
use crate::{format, runtime};

const REPOSITORY_URL: &str = "https://github.com/umutyerebakmaz/peekmq";

actions!(peekmq, [FocusSearch, CloseDetail]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-f", FocusSearch, Some("PeekMq")),
        KeyBinding::new("cmd-f", FocusSearch, Some("PeekMq")),
        KeyBinding::new("escape", CloseDetail, Some("PeekMq")),
    ]);
    apply_appearance(Settings::default().appearance, None, cx);
}

fn apply_appearance(appearance: Appearance, window: Option<&mut Window>, cx: &mut App) {
    let mode = match appearance {
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    Theme::change(mode, window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Queues,
    Exchanges,
    Connections,
    Channels,
    Settings,
    About,
}

impl Page {
    const ALL: [Self; 6] = [
        Self::Queues,
        Self::Exchanges,
        Self::Connections,
        Self::Channels,
        Self::Settings,
        Self::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Queues => "Queues",
            Self::Exchanges => "Exchanges",
            Self::Connections => "Connections",
            Self::Channels => "Channels",
            Self::Settings => "Settings",
            Self::About => "About",
        }
    }

    fn available(self) -> bool {
        !matches!(self, Self::Exchanges | Self::Connections | Self::Channels)
    }
}

enum Link {
    Disconnected,
    Connecting,
    Live,
    /// A poll failed. Earlier data, if any, stays on screen.
    Failed(String),
}

/// What the detail panel shows for the selected queue.
enum DetailState {
    Loading,
    Ready(Box<QueueDetail>),
    Failed(String),
    /// The queue was deleted while selected.
    Missing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Overview,
    Consumers,
    Bindings,
}

pub struct PeekMq {
    url: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    search: Entity<InputState>,
    table: Entity<TableState<QueueTable>>,
    page: Page,
    settings: Settings,
    link: Link,
    profile: Option<ConnectionProfile>,
    snapshot: Option<Snapshot>,
    histories: Histories,
    connected_at: Instant,
    last_poll: Option<Instant>,
    selected: Option<QueueKey>,
    detail: DetailState,
    detail_tab: DetailTab,
    _poll: Option<Task<()>>,
    _detail_load: Option<Task<()>>,
    _form_events: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl PeekMq {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let defaults = ConnectionProfile::local_default();
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://localhost:15672")
                .default_value(defaults.url)
        });
        let username = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Username")
                .default_value(defaults.username)
        });
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Password")
                .default_value(defaults.password)
                .masked(true)
        });
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search queues and vhosts"));
        let table = cx.new(|cx| TableState::new(QueueTable::default(), window, cx));

        let search_events = cx.subscribe(&search, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().to_string();
                this.table.update(cx, |table, cx| {
                    table.delegate_mut().set_query(query);
                    table.refresh(cx);
                    cx.notify();
                });
                this.page = Page::Queues;
                cx.notify();
            }
        });

        let table_events = cx.subscribe(&table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event {
                // Group rows are not queues: clicking one only toggles it.
                if let Some(key) = table.read(cx).delegate().queue_key_at(*row) {
                    this.select_queue(key, cx);
                }
            }
        });

        Self {
            url,
            username,
            password,
            search,
            table,
            page: Page::Queues,
            settings: Settings::default(),
            link: Link::Disconnected,
            profile: None,
            snapshot: None,
            histories: Histories::default(),
            connected_at: Instant::now(),
            last_poll: None,
            selected: None,
            detail: DetailState::Loading,
            detail_tab: DetailTab::Overview,
            _poll: None,
            _detail_load: None,
            _form_events: None,
            _subscriptions: vec![search_events, table_events],
        }
    }

    fn select_queue(&mut self, key: QueueKey, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&key) {
            return;
        }
        self.selected = Some(key);
        self.detail = DetailState::Loading;
        self.load_detail(cx);
        cx.notify();
    }

    fn close_detail(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self._detail_load = None;
        self.table.update(cx, |table, cx| table.clear_selection(cx));
        cx.notify();
    }

    /// (Re)reads the selected queue. Called on selection and after every poll.
    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        self._detail_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let handle = runtime()
                .spawn(async move { peekmq_core::load_queue_detail(&profile, &request).await });
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key) {
                    return; // the selection moved on while loading
                }
                this.detail = match result {
                    Ok(Ok(detail)) => DetailState::Ready(Box::new(detail)),
                    // Keep showing the last good data on a transient error.
                    Ok(Err(err)) => match this.detail {
                        DetailState::Ready(_) => return,
                        _ => DetailState::Failed(err.to_string()),
                    },
                    Err(join) => DetailState::Failed(format!("background task failed: {join}")),
                };
                cx.notify();
            });
        }));
    }

    fn form_profile(&self, cx: &App) -> ConnectionProfile {
        ConnectionProfile {
            url: self.url.read(cx).value().to_string(),
            username: self.username.read(cx).value().to_string(),
            password: self.password.read(cx).value().to_string(),
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.profile = Some(self.form_profile(cx));
        self.snapshot = None;
        self.histories.clear();
        self.connected_at = Instant::now();
        self.link = Link::Connecting;
        self.start_polling(cx);
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        self._poll = None;
        self.profile = None;
        self.snapshot = None;
        self.histories.clear();
        self.last_poll = None;
        self.selected = None;
        self._detail_load = None;
        self.link = Link::Disconnected;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().clear();
            table.refresh(cx);
        });
        cx.notify();
    }

    /// Polls now, then every `settings.refresh` until replaced or dropped.
    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        cx.notify();
        // Replacing the task drops (cancels) the previous loop.
        self._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let request = profile.clone();
                let handle =
                    runtime().spawn(async move { peekmq_core::load_snapshot(&request).await });
                let result = match handle.await {
                    Ok(result) => result,
                    Err(join) => Err(CoreError::Http(format!("background task failed: {join}"))),
                };
                let Ok(next) = this.update(cx, |this, cx| {
                    this.apply(result, cx);
                    this.settings.refresh.interval()
                }) else {
                    break; // the window is gone
                };
                match next {
                    Some(interval) => cx.background_executor().timer(interval).await,
                    None => break,
                }
            }
        }));
    }

    fn apply(&mut self, result: Result<Snapshot, CoreError>, cx: &mut Context<Self>) {
        self.last_poll = Some(Instant::now());
        match result {
            Ok(snapshot) => {
                let at = self.connected_at.elapsed().as_secs_f64();
                self.histories.record(at, &snapshot.cluster);
                let queues = snapshot.queues.clone();
                let selected = self.selected.clone();
                let still_listed = self.table.update(cx, |table, cx| {
                    table.delegate_mut().set_queues(queues);
                    table.refresh(cx);
                    // Rows move when data changes: keep the highlight on the same queue.
                    let row = selected.as_ref().and_then(|k| table.delegate().row_of(k));
                    if let Some(row) = row {
                        table.set_selected_row(row, cx);
                    }
                    cx.notify();
                    row.is_some()
                });
                if let Some(key) = &self.selected {
                    let exists = still_listed
                        || snapshot
                            .queues
                            .iter()
                            .any(|q| q.vhost == key.vhost && q.name == key.name);
                    if exists {
                        self.load_detail(cx);
                    } else {
                        self.detail = DetailState::Missing;
                    }
                }
                self.snapshot = Some(snapshot);
                self.link = Link::Live;
            }
            Err(err) => self.link = Link::Failed(err.to_string()),
        }
        cx.notify();
    }

    fn set_refresh(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        self.settings.refresh = refresh;
        if self.profile.is_some() {
            self.start_polling(cx);
        }
        cx.notify();
    }

    fn set_appearance(
        &mut self,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.appearance = appearance;
        apply_appearance(appearance, Some(window), cx);
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let address = self
            .profile
            .as_ref()
            .map(|p| format!("{}@{}", p.username, p.display_address()));
        TitleBar::new().child(
            h_flex()
                .w_full()
                .pr_2()
                .gap_3()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("PeekMQ"),
                )
                .child(
                    div().w(px(380.)).child(
                        Input::new(&self.search)
                            .small()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).small())
                            .suffix(Kbd::label("Ctrl F"))
                            .aria_label("Search queues"),
                    ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(address.unwrap_or_else(|| "Not connected".into())),
                ),
        )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = Page::ALL.iter().position(|p| *p == self.page).unwrap_or(0);
        let view = cx.entity().downgrade();
        TabBar::new("pages")
            .underline()
            .small()
            .px_2()
            .selected_index(selected)
            .on_click(move |ix: &usize, _, cx| {
                let page = Page::ALL[*ix];
                if page.available() {
                    let _ = view.update(cx, |this, cx| {
                        this.page = page;
                        cx.notify();
                    });
                }
            })
            .children(
                Page::ALL
                    .into_iter()
                    .map(|page| Tab::new().label(page.label()).disabled(!page.available())),
            )
    }

    fn render_connect_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let connecting = matches!(self.link, Link::Connecting);
        let error = match &self.link {
            Link::Failed(err) => Some(err.clone()),
            _ => None,
        };
        h_flex().size_full().justify_center().child(
            v_flex()
                .w(px(420.))
                .gap_3()
                .p_6()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary.opacity(0.4))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Connect to RabbitMQ"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("PeekMQ reads the broker through the Management HTTP API."),
                )
                .child(labeled(
                    "Management address",
                    Input::new(&self.url).aria_label("Management address"),
                ))
                .child(labeled(
                    "Username",
                    Input::new(&self.username).aria_label("Username"),
                ))
                .child(labeled(
                    "Password",
                    Input::new(&self.password)
                        .mask_toggle()
                        .aria_label("Password"),
                ))
                .children(error.map(|err| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(format!("Connection failed: {err}"))
                }))
                .child(
                    Button::new("connect")
                        .primary()
                        .label(if connecting { "Connecting" } else { "Connect" })
                        .loading(connecting)
                        .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                ),
        )
    }

    fn render_queues(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.snapshot.is_none() {
            return self.render_connect_form(cx).into_any_element();
        }
        let panel = self.render_detail_panel(cx);
        v_flex()
            .size_full()
            .gap_3()
            .child(metrics::cards(&self.histories, cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("new-queue")
                        .label("New queue")
                        .small()
                        .primary()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_new_queue(window, cx)),
                        ),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(DataTable::new(&self.table).stripe(false)),
                    )
                    .children(panel),
            )
            .into_any_element()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let appearance = self.settings.appearance;
        let refresh = self.settings.refresh;
        v_flex()
            .max_w(px(640.))
            .gap_6()
            .child(section(
                "Appearance",
                "Light or dark theme for the whole window.",
                h_flex()
                    .gap_2()
                    .children(Appearance::ALL.into_iter().map(|a| {
                        Button::new(a.label())
                            .label(a.label())
                            .small()
                            .outline()
                            .selected(a == appearance)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_appearance(a, window, cx)
                            }))
                    })),
                cx,
            ))
            .child(section(
                "Refresh interval",
                "How often queues and rates are read from the broker while connected.",
                h_flex().gap_2().children(Refresh::ALL.into_iter().map(|r| {
                    Button::new(r.label())
                        .label(r.label())
                        .small()
                        .outline()
                        .selected(r == refresh)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_refresh(r, cx)))
                })),
                cx,
            ))
            .child(section(
                "Connection",
                "Close the connection and go back to the connect form.",
                Button::new("disconnect")
                    .label("Disconnect")
                    .small()
                    .outline()
                    .disabled(self.profile.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.disconnect(cx))),
                cx,
            ))
    }

    fn render_about(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        let facts = [
            ("Version", env!("CARGO_PKG_VERSION").to_string()),
            ("License", "Apache License 2.0".to_string()),
            ("Copyright", "© 2026 Umut Yerebakmaz".to_string()),
            ("Built with", "Rust and GPUI Kit".to_string()),
        ];

        h_flex().size_full().justify_center().child(
            v_flex()
                .w(px(460.))
                .pt_10()
                .gap_6()
                .items_center()
                // Identity
                .child(
                    div()
                        .size(px(64.))
                        .rounded_2xl()
                        .bg(theme.primary)
                        .text_color(theme.primary_foreground)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .child("P"),
                )
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("PeekMQ"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(version),
                        )
                        .child(
                            div()
                                .pt_2()
                                .text_center()
                                .child("An open-source, native desktop client for RabbitMQ."),
                        ),
                )
                // Facts
                .child(
                    v_flex()
                        .w_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .children(facts.into_iter().enumerate().map(|(ix, (label, value))| {
                            h_flex()
                                .px_4()
                                .py_2p5()
                                .justify_between()
                                .text_sm()
                                .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                                .child(div().text_color(theme.muted_foreground).child(label))
                                .child(value)
                        })),
                )
                // Links
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("repository")
                                .label("Source code")
                                .small()
                                .primary()
                                .on_click(|_, _, cx| cx.open_url(REPOSITORY_URL)),
                        )
                        .child(
                            Button::new("issues")
                                .label("Report an issue")
                                .small()
                                .outline()
                                .on_click(|_, _, cx| {
                                    cx.open_url(&format!("{REPOSITORY_URL}/issues/new"))
                                }),
                        )
                        .child(
                            Button::new("license")
                                .label("License")
                                .small()
                                .outline()
                                .on_click(|_, _, cx| {
                                    cx.open_url(&format!("{REPOSITORY_URL}/blob/main/LICENSE"))
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child(
                            "RabbitMQ is a trademark of Broadcom Inc. PeekMQ is an independent \
                             project and is not affiliated with or endorsed by Broadcom.",
                        ),
                ),
        )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (dot, text) = match (&self.link, &self.snapshot) {
            (Link::Disconnected, _) => (theme.muted_foreground, "Not connected".to_string()),
            (Link::Connecting, _) => (theme.warning, "Connecting…".to_string()),
            (Link::Live, Some(s)) => (theme.success, format!("Cluster {}", s.cluster.cluster_name)),
            (Link::Live, None) => (theme.success, "Connected".to_string()),
            (Link::Failed(err), _) => (theme.danger, format!("Connection problem: {err}")),
        };

        let counts = self.snapshot.as_ref().map(|s| {
            let c = &s.cluster;
            let shown = self.table.read(cx).delegate().visible_queue_count();
            let queues = if shown as u64 == c.queues {
                format!("Queues {}", format::count(c.queues))
            } else {
                format!(
                    "Queues {} of {}",
                    format::count(shown as u64),
                    format::count(c.queues)
                )
            };
            format!(
                "{queues}   Connections {}   Channels {}   Consumers {}",
                format::count(c.connections),
                format::count(c.channels),
                format::count(c.consumers)
            )
        });

        let refresh = match self.settings.refresh.interval() {
            Some(_) => format!("Refresh every {}", self.settings.refresh.label()),
            None => "Refresh paused".to_string(),
        };
        let versions = self.snapshot.as_ref().map(|s| {
            format!(
                "RabbitMQ {}   Erlang {}",
                s.cluster.rabbitmq_version, s.cluster.erlang_version
            )
        });

        StatusBar::new()
            .left(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(7.)).rounded_full().bg(dot))
                    .child(text),
            )
            .left(div().children(counts))
            .right(div().children(versions))
            .right(div().child(refresh))
    }
}

fn labeled(label: &'static str, input: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(input)
}

fn section(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description),
        )
        .child(control)
}

impl Render for PeekMq {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.page {
            Page::Queues => self.render_queues(cx),
            Page::Settings => self.render_settings(cx).into_any_element(),
            Page::About => self.render_about(cx).into_any_element(),
            Page::Exchanges | Page::Connections | Page::Channels => div().into_any_element(),
        };

        v_flex()
            .id("peekmq")
            .key_context("PeekMq")
            .on_action(cx.listener(|this, _: &CloseDetail, _, cx| {
                if this.selected.is_some() {
                    this.close_detail(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.page = Page::Queues;
                this.search.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
                cx.notify();
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_title_bar(cx))
            .child(self.render_tabs(cx))
            .child(div().flex_1().min_h_0().p_3().child(content))
            .child(self.render_status_bar(cx))
    }
}
