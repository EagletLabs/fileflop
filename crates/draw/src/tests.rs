//! Loading and saving. `fixtures/every-kind.excalidraw` was written by Excalidraw RS itself (its desktop
//! library): one of each kind of element, an arrow bound to two shapes, words in a shape and a picture.

use crate::*;
use crate::geom::Pt;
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

// ───────── files that would crash or hang the page ─────────

fn colors() -> Colors {
    let c = egui::Color32::GRAY;
    Colors { dark: false, panel: c, text: egui::Color32::BLACK, subtle: c, hover: c, border: c, accent: c }
}

/// Frames of the editor as the page runs them.
fn show(ctx: &egui::Context, d: &mut Drawing, events: Vec<egui::Event>) -> Vec<Out> {
    let mut out = vec![];
    for events in [vec![], events, vec![], vec![]] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut shown = ctx.run_ui(input, |ui| out.extend(d.show(ui, colors())));
        shown.textures_delta.clear();
    }
    out
}

/// Refused with a reason, or opened and drawn; either way quickly.
fn safe(name: &str, text: &str) -> bool {
    let started = std::time::Instant::now();
    let opened = match Drawing::open(text, true) {
        Ok(mut d) => {
            show(&egui::Context::default(), &mut d, vec![]);
            true
        }
        Err(e) => {
            assert!(!e.0.is_empty());
            false
        }
    };
    // (a test build, which is many times slower than the page's)
    assert!(started.elapsed().as_secs() < 30, "{name} took {:?}", started.elapsed());
    opened
}

fn with(extra: Value) -> Value {
    let mut e = serde_json::json!({"type": "rectangle", "x": 100, "y": 100, "width": 200, "height": 100,
        "backgroundColor": "#ffc9c9", "fillStyle": "hachure", "strokeWidth": 2, "seed": 1});
    for (k, v) in extra.as_object().unwrap() {
        e[k] = v.clone();
    }
    e
}

fn file_of(elements: Vec<Value>, files: Value) -> String {
    serde_json::json!({"type": "excalidraw", "version": 2, "elements": elements, "files": files}).to_string()
}

fn png(w: u32, h: u32) -> String {
    use base64::Engine;
    let mut out = std::io::Cursor::new(vec![]);
    image::GrayImage::new(w, h).write_to(&mut out, image::ImageFormat::Png).unwrap();
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(out.get_ref()))
}

#[test]
fn files_that_would_crash_or_hang_the_page_are_refused() {
    use serde_json::json;
    let one = |name: &str, extra: Value| (name.to_string(), file_of(vec![with(extra)], json!({})));
    let zigzag: Vec<Pt> = (0..100_000).map(|i| [(i % 997) as f64, (i % 613) as f64]).collect();
    let mut cases = vec![
        one("huge-dashed", json!({"width": 1e9, "height": 1e9, "strokeStyle": "dashed", "roughness": 2})),
        one("huge-cross", json!({"width": 1e7, "height": 1e7, "fillStyle": "cross-hatch", "strokeWidth": 0.001})),
        one("huge-zigzag-ellipse", json!({"type": "ellipse", "width": 1e8, "height": 1e8, "fillStyle": "zigzag"})),
        one("negative", json!({"width": -200, "height": -1e9})),
        one("round", json!({"roundness": {"type": 3, "value": 1e300}})),
        one("strokewidth", json!({"strokeWidth": 1e300})),
        one("strokewidth-negative", json!({"strokeWidth": -5})),
        one("roughness", json!({"roughness": 1e300})),
        one("fontsize", json!({"type": "text", "text": "Hi", "fontSize": 1e9})),
        one("longtext", json!({"type": "text", "text": "word ".repeat(200_000)})),
        one("longline", json!({"type": "text", "text": "x".repeat(500_000)})),
        one("manylines", json!({"type": "text", "text": "a\n".repeat(200_000)})),
        one("points-100k", json!({"type": "line", "points": zigzag})),
        one("freedraw-100k", json!({"type": "freedraw", "points": zigzag})),
        one("points-huge", json!({"type": "line", "points": [[0, 0], [1e308, -1e308]]})),
        one("elbow", json!({"type": "arrow", "elbowed": true, "points": [[0, 0], [1e12, 1e12]]})),
    ];
    for v in [1e9, 1e18, 1e100, 1e308] {
        cases.push(one("huge-size", json!({"width": v, "height": v})));
        cases.push(one("huge-pos", json!({"x": v, "y": -v})));
    }
    let picture = |n: usize, url: &str| {
        let elements = (0..n).map(|i| with(json!({"type": "image", "fileId": format!("p{i}")}))).collect();
        let files = (0..n).map(|i| (format!("p{i}"), json!({"mimeType": "image/png", "id": format!("p{i}"), "dataURL": url}))).collect::<serde_json::Map<_, _>>();
        file_of(elements, Value::Object(files))
    };
    cases.push(("png-20000".into(), picture(1, &png(20_000, 20_000))));
    cases.push(("png-many".into(), picture(12, &png(11_000, 11_000))));
    cases.push(("png-many-small-enough".into(), picture(5, &png(5_000, 5_000))));
    for (name, text) in cases {
        assert!(!safe(&name, &text), "{name} is to be refused");
    }
}

