//! Nodes workspace: a node canvas that works like ComfyUI and builds an r2v prompt from pictures
//! wired into people, a place, objects, a style, a Shot and a Prompt output node ([`bh3::nodes`]).
//!
//! Nothing runs while the graph is edited. **Run** (Ctrl+Enter, like ComfyUI's Queue) checks the
//! graph (problems are listed, like "Prompt outputs failed validation"), has Bonsai describe the
//! wired picture aspects that have no text yet (`JobKind::Describe` with the aspect's role; a person
//! who takes face, hair, build or outfit from one picture is one describe of the whole person, see
//! [`Graph::whole_person`]; the description cache answers pictures seen before, like ComfyUI's
//! cached nodes), then writes the
//! prompt into the Prompt node, streaming, with its check score. The running node has a green
//! outline, a failed one a red one; Cancel stops the run. The Prompt node's Open in Write loads
//! the result into Write for checking and fixes.
//!
//! Widgets sit in the nodes (picture, names and notes, the Shot's length, cuts, action, camera
//! and look, a saved-LoRA picker, the prompt). The right panel holds the selected node's
//! Properties (all Shot settings, the aspect descriptions with Re-describe) and the request.
//! Right-click the canvas: add menu; drop a wire on empty space: add a node that fits; Delete:
//! remove the selected nodes; the mouse wheel zooms ([`wheel_zoom`]). Like ComfyUI ([`comfy`]):
//! middle-drag pans, double-click opens the node search, Ctrl+Z / Ctrl+Y undo and redo, Ctrl+C /
//! Ctrl+V copy and paste nodes, and the Workflow menu has New, templates, Open and Save as. Nodes
//! can be bypassed (Ctrl+B) or muted (Ctrl+M), renamed and coloured; Ctrl+G groups the selected
//! nodes; a minimap sits in the corner ([`canvas`]). The canvas is saved in `nodes.json` in the
//! config folder (a broken file is kept aside).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use bh3::describe;
use bh3::gen::Mode;
use bh3::history::HistoryEntry;
use bh3::lora::Lora;
use bh3::nodes::{
    self, Compiled, Graph, GraphNode, NodeKind, PictureNode, Pin, PromptNode, ShotNode, SubjectNode, VideoNode, Wire,
};
use bh3::request::{CameraPreset, RefRole, StylePreset};
use bh3::runtime::ModelName;
use bh3::service::{phase, Command, Event, JobId, JobKind};
use bh3::writer::WriteJob;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui,
};
use egui_snarl::ui::{
    AnyPins, BackgroundPattern, Grid, NodeLayout, PinInfo, PinPlacement, SnarlPin, SnarlStyle, SnarlViewer, Viewport,
};
use egui_snarl::{InPin, InPinId, NodeId, OutPin, OutPinId, Snarl};

use super::app::{AppState, ToastKind, Workspace};
use super::lora_panel;
use super::prompt_common;
use super::theme::{self, Palette};
use super::util;
use super::video_panel::{self, VideoEvent, VideoSlot, VideoWork};
use super::widgets::{self, icons};

/// The canvas in the config folder.
const NODES_FILE: &str = "nodes.json";
/// Seconds between save checks; the file is written only when the canvas changed.
const SAVE_EVERY: f64 = 2.0;
/// Id salt of the canvas (its selection is read with it).
const CANVAS: &str = "bh3-nodes-canvas";
/// Thumbnail size inside a Picture node (canvas points at zoom 1).
const NODE_THUMB: f32 = 120.0;
/// Outline of the node that is running (ComfyUI's green).
const RUNNING: Color32 = Color32::from_rgb(70, 200, 90);

/// The kinds the Add buttons and menus offer, in order (see [`new_node`]).
const ADD_KINDS: [(&str, &str); 9] = [
    ("Picture", "A photo: wire its face, hair, outfit, pose, place ... into the nodes that use them"),
    ("Person", "Someone in the clip: takes a face, hair, body, outfit and pose"),
    ("Place", "Where it happens: takes a picture's place"),
    ("Object", "A thing in the clip: takes a picture's object"),
    ("Style", "The look only: takes a picture's style"),
    ("LoRA", "A LoRA loaded in ComfyUI: only its trigger phrases that fit go into the prompt"),
    ("Video", "A reference video (<Video 1>): its shots, cuts, camera and movement go into the Shot"),
    ("Shot", "Length, cuts, action, camera and look: the people and places go into it"),
    ("Prompt", "The output: Run writes the prompt of the Shot wired into it and shows it here"),
];

mod canvas;
mod comfy;
mod shot_form;

use canvas::{Extras, Group, NodeMeta, NodeMode, View};
use comfy::{Comfy, Flow};

#[derive(Default)]
pub struct NodesState {
    loaded: bool,
    /// Pan, search, undo, copy and paste, workflows ([`comfy`]).
    comfy: Comfy,
    snarl: Snarl<NodeKind>,
    /// Each node's mode, title and colour, and the groups ([`canvas`]).
    extras: Extras,
    /// The canvas view last drawn (egui-snarl's viewport).
    view: Option<View>,
    /// The group whose title is being typed.
    group_renaming: Option<usize>,
    /// The minimap is shown (the Map button).
    show_map: bool,
    /// Aspects being described.
    describes: Vec<NodeDescribe>,
    /// Failures and offered descriptions per picture node and aspect.
    notes: HashMap<(NodeId, RefRole), Note>,
    /// The run in progress.
    run: Option<Run>,
    /// Why the last run did not start or stopped, until the next run.
    run_error: Option<RunError>,
    /// Nodes that failed in the last run (red outline).
    failed: HashSet<NodeId>,
    /// "Done in 21 s, score 92" of the last run.
    last_run: Option<String>,
    /// Id of the Ui the canvas was shown in (its selection is stored under it).
    canvas_id: Option<egui::Id>,
    /// Where the canvas was drawn last frame (the mouse wheel zooms there, see [`wheel_zoom`]).
    canvas_rect: Option<egui::Rect>,
    /// Each node's rect last frame: on screen and in the graph (for Fit).
    node_rects: Vec<(NodeId, Rect, Rect)>,
    /// The graph rects of the frame before (Fit waits until the nodes have their sizes).
    prev_rects: Vec<(NodeId, Rect)>,
    /// Fitting the view to the graph (see [`Fit`]).
    fit: Fit,
    /// The canvas JSON last written.
    saved: String,
    last_save: f64,
    /// The LoRAs to pick from (ComfyUI's files and the saved ones, the LoRAs card's list).
    lora_choices: Vec<Lora>,
    /// The jobs behind each Video node's card.
    video_work: HashMap<NodeId, VideoWork>,
    /// The name texts use for the model ([`AppState::model_name`], set every frame).
    model: ModelName,
}

impl NodesState {
    /// The node search box is open.
    fn comfy_searching(&self) -> bool {
        self.comfy.searching()
    }
}

/// Fit the view to the graph (Fit button, `.`, and when the workspace is first shown).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Fit {
    Idle,
    /// Fit as soon as the nodes have been drawn and hold their sizes.
    #[default]
    Requested,
}

/// The zoom that shows `bounds` (graph units) whole in `canvas` with a margin (`None` without a
/// graph). The view then centres on the middle of `bounds`.
fn fit_view(bounds: Rect, canvas: Rect) -> Option<f32> {
    if !bounds.is_positive() {
        return None;
    }
    let margin = 60.0;
    let want = ((canvas.width() - 2.0 * margin) / bounds.width().max(1.0))
        .min((canvas.height() - 2.0 * margin) / bounds.height().max(1.0))
        .clamp(0.25, 1.25);
    Some(want)
}

/// An aspect of a picture node Bonsai is describing.
struct NodeDescribe {
    id: JobId,
    node: NodeId,
    role: RefRole,
    path: PathBuf,
    /// The aspect's text when it was asked for (replaced when still the same).
    replaces: String,
    started: f64,
    phase: String,
    /// Part of a run (the run writes the prompt when all of these are done).
    for_run: bool,
}

enum Note {
    Failed(String),
    /// Bonsai's description, not written because the user typed their own.
    Offer(String),
}

/// A run: describe the missing aspects, then write the prompt into `output`.
struct Run {
    output: NodeId,
    started: f64,
    stage: Stage,
    /// A describe of this run failed (the run stops when the others are done).
    describe_failed: bool,
    /// The Prompt node before the run (put back when writing fails or is cancelled).
    previous: Option<PromptNode>,
    /// The Video node wired into the run's Shot (only its errors stop the run).
    video: Option<NodeId>,
}

enum Stage {
    Describing,
    Writing { id: JobId, phase: String },
}

struct RunError {
    title: String,
    problems: Vec<String>,
}

/// What the canvas and panels asked for this frame.
enum Act {
    Pick(NodeId),
    /// Ask Bonsai again for one aspect (Re-describe in Properties).
    Redescribe(NodeId, RefRole),
    Add(usize),
    Remove(Vec<NodeId>),
    Run,
    Cancel,
    OpenInWrite(NodeId),
    Fit,
    /// What a Video node's card (or its Choose button) asked for.
    Video(NodeId, Vec<VideoEvent>),
    /// The Workflow menu.
    Flow(Flow),
    /// Bypass or mute these nodes (or bring them back).
    Mode(Vec<NodeId>, NodeMode),
    /// A group around the selected nodes (else this node, else an empty one at the point).
    Group(Option<NodeId>, Option<Pos2>),
}

// ---------------------------------------------------------------------------------------------
// Loading and saving
// ---------------------------------------------------------------------------------------------

fn nodes_path() -> PathBuf {
    bh3::config::config_dir().join(NODES_FILE)
}

/// The first canvas: a Picture wired into a Person (face, hair, body, outfit), into a Shot, into
/// a Prompt.
fn starter() -> Snarl<NodeKind> {
    let mut snarl = Snarl::new();
    let picture = snarl.insert_node(Pos2::new(40.0, 40.0), new_node(0));
    let person = snarl.insert_node(Pos2::new(400.0, 60.0), new_node(1));
    let shot = snarl.insert_node(Pos2::new(700.0, 60.0), NodeKind::Shot(ShotNode::default()));
    let prompt = snarl.insert_node(Pos2::new(1040.0, 60.0), NodeKind::Prompt(PromptNode::default()));
    for role in [RefRole::Face, RefRole::Hair, RefRole::Body, RefRole::Outfit] {
        let output = output_of(&new_node(0), Pin::Aspect(role));
        let input = input_of(&new_node(1), Pin::Aspect(role));
        if let (Some(output), Some(input)) = (output, input) {
            snarl.connect(OutPinId { node: picture, output }, InPinId { node: person, input });
        }
    }
    snarl.connect(OutPinId { node: person, output: 0 }, InPinId { node: shot, input: 0 });
    snarl.connect(OutPinId { node: shot, output: 0 }, InPinId { node: prompt, input: 0 });
    snarl
}

fn ensure_loaded(app: &mut AppState) {
    if app.nodes.loaded {
        return;
    }
    app.nodes.loaded = true;
    app.nodes.last_save = app.time;

    if widgets::demo_mode() {
        app.nodes.snarl = starter();
        app.nodes.show_map = true;
        return;
    }
    let path = nodes_path();
    let (snarl, extras) = match std::fs::read_to_string(&path) {
        Err(_) => (starter(), Extras::default()),
        Ok(text) => match canvas::from_json(&text) {
            Ok(read) => {
                app.nodes.saved = text;
                read
            }
            Err(e) => {
                let aside = path.with_extension("bad.json");
                let _ = std::fs::rename(&path, &aside);
                app.toast(
                    ToastKind::Warn,
                    format!("The node canvas could not be read ({e}); kept as {}", aside.display()),
                );
                (starter(), Extras::default())
            }
        },
    };
    app.nodes.snarl = snarl;
    app.nodes.extras = extras;
    app.nodes.show_map = true;
}

