//! What makes the node canvas work like ComfyUI's, on top of egui-snarl:
//!
//! - **Middle-mouse drag pans** anywhere, also over nodes ([`pan`]): egui-snarl pans only with a
//!   left drag on empty canvas.
//! - **Double-click the empty canvas: node search** ([`search`]): type, Up/Down, Enter adds the
//!   node where you clicked, Esc closes.
//! - **Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z): undo / redo** of the graph ([`track`]): a snapshot is kept
//!   when the nodes, their settings or the wires change (not when they only move).
//! - **Ctrl+C / Ctrl+V: copy and paste** the selected nodes with the wires between them, through the
//!   clipboard (`bh3-nodes:` + JSON), pasted at the pointer.
//! - **Workflow menu**: New, the templates ([`TEMPLATES`]), Open... and Save as... (`.json`).

use serde::{Deserialize, Serialize};

use super::*;

/// Clipboard text of copied nodes starts with this.
const CLIP: &str = "bh3-nodes:";
/// Undo steps kept.
const UNDO_MAX: usize = 60;

/// The canvas helpers' state.
#[derive(Default)]
pub(super) struct Comfy {
    /// A middle-button drag that started on the canvas is moving the view.
    panning: bool,
    search: Option<Search>,
    undo: Vec<String>,
    redo: Vec<String>,
    /// The graph without positions, and the whole canvas, as last seen.
    last_key: String,
    last_full: String,
}

impl Comfy {
    pub(super) fn searching(&self) -> bool {
        self.search.is_some()
    }
}

/// The node search box.
struct Search {
    /// Where it opened, on screen and in the graph.
    screen: Pos2,
    graph: Pos2,
    text: String,
    index: usize,
    /// The frame it opened (the double-click's own release must not close it).
    opened: u64,
}

/// A screen point in graph coordinates.
fn to_graph(ns: &NodesState, screen: Pos2) -> Pos2 {
    ns.view.map_or(Pos2::new(40.0, 40.0), |v| v.to_graph(screen))
}

fn over_node(ns: &NodesState, pos: Pos2) -> bool {
    ns.node_rects.iter().any(|(_, s, _)| s.contains(pos))
}

/// Middle-mouse drag moves the view.
pub(super) fn pan(ns: &mut NodesState, ctx: &egui::Context) {
    let (pressed, down, delta, pos) = ctx.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Middle),
            i.pointer.middle_down(),
            i.pointer.delta(),
            i.pointer.hover_pos(),
        )
    });
    let in_canvas = pos.zip(ns.canvas_rect).is_some_and(|(p, r)| r.contains(p));
    if pressed && in_canvas {
        ns.comfy.panning = true;
    }
    if !down {
        ns.comfy.panning = false;
    }
    if ns.comfy.panning && delta != egui::Vec2::ZERO {
        canvas::pan_by(ns, ctx, delta);
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }
}

/// Open the search on a double-click of the empty canvas.
pub(super) fn open_search(ns: &mut NodesState, ctx: &egui::Context, frame: u64) {
    let (double, pos) =
        ctx.input(|i| (i.pointer.button_double_clicked(egui::PointerButton::Primary), i.pointer.hover_pos()));
    let Some(pos) = pos.filter(|_| double) else { return };
    if !ns.canvas_rect.is_some_and(|r| r.contains(pos)) || over_node(ns, pos) {
        return;
    }
    ns.comfy.search =
        Some(Search { screen: pos, graph: to_graph(ns, pos), text: String::new(), index: 0, opened: frame });
}

