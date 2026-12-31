//! What is on each frame, for pictures of the drawing. (From Excalidraw RS's `present.rs`: only these.)

use crate::geom::*;
use crate::model::*;
use crate::shape;
use std::cmp::Ordering;
use std::sync::Arc;

/// The frames of a drawing in the order they're shown: as they were put, then the others from
/// top to bottom, those beside each other from left to right.
pub fn slides(elements: &[Arc<Element>]) -> Vec<Arc<Element>> {
    let mut left: Vec<_> = elements.iter().filter(|e| e.kind == Kind::Frame).cloned().collect();
    left.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut all: Vec<Arc<Element>> = vec![];
    while !left.is_empty() {
        // beside the topmost one is what has its middle at its height
        let (top, bottom) = (left[0].y, left[0].y + left[0].height);
        let (mut row, rest): (Vec<_>, Vec<_>) =
            left.into_iter().partition(|e| e.y == top || (top..bottom).contains(&(e.y + e.height / 2.0)));
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        all.extend(row);
        left = rest;
    }
    all.sort_by(|a, b| match (place(a), place(b)) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
    all
}

/// What's on a slide: all that's in the frame, or lies in it without being in another one.
pub fn contents(elements: &[Arc<Element>], frame: &Element) -> Vec<Arc<Element>> {
    let area = shape::unrotated_bounds(frame);
    let shown = |e: &&Arc<Element>| match &e.frame_id {
        Some(f) => *f == frame.id,
        None => e.kind != Kind::Frame && shape::scene_bounds(e).intersects(&area),
    };
    elements.iter().filter(shown).cloned().collect()
}

/// The place in the order a frame was given.
fn place(e: &Element) -> Option<f64> {
    e.custom("slide")?.as_f64()
}