/// Write `nodes.json` when the canvas changed (`now`: also before the check interval).
pub fn autosave(app: &mut AppState, now: bool) {
    let ns = &mut app.nodes;
    if !ns.loaded || widgets::demo_mode() || (!now && app.time - ns.last_save < SAVE_EVERY) {
        return;
    }
    ns.last_save = app.time;
    ns.extras.prune(&ns.snarl);
    let json = canvas::to_json(&ns.snarl, &ns.extras, true);
    if json.is_empty() || json == ns.saved {
        return;
    }
    let path = nodes_path();
    let tmp = path.with_extension("json.tmp");
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&tmp, &json));
    match written.and_then(|()| std::fs::rename(&tmp, &path)) {
        Ok(()) => ns.saved = json,
        Err(e) => eprintln!("saving {}: {e}", path.display()),
    }
}

// ---------------------------------------------------------------------------------------------
// Graph helpers
// ---------------------------------------------------------------------------------------------

fn output_of(kind: &NodeKind, pin: Pin) -> Option<usize> {
    kind.outputs().iter().position(|p| *p == pin)
}

fn input_of(kind: &NodeKind, pin: Pin) -> Option<usize> {
    kind.inputs().iter().position(|p| *p == pin)
}

/// The canvas as a [`Graph`] for [`nodes::compile`].
fn graph_of(snarl: &Snarl<NodeKind>) -> Graph {
    Graph {
        nodes: snarl
            .nodes_pos_ids()
            .map(|(id, pos, kind)| GraphNode { id: id.0, pos: (pos.x, pos.y), kind: kind.clone() })
            .collect(),
        wires: snarl
            .wires()
            .map(|(from, to)| Wire { from: (from.node.0, from.output), to: (to.node.0, to.input) })
            .collect(),
    }
}

/// The request of the canvas: bypassed and muted nodes are left out (and that is said).
fn compile(ns: &NodesState) -> Compiled {
    let mut compiled = nodes::compile(&canvas::active_graph(&ns.snarl, &ns.extras));
    compiled.warnings.extend(canvas::left_out_note(&ns.snarl, &ns.extras));
    compiled
}

fn new_node(index: usize) -> NodeKind {
    match index {
        0 => NodeKind::Picture(PictureNode::default()),
        1 => NodeKind::Person(SubjectNode::default()),
        2 => NodeKind::Place(SubjectNode::default()),
        3 => NodeKind::Prop(SubjectNode::default()),
        4 => NodeKind::Style(SubjectNode::default()),
        5 => NodeKind::Lora(Lora::default()),
        6 => NodeKind::Video(VideoNode::default()),
        7 => NodeKind::Shot(ShotNode::default()),
        _ => NodeKind::Prompt(PromptNode::default()),
    }
}

fn pin_color(pin: Pin) -> Color32 {
    match pin {
        Pin::Aspect(RefRole::Face) => Color32::from_rgb(232, 125, 13),
        Pin::Aspect(RefRole::Hair) => Color32::from_rgb(176, 124, 74),
        Pin::Aspect(RefRole::Body) => Color32::from_rgb(222, 120, 152),
        Pin::Aspect(RefRole::Outfit) => Color32::from_rgb(162, 112, 222),
        Pin::Aspect(RefRole::Pose) => Color32::from_rgb(110, 190, 90),
        Pin::Aspect(RefRole::Place) => Color32::from_rgb(70, 172, 172),
        Pin::Aspect(RefRole::Prop) => Color32::from_rgb(176, 176, 176),
        Pin::Aspect(RefRole::Style) => Color32::from_rgb(230, 200, 60),
        Pin::Aspect(RefRole::FirstFrame) => Color32::from_rgb(240, 240, 240),
        Pin::Aspect(_) => Palette::TEXT_DIM,
        Pin::Subject => Color32::from_rgb(84, 132, 204),
        Pin::Lora => Color32::from_rgb(230, 85, 70),
        Pin::Request => Color32::from_rgb(200, 150, 230),
        Pin::Video => Color32::from_rgb(90, 160, 240),
    }
}

fn header_text(kind: &NodeKind, refs: &BTreeMap<usize, usize>, id: NodeId) -> String {
    match kind {
        NodeKind::Picture(_) => match refs.get(&id.0) {
            Some(n) => format!("Picture  ·  Ref {n}"),
            None => "Picture".to_string(),
        },
        NodeKind::Lora(l) if !l.name.trim().is_empty() => format!("LoRA  ·  {}", l.name.trim()),
        NodeKind::Video(VideoNode { video: Some(v) }) => format!("Video  ·  {}", v.role.label()),
        other => match other.subject().map(|s| s.name.trim()).filter(|n| !n.is_empty()) {
            Some(name) => format!("{}  ·  {name}", other.title()),
            None => other.title().to_string(),
        },
    }
}

fn snarl_style() -> SnarlStyle {
    SnarlStyle {
        node_frame: Some(node_frame(Palette::OUTLINE, 1.0)),
        header_frame: Some(header_frame(Palette::PANEL_HEADER)),
        // No fill: the panel behind fills it, and the groups are painted under the nodes.
        bg_frame: Some(egui::Frame::new()),
        bg_pattern: Some(BackgroundPattern::Grid(Grid::new(egui::vec2(40.0, 40.0), 0.0))),
        bg_pattern_stroke: Some(Stroke::new(1.0_f32, Color32::from_rgb(24, 27, 33))),
        pin_size: Some(10.0),
        wire_width: Some(2.5),
        pin_placement: Some(PinPlacement::Edge),
        collapsible: Some(true),
        // A double-click opens the node search (as in ComfyUI); Fit centres the view.
        centering: Some(false),
        ..SnarlStyle::new()
    }
}

fn node_frame(outline: Color32, width: f32) -> egui::Frame {
    egui::Frame::new()
        .fill(Palette::PANEL_BODY)
        .stroke(Stroke::new(width, outline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(8))
        .shadow(egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) })
}

/// The header of a node, tinted with its kind's colour.
fn header_frame(tint: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(tint)
        .corner_radius(CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 })
        .inner_margin(Margin::symmetric(10, 6))
}

/// A node kind's colour (header tint and icon) and icon.
fn kind_look(kind: &NodeKind) -> (Color32, &'static str) {
    use egui_phosphor::regular as ph;
    match kind {
        NodeKind::Picture(_) => (Palette::INFO, ph::IMAGE),
        NodeKind::Person(_) => (Color32::from_rgb(240, 140, 60), ph::USER),
        NodeKind::Place(_) => (Color32::from_rgb(70, 190, 180), ph::MAP_PIN),
        NodeKind::Prop(_) => (Color32::from_rgb(170, 176, 190), ph::CUBE),
        NodeKind::Style(_) => (Color32::from_rgb(232, 200, 70), ph::PALETTE),
        NodeKind::Lora(_) => (Color32::from_rgb(240, 96, 110), ph::LIGHTNING),
        NodeKind::Video(_) => (Color32::from_rgb(90, 160, 240), ph::VIDEO_CAMERA),
        NodeKind::Shot(_) => (Color32::from_rgb(170, 130, 245), ph::FILM_SLATE),
        NodeKind::Prompt(_) => (Palette::OK, ph::SPARKLE),
    }
}

// ---------------------------------------------------------------------------------------------
// The canvas
// ---------------------------------------------------------------------------------------------

struct Viewer<'a> {
    describes: &'a [NodeDescribe],
    notes: &'a HashMap<(NodeId, RefRole), Note>,
    refs: &'a BTreeMap<usize, usize>,
    /// Nodes running now (green outline) and nodes that failed (red).
    running: &'a HashSet<NodeId>,
    failed: &'a HashSet<NodeId>,
    /// The Prompt node being written, with its phase.
    writing: Option<(NodeId, String)>,
    lora_choices: &'a [Lora],
    /// The aspects of each picture one whole-person description covers.
    whole: &'a HashMap<NodeId, Vec<RefRole>>,
    /// The name texts use for the model.
    model: &'a ModelName,
    now: f64,
    acts: Vec<Act>,
    /// Each node's rect this frame: on screen and in the graph.
    rects: Vec<(NodeId, Rect, Rect)>,
    /// Each node's mode, title and colour (edited in its menu).
    meta: &'a mut BTreeMap<usize, NodeMeta>,
    groups: &'a [Group],
    group_renaming: Option<usize>,
    /// The view this frame (from the background).
    view: Option<View>,
}

impl Viewer<'_> {
    /// Mark, colour and tooltip of a picture's aspect output.
    fn aspect_status(
        &self,
        node: NodeId,
        p: &PictureNode,
        role: RefRole,
        wired: bool,
    ) -> Option<(&'static str, Color32, String)> {
        let covered = p.text(role).is_empty() && self.whole.get(&node).is_some_and(|roles| roles.contains(&role));
        let asked = |d: &&NodeDescribe| d.node == node && (d.role == role || (covered && d.role == RefRole::Person));
        if let Some(d) = self.describes.iter().find(asked) {
            let secs = (self.now - d.started).max(0.0) as u64;
            return Some(("…", RUNNING, format!("{} is describing it... {}", self.model, widgets::fmt_secs(secs))));
        }
        if covered && !p.text(RefRole::Person).is_empty() {
            let tip = format!("From the whole person: {}", p.text(RefRole::Person));
            return Some((icons::CHECK, Palette::OK, tip));
        }
        if covered && wired {
            let tip = "Described with the whole person (one look at the picture) when you press Run";
            return Some((icons::CIRCLE, Palette::TEXT_FAINT, tip.to_string()));
        }
        match self.notes.get(&(node, role)) {
            Some(Note::Failed(error)) => return Some((icons::WARN, Palette::ERR, error.clone())),
            Some(Note::Offer(_)) => {
                return Some((
                    icons::INFO,
                    Palette::INFO,
                    format!("{}'s description is offered in Properties", self.model),
                ))
            }
            None => {}
        }
        let text = p.text(role);
        if !text.is_empty() {
            Some((icons::CHECK, Palette::OK, text.to_string()))
        } else if wired {
            Some((icons::CIRCLE, Palette::TEXT_FAINT, "Described when you press Run".to_string()))
        } else {
            None
        }
    }

    /// Wire `from` into `to` when the pins fit (an input that takes one wire drops its old one).
    /// Nothing runs: descriptions come with Run.
    fn wire(&mut self, from: OutPinId, to: InPinId, snarl: &mut Snarl<NodeKind>) {
        let (Some(out), Some(inp)) =
            (snarl[from.node].outputs().get(from.output).copied(), snarl[to.node].inputs().get(to.input).copied())
        else {
            return;
        };
        if from.node == to.node || !nodes::can_connect(out, inp) {
            return;
        }
        if !inp.takes_many() {
            snarl.drop_inputs(to);
        }
        snarl.connect(from, to);
    }
}

