//! Fonts, shaping, measuring and wrapping. Text is drawn as glyph outlines, so the
//! canvas, PNG and SVG all show the same thing. Right-to-left and joined scripts
//! are handled; characters missing from a font come from Windows' own fonts.

use crate::fonts;
use crate::geom::PathOp;
use rustybuzz::{Direction, UnicodeBuffer, ttf_parser};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use unicode_bidi::{BidiClass, Level};
use unicode_segmentation::UnicodeSegmentation;

/// What's shown for a tab.
const TAB: &str = "        ";

/// The fonts offered: (id in files, name shown).
pub const FONTS: [(i64, &str); 7] = [
    (5, "Hand-drawn"),
    (6, "Normal"),
    (8, "Code"),
    (1, "Virgil"),
    (7, "Lilita One"),
    (2, "Arial"),
    (3, "Cascadia"),
];

/// The font files of `assets/fonts`. In a browser they aren't part of the program: the page serves them beside
/// itself and hands them over with `give` before the first drawing is opened.
pub const FILES: [&str; 19] = [
    "ComicShanns-0.ttf",
    "ComicShanns-1.ttf",
    "ComicShanns-2.ttf",
    "ComicShanns-3.ttf",
    "Excalifont-0.ttf",
    "Excalifont-1.ttf",
    "Excalifont-2.ttf",
    "Excalifont-3.ttf",
    "Excalifont-4.ttf",
    "Excalifont-5.ttf",
    "Excalifont-6.ttf",
    "LilitaOne-Regular.ttf",
    "NotoEmoji.ttf",
    "Nunito-0.ttf",
    "Nunito-1.ttf",
    "Nunito-2.ttf",
    "Nunito-3.ttf",
    "Nunito-4.ttf",
    "Virgil-0.ttf",
];

#[cfg(not(target_arch = "wasm32"))]
fn file(name: &str) -> &'static [u8] {
    macro_rules! built_in {
        ($($f:literal)*) => {
            match name {
                $($f => include_bytes!(concat!("../assets/fonts/", $f)),)*
                _ => unreachable!("not one of the font files: {name}"),
            }
        };
    }
    built_in!("ComicShanns-0.ttf" "ComicShanns-1.ttf" "ComicShanns-2.ttf" "ComicShanns-3.ttf" "Excalifont-0.ttf" "Excalifont-1.ttf" "Excalifont-2.ttf" "Excalifont-3.ttf" "Excalifont-4.ttf" "Excalifont-5.ttf" "Excalifont-6.ttf" "LilitaOne-Regular.ttf" "NotoEmoji.ttf" "Nunito-0.ttf" "Nunito-1.ttf" "Nunito-2.ttf" "Nunito-3.ttf" "Nunito-4.ttf" "Virgil-0.ttf")
}

#[cfg(target_arch = "wasm32")]
static GIVEN: [std::sync::OnceLock<Vec<u8>>; FILES.len()] = [const { std::sync::OnceLock::new() }; FILES.len()];

#[cfg(target_arch = "wasm32")]
fn file(name: &str) -> &'static [u8] {
    let i = FILES.iter().position(|f| *f == name).expect("one of the font files");
    GIVEN[i].get().expect("given before a drawing is opened")
}

/// Hands over one of `FILES`.
pub fn give(name: &str, bytes: Vec<u8>) {
    #[cfg(target_arch = "wasm32")]
    if let Some(i) = FILES.iter().position(|f| *f == name) {
        let _ = GIVEN[i].set(bytes);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (name, bytes);
}

/// The files that still have to be handed over.
pub fn missing() -> Vec<&'static str> {
    #[cfg(target_arch = "wasm32")]
    return FILES.iter().zip(&GIVEN).filter(|(_, g)| g.get().is_none()).map(|(f, _)| *f).collect();
    #[cfg(not(target_arch = "wasm32"))]
    Vec::new()
}

