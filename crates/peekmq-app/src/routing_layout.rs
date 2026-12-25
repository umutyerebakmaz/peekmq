//! Places a [`RoutingMap`] on a plane: messages travel from left to right,
//! each step in a column of its own. Loops, such as a retry queue that sends
//! back to where it came from, run back underneath.
//!
//! Plain numbers only, so that it can be tested without a window.

use std::collections::{BTreeMap, HashMap, VecDeque};

use peekmq_core::RoutingMap;

pub const NODE_W: f32 = 210.;
const NODE_H: f32 = 44.;
/// Between two columns; the routing keys are written here.
pub const COL_GAP: f32 = 180.;
const ROW_GAP: f32 = 16.;
/// Between groups of nodes that have nothing to do with each other.
const GROUP_GAP: f32 = 36.;
/// What one written key needs, and one line without a key at least.
const KEY_H: f32 = 18.;
const LINE_H: f32 = 5.;
/// Lines without a key share this much, however many there are.
const LINES_MAX: f32 = 60.;
const LANE_H: f32 = 10.;
/// How far a line that runs back reaches out beside its nodes.
pub const LANE_REACH: f32 = 40.;
/// Where a line that runs past a column crosses it.
const PASS_H: f32 = 12.;
const SWEEPS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub h: f32,
}

/// The line of one route.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Index into [`RoutingMap::routes`].
    pub route: usize,
    /// Pairs of ends: a curve joins each pair, a straight line the pairs.
    pub points: Vec<(f32, f32)>,
    /// Runs back to an earlier column at this height.
    pub lane: Option<f32>,
    /// The keys are written at the start instead of at the end.
    pub key_at_start: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// One for each node of the map, in its order.
    pub nodes: Vec<Place>,
    pub lines: Vec<Line>,
    /// Where the nodes without any route begin, if there are some.
    pub loose_from: Option<f32>,
    pub width: f32,
    pub height: f32,
}

/// Something that takes up height in a column: a node, or a line passing by.
struct Cell {
    h: f32,
    before: Vec<usize>,
    after: Vec<usize>,
    y: f32,
}

impl Cell {
    fn middle(&self) -> f32 {
        self.y + self.h / 2.
    }
}

/// `room` is the width that nodes without routes are wrapped to.
pub fn lay_out(map: &RoutingMap, room: f32) -> Layout {
    let mut out = Layout {
        nodes: vec![Place::default(); map.nodes.len()],
        ..Default::default()
    };
    let (groups, loose) = groups(map);
    let mut top = 0.;
    for (nodes, routes) in groups {
        if top > 0. {
            top += GROUP_GAP;
        }
        top = place_group(map, &nodes, &routes, top, &mut out);
    }
    if !loose.is_empty() {
        if top > 0. {
            // Room for a heading.
            top += GROUP_GAP * 2.;
        }
        out.loose_from = Some(top);
        let step = NODE_W + ROW_GAP;
        let per_row = ((room + ROW_GAP) / step).floor().max(1.) as usize;
        for (ix, node) in loose.iter().enumerate() {
            let place = Place {
                x: (ix % per_row) as f32 * step,
                y: top + (ix / per_row) as f32 * (NODE_H + ROW_GAP),
                h: NODE_H,
            };
            out.nodes[*node] = place;
            out.width = out.width.max(place.x + NODE_W);
            out.height = out.height.max(place.y + NODE_H);
        }
    }
    out
}

