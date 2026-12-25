//! The main window: title bar with search, tabs, page content and status bar.

mod access;
mod access_forms;
mod binding_form;
mod clients;
mod close_connection;
mod connect_form;
mod dead_letters;
mod detail_panel;
mod exchanges;
mod form;
mod message_filter;
mod message_view;
mod messages;
mod move_form;
mod new_exchange;
mod new_queue;
mod overview;
mod publish_form;
mod queue_actions;
mod queue_charts;
mod replicas;
mod resend_form;
mod routing;
mod save_file;
mod servers;
mod split;

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, TitleBar,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    menu::{DropdownMenu as _, PopupMenuItem},
    status_bar::StatusBar,
    tab::{Tab, TabBar},
    table::{DataTable, TableEvent, TableState},
    theme::{Theme, ThemeMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    ChannelDetail, ConnectionDetail, ConnectionProfile, CoreError, DestinationKind, ExchangeKey,
    NodeKind, QueueDetail, QueueKey, Snapshot, SnapshotExtras,
};

use access::AccessPage;
use clients::{ChannelTable, ClientKind, ConnectionTable, Loaded};
use connect_form::PendingSave;
use dead_letters::DeadLettersPage;
use exchanges::ExchangeDetailState;
use message_filter::MessageFilter;
use message_view::MessageView;
use queue_charts::QueueCharts;
use replicas::ReplicasState;
use routing::{OpenNode, RoutingPage};

use crate::client_tables::ListTable;
use crate::exchange_table::ExchangeTable;
use crate::i18n::Language;
use crate::metrics::MetricCards;
use crate::queue_table::{Col, QueueTable};
use crate::settings::{Appearance, ChartRange, Refresh};
use crate::store::Store;
use crate::{error_text, format, runtime};
use rust_i18n::t;

const REPOSITORY_URL: &str = "https://github.com/umutyerebakmaz/peekmq";

/// The app icon for the title bar and About; the window and taskbar icon
/// comes from the platform (see build.rs and main.rs).
const ICON_SMALL: &[u8] = include_bytes!("../resources/peekmq-64.png");
const ICON_LARGE: &[u8] = include_bytes!("../resources/peekmq.png");

fn app_icon(png: &'static [u8]) -> Img {
    // GPUI caches images by content hash, so a fresh `Image` per frame is cheap
    // to look up; the bytes are copied once per render, which is small.
    img(std::sync::Arc::new(Image::from_bytes(
        ImageFormat::Png,
        png.to_vec(),
    )))
}

actions!(peekmq, [FocusSearch, CloseDetail]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-f", FocusSearch, Some("PeekMq")),
        KeyBinding::new("cmd-f", FocusSearch, Some("PeekMq")),
        KeyBinding::new("escape", CloseDetail, Some("PeekMq")),
    ]);
    let store = Store::load();
    store.settings.language().apply();
    apply_appearance(store.settings.appearance, None, cx);
    cx.set_global(store);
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
    Overview,
    Queues,
    Exchanges,
    Routing,
    DeadLetters,
    Connections,
    Channels,
    Admin,
    Settings,
    About,
}

impl Page {
    const ALL: [Self; 10] = [
        Self::Overview,
        Self::Queues,
        Self::Exchanges,
        Self::Routing,
        Self::DeadLetters,
        Self::Connections,
        Self::Channels,
        Self::Admin,
        Self::Settings,
        Self::About,
    ];

    fn label(self) -> String {
        match self {
            Self::Overview => t!("page.overview"),
            Self::Queues => t!("page.queues"),
            Self::Exchanges => t!("page.exchanges"),
            Self::Routing => t!("page.routing"),
            Self::DeadLetters => t!("page.dead_letters"),
            Self::Connections => t!("page.connections"),
            Self::Channels => t!("page.channels"),
            Self::Admin => t!("page.admin"),
            Self::Settings => t!("page.settings"),
            Self::About => t!("page.about"),
        }
        .into()
    }

    /// Pages that show a list the search box filters.
    fn is_list(self) -> bool {
        matches!(
            self,
            Self::Queues
                | Self::Exchanges
                | Self::Routing
                | Self::Connections
                | Self::Channels
                | Self::Admin
        )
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
    Messages,
    Consumers,
    Bindings,
    /// Quorum queues and streams only.
    Replicas,
}

/// The Messages tab: what the last read (stream peek or "Get messages")
/// returned.
enum MessagesState {
    Idle,
    Loading,
    Ready(Vec<Rc<MessageView>>),
    /// A live tap is running: copies of new messages, newest first.
    /// `received` counts every copy, including ones no longer kept.
    Live {
        messages: Vec<Rc<MessageView>>,
        received: usize,
        bindings: usize,
        /// Messages sent straight to the queue are copied too (firehose).
        direct: bool,
    },
    Failed(String),
}

/// Where a stream peek starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PeekFrom {
    First,
    Last,
    Offset,
}

