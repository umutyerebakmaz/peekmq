//! The Routing page: a map of one virtual host, from its exchanges through
//! its queues to where their dead letters go. It only reads.

use std::collections::BTreeMap;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::{ScrollableElement as _, ScrollbarAxis},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    ConnectionProfile, CoreError, NodeKind, Route, RouteKind, RouteNode, RoutingMap,
};
use rust_i18n::t;

use super::detail_panel::message;
use crate::exchange_table::exchange_label;
use crate::routing_layout::{COL_GAP, LANE_REACH, Layout, Line, NODE_W, lay_out};
use crate::{error_text, format, runtime};

/// Empty space around the map.
const MARGIN: f32 = LANE_REACH;
/// Drawn this far beyond what is visible, so that scrolling shows no gaps.
const BEYOND: f32 = 200.;
const PANEL_W: f32 = 300.;
const SCALES: [f32; 6] = [0.4, 0.55, 0.7, 0.85, 1., 1.25];
/// The smallest of them that is chosen without being asked for.
const FIT_FROM: usize = 2;
/// A press that moves further than this drags the map and is no click.
const DRAG_FROM: f32 = 4.;

/// The user wants to see this exchange or queue on its own page.
pub struct OpenNode {
    pub kind: NodeKind,
    pub vhost: String,
    pub name: String,
}

struct Drag {
    from: Point<Pixels>,
    offset: Point<Pixels>,
    moved: bool,
}

pub struct RoutingPage {
    profile: Option<ConnectionProfile>,
    maps: Option<BTreeMap<String, RoutingMap>>,
    error: Option<String>,
    vhost: String,
    query: String,
    selected: Option<(NodeKind, String)>,
    /// Shows nothing but the path through the selected node.
    only_path: bool,
    /// What is drawn: the virtual host's map after search and `only_path`.
    shown: RoutingMap,
    layout: Layout,
    /// The width the layout was made for.
    room: f32,
    /// Index into [`SCALES`].
    zoom: usize,
    scroll: ScrollHandle,
    drag: Option<Drag>,
    /// Chooses a zoom that fits the map once there is one.
    fit: bool,
    /// Brings the selected node into view once the page knows its size.
    reveal: bool,
    _load: Option<Task<()>>,
}

impl EventEmitter<OpenNode> for RoutingPage {}

impl RoutingPage {
    pub fn new() -> Self {
        Self {
            profile: None,
            maps: None,
            error: None,
            vhost: "/".into(),
            query: String::new(),
            selected: None,
            only_path: false,
            shown: RoutingMap::default(),
            layout: Layout::default(),
            room: 0.,
            zoom: 4,
            scroll: ScrollHandle::new(),
            drag: None,
            fit: true,
            reveal: false,
            _load: None,
        }
    }

    pub fn set_profile(&mut self, profile: Option<ConnectionProfile>, cx: &mut Context<Self>) {
        self.profile = profile;
        self.maps = None;
        self.error = None;
        self.selected = None;
        self.only_path = false;
        self._load = None;
        self.vhost = "/".into();
        self.fit = true;
        self.rebuild(cx);
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query.trim().to_lowercase();
        self.rebuild(cx);
    }

    /// Selects this node and moves it into view.
    pub fn show(&mut self, kind: NodeKind, vhost: String, name: String, cx: &mut Context<Self>) {
        self.vhost = vhost;
        self.only_path = false;
        self.selected = Some((kind, name));
        self.reveal = true;
        self.rebuild(cx);
    }