const EXCALIFONT: &[&str] = &[
    "Excalifont-0.ttf",
    "Excalifont-1.ttf",
    "Excalifont-2.ttf",
    "Excalifont-3.ttf",
    "Excalifont-4.ttf",
    "Excalifont-5.ttf",
    "Excalifont-6.ttf",
];
const NUNITO: &[&str] = &[
    // the others have an A as well, which wouldn't go together with what's around it
    "Nunito-1.ttf",
    "Nunito-0.ttf",
    "Nunito-2.ttf",
    "Nunito-3.ttf",
    "Nunito-4.ttf",
];
const COMIC_SHANNS: &[&str] = &[
    "ComicShanns-0.ttf",
    "ComicShanns-1.ttf",
    "ComicShanns-2.ttf",
    "ComicShanns-3.ttf",
];
const VIRGIL: &[&str] = &["Virgil-0.ttf"];
// (the file as it was published: its name is reserved for an unchanged one)
const LILITA: &[&str] = &["LilitaOne-Regular.ttf"];

pub fn emoji() -> &'static [u8] {
    file("NotoEmoji.ttf")
}

/// What stands in for letters a font lacks. A browser gives a page no fonts of the computer.
mod system {
    pub const EMOJI: &str = "Noto Emoji";
    /// egui's own, which is in the page already: Greek and Cyrillic.
    const WIDE: &str = "Ubuntu-Light";
    pub const FALLBACKS: &[&str] = &[WIDE, EMOJI];

    pub fn font(name: &str) -> Option<(&'static [u8], u32)> {
        if name == EMOJI {
            return Some((super::emoji(), 0));
        }
        static EGUI: std::sync::LazyLock<egui::FontDefinitions> = std::sync::LazyLock::new(egui::FontDefinitions::default);
        let egui: &'static egui::FontDefinitions = &EGUI;
        Some(((*egui.font_data.get(name)?.font).as_ref(), 0))
    }
}

/// The font files for a family, most used first, and which font in them.
pub fn family_files(id: i64) -> Vec<fonts::Data> {
    if let Some(d) = fonts::data(id) {
        return vec![d];
    }
    let files = match id {
        1 => VIRGIL.to_vec(),
        // the computer's fonts can't be had in a browser: the nearest ones that come along
        2 | 9 => NUNITO.to_vec(),
        3 => COMIC_SHANNS.to_vec(),
        6 | 10 => NUNITO.to_vec(),
        7 => LILITA.to_vec(),
        8 => COMIC_SHANNS.to_vec(),
        _ => EXCALIFONT.to_vec(),
    };
    files.into_iter().map(|f| (file(f), 0)).collect()
}

/// Font metrics as listed in the web app: (ascender, descender, line height), in ems.
fn metrics(id: i64) -> (f64, f64, f64) {
    if let Some(m) = fonts::metrics(id) {
        return m;
    }
    match id {
        6 => (1.011, -0.353, 1.25),
        7 => (0.923, -0.220, 1.15),
        8 => (0.750, -0.250, 1.25),
        2 => (1577.0 / 2048.0, -471.0 / 2048.0, 1.15),
        3 => (1900.0 / 2048.0, -480.0 / 2048.0, 1.2),
        9 => (1854.0 / 2048.0, -434.0 / 2048.0, 1.15),
        10 => (1021.0 / 2048.0, -287.0 / 2048.0, 1.25),
        _ => (0.886, -0.374, 1.25),
    }
}

pub fn default_line_height(id: i64) -> f64 {
    metrics(id).2
}

type Face = rustybuzz::Face<'static>;

#[derive(Default)]
struct Fonts {
    families: HashMap<i64, Vec<Rc<Face>>>,
    fallbacks: Vec<Option<Option<Rc<Face>>>>,
    lines: HashMap<(i64, Option<bool>, String), Rc<Line>>,
    /// What the ones with names were like when these were made.
    changes: u64,
}

struct Glyph {
    face: Rc<Face>,
    id: u16,
    x: f64,
    y: f64,
    scale: f64,
}

/// A shaped line, in ems.
struct Line {
    glyphs: Vec<Glyph>,
    width: f64,
    places: Vec<Place>,
    rtl: bool,
}

/// Where a character of a line stands. One that belongs to the character before it has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub left: f64,
    pub right: f64,
    /// Whether what comes next is to the left of it.
    pub rtl: bool,
}

thread_local! {
    static STATE: RefCell<Fonts> = RefCell::default();
}

