//! The node builder (r2v): pictures wired into the people, place, objects and style of a clip,
//! then into a Shot, compiled into a request for Bonsai.
//!
//! A [`NodeKind::Picture`] has one output per aspect it can give ([`PICTURE_OUTPUTS`]: face, hair,
//! body, outfit, pose, place, object, style, first frame). Each wired aspect is described by
//! Bonsai on its own ([`crate::describe`] with that [`RefRole`]) and kept in the node as an
//! [`Aspect`], so one photo can give a face and another the outfit. [`NodeKind::Person`],
//! `Place`, `Prop` and `Style` nodes take those aspects; their `Subject` output and
//! [`NodeKind::Lora`] nodes go into the [`NodeKind::Shot`], which holds the rest of the form
//! (length, cuts, action, camera, look, dialogue, notes) as a [`RequestSpec`] without pictures.
//!
//! [`compile`] turns a [`Graph`] (nodes and wires, independent of the canvas) into the same
//! Builder form ([`RequestSpec`]) Write sends, so Bonsai gets the request shape its system prompt
//! and the H3 guides are written for:
//! - one reference per picture, numbered Ref 1, 2 ... in the order they are first used (the first
//!   frame first, then the subjects from top to bottom on the canvas, each input in pin order);
//! - its role from what the wires take (face -> person, face + place -> person and place, only the
//!   outfit -> outfit ...; see `main_role`), its description from those aspects (`a woman ...;
//!   wearing ...; pose: ...`), an aspect another person takes saying whose it is;
//! - notes for what the role line does not say: `Put the outfit of Ref 2 on the woman: only the
//!   clothes, not the person wearing them.`, `Use the place from Ref 2.`; people without a picture
//!   go into the form's people field, a place in words into its place field;
//! - the Shot's settings and the LoRAs as they are;
//! - a [`NodeKind::Video`] wired into the Shot's Video input as the form's reference video
//!   (`<Video 1>`, [`crate::video`]): its role and shots.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gen::Mode;
use crate::lint::LintContext;
use crate::lora::Lora;
use crate::request::{RefImage, RefRole, RequestSpec, MAX_R2V_REFS};
use crate::video::RefVideo;

/// What travels along a wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pin {
    /// One aspect of a picture (face, outfit, place, first frame ...).
    Aspect(RefRole),
    /// A person, place, object or style, into the Shot.
    Subject,
    /// A LoRA, into the Shot.
    Lora,
    /// The Shot's request, into a Prompt (output) node.
    Request,
    /// A reference video, into the Shot.
    Video,
}

impl Pin {
    pub fn label(self) -> &'static str {
        match self {
            Pin::Aspect(RefRole::Face) => "Face",
            Pin::Aspect(RefRole::Hair) => "Hair",
            Pin::Aspect(RefRole::Body) => "Body",
            Pin::Aspect(RefRole::Outfit) => "Outfit",
            Pin::Aspect(RefRole::Pose) => "Pose",
            Pin::Aspect(RefRole::Place) => "Place",
            Pin::Aspect(RefRole::Prop) => "Object",
            Pin::Aspect(RefRole::Style) => "Style",
            Pin::Aspect(RefRole::FirstFrame) => "First frame",
            Pin::Aspect(other) => other.label(),
            Pin::Subject => "Subject",
            Pin::Lora => "LoRA",
            Pin::Request => "Request",
            Pin::Video => "Video",
        }
    }

    /// An input that takes several wires (the Shot's subjects and LoRAs); others take one.
    pub fn takes_many(self) -> bool {
        matches!(self, Pin::Subject | Pin::Lora)
    }
}

/// The aspects a picture can give, in pin order.
/// The aspects of a person one whole-person describe gives ([`Graph::whole_person`]).
pub const WHOLE_PERSON: [RefRole; 5] = [RefRole::Face, RefRole::Hair, RefRole::Body, RefRole::Outfit, RefRole::Pose];

pub const PICTURE_OUTPUTS: [Pin; 9] = [
    Pin::Aspect(RefRole::Face),
    Pin::Aspect(RefRole::Hair),
    Pin::Aspect(RefRole::Body),
    Pin::Aspect(RefRole::Outfit),
    Pin::Aspect(RefRole::Pose),
    Pin::Aspect(RefRole::Place),
    Pin::Aspect(RefRole::Prop),
    Pin::Aspect(RefRole::Style),
    Pin::Aspect(RefRole::FirstFrame),
];
const PERSON_INPUTS: [Pin; 5] = [
    Pin::Aspect(RefRole::Face),
    Pin::Aspect(RefRole::Hair),
    Pin::Aspect(RefRole::Body),
    Pin::Aspect(RefRole::Outfit),
    Pin::Aspect(RefRole::Pose),
];
const PLACE_INPUTS: [Pin; 1] = [Pin::Aspect(RefRole::Place)];
const PROP_INPUTS: [Pin; 1] = [Pin::Aspect(RefRole::Prop)];
const STYLE_INPUTS: [Pin; 1] = [Pin::Aspect(RefRole::Style)];
/// The Shot's inputs: subjects, the first frame, LoRAs, the reference video (last, so the wires of
/// canvases saved before it keep their pins).
pub const SHOT_INPUTS: [Pin; 4] = [Pin::Subject, Pin::Aspect(RefRole::FirstFrame), Pin::Lora, Pin::Video];
const SUBJECT_OUTPUT: [Pin; 1] = [Pin::Subject];
const VIDEO_OUTPUT: [Pin; 1] = [Pin::Video];
const LORA_OUTPUT: [Pin; 1] = [Pin::Lora];
const REQUEST: [Pin; 1] = [Pin::Request];

/// Bonsai's description of one aspect of a picture (or the user's own words).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Aspect {
    pub role: RefRole,
    pub text: String,
    /// The text Bonsai wrote; while `text` still is it, a new description may replace it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_text: Option<String>,
}

impl Aspect {
    /// `text` is Bonsai's untouched text.
    pub fn is_auto(&self) -> bool {
        let text = self.text.trim();
        !text.is_empty() && self.auto_text.as_deref().is_some_and(|auto| auto.trim() == text)
    }

    /// Bonsai may write it without asking: empty or still Bonsai's own text.
    pub fn may_auto_describe(&self) -> bool {
        self.text.trim().is_empty() || self.is_auto()
    }

    /// Put Bonsai's description in, like [`crate::describe::apply`]: only over an empty text,
    /// Bonsai's own text or `replaces` (the text when it was asked for). False: the user's text
    /// stays.
    pub fn apply(&mut self, description: &str, replaces: &str) -> bool {
        if !(self.may_auto_describe() || self.text.trim() == replaces.trim()) {
            return false;
        }
        self.text = description.to_string();
        self.auto_text = Some(description.to_string());
        true
    }
}

/// A picture and the descriptions of its wired aspects.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PictureNode {
    pub path: Option<PathBuf>,
    pub aspects: Vec<Aspect>,
}

impl PictureNode {
    pub fn aspect(&self, role: RefRole) -> Option<&Aspect> {
        self.aspects.iter().find(|a| a.role == role)
    }

    /// The aspect, added empty when missing.
    pub fn aspect_mut(&mut self, role: RefRole) -> &mut Aspect {
        let pos = match self.aspects.iter().position(|a| a.role == role) {
            Some(pos) => pos,
            None => {
                self.aspects.push(Aspect { role, ..Aspect::default() });
                self.aspects.len() - 1
            }
        };
        &mut self.aspects[pos]
    }

    /// The description of an aspect, trimmed (empty when not described).
    pub fn text(&self, role: RefRole) -> &str {
        self.aspect(role).map_or("", |a| a.text.trim())
    }

    /// The file name, or "no picture".
    pub fn file_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| "no picture".to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// A new picture: the descriptions of the old one no longer apply.
    pub fn set_path(&mut self, path: PathBuf) {
        if self.path.as_deref() != Some(path.as_path()) {
            self.path = Some(path);
            self.aspects.clear();
        }
    }
}

