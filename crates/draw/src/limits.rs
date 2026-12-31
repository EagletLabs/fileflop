//! What a drawing may hold for this editor to draw it. A file from anywhere can have numbers that would use up
//! the browser's memory or keep it busy for minutes, so these are checked when it is read and after every change.
//! Outside them it isn't opened (or the change is taken back): its values are never altered.

use crate::model::{Element, Files, Kind, Scene};
use base64::Engine;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub const ELEMENTS: usize = 50_000;
/// How far from the origin, and how large.
pub const PLACE: f64 = 1e7;
pub const SIZE: f64 = 100_000.0;
pub const POINTS: usize = 10_000;
/// Points of all lines and arrows together (their fills are slow to work out), and of all freehand strokes (a
/// written page is a few thousand).
pub const ALL_POINTS: usize = 60_000;
pub const ALL_DRAWN_POINTS: usize = 250_000;
/// Bytes of the words of one element, and of all of them.
pub const TEXT: usize = 20_000;
pub const ALL_TEXT: usize = 200_000;
pub const STROKE_WIDTH: f64 = 100.0;
pub const ROUGHNESS: f64 = 10.0;
pub const FONT_SIZE: f64 = 2_000.0;
/// Hatch lines (or the pieces an outline cuts them into) and dashes, all together.
pub const STROKES: f64 = 500_000.0;
/// How long the hatch lines of a drawing may be, all together: drawing them takes time by their length.
pub const HATCH_LENGTH: f64 = 2e8;
/// Hatch lines one fill is drawn with at most, and pieces they are cut into by its outline: further apart beyond
/// either.
pub const HATCH_LINES: f64 = 1_000.0;
pub const HATCH_PIECES: f64 = 200_000.0;
/// Bytes beyond which a file is saved without indenting.
pub const INDENTED: usize = 8_000_000;
/// Pixels of one picture, and of all that are kept decoded.
pub const PICTURE: u64 = 64_000_000;
pub const ALL_PICTURES: u64 = 120_000_000;
/// Pixels of a picture made of the drawing.
pub const RENDERED: u64 = 40_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Over {
    Elements,
    Place,
    Points,
    Text,
    Style,
    Fill,
    Pictures,
}

impl Over {
    pub fn said(self) -> &'static str {
        use crate::lang::plain;
        match self {
            Over::Elements => plain("app.limit_elements", "Too many elements for one drawing."),
            Over::Place => plain("app.limit_place", "A shape is too large or too far away."),
            Over::Points => plain("app.limit_points", "Too many points in the lines."),
            Over::Text => plain("app.limit_text", "Too much text for one drawing."),
            Over::Style => plain("app.limit_style", "A line width, roughness or font size is out of range."),
            Over::Fill => plain("app.limit_fill", "Too much hatching or dashing to draw."),
            Over::Pictures => plain("app.limit_pictures", "The pictures have too many pixels."),
        }
    }
}

fn within(v: f64, least: f64, most: f64) -> bool {
    // (false for what isn't a number)
    v >= least && v <= most
}

/// How many hatch lines (or pieces of them) and dashes this one takes, and how long its hatch lines are together.
fn strokes(e: &Element) -> (f64, f64) {
    let (mut w, mut h) = (e.width.abs(), e.height.abs());
    let mut outline = 2.0 * (w + h);
    if let Some(first) = e.points.first() {
        let (mut min, mut max) = (*first, *first);
        for p in &e.points {
            min = [min[0].min(p[0]), min[1].min(p[1])];
            max = [max[0].max(p[0]), max[1].max(p[1])];
        }
        (w, h) = (max[0] - min[0], max[1] - min[1]);
        outline = e.points.windows(2).map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1])).sum();
    }
    let (mut n, mut length) = (0.0, 0.0);
    if !crate::color::is_transparent(&e.background_color) && e.fill_style != "solid" {
        let gap = (e.stroke_width * 4.0).max(0.1);
        // (as rough.rs spaces them; the lines lie across the shape at an angle)
        let spacing = gap.max((w + h) * 0.75 / HATCH_LINES);
        let ways = if matches!(e.fill_style.as_str(), "cross-hatch" | "zigzag") { 2.0 } else { 1.0 };
        // an outline that goes back and forth cuts each line many times (0.64: the mean of |sin|)
        let pieces = (outline * 0.64 / spacing / 2.0).min(HATCH_PIECES);
        n += ((w + h) / spacing).min(HATCH_LINES).max(pieces) * ways;
        length += w * h / spacing * ways;
    }
    if e.stroke_style != "solid" {
        n += outline / 16.0;
    }
    (n, length)
}