/// Just inside the limits, a drawing still opens in good time.
#[test]
fn drawings_just_within_the_limits_are_drawn_quickly() {
    use serde_json::json;
    let line: Vec<Pt> = (0..limits::POINTS).map(|i| [(i % 97) as f64 * 9.0, (i % 61) as f64 * 9.0]).collect();
    let big = |extra: Value| file_of(vec![with(extra)], json!({}));
    for (name, text) in [
        ("large", big(json!({"width": limits::SIZE, "height": limits::SIZE, "strokeWidth": 0.001, "fillStyle": "cross-hatch"}))),
        ("large-ellipse", big(json!({"type": "ellipse", "width": limits::SIZE, "height": limits::SIZE, "fillStyle": "zigzag", "strokeStyle": "dashed"}))),
        ("thick", big(json!({"strokeWidth": limits::STROKE_WIDTH, "roughness": limits::ROUGHNESS}))),
        ("points", file_of((0..6).map(|_| with(json!({"type": "line", "points": line}))).collect(), json!({}))),
        ("freedraw", big(json!({"type": "freedraw", "points": line}))),
        ("text", file_of((0..10).map(|_| with(json!({"type": "text", "text": "word ".repeat(limits::TEXT / 5)}))).collect(), json!({}))),
    ] {
        assert!(safe(name, &text), "{name} is to open");
    }
}

#[test]
fn a_change_beyond_the_limits_is_taken_back() {
    let mut d = Drawing::open("", true).unwrap();
    let ctx = egui::Context::default();
    d.paste("kept", true);
    show(&ctx, &mut d, vec![]);
    d.paste(&"word ".repeat(100_000), true);
    let huge = r#"{"type":"excalidraw/clipboard","elements":[{"type":"rectangle","width":1e300,"height":9}]}"#;
    d.paste(huge, false);
    show(&ctx, &mut d, vec![egui::Event::Paste(huge.into()), egui::Event::Paste("x".repeat(100_000))]);
    d.insert_picture(&ctx, "image/png", &{
        let mut out = std::io::Cursor::new(vec![]);
        image::GrayImage::new(9_000, 9_000).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    });
    let saved = json(&d.save());
    assert_eq!(saved["elements"].as_array().unwrap().len(), 1);
    assert_eq!(saved["elements"][0]["text"], "kept");
}

#[test]
fn nothing_reaches_the_drawing_while_the_page_asks() {
    let mut d = Drawing::open(EVERY_KIND, true).unwrap();
    let ctx = egui::Context::default();
    let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
    let events = || vec![key(egui::Key::A, egui::Modifiers::COMMAND), key(egui::Key::Delete, egui::Modifiers::NONE), egui::Event::Paste("words".into()), key(egui::Key::S, egui::Modifiers::COMMAND)];
    show(&ctx, &mut d, vec![]);
    d.set_bar(Bar { blocked: true, may_save: true, ..Default::default() });
    let out = show(&ctx, &mut d, events());
    assert!(out.is_empty() && !d.is_changed());
    // and afterwards they do
    d.set_bar(Bar { may_save: true, ..Default::default() });
    show(&ctx, &mut d, events());
    assert!(d.is_changed());
}

#[test]
fn a_drawing_far_away_opens_in_view() {
    let far = file_of(vec![with(serde_json::json!({"x": 20_000, "y": 15_000}))], serde_json::json!({}));
    let mut d = Drawing::open(&far, true).unwrap();
    show(&egui::Context::default(), &mut d, vec![]);
    let ((x, y), zoom) = (d.app.canvas.view().0.into(), d.app.canvas.view().1);
    assert!(x < 20_000.0 && 20_200.0 < x + 1400.0 / zoom && y < 15_000.0 && 15_100.0 < y + 900.0 / zoom, "{x} {y} {zoom}");
}

#[test]
fn a_picture_that_saving_would_drop_makes_the_drawing_look_only() {
    let text = file_of(vec![with(serde_json::json!({"type": "image", "fileId": "p"}))], serde_json::json!({"p": {"id": "p", "dataURL": "data:image/png;base64,AAAA"}}));
    let d = Drawing::open(&text, true).unwrap();
    assert!(d.is_partial() && !d.may_edit());
}

#[test]
fn an_svg_picture_holds_no_address() {
    let text = file_of(
        vec![with(serde_json::json!({"type": "image", "fileId": "p"}))],
        serde_json::json!({"p": {"id": "p", "mimeType": "image/png", "dataURL": "http://192.0.2.1/x.png"}}),
    );
    let d = Drawing::open(&text, true).unwrap();
    let scene = &d.app.ed.scene;
    let svg = export::svg(&scene.elements, &scene.files, "#ffffff", &export::Settings::default(), None).unwrap();
    assert!(!svg.contains("192.0.2.1"), "{svg}");
}