/// A person, place, object or style: an optional name and notes in the user's words.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubjectNode {
    /// "the woman", "red umbrella" (optional).
    pub name: String,
    /// More about it, sent as written.
    pub notes: String,
}

/// A reference video (`<Video 1>`) and its shots; `None` until a video is chosen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoNode {
    pub video: Option<RefVideo>,
}

/// The clip: everything of the Builder form except the pictures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotNode {
    pub spec: RequestSpec,
}

impl Default for ShotNode {
    fn default() -> Self {
        Self { spec: RequestSpec { mode: Mode::R2v, refs: Vec::new(), ..RequestSpec::default() } }
    }
}

/// The last result of a Prompt node (kept with the canvas).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptNode {
    /// The H3 prompt (empty before the first run).
    pub prompt: String,
    /// The request it was written from.
    pub request: String,
    /// The form of that request (opened in Write's Builder).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<RequestSpec>,
    /// What it was checked against.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lint_ctx: Option<LintContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u8>,
    pub errors: usize,
    pub warnings: usize,
    /// Its History entry, when it was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_id: Option<String>,
}

/// One node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeKind {
    Picture(PictureNode),
    Person(SubjectNode),
    Place(SubjectNode),
    Prop(SubjectNode),
    Style(SubjectNode),
    Lora(Lora),
    /// A reference video, into the Shot's Video input.
    Video(VideoNode),
    Shot(ShotNode),
    /// The output node: Run writes the prompt of the Shot wired into it and shows it here.
    Prompt(PromptNode),
}

impl NodeKind {
    pub fn title(&self) -> &'static str {
        match self {
            NodeKind::Picture(_) => "Picture",
            NodeKind::Person(_) => "Person",
            NodeKind::Place(_) => "Place",
            NodeKind::Prop(_) => "Object",
            NodeKind::Style(_) => "Style",
            NodeKind::Lora(_) => "LoRA",
            NodeKind::Video(_) => "Video",
            NodeKind::Shot(_) => "Shot",
            NodeKind::Prompt(_) => "Prompt",
        }
    }

    pub fn inputs(&self) -> &'static [Pin] {
        match self {
            NodeKind::Picture(_) | NodeKind::Lora(_) | NodeKind::Video(_) => &[],
            NodeKind::Person(_) => &PERSON_INPUTS,
            NodeKind::Place(_) => &PLACE_INPUTS,
            NodeKind::Prop(_) => &PROP_INPUTS,
            NodeKind::Style(_) => &STYLE_INPUTS,
            NodeKind::Shot(_) => &SHOT_INPUTS,
            NodeKind::Prompt(_) => &REQUEST,
        }
    }

    pub fn outputs(&self) -> &'static [Pin] {
        match self {
            NodeKind::Picture(_) => &PICTURE_OUTPUTS,
            NodeKind::Person(_) | NodeKind::Place(_) | NodeKind::Prop(_) | NodeKind::Style(_) => &SUBJECT_OUTPUT,
            NodeKind::Lora(_) => &LORA_OUTPUT,
            NodeKind::Video(_) => &VIDEO_OUTPUT,
            NodeKind::Shot(_) => &REQUEST,
            NodeKind::Prompt(_) => &[],
        }
    }

    /// Person / place / object / style.
    pub fn subject(&self) -> Option<&SubjectNode> {
        match self {
            NodeKind::Person(s) | NodeKind::Place(s) | NodeKind::Prop(s) | NodeKind::Style(s) => Some(s),
            _ => None,
        }
    }
}

/// An output may feed an input of the same kind.
pub fn can_connect(from: Pin, to: Pin) -> bool {
    from == to
}

/// A node on the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    pub id: usize,
    /// Position on the canvas (orders the subjects from top to bottom).
    pub pos: (f32, f32),
    pub kind: NodeKind,
}

/// A wire from output `from.1` of node `from.0` to input `to.1` of node `to.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

/// The nodes and wires of the canvas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub wires: Vec<Wire>,
}

impl Graph {
    pub fn node(&self, id: usize) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The person who takes their looks and two or more of face, hair, body, outfit and pose from
    /// `picture` ([`WHOLE_PERSON`]): Bonsai describes that person once (`RefRole::Person`, the
    /// aspect of that role) instead of each aspect, and the request uses the one text for all of
    /// them. The face comes from this picture, or the person has no face and the hair or build
    /// does (an outfit or pose alone is not the person in the picture). Returns the Person node
    /// and the roles covered; with two such people, the one taking more.
    pub fn whole_person(&self, picture: usize) -> Option<(usize, Vec<RefRole>)> {
        let mut best: Option<(usize, Vec<RefRole>)> = None;
        for person in self.nodes.iter().filter(|n| matches!(n.kind, NodeKind::Person(_))) {
            let mut roles = Vec::new();
            let mut face_elsewhere = false;
            for (input, pin) in person.kind.inputs().iter().enumerate() {
                let Pin::Aspect(role) = *pin else { continue };
                if !WHOLE_PERSON.contains(&role) {
                    continue;
                }
                for (src, _) in self.sources(person.id, input) {
                    if src.id == picture {
                        roles.push(role);
                    } else if role == RefRole::Face {
                        face_elsewhere = true;
                    }
                }
            }
            let has = |r: RefRole| roles.contains(&r);
            let looks = has(RefRole::Face) || (!face_elsewhere && (has(RefRole::Hair) || has(RefRole::Body)));
            if roles.len() >= 2 && looks && best.as_ref().is_none_or(|(_, b)| roles.len() > b.len()) {
                best = Some((person.id, roles));
            }
        }
        best
    }

    /// What Run has Bonsai describe: each used aspect without text, except that a whole person
    /// ([`Graph::whole_person`]) is one describe of the picture, not one per aspect.
    pub fn describe_jobs(&self, compiled: &Compiled) -> Vec<(usize, RefRole)> {
        let mut jobs = Vec::new();
        for (picture, role) in self.used_aspects(compiled) {
            let Some(NodeKind::Picture(p)) = self.node(picture).map(|n| &n.kind) else { continue };
            if !p.text(role).is_empty() {
                continue;
            }
            let mut wanted = vec![(picture, role)];
            if let Some((person, _)) = self.whole_person(picture).filter(|(_, roles)| roles.contains(&role)) {
                // Also given to someone else (another person's outfit): that one is its own describe.
                let elsewhere = self.wires.iter().any(|w| {
                    w.from.0 == picture
                        && w.to.0 != person
                        && self.node(picture).and_then(|n| n.kind.outputs().get(w.from.1)) == Some(&Pin::Aspect(role))
                });
                wanted.clear();
                if p.text(RefRole::Person).is_empty() {
                    wanted.push((picture, RefRole::Person));
                }
                if elsewhere {
                    wanted.push((picture, role));
                }
            }
            for job in wanted {
                if !jobs.contains(&job) {
                    jobs.push(job);
                }
            }
        }
        jobs
    }

    /// The nodes wired into input `input` of `node`, top to bottom, with the pin they come from.
    fn sources(&self, node: usize, input: usize) -> Vec<(&GraphNode, Pin)> {
        let mut out: Vec<(&GraphNode, Pin)> = self
            .wires
            .iter()
            .filter(|w| w.to == (node, input))
            .filter_map(|w| {
                let src = self.node(w.from.0)?;
                Some((src, *src.kind.outputs().get(w.from.1)?))
            })
            .collect();
        out.sort_by(|a, b| {
            a.0.pos.1.total_cmp(&b.0.pos.1).then(a.0.pos.0.total_cmp(&b.0.pos.0)).then(a.0.id.cmp(&b.0.id))
        });
        out
    }

