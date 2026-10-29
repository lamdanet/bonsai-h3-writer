//! Word-level differences between two texts (a prompt before and after a fix).
//!
//! The texts are split into words and the whitespace between them; the longest common
//! subsequence of those pieces gives what stayed, what was removed and what was added. The
//! common start and end are taken off first, so a fix that changes one paragraph costs little.

/// What happened to a piece of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Same,
    Removed,
    Added,
}

/// One run of text with the same [`Change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub change: Change,
    pub text: String,
}

/// The differences from `old` to `new`, in reading order: unchanged runs, removed runs (from
/// `old`) and added runs (from `new`). Joining the `Same` and `Removed` parts gives `old`,
/// joining `Same` and `Added` gives `new`.
pub fn word_diff(old: &str, new: &str) -> Vec<Part> {
    let a = pieces(old);
    let b = pieces(new);
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a_mid, b_mid) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);

    let mut out: Vec<Part> = Vec::new();
    for piece in &a[..head] {
        push(&mut out, Change::Same, piece);
    }
    for (change, piece) in lcs_diff(a_mid, b_mid) {
        push(&mut out, change, piece);
    }
    for piece in &a[a.len() - tail..] {
        push(&mut out, Change::Same, piece);
    }
    out
}

/// How many words were removed and added.
pub fn word_counts(parts: &[Part]) -> (usize, usize) {
    let count = |change: Change| -> usize {
        parts.iter().filter(|p| p.change == change).map(|p| p.text.split_whitespace().count()).sum()
    };
    (count(Change::Removed), count(Change::Added))
}

/// Words and the whitespace runs between them.
fn pieces(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut space = None;
    for (i, c) in text.char_indices() {
        let is_space = c.is_whitespace();
        if space.is_some_and(|s| s != is_space) {
            out.push(&text[start..i]);
            start = i;
        }
        space = Some(is_space);
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// The pieces of `a` and `b` as same / removed / added, by their longest common subsequence.
/// A removal is listed before the addition that replaces it.
fn lcs_diff<'t>(a: &[&'t str], b: &[&'t str]) -> Vec<(Change, &'t str)> {
    let (n, m) = (a.len(), b.len());
    // lengths[i][j]: LCS of a[i..] and b[j..].
    let mut lengths = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lengths[at(i, j)] = if a[i] == b[j] {
                lengths[at(i + 1, j + 1)] + 1
            } else {
                lengths[at(i + 1, j)].max(lengths[at(i, j + 1)])
            };
        }
    }
    let mut out = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((Change::Same, a[i]));
            i += 1;
            j += 1;
        } else if lengths[at(i + 1, j)] >= lengths[at(i, j + 1)] {
            out.push((Change::Removed, a[i]));
            i += 1;
        } else {
            out.push((Change::Added, b[j]));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|p| (Change::Removed, *p)));
    out.extend(b[j..].iter().map(|p| (Change::Added, *p)));
    out
}

/// Add `text` to the last part when it has the same change, else start a new part. Whitespace
/// between two changed words joins the change, so "a red dress" reads as one added run.
fn push(out: &mut Vec<Part>, change: Change, text: &str) {
    if let Some(last) = out.last_mut() {
        if last.change == change {
            last.text.push_str(text);
            return;
        }
    }
    out.push(Part { change, text: text.to_string() });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(parts: &[Part], keep: Change) -> String {
        parts.iter().filter(|p| p.change == Change::Same || p.change == keep).map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn a_changed_word_is_removed_and_added() {
        let parts = word_diff("she wears a white dress.", "she wears a red dress.");
        assert_eq!(
            parts,
            vec![
                Part { change: Change::Same, text: "she wears a ".into() },
                Part { change: Change::Removed, text: "white".into() },
                Part { change: Change::Added, text: "red".into() },
                Part { change: Change::Same, text: " dress.".into() },
            ]
        );
        assert_eq!(word_counts(&parts), (1, 1));
    }

    #[test]
    fn both_texts_come_back_from_the_parts() {
        let old = "summary:\nShe walks in.\n\nnon_diegetic_music: N/A";
        let new = "summary:\nShe walks in slowly and smiles.\n\noverall_soundscape: rain\n\nnon_diegetic_music: N/A";
        let parts = word_diff(old, new);
        assert_eq!(join(&parts, Change::Removed), old);
        assert_eq!(join(&parts, Change::Added), new);
        assert_eq!(word_counts(&parts), (1, 6), "{parts:?}");
        // The same text: one unchanged part; empty texts: nothing.
        assert_eq!(word_diff(old, old), vec![Part { change: Change::Same, text: old.into() }]);
        assert!(word_diff("", "").is_empty());
        assert_eq!(word_counts(&word_diff("", "a b")), (0, 2));
    }

    #[test]
    fn cut_off_end_is_added_whole() {
        let cut = "detailed_description: The target video is a cinematic";
        let whole = "detailed_description: The target video is a cinematic film scene.\n\nnon_diegetic_music: N/A";
        let parts = word_diff(cut, whole);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1], Part { change: Change::Added, text: " film scene.\n\nnon_diegetic_music: N/A".into() });
    }
}