/// The search box: the node kinds whose name or text holds what is typed. Returns the node kind
/// chosen (its [`ADD_KINDS`] index) and where to put it.
pub(super) fn search(ns: &mut NodesState, ctx: &egui::Context, frame: u64) -> Option<(usize, Pos2)> {
    let s = ns.comfy.search.as_mut()?;
    let needle = s.text.trim().to_lowercase();
    let matches: Vec<usize> = ADD_KINDS
        .iter()
        .enumerate()
        .filter(|(_, (name, tip))| {
            needle.is_empty() || name.to_lowercase().contains(&needle) || tip.to_lowercase().contains(&needle)
        })
        .map(|(i, _)| i)
        .collect();
    s.index = s.index.min(matches.len().saturating_sub(1));
    let (down, up, enter, esc) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, Key::Enter),
            i.consume_key(egui::Modifiers::NONE, Key::Escape),
        )
    });
    if down {
        s.index = (s.index + 1).min(matches.len().saturating_sub(1));
    }
    if up {
        s.index = s.index.saturating_sub(1);
    }
    let mut chosen = (enter && !matches.is_empty()).then(|| matches[s.index]);
    let shown = egui::Area::new(egui::Id::new("nodes-search")).fixed_pos(s.screen).order(egui::Order::Foreground).show(
        ctx,
        |ui| {
            widgets::dialog_frame().show(ui, |ui| {
                ui.set_width(300.0);
                let edit = ui.add(
                    TextEdit::singleline(&mut s.text)
                        .id_salt("nodes-search-text")
                        .desired_width(f32::INFINITY)
                        .hint_text(format!("{} Search nodes", icons::SEARCH)),
                );
                if frame == s.opened || !edit.has_focus() {
                    edit.request_focus();
                }
                ui.add_space(4.0);
                if matches.is_empty() {
                    ui.label(RichText::new("No node matches").color(Palette::TEXT_DIM));
                }
                for (row, &i) in matches.iter().enumerate() {
                    let (name, tip) = ADD_KINDS[i];
                    let resp = ui.selectable_label(row == s.index, RichText::new(name).strong());
                    if resp.clicked() {
                        chosen = Some(i);
                    }
                    if resp.hovered() {
                        s.index = row;
                    }
                    ui.label(RichText::new(tip).small().color(Palette::TEXT_FAINT));
                }
                ui.label(RichText::new("Enter adds it · Esc closes").small().color(Palette::TEXT_FAINT));
            });
        },
    );
    let clicked_outside = frame > s.opened + 1
        && ctx.input(|i| i.pointer.any_click())
        && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !shown.response.rect.contains(p));
    let at = s.graph;
    if esc || clicked_outside || chosen.is_some() {
        ns.comfy.search = None;
    }
    chosen.map(|i| (i, at))
}

/// The graph without positions (what undo cares about: nodes, wires, modes, titles, colours,
/// group titles) and the whole canvas.
fn snapshot(snarl: &Snarl<NodeKind>, extras: &Extras) -> (String, String) {
    let nodes: Vec<(usize, &NodeKind)> = snarl.nodes_ids_data().map(|(id, n)| (id.0, &n.value)).collect();
    let wires: Vec<(usize, usize, usize, usize)> =
        snarl.wires().map(|(o, i)| (o.node.0, o.output, i.node.0, i.input)).collect();
    let groups: Vec<(&str, [u8; 3])> = extras.groups.iter().map(|g| (g.title.as_str(), g.color)).collect();
    let key = serde_json::to_string(&(nodes, wires, &extras.meta, groups)).unwrap_or_default();
    let full = canvas::to_json(snarl, extras, false);
    (key, full)
}

/// Keep an undo step when the graph changed (not while dragging, typing into a node is one step
/// per pause, not while a run streams into the Prompt node).
pub(super) fn track(ns: &mut NodesState, ctx: &egui::Context) {
    if ctx.input(|i| i.pointer.any_down()) || ns.run.is_some() {
        return;
    }
    let (key, full) = snapshot(&ns.snarl, &ns.extras);
    let c = &mut ns.comfy;
    if c.last_key.is_empty() {
        (c.last_key, c.last_full) = (key, full);
        return;
    }
    if key != c.last_key {
        c.undo.push(std::mem::take(&mut c.last_full));
        if c.undo.len() > UNDO_MAX {
            c.undo.remove(0);
        }
        c.redo.clear();
        c.last_key = key;
    }
    c.last_full = full;
}