/// Emitted by a dialog's form when it is done: the dialog closes and the
/// message shows as a notification.
pub struct FormDone {
    pub message: String,
    pub warning: bool,
}

impl FormDone {
    pub fn success(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            warning: false,
        }
    }

    pub fn warning(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            warning: true,
        }
    }
}

pub struct PeekMq {
    url: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    /// Where AMQP is, when not next to the Management API.
    amqp: Entity<InputState>,
    /// The label a saved connection gets.
    connection_name: Entity<InputState>,
    save_connection: bool,
    save_password: bool,
    pending_save: Option<PendingSave>,
    /// What to do next, under the form (a password the keychain lost).
    connect_note: Option<String>,
    _password_load: Option<Task<()>>,
    /// Servers reached since PeekMQ started, for the server menu.
    opened: Vec<ConnectionProfile>,
    search: Entity<InputState>,
    table: Entity<TableState<QueueTable>>,
    exchange_table: Entity<TableState<ExchangeTable>>,
    connection_table: Entity<ConnectionTable>,
    channel_table: Entity<ChannelTable>,
    access: Entity<AccessPage>,
    dead_letters: Entity<DeadLettersPage>,
    routing: Entity<RoutingPage>,
    page: Page,
    /// Preferences and saved connections, written to disk on every change.
    store: Store,
    /// Why the last write failed; shown on the settings page.
    store_error: Option<String>,
    /// Waits for the panel's edge to rest before saving its width.
    _panel_save: Option<Task<()>>,
    /// The window's width at the last render.
    viewport_width: f32,
    link: Link,
    profile: Option<ConnectionProfile>,
    snapshot: Option<Snapshot>,
    metric_cards: Entity<MetricCards>,
    /// When the data on screen was read.
    last_data: Option<Instant>,
    selected: Option<QueueKey>,
    detail: DetailState,
    detail_tab: DetailTab,
    queue_charts: Entity<QueueCharts>,
    replicas: ReplicasState,
    _replicas_load: Option<Task<()>>,
    selected_exchange: Option<ExchangeKey>,
    exchange_detail: ExchangeDetailState,
    _exchange_load: Option<Task<()>>,
    selected_connection: Option<String>,
    connection_detail: Loaded<ConnectionDetail>,
    _connection_load: Option<Task<()>>,
    selected_channel: Option<String>,
    channel_detail: Loaded<ChannelDetail>,
    _channel_load: Option<Task<()>>,
    messages: MessagesState,
    /// Searches the messages on screen.
    message_filter: Entity<MessageFilter>,
    /// How many messages "Get messages" reads.
    get_count: Entity<InputState>,
    peek_from: PeekFrom,
    /// Watch live also shows messages sent straight to the queue.
    tap_direct: bool,
    /// The offset a stream peek starts at, for [`PeekFrom::Offset`].
    peek_offset: Entity<InputState>,
    _messages_load: Option<Task<()>>,
    /// The detail panel's scroll position, kept at the top for live messages.
    detail_scroll: ScrollHandle,
    _poll: Option<Task<()>>,
    _detail_load: Option<Task<()>>,
    _form_events: Option<Subscription>,
    /// Redraws the age of stale data every second.
    _age_ticker: Task<()>,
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
                .placeholder(t!("connect.username"))
                .default_value(defaults.username)
        });
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("connect.password"))
                .default_value(defaults.password)
                .masked(true)
        });
        let amqp =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("connect.amqp_placeholder")));
        let connection_name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("connect.name_placeholder")));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("search.placeholder")));
        let table = cx.new(|cx| TableState::new(QueueTable::default(), window, cx));
        let exchange_table = cx.new(|cx| TableState::new(ExchangeTable::default(), window, cx));
        let connection_table = cx.new(|cx| TableState::new(ListTable::default(), window, cx));
        let channel_table = cx.new(|cx| TableState::new(ListTable::default(), window, cx));
        let access = cx.new(|cx| AccessPage::new(window, cx));
        let routing = cx.new(|_| RoutingPage::new());
        cx.subscribe(&routing, |this, _, node: &OpenNode, cx| {
            let kind = match node.kind {
                NodeKind::Queue => DestinationKind::Queue,
                NodeKind::Exchange => DestinationKind::Exchange,
            };
            this.page = Page::Exchanges;
            this.go_to(node.vhost.clone(), node.name.clone(), kind, cx);
        })
        .detach();
        let dead_letters = cx.new(|cx| DeadLettersPage::new(window, cx));
        let get_count = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("5")
                .validate(|text, _| text.chars().all(|c| c.is_ascii_digit()))
        });

        let peek_offset = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("0")
                .validate(|text, _| text.chars().all(|c| c.is_ascii_digit()))
        });

        let message_filter = cx.new(|cx| MessageFilter::new(window, cx));
        cx.observe(&message_filter, |_, _, cx| cx.notify()).detach();

        // Enter in any field of the connect form connects.
        let connect_events = [&url, &username, &password, &amqp, &connection_name].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && !matches!(this.link, Link::Connecting)
                {
                    this.connect(window, cx);
                }
            })
        });

        let search_events = cx.subscribe(&search, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().to_string();
                this.table.update(cx, |table, cx| {
                    table.delegate_mut().set_query(query.clone());
                    table.refresh(cx);
                    cx.notify();
                });
                this.exchange_table.update(cx, |table, cx| {
                    table.delegate_mut().set_query(query.clone());
                    table.refresh(cx);
                    cx.notify();
                });
                this.connection_table.update(cx, |table, cx| {
                    table.delegate_mut().set_query(query.clone());
                    table.refresh(cx);
                    cx.notify();
                });
                this.channel_table.update(cx, |table, cx| {
                    table.delegate_mut().set_query(query.clone());
                    table.refresh(cx);
                    cx.notify();
                });
                this.routing
                    .update(cx, |page, cx| page.set_query(query.clone(), cx));
                this.access
                    .update(cx, |access, cx| access.set_query(query, cx));
                // Search filters the list on screen; elsewhere it shows queues.
                if !this.page.is_list() {
                    this.page = Page::Queues;
                }
                cx.notify();
            }
        });

        let table_events = cx.subscribe(&table, |this, table, event, cx| {
            if let TableEvent::ColumnWidthsChanged(widths) = event {
                table.update(cx, |table, cx| {
                    table.delegate_mut().keep_widths(widths);
                    table.refresh(cx);
                    cx.notify();
                });
            }
            if let TableEvent::SelectRow(row) = event {
                // Group rows are not queues: clicking one only toggles it.
                if let Some(key) = table.read(cx).delegate().queue_key_at(*row) {
                    this.select_queue(key, cx);
                }
            }
        });

        let exchange_events = cx.subscribe(&exchange_table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(key) = table.read(cx).delegate().key_at(*row)
            {
                this.select_exchange(key, cx);
            }
        });

        let connection_events = cx.subscribe(&connection_table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(name) = table.read(cx).delegate().key_at(*row)
            {
                this.select_connection(name, cx);
            }
        });
        let channel_events = cx.subscribe(&channel_table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(name) = table.read(cx).delegate().key_at(*row)
            {
                this.select_channel(name, cx);
            }
        });

        let age_ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let ticked = this.update(cx, |this: &mut Self, cx| {
                    if this.stale_age().is_some() {
                        cx.notify();
                    }
                });
                if ticked.is_err() {
                    break; // the window is gone
                }
            }
        });

        let store = cx.global::<Store>().clone();
        table.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_hidden(&store.settings.hidden_columns);
            table.refresh(cx);
        });
        let charts_app = cx.weak_entity();
        let queue_charts = cx.new(|_| QueueCharts::new(charts_app, store.settings.chart_range));

        Self {
            url,
            username,
            password,
            amqp,
            connection_name,
            save_connection: false,
            save_password: true,
            pending_save: None,
            connect_note: None,
            _password_load: None,
            opened: Vec::new(),
            search,
            table,
            exchange_table,
            connection_table,
            channel_table,
            access,
            dead_letters,
            routing,
            page: Page::Queues,
            store,
            store_error: None,
            _panel_save: None,
            viewport_width: 0.,
            link: Link::Disconnected,
            profile: None,
            snapshot: None,
            metric_cards: cx.new(|_| MetricCards::new()),
            last_data: None,
            selected: None,
            detail: DetailState::Loading,
            detail_tab: DetailTab::Overview,
            queue_charts,
            replicas: ReplicasState::Idle,
            _replicas_load: None,
            selected_exchange: None,
            exchange_detail: ExchangeDetailState::Loading,
            _exchange_load: None,
            selected_connection: None,
            connection_detail: Loaded::Loading,
            _connection_load: None,
            selected_channel: None,
            channel_detail: Loaded::Loading,
            _channel_load: None,
            messages: MessagesState::Idle,
            message_filter,
            get_count,
            peek_from: PeekFrom::First,
            tap_direct: false,
            peek_offset,
            _messages_load: None,
            detail_scroll: ScrollHandle::new(),
            _poll: None,
            _detail_load: None,
            _form_events: None,
            _age_ticker: age_ticker,
            _subscriptions: [
                search_events,
                table_events,
                exchange_events,
                connection_events,
                channel_events,
            ]
            .into_iter()
            .chain(connect_events)
            .collect(),
        }
    }

    fn select_queue(&mut self, key: QueueKey, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&key) {
            return;
        }
        let source = self.profile.clone().map(|p| (p, key.clone()));
        self.queue_charts
            .update(cx, |charts, _| charts.set_queue(source));
        self.selected = Some(key);
        self.detail = DetailState::Loading;
        self.replicas = ReplicasState::Idle;
        self._replicas_load = None;
        self.messages = MessagesState::Idle;
        self._messages_load = None;
        self.load_detail(cx);
        cx.notify();
    }

    fn close_detail(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.queue_charts
            .update(cx, |charts, _| charts.set_queue(None));
        self.messages = MessagesState::Idle;
        self._messages_load = None;
        self._detail_load = None;
        self.table.update(cx, |table, cx| table.clear_selection(cx));
        cx.notify();
    }

    /// (Re)reads the selected queue. Called on selection and after every poll.
    fn load_detail(&mut self, cx: &mut Context<Self>) {
        self.load_replicas(cx);
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        let history_secs = self.store.settings.chart_range.secs();
        self._detail_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let handle = runtime().spawn(async move {
                peekmq_core::load_queue_detail(&profile, &request, history_secs).await
            });
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key) {
                    return; // the selection moved on while loading
                }
                this.detail = match result {
                    Ok(Ok(detail)) => {
                        let history = detail.history.clone();
                        let paused = this.store.settings.refresh.interval().is_none();
                        this.queue_charts
                            .update(cx, |charts, cx| charts.set_history(history, paused, cx));
                        DetailState::Ready(Box::new(detail))
                    }
                    // Keep showing the last good data on a transient error.
                    Ok(Err(err)) => match this.detail {
                        DetailState::Ready(_) => return,
                        _ => DetailState::Failed(error_text(&err)),
                    },
                    Err(join) => DetailState::Failed(t!("error.task", reason = join).into()),
                };
                cx.notify();
            });
        }));
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        self._poll = None;
        self.pending_save = None;
        self.connect_note = None;
        self._password_load = None;
        self.profile = None;
        self.snapshot = None;
        self.metric_cards
            .update(cx, |cards, cx| cards.set_profile(None, cx));
        self.last_data = None;
        self.selected = None;
        self.queue_charts
            .update(cx, |charts, _| charts.set_queue(None));
        self._detail_load = None;
        self.messages = MessagesState::Idle;
        self._messages_load = None;
        self.selected_exchange = None;
        self._exchange_load = None;
        self.selected_connection = None;
        self._connection_load = None;
        self.selected_channel = None;
        self._channel_load = None;
        self.link = Link::Disconnected;
        self.access
            .update(cx, |access, cx| access.set_profile(None, cx));
        self.dead_letters
            .update(cx, |page, cx| page.set_profile(None, cx));
        self.routing
            .update(cx, |page, cx| page.set_profile(None, cx));
        self.connection_table.update(cx, |table, cx| {
            table.delegate_mut().clear();
            table.refresh(cx);
        });
        self.channel_table.update(cx, |table, cx| {
            table.delegate_mut().clear();
            table.refresh(cx);
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().clear();
            table.refresh(cx);
        });
        self.exchange_table.update(cx, |table, cx| {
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
        let mut extras = self.snapshot_extras();
        // Replacing the task drops (cancels) the previous loop.
        self._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let request = profile.clone();
                let handle = runtime()
                    .spawn(async move { peekmq_core::load_snapshot_with(&request, extras).await });
                let result = match handle.await {
                    Ok(result) => result,
                    Err(join) => Err(CoreError::Http(t!("error.task", reason = join).into())),
                };
                let Ok((next, page_extras)) = this.update(cx, |this, cx| {
                    this.apply(result, cx);
                    (
                        this.store.settings.refresh.interval(),
                        this.snapshot_extras(),
                    )
                }) else {
                    break; // the window is gone
                };
                extras = page_extras;
                match next {
                    Some(interval) => cx.background_executor().timer(interval).await,
                    None => break,
                }
            }
        }));
    }

    /// Connections and channels are only read while their page shows.
    fn snapshot_extras(&self) -> SnapshotExtras {
        SnapshotExtras {
            connections: self.page == Page::Connections,
            channels: self.page == Page::Channels,
            overview: self.page == Page::Overview,
        }
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        let refresh = page != self.page
            && matches!(page, Page::Overview | Page::Connections | Page::Channels);
        if page == Page::Admin && self.page != Page::Admin {
            self.access.update(cx, |access, cx| access.load(cx));
        }
        if page == Page::DeadLetters && self.page != Page::DeadLetters {
            self.dead_letters.update(cx, |page, cx| page.load(cx));
        }
        if page == Page::Routing && self.page != Page::Routing {
            self.routing.update(cx, |page, cx| page.load(cx));
        }
        self.page = page;
        if refresh {
            // Read that page's list now instead of at the next tick.
            self.start_polling(cx);
        }
        cx.notify();
    }

    /// Shows the selected queue on the routing map.
    fn show_routing(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        self.set_page(Page::Routing, cx);
        self.routing.update(cx, |page, cx| {
            page.show(NodeKind::Queue, key.vhost, key.name, cx)
        });
    }

    fn apply(&mut self, result: Result<Snapshot, CoreError>, cx: &mut Context<Self>) {
        match result {
            Ok(snapshot) => {
                self.last_data = Some(Instant::now());
                let cluster = snapshot.cluster.clone();
                let paused = self.store.settings.refresh.interval().is_none();
                self.metric_cards
                    .update(cx, |cards, cx| cards.set_summary(cluster, paused, cx));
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
                self.apply_exchanges(snapshot.exchanges.clone(), cx);
                self.apply_clients(snapshot.connections.clone(), snapshot.channels.clone(), cx);
                self.snapshot = Some(snapshot);
                if self.page == Page::DeadLetters {
                    self.dead_letters.update(cx, |page, cx| page.load(cx));
                }
                if self.page == Page::Routing {
                    self.routing.update(cx, |page, cx| page.load(cx));
                }
                if !matches!(self.link, Link::Live) {
                    self.note_opened();
                }
                self.link = Link::Live;
                self.save_pending(cx);
            }
            Err(err) => self.link = Link::Failed(error_text(&err)),
        }
        cx.notify();
    }

    /// How old the data on screen is, once it is older than it should be:
    /// the last poll failed, or the broker has not answered for a while.
    fn stale_age(&self) -> Option<Duration> {
        self.snapshot.as_ref()?;
        let failed = matches!(self.link, Link::Failed(_));
        stale_age(
            self.last_data?.elapsed(),
            self.store.settings.refresh.interval(),
            failed,
        )
    }

    fn save_store(&mut self) {
        self.store_error = self.store.save().err().map(|e| e.to_string());
    }

    fn set_refresh(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        self.store.settings.refresh = refresh;
        self.save_store();
        if self.profile.is_some() {
            self.start_polling(cx);
        }
        cx.notify();
    }

    /// Remembers the range and reads that much history at once.
    fn set_chart_range(&mut self, range: ChartRange, cx: &mut Context<Self>) {
        self.store.settings.chart_range = range;
        self.save_store();
        self.load_detail(cx);
        cx.notify();
    }

    /// Shows or hides a column of the queue table; `None` shows them all.
    fn toggle_column(&mut self, col: Option<Col>, cx: &mut Context<Self>) {
        let hidden = &mut self.store.settings.hidden_columns;
        match col {
            None => hidden.clear(),
            Some(col) => match hidden.iter().position(|key| key == col.key()) {
                Some(ix) => {
                    hidden.remove(ix);
                }
                None => hidden.push(col.key().into()),
            },
        }
        self.table.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_hidden(&self.store.settings.hidden_columns);
            table.refresh(cx);
            cx.notify();
        });
        self.save_store();
        cx.notify();
    }

    fn set_language(&mut self, language: Language, window: &mut Window, cx: &mut Context<Self>) {
        self.store.settings.language = Some(language);
        self.save_store();
        language.apply();
        // Inputs keep their placeholder text and the table its column titles.
        self.search.update(cx, |input, cx| {
            input.set_placeholder(t!("search.placeholder"), window, cx)
        });
        self.username.update(cx, |input, cx| {
            input.set_placeholder(t!("connect.username"), window, cx)
        });
        self.password.update(cx, |input, cx| {
            input.set_placeholder(t!("connect.password"), window, cx)
        });
        self.amqp.update(cx, |input, cx| {
            input.set_placeholder(t!("connect.amqp_placeholder"), window, cx)
        });
        self.connection_name.update(cx, |input, cx| {
            input.set_placeholder(t!("connect.name_placeholder"), window, cx)
        });
        self.message_filter
            .update(cx, |filter, cx| filter.relabel(window, cx));
        self.dead_letters
            .update(cx, |page, cx| page.relabel(window, cx));
        self.table.update(cx, |table, cx| table.refresh(cx));
        self.exchange_table
            .update(cx, |table, cx| table.refresh(cx));
        self.connection_table
            .update(cx, |table, cx| table.refresh(cx));
        self.channel_table.update(cx, |table, cx| table.refresh(cx));
        self.access
            .update(cx, |access, cx| access.refresh_tables(cx));
        cx.refresh_windows();
    }

    fn set_appearance(
        &mut self,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.store.settings.appearance = appearance;
        self.save_store();
        apply_appearance(appearance, Some(window), cx);
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        TitleBar::new().child(
            h_flex()
                .w_full()
                .pr_2()
                .gap_3()
                .justify_between()
                .child(
                    // Both sides are equally wide: the search box stays put.
                    h_flex()
                        .flex_1()
                        .gap_2()
                        .child(app_icon(ICON_SMALL).size(px(18.)))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("PeekMQ"),
                        ),
                )
                .child(
                    div().w(px(380.)).child(
                        Input::new(&self.search)
                            .small()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).small())
                            .suffix(Kbd::label("Ctrl F"))
                            .aria_label(t!("search.aria")),
                    ),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .child(self.render_server_menu(cx)),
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
                let _ = view.update(cx, |this, cx| this.set_page(page, cx));
            })
            .children(
                Page::ALL
                    .into_iter()
                    .map(|page| Tab::new().label(page.label())),
            )
    }

    fn render_queues(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.snapshot.is_none() {
            return self.render_connect_form(cx).into_any_element();
        }
        let panel = self.render_detail_panel(cx);
        // The table's border takes a pixel on each side.
        let (room, tight) = match &panel {
            Some(_) => (
                self.page_width() - split::GAP - self.panel_width() - 2.,
                true,
            ),
            None => (self.page_width() - 2., false),
        };
        self.table.update(cx, |table, cx| {
            if table.delegate_mut().set_room(room, tight) {
                table.refresh(cx);
                cx.notify();
            }
        });
        let list = DataTable::new(&self.table).stripe(false);
        v_flex()
            .size_full()
            .gap_3()
            .child(self.metric_cards.clone())
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(self.render_columns_menu(cx))
                    .child(
                        Button::new("new-queue")
                            .label(t!("queue.new"))
                            .small()
                            .primary()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_new_queue(window, cx)),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.split(list, panel, cx)))
            .into_any_element()
    }

    fn render_columns_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        Button::new("columns")
            .label(t!("columns.menu"))
            .small()
            .outline()
            .dropdown_menu(move |menu, _, cx| {
                let Some(app) = view.upgrade() else {
                    return menu;
                };
                let app = app.read(cx);
                let table = app.table.read(cx).delegate();
                let hidden = &app.store.settings.hidden_columns;
                let item = |label: String, col: Option<Col>| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.toggle_column(col, cx));
                    })
                };
                let offered = Col::optional().filter(|c| *c != Col::Delayed || table.has_delayed());
                let menu = offered.fold(menu, |menu, col| {
                    let label = match table.has_room_for(col) {
                        true => col.title(),
                        false => t!("columns.no_room", name = col.title()).into(),
                    };
                    let shown = !hidden.iter().any(|key| key == col.key());
                    menu.item(item(label, Some(col)).checked(shown))
                });
                menu.separator()
                    .item(item(t!("columns.show_all").into(), None).disabled(hidden.is_empty()))
            })
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let appearance = self.store.settings.appearance;
        let refresh = self.store.settings.refresh;
        let language = self.store.settings.language();
        // Centred like the About page.
        page_card(
            560.,
            v_flex()
                .gap_6()
                .children(self.store_error.as_ref().map(|reason| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(t!("settings.not_saved", reason = reason))
                }))
                .child(section(
                    t!("settings.language"),
                    t!("settings.language_hint"),
                    h_flex()
                        .gap_2()
                        .children(Language::ALL.into_iter().map(|l| {
                            Button::new(l.code())
                                .label(l.native_name())
                                .small()
                                .outline()
                                .selected(l == language)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_language(l, window, cx)
                                }))
                        })),
                    cx,
                ))
                .child(section(
                    t!("settings.appearance"),
                    t!("settings.appearance_hint"),
                    h_flex()
                        .gap_2()
                        .children(Appearance::ALL.into_iter().map(|a| {
                            Button::new(a.id())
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
                    t!("settings.refresh"),
                    t!("settings.refresh_hint"),
                    h_flex().gap_2().children(Refresh::ALL.into_iter().map(|r| {
                        Button::new(r.id())
                            .label(r.label())
                            .small()
                            .outline()
                            .selected(r == refresh)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_refresh(r, cx)))
                    })),
                    cx,
                ))
                .child(section(
                    t!("settings.connection"),
                    t!("settings.connection_hint"),
                    Button::new("disconnect")
                        .label(t!("settings.disconnect"))
                        .small()
                        .outline()
                        .disabled(self.profile.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.disconnect(cx))),
                    cx,
                )),
            cx,
        )
    }

    fn render_about(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let version = t!("about.version_line", version = env!("CARGO_PKG_VERSION"));
        let facts = [
            (t!("about.version"), env!("CARGO_PKG_VERSION").to_string()),
            (t!("about.license"), "Apache License 2.0".to_string()),
            (t!("about.copyright"), "© 2026 Umut Yerebakmaz".to_string()),
            (t!("about.built_with"), t!("about.built_with_value").into()),
        ];

        page_card(
            460.,
            v_flex()
                .gap_6()
                .items_center()
                // Identity
                .child(app_icon(ICON_LARGE).size(px(64.)))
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
                        .child(div().pt_2().text_center().child(t!("about.tagline"))),
                )
                // Facts
                .child(
                    v_flex()
                        .w_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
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
                                .label(t!("about.source"))
                                .small()
                                .primary()
                                .on_click(|_, _, cx| cx.open_url(REPOSITORY_URL)),
                        )
                        .child(
                            Button::new("issues")
                                .label(t!("about.report"))
                                .small()
                                .outline()
                                .on_click(|_, _, cx| {
                                    cx.open_url(&format!("{REPOSITORY_URL}/issues/new"))
                                }),
                        )
                        .child(
                            Button::new("license")
                                .label(t!("about.license"))
                                .small()
                                .outline()
                                .on_click(|_, window, cx| show_license(window, cx)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child(t!("about.trademark")),
                ),
            cx,
        )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let stale = self.stale_age();
        let held = self.dead_letters.read(cx).held();
        let (dot, text) = match (&self.link, &self.snapshot) {
            (Link::Live, Some(_)) if stale.is_some() => (theme.warning, t!("status.no_answer")),
            (Link::Disconnected, _) => (theme.muted_foreground, t!("status.not_connected")),
            (Link::Connecting, _) => (theme.warning, t!("status.connecting")),
            (Link::Live, Some(s)) => (
                theme.success,
                t!("status.cluster", name = s.cluster.cluster_name),
            ),
            (Link::Live, None) => (theme.success, t!("status.connected")),
            (Link::Failed(err), _) => (theme.danger, t!("status.problem", reason = err)),
        };

        let counts = self.snapshot.as_ref().map(|s| {
            let c = &s.cluster;
            let shown = self.table.read(cx).delegate().visible_queue_count();
            let queues = if shown as u64 == c.queues {
                t!("status.queues", count = format::count(c.queues))
            } else {
                t!(
                    "status.queues_of",
                    shown = format::count(shown as u64),
                    total = format::count(c.queues)
                )
            };
            format!(
                "{queues}   {}   {}   {}",
                t!("status.connections", count = format::count(c.connections)),
                t!("status.channels", count = format::count(c.channels)),
                t!("status.consumers", count = format::count(c.consumers))
            )
        });

        let refresh = match self.store.settings.refresh.interval() {
            Some(_) => t!(
                "status.refresh_every",
                interval = self.store.settings.refresh.label()
            ),
            None => t!("status.refresh_paused"),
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
            .left(div().children(stale.map(|age| {
                div()
                    .text_color(theme.warning)
                    .child(t!("status.data_age", count = age.as_secs()))
            })))
            .left(div().children(counts))
            .left(div().children((held > 0).then(|| {
                div()
                    .text_color(theme.warning)
                    .child(t!("status.held", count = held))
            })))
            .right(div().children(versions))
            .right(div().child(refresh))
    }
}