impl SnarlViewer<NodeKind> for Viewer<'_> {
    fn title(&mut self, node: &NodeKind) -> String {
        node.title().to_string()
    }

    /// The grid, then the groups (under the nodes); the view is kept for the groups' bars.
    fn draw_background(
        &mut self,
        background: Option<&BackgroundPattern>,
        viewport: &Viewport,
        snarl_style: &SnarlStyle,
        style: &egui::Style,
        painter: &egui::Painter,
        _snarl: &Snarl<NodeKind>,
    ) {
        if let Some(background) = background {
            background.draw(viewport, snarl_style, style, painter);
        }
        let view = View::of(viewport);
        canvas::paint_groups(painter, &view, self.groups, self.group_renaming);
        self.view = Some(view);
    }

    /// Green outline while the node runs, red when it failed in the last run; a bypassed node is
    /// purple, a muted one dark, a coloured one tinted.
    fn node_frame(
        &mut self,
        default: egui::Frame,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        _snarl: &Snarl<NodeKind>,
    ) -> egui::Frame {
        let look = canvas::node_look(default, self.meta.get(&node.0));
        if self.running.contains(&node) {
            egui::Frame { stroke: Stroke::new(2.5_f32, RUNNING), ..look }
        } else if self.failed.contains(&node) {
            egui::Frame { stroke: Stroke::new(2.5_f32, Palette::ERR), ..look }
        } else {
            look
        }
    }

    /// The header in the node kind's colour.
    fn header_frame(
        &mut self,
        _default: egui::Frame,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        snarl: &Snarl<NodeKind>,
    ) -> egui::Frame {
        match self.meta.get(&node.0).and_then(|m| m.color) {
            Some(c) => header_frame(canvas::color32(c).gamma_multiply(0.5)),
            None => header_frame(kind_look(&snarl[node]).0.gamma_multiply(0.22)),
        }
    }

    fn final_node_rect(
        &mut self,
        node: NodeId,
        ui_rect: Rect,
        graph_rect: Rect,
        _ui: &mut Ui,
        _scale: f32,
        _snarl: &mut Snarl<NodeKind>,
    ) {
        self.rects.push((node, ui_rect, graph_rect));
    }

    /// A picture's thumbnail sits beside its outputs; the other nodes stack inputs, widgets and
    /// outputs.
    fn node_layout(
        &mut self,
        default: NodeLayout,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        snarl: &Snarl<NodeKind>,
    ) -> NodeLayout {
        match snarl[node] {
            NodeKind::Picture(_) => default,
            _ => NodeLayout::Sandwich,
        }
    }

    fn show_header(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        scale: f32,
        snarl: &mut Snarl<NodeKind>,
    ) {
        // Sizes given here do not follow the canvas zoom by themselves.
        let (color, icon) = kind_look(&snarl[node]);
        let meta = self.meta.get(&node.0);
        let mode = meta.map_or(NodeMode::Normal, |m| m.mode);
        if mode != NodeMode::Normal {
            ui.multiply_opacity(0.6);
        }
        ui.label(RichText::new(icon).size(15.0 * scale).color(color));
        let title = match meta.map(|m| m.title.trim()).filter(|t| !t.is_empty()) {
            Some(own) => own.to_string(),
            None => header_text(&snarl[node], self.refs, node),
        };
        ui.label(RichText::new(title).font(theme::semibold(13.5 * scale)).color(Palette::TEXT));
        let tag = match mode {
            NodeMode::Normal => None,
            NodeMode::Bypass => Some("bypassed"),
            NodeMode::Mute => Some("muted"),
        };
        if let Some(tag) = tag {
            ui.label(RichText::new(tag).size(11.0 * scale).italics().color(Palette::TEXT_DIM));
        }
    }

    fn inputs(&mut self, node: &NodeKind) -> usize {
        node.inputs().len()
    }

    fn outputs(&mut self, node: &NodeKind) -> usize {
        node.outputs().len()
    }

    fn show_input(
        &mut self,
        pin: &InPin,
        ui: &mut Ui,
        _scale: f32,
        snarl: &mut Snarl<NodeKind>,
    ) -> impl SnarlPin + 'static {
        let p = snarl[pin.id.node].inputs()[pin.id.input];
        let label = match p {
            Pin::Subject => "Subjects",
            Pin::Lora => "LoRAs",
            other => other.label(),
        };
        let color = if pin.remotes.is_empty() { Palette::TEXT_DIM } else { Palette::TEXT };
        ui.label(RichText::new(label).color(color));
        PinInfo::circle().with_fill(pin_color(p)).with_wire_color(pin_color(p))
    }

    fn show_output(
        &mut self,
        pin: &OutPin,
        ui: &mut Ui,
        _scale: f32,
        snarl: &mut Snarl<NodeKind>,
    ) -> impl SnarlPin + 'static {
        let kind = &snarl[pin.id.node];
        let p = kind.outputs()[pin.id.output];
        let color = if pin.remotes.is_empty() { Palette::TEXT_DIM } else { Palette::TEXT };
        let status = match (kind, p) {
            (NodeKind::Picture(picture), Pin::Aspect(role)) => {
                self.aspect_status(pin.id.node, picture, role, !pin.remotes.is_empty())
            }
            _ => None,
        };
        ui.horizontal(|ui| {
            if let Some((mark, mark_color, tip)) = &status {
                ui.label(RichText::new(*mark).color(*mark_color)).on_hover_ui(|ui| {
                    ui.set_max_width(320.0);
                    ui.label(tip.as_str());
                });
            }
            ui.label(RichText::new(p.label()).color(color));
        });
        PinInfo::circle().with_fill(pin_color(p)).with_wire_color(pin_color(p))
    }

    fn has_body(&mut self, _node: &NodeKind) -> bool {
        true
    }

    fn show_body(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        scale: f32,
        snarl: &mut Snarl<NodeKind>,
    ) {
        let writing = self.writing.as_ref().filter(|(id, _)| *id == node).map(|(_, phase)| phase.clone());
        let video = wired_video(snarl, node);
        if self.meta.get(&node.0).is_some_and(|m| m.mode != NodeMode::Normal) {
            ui.multiply_opacity(0.55);
        }
        match &mut snarl[node] {
            NodeKind::Picture(p) => {
                ui.vertical(|ui| {
                    if thumbnail(ui, p.path.as_deref(), NODE_THUMB * scale).clicked() {
                        self.acts.push(Act::Pick(node));
                    }
                    ui.label(RichText::new(short(&p.file_name(), 22)).small().color(Palette::TEXT_DIM));
                });
            }
            NodeKind::Lora(l) => lora_widgets(ui, node, l, self.lora_choices, scale),
            NodeKind::Video(v) => {
                if let Some(event) = video_widgets(ui, v, scale) {
                    self.acts.push(Act::Video(node, vec![event]));
                }
            }
            NodeKind::Shot(s) => shot_widgets(ui, node, s, video.as_ref(), scale),
            NodeKind::Prompt(p) => {
                if let Some(act) = prompt_widgets(ui, node, p, writing.as_deref(), scale) {
                    self.acts.push(act);
                }
            }
            NodeKind::Person(s) | NodeKind::Place(s) | NodeKind::Prop(s) | NodeKind::Style(s) => {
                ui.vertical(|ui| {
                    ui.set_min_width(170.0 * scale);
                    ui.add(
                        TextEdit::singleline(&mut s.name)
                            .desired_width(170.0 * scale)
                            .hint_text("name (optional)")
                            .background_color(Palette::INPUT),
                    );
                    ui.add(
                        TextEdit::multiline(&mut s.notes)
                            .desired_width(170.0 * scale)
                            .desired_rows(2)
                            .hint_text("notes (optional)")
                            .background_color(Palette::INPUT),
                    );
                });
            }
        }
    }

    fn has_node_menu(&mut self, _node: &NodeKind) -> bool {
        true
    }

    fn show_node_menu(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        _scale: f32,
        snarl: &mut Snarl<NodeKind>,
    ) {
        match &snarl[node] {
            NodeKind::Picture(_) => {
                if ui.button("Choose picture...").clicked() {
                    self.acts.push(Act::Pick(node));
                    ui.close_menu();
                }
                ui.separator();
            }
            NodeKind::Video(_) => {
                if ui.button("Choose video...").clicked() {
                    if let Some(path) = video_panel::pick_video(None) {
                        self.acts.push(Act::Video(node, vec![VideoEvent::Picked(path)]));
                    }
                    ui.close_menu();
                }
                ui.separator();
            }
            NodeKind::Prompt(p) if !p.prompt.trim().is_empty() => {
                if ui.button("Open in Write").clicked() {
                    self.acts.push(Act::OpenInWrite(node));
                    ui.close_menu();
                }
                ui.separator();
            }
            _ => {}
        }
        let default_title = header_text(&snarl[node], self.refs, node);
        canvas::meta_editor(ui, self.meta.entry(node.0).or_default(), &default_title);
        ui.separator();
        if ui.button("Group (Ctrl+G)").on_hover_text("A group around the selected nodes, or this one").clicked() {
            self.acts.push(Act::Group(Some(node), None));
            ui.close_menu();
        }
        if ui.button(format!("{} Remove", icons::TRASH)).clicked() {
            self.acts.push(Act::Remove(vec![node]));
            ui.close_menu();
        }
    }

    fn has_graph_menu(&mut self, _pos: Pos2, _snarl: &mut Snarl<NodeKind>) -> bool {
        true
    }

    fn show_graph_menu(&mut self, pos: Pos2, ui: &mut Ui, _scale: f32, snarl: &mut Snarl<NodeKind>) {
        ui.label(RichText::new("Add node").small().color(Palette::TEXT_DIM));
        for (index, (name, tip)) in ADD_KINDS.iter().enumerate() {
            if ui.button(*name).on_hover_text(*tip).clicked() {
                snarl.insert_node(pos, new_node(index));
                ui.close_menu();
            }
        }
        ui.separator();
        if ui.button("Add a group").on_hover_text("Around the selected nodes (Ctrl+G), else here").clicked() {
            self.acts.push(Act::Group(None, Some(pos)));
            ui.close_menu();
        }
    }

    fn has_dropped_wire_menu(&mut self, _src_pins: AnyPins, _snarl: &mut Snarl<NodeKind>) -> bool {
        true
    }

    /// A wire dropped on empty space: the node kinds it fits, added and wired.
    fn show_dropped_wire_menu(
        &mut self,
        pos: Pos2,
        ui: &mut Ui,
        _scale: f32,
        src_pins: AnyPins,
        snarl: &mut Snarl<NodeKind>,
    ) {
        ui.label(RichText::new("Add and connect").small().color(Palette::TEXT_DIM));
        let mut offered = 0;
        for (index, (name, _)) in ADD_KINDS.iter().enumerate() {
            let kind = new_node(index);
            match src_pins {
                AnyPins::Out(outs) => {
                    let Some(&from) = outs.first() else { return };
                    let pin = snarl[from.node].outputs()[from.output];
                    let Some(input) = input_of(&kind, pin) else { continue };
                    offered += 1;
                    if ui.button(*name).clicked() {
                        let node = snarl.insert_node(pos, kind);
                        for from in outs {
                            self.wire(*from, InPinId { node, input }, snarl);
                        }
                        ui.close_menu();
                    }
                }
                AnyPins::In(ins) => {
                    let Some(&to) = ins.first() else { return };
                    let pin = snarl[to.node].inputs()[to.input];
                    let Some(output) = output_of(&kind, pin) else { continue };
                    offered += 1;
                    if ui.button(*name).clicked() {
                        let node = snarl.insert_node(pos, kind);
                        for to in ins {
                            self.wire(OutPinId { node, output }, *to, snarl);
                        }
                        ui.close_menu();
                    }
                }
            }
        }
        if offered == 0 {
            ui.label("No node fits this pin");
        }
    }

    fn connect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<NodeKind>) {
        self.wire(from.id, to.id, snarl);
    }
}

/// The Video node's body: the file, its role and shots (the shots are edited in Properties).
fn video_widgets(ui: &mut Ui, v: &VideoNode, scale: f32) -> Option<VideoEvent> {
    let mut event = None;
    ui.vertical(|ui| {
        ui.set_min_width(190.0 * scale);
        let Some(video) = &v.video else {
            if ui.button(format!("{} Choose video...", icons::ADD)).clicked() {
                event = video_panel::pick_video(None).map(VideoEvent::Picked);
            }
            ui.label(RichText::new("its shots go into the Shot").small().color(Palette::TEXT_DIM));
            return;
        };
        ui.label(RichText::new(short(&video.file_name(), 26)).small());
        let length = video.length_s.map_or(String::new(), |l| format!("{l:.2} s · "));
        let shots = match video.shots.len() {
            1 => "1 shot".to_string(),
            n => format!("{n} shots"),
        };
        let undescribed = video.shots.iter().filter(|s| s.description.trim().is_empty()).count();
        ui.label(RichText::new(format!("{length}{shots}")).small().color(Palette::TEXT_DIM));
        if undescribed > 0 {
            ui.label(
                RichText::new(format!("{undescribed} not described yet (Run describes them)"))
                    .small()
                    .color(Palette::WARN),
            );
        }
    });
    event
}

