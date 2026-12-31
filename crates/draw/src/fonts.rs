//! Fonts that drawings have by name, which are those of this computer. Those that come
//! with the program have numbers in files, as in the original. Here each of them has one as well,
//! as long as the program runs.

use crate::text;
use rustybuzz::ttf_parser;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

/// The numbers of fonts with names start here, which is far above those in files.
pub const FIRST: i64 = 1 << 40;

/// Where fonts come from is before their name in files, as in "google:Kalam". The original wants
/// an address the wrong way around for all but Google's. It's in drawings, so it has to stay.
const OURS: &str = "io.github.venom-a.fonts";
const GOOGLE: &str = "google";

/// Google's fonts that the original has: how far they go up and down, in ems.
const GOOGLES: [(&str, f64, f64); 9] = [
    ("Kalam", 1.063, -0.531),
    ("Patrick Hand", 1.042, -0.312),
    ("Pacifico", 1.303, -0.453),
    ("Open Sans", 2189.0 / 2048.0, -600.0 / 2048.0),
    ("Literata", 1.177, -0.308),
    ("Fira Mono", 0.935, -0.265),
    ("Bevan", 2366.0 / 2048.0, -925.0 / 2048.0),
    ("Zen Maru Gothic", 1.160, -0.288),
    ("Gowun Dodum", 1.160, -0.288),
];

/// A font's file, and which one in it.
pub type Data = (&'static [u8], u32);

#[derive(Clone, Copy)]
struct Found {
    data: Data,
    /// Ascender, descender and line height in ems.
    metrics: (f64, f64, f64),
}

struct Known {
    family: String,
    /// Nothing until it's looked for.
    found: Option<Option<Found>>,
}

#[derive(Default)]
struct Fonts {
    known: Vec<Known>,
    numbers: HashMap<String, i64>,
}

static FONTS: LazyLock<RwLock<Fonts>> = LazyLock::new(RwLock::default);
static CHANGES: AtomicU64 = AtomicU64::new(0);
/// Goes up whenever a font may look different from before.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

fn name_in(family: &str) -> Option<&str> {
    family.split_once(':').filter(|(from, name)| !from.is_empty() && !name.is_empty()).map(|p| p.1)
}

/// What a font with this name is called in drawings.
pub fn family_of(name: &str) -> String {
    let from = if GOOGLES.iter().any(|g| g.0 == name) { GOOGLE } else { OURS };
    format!("{from}:{name}")
}

/// The number of a font from a drawing.
pub fn number(family: &Value) -> Option<i64> {
    let Some(family) = family.as_str() else { return family.as_i64().filter(|i| *i < FIRST) };
    name_in(family)?;
    let fonts = &*FONTS;
    if let Some(i) = fonts.read().expect("not poisoned").numbers.get(family) {
        return Some(*i);
    }
    let mut f = fonts.write().expect("not poisoned");
    let next = FIRST + f.known.len() as i64;
    let i = *f.numbers.entry(family.into()).or_insert(next);
    if i == next {
        f.known.push(Known { family: family.into(), found: None });
    }
    Some(i)
}

fn family(font: i64) -> Option<String> {
    let i = usize::try_from(font.checked_sub(FIRST)?).ok()?;
    FONTS.read().expect("not poisoned").known.get(i).map(|k| k.family.clone())
}

/// How drawings have it.
pub fn value(font: i64) -> Value {
    family(font).map_or(json!(font), Value::String)
}

/// What it's called.
pub fn name(font: i64) -> Option<String> {
    if let Some(f) = text::FONTS.iter().find(|f| f.0 == font) {
        return Some(f.1.into());
    }
    name_in(&family(font)?).map(Into::into)
}

fn found(font: i64) -> Option<Found> {
    let i = usize::try_from(font.checked_sub(FIRST)?).ok()?;
    // there are no fonts of the computer in a browser, so none with a name is ever found
    let _ = i;
    None
}

pub fn data(font: i64) -> Option<Data> {
    found(font).map(|f| f.data)
}

pub fn metrics(font: i64) -> Option<(f64, f64, f64)> {
    found(font).map(|f| f.metrics)
}

/// Whether it's one this computer doesn't have.
pub fn is_missing(font: i64) -> bool {
    font >= FIRST && data(font).is_none()
}