/// How late an answer may be before the data on screen counts as stale.
const STALE_GRACE: Duration = Duration::from_secs(5);

/// See [`PeekMq::stale_age`]. With polling paused old data is what the user
/// asked for, so only a failure makes it stale.
fn stale_age(age: Duration, interval: Option<Duration>, failed: bool) -> Option<Duration> {
    let late = interval.is_some_and(|interval| age > interval + STALE_GRACE);
    (failed || late).then_some(age)
}

/// The full license text, shipped inside the binary.
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");

/// Shows the Apache License in a dialog instead of sending the user to a browser.
fn show_license(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let theme = cx.theme();
        dialog.title("Apache License 2.0").w(px(720.)).child(
            div()
                .id("license-text")
                .h(px(480.))
                .overflow_y_scroll()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary.opacity(0.4))
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(LICENSE_TEXT),
        )
    });
}

fn labeled(label: impl Into<SharedString>, input: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label.into()))
        .child(input)
}

/// A fixed-width card, centred horizontally and anchored at the top of the
/// page, that sets a settled page (Settings, About) apart from the background.
/// The page scrolls when the window is shorter than the card.
fn page_card(width: f32, content: impl IntoElement, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id("page-card-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            h_flex()
                .w_full()
                .items_start()
                .justify_center()
                .py_6()
                .child(
                    div()
                        .w(px(width))
                        .p_6()
                        .rounded_xl()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary.opacity(0.4))
                        .child(content),
                ),
        )
}