/// The video wired into a Shot's Video input (`None` for other nodes).
fn wired_video(snarl: &Snarl<NodeKind>, node: NodeId) -> Option<bh3::video::RefVideo> {
    if !matches!(snarl.get_node(node), Some(NodeKind::Shot(_))) {
        return None;
    }
    let remote = snarl.in_pin(egui_snarl::InPinId { node, input: 3 }).remotes.first().map(|r| r.node)?;
    match snarl.get_node(remote) {
        Some(NodeKind::Video(VideoNode { video: Some(v) })) => Some(v.clone()),
        _ => None,
    }
}

/// The Shot's widgets: length, cuts, action, camera, look (the rest is in Properties). With a
/// video wired in, its shots are the cuts and the length that fits it is offered.
fn shot_widgets(ui: &mut Ui, node: NodeId, s: &mut ShotNode, video: Option<&bh3::video::RefVideo>, scale: f32) {
    let spec = &mut s.spec;
    let width = 230.0 * scale;
    ui.vertical(|ui| {
        ui.set_min_width(width);
        ui.horizontal(|ui| {
            ui.label("Length");
            let mut lengths: Vec<u32> = bh3::lengths::DURATIONS.to_vec();
            if let Some(fits) = video.and_then(|v| v.length_s).map(bh3::video::suggested_duration) {
                lengths.push(fits);
            }
            if !lengths.contains(&spec.duration_s) && spec.duration_s > 0 {
                lengths.push(spec.duration_s);
            }
            lengths.sort_unstable();
            lengths.dedup();
            egui::ComboBox::from_id_salt(("node-length", node.0))
                .width(64.0 * scale)
                .selected_text(format!("{} s", spec.duration_s))
                .show_ui(ui, |ui| {
                    for d in lengths {
                        ui.selectable_value(&mut spec.duration_s, d, format!("{d} s"));
                    }
                });
            ui.label("Cuts");
            match video.map(|v| v.shots.len()).filter(|n| *n > 0) {
                Some(shots) => {
                    ui.label(RichText::new(format!("{} as in Video 1", shots - 1)).small().color(Palette::TEXT_DIM))
                        .on_hover_text("The video's shots are the cuts");
                }
                None => {
                    let most = bh3::lengths::suggested_max_cuts(spec.duration_s as f32) + 1;
                    ui.add(egui::DragValue::new(&mut spec.cuts).range(0..=most));
                }
            }
        });
        ui.add(
            TextEdit::multiline(&mut spec.action)
                .desired_width(width)
                .desired_rows(3)
                .hint_text("action: what happens")
                .background_color(Palette::INPUT),
        );
        egui::ComboBox::from_id_salt(("node-camera", node.0))
            .width(width)
            .selected_text(format!("Camera: {}", spec.camera.label()))
            .show_ui(ui, |ui| {
                for preset in CameraPreset::all() {
                    ui.selectable_value(&mut spec.camera, *preset, preset.label());
                }
            });
        egui::ComboBox::from_id_salt(("node-style", node.0))
            .width(width)
            .selected_text(format!("Look: {}", spec.style.label()))
            .show_ui(ui, |ui| {
                for preset in StylePreset::all() {
                    ui.selectable_value(&mut spec.style, *preset, preset.label());
                }
            });
    });
}

/// The LoRA node's widgets: a LoRA from ComfyUI's list (the LoRAs card's), and what it has.
fn lora_widgets(ui: &mut Ui, node: NodeId, l: &mut Lora, choices: &[Lora], scale: f32) {
    ui.vertical(|ui| {
        ui.set_min_width(170.0 * scale);
        let selected = if l.name.trim().is_empty() { "choose a LoRA".to_string() } else { l.label().to_string() };
        egui::ComboBox::from_id_salt(("node-lora", node.0))
            .width(170.0 * scale)
            .selected_text(selected)
            .show_ui(ui, |ui| lora_list(ui, l, choices));
        if !l.name.trim().is_empty() {
            let (text, color) = lora_panel::state_line(l);
            ui.label(RichText::new(text).small().color(color));
        }
    });
}

/// The LoRAs to pick from: ComfyUI's files and the saved ones.
fn lora_list(ui: &mut Ui, l: &mut Lora, choices: &[Lora]) {
    if choices.is_empty() {
        ui.label("No LoRA found in ComfyUI's folders (Settings > lora_dirs adds one)");
    }
    for c in choices {
        let same = (!c.file.is_empty() && c.file == l.file) || l.is_named(&c.name);
        if ui.selectable_label(same, c.label()).clicked() {
            *l = c.clone();
        }
    }
}

/// The Prompt node: the run's status, the prompt with its score, Copy and Open in Write.
fn prompt_widgets(ui: &mut Ui, node: NodeId, p: &PromptNode, writing: Option<&str>, scale: f32) -> Option<Act> {
    let width = 320.0 * scale;
    let mut act = None;
    ui.vertical(|ui| {
        ui.set_min_width(width);
        ui.horizontal(|ui| match (writing, p.score) {
            (Some(phase), _) => {
                ui.label(RichText::new(phase).color(RUNNING));
            }
            (None, Some(score)) => {
                let color = if p.errors > 0 {
                    Palette::ERR
                } else if p.warnings > 0 {
                    Palette::WARN
                } else {
                    Palette::OK
                };
                widgets::badge(ui, &format!("score {score}"), color);
                ui.label(
                    RichText::new(format!("{} errors, {} warnings", p.errors, p.warnings))
                        .small()
                        .color(Palette::TEXT_DIM),
                );
            }
            (None, None) => {
                ui.label(RichText::new("Press Run to write the prompt").color(Palette::TEXT_DIM));
            }
        });
        ScrollArea::vertical()
            .id_salt(("node-prompt", node.0))
            .max_height(200.0 * scale)
            .max_width(width)
            .stick_to_bottom(writing.is_some())
            .show(ui, |ui| {
                ui.set_width(width);
                let text = if p.prompt.is_empty() { "-" } else { p.prompt.as_str() };
                ui.label(RichText::new(text).small().monospace());
            });
        ui.horizontal(|ui| {
            let ready = writing.is_none() && !p.prompt.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new(format!("{} Copy", icons::COPY))).clicked() {
                ui.ctx().copy_text(p.prompt.clone());
            }
            let open = ui
                .add_enabled(ready, egui::Button::new(format!("{} Open in Write", icons::WRITE)))
                .on_hover_text("Check and fix it in Write");
            if open.clicked() {
                act = Some(Act::OpenInWrite(node));
            }
        });
    });
    act
}

/// A clickable picture square: the picture cropped to fill it, or "Add picture".
fn thumbnail(ui: &mut Ui, path: Option<&Path>, side: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side), Sense::click());
    let radius = CornerRadius::same((side / 14.0).round().clamp(3.0, 10.0) as u8);
    ui.painter().rect_filled(rect, radius, Palette::INPUT);
    match path {
        Some(path) if path.is_file() => prompt_common::paint_cover(ui, &util::file_uri(path), rect, radius),
        Some(_) => {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                icons::WARN,
                FontId::proportional(side * 0.18),
                Palette::WARN,
            );
        }
        None => {
            let color = if resp.hovered() { theme::accent(ui.ctx()) } else { Palette::TEXT_FAINT };
            let painter = ui.painter();
            let icon_pos = rect.center() - egui::vec2(0.0, side * 0.09);
            painter.text(icon_pos, Align2::CENTER_CENTER, icons::IMAGE, FontId::proportional(side * 0.24), color);
            let label_pos = rect.center() + egui::vec2(0.0, side * 0.17);
            painter.text(label_pos, Align2::CENTER_CENTER, "Add picture", FontId::proportional(side * 0.1), color);
        }
    }
    let stroke = if resp.hovered() { Palette::BLUE_HOVER } else { Palette::OUTLINE };
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
    let tip = match path {
        Some(path) if path.is_file() => format!("{}\nClick to choose another picture", path.display()),
        Some(path) => format!("File not found:\n{}\nClick to choose it again", path.display()),
        None => "Click to choose a picture".to_string(),
    };
    resp.on_hover_text(tip)
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

// ---------------------------------------------------------------------------------------------
// Workspace
// ---------------------------------------------------------------------------------------------

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    ensure_loaded(app);
    app.nodes.model = app.model_name();
    // The LoRA nodes pick from the LoRAs card's list (ComfyUI's files and the saved LoRAs).
    let hints: Vec<PathBuf> = app
        .nodes
        .snarl
        .node_ids()
        .filter_map(|(_, k)| match k {
            NodeKind::Picture(p) => p.path.clone(),
            _ => None,
        })
        .collect();
    super::lora_panel::prepare(app, &hints);
    app.nodes.lora_choices = super::lora_panel::choices(&app.loras);
    let videos: Vec<NodeId> =
        app.nodes.snarl.node_ids().filter(|(_, k)| matches!(k, NodeKind::Video(_))).map(|(id, _)| id).collect();
    for node in videos {
        video_panel::ask_stills(app, VideoSlot::Node(node));
    }
    app.nodes.extras.prune(&app.nodes.snarl);
    let compiled = compile(&app.nodes);
    let active = canvas::active_graph(&app.nodes.snarl, &app.nodes.extras);
    let wired = active.wired_aspects();
    let whole: HashMap<NodeId, Vec<RefRole>> = active
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Picture(_)))
        .filter_map(|n| active.whole_person(n.id).map(|(_, roles)| (NodeId(n.id), roles)))
        .collect();
    let selected: Vec<NodeId> = match app.nodes.canvas_id {
        Some(id) => Snarl::<NodeKind>::get_selected_nodes_at(CANVAS, id, ctx),
        None => Vec::new(),
    };
    let mut acts: Vec<Act> = Vec::new();

    egui::SidePanel::left("nodes-left")
        .resizable(false)
        .exact_width(132.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::symmetric(6, 6)))
        .show(ctx, |ui| {
            // It scrolls: at 720p "How it works" was cut off.
            ScrollArea::vertical()
                .id_salt("nodes-left-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| left_panel(ui, &app.nodes.model, &mut acts));
        });

    egui::SidePanel::right("nodes-right")
        .resizable(true)
        .default_width(370.0)
        .width_range(300.0..=560.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::symmetric(6, 6)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("nodes-right-scroll").auto_shrink([false, false]).show(ui, |ui| {
                run_problems(ui, &app.nodes);
                properties(ui, app, &selected, &wired, &whole, &mut acts);
                ui.add_space(6.0);
                request_panel(ui, &compiled);
            });
        });

    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::GAP)).show(ctx, |ui| {
        let start_first = prompt_common::needs_start(app);
        run_bar(ui, &mut app.nodes, app.time, start_first, &mut acts);
        let ns = &mut app.nodes;
        start_fit(ns, ui.ctx());
        let running = running_nodes(ns);
        let writing = match &ns.run {
            Some(Run { output, stage: Stage::Writing { phase, .. }, started, .. }) => {
                let secs = (app.time - started).max(0.0) as u64;
                Some((*output, format!("{phase} {}", widgets::fmt_secs(secs))))
            }
            _ => None,
        };
        let mut viewer = Viewer {
            describes: &ns.describes,
            notes: &ns.notes,
            refs: &compiled.refs,
            running: &running,
            failed: &ns.failed,
            writing,
            lora_choices: &ns.lora_choices,
            whole: &whole,
            model: &ns.model,
            now: app.time,
            acts: Vec::new(),
            rects: Vec::new(),
            meta: &mut ns.extras.meta,
            groups: &ns.extras.groups,
            group_renaming: ns.group_renaming,
            view: None,
        };
        ns.canvas_rect = Some(ui.available_rect_before_wrap());
        ns.snarl.show(&mut viewer, &snarl_style(), CANVAS, ui);
        ns.canvas_id = Some(ui.id());
        acts.append(&mut viewer.acts);
        ns.view = viewer.view;
        ns.prev_rects = ns.node_rects.iter().map(|(id, _, g)| (*id, *g)).collect();
        ns.node_rects = viewer.rects;
        canvas::groups_ui(ns, ui);
    });
    canvas::minimap(&app.nodes, ctx);

    // ComfyUI's canvas: middle-drag pan, double-click search, undo, copy and paste.
    let frame = ctx.cumulative_pass_nr();
    let ns = &mut app.nodes;
    comfy::pan(ns, ctx);
    let searching = ns.comfy_searching();
    if !searching {
        comfy::open_search(ns, ctx, frame);
    }
    if let Some((index, at)) = comfy::search(ns, ctx, frame) {
        ns.snarl.insert_node(at, new_node(index));
    }
    comfy::track(ns, ctx);
    let typing = ctx.memory(|m| m.focused().is_some());
    if !typing {
        let (undo, redo) = ctx.input_mut(|i| {
            let redo = i.consume_key(egui::Modifiers::COMMAND, Key::Y)
                || i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z);
            (i.consume_key(egui::Modifiers::COMMAND, Key::Z), redo)
        });
        if undo || redo {
            let done = comfy::step(&mut app.nodes, redo);
            if !done {
                app.toast(ToastKind::Info, if redo { "Nothing to redo" } else { "Nothing to undo" });
            }
        }
        // Ctrl+C / Ctrl+V arrive as Copy / Paste events.
        let (copy, pasted) = ctx.input_mut(|i| {
            let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            let pasted = i.events.iter().find_map(|e| match e {
                egui::Event::Paste(text) if text.trim_start().starts_with("bh3-nodes:") => Some(text.clone()),
                _ => None,
            });
            if copy && !selected.is_empty() {
                i.events.retain(|e| !matches!(e, egui::Event::Copy));
            }
            if pasted.is_some() {
                i.events.retain(|e| !matches!(e, egui::Event::Paste(_)));
            }
            (copy, pasted)
        });
        if copy {
            if let Some(text) = comfy::copy(&app.nodes, &selected) {
                ctx.copy_text(text);
                app.toast(ToastKind::Info, format!("Copied {} node(s): Ctrl+V pastes them", selected.len()));
            }
        }
        if let Some(text) = pasted {
            let at = comfy::paste_point(&app.nodes, ctx);
            comfy::paste(&mut app.nodes, &text, at);
        }
    }
    // Ctrl+A selects every node.
    if !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::A)) {
        if let Some(id) = app.nodes.canvas_id {
            let all: Vec<NodeId> = app.nodes.snarl.node_ids().map(|(id, _)| id).collect();
            Snarl::<NodeKind>::set_selected_nodes_at(CANVAS, id, ctx, all);
        }
    }
    // Ctrl+B bypass, Ctrl+M mute, Ctrl+G group the selected nodes.
    if !typing {
        let (bypass, mute, group) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, Key::B),
                i.consume_key(egui::Modifiers::COMMAND, Key::M),
                i.consume_key(egui::Modifiers::COMMAND, Key::G),
            )
        });
        if (bypass || mute) && !selected.is_empty() {
            acts.push(Act::Mode(selected.clone(), if bypass { NodeMode::Bypass } else { NodeMode::Mute }));
        }
        if group {
            acts.push(Act::Group(None, None));
        }
    }
    if !typing && !selected.is_empty() && ctx.input(|i| i.key_pressed(Key::Delete)) {
        acts.push(Act::Remove(selected.clone()));
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter)) {
        acts.push(Act::Run);
    }
    // Esc stops a run (not while typing: there it leaves the field).
    if !typing
        && app.esc_free
        && app.nodes.run.is_some()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
    {
        acts.push(Act::Cancel);
    }
    if !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Period)) {
        acts.push(Act::Fit);
    }
    if app.nodes.fit != Fit::Idle {
        ctx.request_repaint();
    }
    apply(app, ctx, acts, &selected);
}

