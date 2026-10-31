//! What the node canvas keeps besides egui-snarl's graph, like ComfyUI:
//!
//! - **A node's mode**: Bypass (Ctrl+B) leaves it out, and what is wired into it goes on to what it
//!   feeds where the pins fit; Mute (Ctrl+M) leaves it out with its wires ([`active_graph`]).
//! - **A node's own title and colour** (its menu or Properties).
//! - **Groups** (Ctrl+G around the selected nodes, or the canvas menu): a coloured box with a title
//!   bar under the nodes. Dragging the bar moves the group with the nodes in it; the corner resizes
//!   it; double-click renames it; right-click: rename, colour, fit to its nodes, remove.
//! - **The minimap** in the canvas corner: the whole graph and the part on screen; click or drag
//!   in it to move there.
//!
//! The canvas is saved as `{"snarl": ..., "meta": ..., "groups": ...}` ([`to_json`]); a file of
//! the graph alone (before these) still opens ([`from_json`]).

use serde::{Deserialize, Serialize};

use super::*;

/// Height of a group's title bar (graph units).
const GROUP_BAR: f32 = 34.0;
/// Space between a group's edge and its nodes (graph units).
const GROUP_PAD: f32 = 24.0;
/// The minimap's size on screen.
const MAP_SIZE: egui::Vec2 = egui::vec2(200.0, 136.0);

/// The colours a node or group can have (ComfyUI's set).
pub(super) const COLORS: [(&str, [u8; 3]); 8] = [
    ("Red", [200, 72, 72]),
    ("Brown", [168, 112, 70]),
    ("Green", [84, 164, 84]),
    ("Blue", [74, 112, 204]),
    ("Pale blue", [112, 164, 204]),
    ("Cyan", [60, 172, 172]),
    ("Purple", [152, 92, 204]),
    ("Yellow", [204, 172, 60]),
];

/// The colour of a bypassed node (ComfyUI's purple).
const BYPASS: Color32 = Color32::from_rgb(160, 80, 200);

/// Whether a node takes part in a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum NodeMode {
    #[default]
    Normal,
    /// Left out; its inputs go on to what it feeds where the pins fit.
    Bypass,
    /// Left out with its wires.
    Mute,
}

/// A node's mode, title and colour.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct NodeMeta {
    #[serde(default)]
    pub mode: NodeMode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
}

impl NodeMeta {
    fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// A group: a titled box in graph coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Group {
    pub title: String,
    pub min: (f32, f32),
    pub max: (f32, f32),
    pub color: [u8; 3],
}

impl Group {
    pub(super) fn rect(&self) -> Rect {
        Rect::from_min_max(Pos2::new(self.min.0, self.min.1), Pos2::new(self.max.0, self.max.1))
    }

    fn set_rect(&mut self, r: Rect) {
        self.min = (r.min.x, r.min.y);
        self.max = (r.max.x, r.max.y);
    }

    /// A group around `nodes` (graph rects).
    fn around(nodes: &[Rect], title: &str, color: [u8; 3]) -> Self {
        let mut g = Group { title: title.to_string(), min: (0.0, 0.0), max: (0.0, 0.0), color };
        g.fit(nodes);
        g
    }

    /// Fit the box around `nodes` with room for the title bar.
    fn fit(&mut self, nodes: &[Rect]) {
        let bounds = nodes.iter().fold(Rect::NOTHING, |b, r| b.union(*r));
        if bounds.is_positive() {
            let r = Rect::from_min_max(
                bounds.min - egui::vec2(GROUP_PAD, GROUP_PAD + GROUP_BAR),
                bounds.max + egui::vec2(GROUP_PAD, GROUP_PAD),
            );
            self.set_rect(r);
        }
    }
}

/// The canvas's extras: node meta by node id, and the groups.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Extras {
    #[serde(default)]
    pub meta: BTreeMap<usize, NodeMeta>,
    #[serde(default)]
    pub groups: Vec<Group>,
}

impl Extras {
    pub(super) fn mode(&self, node: NodeId) -> NodeMode {
        self.meta.get(&node.0).map_or(NodeMode::Normal, |m| m.mode)
    }