fn section(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description.into()),
        )
        // Keep controls at their own width inside the centred column.
        .child(h_flex().child(control))
}

impl Render for PeekMq {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.viewport_width = window.viewport_size().width.into();
        let content = match self.page {
            Page::Overview => self.render_overview(cx),
            Page::Queues => self.render_queues(cx),
            Page::Settings => self.render_settings(cx).into_any_element(),
            Page::About => self.render_about(cx).into_any_element(),
            Page::Exchanges => self.render_exchanges(cx),
            Page::Connections => self.render_client_page(ClientKind::Connection, cx),
            Page::Channels => self.render_client_page(ClientKind::Channel, cx),
            Page::Routing | Page::DeadLetters | Page::Admin if self.snapshot.is_none() => {
                self.render_connect_form(cx).into_any_element()
            }
            Page::Routing => self.routing.clone().into_any_element(),
            Page::DeadLetters => self.dead_letters.clone().into_any_element(),
            Page::Admin => self.access.clone().into_any_element(),
        };

        v_flex()
            .id("peekmq")
            .key_context("PeekMq")
            .on_action(cx.listener(|this, _: &CloseDetail, _, cx| {
                if this.page == Page::Exchanges && this.selected_exchange.is_some() {
                    this.close_exchange_detail(cx);
                } else if this.page == Page::Queues && this.selected.is_some() {
                    this.close_detail(cx);
                } else if this.page == Page::Connections && this.selected_connection.is_some() {
                    this.close_client_detail(ClientKind::Connection, cx);
                } else if this.page == Page::Channels && this.selected_channel.is_some() {
                    this.close_client_detail(ClientKind::Channel, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                if !this.page.is_list() {
                    this.page = Page::Queues;
                }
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(split::PAGE_PADDING))
                    .child(content),
            )
            .child(self.render_status_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob export would shadow `#[test]`.
    use super::stale_age;
    use std::time::Duration;

    #[test]
    fn data_goes_stale_when_a_poll_is_late_or_failed() {
        let s = Duration::from_secs;
        assert_eq!(stale_age(s(6), Some(s(5)), false), None);
        assert_eq!(stale_age(s(11), Some(s(5)), false), Some(s(11)));
        assert_eq!(stale_age(s(3), Some(s(5)), true), Some(s(3)));
        assert_eq!(stale_age(s(600), None, false), None, "paused on purpose");
        assert_eq!(stale_age(s(600), None, true), Some(s(600)));
    }
}