    /// The picture aspects the compiled request uses (a picture with a Ref number, wired into a
    /// node that reaches the Shot): (picture node id, role), each once.
    pub fn used_aspects(&self, compiled: &Compiled) -> Vec<(usize, RefRole)> {
        let Some(shot) = compiled.shot else { return Vec::new() };
        let mut users: Vec<usize> = self.wires.iter().filter(|w| w.to.0 == shot).map(|w| w.from.0).collect();
        users.push(shot);
        self.wired_aspects()
            .into_iter()
            .filter(|(picture, role)| {
                compiled.refs.contains_key(picture)
                    && self.wires.iter().any(|w| {
                        w.from.0 == *picture
                            && users.contains(&w.to.0)
                            && self.node(*picture).and_then(|n| n.kind.outputs().get(w.from.1))
                                == Some(&Pin::Aspect(*role))
                    })
            })
            .collect()
    }

    /// The picture aspects that are wired into something: (picture node id, role), each once.
    pub fn wired_aspects(&self) -> Vec<(usize, RefRole)> {
        let mut out = Vec::new();
        for w in &self.wires {
            let Some(src) = self.node(w.from.0).filter(|n| matches!(n.kind, NodeKind::Picture(_))) else { continue };
            if let Some(Pin::Aspect(role)) = src.kind.outputs().get(w.from.1) {
                if !out.contains(&(src.id, *role)) {
                    out.push((src.id, *role));
                }
            }
        }
        out
    }
}

/// The request a graph makes: the Builder form ([`RequestSpec`]) Write sends, so Bonsai gets the
/// request shape its system prompt and the guides are written for (`Ref 1: ... (person).`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Compiled {
    /// The form: one reference per picture in Ref order (role and description of what the graph
    /// takes from it) and the Shot's settings.
    pub spec: RequestSpec,
    /// `spec.build_text()` (empty when nothing runs).
    pub text: String,
    pub lint_ctx: LintContext,
    /// The picture files in Ref order.
    pub pictures: Vec<PathBuf>,
    /// Ref number of each used picture node (node id -> 1-based number).
    pub refs: BTreeMap<usize, usize>,
    /// What stops writing: no output, nothing in the Shot, a picture node without a file, too many
    /// pictures.
    pub problems: Vec<String>,
    /// Worth knowing: an aspect not described yet, nodes not connected to the Shot ...
    pub warnings: Vec<String>,
    /// A short title for History.
    pub title: String,
    /// The Prompt node that runs, and the Shot wired into it.
    pub output: Option<usize>,
    pub shot: Option<usize>,
}

/// Turn the graph into a request (see the module docs).
pub fn compile(graph: &Graph) -> Compiled {
    let mut out = Compiled {
        spec: ShotNode::default().spec,
        lint_ctx: LintContext { mode: Mode::R2v, ..LintContext::default() },
        ..Compiled::default()
    };
    let mut outputs: Vec<&GraphNode> = graph.nodes.iter().filter(|n| matches!(n.kind, NodeKind::Prompt(_))).collect();
    outputs.sort_by_key(|n| n.id);
    if outputs.is_empty() {
        out.problems.push("Nothing to run: add a Prompt node (the output) and wire a Shot into it".to_string());
        return out;
    }
    let wired = outputs.iter().find_map(|o| graph.sources(o.id, 0).into_iter().next().map(|(shot, _)| (*o, shot)));
    let Some((output, shot)) = wired else {
        out.problems.push("Wire a Shot's Request into the Prompt node".to_string());
        return out;
    };
    out.output = Some(output.id);
    out.shot = Some(shot.id);
    let with_shot = outputs.iter().filter(|o| !graph.sources(o.id, 0).is_empty()).count();
    if with_shot > 1 {
        out.warnings.push("Only the first Prompt node with a Shot runs: remove the others".to_string());
    } else if outputs.len() > with_shot {
        out.warnings.push("A Prompt node has no Shot wired in: it stays empty".to_string());
    }
    let NodeKind::Shot(shot_node) = &shot.kind else { unreachable!("a Shot's Request feeds the Prompt node") };

    let mut b = Builder { graph, pictures: Vec::new(), owners: Vec::new(), undescribed: Vec::new(), out: &mut out };
    let first_frame = graph.sources(shot.id, 1).into_iter().next().map(|(n, _)| n);
    if let Some(picture) = first_frame {
        b.take(picture, RefRole::FirstFrame, None);
    }
    let subjects = graph.sources(shot.id, 0);
    let mut counts = BTreeMap::new();
    let mut fields = Fields::default();
    for (node, _) in &subjects {
        let count = counts.entry(node.kind.title()).or_insert(0);
        *count += 1;
        b.subject(node, *count, &mut fields);
    }
    let has_video = !graph.sources(shot.id, 3).is_empty();
    if subjects.is_empty() && first_frame.is_none() && !has_video {
        b.out.problems.push("Wire a Person (or a Place, Object, Style) into the Shot's Subject input".to_string());
    }
    let people = counts.get("Person").copied().unwrap_or(0);
    let (refs, hints) = b.references(people > 1);
    if !b.undescribed.is_empty() {
        let n: usize = b.undescribed.iter().map(|(_, a)| a.len()).sum();
        let list: Vec<String> = b.undescribed.iter().map(|(f, a)| format!("{f} ({})", a.join(", "))).collect();
        let what = if n == 1 { "1 picture part is" } else { "picture parts are" };
        let count = if n == 1 { String::new() } else { format!("{n} ") };
        b.out.warnings.push(format!("{count}{what} not described yet - Run describes them: {}", list.join("; ")));
    }
    b.unconnected(shot.id);
    let pictures: Vec<&GraphNode> = b.pictures.iter().map(|p| p.node).collect();

    let mut spec = shot_node.spec.clone();
    spec.mode = Mode::R2v;
    spec.refs = refs;
    spec.first_frame_pinned = first_frame.is_some();
    for (node, _) in graph.sources(shot.id, 2) {
        let NodeKind::Lora(l) = &node.kind else { continue };
        let usable = l.clean_triggers().iter().any(|t| crate::lora_words::usable(t));
        if l.name.trim().is_empty() && l.clean_triggers().is_empty() {
            out.warnings.push("A LoRA node has no LoRA yet: choose one in its Properties".to_string());
            continue;
        }
        if !l.needs_no_triggers && l.clean_triggers().is_empty() {
            out.warnings.push(format!(
                "The LoRA \"{}\" has no trigger words: paste its description in the LoRAs card (Edit) or mark that it \
                 needs none",
                l.label()
            ));
            continue;
        }
        if !l.needs_no_triggers && !usable {
            out.warnings.push(format!(
                "The LoRA \"{}\" has only triggers that can not go in word for word (a template or a/b choices): \
                 Edit it and split them into phrases",
                l.label()
            ));
        }
        if !spec.loras.iter().any(|s| s.is_named(&l.name) && !l.name.trim().is_empty()) {
            spec.loras.push(l.clone());
        }
    }
    match graph.sources(shot.id, 3).into_iter().next().map(|(n, _)| n) {
        Some(GraphNode { kind: NodeKind::Video(VideoNode { video: Some(v) }), .. }) => {
            if v.path.is_none() && v.shots.is_empty() {
                out.problems.push("The Video node has no video: choose one".to_string());
            }
            spec.video = Some(v.clone());
        }
        Some(_) => out.problems.push("The Video node has no video: choose one".to_string()),
        None => spec.video = None,
    }
    let motion_video =
        spec.video.as_ref().is_some_and(|v| v.role == crate::video::VideoRole::Motion && v.path.is_some());
    let has_place = spec.refs.iter().any(|r| matches!(r.role, RefRole::Place | RefRole::PersonAndPlace))
        || !spec.place.trim().is_empty()
        || !fields.place.is_empty();
    if motion_video && !has_place {
        out.warnings.push(
            "No place: with a motion video H3 takes the video's place - wire the person picture's Place output into a \
             Place node (or write the place in the Shot)"
                .to_string(),
        );
    }
    spec.extra_people = join_nonempty(&[fields.people.join("; ").as_str(), spec.extra_people.as_str()], "; ");
    if spec.place.trim().is_empty() {
        spec.place = fields.place.join("; ");
    } else {
        fields.notes.extend(fields.place.iter().map(|p| format!("Place: {p}.")));
    }
    let notes: Vec<String> = hints.into_iter().chain(fields.notes).collect();
    spec.notes = join_nonempty(&[notes.join("\n").as_str(), spec.notes.as_str()], "\n");
    let video_action = spec.video.as_ref().is_some_and(|v| v.role.gives_action() && !v.shots.is_empty());
    if spec.action.trim().is_empty() && !video_action {
        out.warnings.push("The Shot has no action: say what happens".to_string());
    }
    // The form's own warnings, except the missing descriptions (Run asks Bonsai for them) and the
    // ones said above.
    out.warnings.extend(spec.warnings().into_iter().filter(|w| {
        !w.contains("has no description")
            && !w.starts_with("The action is empty")
            && !w.starts_with("Video 1: describe the person")
    }));

    if pictures.len() > MAX_R2V_REFS {
        out.problems.push(format!(
            "r2v takes at most {MAX_R2V_REFS} pictures (Ref 1 to Ref {MAX_R2V_REFS}): {} are wired",
            pictures.len()
        ));
    }
    for (i, picture) in pictures.iter().enumerate() {
        out.refs.insert(picture.id, i + 1);
        if let NodeKind::Picture(p) = &picture.kind {
            match &p.path {
                Some(path) => out.pictures.push(path.clone()),
                None => out.problems.push(format!("The picture node of Ref {} has no picture: pick one", i + 1)),
            }
        }
    }
    out.text = spec.build_text();
    out.lint_ctx = spec.lint_context();
    out.title = spec.title();
    out.spec = spec;
    out
}

