//! A small Markdown view for the readable guides (Library > Guides): headings, paragraphs,
//! bullet and numbered lists, quotes, tables and code blocks, with **bold**, *italic*, `code`
//! and [links](url) inside. Only what the built-in guides use; anything else shows as text.

use eframe::egui::{self, text::LayoutJob, Color32, CornerRadius, FontId, Margin, Stroke, TextFormat, Ui};

use super::theme::{self, Palette};

/// One block of the text.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(usize, String),
    Paragraph(String),
    /// A list item: indent level, marker (`•` or `3.`), text.
    Item(usize, String, String),
    Quote(String),
    Code(String),
    /// Rows of cells; the first row is the header.
    Table(Vec<Vec<String>>),
    Gap,
}

/// The blocks of `text` (lines of a paragraph, quote or list item joined).
pub fn parse(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(raw) = lines.next() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        let indent = (line.len() - trimmed.len()) / 2;
        if trimmed.is_empty() {
            if !matches!(out.last(), Some(Block::Gap) | None) {
                out.push(Block::Gap);
            }
        } else if trimmed.starts_with("```") {
            let mut code = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") {
                    break;
                }
                code.push(next.trim_end().to_string());
            }
            out.push(Block::Code(code.join("\n")));
        } else if let Some((level, title)) = heading(trimmed) {
            out.push(Block::Heading(level, title.to_string()));
        } else if trimmed.starts_with('|') {
            let mut rows = vec![cells(trimmed)];
            while let Some(next) = lines.peek().map(|l| l.trim()) {
                if !next.starts_with('|') {
                    break;
                }
                let row = cells(next);
                lines.next();
                if !row.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) {
                    rows.push(row);
                }
            }
            out.push(Block::Table(rows));
        } else if let Some(rest) = trimmed.strip_prefix("> ").or_else(|| (trimmed == ">").then_some("")) {
            match out.last_mut() {
                Some(Block::Quote(text)) => join(text, rest),
                _ => out.push(Block::Quote(rest.to_string())),
            }
        } else if let Some((marker, rest)) = list_marker(trimmed) {
            out.push(Block::Item(indent, marker, rest.to_string()));
        } else {
            match out.last_mut() {
                // A wrapped line continues the item or paragraph above it.
                Some(Block::Item(_, _, text)) if indent > 0 => join(text, trimmed),
                Some(Block::Paragraph(text)) => join(text, trimmed),
                _ => out.push(Block::Paragraph(trimmed.to_string())),
            }
        }
    }
    out
}

fn join(text: &mut String, more: &str) {
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(more);
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    (1..=4).contains(&level).then(|| line[level..].strip_prefix(' ').map(|t| (level, t.trim())))?
}

fn list_marker(line: &str) -> Option<(String, &str)> {
    for mark in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(mark) {
            return Some(("•".to_string(), rest));
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        if let Some(rest) = line[digits..].strip_prefix(". ") {
            return Some((format!("{}.", &line[..digits]), rest));
        }
    }
    None
}

fn cells(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|').trim_end_matches('|');
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut code = false;
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => {
                code = !code;
                cell.push(c);
            }
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' if !code => out.push(std::mem::take(&mut cell).trim().to_string()),
            _ => cell.push(c),
        }
    }
    out.push(cell.trim().to_string());
    out
}

/// Inline spans of a text: (text, bold, italic, code).
pub fn spans(text: &str) -> Vec<(String, bool, bool, bool)> {
    let mut out: Vec<(String, bool, bool, bool)> = Vec::new();
    let (mut bold, mut italic) = (false, false);
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let flush = |cur: &mut String, out: &mut Vec<(String, bool, bool, bool)>, b: bool, it: bool, code: bool| {
        if !cur.is_empty() {
            out.push((std::mem::take(cur), b, it, code));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|&x| x == '`') {
                flush(&mut cur, &mut out, bold, italic, false);
                out.push((chars[i + 1..i + 1 + end].iter().collect(), bold, italic, true));
                i += end + 2;
                continue;
            }
        } else if c == '*' && chars.get(i + 1) == Some(&'*') {
            flush(&mut cur, &mut out, bold, italic, false);
            bold = !bold;
            i += 2;
            continue;
        } else if c == '*' && (italic || chars.get(i + 1).is_some_and(|n| !n.is_whitespace())) {
            flush(&mut cur, &mut out, bold, italic, false);
            italic = !italic;
            i += 1;
            continue;
        } else if c == '[' {
            // [text](url) -> text
            if let Some(close) = chars[i..].iter().position(|&x| x == ']') {
                let after = i + close + 1;
                if chars.get(after) == Some(&'(') {
                    if let Some(end) = chars[after..].iter().position(|&x| x == ')') {
                        cur.extend(&chars[i + 1..i + close]);
                        i = after + end + 1;
                        continue;
                    }
                }
            }
        }
        cur.push(c);
        i += 1;
    }
    flush(&mut cur, &mut out, bold, italic, false);
    out
}

fn inline_job(text: &str, size: f32, color: Color32, strong: bool, ui: &Ui) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (part, bold, italic, code) in spans(text) {
        let font = if code {
            FontId::monospace(size - 1.0)
        } else if bold || strong {
            theme::semibold(size)
        } else {
            FontId::proportional(size)
        };
        let mut format = TextFormat { font_id: font, color, italics: italic, ..TextFormat::default() };
        if code {
            format.background = Palette::INPUT;
            format.color = theme::accent(ui.ctx()).gamma_multiply(1.25);
        } else if bold {
            format.color = Palette::TEXT;
        }
        job.append(&part, 0.0, format);
    }
    job.wrap.max_width = ui.available_width();
    job
}