impl Fonts {
    fn family(&mut self, id: i64) -> Vec<Rc<Face>> {
        self.families
            .entry(id)
            .or_insert_with(|| {
                family_files(id)
                    .into_iter()
                    .filter_map(|(b, i)| Face::from_slice(b, i))
                    .map(Rc::new)
                    .collect()
            })
            .clone()
    }

    /// The font for a character, which may have to be shown as an emoji.
    fn face_for(&mut self, family: &[Rc<Face>], c: char, emoji: bool) -> Rc<Face> {
        if let Some(f) = family.iter().find(|f| f.glyph_index(c).is_some_and(|g| g.0 != 0)).filter(|_| !emoji) {
            return f.clone();
        }
        self.fallbacks.resize(system::FALLBACKS.len(), None);
        // others have a few emoji too, which wouldn't go together
        let first = system::FALLBACKS.iter().position(|n| emoji && *n == system::EMOJI);
        for i in first.into_iter().chain(0..system::FALLBACKS.len()) {
            let name = system::FALLBACKS[i];
            let slot = self.fallbacks[i].get_or_insert_with(|| {
                system::font(name).and_then(|(b, i)| Face::from_slice(b, i)).map(Rc::new)
            });
            if let Some(f) = slot.as_ref().filter(|f| f.glyph_index(c).is_some()) {
                return f.clone();
            }
        }
        family[0].clone()
    }

    /// `rtl` is the direction the line is read in, which is otherwise that of its first letter.
    fn line(&mut self, id: i64, text: &str, rtl: Option<bool>) -> Rc<Line> {
        let changes = fonts::changes();
        if self.changes != changes {
            self.changes = changes;
            self.families.retain(|id, _| *id < fonts::FIRST);
            self.lines.retain(|(id, ..), _| *id < fonts::FIRST);
        }
        let key = (id, rtl, text.to_string());
        if let Some(l) = self.lines.get(&key) {
            return l.clone();
        }
        if self.lines.len() > 4000 {
            self.lines.clear();
        }
        let l = Rc::new(self.shape(id, text, rtl));
        self.lines.insert(key, l.clone());
        l
    }