    /// (Re)reads the map from the broker.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = runtime()
                .spawn(async move { peekmq_core::load_routing(&profile).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(maps) => {
                        if !maps.contains_key(&this.vhost)
                            && let Some(first) = maps.keys().next()
                        {
                            this.vhost = first.clone();
                        }
                        // Gone from the broker, gone from here.
                        let still_there = this.selected.as_ref().is_some_and(|(kind, name)| {
                            (maps.get(&this.vhost)).is_some_and(|m| m.find(*kind, name).is_some())
                        });
                        if !still_there {
                            this.selected = None;
                            this.only_path = false;
                        }
                        this.maps = Some(maps);
                        this.error = None;
                    }
                    Err(err) => this.error = Some(error_text(&err)),
                }
                this.rebuild(cx);
            });
        }));
    }

    fn scale(&self) -> f32 {
        SCALES[self.zoom]
    }

    /// Works out what to show, and places it again if that is something else.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let empty = RoutingMap::default();
        let map = (self.maps.as_ref())
            .and_then(|maps| maps.get(&self.vhost))
            .unwrap_or(&empty);
        let selected = (self.selected.as_ref()).and_then(|(kind, name)| map.find(*kind, name));
        let shown = match selected {
            Some(node) if self.only_path => map.only(&map.path(node)),
            _ if self.query.is_empty() => map.clone(),
            _ => {
                let found = (map.nodes.iter().enumerate())
                    // A selected node stays, whatever is searched for.
                    .filter(|(ix, n)| {
                        n.name.to_lowercase().contains(&self.query) || selected == Some(*ix)
                    });
                map.only(&found.flat_map(|(ix, _)| map.path(ix)).collect())
            }
        };
        if !same_shape(&shown, &self.shown) {
            self.layout = lay_out(&shown, self.room);
        }
        self.shown = shown;
        cx.notify();
    }

    fn fit_room(&mut self, room: f32) {
        // Only nodes without routes depend on the width.
        if (room - self.room).abs() > 1. {
            self.room = room;
            self.layout = lay_out(&self.shown, room);
        }
    }

    /// The largest zoom that shows the whole width, as long as it can still
    /// be read.
    fn fit_zoom(&mut self) {
        let width = f32::from(self.scroll.bounds().size.width);
        if !self.fit || width <= 0. || self.shown.nodes.is_empty() {
            return;
        }
        self.fit = false;
        let whole = self.layout.width + 2. * MARGIN;
        let fits = (SCALES.iter()).rposition(|s| *s <= 1. && whole * s <= width);
        self.zoom = fits.unwrap_or(0).max(FIT_FROM);
    }

    fn zoom_to(&mut self, zoom: usize, cx: &mut Context<Self>) {
        // Keep what is in the middle there.
        let was = self.scale();
        self.zoom = zoom.min(SCALES.len() - 1);
        let grown = self.scale() / was;
        let size = self.scroll.bounds().size;
        let offset = self.scroll.offset();
        let keep = |offset: Pixels, size: Pixels| (offset - size / 2.) * grown + size / 2.;
        self.scroll.set_offset(point(
            keep(offset.x, size.width).min(px(0.)),
            keep(offset.y, size.height).min(px(0.)),
        ));
        cx.notify();
    }

    fn select(&mut self, node: Option<(NodeKind, String)>, cx: &mut Context<Self>) {
        self.selected = node;
        self.only_path &= self.selected.is_some();
        self.rebuild(cx);
    }

    fn selected_ix(&self) -> Option<usize> {
        let (kind, name) = self.selected.as_ref()?;
        self.shown.find(*kind, name)
    }

    /// Scrolls the selected node to the middle.
    fn reveal_selected(&mut self) {
        let size = self.scroll.bounds().size;
        if !self.reveal || size.width <= px(0.) {
            return;
        }
        let Some(place) = self.selected_ix().and_then(|ix| self.layout.nodes.get(ix)) else {
            return;
        };
        self.reveal = false;
        let at = |v: f32| px((v + MARGIN) * self.scale());
        self.scroll.set_offset(point(
            (size.width / 2. - at(place.x + NODE_W / 2.)).min(px(0.)),
            (size.height / 2. - at(place.y + place.h / 2.)).min(px(0.)),
        ));
    }

    // ------------------------------------------------------------ rendering

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let vhosts: Vec<String> = (self.maps.iter())
            .flat_map(|maps| maps.keys().cloned())
            .collect();
        let view = cx.entity().downgrade();
        let current = self.vhost.clone();
        let vhost = Button::new("routing-vhost")
            .label(t!("routing.vhost", name = current))
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                vhosts.iter().fold(menu, |menu, name| {
                    let (view, vhost) = (view.clone(), name.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(*name == current)
                            .on_click(move |_, _, cx| {
                                let vhost = vhost.clone();
                                let _ = view.update(cx, |this, cx| {
                                    this.vhost = vhost;
                                    this.fit = true;
                                    this.scroll.set_offset(Point::default());
                                    this.select(None, cx);
                                });
                            }),
                    )
                })
            });
        let key = |color: Hsla, dashed: bool, text: String| {
            h_flex()
                .gap_1p5()
                .items_center()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let y = bounds.center().y;
                            let mut line = stroke(1.5, dashed);
                            line.move_to(point(bounds.left(), y));
                            line.line_to(point(bounds.right(), y));
                            if let Ok(path) = line.build() {
                                window.paint_path(path, color);
                            }
                        },
                    )
                    .w(px(24.))
                    .h(px(10.)),
                )
                .child(text)
        };
        h_flex()
            .gap_4()
            .items_center()
            .flex_wrap()
            .child(vhost)
            .child(key(
                line_color(RouteKind::Binding, cx),
                false,
                t!("routing.binding").into(),
            ))
            .child(key(
                line_color(RouteKind::DeadLetter, cx),
                true,
                t!("routing.dead_letters").into(),
            ))
            .child(key(
                line_color(RouteKind::Alternate, cx),
                true,
                t!("routing.alternate").into(),
            ))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("routing-smaller")
                            .label("−")
                            .small()
                            .outline()
                            .tooltip(t!("routing.zoom_out"))
                            .disabled(self.zoom == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom_to(this.zoom.saturating_sub(1), cx)
                            })),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .text_center()
                            .text_xs()
                            .child(format!("{:.0}%", self.scale() * 100.)),
                    )
                    .child(
                        Button::new("routing-larger")
                            .label("+")
                            .small()
                            .outline()
                            .tooltip(t!("routing.zoom_in"))
                            .disabled(self.zoom + 1 == SCALES.len())
                            .on_click(
                                cx.listener(|this, _, _, cx| this.zoom_to(this.zoom + 1, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_map(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.maps.is_none() {
            let text = match &self.error {
                Some(error) => error.clone(),
                None => t!("detail.loading").into(),
            };
            return message(&text, cx);
        }
        if self.shown.nodes.is_empty() {
            let text = match self.query.is_empty() {
                true => t!("routing.empty"),
                false => t!("routing.nothing_found"),
            };
            return message(&text, cx);
        }
        let theme = cx.theme();
        let scale = self.scale();
        let at = |v: f32| px((v + MARGIN) * scale);
        let path = self.selected_ix().map(|ix| self.shown.path(ix));

        // Only what can be seen is drawn: a broker may have thousands.
        let size = self.scroll.bounds().size;
        let offset = self.scroll.offset();
        let seen = |from: f32, to: f32, offset: Pixels, size: Pixels| {
            size <= px(0.) || {
                let start = f32::from(-offset) / scale - MARGIN - BEYOND;
                let end = f32::from(size - offset) / scale - MARGIN + BEYOND;
                to >= start && from <= end
            }
        };

        let mut lines = Vec::new();
        let mut keys = Vec::new();
        for line in &self.layout.lines {
            let route = &self.shown.routes[line.route];
            let ys = line.points.iter().map(|p| p.1).chain(line.lane);
            let (low, high) = ys.fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(y), h.max(y)));
            if !seen(low, high, offset.y, size.height) {
                continue;
            }
            let dim = path
                .as_ref()
                .is_some_and(|path| !(path.contains(&route.from) && path.contains(&route.to)));
            let color = line_color(route.kind, cx).opacity(if dim { 0.15 } else { 1. });
            lines.push((line.clone(), route.kind != RouteKind::Binding, color));
            // Too small to read: leave the keys out.
            if !dim
                && scale > 0.5
                && let Some(key) = render_key(line, route, scale, cx)
            {
                keys.push(key);
            }
        }
        // Lines in colour over dimmed ones.
        lines.sort_by(|a, b| a.2.a.total_cmp(&b.2.a));

        let nodes = self.shown.nodes.iter().zip(&self.layout.nodes).enumerate();
        let nodes: Vec<_> = nodes
            .filter(|(_, (_, p))| {
                seen(p.y, p.y + p.h, offset.y, size.height)
                    && seen(p.x, p.x + NODE_W, offset.x, size.width)
            })
            .map(|(ix, (node, place))| {
                let dim = path.as_ref().is_some_and(|path| !path.contains(&ix));
                let selected = self.selected_ix() == Some(ix);
                let key = (node.kind, node.name.clone());
                let open = key.clone();
                render_node(ix, node, scale, selected, cx)
                    .left(at(place.x))
                    .top(at(place.y))
                    .h(px(place.h * scale))
                    .when(dim, |this| this.opacity(0.35))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if this.drag.take().is_some_and(|drag| drag.moved) {
                            return;
                        }
                        if event.click_count() > 1 {
                            this.open(&open, cx);
                        } else {
                            this.select(Some(key.clone()), cx);
                        }
                    }))
            })
            .collect();

        let heading = self.layout.loose_from.map(|top| {
            div()
                .absolute()
                .left(at(0.))
                .top(at(top - 34.))
                .text_size(px(13. * scale))
                .text_color(theme.muted_foreground)
                .child(t!("routing.loose"))
        });
        let content = div()
            .relative()
            .flex_none()
            .w(px((self.layout.width + 2. * MARGIN) * scale))
            .h(px((self.layout.height + 2. * MARGIN) * scale))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for (line, dashed, color) in &lines {
                            paint_line(line, *dashed, *color, bounds.origin, scale, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(keys)
            .children(heading)
            .children(nodes);

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("routing-map")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.drag = Some(Drag {
                                from: event.position,
                                offset: this.scroll.offset(),
                                moved: false,
                            });
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let Some(drag) = &mut this.drag else {
                            return;
                        };
                        if event.pressed_button != Some(MouseButton::Left) {
                            this.drag = None;
                            return;
                        }
                        let by = event.position - drag.from;
                        drag.moved |= by.x.abs() > px(DRAG_FROM) || by.y.abs() > px(DRAG_FROM);
                        if drag.moved {
                            let to = drag.offset + by;
                            this.scroll
                                .set_offset(point(to.x.min(px(0.)), to.y.min(px(0.))));
                            cx.notify();
                        }
                    }))
                    // Reached only when no node took the click.
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.drag.take().is_none_or(|drag| !drag.moved) {
                            this.select(None, cx);
                        }
                    }))
                    .child(content),
            )
            .scrollbar(&self.scroll, ScrollbarAxis::Both)
            .into_any_element()
    }

    fn open(&self, (kind, name): &(NodeKind, String), cx: &mut Context<Self>) {
        let missing = (self.shown.find(*kind, name)).is_none_or(|ix| self.shown.nodes[ix].missing);
        if !missing {
            cx.emit(OpenNode {
                kind: *kind,
                vhost: self.vhost.clone(),
                name: name.clone(),
            });
        }
    }

    /// The selected node with every route in and out, keys in full.
    fn render_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ix = self.selected_ix()?;
        let node = &self.shown.nodes[ix];
        let theme = cx.theme().clone();
        let mut id = 0_usize;
        let mut list = |title: String, incoming: bool, cx: &mut Context<Self>| {
            let routes: Vec<AnyElement> = (self.shown.routes.iter())
                .filter(|r| ix == if incoming { r.to } else { r.from })
                .map(|r| {
                    let other = &self.shown.nodes[if incoming { r.from } else { r.to }];
                    let key = (other.kind, other.name.clone());
                    id += 1;
                    v_flex()
                        .id(("routing-route", id))
                        .px_2()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reveal = true;
                            this.select(Some(key.clone()), cx);
                        }))
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .text_sm()
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(line_color(r.kind, cx)),
                                )
                                .child(div().min_w_0().child(node_label(other))),
                        )
                        .child(
                            div()
                                .pl(px(15.))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(route_text(r)),
                        )
                        .into_any_element()
                })
                .collect();
            (!routes.is_empty()).then(|| {
                v_flex()
                    .child(
                        div()
                            .px_2()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(title),
                    )
                    .children(routes)
            })
        };
        let incoming = list(t!("routing.incoming").into(), true, cx);
        let outgoing = list(t!("routing.outgoing").into(), false, cx);
        let alone = incoming.is_none() && outgoing.is_none();
        let key = (node.kind, node.name.clone());
        let open = match node.kind {
            NodeKind::Queue => t!("routing.open_queue"),
            NodeKind::Exchange => t!("routing.open_exchange"),
        };
        let panel = v_flex()
            .id("routing-panel")
            .w(px(PANEL_W))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(node_label(node)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(node_detail(node)),
                            ),
                    )
                    .child(
                        Button::new("routing-close")
                            .label("✕")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
                    ),
            )
            .when(node.missing, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(t!("routing.missing_info")),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(!node.missing, |this| {
                        this.child(
                            Button::new("routing-open")
                                .label(open)
                                .small()
                                .outline()
                                .on_click(cx.listener(move |this, _, _, cx| this.open(&key, cx))),
                        )
                    })
                    .when(!alone, |this| {
                        this.child(
                            Button::new("routing-only")
                                .label(t!("routing.only_path"))
                                .small()
                                .outline()
                                .selected(self.only_path)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.only_path = !this.only_path;
                                    this.reveal = true;
                                    this.rebuild(cx);
                                })),
                        )
                    }),
            )
            .children(incoming)
            .children(outgoing)
            .when(alone && !node.missing, |this| {
                this.child(div().text_sm().text_color(theme.muted_foreground).child(
                    match node.kind {
                        NodeKind::Queue => t!("routing.loose_queue"),
                        NodeKind::Exchange => t!("routing.loose_exchange"),
                    },
                ))
            });
        Some(panel.into_any_element())
    }
}

