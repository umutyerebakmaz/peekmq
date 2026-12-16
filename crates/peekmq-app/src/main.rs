//! PeekMQ desktop app: connect to a RabbitMQ node and list its queues.

use std::sync::OnceLock;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{ClusterSummary, ConnectionProfile, QueueHealth, QueueSummary};

/// Broker I/O runs on tokio; GPUI has its own executor and awaits the handles.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("peekmq-io")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

// ---------------------------------------------------------------- queue table

#[derive(Clone, Copy)]
enum Col {
    Vhost,
    Name,
    Kind,
    State,
    Messages,
    Ready,
    Unacked,
    Consumers,
}

const COLUMNS: [Col; 8] = [
    Col::Vhost,
    Col::Name,
    Col::Kind,
    Col::State,
    Col::Messages,
    Col::Ready,
    Col::Unacked,
    Col::Consumers,
];

impl Col {
    fn column(self) -> Column {
        let (key, title, width, numeric) = match self {
            Col::Vhost => ("vhost", "Virtual host", 140., false),
            Col::Name => ("name", "Queue", 280., false),
            Col::Kind => ("type", "Type", 90., false),
            Col::State => ("state", "State", 90., false),
            Col::Messages => ("messages", "Messages", 100., true),
            Col::Ready => ("ready", "Ready", 90., true),
            Col::Unacked => ("unacked", "Unacked", 90., true),
            Col::Consumers => ("consumers", "Consumers", 100., true),
        };
        let column = Column::new(key, title).width(px(width)).sortable();
        if numeric { column.text_right() } else { column }
    }

    fn text(self, q: &QueueSummary) -> SharedString {
        match self {
            Col::Vhost => q.vhost.clone().into(),
            Col::Name => q.name.clone().into(),
            Col::Kind => q.kind.clone().into(),
            Col::State => q.state.clone().into(),
            Col::Messages => q.messages.to_string().into(),
            Col::Ready => q.ready.to_string().into(),
            Col::Unacked => q.unacked.to_string().into(),
            Col::Consumers => q.consumers.to_string().into(),
        }
    }

    fn compare(self, a: &QueueSummary, b: &QueueSummary) -> std::cmp::Ordering {
        match self {
            Col::Vhost => a.vhost.cmp(&b.vhost),
            Col::Name => a.name.cmp(&b.name),
            Col::Kind => a.kind.cmp(&b.kind),
            Col::State => a.state.cmp(&b.state),
            Col::Messages => a.messages.cmp(&b.messages),
            Col::Ready => a.ready.cmp(&b.ready),
            Col::Unacked => a.unacked.cmp(&b.unacked),
            Col::Consumers => a.consumers.cmp(&b.consumers),
        }
    }
}

struct QueueRows {
    /// Rows in the order the server-side summary returned them (vhost, name).
    loaded: Vec<QueueSummary>,
    /// Rows as currently shown, after the user's sort.
    rows: Vec<QueueSummary>,
}

impl QueueRows {
    fn set(&mut self, rows: Vec<QueueSummary>) {
        self.loaded = rows.clone();
        self.rows = rows;
    }
}

impl TableDelegate for QueueRows {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        COLUMNS[col].column()
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let key = COLUMNS[col];
        match sort {
            ColumnSort::Default => self.rows = self.loaded.clone(),
            ColumnSort::Ascending => self.rows.sort_by(|a, b| key.compare(a, b)),
            ColumnSort::Descending => self.rows.sort_by(|a, b| key.compare(b, a)),
        }
        cx.notify();
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.rows.get(row).map(|q| COLUMNS[col].text(q))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(q) = self.rows.get(row) else {
            return div().into_any_element();
        };
        let text = COLUMNS[col].text(q);
        if !matches!(COLUMNS[col], Col::State) {
            return div().child(text).into_any_element();
        }

        let theme = cx.theme();
        let dot = match q.health() {
            QueueHealth::Ok => theme.success,
            QueueHealth::Idle => theme.muted_foreground,
            QueueHealth::Degraded => theme.warning,
            QueueHealth::Down => theme.danger,
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(div().size(px(8.)).rounded_full().bg(dot))
            .child(text)
            .into_any_element()
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("No queues yet. Connect to a RabbitMQ node to list its queues.")
    }
}

// ---------------------------------------------------------------- main view

enum Status {
    Idle,
    Loading,
    Connected(ClusterSummary, usize),
    Failed(String),
}

struct PeekMq {
    url: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    table: Entity<TableState<QueueRows>>,
    status: Status,
    _load: Option<Task<()>>,
}

impl PeekMq {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let table = cx.new(|cx| {
            TableState::new(
                QueueRows {
                    loaded: Vec::new(),
                    rows: Vec::new(),
                },
                window,
                cx,
            )
        });

        Self {
            url,
            username,
            password,
            table,
            status: Status::Idle,
            _load: None,
        }
    }

    fn profile(&self, cx: &App) -> ConnectionProfile {
        ConnectionProfile {
            url: self.url.read(cx).value().to_string(),
            username: self.username.read(cx).value().to_string(),
            password: self.password.read(cx).value().to_string(),
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let profile = self.profile(cx);
        self.status = Status::Loading;
        cx.notify();

        let handle = runtime().spawn(async move { peekmq_core::load_queues(&profile).await });
        // Replacing the task drops (cancels) any earlier, still-running load.
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(Ok((cluster, rows))) => {
                        let count = rows.len();
                        this.table.update(cx, |table, cx| {
                            table.delegate_mut().set(rows);
                            table.refresh(cx);
                            cx.notify();
                        });
                        Status::Connected(cluster, count)
                    }
                    Ok(Err(err)) => Status::Failed(err.to_string()),
                    Err(join) => Status::Failed(format!("background task failed: {join}")),
                };
                cx.notify();
            });
        }));
    }

    fn status_line(&self, cx: &App) -> (SharedString, Hsla) {
        let theme = cx.theme();
        match &self.status {
            Status::Idle => ("Not connected".into(), theme.muted_foreground),
            Status::Loading => ("Connecting…".into(), theme.muted_foreground),
            Status::Connected(cluster, count) => (
                format!(
                    "Connected to {} · RabbitMQ {} · {count} queues",
                    cluster.cluster_name, cluster.rabbitmq_version
                )
                .into(),
                theme.muted_foreground,
            ),
            Status::Failed(err) => (format!("Connection failed: {err}").into(), theme.danger),
        }
    }
}

impl Render for PeekMq {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = matches!(self.status, Status::Loading);
        let (status, status_color) = self.status_line(cx);

        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("PeekMQ"),
                    )
                    .child(
                        div().w(px(260.)).child(
                            Input::new(&self.url)
                                .small()
                                .aria_label("Management address"),
                        ),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .child(Input::new(&self.username).small().aria_label("Username")),
                    )
                    .child(
                        div().w(px(150.)).child(
                            Input::new(&self.password)
                                .small()
                                .mask_toggle()
                                .aria_label("Password"),
                        ),
                    )
                    .child(
                        Button::new("connect")
                            .primary()
                            .small()
                            .label(if loading { "Connecting" } else { "Connect" })
                            .loading(loading)
                            .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.table).stripe(true)),
            )
            .child(div().text_sm().text_color(status_color).child(status))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1100.), px(680.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("PeekMQ".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| PeekMq::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