/// Undo (`redo` false) or redo one step.
pub(super) fn step(ns: &mut NodesState, redo: bool) -> bool {
    if ns.run.is_some() {
        return false;
    }
    let c = &mut ns.comfy;
    let (from, to) = if redo { (&mut c.redo, &mut c.undo) } else { (&mut c.undo, &mut c.redo) };
    let Some(text) = from.pop() else { return false };
    let Ok((snarl, extras)) = canvas::from_json(&text) else { return false };
    to.push(std::mem::take(&mut c.last_full));
    ns.snarl = snarl;
    ns.extras = extras;
    ns.group_renaming = None;
    let (key, full) = snapshot(&ns.snarl, &ns.extras);
    (ns.comfy.last_key, ns.comfy.last_full) = (key, full);
    true
}

/// Copied nodes: their kinds and places (relative to the first), and the wires between them.
#[derive(Serialize, Deserialize)]
struct Clip {
    nodes: Vec<((f32, f32), NodeKind)>,
    /// (from node, output, to node, input) as indices into `nodes`.
    wires: Vec<(usize, usize, usize, usize)>,
    /// Each node's mode, title and colour (by index into `nodes`).
    #[serde(default)]
    meta: Vec<(usize, NodeMeta)>,
}

/// The clipboard text of the selected nodes (`None` without any).
pub(super) fn copy(ns: &NodesState, selected: &[NodeId]) -> Option<String> {
    let picked: Vec<(NodeId, Pos2, NodeKind)> =
        selected.iter().filter_map(|id| ns.snarl.get_node_info(*id).map(|n| (*id, n.pos, n.value.clone()))).collect();
    let origin = picked.first()?.1;
    let index = |id: NodeId| picked.iter().position(|(p, ..)| *p == id);
    let wires =
        ns.snarl.wires().filter_map(|(o, i)| Some((index(o.node)?, o.output, index(i.node)?, i.input))).collect();
    let meta = picked
        .iter()
        .enumerate()
        .filter_map(|(i, (id, ..))| ns.extras.meta.get(&id.0).map(|m| (i, m.clone())))
        .collect();
    let nodes = picked.into_iter().map(|(_, pos, kind)| (((pos.x - origin.x), (pos.y - origin.y)), kind)).collect();
    serde_json::to_string(&Clip { nodes, wires, meta }).ok().map(|json| format!("{CLIP}{json}"))
}

/// Paste copied nodes at `at` (graph coordinates); `false` when `text` is not ours.
pub(super) fn paste(ns: &mut NodesState, text: &str, at: Pos2) -> bool {
    let Some(json) = text.trim().strip_prefix(CLIP) else { return false };
    let Ok(clip) = serde_json::from_str::<Clip>(json) else { return false };
    let ids: Vec<NodeId> =
        clip.nodes.into_iter().map(|((x, y), kind)| ns.snarl.insert_node(at + egui::vec2(x, y), kind)).collect();
    for (from, output, to, input) in clip.wires {
        if let (Some(&from), Some(&to)) = (ids.get(from), ids.get(to)) {
            ns.snarl.connect(OutPinId { node: from, output }, InPinId { node: to, input });
        }
    }
    for id in &ids {
        ns.extras.meta.remove(&id.0);
    }
    for (i, meta) in clip.meta {
        if let Some(id) = ids.get(i) {
            ns.extras.meta.insert(id.0, meta);
        }
    }
    true
}

/// Where a paste goes: the pointer on the canvas, else the canvas centre.
pub(super) fn paste_point(ns: &NodesState, ctx: &egui::Context) -> Pos2 {
    let pos = ctx.input(|i| i.pointer.hover_pos()).filter(|p| ns.canvas_rect.is_some_and(|r| r.contains(*p)));
    match pos {
        Some(p) => to_graph(ns, p),
        None => canvas_centre(ns).unwrap_or(Pos2::new(40.0, 40.0)),
    }
}

/// What the Workflow menu asked for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Flow {
    New,
    Template(usize),
    Open,
    SaveAs,
}