/// The same nodes and routes; counts may differ.
fn same_shape(a: &RoutingMap, b: &RoutingMap) -> bool {
    let named = |a: &RouteNode, b: &RouteNode| a.kind == b.kind && a.name == b.name;
    a.routes == b.routes
        && a.nodes.len() == b.nodes.len()
        && a.nodes.iter().zip(&b.nodes).all(|(a, b)| named(a, b))
}

fn line_color(kind: RouteKind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        RouteKind::Binding => theme.muted_foreground.opacity(0.7),
        RouteKind::DeadLetter => theme.warning,
        RouteKind::Alternate => theme.info,
    }
}

fn node_label(node: &RouteNode) -> String {
    match node.kind {
        NodeKind::Exchange => exchange_label(&node.name),
        NodeKind::Queue => node.name.clone(),
    }
}

/// The second line of a node: what it is and how full.
fn node_detail(node: &RouteNode) -> String {
    let what = match node.kind {
        NodeKind::Exchange => t!("routing.exchange"),
        NodeKind::Queue => t!("routing.queue"),
    };
    if node.missing {
        return format!("{what} · {}", t!("routing.missing"));
    }
    match node.kind {
        NodeKind::Exchange => format!("{what} · {}", node.type_name),
        NodeKind::Queue => format!(
            "{} · {}: {}",
            node.type_name,
            t!("column.messages"),
            format::count(node.messages)
        ),
    }
}