    /// Meta of nodes that are gone, and meta that says nothing, is dropped.
    pub(super) fn prune(&mut self, snarl: &Snarl<NodeKind>) {
        self.meta.retain(|id, m| snarl.get_node(NodeId(*id)).is_some() && !m.is_plain());
    }

    /// Set `mode` on `nodes`, or back to normal when they all have it already.
    pub(super) fn toggle(&mut self, nodes: &[NodeId], mode: NodeMode) {
        let all = nodes.iter().all(|n| self.mode(*n) == mode);
        for n in nodes {
            self.meta.entry(n.0).or_default().mode = if all { NodeMode::Normal } else { mode };
        }
    }
}

/// A canvas: the graph and its extras.
pub(super) type Canvas = (Snarl<NodeKind>, Extras);

/// The saved canvas, borrowed.
#[derive(Serialize)]
struct SavedRef<'a> {
    snarl: &'a Snarl<NodeKind>,
    meta: &'a BTreeMap<usize, NodeMeta>,
    groups: &'a [Group],
}

#[derive(Deserialize)]
struct Saved {
    snarl: Snarl<NodeKind>,
    #[serde(default)]
    meta: BTreeMap<usize, NodeMeta>,
    #[serde(default)]
    groups: Vec<Group>,
}

/// The canvas as JSON (the file, workflows, undo steps).
pub(super) fn to_json(snarl: &Snarl<NodeKind>, extras: &Extras, pretty: bool) -> String {
    let saved = SavedRef { snarl, meta: &extras.meta, groups: &extras.groups };
    let json = if pretty { serde_json::to_string_pretty(&saved) } else { serde_json::to_string(&saved) };
    json.unwrap_or_default()
}

/// A canvas from JSON: the saved canvas, or the graph alone as saved before groups.
pub(super) fn from_json(text: &str) -> Result<Canvas, String> {
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str::<Saved>(text) {
        Ok(s) => Ok((s.snarl, Extras { meta: s.meta, groups: s.groups })),
        Err(e) => match serde_json::from_str::<Snarl<NodeKind>>(text) {
            Ok(snarl) => Ok((snarl, Extras::default())),
            Err(_) => Err(e.to_string()),
        },
    }
}

/// The graph a run uses: bypassed and muted nodes are left out. A bypassed node's sources are
/// wired on to what it fed where the pins fit (a chain of bypassed nodes passes through).
pub(super) fn active_graph(snarl: &Snarl<NodeKind>, extras: &Extras) -> Graph {
    let mut graph = graph_of(snarl);
    let left_out: Vec<(usize, NodeMode)> = extras
        .meta
        .iter()
        .filter(|(id, m)| m.mode != NodeMode::Normal && snarl.get_node(NodeId(**id)).is_some())
        .map(|(id, m)| (*id, m.mode))
        .collect();
    for (id, mode) in left_out {
        if mode == NodeMode::Bypass {
            let into: Vec<(usize, usize)> = graph.wires.iter().filter(|w| w.to.0 == id).map(|w| w.from).collect();
            let out_of: Vec<(usize, usize)> = graph.wires.iter().filter(|w| w.from.0 == id).map(|w| w.to).collect();
            let pin_out = |(node, i): (usize, usize)| {
                graph.nodes.iter().find(|n| n.id == node).and_then(|n| n.kind.outputs().get(i).copied())
            };
            let pin_in = |(node, i): (usize, usize)| {
                graph.nodes.iter().find(|n| n.id == node).and_then(|n| n.kind.inputs().get(i).copied())
            };
            let mut through = Vec::new();
            for from in &into {
                for to in &out_of {
                    let fits = pin_out(*from).zip(pin_in(*to)).is_some_and(|(o, i)| nodes::can_connect(o, i));
                    let taken = graph.wires.iter().any(|w| w.from == *from && w.to == *to);
                    if fits && !taken && from.0 != to.0 {
                        through.push(Wire { from: *from, to: *to });
                    }
                }
            }
            graph.wires.extend(through);
        }
        graph.wires.retain(|w| w.from.0 != id && w.to.0 != id);
        graph.nodes.retain(|n| n.id != id);
    }
    graph
}