    fn shape(&mut self, id: i64, text: &str, rtl: Option<bool>) -> Line {
        let family = self.family(id);
        let source = text;
        let text = text.replace('\t', TAB);
        let bidi = unicode_bidi::BidiInfo::new(&text, rtl.map(|r| if r { Level::rtl() } else { Level::ltr() }));
        let rtl = bidi.paragraphs.first().map_or(rtl == Some(true), |p| p.level.is_rtl());
        let mut out = Line { glyphs: vec![], width: 0.0, places: vec![], rtl };
        // by the byte each character starts at
        let mut places = vec![Place::default(); text.len()];
        for para in &bidi.paragraphs {
            let (levels, runs) = bidi.visual_runs(para, para.range.clone());
            for run in runs {
                let rtl = levels[run.start].is_rtl();
                // split the run wherever another font has to step in
                let mut parts: Vec<(Rc<Face>, String)> = vec![];
                let mut end = run.end;
                let mut start = run.start;
                let mut before = ' ';
                let mut chars = text[run].chars().peekable();
                while let Some(c) = chars.next() {
                    // marks in the text say what's an emoji among older characters: ❤ and ❤️, 1 and 1️⃣
                    let marked = chars.peek() == Some(&'\u{fe0f}') || (before == '\u{200d}' && matches!(c, '\u{2600}'..='\u{27bf}'));
                    let emoji = !system::EMOJI.is_empty() && (('\u{1f000}'..'\u{20000}').contains(&c) || marked);
                    before = c;
                    let joins = matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0f}' | '\u{20e3}' | '\u{e0020}'..='\u{e007f}');
                    match parts.last_mut() {
                        Some((_, s)) if joins => s.push(c),
                        // a space too, if the font has one
                        Some((f, s)) if c.is_whitespace() && f.glyph_index(c).is_some() => s.push(c),
                        last => {
                            let face = self.face_for(&family, c, emoji);
                            match last {
                                Some((f, s)) if Rc::ptr_eq(f, &face) => s.push(c),
                                _ => parts.push((face, c.into())),
                            }
                        }
                    }
                }
                if rtl {
                    parts.reverse();
                }
                for (face, s) in parts {
                    let at = if rtl { end - s.len() } else { start };
                    (start, end) = (start + s.len(), at);
                    let mut clusters: BTreeMap<usize, (f64, f64)> = BTreeMap::new();
                    let mut buf = UnicodeBuffer::new();
                    buf.push_str(&s);
                    buf.guess_segment_properties();
                    buf.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
                    let shaped = rustybuzz::shape(&face, &[], buf);
                    let scale = 1.0 / face.units_per_em() as f64;
                    for (g, p) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                        out.glyphs.push(Glyph {
                            face: face.clone(),
                            id: g.glyph_id as u16,
                            x: out.width + p.x_offset as f64 * scale,
                            y: -p.y_offset as f64 * scale,
                            scale,
                        });
                        let left = out.width;
                        out.width += p.x_advance as f64 * scale;
                        clusters.entry(g.cluster as usize).or_insert((left, 0.0)).1 = out.width;
                    }
                    let ends: Vec<usize> = clusters.keys().skip(1).copied().chain([s.len()]).collect();
                    for ((from, (left, right)), to) in clusters.into_iter().zip(ends) {
                        // several letters can be one glyph
                        let letters = s[from..to].graphemes(true).count().max(1) as f64;
                        let after = |n: usize| {
                            let part = (right - left) * n as f64 / letters;
                            if rtl { right - part } else { left + part }
                        };
                        for (n, (i, letter)) in s[from..to].grapheme_indices(true).enumerate() {
                            let (a, b) = (after(n), after(n + 1));
                            for (j, _) in letter.char_indices() {
                                let a = if j == 0 { a } else { b };
                                places[at + from + i + j] = Place { left: a.min(b), right: a.max(b), rtl };
                            }
                        }
                    }
                }
            }
        }
        let mut at = 0;
        for c in source.chars() {
            let len = if c == '\t' { TAB.len() } else { c.len_utf8() };
            let (a, b) = (places[at], places[at + if c == '\t' { len - 1 } else { 0 }]);
            out.places.push(Place { left: a.left.min(b.left), right: a.right.max(b.right), rtl: a.rtl });
            at += len;
        }
        out
    }
}

pub fn line_width(font: i64, size: f64, text: &str) -> f64 {
    STATE.with_borrow_mut(|f| f.line(font, text, None).width) * size
}

/// Where the characters of a line stand, and whether it's read from right to left.
pub fn places(font: i64, size: f64, line: &str, rtl: Option<bool>) -> (Vec<Place>, bool) {
    let l = STATE.with_borrow_mut(|f| f.line(font, line, rtl));
    (l.places.iter().map(|p| Place { left: p.left * size, right: p.right * size, ..*p }).collect(), l.rtl)
}

/// Width and height of text that may span lines.
pub fn measure(font: i64, size: f64, line_height: f64, text: &str) -> (f64, f64) {
    let w = text.split('\n').map(|l| line_width(font, size, l)).fold(0.0, f64::max);
    (w, text.split('\n').count() as f64 * size * line_height)
}

/// Breaks text so that no line is wider than `max`. Explicit breaks are kept.
pub fn wrap(font: i64, size: f64, text: &str, max: f64) -> String {
    let width = |s: &str| line_width(font, size, s);
    let mut out: Vec<String> = vec![];
    for line in text.split('\n') {
        if width(line) <= max {
            out.push(line.into());
            continue;
        }
        let mut cur = String::new();
        for word in words(line) {
            let candidate = format!("{cur}{word}");
            if width(candidate.trim_end()) <= max {
                cur = candidate;
                continue;
            }
            if !cur.trim().is_empty() {
                out.push(cur.trim_end().into());
            }
            cur = String::new();
            if word.trim().is_empty() {
                continue;
            }
            // a word wider than the line is broken anywhere
            for c in word.chars() {
                cur.push(c);
                if cur.chars().count() > 1 && width(cur.trim_end()) > max {
                    cur.pop();
                    out.push(std::mem::take(&mut cur));
                    cur.push(c);
                }
            }
        }
        out.push(cur.trim_end().into());
    }
    out.join("\n")
}