/// A requested fit, once the nodes have been drawn and hold their sizes: centre the view on the
/// graph (nodes and groups) at the zoom that shows it whole.
fn start_fit(ns: &mut NodesState, ctx: &egui::Context) {
    if ns.fit != Fit::Requested {
        return;
    }
    let Some(canvas) = ns.canvas_rect else { return };
    if ns.snarl.node_ids().next().is_none() && ns.extras.groups.is_empty() {
        ns.fit = Fit::Idle;
        return;
    }
    // egui-snarl measures new nodes over a frame or two: wait until their sizes hold still.
    let graph: Vec<(NodeId, Rect)> = ns.node_rects.iter().map(|(id, _, g)| (*id, *g)).collect();
    if ns.view.is_none() || graph != ns.prev_rects || (graph.is_empty() && ns.extras.groups.is_empty()) {
        return;
    }
    let bounds = canvas::graph_bounds(ns);
    let Some(scale) = fit_view(bounds, canvas) else { return };
    canvas::centre_on(ns, ctx, bounds.center(), Some(scale));
    ns.fit = Fit::Idle;
}

/// Picture nodes being described and the Prompt node being written.
fn running_nodes(ns: &NodesState) -> HashSet<NodeId> {
    let mut out: HashSet<NodeId> = ns.describes.iter().map(|d| d.node).collect();
    if let Some(Run { output, stage: Stage::Writing { .. }, .. }) = &ns.run {
        out.insert(*output);
    }
    out
}

/// Over the canvas the plain mouse wheel zooms, like ComfyUI. egui-snarl zooms only on egui's
/// zoom gesture (Ctrl+wheel or a pinch), so wheel events there get Ctrl added before egui reads
/// them (`App::raw_input_hook`). Not while a menu or popup is open, nor on other workspaces.
pub fn wheel_zoom(app: &mut AppState, ctx: &egui::Context, raw: &mut egui::RawInput) {
    if app.workspace != Workspace::Nodes {
        return;
    }
    if ctx.memory(|m| m.any_popup_open()) {
        return;
    }
    let Some(rect) = app.nodes.canvas_rect else { return };
    let moved = raw.events.iter().rev().find_map(|e| match e {
        egui::Event::PointerMoved(pos) => Some(*pos),
        _ => None,
    });
    let pointer = moved.or_else(|| ctx.pointer_latest_pos());
    if !pointer.is_some_and(|pos| rect.contains(pos)) {
        return;
    }
    // Over a Prompt node the wheel scrolls its text instead of zooming.
    let over_prompt = pointer.is_some_and(|pos| {
        app.nodes.node_rects.iter().any(|(id, screen, _)| {
            screen.contains(pos) && matches!(app.nodes.snarl.get_node(*id), Some(NodeKind::Prompt(_)))
        })
    });
    if over_prompt {
        return;
    }
    zoom_wheel_events(&mut raw.events);
}

/// Mark the mouse wheel events as Ctrl+wheel (egui's zoom).
fn zoom_wheel_events(events: &mut [egui::Event]) {
    for event in events {
        if let egui::Event::MouseWheel { modifiers, .. } = event {
            modifiers.ctrl = true;
            modifiers.command = true;
        }
    }
}

fn left_panel(ui: &mut Ui, model: &ModelName, acts: &mut Vec<Act>) {
    widgets::section_label(ui, "Add node");
    for (index, (name, tip)) in ADD_KINDS.iter().enumerate() {
        let button =
            egui::Button::new(format!("{} {name}", icons::ADD)).min_size(egui::vec2(ui.available_width(), 24.0));
        if ui.add(button).on_hover_text(*tip).clicked() {
            acts.push(Act::Add(index));
        }
    }
    ui.add_space(10.0);
    widgets::section_label(ui, "How it works");
    for tip in [
        "Pick a photo in a Picture node.",
        "Drag from an output (Face, Outfit, Pose ...) to the node that uses it.",
        "Wire people and places into the Shot and the Shot into a Prompt node.",
        &model.fill("Run (Ctrl+Enter): {model} describes what the wires need, then writes the prompt."),
        "Double-click the canvas to search nodes; right-click it for the add menu; drop a wire on empty space to add a matching one.",
        "Mouse wheel zooms; middle-drag (or drag the empty canvas) moves around; Shift+drag selects.",
        "Ctrl+Z / Ctrl+Y undo and redo; Ctrl+C / Ctrl+V copy and paste nodes; Workflow: templates, open, save.",
        "Ctrl+B bypasses a node, Ctrl+M mutes it (left out of the run); right-click it for a title and colour.",
        "Ctrl+G groups the selected nodes: drag the group's bar to move them together; the map in the corner moves the view.",
    ] {
        ui.label(RichText::new(format!("• {tip}")).small().color(Palette::TEXT_DIM));
    }
}

/// The strip above the canvas: Run / Cancel and what the run is doing.
fn run_bar(ui: &mut Ui, ns: &mut NodesState, now: f64, start_first: bool, acts: &mut Vec<Act>) {
    widgets::area_header(ui, "Nodes", |ui| {
        let fit =
            ui.button(format!("{} Fit", egui_phosphor::regular::CORNERS_OUT)).on_hover_text("Show the whole graph (.)");
        if fit.clicked() {
            acts.push(Act::Fit);
        }
        ui.toggle_value(&mut ns.show_map, format!("{} Map", egui_phosphor::regular::MAP_TRIFOLD))
            .on_hover_text("The minimap in the canvas corner");
        comfy::menu(ui, acts);
        if ns.run.is_some() {
            if ui.button(format!("{} Cancel", icons::STOP)).on_hover_text("Stop the run").clicked() {
                acts.push(Act::Cancel);
            }
        } else {
            let label = if start_first { format!("Start {} and run", ns.model.mid()) } else { "Run".to_string() };
            let run = egui::Button::new(
                RichText::new(format!("{} {label}", icons::PLAY)).font(theme::semibold(13.5)).color(Color32::WHITE),
            )
            .fill(theme::accent(ui.ctx()))
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(96.0, 26.0));
            let tip = "Describe what the wires need, then write the prompt (Ctrl+Enter)";
            if ui.add(run).on_hover_text(tip).clicked() {
                acts.push(Act::Run);
            }
        }
        let status = match &ns.run {
            Some(run) => {
                let secs = widgets::fmt_secs((now - run.started).max(0.0) as u64);
                let doing = match &run.stage {
                    Stage::Describing => {
                        let n = ns.describes.iter().filter(|d| d.for_run).count();
                        let video = run.video.and_then(|v| ns.video_work.get(&v)).filter(|w| w.run_busy());
                        match (n, video) {
                            (0, Some(w)) if w.scan.is_some() => "Finding the video's shots...".to_string(),
                            (0, Some(_)) => "Describing the video's shots...".to_string(),
                            (1, _) => "Describing a picture...".to_string(),
                            (n, _) => format!("Describing pictures ({n} left)..."),
                        }
                    }
                    Stage::Writing { phase, .. } => phase.clone(),
                };
                Some((format!("{doing} {secs}"), RUNNING))
            }
            None => ns.last_run.clone().map(|text| (text, Palette::TEXT_DIM)),
        };
        if let Some((text, color)) = status {
            ui.label(RichText::new(text).color(color));
        }
    });
}

/// Why the last run did not start or stopped.
fn run_problems(ui: &mut Ui, ns: &NodesState) {
    let Some(error) = &ns.run_error else { return };
    egui::Frame::new()
        .fill(Color32::from_rgb(64, 36, 34))
        .stroke(Stroke::new(1.0_f32, Palette::ERR))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&error.title).strong().color(Palette::ERR));
            for problem in &error.problems {
                ui.label(RichText::new(format!("• {problem}")).small().color(Palette::TEXT));
            }
        });
    ui.add_space(6.0);
}