/// "2 nodes are bypassed or muted: left out of the run", when some are.
pub(super) fn left_out_note(snarl: &Snarl<NodeKind>, extras: &Extras) -> Option<String> {
    let n = snarl.node_ids().filter(|(id, _)| extras.mode(*id) != NodeMode::Normal).count();
    match n {
        0 => None,
        1 => Some("1 node is bypassed or muted: left out of the run (Ctrl+B / Ctrl+M on it brings it back)".into()),
        n => Some(format!("{n} nodes are bypassed or muted: left out of the run")),
    }
}

pub(super) fn color32([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// A node's frame for its mode and colour (`default`: its usual frame).
pub(super) fn node_look(default: egui::Frame, meta: Option<&NodeMeta>) -> egui::Frame {
    let Some(meta) = meta else { return default };
    let mut frame = default;
    if let Some(c) = meta.color {
        frame.fill = Palette::PANEL_BODY.lerp_to_gamma(color32(c), 0.16);
    }
    match meta.mode {
        NodeMode::Normal => {}
        NodeMode::Bypass => {
            frame.fill = frame.fill.lerp_to_gamma(BYPASS, 0.35);
            frame.stroke = Stroke::new(2.0_f32, BYPASS);
        }
        NodeMode::Mute => {
            frame.fill = frame.fill.lerp_to_gamma(Color32::BLACK, 0.45);
            frame.stroke = Stroke::new(1.5_f32, Palette::TEXT_FAINT);
        }
    }
    frame
}

/// A row of colour swatches (and "none" when `none` is offered). True when one was clicked.
pub(super) fn color_row(ui: &mut Ui, current: &mut Option<[u8; 3]>, none: bool) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if none {
            let resp = ui.selectable_label(current.is_none(), "none").on_hover_text("The node kind's colour");
            if resp.clicked() {
                *current = None;
                changed = true;
            }
        }
        for (name, c) in COLORS {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
            let on = *current == Some(c);
            ui.painter().rect_filled(rect, CornerRadius::same(4), color32(c));
            if on || resp.hovered() {
                let stroke = Stroke::new(2.0_f32, if on { Color32::WHITE } else { Palette::TEXT_DIM });
                ui.painter().rect_stroke(rect, CornerRadius::same(4), stroke, egui::StrokeKind::Outside);
            }
            if resp.on_hover_text(name).clicked() {
                *current = Some(c);
                changed = true;
            }
        }
    });
    changed
}