/// Opens every file of a folder of bad drawings, given by hand: `DRAW_HOSTILE=<folder>`.
#[test]
#[ignore]
fn a_folder_of_bad_drawings_opens_safely() {
    let folder = std::env::var("DRAW_HOSTILE").expect("DRAW_HOSTILE");
    for f in std::fs::read_dir(folder).unwrap() {
        let path = f.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        eprint!("{name}: ");
        let started = std::time::Instant::now();
        let opened = safe(&name, &text);
        eprintln!("{} in {:?}", if opened { "opened" } else { "refused" }, started.elapsed());
    }
}

#[test]
fn a_drawing_spread_too_far_opens_on_a_shape() {
    let far = file_of(vec![with(serde_json::json!({})), with(serde_json::json!({"id": "far", "x": 1_000_000, "y": 1_000_000}))], serde_json::json!({}));
    let mut d = Drawing::open(&far, true).unwrap();
    show(&egui::Context::default(), &mut d, vec![]);
    let first = shape::scene_bounds(&d.app.ed.elements()[0]);
    assert!(d.app.canvas.view_bounds().intersects(&first));
}

#[test]
fn many_small_svg_pictures_are_not_too_much() {
    let icon = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24'/>";
    let shown = (0..40).map(|i| with(serde_json::json!({"id": format!("i{i}"), "type": "image", "fileId": format!("f{i}"), "x": i * 100}))).collect();
    let files: serde_json::Map<String, serde_json::Value> =
        (0..40).map(|i| (format!("f{i}"), serde_json::json!({"id": format!("f{i}"), "mimeType": "image/svg+xml", "dataURL": icon}))).collect();
    assert!(Drawing::open(&file_of(shown, files.into()), true).is_ok());
}

/// Small files that are within every other limit, and took gigabytes or half a minute.
#[test]
fn hatching_is_bounded_in_work() {
    use serde_json::json;
    let cross = |kind: &str, style: &str| {
        let e = json!({"type": kind, "width": 30_000, "height": 30_000, "strokeWidth": 0.5, "fillStyle": style});
        file_of((0..24).map(|i| with(json!({"id": format!("e{i}")}))).map(|mut a| {
            for (k, v) in e.as_object().unwrap() {
                a[k] = v.clone();
            }
            a
        }).collect(), json!({}))
    };
    assert!(!safe("cross-24", &cross("rectangle", "cross-hatch")));
    assert!(!safe("cross-round-24", &cross("ellipse", "zigzag")));
    let mut zigzag: Vec<Pt> = (0..9998).map(|i| [(i % 2) as f64 * 16_000.0, i as f64 * 1.6]).collect();
    zigzag.push([0.0, 0.0]);
    let fill = file_of(vec![with(json!({"type": "line", "points": zigzag, "width": 16_000, "height": 16_000, "strokeWidth": 1, "fillStyle": "cross-hatch"}))], json!({}));
    let started = std::time::Instant::now();
    assert!(safe("fill-10k-16000", &fill));
    // (Only against a hang: a slow test machine takes 25 s. The work itself is bounded in rough.rs's own test.)
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

#[test]
fn written_pages_and_photos_are_within_the_limits() {
    use serde_json::json;
    let stroke: Vec<Pt> = (0..40).map(|i| [i as f64, (i % 7) as f64]).collect();
    let hand = |n: usize| file_of((0..n).map(|i| with(json!({"id": format!("s{i}"), "type": "freedraw", "points": stroke, "backgroundColor": "transparent", "x": (i % 50) * 45, "y": (i / 50) * 20}))).collect(), json!({}));
    let check = |text: &str| limits::check(&model::Scene::parse(text).unwrap());
    assert_eq!(check(&hand(5_000)), Ok(()));
    let saved = Drawing::open(&hand(5_000), true).unwrap().save();
    assert!(saved.len() < 12_000_000, "{}", saved.len());
    assert_eq!(check(&hand(6_300)), Err(limits::Over::Points));
    let photos = |n: usize, w: u32, h: u32| {
        let url = png(w, h);
        let shown = (0..n).map(|i| with(json!({"id": format!("i{i}"), "type": "image", "fileId": format!("p{w}-{i}")}))).collect();
        let files: serde_json::Map<String, Value> = (0..n).map(|i| (format!("p{w}-{i}"), json!({"id": format!("p{w}-{i}"), "mimeType": "image/png", "dataURL": url}))).collect();
        file_of(shown, files.into())
    };
    assert_eq!(check(&photos(1, 8_000, 6_000)), Ok(()));
    assert_eq!(check(&photos(7, 4_000, 3_000)), Ok(()));
    assert_eq!(check(&photos(11, 4_000, 3_000)), Err(limits::Over::Pictures));
}
