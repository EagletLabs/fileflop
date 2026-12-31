//! Loading and saving. `fixtures/every-kind.excalidraw` was written by Excalidraw RS itself (its desktop
//! library): one of each kind of element, an arrow bound to two shapes, words in a shape and a picture.

use crate::*;
use serde_json::Value;

const EVERY_KIND: &str = include_str!("../fixtures/every-kind.excalidraw");

fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn a_round_trip_keeps_every_element() {
    let mut d = Drawing::open(EVERY_KIND, true).unwrap();
    assert!(!d.is_partial() && d.may_edit() && !d.is_changed());
    let saved = d.save();
    let (before, after) = (json(EVERY_KIND), json(&saved));
    assert_eq!(after["type"], "excalidraw");
    let elements = before["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 12);
    for (a, b) in elements.iter().zip(after["elements"].as_array().unwrap()) {
        assert_eq!(a, b);
    }
    assert_eq!(after["elements"].as_array().unwrap().len(), elements.len());
    assert_eq!(after["files"], before["files"]);
    assert_eq!(after["files"].as_object().unwrap().len(), 1);
    assert_eq!(after["appState"], before["appState"]);
    // and once more
    assert_eq!(Drawing::open(&saved, true).unwrap().save(), saved);
}

/// What other programs add to a file stays on its elements.
#[test]
fn fields_it_does_not_know_are_kept() {
    let text = r#"{"type":"excalidraw","version":2,"elements":[
        {"id":"a","type":"rectangle","x":1,"y":2,"width":3,"height":4,"customData":{"mine":[1,2]},"somethingNew":true}
    ],"appState":{},"files":{}}"#;
    let saved = json(&Drawing::open(text, true).unwrap().save());
    assert_eq!(saved["elements"][0]["customData"], serde_json::json!({"mine": [1, 2]}));
    assert_eq!(saved["elements"][0]["somethingNew"], true);
}

#[test]
fn a_new_drawing_and_an_empty_file_are_empty_drawings() {
    for text in ["", "  \n", EMPTY] {
        let mut d = Drawing::open(text, true).unwrap();
        let saved = json(&d.save());
        assert_eq!((saved["type"].as_str(), saved["elements"].as_array().map(Vec::len)), (Some("excalidraw"), Some(0)));
    }
}

#[test]
fn other_files_are_not_drawings() {
    for text in ["hello", "{}", r#"{"type":"excalidrawlib"}"#, "[1]"] {
        assert!(Drawing::open(text, true).is_err(), "{text}");
    }
}

/// Saving would drop what can't be read, so such a file is only looked at.
#[test]
fn a_file_that_would_lose_elements_is_only_looked_at() {
    let two = r#"{"type":"excalidraw","elements":[{"id":"a","type":"rectangle"},{"id":"a","type":"ellipse"}]}"#;
    let d = Drawing::open(two, true).unwrap();
    assert!(d.is_partial() && !d.may_edit() && !d.is_changed());
}

#[test]
fn someone_who_may_only_look_changes_nothing() {
    let mut d = Drawing::open(EVERY_KIND, false).unwrap();
    d.paste("some words", false);
    assert!(!d.may_edit() && !d.is_changed());
    assert_eq!(json(&d.save())["elements"], json(EVERY_KIND)["elements"]);
}

#[test]
fn what_changes_while_a_save_is_under_way_is_still_unsaved() {
    let mut d = Drawing::open("", true).unwrap();
    d.paste("first", true);
    assert!(d.is_changed());
    let _ = d.save();
    d.paste("second", true);
    d.saved();
    assert!(d.is_changed());
    let _ = d.save();
    d.saved();
    assert!(!d.is_changed());
}