/// The ready-made graphs (name, what it is for).
pub(super) const TEMPLATES: [(&str, &str); 4] = [
    ("Photo to prompt", "A photo's face, hair, body and outfit into a Person, a Shot, the Prompt"),
    ("Photo + motion video", "Her photo (person and place) and a reference video of another person's moves"),
    ("Two people", "Two photos, two people in one Shot"),
    ("Photo as the first frame", "The photo is the clip's exact first frame (and the person)"),
];

/// The Workflow menu (in the run bar).
pub(super) fn menu(ui: &mut Ui, acts: &mut Vec<Act>) {
    ui.menu_button(format!("{} Workflow", icons::FOLDER), |ui| {
        ui.set_min_width(260.0);
        if ui.button("New (a photo to a prompt)").clicked() {
            acts.push(Act::Flow(Flow::New));
            ui.close_menu();
        }
        ui.separator();
        ui.label(RichText::new("Templates").small().color(Palette::TEXT_DIM));
        for (i, (name, about)) in TEMPLATES.iter().enumerate() {
            if ui.button(*name).on_hover_text(*about).clicked() {
                acts.push(Act::Flow(Flow::Template(i)));
                ui.close_menu();
            }
        }
        ui.separator();
        if ui.button("Open...").on_hover_text("A workflow saved with Save as").clicked() {
            acts.push(Act::Flow(Flow::Open));
            ui.close_menu();
        }
        if ui.button("Save as...").on_hover_text("Keep this graph in a .json file").clicked() {
            acts.push(Act::Flow(Flow::SaveAs));
            ui.close_menu();
        }
        ui.separator();
        ui.label(
            RichText::new(
                "Ctrl+Z undo · Ctrl+Y redo · Ctrl+C / Ctrl+V copy nodes · double-click: search · middle drag: pan · \
                 Ctrl+B bypass · Ctrl+M mute · Ctrl+G group",
            )
            .small()
            .color(Palette::TEXT_FAINT),
        );
    })
    .response
    .on_hover_text("New, templates, open and save graphs");
}

/// Wire `out` of `from` to `input` of `to` by pins.
fn link(snarl: &mut Snarl<NodeKind>, from: NodeId, out: Pin, to: NodeId, input: Pin) {
    let output = snarl.get_node(from).and_then(|k| output_of(k, out));
    let inp = snarl.get_node(to).and_then(|k| input_of(k, input));
    if let (Some(output), Some(input)) = (output, inp) {
        snarl.connect(OutPinId { node: from, output }, InPinId { node: to, input });
    }
}

/// A template's graph.
pub(super) fn template(index: usize) -> Snarl<NodeKind> {
    let person_aspects = [RefRole::Face, RefRole::Hair, RefRole::Body, RefRole::Outfit];
    let mut snarl = Snarl::new();
    let shot = snarl.insert_node(Pos2::new(760.0, 60.0), NodeKind::Shot(ShotNode::default()));
    let prompt = snarl.insert_node(Pos2::new(1100.0, 60.0), NodeKind::Prompt(PromptNode::default()));
    link(&mut snarl, shot, Pin::Request, prompt, Pin::Request);
    let person_from = |snarl: &mut Snarl<NodeKind>, picture: NodeId, y: f32| {
        let person = snarl.insert_node(Pos2::new(420.0, y), new_node(1));
        for role in person_aspects {
            link(snarl, picture, Pin::Aspect(role), person, Pin::Aspect(role));
        }
        link(snarl, person, Pin::Subject, shot, Pin::Subject);
        person
    };
    match index {
        1 => {
            let picture = snarl.insert_node(Pos2::new(40.0, 40.0), new_node(0));
            person_from(&mut snarl, picture, 40.0);
            let place = snarl.insert_node(Pos2::new(420.0, 330.0), new_node(2));
            link(&mut snarl, picture, Pin::Aspect(RefRole::Place), place, Pin::Aspect(RefRole::Place));
            link(&mut snarl, place, Pin::Subject, shot, Pin::Subject);
            let video = snarl.insert_node(Pos2::new(420.0, 520.0), new_node(6));
            link(&mut snarl, video, Pin::Video, shot, Pin::Video);
        }
        2 => {
            for (i, y) in [40.0, 420.0].into_iter().enumerate() {
                let picture = snarl.insert_node(Pos2::new(40.0, y), new_node(0));
                person_from(&mut snarl, picture, y + 20.0 * i as f32);
            }
        }
        3 => {
            let picture = snarl.insert_node(Pos2::new(40.0, 40.0), new_node(0));
            person_from(&mut snarl, picture, 40.0);
            link(&mut snarl, picture, Pin::Aspect(RefRole::FirstFrame), shot, Pin::Aspect(RefRole::FirstFrame));
        }
        _ => return starter(),
    }
    snarl
}