fn element(e: &Element) -> Result<(), Over> {
    let place = |v: f64| within(v, -PLACE, PLACE);
    let size = |v: f64| within(v, -SIZE, SIZE);
    if !(place(e.x) && place(e.y) && size(e.width) && size(e.height) && within(e.angle, -1e6, 1e6)) {
        return Err(Over::Place);
    }
    if e.points.len() > POINTS || e.pressures.len() > POINTS {
        return Err(Over::Points);
    }
    if !e.points.iter().all(|p| size(p[0]) && size(p[1])) {
        return Err(Over::Place);
    }
    if e.arc.as_ref().is_some_and(|a| !(within(a.start, -1e4, 1e4) && within(a.sweep, -1e4, 1e4))) {
        return Err(Over::Place);
    }
    if e.roundness.as_ref().and_then(|r| r.value).is_some_and(|v| !size(v)) {
        return Err(Over::Style);
    }
    let font = |v: Option<f64>| v.is_none_or(|v| within(v, 0.0, FONT_SIZE));
    let extra = |key: &str| e.extra.get(key).and_then(serde_json::Value::as_f64);
    if !(within(e.stroke_width, 0.0, STROKE_WIDTH)
        && within(e.roughness, 0.0, ROUGHNESS)
        && font(e.font_size)
        && font(extra("baseFontSize"))
        && e.line_height.is_none_or(|v| within(v, 0.0, 20.0)))
    {
        return Err(Over::Style);
    }
    if extra("baseHeight").is_some_and(|v| !size(v)) {
        return Err(Over::Place);
    }
    let words = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    if words(&e.text).max(words(&e.original_text)).max(words(&e.name)) > TEXT {
        return Err(Over::Text);
    }
    Ok(())
}

pub fn check(scene: &Scene) -> Result<(), Over> {
    if scene.elements.len() > ELEMENTS {
        return Err(Over::Elements);
    }
    let (mut points, mut drawn, mut text, mut lines, mut length) = (0, 0, 0, 0.0, 0.0);
    for e in &scene.elements {
        element(e)?;
        if e.kind == Kind::Freedraw {
            drawn += e.points.len();
        } else {
            points += e.points.len();
        }
        text += e.text.as_ref().map_or(0, String::len);
        let (n, l) = strokes(e);
        lines += n;
        length += l;
    }
    if points > ALL_POINTS || drawn > ALL_DRAWN_POINTS {
        return Err(Over::Points);
    }
    if text > ALL_TEXT {
        return Err(Over::Text);
    }
    if lines > STROKES || length > HATCH_LENGTH {
        return Err(Over::Fill);
    }
    pictures(scene.elements.iter().filter_map(|e| e.file_id.as_deref()), &scene.files)
}

/// The pictures that are shown, by their ids: each one, and all together.
pub fn pictures<'a>(shown: impl Iterator<Item = &'a str>, files: &Files) -> Result<(), Over> {
    let mut all = 0u64;
    for id in shown.collect::<HashSet<_>>() {
        let Some(file) = files.get(id) else { continue };
        let pixels = picture_pixels(id, &file.data_url, file.mime_type.contains("svg"));
        all = all.saturating_add(pixels);
        if pixels > PICTURE || all > ALL_PICTURES {
            return Err(Over::Pictures);
        }
    }
    Ok(())
}

/// The pixels that a picture's header says it has; 0 for what isn't a picture (and then isn't decoded either).
pub fn pixels_of(bytes: &[u8]) -> u64 {
    // A PNG says it in its first bytes. (Asked in the page, the library gives up on a size whose bytes don't fit
    // in 32 bits.)
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && bytes.get(12..16) == Some(b"IHDR")
        && let (Some(w), Some(h)) = (bytes.get(16..20), bytes.get(20..24))
    {
        let n = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64;
        return n(w) * n(h);
    }
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .map_or(0, |(w, h)| w as u64 * h as u64)
}

fn picture_pixels(id: &str, data_url: &str, svg: bool) -> u64 {
    thread_local! {
        // by id and length: asked again after every change
        static SEEN: RefCell<HashMap<(String, usize), u64>> = RefCell::default();
    }
    let key = (id.to_string(), data_url.len());
    if let Some(n) = SEEN.with_borrow(|s| s.get(&key).copied()) {
        return n;
    }
    let bytes = data_url.split_once(',').and_then(|(head, body)| {
        if head.ends_with(";base64") { base64::engine::general_purpose::STANDARD.decode(body.trim()).ok() } else { Some(body.as_bytes().to_vec()) }
    });
    let n = bytes.map_or(0, |b| if svg { crate::raster::svg_pixels(&b) } else { pixels_of(&b) });
    SEEN.with_borrow_mut(|s| s.insert(key, n));
    n
}
