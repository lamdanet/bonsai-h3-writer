//! A shot's camera in words, read into fields: the shot size (and the size a move ends on), which
//! way the person faces the camera, the camera height and its move. The same reader takes a
//! prompt's `[Shot N]` ("A medium shot from the thighs up, at a three-quarter angle, eye level,
//! then pulls back to a wide full-body shot.") and Bonsai's framing of a render's shot
//! ([`crate::describe::framing_text`]), so the two can be compared ([`compare`]); the Camera
//! workspace places its 3D camera from it.

use std::sync::OnceLock;

use regex::Regex;

/// How much of the person the frame holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Size {
    CloseUp,
    Waist,
    Thighs,
    Full,
}

impl Size {
    pub fn label(self) -> &'static str {
        match self {
            Size::CloseUp => "close-up",
            Size::Waist => "waist up",
            Size::Thighs => "thighs up",
            Size::Full => "full body",
        }
    }
}

/// Which way the person faces the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facing {
    Front,
    ThreeQuarter,
    Side,
    Back,
}

impl Facing {
    pub fn label(self) -> &'static str {
        match self {
            Facing::Front => "front",
            Facing::ThreeQuarter => "three-quarter",
            Facing::Side => "side",
            Facing::Back => "from behind",
        }
    }

    /// Degrees the camera stands around the person (0 in front, 90 at her side, 180 behind).
    pub fn degrees(self) -> f32 {
        match self {
            Facing::Front => 0.0,
            Facing::ThreeQuarter => 40.0,
            Facing::Side => 90.0,
            Facing::Back => 180.0,
        }
    }
}

/// Where the camera is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Height {
    Low,
    Level,
    High,
}

impl Height {
    pub fn label(self) -> &'static str {
        match self {
            Height::Low => "low angle",
            Height::Level => "eye level",
            Height::High => "high angle",
        }
    }
}

/// What the camera does during the shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Static,
    PullBack,
    PushIn,
    Pan,
    Track,
    Orbit,
}

impl Move {
    pub fn label(self) -> &'static str {
        match self {
            Move::Static => "static",
            Move::PullBack => "pulls back",
            Move::PushIn => "pushes in",
            Move::Pan => "pans",
            Move::Track => "tracks",
            Move::Orbit => "arcs around",
        }
    }
}

/// A shot's camera; a field the words do not give is `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spec {
    pub size: Option<Size>,
    /// The size a pull-back or push-in ends on.
    pub end_size: Option<Size>,
    pub facing: Option<Facing>,
    pub height: Option<Height>,
    pub movement: Option<Move>,
}

impl Spec {
    /// "thighs up, three-quarter, eye level, pulls back to full body".
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        parts.extend(self.size.map(|s| s.label().to_string()));
        parts.extend(self.facing.map(|f| f.label().to_string()));
        parts.extend(self.height.map(|h| h.label().to_string()));
        match (self.movement, self.end_size) {
            (Some(m @ (Move::PullBack | Move::PushIn)), Some(end)) => {
                parts.push(format!("{} to {}", m.label(), end.label()))
            }
            (Some(m), _) => parts.push(m.label().to_string()),
            _ => {}
        }
        if parts.is_empty() {
            "camera not named".to_string()
        } else {
            parts.join(", ")
        }
    }
}