/// The settings of the selected node.
fn properties(
    ui: &mut Ui,
    app: &mut AppState,
    selected: &[NodeId],
    wired: &[(usize, RefRole)],
    whole: &HashMap<NodeId, Vec<RefRole>>,
    acts: &mut Vec<Act>,
) {
    let [node] = selected else {
        let text = if selected.is_empty() {
            "Click a node to see its properties. Right-click the canvas to add one."
        } else {
            "Several nodes are selected: click one to see its properties (Delete removes them all)."
        };
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    };
    let node = *node;
    let now = app.time;
    let ns = &mut app.nodes;
    if let Some(kind) = ns.snarl.get_node(node) {
        let default_title = header_text(kind, &BTreeMap::new(), node);
        canvas::meta_editor(ui, ns.extras.meta.entry(node.0).or_default(), &default_title);
        ui.add_space(4.0);
    }
    if matches!(ns.snarl.get_node(node), Some(NodeKind::Video(_))) {
        video_properties(ui, ns, node, now, acts);
        return;
    }
    let video = wired_video(&ns.snarl, node);
    let Some(kind) = ns.snarl.get_node_mut(node) else { return };
    let title = format!("Properties  ·  {}", kind.title());
    widgets::panel(ui, "nodes-properties", &title, true, |ui| match kind {
        NodeKind::Picture(p) => {
            let wired: Vec<RefRole> = wired.iter().filter(|(id, _)| *id == node.0).map(|(_, r)| *r).collect();
            let covered = whole.get(&node).map_or(&[][..], Vec::as_slice);
            let lists = (ns.describes.as_slice(), &mut ns.notes);
            picture_properties(ui, node, p, &wired, covered, lists, &ns.model, now, acts);
        }
        NodeKind::Lora(l) => lora_properties(ui, l, &ns.lora_choices, &ns.model),
        NodeKind::Video(_) => {}
        NodeKind::Shot(s) => {
            ui.label(
                RichText::new("Everything except the pictures: they come from the wires.")
                    .small()
                    .color(Palette::TEXT_DIM),
            );
            // The wired video for the panel (cuts as in Video 1, the length that fits), not kept.
            s.spec.video = video.clone();
            shot_form::shot_panel(ui, &mut s.spec, true);
            s.spec.video = None;
            shot_form::look_panel(ui, &mut s.spec, &ns.model);
            shot_form::dialogue_panel(ui, &mut s.spec, &ns.model);
        }
        NodeKind::Prompt(p) => {
            if p.prompt.trim().is_empty() {
                ui.label(RichText::new("No prompt yet: press Run.").color(Palette::TEXT_DIM));
            } else {
                let mut text = p.prompt.clone();
                widgets::code_view(ui, "nodes-prompt-text", &mut text, 14, false);
                ui.horizontal(|ui| {
                    widgets::copy_button(ui, &p.prompt, "Copy prompt");
                    if ui.button(format!("{} Open in Write", icons::WRITE)).clicked() {
                        acts.push(Act::OpenInWrite(node));
                    }
                });
                if let Some(id) = &p.history_id {
                    ui.label(RichText::new(format!("Saved to History: {id}")).small().color(Palette::TEXT_DIM));
                }
            }
        }
        NodeKind::Person(s) | NodeKind::Place(s) | NodeKind::Prop(s) | NodeKind::Style(s) => {
            widgets::prop_row(ui, "Name", |ui| {
                ui.add(TextEdit::singleline(&mut s.name).desired_width(f32::INFINITY).hint_text("optional"))
            });
            ui.label(RichText::new("Notes").small().color(Palette::TEXT_DIM));
            ui.add(
                TextEdit::multiline(&mut s.notes)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("More about it, sent as written"),
            );
        }
    });
}

/// The Shot a node's first output is wired into.
fn shot_of(snarl: &Snarl<NodeKind>, node: NodeId) -> Option<NodeId> {
    snarl
        .out_pin(OutPinId { node, output: 0 })
        .remotes
        .iter()
        .map(|r| r.node)
        .find(|n| matches!(snarl.get_node(*n), Some(NodeKind::Shot(_))))
}

/// A Video node's card (the same as Write's), with the clip length of the Shot it feeds.
fn video_properties(ui: &mut Ui, ns: &mut NodesState, node: NodeId, now: f64, acts: &mut Vec<Act>) {
    let shot = shot_of(&ns.snarl, node);
    let mut duration = match shot.and_then(|s| ns.snarl.get_node(s)) {
        Some(NodeKind::Shot(s)) => s.spec.duration_s,
        _ => 0,
    };
    let before = duration;
    let work = ns.video_work.entry(node).or_default();
    let Some(NodeKind::Video(v)) = ns.snarl.get_node_mut(node) else { return };
    let events = video_panel::video_panel(ui, &mut v.video, &mut duration, &work.view(now, ns.model.clone()), false);
    if !events.is_empty() {
        acts.push(Act::Video(node, events));
    }
    if let (true, Some(NodeKind::Shot(s))) = (duration != before, shot.and_then(|s| ns.snarl.get_node_mut(s))) {
        s.spec.duration_s = duration;
    }
    if shot.is_none() {
        ui.label(RichText::new("Wire it into a Shot's Video input.").small().color(Palette::TEXT_DIM));
    }
}

/// What the shared video jobs reach for a Video node (the clip length is the Shot's: a new
/// video sets it in [`on_event`]).
pub(super) fn video_parts(app: &mut AppState, node: NodeId) -> Option<video_panel::Parts<'_>> {
    let NodesState { video_work, snarl, .. } = &mut app.nodes;
    let Some(NodeKind::Video(v)) = snarl.get_node_mut(node) else { return None };
    Some(video_panel::Parts { work: video_work.entry(node).or_default(), video: &mut v.video, duration: None })
}

#[allow(clippy::too_many_arguments)]
fn picture_properties(
    ui: &mut Ui,
    node: NodeId,
    p: &mut PictureNode,
    wired: &[RefRole],
    covered: &[RefRole],
    (describes, notes): (&[NodeDescribe], &mut HashMap<(NodeId, RefRole), Note>),
    model: &ModelName,
    now: f64,
    acts: &mut Vec<Act>,
) {
    let side = ui.available_width().min(220.0);
    if thumbnail(ui, p.path.as_deref(), side).clicked() {
        acts.push(Act::Pick(node));
    }
    ui.horizontal(|ui| {
        if ui.button("Choose picture...").clicked() {
            acts.push(Act::Pick(node));
        }
        if let Some(path) = p.path.as_ref().filter(|p| p.is_file()) {
            if ui.button("Show in Explorer").clicked() {
                if let Err(e) = util::reveal_in_explorer(path) {
                    eprintln!("reveal {}: {e:#}", path.display());
                }
            }
        }
    });
    ui.add_space(4.0);
    // A person taken whole from the picture: one description of them, first.
    let whole = !covered.is_empty() || !p.text(RefRole::Person).is_empty();
    let shown: Vec<RefRole> = whole
        .then_some(RefRole::Person)
        .into_iter()
        .chain(nodes::PICTURE_OUTPUTS.iter().filter_map(|pin| match pin {
            Pin::Aspect(role) => Some(*role),
            _ => None,
        }))
        .filter(|role| *role == RefRole::Person || wired.contains(role) || !p.text(*role).is_empty())
        .collect();
    if shown.is_empty() {
        ui.label(
            RichText::new(model.fill(
                "Wire an output (Face, Outfit, Pose ...) into a Person, Place, Object or Style node: Run then has \
                 {model} describe that aspect.",
            ))
            .small()
            .color(Palette::TEXT_DIM),
        );
    }
    for role in shown {
        let pin = Pin::Aspect(role);
        let is_whole = role == RefRole::Person;
        // Wired, or (the whole person) standing for wired aspects.
        let used = wired.contains(&role) || (is_whole && !covered.is_empty());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let label = if is_whole { "Whole person" } else { pin.label() };
            let color = if is_whole { Palette::TEXT } else { pin_color(pin) };
            ui.label(RichText::new(label).strong().color(color));
            if !used {
                ui.label(RichText::new("not wired").small().color(Palette::TEXT_FAINT));
            }
            if let Some(d) = describes.iter().find(|d| d.node == node && d.role == role) {
                let secs = (now - d.started).max(0.0) as u64;
                let phase = if d.phase.is_empty() { "Describing..." } else { d.phase.as_str() };
                ui.label(RichText::new(format!("{phase} {}", widgets::fmt_secs(secs))).small().color(RUNNING));
            } else if !p.text(role).is_empty() {
                let again = ui
                    .add_enabled(p.path.is_some(), egui::Button::new("Re-describe").small())
                    .on_hover_text(format!("Ask {} to look at this aspect of the picture again", model.mid()));
                if again.clicked() {
                    acts.push(Act::Redescribe(node, role));
                }
            }
            let source = match p.aspect(role) {
                Some(a) if a.is_auto() => Some("by the model"),
                Some(a) if !a.text.trim().is_empty() => Some("yours"),
                _ => used.then_some("described on Run"),
            };
            if let Some(source) = source {
                ui.label(RichText::new(source).small().color(Palette::TEXT_FAINT));
            }
        });
        match notes.get(&(node, role)) {
            Some(Note::Failed(error)) => {
                ui.label(RichText::new(error).small().color(Palette::ERR));
            }
            Some(Note::Offer(text)) => {
                let text = text.clone();
                ui.horizontal_wrapped(|ui| {
                    let ready = format!("{}'s description is ready:", model);
                    ui.label(RichText::new(ready).small().color(Palette::INFO));
                    if ui.small_button("Use it").on_hover_text(text.as_str()).clicked() {
                        let aspect = p.aspect_mut(role);
                        aspect.text = text.clone();
                        aspect.auto_text = Some(text.clone());
                        notes.remove(&(node, role));
                    } else if ui.small_button("Dismiss").clicked() {
                        notes.remove(&(node, role));
                    }
                });
            }
            None => {}
        }
        let hint = model.fill(if is_whole {
            "Face, hair, build and outfit in one: {model} looks at the picture once on Run, or type it yourself"
        } else if covered.contains(&role) {
            "Comes from the whole person above; type here to say it yourself"
        } else {
            "{model} describes it on Run, or type it yourself"
        });
        let aspect = p.aspect_mut(role);
        ui.add(
            TextEdit::multiline(&mut aspect.text)
                .desired_rows(if is_whole { 5 } else { 3 })
                .desired_width(f32::INFINITY)
                .hint_text(hint),
        );
    }
}

fn lora_properties(ui: &mut Ui, l: &mut Lora, choices: &[Lora], model: &ModelName) {
    egui::ComboBox::from_id_salt("nodes-lora-saved")
        .selected_text(if l.name.trim().is_empty() { "Choose a LoRA..." } else { l.label() })
        .width(ui.available_width())
        .show_ui(ui, |ui| lora_list(ui, l, choices));
    let (text, color) = lora_panel::state_line(l);
    ui.label(RichText::new(text).small().color(color));
    ui.label(
        RichText::new(
            "Of its trigger phrases only those that fit the movement go in. Find triggers in a pasted description \
             with the LoRAs card's Edit (Write or Motion).",
        )
        .small()
        .color(Palette::TEXT_FAINT),
    );
    ui.checkbox(&mut l.needs_no_triggers, "Needs no trigger words (a speed or quality LoRA)");
    widgets::prop_row(ui, "Name", |ui| ui.add(TextEdit::singleline(&mut l.name).desired_width(f32::INFINITY)));
    ui.label(RichText::new("Trigger words (exactly as the LoRA expects them)").small().color(Palette::TEXT_DIM));
    let mut remove = None;
    for (i, trigger) in l.triggers.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(trigger).desired_width(ui.available_width() - 28.0));
            if widgets::icon_button(ui, icons::REMOVE, "Remove this trigger").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        l.triggers.remove(i);
    }
    if ui.button(format!("{} Trigger", icons::ADD)).clicked() {
        l.triggers.push(String::new());
    }
    ui.label(RichText::new(format!("Hint for {} (optional)", model.mid())).small().color(Palette::TEXT_DIM));
    ui.add(TextEdit::singleline(&mut l.hint).desired_width(f32::INFINITY).hint_text("e.g. tie it to her steps"));
}