fn route_text(route: &Route) -> String {
    let kind = match route.kind {
        RouteKind::Binding => t!("routing.binding"),
        RouteKind::DeadLetter => t!("routing.dead_letters"),
        RouteKind::Alternate => t!("routing.alternate"),
    };
    match route.keys.is_empty() {
        true => kind.into(),
        false => format!("{kind}: {}", route.keys.join(", ")),
    }
}

fn render_node(ix: usize, node: &RouteNode, scale: f32, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let border = match (selected, node.missing) {
        (true, _) => theme.foreground,
        (_, true) => theme.danger,
        _ => theme.border,
    };
    v_flex()
        .id(("routing-node", ix))
        .absolute()
        .w(px(NODE_W * scale))
        .px(px(14. * scale))
        .justify_center()
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .overflow_hidden()
        .map(|this| match node.kind {
            // Exchanges pass messages on, queues keep them: two shapes.
            NodeKind::Exchange => this.rounded(px(22. * scale)).bg(theme.secondary),
            NodeKind::Queue => this.rounded(px(5. * scale)).bg(theme.background),
        })
        .when(node.missing, |this| this.border_dashed())
        .hover(|this| this.border_color(theme.muted_foreground))
        .child(
            div()
                .text_size(px(13. * scale))
                .line_height(px(18. * scale))
                .font_weight(FontWeight::MEDIUM)
                .truncate()
                .child(node_label(node)),
        )
        .child(
            div()
                .text_size(px(11. * scale))
                .line_height(px(15. * scale))
                .text_color(if node.missing {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .truncate()
                .child(node_detail(node)),
        )
}

/// The routing keys of a line, next to the end where fewer lines meet.
fn render_key(line: &Line, route: &Route, scale: f32, cx: &App) -> Option<AnyElement> {
    let (key, more) = match route.keys.as_slice() {
        [] => return None,
        [key, rest @ ..] => (key.clone(), rest.len()),
    };
    // Between the arrow and the bend of the line.
    let width = COL_GAP * 0.62;
    let (x, y) = if line.key_at_start {
        let (x, y) = *line.points.first()?;
        (x + 8., y)
    } else {
        let (x, y) = *line.points.last()?;
        (x - 12. - width, y)
    };
    let theme = cx.theme();
    Some(
        h_flex()
            .absolute()
            .left(px((x + MARGIN) * scale))
            .top(px((y - 8. + MARGIN) * scale))
            .w(px(width * scale))
            .h(px(16. * scale))
            .when(!line.key_at_start, |this| this.justify_end())
            .child(
                h_flex()
                    .min_w_0()
                    .px(px(4. * scale))
                    .gap(px(4. * scale))
                    .rounded_sm()
                    .bg(theme.background)
                    .text_size(px(11. * scale))
                    .line_height(px(16. * scale))
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().truncate().child(key))
                    .when(more > 0, |this| {
                        this.child(div().flex_none().child(format!("+{more}")))
                    }),
            )
            .into_any_element(),
    )
}

fn stroke(width: f32, dashed: bool) -> PathBuilder {
    let line = PathBuilder::stroke(px(width));
    match dashed {
        true => line.dash_array(&[px(5.), px(4.)]),
        false => line,
    }
}

fn paint_line(
    line: &Line,
    dashed: bool,
    color: Hsla,
    origin: Point<Pixels>,
    scale: f32,
    window: &mut Window,
) {
    let at = |x: f32, y: f32| origin + point(px((x + MARGIN) * scale), px((y + MARGIN) * scale));
    let (Some(&(x0, y0)), Some(&(x1, y1))) = (line.points.first(), line.points.last()) else {
        return;
    };
    let mut path = stroke(1.5, dashed);
    path.move_to(at(x0, y0));
    match line.lane {
        Some(lane) => {
            // Out to the right, back underneath, in from the left. Side by
            // side with the other lines that do so.
            let out = 14. + (line.route % 6) as f32 * 5.;
            let r = 8.;
            path.line_to(at(x0 + out - r, y0));
            path.curve_to(at(x0 + out, y0 + r), at(x0 + out, y0));
            path.line_to(at(x0 + out, lane - r));
            path.curve_to(at(x0 + out - r, lane), at(x0 + out, lane));
            path.line_to(at(x1 - out + r, lane));
            path.curve_to(at(x1 - out, lane - r), at(x1 - out, lane));
            path.line_to(at(x1 - out, y1 + r));
            path.curve_to(at(x1 - out + r, y1), at(x1 - out, y1));
            path.line_to(at(x1, y1));
        }
        None => {
            for (step, pair) in line.points.windows(2).enumerate() {
                let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
                // Every second pair runs straight past a column.
                if step % 2 == 1 {
                    path.line_to(at(bx, by));
                } else {
                    let mid = (ax + bx) / 2.;
                    path.cubic_bezier_to(at(bx, by), at(mid, ay), at(mid, by));
                }
            }
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    let mut arrow = PathBuilder::fill();
    arrow.move_to(at(x1, y1));
    arrow.line_to(at(x1 - 8., y1 - 4.));
    arrow.line_to(at(x1 - 8., y1 + 4.));
    arrow.close();
    if let Ok(arrow) = arrow.build() {
        window.paint_path(arrow, color);
    }
}

impl Render for RoutingPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The page's own padding, and the empty space around the map.
        let room = f32::from(window.viewport_size().width) - 24. - 2. * MARGIN;
        self.fit_room(room.max(NODE_W));
        self.fit_zoom();
        self.reveal_selected();
        let toolbar = self.render_toolbar(cx);
        let map = self.render_map(cx);
        let panel = self.render_panel(cx);
        let border = cx.theme().border;
        v_flex().size_full().gap_3().child(toolbar).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .gap_3()
                .items_start()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .overflow_hidden()
                        .child(map),
                )
                .children(panel),
        )
    }
}