fn label(ui: &mut Ui, text: &str, size: f32, color: Color32, strong: bool) {
    let job = inline_job(text, size, color, strong, ui);
    ui.add(egui::Label::new(job).wrap());
}

/// Show `text` as a formatted page.
pub fn show(ui: &mut Ui, text: &str) {
    ui.spacing_mut().item_spacing.y = 4.0;
    for block in parse(text) {
        match block {
            Block::Heading(level, title) => {
                let size = match level {
                    1 => 22.0,
                    2 => 17.0,
                    3 => 14.5,
                    _ => 13.5,
                };
                ui.add_space(if level <= 2 { 10.0 } else { 6.0 });
                label(ui, &title, size, if level == 1 { theme::accent(ui.ctx()) } else { Palette::TEXT }, true);
                if level <= 2 {
                    let rect = ui.available_rect_before_wrap();
                    let y = rect.top() + 1.0;
                    ui.painter().hline(rect.left()..=rect.right(), y, Stroke::new(1.0_f32, Palette::OUTLINE));
                    ui.add_space(4.0);
                }
            }
            Block::Paragraph(text) => label(ui, &text, 13.5, Palette::TEXT_DIM, false),
            Block::Item(indent, marker, text) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(6.0 + 18.0 * indent as f32);
                    let mark = RichMark { marker: &marker };
                    mark.show(ui);
                    ui.vertical(|ui| label(ui, &text, 13.5, Palette::TEXT_DIM, false));
                });
            }
            Block::Quote(text) => {
                egui::Frame::new()
                    .fill(Palette::INPUT.gamma_multiply(0.6))
                    .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        label(ui, &text, 13.0, Palette::TEXT, false);
                    });
            }
            Block::Code(code) => {
                egui::Frame::new()
                    .fill(Palette::INPUT)
                    .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(egui::RichText::new(code).monospace().size(12.0).color(Palette::TEXT))
                                .wrap(),
                        );
                    });
            }
            Block::Table(rows) => table(ui, &rows),
            Block::Gap => ui.add_space(4.0),
        }
    }
}

/// A list marker in a fixed-width slot.
struct RichMark<'a> {
    marker: &'a str,
}

impl RichMark<'_> {
    fn show(&self, ui: &mut Ui) {
        let width = if self.marker == "•" { 12.0 } else { 20.0 };
        ui.allocate_ui_with_layout(egui::vec2(width, 18.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.label(egui::RichText::new(self.marker).size(13.5).color(theme::accent(ui.ctx())));
        });
    }
}

fn table(ui: &mut Ui, rows: &[Vec<String>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let width = ((ui.available_width() - 16.0) / columns as f32 - 12.0).max(60.0);
    egui::Frame::new()
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new(ui.next_auto_id())
                .striped(true)
                .num_columns(columns)
                .min_col_width(width)
                .max_col_width(width)
                .spacing(egui::vec2(12.0, 6.0))
                .show(ui, |ui| {
                    for (r, row) in rows.iter().enumerate() {
                        for c in 0..columns {
                            let cell = row.get(c).map_or("", String::as_str);
                            let color = if r == 0 { Palette::TEXT } else { Palette::TEXT_DIM };
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                label(ui, cell, if r == 0 { 13.0 } else { 12.5 }, color, r == 0);
                            });
                        }
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_of_a_guide() {
        let text = "# Title\n\nFirst line\nsecond line.\n\n## 2. Part\n- one\n  more\n1. **Step** two\n> a quote\n\
                    > goes on\n\n| A | B |\n|---|---|\n| `x\\|y` | *z* |\n\n```text\ncode | here\n```\n";
        let blocks = parse(text);
        assert_eq!(blocks[0], Block::Heading(1, "Title".into()));
        assert_eq!(blocks[2], Block::Paragraph("First line second line.".into()));
        assert_eq!(blocks[4], Block::Heading(2, "2. Part".into()));
        assert_eq!(blocks[5], Block::Item(0, "•".into(), "one more".into()));
        assert_eq!(blocks[6], Block::Item(0, "1.".into(), "**Step** two".into()));
        assert_eq!(blocks[7], Block::Quote("a quote goes on".into()));
        assert_eq!(blocks[9], Block::Table(vec![vec!["A".into(), "B".into()], vec!["`x|y`".into(), "*z*".into()]]));
        assert_eq!(blocks[11], Block::Code("code | here".into()));
    }

    #[test]
    fn inline_spans() {
        let s = spans("a **bold** and *it* `code` [link](http://x) 2 * 3");
        let plain: Vec<(&str, bool, bool, bool)> = s.iter().map(|(t, b, i, c)| (t.as_str(), *b, *i, *c)).collect();
        assert_eq!(plain[0], ("a ", false, false, false));
        assert_eq!(plain[1], ("bold", true, false, false));
        assert_eq!(plain[3], ("it", false, true, false));
        assert_eq!(plain[5], ("code", false, false, true));
        assert!(plain[6].0.contains("link") && !plain[6].0.contains("http"));
        assert!(plain.last().is_some_and(|p| p.0.ends_with("2 * 3")), "{plain:?}");
    }
}