/// What the canvas sends: problems, warnings and the request text.
fn request_panel(ui: &mut Ui, compiled: &Compiled) {
    widgets::panel(ui, "nodes-request", "Request", true, |ui| {
        for problem in &compiled.problems {
            ui.label(RichText::new(format!("{} {problem}", icons::CROSS)).small().color(Palette::ERR));
        }
        for warning in &compiled.warnings {
            ui.label(RichText::new(format!("{} {warning}", icons::WARN)).small().color(Palette::WARN));
        }
        if !compiled.text.is_empty() {
            let facts = format!(
                "r2v · {} picture(s){}",
                compiled.pictures.len(),
                if compiled.lint_ctx.first_frame_pinned == Some(true) {
                    " · Ref 1 pinned as the first frame"
                } else {
                    ""
                }
            );
            ui.label(RichText::new(facts).small().color(Palette::TEXT_DIM));
            let mut text = compiled.text.clone();
            widgets::code_view(ui, "nodes-request-text", &mut text, 8, false);
            widgets::copy_button(ui, &compiled.text, "Copy request");
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------

fn apply(app: &mut AppState, ctx: &egui::Context, acts: Vec<Act>, selected: &[NodeId]) {
    for act in acts {
        match act {
            Act::Pick(node) => pick_picture(app, ctx, node),
            Act::Redescribe(node, role) => start_describe(app, node, role, true, false),
            Act::Add(index) => add_node(app, index, selected),
            Act::Remove(ids) => {
                for id in ids {
                    if app.nodes.video_work.contains_key(&id) {
                        video_panel::cancel_describes(app, VideoSlot::Node(id));
                        app.nodes.video_work.remove(&id);
                    }
                    if app.nodes.snarl.get_node(id).is_some() {
                        app.nodes.snarl.remove_node(id);
                    }
                    app.nodes.extras.meta.remove(&id.0);
                }
            }
            Act::Mode(ids, mode) => app.nodes.extras.toggle(&ids, mode),
            Act::Group(node, at) => {
                let around: Vec<NodeId> =
                    if selected.is_empty() { node.into_iter().collect() } else { selected.to_vec() };
                canvas::add_group(&mut app.nodes, &around, at);
            }
            Act::Video(node, events) => video_panel::apply_events(app, VideoSlot::Node(node), events),
            Act::Run => start_run(app),
            Act::Cancel => cancel_run(app),
            Act::OpenInWrite(node) => open_in_write(app, node),
            Act::Fit => app.nodes.fit = Fit::Requested,
            Act::Flow(flow) => workflow(app, flow),
        }
    }
    cancel_stale(app);
}

/// New, a template, Open or Save as from the Workflow menu (a replaced graph comes back with Ctrl+Z).
fn workflow(app: &mut AppState, flow: Flow) {
    if app.nodes.run.is_some() && !matches!(flow, Flow::SaveAs) {
        app.toast(ToastKind::Warn, "A run is going: cancel it first");
        return;
    }
    let replace = |app: &mut AppState, (snarl, extras): (Snarl<NodeKind>, Extras), what: String| {
        app.nodes.snarl = snarl;
        app.nodes.extras = extras;
        app.nodes.group_renaming = None;
        app.nodes.fit = Fit::Requested;
        app.nodes.failed.clear();
        app.nodes.run_error = None;
        app.toast(ToastKind::Info, format!("{what} - Ctrl+Z brings back the graph before"));
    };
    match flow {
        Flow::New => replace(app, (starter(), Extras::default()), "A new graph".to_string()),
        Flow::Template(i) => {
            let name = comfy::TEMPLATES.get(i).map_or("Template", |t| t.0);
            replace(app, (comfy::template(i), Extras::default()), format!("Template: {name}"));
        }
        Flow::Open => match comfy::open_file() {
            Some(Ok((path, read))) => replace(app, read, format!("Opened {}", file_label(&path))),
            Some(Err(e)) => app.toast(ToastKind::Error, format!("Could not open the workflow: {e}")),
            None => {}
        },
        Flow::SaveAs => match comfy::save_file(&app.nodes.snarl, &app.nodes.extras) {
            Some(Ok(path)) => app.toast(ToastKind::Ok, format!("Saved {}", file_label(&path))),
            Some(Err(e)) => app.toast(ToastKind::Error, format!("Could not save the workflow: {e}")),
            None => {}
        },
    }
}

fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// A new node to the right of the selected one, else in the middle of what the canvas shows (to
/// the right of all nodes when nothing is drawn yet).
fn add_node(app: &mut AppState, index: usize, selected: &[NodeId]) {
    let centre = canvas_centre(&app.nodes);
    let snarl = &mut app.nodes.snarl;
    let anchor = selected.first().and_then(|id| snarl.get_node_info(*id)).map(|n| n.pos);
    let pos = match (anchor, centre) {
        (Some(pos), _) => pos + egui::vec2(340.0, 0.0),
        (None, Some(centre)) => centre - egui::vec2(100.0, 60.0),
        (None, None) => {
            let right =
                snarl.nodes_pos().map(|(pos, _)| pos.x).fold(None, |m: Option<f32>, x| Some(m.map_or(x, |m| m.max(x))));
            let top = snarl.nodes_pos().map(|(pos, _)| pos.y).fold(f32::INFINITY, f32::min);
            Pos2::new(right.map_or(40.0, |x| x + 340.0), if top.is_finite() { top } else { 40.0 })
        }
    };
    snarl.insert_node(pos, new_node(index));
}

/// The middle of the canvas in graph coordinates (once it was drawn).
fn canvas_centre(ns: &NodesState) -> Option<Pos2> {
    Some(ns.view?.to_graph(ns.canvas_rect?.center()))
}

/// Choose the picture of a node (its old descriptions go; Run describes the new one).
fn pick_picture(app: &mut AppState, ctx: &egui::Context, node: NodeId) {
    let Some(path) = util::pick_images("Picture for the node").into_iter().next() else { return };
    let ns = &mut app.nodes;
    let Some(NodeKind::Picture(p)) = ns.snarl.get_node_mut(node) else { return };
    if let Some(old) = &p.path {
        ctx.forget_image(&util::file_uri(old));
    }
    p.set_path(path);
    ns.notes.retain(|(n, _), _| *n != node);
    ns.failed.remove(&node);
}

/// Load the result of a Prompt node into Write (its History entry when it was saved).
fn open_in_write(app: &mut AppState, node: NodeId) {
    let Some(NodeKind::Prompt(p)) = app.nodes.snarl.get_node(node) else { return };
    if p.prompt.trim().is_empty() {
        return;
    }
    let entry = p.history_id.as_deref().and_then(|id| bh3::history::load(id).ok()).unwrap_or_else(|| {
        let mut entry = HistoryEntry::new(Mode::R2v, &p.request, &p.prompt);
        entry.id = String::new();
        entry.lint_context = p.lint_ctx.clone();
        entry.spec = p.spec.clone();
        entry
    });
    super::write::open_entry(app, &entry);
}

// ---------------------------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------------------------

/// Run: check the graph, describe the aspects it uses that have no text yet, then write.
fn start_run(app: &mut AppState) {
    if app.nodes.run.is_some() {
        return;
    }
    let graph = canvas::active_graph(&app.nodes.snarl, &app.nodes.extras);
    let compiled = nodes::compile(&graph);
    let ns = &mut app.nodes;
    ns.failed.clear();
    ns.run_error = None;
    ns.last_run = None;
    if !compiled.problems.is_empty() {
        ns.run_error =
            Some(RunError { title: "The graph cannot run yet".to_string(), problems: compiled.problems.clone() });
        return;
    }
    if let Some(why) = prompt_common::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    // The click starts Bonsai when it is off and does not start by itself (Write's button does too).
    if prompt_common::needs_start(app) {
        app.send(Command::StartServer);
    }
    let Some(output) = compiled.output.map(NodeId) else { return };
    // A person taken whole from a picture is one describe (Graph::whole_person), not one per aspect.
    let needed: Vec<(NodeId, RefRole)> = graph
        .describe_jobs(&compiled)
        .into_iter()
        .map(|(id, role)| (NodeId(id), role))
        .filter(|(id, role)| match app.nodes.snarl.get_node(*id) {
            Some(NodeKind::Picture(p)) => p.text(*role).is_empty(),
            _ => false,
        })
        .collect();
    // The Video node wired into the Shot (a bypassed or muted one is not).
    let video = compiled.shot.and_then(|shot| graph.wires.iter().find(|w| w.to == (shot, 3)).map(|w| NodeId(w.from.0)));
    let video_needs = video.filter(|node| match app.nodes.snarl.get_node(*node) {
        Some(NodeKind::Video(VideoNode { video: Some(v) })) => {
            v.shots.iter().any(|s| s.description.trim().is_empty())
                || (v.role == bh3::video::VideoRole::Recreate && v.person.trim().is_empty())
        }
        _ => false,
    });
    // A video whose shots were never found (a scan failed or was cancelled): find them first.
    let video_unscanned = video.filter(|node| match app.nodes.snarl.get_node(*node) {
        Some(NodeKind::Video(VideoNode { video: Some(v) })) => v.path.is_some() && v.shots.is_empty(),
        _ => false,
    });
    // An old error of the run's video (or of another Video node) does not stop this run.
    if let Some(node) = video {
        if let Some(work) = app.nodes.video_work.get_mut(&node) {
            work.error = None;
        }
    }
    app.nodes.run = Some(Run {
        output,
        started: app.time,
        stage: Stage::Describing,
        describe_failed: false,
        previous: None,
        video,
    });
    for (node, role) in needed {
        start_describe(app, node, role, false, true);
    }
    if let Some(node) = video_unscanned {
        video_panel::scan_for_run(app, VideoSlot::Node(node));
    } else if let Some(node) = video_needs {
        video_panel::describe_all(app, VideoSlot::Node(node), false, true);
    }
    advance(app);
}

/// Go on when the run's describes are done: stop when one failed, else write the prompt.
fn advance(app: &mut AppState) {
    let ns = &mut app.nodes;
    let Some(run) = ns.run.as_ref() else { return };
    let video_busy = ns.video_work.values().any(VideoWork::run_busy);
    if !matches!(run.stage, Stage::Describing) || ns.describes.iter().any(|d| d.for_run) || video_busy {
        return;
    }
    let video_failed = run.video.and_then(|v| ns.video_work.get(&v)).and_then(|w| w.error.clone());
    if let Some(error) = video_failed {
        ns.run = None;
        ns.run_error = Some(RunError {
            title: "The video's shots could not be described".to_string(),
            problems: vec![
                error,
                "Fix it in the Video node's Properties (or type the shots), then Run again".to_string(),
            ],
        });
        return;
    }
    if run.describe_failed {
        ns.run = None;
        ns.run_error = Some(RunError {
            title: "Describing a picture failed".to_string(),
            problems: vec![
                "See the red node: fix it, or type the description in Properties, then Run again".to_string()
            ],
        });
        return;
    }
    let output = run.output;
    let compiled = compile(ns);
    if !compiled.problems.is_empty() {
        ns.run = None;
        ns.run_error = Some(RunError { title: "The graph cannot run yet".to_string(), problems: compiled.problems });
        return;
    }
    // The form: History keeps it, and Open in Write opens its pictures, action and length.
    let mut job = match WriteJob::from_spec(&compiled.spec, app.config.writer_params.clone()) {
        Ok(job) => job,
        Err(e) => {
            ns.run = None;
            ns.run_error =
                Some(RunError { title: "The request could not be made".to_string(), problems: vec![format!("{e:#}")] });
            return;
        }
    };
    job.save_history = app.config.save_history;
    // Nodes sends the form: a motion video or one take is written part by part, as on Write.
    job.sections = true;
    let id = app.submit(JobKind::Write(job));
    let ns = &mut app.nodes;
    let fresh = PromptNode {
        request: compiled.text,
        spec: Some(compiled.spec),
        lint_ctx: Some(compiled.lint_ctx),
        ..PromptNode::default()
    };
    let previous = match ns.snarl.get_node_mut(output) {
        Some(NodeKind::Prompt(p)) => Some(std::mem::replace(p, fresh)),
        _ => None,
    };
    if let Some(run) = ns.run.as_mut() {
        run.previous = previous;
        run.stage = Stage::Writing { id, phase: "Sending...".to_string() };
    }
}

/// Stop the run: its describes and its write job.
fn cancel_run(app: &mut AppState) {
    let videos: Vec<NodeId> = app.nodes.video_work.iter().filter(|(_, w)| w.run_busy()).map(|(id, _)| *id).collect();
    for node in videos {
        video_panel::cancel_describes(app, VideoSlot::Node(node));
        if let Some(work) = app.nodes.video_work.get_mut(&node) {
            work.scan = None;
        }
    }
    let ids: Vec<JobId> = app.nodes.describes.iter().filter(|d| d.for_run).map(|d| d.id).collect();
    app.nodes.describes.retain(|d| !d.for_run);
    for id in ids {
        app.cancel(id);
    }
    if let Some(run) = app.nodes.run.take() {
        if let Stage::Writing { id, .. } = run.stage {
            app.cancel(id);
        }
        restore_output(&mut app.nodes, run.output, run.previous);
        app.nodes.last_run = Some("Cancelled".to_string());
    }
}

/// Put the Prompt node back as it was before the run (a failed or cancelled write).
fn restore_output(ns: &mut NodesState, output: NodeId, previous: Option<PromptNode>) {
    if let (Some(previous), Some(NodeKind::Prompt(p))) = (previous, ns.snarl.get_node_mut(output)) {
        *p = previous;
    }
}

/// Ask Bonsai to describe one aspect of a picture node (`fresh`: skip the saved description;
/// without it, an aspect that already has text is left alone). `for_run`: part of the run.
fn start_describe(app: &mut AppState, node: NodeId, role: RefRole, fresh: bool, for_run: bool) {
    let ns = &mut app.nodes;
    let Some(NodeKind::Picture(p)) = ns.snarl.get_node(node) else { return };
    let Some(path) = p.path.clone() else { return };
    if ns.describes.iter().any(|d| d.node == node && d.role == role) || (!fresh && !p.text(role).is_empty()) {
        return;
    }
    let replaces = p.text(role).to_string();
    let failure = if !path.is_file() {
        Some(format!("The picture is not found: {}", path.display()))
    } else if app.status.props.as_ref().is_some_and(|props| !props.vision) {
        Some(capitalize(describe::NO_VISION))
    } else {
        None
    };
    if let Some(error) = failure {
        ns.notes.insert((node, role), Note::Failed(error));
        ns.failed.insert(node);
        if let Some(run) = ns.run.as_mut().filter(|_| for_run) {
            run.describe_failed = true;
        }
        return;
    }
    ns.notes.remove(&(node, role));
    ns.failed.remove(&node);
    let id = app.submit(JobKind::Describe { image: path.clone(), role, use_cache: !fresh, look: Default::default() });
    app.nodes.describes.push(NodeDescribe {
        id,
        node,
        role,
        path,
        replaces,
        started: app.time,
        phase: String::new(),
        for_run,
    });
}

/// Cancel describes whose node is gone or has another picture now, and a run whose Prompt node
/// is gone; then let the run go on.
fn cancel_stale(app: &mut AppState) {
    let ns = &app.nodes;
    let stale: Vec<JobId> = ns
        .describes
        .iter()
        .filter(|d| match ns.snarl.get_node(d.node) {
            Some(NodeKind::Picture(p)) => p.path.as_deref() != Some(d.path.as_path()),
            _ => true,
        })
        .map(|d| d.id)
        .collect();
    for id in stale {
        app.nodes.describes.retain(|d| d.id != id);
        app.cancel(id);
    }
    let ns = &mut app.nodes;
    let alive: HashSet<NodeId> = ns.snarl.node_ids().map(|(id, _)| id).collect();
    ns.notes.retain(|(node, _), _| alive.contains(node));
    ns.failed.retain(|node| alive.contains(node));
    if ns.run.as_ref().is_some_and(|run| !alive.contains(&run.output)) {
        cancel_run(app);
    } else {
        advance(app);
    }
}

/// Events of this workspace's describe and write jobs.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let videos: Vec<NodeId> = app.nodes.video_work.keys().copied().collect();
    for node in videos {
        let new_video = match ev {
            Event::VideoScanned { id, scan } => app
                .nodes
                .video_work
                .get(&node)
                .and_then(|w| w.scan.as_ref())
                .filter(|s| s.id == *id && s.new_video)
                .map(|_| bh3::video::suggested_duration(scan.info.length_s)),
            _ => None,
        };
        if video_panel::on_event(app, VideoSlot::Node(node), ev) {
            if let Some(duration) = new_video {
                let ns = &mut app.nodes;
                if let Some(NodeKind::Shot(s)) = shot_of(&ns.snarl, node).and_then(|s| ns.snarl.get_node_mut(s)) {
                    s.spec.duration_s = duration;
                }
            }
            advance(app);
            return;
        }
    }
    let id = match ev {
        Event::JobPhase { id, .. }
        | Event::JobDelta { id, .. }
        | Event::DescribeDone { id, .. }
        | Event::WriteDone { id, .. }
        | Event::JobFailed { id, .. } => *id,
        Event::JobCancelled(id) => *id,
        _ => return,
    };
    let writing = matches!(&app.nodes.run, Some(Run { stage: Stage::Writing { id: w, .. }, .. }) if *w == id);
    if writing {
        write_event(app, ev);
    } else if app.nodes.describes.iter().any(|d| d.id == id) {
        describe_event(app, id, ev);
        advance(app);
    }
}

fn describe_event(app: &mut AppState, id: JobId, ev: &Event) {
    let ns = &mut app.nodes;
    let Some(pos) = ns.describes.iter().position(|d| d.id == id) else { return };
    match ev {
        Event::JobPhase { phase, .. } => {
            if phase.as_str() != phase::CANCELLING {
                ns.describes[pos].phase = phase.clone();
            }
        }
        Event::DescribeDone { outcome, .. } => {
            let job = ns.describes.remove(pos);
            if let Some(NodeKind::Picture(p)) = ns.snarl.get_node_mut(job.node) {
                if p.path.as_deref() == Some(job.path.as_path())
                    && !p.aspect_mut(job.role).apply(&outcome.description, &job.replaces)
                {
                    ns.notes.insert((job.node, job.role), Note::Offer(outcome.description.clone()));
                }
            }
            if outcome.timings.is_some() {
                app.last_timings = outcome.timings.clone();
            }
        }
        Event::JobFailed { error, .. } => {
            let job = ns.describes.remove(pos);
            ns.notes.insert((job.node, job.role), Note::Failed(error.clone()));
            ns.failed.insert(job.node);
            if let Some(run) = ns.run.as_mut().filter(|_| job.for_run) {
                run.describe_failed = true;
            }
        }
        Event::JobCancelled(_) => {
            ns.describes.remove(pos);
        }
        _ => {}
    }
}

/// Events of the run's write job: phases, the streamed prompt, the result.
fn write_event(app: &mut AppState, ev: &Event) {
    let ns = &mut app.nodes;
    let Some(run) = ns.run.as_mut() else { return };
    let output = run.output;
    match ev {
        Event::JobPhase { phase, .. } => {
            if let Stage::Writing { phase: current, .. } = &mut run.stage {
                *current = phase.clone();
            }
        }
        Event::JobDelta { content, .. } => {
            if let Some(NodeKind::Prompt(p)) = ns.snarl.get_node_mut(output) {
                p.prompt.push_str(content);
            }
        }
        Event::WriteDone { outcome, .. } => {
            let started = run.started;
            ns.run = None;
            if let Some(NodeKind::Prompt(p)) = ns.snarl.get_node_mut(output) {
                p.prompt = outcome.prompt.clone();
                p.score = Some(outcome.lint.score);
                p.errors = outcome.lint.errors();
                p.warnings = outcome.lint.warnings();
                p.history_id = outcome.history_id.clone();
            }
            let secs = widgets::fmt_secs((app.time - started).max(0.0) as u64);
            ns.last_run = Some(format!("Done in {secs}, score {}", outcome.lint.score));
            if outcome.result.timings.is_some() {
                app.last_timings = outcome.result.timings.clone();
            }
        }
        Event::JobFailed { error, .. } => {
            if let Some(run) = ns.run.take() {
                restore_output(ns, run.output, run.previous);
            }
            ns.failed.insert(output);
            ns.run_error =
                Some(RunError { title: "Writing the prompt failed".to_string(), problems: vec![error.clone()] });
        }
        Event::JobCancelled(_) => {
            if let Some(run) = ns.run.take() {
                restore_output(ns, run.output, run.previous);
            }
            ns.last_run = Some("Cancelled".to_string());
        }
        _ => {}
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_starter_canvas_makes_a_request() {
        let snarl = starter();
        let graph = graph_of(&snarl);
        assert_eq!(graph.nodes.len(), 4);
        assert_eq!(
            graph.wires.len(),
            6,
            "face, hair, body, outfit, the person into the shot, the shot into the prompt"
        );
        let compiled = nodes::compile(&graph);
        assert_eq!(compiled.problems, vec!["The picture node of Ref 1 has no picture: pick one".to_string()]);
        assert_eq!(compiled.output, Some(3));
        let json = serde_json::to_string(&snarl).unwrap();
        let back: Snarl<NodeKind> = serde_json::from_str(&json).unwrap();
        let sorted = |mut g: Graph| {
            g.wires.sort_by_key(|w| (w.from, w.to));
            g
        };
        assert_eq!(sorted(graph_of(&back)), sorted(graph));
    }

    #[test]
    fn every_pin_kind_has_a_node_on_the_other_side() {
        for (index, (name, _)) in ADD_KINDS.iter().enumerate() {
            let kind = new_node(index);
            assert_eq!(kind.title(), *name, "ADD_KINDS order");
            for pin in kind.outputs() {
                assert!((0..ADD_KINDS.len()).any(|i| input_of(&new_node(i), *pin).is_some()), "{pin:?} of {name}");
            }
            for pin in kind.inputs() {
                assert!((0..ADD_KINDS.len()).any(|i| output_of(&new_node(i), *pin).is_some()), "{pin:?} of {name}");
            }
        }
        assert_eq!(header_text(&new_node(1), &BTreeMap::new(), NodeId(0)), "Person");
        assert_eq!(header_text(&new_node(0), &BTreeMap::from([(4, 2)]), NodeId(4)), "Picture  ·  Ref 2");
        assert_eq!(short("abcdefgh", 5), "abcd…");
    }

    #[test]
    fn fit_zooms_the_graph_into_the_canvas() {
        let canvas = Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(1000.0, 600.0));
        let graph = |w: f32, h: f32| Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h));
        // 2000 wide into 1000 - 2 * 60: zoom 0.44.
        let zoom = fit_view(graph(2000.0, 400.0), canvas).unwrap();
        assert!((zoom - 0.44).abs() < 1e-4, "{zoom}");
        assert!(fit_view(Rect::NOTHING, canvas).is_none());
        // A narrow graph: its height decides (600 - 2 * 60 for 400: 1.2).
        let zoom = fit_view(graph(40.0, 400.0), canvas).unwrap();
        assert!((zoom - 1.2).abs() < 1e-4, "{zoom}");
        // A small one is not blown up past 1.25.
        assert_eq!(fit_view(graph(40.0, 20.0), canvas), Some(1.25));
    }

    #[test]
    fn the_wheel_becomes_zoom() {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            modifiers: egui::Modifiers::NONE,
        };
        let mut events = vec![wheel, egui::Event::PointerMoved(Pos2::ZERO)];
        zoom_wheel_events(&mut events);
        assert!(matches!(&events[0], egui::Event::MouseWheel { modifiers, .. } if modifiers.ctrl && modifiers.command));
        assert_eq!(events[1], egui::Event::PointerMoved(Pos2::ZERO));
    }
}