fn regex(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

/// The framing part of a shot's text: its first sentence (a later sentence names her moves, and
/// "elbows wide" or "facing the camera" there are no framing).
fn framing_part(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let end = [". ", "; "].iter().filter_map(|k| lower.find(k)).min().unwrap_or(lower.len());
    // "...; the camera pulls back to a wide full-body shot" belongs to the framing.
    let rest = &lower[end..];
    match rest.strip_prefix("; ").filter(|r| r.starts_with("the camera")) {
        Some(more) => format!("{} {}", &lower[..end], more.split(". ").next().unwrap_or("")),
        None => lower[..end].to_string(),
    }
}

/// Read a shot's camera from its words.
pub fn spec_of(text: &str) -> Spec {
    static SIZE: OnceLock<Option<Regex>> = OnceLock::new();
    static MOVE_TO: OnceLock<Option<Regex>> = OnceLock::new();
    let framing = framing_part(text);
    let whole = text.to_ascii_lowercase();
    let mut spec = Spec::default();

    let size_of = |m: &str| -> Size {
        match m {
            "medium close-up" | "medium close up" | "close medium" | "from the waist up" | "waist up" | "waist-up" => {
                Size::Waist
            }
            "close-up" | "close up" | "closeup" | "head and shoulders" => Size::CloseUp,
            "from the thighs up" | "thighs up" | "knees up" | "medium shot" | "medium" => Size::Thighs,
            _ => Size::Full,
        }
    };
    if let Some(re) = regex(
        &SIZE,
        r"medium close-up|medium close up|close medium|from the waist up|waist-up|waist up|head and shoulders|close-up|close up|closeup|from the thighs up|thighs up|knees up|medium shot|full-body|full body|full-length|head to toe|wide shot|wide",
    ) {
        let found: Vec<(usize, Size)> = re.find_iter(&framing).map(|m| (m.start(), size_of(m.as_str()))).collect();
        spec.size = found.first().map(|(_, s)| *s);
        // A size named after the move is where it ends.
        if let Some(re_move) =
            regex(&MOVE_TO, r"pulls? back|pulling back|zooms? out|pushes in|push in|pushing in|zooms? in|moves? closer")
        {
            if let Some(m) = re_move.find(&framing) {
                spec.end_size = found.iter().find(|(at, _)| *at > m.start()).map(|(_, s)| *s);
            }
        }
        // "medium shot from the thighs up": one size, named twice.
        if spec.end_size.is_some() && found.len() > 1 && found[0].1 == found[1].1 && spec.end_size == Some(found[0].1) {
            spec.end_size = None;
        }
    }

    let has = |hay: &str, words: &[&str]| words.iter().any(|w| hay.contains(w));
    // The first named wins: a long sentence goes on to her moves ("facing the camera, ... her hands
    // behind her head", "from behind ... then she turns to face the camera").
    let first = |hay: &str, words: &[&str]| words.iter().filter_map(|w| hay.find(w)).min();
    let facings = [
        (Facing::Back, &["from behind", "rear view", "back to the camera"][..]),
        (
            Facing::Side,
            &[
                "side view",
                "side profile",
                "in profile",
                "from her side",
                "from the side",
                "side-on",
                "side to the camera",
                "from her left side",
                "from her right side",
            ][..],
        ),
        (Facing::ThreeQuarter, &["three-quarter", "three quarter"][..]),
        (Facing::Front, &["facing the camera", "front view", "from the front", "faces the camera"][..]),
    ];
    spec.facing = facings
        .iter()
        .filter_map(|(f, words)| first(&framing, words).map(|at| (at, *f)))
        .min_by_key(|(at, _)| *at)
        .map(|(_, f)| f)
        .or_else(|| has(&whole, &["her back to the camera", "his back to the camera"]).then_some(Facing::Back));

    let heights = [
        (
            Height::Low,
            &[
                "low angle",
                "low-angle",
                "looking up at",
                "from below",
                "height of her knees",
                "camera low",
                "below eye level",
                "slightly low",
            ][..],
        ),
        (
            Height::High,
            &["high angle", "high-angle", "looking down at", "from above", "overhead shot", "above eye level"][..],
        ),
        (Height::Level, &["eye level", "eye-level"][..]),
    ];
    spec.height = heights
        .iter()
        .filter_map(|(h, words)| first(&framing, words).map(|at| (at, *h)))
        .min_by_key(|(at, _)| *at)
        .map(|(_, h)| h);

    spec.movement = if has(&framing, &["pulls back", "pull back", "pulling back", "zooms out", "zoom out"]) {
        Some(Move::PullBack)
    } else if has(&framing, &["pushes in", "push in", "pushing in", "zooms in", "zoom in", "moves closer"]) {
        Some(Move::PushIn)
    } else if has(&framing, &["arcs around", "orbits", "circles around", "arcs"]) {
        Some(Move::Orbit)
    } else if has(&framing, &["tracks", "tracking", "follows her", "dolly"]) {
        Some(Move::Track)
    } else if has(&framing, &["pans", "panning", "pan "]) {
        Some(Move::Pan)
    } else if has(&framing, &["static", "steady framing", "locked-off", "still camera"]) {
        Some(Move::Static)
    } else {
        None
    };
    spec
}

/// How far a found camera is from the asked one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gap {
    /// A neighbour (thighs up for waist up, three-quarter for front).
    Near,
    Off,
}