/// Words for the form's text fields, from subjects without pictures and the subjects' notes.
#[derive(Default)]
struct Fields {
    /// People without a picture (`RequestSpec::extra_people`).
    people: Vec<String>,
    /// The place in words (`RequestSpec::place`).
    place: Vec<String>,
    /// Lines for `RequestSpec::notes`.
    notes: Vec<String>,
}

fn join_nonempty(parts: &[&str], sep: &str) -> String {
    parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(sep)
}

/// A picture of the request and what the graph takes from it.
struct PictureUse<'g> {
    node: &'g GraphNode,
    /// (aspect, the subject node that takes it).
    uses: Vec<(RefRole, Option<usize>)>,
}

/// A person, place, object or style that takes aspects.
struct Owner {
    id: usize,
    /// How the request names it: its name ("the woman"), else "Person 1".
    words: String,
    /// A Person node (only people are named in another person's picture).
    person: bool,
}

/// State of one [`compile`] run.
struct Builder<'g, 'o> {
    graph: &'g Graph,
    /// Pictures in Ref order.
    pictures: Vec<PictureUse<'g>>,
    owners: Vec<Owner>,
    /// Pictures with aspects not described yet: (file, aspects) - one warning for all of them.
    undescribed: Vec<(String, Vec<String>)>,
    out: &'o mut Compiled,
}