/// Nodes that routes connect, with those routes, largest group first; and
/// the nodes without any.
#[allow(clippy::type_complexity)]
fn groups(map: &RoutingMap) -> (Vec<(Vec<usize>, Vec<usize>)>, Vec<usize>) {
    fn root(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    let mut parent: Vec<usize> = (0..map.nodes.len()).collect();
    let mut routed = vec![false; map.nodes.len()];
    for r in &map.routes {
        (routed[r.from], routed[r.to]) = (true, true);
        let (a, b) = (root(&mut parent, r.from), root(&mut parent, r.to));
        parent[a.max(b)] = a.min(b);
    }
    let mut found: BTreeMap<usize, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (node, _) in routed.iter().enumerate().filter(|(_, r)| **r) {
        let group = root(&mut parent, node);
        found.entry(group).or_default().0.push(node);
    }
    for (ix, r) in map.routes.iter().enumerate() {
        let group = root(&mut parent, r.from);
        found.entry(group).or_default().1.push(ix);
    }
    let mut groups: Vec<_> = found.into_values().collect();
    groups.sort_by_key(|(nodes, _)| std::cmp::Reverse(nodes.len()));
    let loose = (0..routed.len()).filter(|n| !routed[*n]).collect();
    (groups, loose)
}

/// The column of each node, and the routes that lead back and so do not
/// count for it.
fn columns(
    map: &RoutingMap,
    nodes: &[usize],
    routes: &[usize],
) -> (HashMap<usize, usize>, Vec<usize>) {
    let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut entries: HashMap<usize, usize> = HashMap::new();
    for ix in routes {
        let r = &map.routes[*ix];
        out.entry(r.from).or_default().push(*ix);
        *entries.entry(r.to).or_default() += 1;
    }
    // Walk from where messages come in; a route to a node still being walked
    // closes a loop.
    let mut starts = nodes.to_vec();
    starts.sort_by_key(|n| entries.get(n).copied().unwrap_or(0) > 0);
    let mut back = Vec::new();
    let mut state: HashMap<usize, bool> = HashMap::new(); // true: being walked
    for start in starts {
        if state.contains_key(&start) {
            continue;
        }
        state.insert(start, true);
        let mut open = vec![(start, 0)];
        while let Some((node, next)) = open.last_mut() {
            let Some(route) = out.get(node).and_then(|r| r.get(*next)) else {
                state.insert(*node, false);
                open.pop();
                continue;
            };
            *next += 1;
            let to = map.routes[*route].to;
            match state.get(&to) {
                Some(true) => back.push(*route),
                Some(false) => {}
                None => {
                    state.insert(to, true);
                    open.push((to, 0));
                }
            }
        }
    }

    // The longest way in decides the column.
    for ix in &back {
        *entries.entry(map.routes[*ix].to).or_default() -= 1;
    }
    let mut column: HashMap<usize, usize> = HashMap::new();
    let mut ready: VecDeque<usize> = nodes
        .iter()
        .copied()
        .filter(|n| entries.get(n).copied().unwrap_or(0) == 0)
        .collect();
    let sources: Vec<usize> = ready.iter().copied().collect();
    while let Some(node) = ready.pop_front() {
        let at = *column.entry(node).or_insert(0);
        for ix in out.get(&node).into_iter().flatten() {
            if back.contains(ix) {
                continue;
            }
            let to = map.routes[*ix].to;
            let c = column.entry(to).or_insert(0);
            *c = (*c).max(at + 1);
            let left = entries.entry(to).or_default();
            *left -= 1;
            if *left == 0 {
                ready.push_back(to);
            }
        }
    }
    // What nothing leads to stands right before what it leads to.
    for node in sources {
        let nearest = (out.get(&node).into_iter().flatten())
            .filter(|ix| !back.contains(ix))
            .filter_map(|ix| column.get(&map.routes[*ix].to))
            .min();
        if let Some(nearest) = nearest {
            column.insert(node, nearest - 1);
        }
    }
    (column, back)
}

/// How many written keys and plain lines meet on one side of a node.
#[derive(Clone, Copy, Default)]
struct Side {
    keys: usize,
    lines: usize,
}

impl Side {
    fn line_h(self) -> f32 {
        LINE_H.min(LINES_MAX / self.lines.max(1) as f32)
    }

    fn height(self) -> f32 {
        self.keys as f32 * KEY_H + self.lines as f32 * self.line_h()
    }
}

/// Places one group below `top` and returns where it ends.
fn place_group(
    map: &RoutingMap,
    nodes: &[usize],
    routes: &[usize],
    top: f32,
    out: &mut Layout,
) -> f32 {
    let (column, back) = columns(map, nodes, routes);

    // A key is written where fewer keys meet, so that they do not pile up.
    let mut keyed: (HashMap<usize, usize>, HashMap<usize, usize>) = Default::default();
    for r in routes.iter().map(|ix| &map.routes[*ix]) {
        if !r.keys.is_empty() {
            *keyed.0.entry(r.from).or_default() += 1;
            *keyed.1.entry(r.to).or_default() += 1;
        }
    }
    let at_start = |ix: usize| {
        let r = &map.routes[ix];
        !r.keys.is_empty() && !back.contains(&ix) && keyed.1[&r.to] > keyed.0[&r.from]
    };
    let mut leaving: HashMap<usize, Side> = HashMap::new();
    let mut entering: HashMap<usize, Side> = HashMap::new();
    for &ix in routes {
        let r = &map.routes[ix];
        let has_key = !r.keys.is_empty();
        for (side, written) in [
            (leaving.entry(r.from).or_default(), has_key && at_start(ix)),
            (entering.entry(r.to).or_default(), has_key && !at_start(ix)),
        ] {
            if written {
                side.keys += 1;
            } else {
                side.lines += 1;
            }
        }
    }
    let side = |sides: &HashMap<usize, Side>, n: usize| sides.get(&n).copied().unwrap_or_default();

    // Cells: the nodes, and one for each column a line runs past.
    let mut cells: Vec<Cell> = Vec::new();
    let mut in_column: Vec<Vec<usize>> =
        vec![Vec::new(); column.values().max().map_or(1, |c| c + 1)];
    let mut cell_of: HashMap<usize, usize> = HashMap::new();
    for &node in nodes {
        let ports = side(&leaving, node)
            .height()
            .max(side(&entering, node).height());
        cell_of.insert(node, cells.len());
        in_column[column[&node]].push(cells.len());
        cells.push(Cell {
            h: NODE_H.max(ports + 8.),
            before: Vec::new(),
            after: Vec::new(),
            y: 0.,
        });
    }
    let mut chains: HashMap<usize, Vec<usize>> = HashMap::new();
    for &ix in routes.iter().filter(|ix| !back.contains(ix)) {
        let r = &map.routes[ix];
        let mut chain = vec![cell_of[&r.from]];
        for passed in &mut in_column[column[&r.from] + 1..column[&r.to]] {
            passed.push(cells.len());
            chain.push(cells.len());
            cells.push(Cell {
                h: PASS_H,
                before: Vec::new(),
                after: Vec::new(),
                y: 0.,
            });
        }
        chain.push(cell_of[&r.to]);
        for pair in chain.windows(2) {
            cells[pair[0]].after.push(pair[1]);
            cells[pair[1]].before.push(pair[0]);
        }
        chains.insert(ix, chain);
    }

    order(&cells, &mut in_column);
    settle(&mut cells, &in_column);
    let highest = cells.iter().map(|c| c.y).fold(f32::INFINITY, f32::min);
    let mut bottom = top;
    for cell in &mut cells {
        cell.y += top - highest;
        bottom = bottom.max(cell.y + cell.h);
    }
    let x_of = |column: usize| column as f32 * (NODE_W + COL_GAP);
    for &node in nodes {
        let cell = &cells[cell_of[&node]];
        let x = x_of(column[&node]);
        out.nodes[node] = Place {
            x,
            y: cell.y,
            h: cell.h,
        };
        out.width = out.width.max(x + NODE_W);
    }

    // Where each line meets its nodes: in the order of its other ends, with
    // those that run back at the bottom.
    let mut start_y: HashMap<usize, f32> = HashMap::new();
    let mut end_y: HashMap<usize, f32> = HashMap::new();
    for &node in nodes {
        for start in [true, false] {
            let other = |ix: &usize| match chains.get(ix) {
                Some(c) if start => cells[c[1]].middle(),
                Some(c) => cells[c[c.len() - 2]].middle(),
                None => f32::INFINITY,
            };
            let mut here: Vec<usize> = (routes.iter().copied())
                .filter(|ix| {
                    let r = &map.routes[*ix];
                    node == if start { r.from } else { r.to }
                })
                .collect();
            here.sort_by(|a, b| other(a).total_cmp(&other(b)));
            let sides = side(if start { &leaving } else { &entering }, node);
            let mut y = cells[cell_of[&node]].middle() - sides.height() / 2.;
            for ix in here {
                let written = !map.routes[ix].keys.is_empty() && at_start(ix) == start;
                let h = if written { KEY_H } else { sides.line_h() };
                let ys = if start { &mut start_y } else { &mut end_y };
                ys.insert(ix, y + h / 2.);
                y += h;
            }
        }
    }

    let mut lanes = 0;
    for &ix in routes {
        let r = &map.routes[ix];
        let mut points = vec![(x_of(column[&r.from]) + NODE_W, start_y[&ix])];
        let lane = match chains.get(&ix) {
            Some(chain) => {
                for (step, cell) in chain[1..chain.len() - 1].iter().enumerate() {
                    let x = x_of(column[&r.from] + 1 + step);
                    let y = cells[*cell].middle();
                    points.extend([(x, y), (x + NODE_W, y)]);
                }
                None
            }
            None => {
                lanes += 1;
                out.width = out.width.max(points[0].0 + LANE_REACH);
                Some(bottom + ROW_GAP + (lanes - 1) as f32 * LANE_H)
            }
        };
        points.push((x_of(column[&r.to]), end_y[&ix]));
        out.lines.push(Line {
            route: ix,
            points,
            lane,
            key_at_start: at_start(ix),
        });
    }
    if lanes > 0 {
        bottom += ROW_GAP + lanes as f32 * LANE_H;
    }
    out.height = out.height.max(bottom);
    bottom
}

/// Orders each column by where its neighbours are, so that few lines cross.
fn order(cells: &[Cell], in_column: &mut [Vec<usize>]) {
    let mut rank = vec![0.; cells.len()];
    let set_ranks = |rank: &mut Vec<f32>, column: &[usize]| {
        for (place, cell) in column.iter().enumerate() {
            rank[*cell] = place as f32 / column.len() as f32;
        }
    };
    for column in in_column.iter() {
        set_ranks(&mut rank, column);
    }
    let count = in_column.len();
    for sweep in 0..SWEEPS {
        let forward = sweep % 2 == 0;
        for step in 0..count {
            let at = if forward { step } else { count - 1 - step };
            let weight = |cell: usize| {
                let near = if forward {
                    &cells[cell].before
                } else {
                    &cells[cell].after
                };
                match near.is_empty() {
                    true => rank[cell],
                    false => near.iter().map(|c| rank[*c]).sum::<f32>() / near.len() as f32,
                }
            };
            let mut keyed: Vec<_> = in_column[at].iter().map(|c| (weight(*c), *c)).collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            in_column[at] = keyed.into_iter().map(|(_, c)| c).collect();
            set_ranks(&mut rank, &in_column[at]);
        }
    }
}

/// Moves cells towards the middle of their neighbours without changing their
/// order or letting them overlap.
fn settle(cells: &mut [Cell], in_column: &[Vec<usize>]) {
    for column in in_column {
        let mut y = 0.;
        for &cell in column {
            cells[cell].y = y;
            y += cells[cell].h + ROW_GAP;
        }
    }
    let count = in_column.len();
    for sweep in 0..SWEEPS {
        let forward = sweep % 2 == 0;
        for step in 0..count {
            let column = &in_column[if forward { step } else { count - 1 - step }];
            let wanted: Vec<f32> = column
                .iter()
                .map(|&c| {
                    let cell = &cells[c];
                    let near = if forward { &cell.before } else { &cell.after };
                    if near.is_empty() {
                        return cell.y;
                    }
                    let sum: f32 = near.iter().map(|n| cells[*n].middle()).sum();
                    sum / near.len() as f32 - cell.h / 2.
                })
                .collect();
            // Pushed down only, and pushed up only: both keep the distances,
            // and so does the middle of the two.
            let mut down = wanted.clone();
            for ix in 1..column.len() {
                let free = down[ix - 1] + cells[column[ix - 1]].h + ROW_GAP;
                down[ix] = down[ix].max(free);
            }
            let mut up = wanted;
            for ix in (1..column.len()).rev() {
                let free = up[ix] - cells[column[ix - 1]].h - ROW_GAP;
                up[ix - 1] = up[ix - 1].min(free);
            }
            for (ix, &cell) in column.iter().enumerate() {
                cells[cell].y = (down[ix] + up[ix]) / 2.;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekmq_core::{NodeKind, Route, RouteKind, RouteNode};

    fn map(nodes: usize, routes: &[(usize, usize, &str)]) -> RoutingMap {
        RoutingMap {
            nodes: (0..nodes)
                .map(|n| RouteNode {
                    kind: NodeKind::Queue,
                    name: n.to_string(),
                    type_name: String::new(),
                    messages: 0,
                    missing: false,
                })
                .collect(),
            routes: routes
                .iter()
                .map(|(from, to, key)| Route {
                    from: *from,
                    to: *to,
                    kind: RouteKind::Binding,
                    keys: key.split_whitespace().map(String::from).collect(),
                })
                .collect(),
        }
    }

    fn column(place: Place) -> usize {
        (place.x / (NODE_W + COL_GAP)).round() as usize
    }

    fn assert_no_overlap(layout: &Layout) {
        for (ix, a) in layout.nodes.iter().enumerate() {
            for b in &layout.nodes[ix + 1..] {
                let apart = a.x != b.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{a:?} {b:?}");
            }
            assert!(a.y >= 0. && a.y + a.h <= layout.height);
            assert!(a.x + NODE_W <= layout.width);
        }
    }

    #[test]
    fn an_empty_map_takes_no_room() {
        assert_eq!(lay_out(&map(0, &[]), 1000.), Layout::default());
    }

    #[test]
    fn steps_go_from_left_to_right() {
        // orders -> two queues -> dlx -> dlq, and orders -> dlq directly.
        let m = map(
            5,
            &[
                (0, 1, "a"),
                (0, 2, "b"),
                (1, 3, ""),
                (2, 3, ""),
                (3, 4, ""),
                (0, 4, ""),
            ],
        );
        let l = lay_out(&m, 1000.);
        let columns: Vec<_> = l.nodes.iter().map(|n| column(*n)).collect();
        assert_eq!(columns, [0, 1, 1, 2, 3]);
        assert_no_overlap(&l);
        // The long way round passes two columns.
        assert_eq!(l.lines[5].points.len(), 6);
        assert!(l.lines.iter().all(|line| line.lane.is_none()));
        assert_eq!(l.loose_from, None);
    }

    #[test]
    fn loops_run_back_underneath() {
        // work -> dlx -> retry -> work, fed by an exchange; and a self loop.
        let m = map(
            5,
            &[(0, 1, ""), (1, 2, ""), (2, 3, ""), (3, 1, "k"), (4, 4, "")],
        );
        let l = lay_out(&m, 1000.);
        assert_eq!(column(l.nodes[1]), 1);
        assert_eq!(column(l.nodes[3]), 3);
        let lane = l.lines[3].lane.unwrap();
        assert!(l.nodes[..4].iter().all(|n| n.y + n.h < lane));
        assert!(l.lines[4].lane.is_some());
        assert!(l.nodes[4].y > lane);
        assert_no_overlap(&l);
    }

    #[test]
    fn a_loop_nothing_leads_into_is_placed_too() {
        let l = lay_out(&map(3, &[(0, 1, ""), (1, 2, ""), (2, 0, "")]), 1000.);
        assert_eq!(l.lines.iter().filter(|line| line.lane.is_some()).count(), 1);
        assert_no_overlap(&l);
    }

    #[test]
    fn nodes_without_routes_are_wrapped_below() {
        let l = lay_out(&map(6, &[(0, 1, "")]), 2. * NODE_W + ROW_GAP);
        assert!(l.loose_from.unwrap() > l.nodes[0].y + l.nodes[0].h);
        assert_eq!(l.nodes[2].y, l.nodes[3].y);
        assert_eq!(l.nodes[2].x, l.nodes[4].x);
        assert!(l.nodes[4].y > l.nodes[2].y);
        assert_no_overlap(&l);
    }

    #[test]
    fn keys_get_a_line_each_where_fewer_meet() {
        // Many keys into one queue from many exchanges: written at the start.
        let many: Vec<_> = (1..9).map(|n| (n, 0, "k")).collect();
        let l = lay_out(&map(9, &many), 1000.);
        assert!(l.lines.iter().all(|line| line.key_at_start));
        assert_eq!(l.nodes[0].h, 8. * LINE_H + 8.);

        // One exchange to many queues: written at the end, one per queue.
        let many: Vec<_> = (1..9).map(|n| (0, n, "k")).collect();
        let l = lay_out(&map(9, &many), 1000.);
        assert!(l.lines.iter().all(|line| !line.key_at_start));
        assert_no_overlap(&l);
    }

    #[test]
    fn a_large_broker_is_laid_out_quickly() {
        let mut routes = Vec::new();
        for n in 0..3000 {
            routes.push((n % 50, 50 + n, "key"));
            routes.push((50 + n, 3050, ""));
        }
        let start = std::time::Instant::now();
        let l = lay_out(&map(3051, &routes), 1000.);
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert_eq!(l.lines.len(), 6000);
    }
}