/// Splits into pieces a line may break after: words, runs of spaces, CJK characters.
fn words(line: &str) -> Vec<String> {
    let cjk = |c: char| matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef | 0x20000..=0x3ffff);
    let mut out: Vec<String> = vec![];
    let mut prev: Option<char> = None;
    for c in line.chars() {
        let new = match prev {
            None => true,
            Some(p) => p.is_whitespace() != c.is_whitespace() || cjk(c) || cjk(p) || p == '-',
        };
        match out.last_mut() {
            Some(w) if !new => w.push(c),
            _ => out.push(c.into()),
        }
        prev = Some(c);
    }
    out
}

/// Whether a line is read from right to left, if nothing else was chosen.
pub fn is_rtl(line: &str) -> bool {
    unicode_bidi::BidiInfo::new(line, None).paragraphs.first().is_some_and(|p| p.level.is_rtl())
}

/// Whether a text is read from right to left, by its first letter.
pub fn starts_rtl(text: &str) -> bool {
    text.chars()
        .find_map(|c| match unicode_bidi::bidi_class(c) {
            BidiClass::L => Some(false),
            BidiClass::R | BidiClass::AL => Some(true),
            _ => None,
        })
        .unwrap_or(false)
}

/// Whether a text has anything that's read from right to left.
pub fn has_rtl(text: &str) -> bool {
    !text.is_ascii() && unicode_bidi::BidiInfo::new(text, None).has_rtl()
}

/// Distance from the top of a line to its baseline.
pub fn baseline(font: i64, size: f64, line_height: f64) -> f64 {
    let (asc, desc, _) = metrics(font);
    let gap = (size * line_height - size * asc + size * desc) / 2.0;
    size * asc + gap
}

struct Pen<'a> {
    out: &'a mut Vec<PathOp>,
    x: f64,
    y: f64,
    k: f64,
}

impl Pen<'_> {
    fn p(&self, x: f32, y: f32) -> [f64; 2] {
        [self.x + x as f64 * self.k, self.y - y as f64 * self.k]
    }
}