/// A node's title, colour and mode (its menu and Properties).
pub(super) fn meta_editor(ui: &mut Ui, meta: &mut NodeMeta, default_title: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Title").small().color(Palette::TEXT_DIM));
        ui.add(TextEdit::singleline(&mut meta.title).hint_text(default_title).desired_width(180.0));
    });
    color_row(ui, &mut meta.color, true);
    ui.horizontal(|ui| {
        for (mode, label, tip) in [
            (NodeMode::Normal, "Active", "Takes part in the run"),
            (NodeMode::Bypass, "Bypass", "Left out; what is wired into it goes on where the pins fit (Ctrl+B)"),
            (NodeMode::Mute, "Mute", "Left out with its wires (Ctrl+M)"),
        ] {
            if ui.selectable_label(meta.mode == mode, label).on_hover_text(tip).clicked() {
                meta.mode = mode;
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------------------------

/// The canvas view this frame (egui-snarl's viewport): screen rect, scale and offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    pub rect: Rect,
    pub scale: f32,
    pub offset: egui::Vec2,
}

impl View {
    pub(super) fn of(v: &egui_snarl::ui::Viewport) -> Self {
        View { rect: v.rect, scale: v.scale, offset: v.offset }
    }

    pub(super) fn to_screen(self, p: Pos2) -> Pos2 {
        p * self.scale - self.offset + self.rect.center().to_vec2()
    }

    pub(super) fn to_graph(self, p: Pos2) -> Pos2 {
        (p + self.offset - self.rect.center().to_vec2()) / self.scale
    }

    fn screen_rect(self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }

    /// The graph part on screen.
    fn graph_rect(self) -> Rect {
        Rect::from_min_max(self.to_graph(self.rect.min), self.to_graph(self.rect.max))
    }
}

/// Move the view so `graph` is at the canvas centre (scale kept, or `scale`).
pub(super) fn centre_on(ns: &NodesState, ctx: &egui::Context, graph: Pos2, scale: Option<f32>) {
    let (Some(id), Some(view)) = (ns.canvas_id, ns.view) else { return };
    let scale = scale.unwrap_or(view.scale).clamp(0.2, 5.0);
    Snarl::<NodeKind>::set_view_at(CANVAS, id, ctx, graph.to_vec2() * scale, scale);
    ctx.request_repaint();
}

/// Move the view by a screen delta (the middle-drag pan).
pub(super) fn pan_by(ns: &NodesState, ctx: &egui::Context, delta: egui::Vec2) {
    let Some(id) = ns.canvas_id else { return };
    if let Some((offset, scale)) = Snarl::<NodeKind>::view_at(CANVAS, id, ctx) {
        Snarl::<NodeKind>::set_view_at(CANVAS, id, ctx, offset - delta, scale);
        ctx.request_repaint();
    }
}

/// All there is in the graph (nodes and groups), in graph coordinates.
pub(super) fn graph_bounds(ns: &NodesState) -> Rect {
    let nodes = ns.node_rects.iter().fold(Rect::NOTHING, |b, (_, _, g)| b.union(*g));
    ns.extras.groups.iter().fold(nodes, |b, g| b.union(g.rect()))
}

// ---------------------------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------------------------

/// Paint the groups (under the nodes: from the viewer's background).
pub(super) fn paint_groups(painter: &egui::Painter, view: &View, groups: &[Group], renaming: Option<usize>) {
    for (i, g) in groups.iter().enumerate() {
        let r = view.screen_rect(g.rect());
        let c = color32(g.color);
        let round = CornerRadius::same((6.0 * view.scale).round().clamp(2.0, 12.0) as u8);
        painter.rect_filled(r, round, c.gamma_multiply(0.14));
        painter.rect_stroke(r, round, Stroke::new(1.5_f32, c.gamma_multiply(0.75)), egui::StrokeKind::Inside);
        let bar = Rect::from_min_size(r.min, egui::vec2(r.width(), GROUP_BAR * view.scale));
        let bar_round = CornerRadius { nw: round.nw, ne: round.ne, sw: 0, se: 0 };
        painter.rect_filled(bar, bar_round, c.gamma_multiply(0.42));
        if renaming != Some(i) {
            let font = FontId::proportional((16.0 * view.scale).max(6.0));
            let title = if g.title.trim().is_empty() { "Group" } else { g.title.trim() };
            painter.with_clip_rect(bar.intersect(painter.clip_rect())).text(
                bar.left_center() + egui::vec2(10.0 * view.scale, 0.0),
                Align2::LEFT_CENTER,
                title,
                font,
                Palette::TEXT,
            );
        }
        // The resize corner.
        let s = 12.0 * view.scale;
        let corner = r.max - egui::vec2(3.0, 3.0);
        painter.add(egui::Shape::convex_polygon(
            vec![corner, corner - egui::vec2(s, 0.0), corner - egui::vec2(0.0, s)],
            c.gamma_multiply(0.75),
            Stroke::NONE,
        ));
    }
}

/// Make a group around `nodes` (or an empty one at `at`, graph coordinates).
pub(super) fn add_group(ns: &mut NodesState, nodes: &[NodeId], at: Option<Pos2>) {
    let rects: Vec<Rect> = ns.node_rects.iter().filter(|(id, ..)| nodes.contains(id)).map(|(_, _, g)| *g).collect();
    let color = COLORS[3 + ns.extras.groups.len() % 5].1;
    let group = if rects.is_empty() {
        let at = at.or_else(|| canvas_centre(ns)).unwrap_or(Pos2::new(40.0, 40.0));
        let mut g = Group::around(&[], "Group", color);
        g.set_rect(Rect::from_min_size(at, egui::vec2(420.0, 300.0)));
        g
    } else {
        Group::around(&rects, "Group", color)
    };
    ns.extras.groups.push(group);
    ns.group_renaming = Some(ns.extras.groups.len() - 1);
}

/// What the groups' title bars and corners were asked to do this frame.
enum GroupAct {
    Move(usize, egui::Vec2),
    Resize(usize, egui::Vec2),
    Rename(usize),
    Fit(usize),
    Remove(usize),
}

/// The groups' title bars (drag, double-click, right-click) and corners (resize). Called after
/// the canvas is drawn, so these sit on top of it.
pub(super) fn groups_ui(ns: &mut NodesState, ui: &mut Ui) {
    let Some(view) = ns.view else { return };
    let ctx = ui.ctx().clone();
    let hover = ctx.input(|i| i.pointer.hover_pos());
    let over_node = hover.is_some_and(|p| ns.node_rects.iter().any(|(_, s, _)| s.contains(p)));
    let mut acts = Vec::new();
    let renaming = ns.group_renaming;
    for (i, g) in ns.extras.groups.iter_mut().enumerate() {
        let r = view.screen_rect(g.rect());
        let bar = Rect::from_min_size(r.min, egui::vec2(r.width(), GROUP_BAR * view.scale));
        let corner = Rect::from_min_max(r.max - egui::vec2(16.0, 16.0), r.max);
        let id = ui.id().with(("nodes-group", i));
        let held = ctx.is_being_dragged(id) || ctx.is_being_dragged(id.with("corner"));
        if over_node && !held {
            continue;
        }
        if renaming == Some(i) {
            continue;
        }
        let resp = ui.interact(bar.intersect(view.rect), id, Sense::click_and_drag());
        if resp.dragged() {
            acts.push(GroupAct::Move(i, resp.drag_delta() / view.scale));
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.double_clicked() {
            acts.push(GroupAct::Rename(i));
        }
        resp.context_menu(|ui| {
            ui.set_min_width(220.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Title").small().color(Palette::TEXT_DIM));
                ui.add(TextEdit::singleline(&mut g.title).desired_width(160.0));
            });
            let mut c = Some(g.color);
            if color_row(ui, &mut c, false) {
                g.color = c.unwrap_or(g.color);
            }
            ui.separator();
            if ui.button("Fit to its nodes").clicked() {
                acts.push(GroupAct::Fit(i));
                ui.close_menu();
            }
            if ui.button(format!("{} Remove group", icons::TRASH)).on_hover_text("The nodes stay").clicked() {
                acts.push(GroupAct::Remove(i));
                ui.close_menu();
            }
        });
        let resize = ui.interact(corner.intersect(view.rect), id.with("corner"), Sense::drag());
        if resize.dragged() {
            acts.push(GroupAct::Resize(i, resize.drag_delta() / view.scale));
        }
        if resize.hovered() || resize.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
    }
    for act in acts {
        match act {
            GroupAct::Move(i, d) => move_group(ns, i, d),
            GroupAct::Resize(i, d) => {
                let g = &mut ns.extras.groups[i];
                let r = g.rect();
                let max = (r.max + d).max(r.min + egui::vec2(160.0, GROUP_BAR + 40.0));
                g.set_rect(Rect::from_min_max(r.min, max));
            }
            GroupAct::Rename(i) => ns.group_renaming = Some(i),
            GroupAct::Fit(i) => {
                let inside = inside(ns, i);
                let rects: Vec<Rect> =
                    ns.node_rects.iter().filter(|(id, ..)| inside.contains(id)).map(|(_, _, g)| *g).collect();
                ns.extras.groups[i].fit(&rects);
            }
            GroupAct::Remove(i) => {
                ns.extras.groups.remove(i);
            }
        }
    }
    rename_box(ns, ui, &view);
}

/// The nodes whose middle is in group `i`.
fn inside(ns: &NodesState, i: usize) -> Vec<NodeId> {
    let r = ns.extras.groups[i].rect();
    ns.node_rects.iter().filter(|(_, _, g)| r.contains(g.center())).map(|(id, ..)| *id).collect()
}

/// Move group `i` by `d` (graph units) with its nodes and the groups inside it.
fn move_group(ns: &mut NodesState, i: usize, d: egui::Vec2) {
    let outer = ns.extras.groups[i].rect();
    for node in inside(ns, i) {
        if let Some(n) = ns.snarl.get_node_info_mut(node) {
            n.pos += d;
        }
    }
    for (j, g) in ns.extras.groups.iter_mut().enumerate() {
        if j == i || outer.contains_rect(g.rect()) {
            g.set_rect(g.rect().translate(d));
        }
    }
    // The nodes' rects move with them until the canvas draws them again.
    for (_, s, g) in &mut ns.node_rects {
        if outer.contains(g.center()) {
            *g = g.translate(d);
            *s = s.translate(d * ns.view.map_or(1.0, |v| v.scale));
        }
    }
}

/// The title being typed over a group's bar (Enter or a click elsewhere ends it).
fn rename_box(ns: &mut NodesState, ui: &mut Ui, view: &View) {
    let Some(i) = ns.group_renaming else { return };
    let Some(g) = ns.extras.groups.get_mut(i) else {
        ns.group_renaming = None;
        return;
    };
    let r = view.screen_rect(g.rect());
    let bar = Rect::from_min_size(r.min, egui::vec2(r.width().max(160.0), GROUP_BAR * view.scale));
    let id = egui::Id::new(("nodes-group-title", i));
    let mut done = false;
    egui::Area::new(id.with("area")).fixed_pos(bar.min + egui::vec2(6.0, 2.0)).order(egui::Order::Foreground).show(
        ui.ctx(),
        |ui| {
            let edit = ui.add(
                TextEdit::singleline(&mut g.title)
                    .id(id)
                    .desired_width((bar.width() - 12.0).max(120.0))
                    .font(FontId::proportional(15.0)),
            );
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            done = edit.lost_focus();
        },
    );
    if done {
        ns.group_renaming = None;
    }
}

// ---------------------------------------------------------------------------------------------
// The minimap
// ---------------------------------------------------------------------------------------------

/// The minimap in the canvas's bottom-right corner: click or drag to move the view there.
pub(super) fn minimap(ns: &NodesState, ctx: &egui::Context) {
    let (Some(canvas), Some(view)) = (ns.canvas_rect, ns.view) else { return };
    if !ns.show_map || canvas.width() < 2.0 * MAP_SIZE.x || canvas.height() < 2.0 * MAP_SIZE.y {
        return;
    }
    let bounds = graph_bounds(ns);
    if !bounds.is_positive() {
        return;
    }
    let shown = view.graph_rect();
    let all = bounds.union(shown).expand(40.0);
    let at = canvas.max - MAP_SIZE - egui::vec2(12.0, 12.0);
    let mut target = None;
    egui::Area::new(egui::Id::new("nodes-minimap")).fixed_pos(at).order(egui::Order::Middle).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(MAP_SIZE, Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(6), Palette::SIDE.gamma_multiply(0.92));
        p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, Palette::OUTLINE), egui::StrokeKind::Inside);
        let inner = rect.shrink(6.0);
        let k = (inner.width() / all.width()).min(inner.height() / all.height());
        let origin = inner.center() - all.center().to_vec2() * k;
        let to_map = |g: Pos2| origin + g.to_vec2() * k;
        let map_rect = |g: Rect| Rect::from_min_max(to_map(g.min), to_map(g.max));
        for g in &ns.extras.groups {
            p.rect_filled(map_rect(g.rect()), CornerRadius::same(2), color32(g.color).gamma_multiply(0.3));
        }
        for (id, _, g) in &ns.node_rects {
            let Some(kind) = ns.snarl.get_node(*id) else { continue };
            let meta = ns.extras.meta.get(&id.0);
            let color = match meta {
                Some(m) if m.mode == NodeMode::Bypass => BYPASS,
                Some(m) if m.mode == NodeMode::Mute => Palette::TEXT_FAINT,
                Some(NodeMeta { color: Some(c), .. }) => color32(*c),
                _ => kind_look(kind).0,
            };
            p.rect_filled(map_rect(*g), CornerRadius::same(1), color.gamma_multiply(0.85));
        }
        p.rect_stroke(
            map_rect(shown),
            CornerRadius::same(2),
            Stroke::new(1.5_f32, Palette::TEXT),
            egui::StrokeKind::Inside,
        );
        let resp = resp.on_hover_text("The whole graph: click or drag to move there");
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                target = Some(((pos - origin) / k).to_pos2());
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    });
    if let Some(g) = target {
        centre_on(ns, ctx, g, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture_person_shot() -> (Snarl<NodeKind>, NodeId, NodeId, NodeId) {
        let snarl = comfy::template(0);
        let find = |f: fn(&NodeKind) -> bool| snarl.node_ids().find(|(_, k)| f(k)).map(|(id, _)| id).unwrap();
        let picture = find(|k| matches!(k, NodeKind::Picture(_)));
        let person = find(|k| matches!(k, NodeKind::Person(_)));
        let shot = find(|k| matches!(k, NodeKind::Shot(_)));
        (snarl, picture, person, shot)
    }

    /// The graph with its wires in order (the snarl keeps them in a set).
    fn sorted(mut g: Graph) -> Graph {
        g.wires.sort_by_key(|w| (w.from, w.to));
        g
    }

    #[test]
    fn muted_and_bypassed_nodes_are_left_out() {
        let (snarl, picture, person, _) = picture_person_shot();
        let whole = graph_of(&snarl);
        let mut extras = Extras::default();
        extras.toggle(&[person], NodeMode::Mute);
        let g = active_graph(&snarl, &extras);
        assert_eq!(g.nodes.len(), whole.nodes.len() - 1);
        assert!(!g.wires.iter().any(|w| w.from.0 == person.0 || w.to.0 == person.0));
        // Bypassed: a picture's face can not go into a Shot, so nothing passes through.
        extras.toggle(&[person], NodeMode::Bypass);
        let g = active_graph(&snarl, &extras);
        assert!(!g.wires.iter().any(|w| w.from.0 == picture.0));
        // Toggling again brings it back.
        extras.toggle(&[person], NodeMode::Bypass);
        assert_eq!(sorted(active_graph(&snarl, &extras)), sorted(whole));
        extras.prune(&snarl);
        assert!(extras.meta.is_empty(), "plain meta is dropped");
    }

    #[test]
    fn the_saved_canvas_keeps_meta_and_groups_and_old_files_still_open() {
        let (snarl, _, person, _) = picture_person_shot();
        let mut extras = Extras::default();
        extras
            .meta
            .insert(person.0, NodeMeta { mode: NodeMode::Bypass, title: "Her".into(), color: Some(COLORS[0].1) });
        extras.groups.push(Group { title: "People".into(), min: (0.0, 0.0), max: (500.0, 400.0), color: COLORS[3].1 });
        let (back, back_extras) = from_json(&to_json(&snarl, &extras, true)).unwrap();
        assert_eq!(sorted(graph_of(&back)), sorted(graph_of(&snarl)));
        assert_eq!(back_extras, extras);
        let old = serde_json::to_string(&snarl).unwrap();
        let (back, back_extras) = from_json(&old).unwrap();
        assert_eq!(sorted(graph_of(&back)), sorted(graph_of(&snarl)));
        assert_eq!(back_extras, Extras::default());
        assert!(from_json("{not json").is_err());
    }

    #[test]
    fn a_group_fits_its_nodes_with_room_for_the_title() {
        let g = Group::around(
            &[Rect::from_min_size(Pos2::new(100.0, 100.0), egui::vec2(200.0, 100.0))],
            "People",
            COLORS[0].1,
        );
        assert_eq!(g.rect().min, Pos2::new(100.0 - GROUP_PAD, 100.0 - GROUP_PAD - GROUP_BAR));
        assert_eq!(g.rect().max, Pos2::new(300.0 + GROUP_PAD, 200.0 + GROUP_PAD));
    }

    #[test]
    fn the_view_maps_both_ways() {
        let view = View {
            rect: Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(800.0, 600.0)),
            scale: 0.5,
            offset: egui::vec2(200.0, 100.0),
        };
        let p = Pos2::new(123.0, 456.0);
        let back = view.to_graph(view.to_screen(p));
        assert!((back - p).length() < 1e-3);
        // The offset is the graph point at the centre, times the scale.
        assert_eq!(view.to_graph(view.rect.center()), Pos2::new(400.0, 200.0));
    }
}