/// What differs between the camera a shot `asked` for and the one `found` in the render (fields
/// either side does not name are not compared).
pub fn compare(asked: &Spec, found: &Spec) -> Vec<(Gap, String)> {
    let mut out = Vec::new();
    if let (Some(a), Some(f)) = (asked.size, found.size) {
        if a != f {
            let gap = if (a as i32 - f as i32).abs() == 1 { Gap::Near } else { Gap::Off };
            let how = if f > a { "wider" } else { "closer" };
            out.push((gap, format!("{how}: {} instead of {}", f.label(), a.label())));
        }
    }
    if let (Some(a), Some(f)) = (asked.facing, found.facing) {
        if a != f {
            let near = matches!(
                (a, f),
                (Facing::Front, Facing::ThreeQuarter)
                    | (Facing::ThreeQuarter, Facing::Front)
                    | (Facing::ThreeQuarter, Facing::Side)
                    | (Facing::Side, Facing::ThreeQuarter)
            );
            out.push((
                if near { Gap::Near } else { Gap::Off },
                format!("faces {} instead of {}", f.label(), a.label()),
            ));
        }
    }
    if let (Some(a), Some(f)) = (asked.height, found.height) {
        if a != f {
            out.push((Gap::Off, format!("{} instead of {}", f.label(), a.label())));
        }
    }
    let moving = |m: Option<Move>| m.is_some_and(|m| m != Move::Static);
    if moving(asked.movement) && !moving(found.movement) {
        let m = asked.movement.map_or("", |m| m.label());
        out.push((
            Gap::Off,
            format!("the camera does not {}", m.trim_end_matches('s').replace("pulls back", "pull back")),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompts_shots_are_read() {
        let s = spec_of(
            "At 00:03.036, the camera cuts to a medium shot from the thighs up, facing the camera, eye level, then \
             pulls back to a wide full-body shot. She holds both hands behind her head, elbows wide.",
        );
        assert_eq!(s.size, Some(Size::Thighs));
        assert_eq!(s.end_size, Some(Size::Full));
        assert_eq!((s.facing, s.height, s.movement), (Some(Facing::Front), Some(Height::Level), Some(Move::PullBack)));
        assert_eq!(s.summary(), "thighs up, front, eye level, pulls back to full body");

        let low = spec_of(
            "A low-angle medium shot from the thighs up: the camera sits at the height of her knees and tilts up at \
             her, with a static camera, in one continuous take.",
        );
        assert_eq!(
            (low.size, low.height, low.movement, low.end_size),
            (Some(Size::Thighs), Some(Height::Low), Some(Move::Static), None)
        );
        let behind = spec_of("A medium shot from behind at eye level, framing her from the thighs up, static.");
        assert_eq!(behind.facing, Some(Facing::Back));
        let side = spec_of("A medium shot from the thighs up, her left side to the camera, eye level.");
        assert_eq!(side.facing, Some(Facing::Side));
        // Her back named after the framing still counts; "wide" in her moves does not.
        let later = spec_of("A medium shot at eye level. She stands with her back to the camera, elbows wide.");
        assert_eq!((later.facing, later.size), (Some(Facing::Back), Some(Size::Thighs)));
        assert_eq!(spec_of("She sways.").summary(), "camera not named");
        // One long sentence that goes on to her moves: "behind her head" is no rear view.
        let long = spec_of(
            "At 00:03.036, the camera cuts to a medium shot from the thighs up, facing the camera, eye level, then \
             pulls back to a wide full-body shot as the woman holds both hands behind her head, crossing her right \
             foot behind her left",
        );
        assert_eq!(long.facing, Some(Facing::Front));
    }

    #[test]
    fn bonsais_framing_is_read_the_same_way() {
        let found = spec_of(
            "medium shot from the thighs up, facing the camera, eye level; the camera pulls back to a wide full-body shot",
        );
        assert_eq!(
            (found.size, found.end_size, found.movement),
            (Some(Size::Thighs), Some(Size::Full), Some(Move::PullBack))
        );
        let rear = spec_of("medium close-up from the waist up, from behind (rear view), eye level, steady framing");
        assert_eq!(
            (rear.size, rear.facing, rear.movement),
            (Some(Size::Waist), Some(Facing::Back), Some(Move::Static))
        );
        let low =
            spec_of("medium shot from the thighs up, at a three-quarter angle, low angle looking up, steady framing");
        assert_eq!((low.facing, low.height), (Some(Facing::ThreeQuarter), Some(Height::Low)));
        let below = spec_of("A three-quarter view from a little below eye level, steady.");
        assert_eq!((below.facing, below.height), (Some(Facing::ThreeQuarter), Some(Height::Low)));
    }

    #[test]
    fn what_differs_is_said_with_how_far() {
        // The render of cut 6: asked from behind, thighs up; found side view, full body.
        let asked = spec_of("A medium shot from behind at eye level, framing her from the thighs up, static.");
        let found = spec_of("wide full-body shot, in side view, eye level, steady framing");
        let gaps = compare(&asked, &found);
        assert_eq!(gaps.len(), 2, "{gaps:?}");
        assert_eq!(gaps[0], (Gap::Near, "wider: full body instead of thighs up".to_string()));
        assert_eq!(gaps[1], (Gap::Off, "faces side instead of from behind".to_string()));
        // Cut 5: a low angle asked, eye level found.
        let low = compare(
            &spec_of("A low-angle medium shot from the thighs up."),
            &spec_of("medium shot from the thighs up, eye level"),
        );
        assert_eq!(low, vec![(Gap::Off, "eye level instead of low angle".to_string())]);
        // A pull-back asked but not found.
        let moved = compare(
            &spec_of("A medium shot, then pulls back to a wide shot."),
            &spec_of("wide full-body shot, steady framing"),
        );
        assert!(moved.iter().any(|(_, t)| t == "the camera does not pull back"), "{moved:?}");
        assert!(compare(&asked, &asked).is_empty());
    }
}