impl ttf_parser::OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.out.push(PathOp::M(self.p(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.out.push(PathOp::L(self.p(x, y)));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.out.push(PathOp::Q(self.p(x1, y1), self.p(x, y)));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.out.push(PathOp::C(self.p(x1, y1), self.p(x2, y2), self.p(x, y)));
    }
    fn close(&mut self) {
        self.out.push(PathOp::Z);
    }
}

/// The outlines of a block of text of the given width, its top left at the origin.
pub fn outlines(font: i64, size: f64, line_height: f64, text: &str, align: &str, width: f64) -> Vec<PathOp> {
    outlines_read(font, size, line_height, text, align, width, None)
}

/// The same for a text that's read from right to left or not, whatever letters it has.
pub fn outlines_read(font: i64, size: f64, line_height: f64, text: &str, align: &str, width: f64, rtl: Option<bool>) -> Vec<PathOp> {
    let mut out = vec![];
    let base = baseline(font, size, line_height);
    STATE.with_borrow_mut(|f| {
        for (i, l) in text.split('\n').enumerate() {
            let line = f.line(font, l, rtl);
            let left = match align {
                "center" => (width - line.width * size) / 2.0,
                "right" => width - line.width * size,
                _ => 0.0,
            };
            let y = i as f64 * size * line_height + base;
            for g in &line.glyphs {
                let mut pen = Pen {
                    out: &mut out,
                    x: left + g.x * size,
                    y: y + g.y * size,
                    k: g.scale * size,
                };
                g.face.outline_glyph(ttf_parser::GlyphId(g.id), &mut pen);
            }
        }
    });
    out
}

/// The outlines of a line in just this font from where it stands on, and its width, if the font has
/// all that's in it.
pub fn one_line(face: &rustybuzz::Face, text: &str, size: f64) -> Option<(Vec<PathOp>, f64)> {
    let mut buf = UnicodeBuffer::new();
    buf.push_str(text);
    buf.guess_segment_properties();
    let shaped = rustybuzz::shape(face, &[], buf);
    let k = size / face.units_per_em() as f64;
    let (mut out, mut x) = (vec![], 0.0);
    for (g, p) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
        if g.glyph_id == 0 {
            return None;
        }
        let mut pen = Pen { out: &mut out, x: x + p.x_offset as f64 * k, y: -p.y_offset as f64 * k, k };
        face.outline_glyph(ttf_parser::GlyphId(g.glyph_id as u16), &mut pen);
        x += p.x_advance as f64 * k;
    }
    Some((out, x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_fits_and_keeps_every_word() {
        let text = "the quick brown fox jumps over the lazy dog\nand averyveryverylongunbrokenword";
        for max in [40.0, 90.0, 200.0] {
            let w = wrap(5, 20.0, text, max);
            for l in w.split('\n') {
                assert!(line_width(5, 20.0, l) <= max, "{l:?} is too wide for {max}");
            }
            let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            assert_eq!(strip(&w), strip(text));
        }
        assert_eq!(wrap(5, 20.0, "short", 500.0), "short");
    }

    /// Several characters can be one emoji.
    #[cfg(not(windows))]
    #[test]
    fn emoji_are_whole() {
        let one = line_width(5, 20.0, "🙂");
        for s in ["🫠", "👩\u{200d}💻", "👨\u{200d}👩\u{200d}👧\u{200d}👦", "👍🏽", "❤\u{fe0f}", "❤\u{fe0f}\u{200d}🔥", "🏃\u{200d}♀\u{fe0f}", "🇫🇷", "1\u{fe0f}\u{20e3}"] {
            assert!(STATE.with_borrow_mut(|f| f.line(5, s, None).glyphs.iter().all(|g| g.id != 0)), "{s}");
            assert_eq!(line_width(5, 20.0, s), one, "{s}");
        }
        // without the mark it's a character like others
        assert!(line_width(5, 20.0, "1") < one / 2.0);
    }

    /// The fonts are in parts, and not all of them have a space. (Latin, Greek and Cyrillic: there are no
    /// fonts of the computer for others.)
    #[test]
    fn spaces_are_never_boxes() {
        for font in [1, 2, 3, 5, 6, 7, 8] {
            for s in ["A cell", "Привет мир", "zażółć gęślą ł a", "Ελλάδα και"] {
                let l = STATE.with_borrow_mut(|f| f.line(font, s, None));
                let bad: Vec<_> = s.chars().zip(&l.glyphs).filter(|(_, g)| g.id == 0).map(|p| p.0).collect();
                assert!(bad.is_empty(), "{font} {s}: {bad:?}");
            }
        }
    }

    /// Each letter is after the one before it in the direction it's read in, and has its own place.
    #[test]
    fn letters_have_places() {
        let near = |a: f64, b: f64| (a - b).abs() < 0.001;
        for font in [1, 5, 6] {
            for s in ["Hello world", "مرحبا بالعالم", "السلام", "a\tb", "שלום 12"] {
                let (p, rtl) = places(font, 20.0, s, None);
                assert_eq!((p.len(), rtl), (s.chars().count(), starts_rtl(s)), "{s}");
                assert!(p.iter().all(|p| p.right > p.left), "{s}: {p:?}");
                let (first, last) = (p[0], p[p.len() - 1]);
                if !s.contains('1') {
                    let (a, b) = if rtl { (last.left, first.right) } else { (first.left, last.right) };
                    assert!(near(a, 0.0) && near(b, line_width(font, 20.0, s)), "{s}");
                    assert!(p.windows(2).all(|w| if rtl { near(w[1].right, w[0].left) } else { near(w[0].right, w[1].left) }), "{s}: {p:?}");
                }
            }
        }
        // the same letters read the other way: the words change places, and the letters in them don't
        let s = "WhatsApp رسالة.";
        let ((a, l), (b, r)) = (places(5, 20.0, s, Some(false)), places(5, 20.0, s, Some(true)));
        assert!(!l && r && a[0].left == 0.0 && b[14].left == 0.0);
        assert!(a[0].left < a[7].left && b[0].left < b[7].left && a[7].left < a[9].left && b[0].left > b[9].left);
        // a mark is part of the letter before it
        let p = places(5, 20.0, "بَب", None).0;
        assert!(near(p[1].left, p[1].right) && near(p[1].left, p[0].left) && p[2].right > p[2].left, "{p:?}");
    }
}