impl<'g> Builder<'g, '_> {
    /// `owner` takes `role` from `picture` (the picture gets its Ref number on first use).
    fn take(&mut self, picture: &'g GraphNode, role: RefRole, owner: Option<usize>) {
        match self.pictures.iter_mut().find(|p| p.node.id == picture.id) {
            Some(p) => p.uses.push((role, owner)),
            None => self.pictures.push(PictureUse { node: picture, uses: vec![(role, owner)] }),
        }
    }

    /// The aspects a person, place, object or style takes, and its notes (`count`: its number
    /// among its kind).
    fn subject(&mut self, node: &'g GraphNode, count: usize, fields: &mut Fields) {
        let Some(subject) = node.kind.subject() else { return };
        let name = subject.name.trim();
        let label = match &node.kind {
            NodeKind::Person(_) => format!("Person {count}"),
            NodeKind::Place(_) => "Place".to_string(),
            NodeKind::Prop(_) => format!("Object {count}"),
            _ => "Style".to_string(),
        };
        let words = if name.is_empty() { label.clone() } else { name.to_string() };
        self.owners.push(Owner { id: node.id, words, person: matches!(node.kind, NodeKind::Person(_)) });
        let mut taken = Vec::new();
        for (input, pin) in node.kind.inputs().iter().enumerate() {
            let Pin::Aspect(role) = *pin else { continue };
            if let Some((picture, _)) = self.graph.sources(node.id, input).into_iter().next() {
                self.take(picture, role, Some(node.id));
                taken.push(role);
            }
        }
        let notes = subject.notes.trim().trim_end_matches('.');
        let head = if name.is_empty() { label.clone() } else { format!("{label} ({name})") };
        match (&node.kind, taken.is_empty(), notes.is_empty()) {
            (_, true, true) => {
                let named = if name.is_empty() { String::new() } else { format!(" ({name})") };
                self.out
                    .problems
                    .push(format!("{label}{named} is empty: wire a picture into it or describe it in its notes"));
            }
            (NodeKind::Person(_), true, false) => {
                fields.people.push(if name.is_empty() { notes.to_string() } else { format!("{name}: {notes}") });
            }
            (NodeKind::Place(_), true, false) => fields.place.push(notes.to_string()),
            (_, _, false) => fields.notes.push(format!("{head}: {notes}.")),
            (_, false, true) => {}
        }
        if matches!(node.kind, NodeKind::Person(_)) && !taken.is_empty() && !taken.contains(&RefRole::Face) {
            self.out.warnings.push(format!("{label} has no face wired in: H3 makes one up"));
        }
    }

    /// The form's references, one per picture, and the notes that say who takes an aspect from
    /// another person's picture (`many_people`: also when the reference's role says it).
    fn references(&mut self, many_people: bool) -> (Vec<RefImage>, Vec<String>) {
        let pictures = std::mem::take(&mut self.pictures);
        // The picture that gives an owner its identity (face, else hair, else build).
        let identity_of = |owner: usize| {
            [RefRole::Face, RefRole::Hair, RefRole::Body]
                .into_iter()
                .find_map(|role| pictures.iter().position(|p| p.uses.contains(&(role, Some(owner)))))
        };
        let mut refs = Vec::new();
        let mut hints = Vec::new();
        for (i, picture) in pictures.iter().enumerate() {
            let n = i + 1;
            let roles: Vec<RefRole> = PICTURE_OUTPUTS
                .iter()
                .filter_map(|pin| match pin {
                    Pin::Aspect(role) if picture.uses.iter().any(|(r, _)| r == role) => Some(*role),
                    _ => None,
                })
                .collect();
            // A person with no face anywhere is the picture that gives their hair or build: without the
            // person role, "Ref 2: (hair). Use only the hairstyle" put her hair on another person.
            let faceless = picture.uses.iter().any(|(r, owner)| {
                matches!(r, RefRole::Hair | RefRole::Body)
                    && owner.is_some_and(|o| {
                        self.owner(Some(o)).is_some_and(|w| w.person)
                            && identity_of(o) == Some(i)
                            && !pictures.iter().any(|p| p.uses.contains(&(RefRole::Face, Some(o))))
                    })
            });
            let role = match main_role(&roles) {
                RefRole::Hair | RefRole::Body if faceless && roles.contains(&RefRole::Place) => RefRole::PersonAndPlace,
                RefRole::Hair | RefRole::Body if faceless => RefRole::Person,
                other => other,
            };
            let looks = matches!(role, RefRole::Person | RefRole::PersonAndPlace | RefRole::FirstFrame);
            // The person this picture identifies (face, hair or build taken from it).
            let identity = picture
                .uses
                .iter()
                .find(|(r, _)| matches!(r, RefRole::Face | RefRole::Hair | RefRole::Body))
                .and_then(|(_, owner)| *owner);
            // One whole-person description stands for the aspects it covers that have no text of
            // their own (not described yet: one "whole person" is missing, not each aspect).
            let whole = match (&picture.node.kind, self.graph.whole_person(picture.node.id)) {
                (NodeKind::Picture(p), Some((person, covered))) => {
                    let covered: Vec<RefRole> = covered.into_iter().filter(|r| p.text(*r).is_empty()).collect();
                    Some((person, covered, p.text(RefRole::Person).trim_end_matches(['.', ' ']).to_string()))
                }
                _ => None,
            };
            let mut whole_said = false;
            let mut parts = Vec::new();
            for r in &roles {
                let owner = picture.uses.iter().find(|(x, _)| x == r).and_then(|(_, owner)| *owner);
                if let Some((person, covered, text)) = &whole {
                    if covered.contains(r) && owner == Some(*person) {
                        if !whole_said {
                            whole_said = true;
                            if text.is_empty() {
                                self.not_described(picture.node, "the whole person".to_string());
                            } else {
                                parts.push(text.clone());
                            }
                        }
                        continue;
                    }
                }
                let Some(text) = self.described(picture.node, *r) else { continue };
                // An aspect another person takes says whose it is.
                let other = match self.owner(owner) {
                    Some(o) if o.person && identity.is_some() && owner != identity => Some(o.words.clone()),
                    _ => None,
                };
                let what = match r {
                    RefRole::Outfit => "outfit",
                    RefRole::Pose => "pose",
                    RefRole::Hair => "hair",
                    RefRole::Body => "build",
                    RefRole::Place => "place",
                    RefRole::Prop => "object",
                    RefRole::Style => "look",
                    _ => "face",
                };
                parts.push(match (r, other) {
                    (_, Some(who)) => format!("{what} for {who}: {text}"),
                    _ if *r == role => text,
                    (RefRole::Face | RefRole::Hair | RefRole::Body, _) if looks => text,
                    (RefRole::Outfit, _) => format!("wearing {text}"),
                    _ => format!("{what}: {text}"),
                });
            }
            let mut description = parts.join("; ");
            let named = self.owner(identity).filter(|o| many_people || !o.words.starts_with("Person "));
            if let Some(owner) = named.filter(|_| matches!(role, RefRole::Person | RefRole::PersonAndPlace)) {
                description = join_nonempty(&[owner.words.as_str(), description.as_str()], ", ");
            }
            // What else the picture gives, said as Write says it for that role.
            for r in roles.iter().filter(|r| **r != role) {
                match r {
                    RefRole::Place if role != RefRole::PersonAndPlace => {
                        hints.push(format!("Use the place from Ref {n}."));
                    }
                    RefRole::Prop => hints.push(format!("Use the object from Ref {n}.")),
                    RefRole::Style => hints.push(format!("Only copy the look of Ref {n}.")),
                    _ => {}
                }
            }
            for (r, owner) in &picture.uses {
                let Some(owner) = self.owner(*owner) else { continue };
                if !matches!(r, RefRole::Outfit | RefRole::Pose | RefRole::Hair | RefRole::Body)
                    || identity_of(owner.id) == Some(i)
                    || (*r == role && !many_people)
                {
                    continue;
                }
                let who = &owner.words;
                hints.push(match r {
                    RefRole::Outfit => {
                        format!("Put the outfit of Ref {n} on {who}: only the clothes, not the person wearing them.")
                    }
                    RefRole::Pose => {
                        format!("{} takes the pose of Ref {n}: only the pose, not the person in it.", capitalize(who))
                    }
                    RefRole::Hair => format!("{} gets the hairstyle of Ref {n}.", capitalize(who)),
                    _ => format!("{} gets the build of Ref {n}.", capitalize(who)),
                });
            }
            let path = match &picture.node.kind {
                NodeKind::Picture(p) => p.path.clone(),
                _ => None,
            };
            refs.push(RefImage { role, description, image_path: path, ..RefImage::default() });
        }
        self.pictures = pictures;
        (refs, hints)
    }

    fn owner(&self, id: Option<usize>) -> Option<&Owner> {
        id.and_then(|id| self.owners.iter().find(|o| o.id == id))
    }

    /// The description of an aspect, or `None` (with a warning) when it is not described yet.
    fn described(&mut self, picture: &GraphNode, role: RefRole) -> Option<String> {
        let NodeKind::Picture(p) = &picture.kind else { return None };
        let text = p.text(role).trim_end_matches(['.', ' ']);
        if text.is_empty() {
            self.not_described(picture, Pin::Aspect(role).label().to_ascii_lowercase());
            return None;
        }
        Some(text.to_string())
    }

    /// Note that `aspect` of a chosen picture is not described yet (one warning for all).
    fn not_described(&mut self, picture: &GraphNode, aspect: String) {
        let NodeKind::Picture(p) = &picture.kind else { return };
        if p.path.is_none() {
            return;
        }
        let file = p.file_name();
        match self.undescribed.iter_mut().find(|(f, _)| *f == file) {
            Some((_, aspects)) => aspects.push(aspect),
            None => self.undescribed.push((file, vec![aspect])),
        }
    }

    /// Warnings for pictures and subjects that do not reach the Shot.
    fn unconnected(&mut self, shot: usize) {
        let reaches_shot = |id: usize| self.graph.wires.iter().any(|w| w.from.0 == id && w.to.0 == shot);
        for node in &self.graph.nodes {
            match &node.kind {
                NodeKind::Person(s) | NodeKind::Place(s) | NodeKind::Prop(s) | NodeKind::Style(s)
                    if !reaches_shot(node.id) =>
                {
                    let name = if s.name.trim().is_empty() { String::new() } else { format!(" ({})", s.name.trim()) };
                    self.out
                        .warnings
                        .push(format!("{}{name} is not connected to the Shot: it is left out", node.kind.title()));
                }
                NodeKind::Lora(l) if !reaches_shot(node.id) => {
                    self.out.warnings.push(format!("The LoRA \"{}\" is not connected to the Shot", l.label()));
                }
                NodeKind::Shot(_) if node.id != shot => {
                    self.out.warnings.push("A Shot not wired into the Prompt node is left out".to_string());
                }
                NodeKind::Picture(p) if !self.graph.wires.iter().any(|w| w.from.0 == node.id) => {
                    let text = match p.path {
                        Some(_) => format!("The picture {} is not wired into anything", p.file_name()),
                        None => "A Picture node without a picture is not wired into anything".to_string(),
                    };
                    self.out.warnings.push(text);
                }
                NodeKind::Video(_) if !reaches_shot(node.id) => {
                    self.out.warnings.push("The Video node is not connected to the Shot: it is left out".to_string());
                }
                _ => {}
            }
        }
    }
}