/// Open a saved workflow (`None` when nothing was picked; an error says why it was not read).
pub(super) fn open_file() -> Option<Result<(PathBuf, canvas::Canvas), String>> {
    let path = rfd::FileDialog::new().set_title("Open a workflow").add_filter("Workflow", &["json"]).pick_file()?;
    let read = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| canvas::from_json(&text));
    Some(read.map(|s| (path, s)))
}

/// Save the graph as a workflow file (`None` when no file was chosen).
pub(super) fn save_file(snarl: &Snarl<NodeKind>, extras: &Extras) -> Option<Result<PathBuf, String>> {
    let path = rfd::FileDialog::new()
        .set_title("Save the workflow")
        .add_filter("Workflow", &["json"])
        .set_file_name("workflow.json")
        .save_file()?;
    let json = canvas::to_json(snarl, extras, true);
    Some(std::fs::write(&path, json).map_err(|e| e.to_string()).map(|()| path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_whole_graphs() {
        for i in 0..TEMPLATES.len() {
            let graph = graph_of(&template(i));
            let compiled = nodes::compile(&graph);
            assert!(compiled.output.is_some() && compiled.shot.is_some(), "template {i}: {:?}", compiled.problems);
        }
        // The motion template has a Video node wired into the Shot; the first-frame one pins.
        assert!(graph_of(&template(1)).nodes.iter().any(|n| matches!(n.kind, NodeKind::Video(_))));
        let ff = nodes::compile(&graph_of(&template(3)));
        assert!(ff.spec.first_frame_pinned || ff.problems.iter().any(|p| p.contains("no picture")));
    }

    #[test]
    fn copied_nodes_paste_with_their_wires() {
        let mut ns = NodesState { snarl: template(0), ..NodesState::default() };
        let ids: Vec<NodeId> = ns.snarl.node_ids().map(|(id, _)| id).collect();
        let before_nodes = ids.len();
        let before_wires = ns.snarl.wires().count();
        let text = copy(&ns, &ids).expect("copied");
        assert!(text.starts_with(CLIP));
        assert!(paste(&mut ns, &text, Pos2::new(0.0, 900.0)));
        assert_eq!(ns.snarl.node_ids().count(), before_nodes * 2);
        assert_eq!(ns.snarl.wires().count(), before_wires * 2);
        assert!(!paste(&mut ns, "hello", Pos2::ZERO), "other clipboard text is not ours");
    }

    #[test]
    fn undo_and_redo_steps() {
        let mut ns = NodesState { snarl: template(0), ..NodesState::default() };
        let (key, full) = snapshot(&ns.snarl, &ns.extras);
        (ns.comfy.last_key, ns.comfy.last_full) = (key, full);
        let n = ns.snarl.node_ids().count();
        // A change, as track() would record it.
        ns.snarl.insert_node(Pos2::new(0.0, 0.0), new_node(2));
        let (key, full) = snapshot(&ns.snarl, &ns.extras);
        ns.comfy.undo.push(std::mem::take(&mut ns.comfy.last_full));
        (ns.comfy.last_key, ns.comfy.last_full) = (key, full);
        assert!(step(&mut ns, false));
        assert_eq!(ns.snarl.node_ids().count(), n);
        assert!(step(&mut ns, true));
        assert_eq!(ns.snarl.node_ids().count(), n + 1);
        assert!(!step(&mut ns, true), "nothing more to redo");
    }
}