/// The Builder role of a picture from the aspects the graph takes from it: the first frame, a
/// person (with the place: person + place), else the one thing it gives.
fn main_role(roles: &[RefRole]) -> RefRole {
    let has = |r: RefRole| roles.contains(&r);
    if has(RefRole::FirstFrame) {
        RefRole::FirstFrame
    } else if has(RefRole::Face) && has(RefRole::Place) {
        RefRole::PersonAndPlace
    } else if has(RefRole::Face) {
        RefRole::Person
    } else {
        [RefRole::Hair, RefRole::Body, RefRole::Outfit, RefRole::Pose, RefRole::Place, RefRole::Prop]
            .into_iter()
            .find(|r| has(*r))
            .unwrap_or(RefRole::Style)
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

    fn picture(id: usize, y: f32, file: &str, texts: &[(RefRole, &str)]) -> GraphNode {
        let aspects =
            texts.iter().map(|(role, text)| Aspect { role: *role, text: text.to_string(), auto_text: None }).collect();
        GraphNode { id, pos: (0.0, y), kind: NodeKind::Picture(PictureNode { path: Some(file.into()), aspects }) }
    }
    fn node(id: usize, y: f32, kind: NodeKind) -> GraphNode {
        GraphNode { id, pos: (300.0, y), kind }
    }
    fn shot(action: &str) -> NodeKind {
        let mut s = ShotNode::default();
        s.spec.action = action.to_string();
        s.spec.duration_s = 6;
        NodeKind::Shot(s)
    }
    /// [`compile`] with a Prompt node wired to the first Shot.
    fn run(graph: &Graph) -> Compiled {
        let mut g = graph.clone();
        let shot = g.nodes.iter().filter(|n| matches!(n.kind, NodeKind::Shot(_))).map(|n| n.id).min();
        if let Some(shot) = shot {
            g.nodes.push(GraphNode { id: 999, pos: (900.0, 0.0), kind: NodeKind::Prompt(PromptNode::default()) });
            g.wires.push(Wire { from: (shot, 0), to: (999, 0) });
        }
        compile(&g)
    }
    fn out_of(role: RefRole) -> usize {
        PICTURE_OUTPUTS.iter().position(|p| *p == Pin::Aspect(role)).unwrap()
    }
    fn into_person(role: RefRole) -> usize {
        PERSON_INPUTS.iter().position(|p| *p == Pin::Aspect(role)).unwrap()
    }
    fn wire(from: usize, out: usize, to: usize, input: usize) -> Wire {
        Wire { from: (from, out), to: (to, input) }
    }

    #[test]
    fn a_video_node_is_the_forms_reference_video() {
        let mut video = RefVideo { path: Some("dance.mp4".into()), length_s: Some(11.75), ..RefVideo::default() };
        video.set_starts(&[0.0, 3.04]);
        video.shots[0].description = "a medium shot; the woman sways".into();
        let face = &[(RefRole::Face, "a young woman with dark eyes.")];
        let mut graph = Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", face),
                node(2, 0.0, NodeKind::Person(SubjectNode::default())),
                node(3, 300.0, NodeKind::Video(VideoNode { video: Some(video) })),
                node(4, 0.0, shot("")),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 2, into_person(RefRole::Face)),
                wire(2, 0, 4, 0),
                wire(3, 0, 4, 3),
            ],
        };
        let c = run(&graph);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert!(c.text.contains("Video 1: motion reference"), "{}", c.text);
        assert!(c.text.contains("Shot 2 (cut at 00:03.040)."), "{}", c.text);
        assert_eq!(c.lint_ctx.video.as_ref().map(|v| v.shot_starts.len()), Some(2));
        assert!(!c.warnings.iter().any(|w| w.contains("no action")), "the shots carry the action: {:?}", c.warnings);
        // Without a picture the video alone is enough to run.
        graph.wires.retain(|w| w.from.0 != 2);
        assert!(run(&graph).problems.is_empty());
        // A Video node without a video stops the run; one not wired in is left out.
        graph.nodes[2].kind = NodeKind::Video(VideoNode::default());
        assert!(run(&graph).problems.iter().any(|p| p.contains("no video")));
        graph.wires.retain(|w| w.from.0 != 3);
        graph.wires.push(wire(2, 0, 4, 0));
        let left_out = run(&graph);
        assert!(left_out.spec.video.is_none());
        assert!(left_out.warnings.iter().any(|w| w.contains("Video node is not connected")));
        assert!(can_connect(Pin::Video, SHOT_INPUTS[3]) && !can_connect(Pin::Video, Pin::Subject));
    }

    #[test]
    fn face_and_outfit_from_two_pictures() {
        let person = SubjectNode { name: "the woman".into(), notes: "she wears red lipstick".into() };
        let graph = Graph {
            nodes: vec![
                picture(
                    1,
                    0.0,
                    "a.jpg",
                    &[(RefRole::Face, "a young woman with dark eyes."), (RefRole::Hair, "a high black bun")],
                ),
                picture(
                    2,
                    200.0,
                    "b.jpg",
                    &[(RefRole::Outfit, "a grey ribbed cardigan"), (RefRole::Place, "a cork-walled hall")],
                ),
                node(3, 0.0, NodeKind::Person(person)),
                node(4, 200.0, NodeKind::Place(SubjectNode::default())),
                node(5, 0.0, shot("she kneels and smiles")),
            ],
            wires: vec![
                wire(2, out_of(RefRole::Outfit), 3, into_person(RefRole::Outfit)),
                wire(1, out_of(RefRole::Face), 3, into_person(RefRole::Face)),
                wire(1, out_of(RefRole::Hair), 3, into_person(RefRole::Hair)),
                wire(2, out_of(RefRole::Place), 4, 0),
                wire(4, 0, 5, 0),
                wire(3, 0, 5, 0),
            ],
        };
        let c = run(&graph);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        let lines: Vec<&str> = c.text.lines().collect();
        // The Builder's request: one Ref line per picture, then the shot, then the notes.
        assert_eq!(lines[0], "Ref 1: the woman, a young woman with dark eyes; a high black bun (person).");
        assert_eq!(
            lines[1],
            "Ref 2: a grey ribbed cardigan; place: a cork-walled hall (outfit). Use the outfit from Ref 2."
        );
        assert!(lines[2].starts_with("6 s (real length 6.58 s), one take: she kneels and smiles."), "{}", lines[2]);
        assert_eq!(lines[3], "Length: detailed_description about 450 words.");
        assert_eq!(&lines[4..], ["Use the place from Ref 2.", "Person 1 (the woman): she wears red lipstick."]);
        let roles: Vec<RefRole> = c.spec.refs.iter().map(|r| r.role).collect();
        assert_eq!(roles, vec![RefRole::Person, RefRole::Outfit]);
        assert_eq!(c.text, c.spec.build_text(), "the same text Write sends for this form");

        // One picture for the person and the place: person and place, the place not named "for".
        let mut one = graph.clone();
        one.wires.retain(|w| w.from.0 != 2);
        one.wires.push(wire(1, out_of(RefRole::Place), 4, 0));
        if let NodeKind::Picture(p) = &mut one.nodes[0].kind {
            p.aspect_mut(RefRole::Place).text = "a cork-walled hall".into();
        }
        let together = run(&one);
        let first = "Ref 1: the woman, a young woman with dark eyes; a high black bun; place: a cork-walled hall \
                     (person and place). Use the place from Ref 1.";
        assert_eq!(together.text.lines().next(), Some(first));
        assert_eq!(c.pictures, vec![PathBuf::from("a.jpg"), PathBuf::from("b.jpg")]);
        assert_eq!(c.refs, BTreeMap::from([(1, 1), (2, 2)]));
        assert_eq!(
            (c.lint_ctx.mode, c.lint_ctx.ref_count, c.lint_ctx.first_frame_pinned),
            (Mode::R2v, Some(2), Some(false))
        );
        assert_eq!(c.lint_ctx.duration_s, Some(6.0));
        assert_eq!(c.title, "She kneels and smiles");
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    }

    #[test]
    fn the_first_frame_is_ref_1_and_pins_it() {
        let graph = Graph {
            nodes: vec![
                picture(1, 0.0, "face.jpg", &[(RefRole::Face, "a man with a beard")]),
                picture(2, 300.0, "frame.jpg", &[]),
                node(3, 0.0, NodeKind::Person(SubjectNode::default())),
                node(4, 0.0, shot("he waves")),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 3, into_person(RefRole::Face)),
                wire(3, 0, 4, 0),
                wire(2, out_of(RefRole::FirstFrame), 4, 1),
            ],
        };
        let c = run(&graph);
        assert!(c.text.starts_with("Ref 1 is the first frame.\nRef 2: a man with a beard (person)."), "{}", c.text);
        assert_eq!(c.spec.refs[0].role, RefRole::FirstFrame);
        assert!(c.spec.first_frame_pinned);
        assert_eq!(c.lint_ctx.first_frame_pinned, Some(true));
        assert_eq!(c.pictures, vec![PathBuf::from("frame.jpg"), PathBuf::from("face.jpg")]);
        assert!(
            c.warnings.iter().any(|w| w.contains("not described yet") && w.contains("frame.jpg (first frame)")),
            "{:?}",
            c.warnings
        );
    }

    #[test]
    fn subjects_go_top_to_bottom_and_pose_hints() {
        let graph = Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", &[(RefRole::Face, "face a")]),
                picture(2, 100.0, "b.jpg", &[(RefRole::Face, "face b"), (RefRole::Pose, "kneeling")]),
                node(3, 500.0, NodeKind::Person(SubjectNode { name: "lower".into(), notes: String::new() })),
                node(4, 50.0, NodeKind::Person(SubjectNode { name: "upper".into(), notes: String::new() })),
                node(5, 0.0, shot("they talk")),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 3, into_person(RefRole::Face)),
                wire(2, out_of(RefRole::Face), 4, into_person(RefRole::Face)),
                wire(2, out_of(RefRole::Pose), 3, into_person(RefRole::Pose)),
                wire(3, 0, 5, 0),
                wire(4, 0, 5, 0),
            ],
        };
        let c = run(&graph);
        let lines: Vec<&str> = c.text.lines().collect();
        assert_eq!(lines[0], "Ref 1: upper, face b; pose for lower: kneeling (person).");
        assert_eq!(lines[1], "Ref 2: lower, face a (person).");
        assert!(c.text.contains("\nLower takes the pose of Ref 1: only the pose, not the person in it."), "{}", c.text);
    }

    #[test]
    fn a_run_describes_only_the_aspects_it_uses() {
        let graph = Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", &[]),
                picture(2, 100.0, "b.jpg", &[]),
                node(3, 0.0, NodeKind::Person(SubjectNode::default())),
                node(4, 100.0, NodeKind::Place(SubjectNode::default())),
                node(5, 0.0, shot("x")),
                node(6, 0.0, NodeKind::Prompt(PromptNode::default())),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 3, into_person(RefRole::Face)),
                wire(1, out_of(RefRole::Pose), 3, into_person(RefRole::Pose)),
                wire(2, out_of(RefRole::Place), 4, 0),
                wire(3, 0, 5, 0),
                wire(5, 0, 6, 0),
            ],
        };
        let c = compile(&graph);
        assert_eq!((c.output, c.shot), (Some(6), Some(5)));
        let used = graph.used_aspects(&c);
        assert_eq!(used.len(), 2, "{used:?}");
        assert!(used.contains(&(1, RefRole::Face)) && used.contains(&(1, RefRole::Pose)));
        assert!(!used.contains(&(2, RefRole::Place)), "the Place is not wired into the Shot");
    }

    #[test]
    fn what_stops_writing() {
        assert_eq!(run(&Graph::default()).problems.len(), 1, "no Shot");
        let lone_shot = Graph { nodes: vec![node(1, 0.0, shot("x"))], wires: vec![] };
        assert!(compile(&lone_shot).problems[0].starts_with("Nothing to run"), "no output node");
        let unwired = Graph {
            nodes: vec![node(1, 0.0, shot("x")), node(2, 0.0, NodeKind::Prompt(PromptNode::default()))],
            wires: vec![],
        };
        assert!(compile(&unwired).problems[0].starts_with("Wire a Shot"));
        let empty_person = Graph {
            nodes: vec![node(1, 0.0, NodeKind::Person(SubjectNode::default())), node(2, 0.0, shot("x"))],
            wires: vec![wire(1, 0, 2, 0)],
        };
        let c = run(&empty_person);
        assert!(c.problems.iter().any(|p| p.starts_with("Person 1 is empty")), "{:?}", c.problems);
        let no_subject = Graph { nodes: vec![node(1, 0.0, shot("x"))], wires: vec![] };
        assert!(run(&no_subject).problems.iter().any(|p| p.contains("Subject input")));

        let mut nodes = vec![node(100, 0.0, shot("x"))];
        let mut wires = Vec::new();
        for i in 0..10 {
            nodes.push(picture(i, i as f32, &format!("{i}.jpg"), &[(RefRole::Prop, "a cup")]));
            nodes.push(node(50 + i, i as f32, NodeKind::Prop(SubjectNode::default())));
            wires.push(wire(i, out_of(RefRole::Prop), 50 + i, 0));
            wires.push(wire(50 + i, 0, 100, 0));
        }
        let c = run(&Graph { nodes, wires });
        assert!(c.problems.iter().any(|p| p.contains("at most 9 pictures")), "{:?}", c.problems);

        let mut no_file = picture(1, 0.0, "x.jpg", &[]);
        if let NodeKind::Picture(p) = &mut no_file.kind {
            p.path = None;
        }
        let graph = Graph {
            nodes: vec![no_file, node(2, 0.0, NodeKind::Style(SubjectNode::default())), node(3, 0.0, shot("x"))],
            wires: vec![wire(1, out_of(RefRole::Style), 2, 0), wire(2, 0, 3, 0)],
        };
        assert!(run(&graph).problems.iter().any(|p| p.contains("has no picture")));
    }

    #[test]
    fn loras_and_unconnected_nodes() {
        let wind = Lora::new("Wind", vec!["hair blowing in the wind".into()], "");
        let graph = Graph {
            nodes: vec![
                node(1, 0.0, NodeKind::Person(SubjectNode { name: String::new(), notes: "a tall man".into() })),
                node(2, 0.0, NodeKind::Lora(wind)),
                node(3, 0.0, shot("he walks")),
                node(4, 0.0, NodeKind::Place(SubjectNode::default())),
                picture(5, 0.0, "loose.jpg", &[]),
            ],
            wires: vec![wire(1, 0, 3, 0), wire(2, 0, 3, 2)],
        };
        let c = run(&graph);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert!(c.spec.refs.is_empty() && c.spec.extra_people == "a tall man", "a person without a picture");
        assert!(c.text.starts_with("A tall man (no photo) is also in the scene."), "{}", c.text);
        assert!(c.text.contains("LoRA \"Wind\" trigger words"), "{}", c.text);
        assert_eq!(c.lint_ctx.lora_triggers, vec!["hair blowing in the wind".to_string()]);
        assert_eq!(c.lint_ctx.ref_count, Some(0));
        assert!(
            c.warnings.iter().any(|w| w == "Place is not connected to the Shot: it is left out"),
            "{:?}",
            c.warnings
        );
        assert!(c.warnings.iter().any(|w| w.contains("loose.jpg is not wired")), "{:?}", c.warnings);
    }

    #[test]
    fn aspects_take_bonsai_text_but_keep_the_users() {
        let mut p = PictureNode::default();
        assert!(p.aspect_mut(RefRole::Face).apply("dark eyes", ""));
        assert!(p.aspect(RefRole::Face).unwrap().is_auto());
        assert!(p.aspect_mut(RefRole::Face).apply("brown eyes", ""), "Bonsai's own text is replaced");
        p.aspect_mut(RefRole::Face).text = "my words".into();
        assert!(!p.aspect_mut(RefRole::Face).apply("other", ""));
        assert_eq!(p.text(RefRole::Face), "my words");
        p.set_path("new.jpg".into());
        assert!(p.aspects.is_empty(), "a new picture drops the old descriptions");
    }

    #[test]
    fn nodes_round_trip_and_pins_match() {
        let kinds = vec![
            NodeKind::Picture(PictureNode { path: Some("a.jpg".into()), aspects: vec![] }),
            NodeKind::Person(SubjectNode { name: "her".into(), notes: String::new() }),
            NodeKind::Lora(Lora::new("Wind", vec!["breeze".into()], "")),
            shot("x"),
        ];
        let json = serde_json::to_string(&kinds).unwrap();
        assert!(json.contains("\"kind\":\"picture\""), "{json}");
        assert_eq!(serde_json::from_str::<Vec<NodeKind>>(&json).unwrap(), kinds);
        for out in PICTURE_OUTPUTS {
            let fits = [NodeKind::Person(SubjectNode::default()), shot("x"), NodeKind::Place(SubjectNode::default())]
                .iter()
                .any(|k| k.inputs().iter().any(|i| can_connect(out, *i)));
            let style_or_prop = matches!(out, Pin::Aspect(RefRole::Style | RefRole::Prop));
            assert!(fits || style_or_prop, "{out:?} has an input");
        }
        assert!(!can_connect(Pin::Aspect(RefRole::Face), Pin::Aspect(RefRole::Outfit)));
        assert!(Pin::Subject.takes_many() && !Pin::Aspect(RefRole::Face).takes_many());
    }

    #[test]
    fn a_person_without_a_face_is_still_a_person_and_people_are_named() {
        // Person 1: face from a.jpg; Person 2: only hair and build from b.jpg.
        let graph = Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", &[(RefRole::Face, "a woman with dark eyes")]),
                picture(2, 200.0, "b.jpg", &[(RefRole::Hair, "long silver hair"), (RefRole::Body, "a tall build")]),
                node(3, 0.0, NodeKind::Person(SubjectNode::default())),
                node(4, 200.0, NodeKind::Person(SubjectNode::default())),
                node(5, 0.0, shot("they dance")),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 3, into_person(RefRole::Face)),
                wire(2, out_of(RefRole::Hair), 4, into_person(RefRole::Hair)),
                wire(2, out_of(RefRole::Body), 4, into_person(RefRole::Body)),
                wire(3, 0, 5, 0),
                wire(4, 0, 5, 0),
            ],
        };
        let c = run(&graph);
        let lines: Vec<&str> = c.text.lines().collect();
        assert_eq!(lines[0], "Ref 1: Person 1, a woman with dark eyes (person).");
        assert_eq!(lines[1], "Ref 2: Person 2, long silver hair; a tall build (person).");
        assert!(!c.text.contains("Use only the hairstyle"), "{}", c.text);
        assert!(c.warnings.iter().any(|w| w == "Person 2 has no face wired in: H3 makes one up"));
    }

    #[test]
    fn warnings_say_things_once_and_plainly() {
        let mut video = RefVideo { path: Some("dance.mp4".into()), length_s: Some(6.0), ..RefVideo::default() };
        video.shots.clear();
        let graph = Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", &[]),
                node(2, 0.0, NodeKind::Person(SubjectNode::default())),
                node(3, 0.0, shot("she dances")),
                node(4, 0.0, NodeKind::Video(VideoNode { video: Some(video) })),
                node(5, 0.0, NodeKind::Lora(Lora { name: "Speed".into(), needs_no_triggers: true, ..Lora::default() })),
                node(6, 0.0, NodeKind::Lora(Lora::default())),
                GraphNode { id: 7, pos: (0.0, 0.0), kind: NodeKind::Picture(PictureNode::default()) },
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 2, into_person(RefRole::Face)),
                wire(1, out_of(RefRole::Hair), 2, into_person(RefRole::Hair)),
                wire(2, 0, 3, 0),
                wire(4, 0, 3, 3),
                wire(5, 0, 3, 2),
                wire(6, 0, 3, 2),
            ],
        };
        let c = run(&graph);
        let undescribed: Vec<&String> = c.warnings.iter().filter(|w| w.contains("not described yet")).collect();
        assert_eq!(undescribed.len(), 1, "{:?}", c.warnings);
        // Face and hair of one person: one look at the whole person.
        assert!(
            undescribed[0].contains("1 picture part is not described yet")
                && undescribed[0].contains("a.jpg (the whole person)"),
            "{}",
            undescribed[0]
        );
        assert!(c.warnings.iter().any(|w| w.starts_with("No place: with a motion video")), "{:?}", c.warnings);
        assert!(c.warnings.iter().any(|w| w.contains("A LoRA node has no LoRA yet")));
        assert!(!c.warnings.iter().any(|w| w.contains("\"Speed\" has no trigger words")), "{:?}", c.warnings);
        assert!(c.spec.loras.iter().any(|l| l.name == "Speed"), "a LoRA that needs no triggers is kept");
        assert!(c.warnings.iter().any(|w| w == "A Picture node without a picture is not wired into anything"));
        assert!(c.warnings.iter().any(|w| w.contains("Video 1")), "a video without shots is said: {:?}", c.warnings);
    }

    #[test]
    fn a_whole_person_is_described_once() {
        // a.jpg gives Person 1 face, hair, body and outfit, and its place to the Place node.
        let graph = |texts: &[(RefRole, &str)]| Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", texts),
                node(2, 0.0, NodeKind::Person(SubjectNode::default())),
                node(3, 0.0, NodeKind::Place(SubjectNode::default())),
                node(4, 0.0, shot("she dances")),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 2, into_person(RefRole::Face)),
                wire(1, out_of(RefRole::Hair), 2, into_person(RefRole::Hair)),
                wire(1, out_of(RefRole::Body), 2, into_person(RefRole::Body)),
                wire(1, out_of(RefRole::Outfit), 2, into_person(RefRole::Outfit)),
                wire(1, out_of(RefRole::Place), 3, 0),
                wire(2, 0, 4, 0),
                wire(3, 0, 4, 0),
            ],
        };
        let empty = graph(&[]);
        assert_eq!(empty.whole_person(1).map(|(p, r)| (p, r.len())), Some((2, 4)));
        let jobs = empty.describe_jobs(&run(&empty));
        assert_eq!(jobs, vec![(1, RefRole::Person), (1, RefRole::Place)], "one person describe, not four");

        // Described: the request has the one text for the person, and nothing is missing.
        let done = graph(&[
            (RefRole::Person, "a 25-year-old woman with long black hair in a red dress"),
            (RefRole::Place, "a sunny beach"),
        ]);
        let c = run(&done);
        assert!(done.describe_jobs(&c).is_empty());
        let c_empty = run(&empty);
        let missing = "a.jpg (the whole person, place)";
        assert!(c_empty.warnings.iter().any(|w| w.contains(missing)), "{:?}", c_empty.warnings);
        assert!(c.text.contains("a 25-year-old woman with long black hair in a red dress"), "{}", c.text);
        assert!(!c.warnings.iter().any(|w| w.contains("not described yet")), "{:?}", c.warnings);

        // A typed hair text stays and is said too; only the rest comes from the whole text.
        let typed = graph(&[(RefRole::Person, "a woman in a red dress"), (RefRole::Hair, "a silver bob")]);
        let c = run(&typed);
        assert!(c.text.contains("a woman in a red dress") && c.text.contains("a silver bob"), "{}", c.text);
    }

    #[test]
    fn an_outfit_and_pose_from_another_picture_are_not_a_whole_person() {
        // Person 1: face from a.jpg; outfit and pose from b.jpg (the woman in b.jpg is not her).
        let graph = Graph {
            nodes: vec![
                picture(1, 0.0, "a.jpg", &[]),
                picture(2, 200.0, "b.jpg", &[]),
                node(3, 0.0, NodeKind::Person(SubjectNode::default())),
                node(4, 0.0, shot("she dances")),
            ],
            wires: vec![
                wire(1, out_of(RefRole::Face), 3, into_person(RefRole::Face)),
                wire(2, out_of(RefRole::Outfit), 3, into_person(RefRole::Outfit)),
                wire(2, out_of(RefRole::Pose), 3, into_person(RefRole::Pose)),
                wire(3, 0, 4, 0),
            ],
        };
        assert!(graph.whole_person(2).is_none());
        let jobs = graph.describe_jobs(&run(&graph));
        assert_eq!(jobs, vec![(1, RefRole::Face), (2, RefRole::Outfit), (2, RefRole::Pose)]);
    }
}
