//! Scratchpad tools that work on a live snapshot.
use super::*;
use crate::pads::AgentEdit;
use fileflop_shared::pad::{PadOpen, MOST_TEXT};
use pulldown_cmark::{Event, Parser, Tag};
use serde::Deserialize;

pub(super) fn error(e: crate::pads::No) -> String {
    words_of(api::pad_no(e))
}

// The clock alone cannot tell two edits in the same second apart.
pub(super) fn changed(open: &PadOpen) -> String {
    format!("{}/{}/{}", when(open.info.changed), open.epoch, open.revision)
}

fn stale(open: &PadOpen) -> String {
    format!("The pad changed. Read it again. changed = {}", changed(open))
}

pub(super) fn schema(description: &str) -> Value {
    let choices: Vec<_> = [
        ["old_text", "new_text"].as_slice(),
        &["from_line", "to_line", "new_text"],
        &["heading", "new_text"],
        &["before_line", "text"],
    ]
    .iter()
    .map(|names| {
        let mut props = Map::new();
        for name in *names {
            props.insert(
                name.to_string(),
                if name.ends_with("_line") {
                    json!({"type":"integer","minimum":1})
                } else {
                    json!({"type":"string"})
                },
            );
        }
        json!({"type":"object","properties":props,"required":names,"additionalProperties":false})
    })
    .collect();
    json!({"type":"array","description":description,"minItems":1,"maxItems":100,"items":{"oneOf":choices}})
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Edit {
    Piece { old_text: String, new_text: String },
    Lines { from_line: usize, to_line: usize, new_text: String },
    Section { heading: String, new_text: String },
    Insert { before_line: usize, text: String },
}

// Top-level ATX headings only. Markdown parsing keeps examples in code blocks out.
fn headings(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    let mut number = 1;
    let mut depth = 0;
    Parser::new(text).into_offset_iter().filter_map(move |(event, range)| {
        let heading = depth == 0 && matches!(event, Event::Start(Tag::Heading { .. }));
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            _ => (),
        }
        if !heading {
            return None;
        }
        number += text[at..range.start].bytes().filter(|&b| b == b'\n').count();
        at = range.start;
        let line = text[at..].lines().next()?.trim();
        line.starts_with('#').then_some((number, line))
    })
}

pub(super) fn read(text: &str, a: &Args, outline: bool) -> Said<(String, Value)> {
    let from = a.from_line();
    let to = a.number("to_line")?.unwrap_or(u64::MAX) as usize;
    let limit = a.number("limit")?.unwrap_or(u64::MAX) as usize;
    if to < from || limit == 0 {
        return Err("Give a positive limit and an end at or after the first line.".into());
    }
    if !outline {
        return Ok(part_until(text, from, to.min(from.saturating_add(limit - 1))));
    }
    let mut about = json!({"lines":text.lines().count()});
    let mut found = Vec::new();
    let mut bytes = 0;
    for (line, heading) in headings(text).filter(|(n, _)| (from..=to).contains(n)) {
        if found.len() >= limit.min(MOST_LISTED) || bytes + heading.len() > MOST_READ {
            if found.is_empty() {
                return Err(format!("The heading on line {line} is too long. Use line numbers."));
            }
            about["more"] = json!(format!("Go on with from_line {line}."));
            break;
        }
        bytes += heading.len();
        found.push(json!({"line":line,"heading":heading}));
    }
    about["headings"] = json!(found);
    Ok((String::new(), about))
}

fn splice(text: &str, first: usize, after: usize, new: &str) -> Said<String> {
    if first == 0 || first > after {
        return Err("Those lines aren't in the pad.".into());
    }
    let mut lines = text.split_inclusive('\n');
    let mut offset = 0;
    for _ in 1..first {
        offset += lines.next().ok_or("Those lines aren't in the pad.")?.len();
    }
    let left = &text[..offset];
    for _ in first..after {
        offset += lines.next().ok_or("Those lines aren't in the pad.")?.len();
    }
    let right = &text[offset..];
    let mut result = left.to_owned();
    if !new.is_empty() {
        if !left.is_empty() && !left.ends_with('\n') {
            result.push('\n');
        }
        result.push_str(new);
        if !right.is_empty() && !new.ends_with('\n') {
            result.push('\n');
        }
    }
    result.push_str(right);
    Ok(result)
}

impl Edit {
    fn apply(&self, text: &str) -> Said<String> {
        match self {
            Self::Piece { old_text, new_text } => replaced(text, old_text, new_text),
            Self::Insert { before_line, text: add } => splice(text, *before_line, *before_line, add),
            Self::Lines {
                from_line,
                to_line,
                new_text,
            } if from_line <= to_line => splice(text, *from_line, to_line.saturating_add(1), new_text),
            Self::Lines { .. } => Err("Give the first line before the last.".into()),
            Self::Section { heading, new_text } => {
                let mut start = None;
                let mut after = None;
                for (line, name) in headings(text) {
                    if start.is_some() && after.is_none() {
                        after = Some(line);
                    }
                    if name == heading.trim() && start.replace(line + 1).is_some() {
                        return Err("That heading occurs twice. Use line numbers.".into());
                    }
                }
                splice(
                    text,
                    start.ok_or("That heading isn't in the pad.")?,
                    after.unwrap_or_else(|| text.lines().count() + 1),
                    new_text,
                )
            }
        }
    }
}

fn check_size(text: &str) -> Said<()> {
    if text.len() > MOST_TEXT {
        return Err(format!("A pad holds at most {} KB of text.", MOST_TEXT / 1024));
    }
    Ok(())
}

fn prepare(name: &str, a: &Args, old: &str) -> Said<String> {
    match name {
        "append_to_pad" => {
            let add = a.must("text")?;
            Ok(if old.is_empty() || old.ends_with('\n') {
                format!("{old}{add}")
            } else {
                format!("{old}\n{add}")
            })
        }
        "edit_pad" => replaced(old, a.must("old_text")?, a.must("new_text")?),
        "replace_pad" => Ok(a.must("text")?.to_owned()),
        "batch_edit_pad" => {
            let edits =
                a.0.get("edits")
                    .and_then(Value::as_array)
                    .filter(|v| (1..=100).contains(&v.len()))
                    .ok_or("Give 1 to 100 edits.")?;
            let mut text = old.to_owned();
            for (i, value) in edits.iter().enumerate() {
                let edit: Edit = serde_json::from_value(value.clone()).map_err(|_| format!("Check the fields of edit {}.", i + 1))?;
                text = edit.apply(&text).map_err(|e| format!("Edit {}: {e}", i + 1))?;
                check_size(&text)?;
            }
            Ok(text)
        }
        _ => {
            let mut fields = a.0.clone();
            fields.remove("pad");
            fields.remove("changed");
            let edit: Edit = serde_json::from_value(Value::Object(fields)).map_err(|_| "Check the line numbers or heading and text.")?;
            match (name, &edit) {
                ("edit_pad_lines", Edit::Lines { .. } | Edit::Section { .. }) | ("insert_into_pad", Edit::Insert { .. }) => edit.apply(old),
                _ => Err("Check the fields for this tool.".into()),
            }
        }
    }
}

pub(super) fn wait(r: &Reach, a: &Args) -> Said<Value> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let seconds = a.number("timeout_seconds")?.unwrap_or(15);
    if seconds > 30 {
        return Err("Wait for at most 30 seconds.".into());
    }
    let previous = a.must("changed")?;
    let pad = r.pad(a.must("pad")?)?;
    let access = api::pad_access(r.app, r.user, &pad.id).map_err(words_of)?;
    let open = r.app.pads.open(&access.owner, &pad.id).map_err(error)?;
    let mut stamp = changed(&open);
    if stamp == previous && seconds > 0 {
        // Leave workers free for the edits that end these waits.
        static WAITING: AtomicUsize = AtomicUsize::new(0);
        struct Slot;
        impl Drop for Slot {
            fn drop(&mut self) { WAITING.fetch_sub(1, Ordering::Relaxed); }
        }
        WAITING.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < http::WORKERS / 4).then_some(n + 1))
            .map_err(|_| "Too many agents are waiting. Try again later.")?;
        let _slot = Slot;
        r.app.pads.wait_for_edit(&access.owner, &open, Duration::from_secs(seconds));
        // A key, account or share can change during a wait.
        let (user, key) = crate::keys::still_good(r.app, &r.user.id, &r.key.id).ok_or(NOT_SEEN)?;
        Reach { app: r.app, user: &user, key: &key }.pads()?;
        let now = api::pad_access(r.app, &user, &pad.id).map_err(words_of)?;
        if now.owner != access.owner { return Err(NOT_SEEN.into()); }
        stamp = changed(&r.app.pads.open(&now.owner, &pad.id).map_err(error)?);
    }
    Ok(json!({"different":stamp != previous,"changed":stamp}))
}

pub(super) fn history(r: &Reach, name: &str, a: &Args) -> Said<Vec<String>> {
    let pad = r.pad(a.must("pad")?)?;
    let access = api::pad_access(r.app, r.user, &pad.id).map_err(words_of)?;
    access.owners_only().map_err(error)?;
    if name == "list_pad_versions" {
        let versions = r.app.pads.versions(&access.owner, &pad.id).map_err(error)?;
        let start = a.number("from")?.unwrap_or(1).max(1) as usize - 1;
        let found: Vec<_> = versions.iter().skip(start).take(MOST_LISTED)
            .map(|v| json!({"id":v.id,"at":when(v.at),"lines":v.lines,"size":v.size,"by_agent":v.by.as_ref().map(|b| b.agent.clone())})).collect();
        let mut about = json!({"versions":found});
        if start.saturating_add(found.len()) < versions.len() {
            about["next_from"] = json!(start + found.len() + 1);
        }
        return Ok(vec![shown(&about)]);
    }
    let version = a.must("version")?;
    let old = r.app.pads.version_text(&access.owner, &pad.id, version).map_err(error)?;
    let (text, mut about) = read(&old, a, false)?;
    about["version"] = json!(version);
    Ok(vec![shown(&about), text])
}

pub(super) fn changes(old: &str, current: &str, version: &str, a: &Args) -> Said<(String, Value)> {
    use similar::{ChangeTag, TextDiff};
    use std::fmt::Write;
    let diff = TextDiff::configure().timeout(std::time::Duration::from_secs(1)).diff_lines(old, current);
    let mut lines = String::new();
    for change in diff.iter_all_changes() {
        let (sign, index) = match change.tag() {
            ChangeTag::Equal => continue,
            ChangeTag::Insert => ('+', change.new_index()),
            ChangeTag::Delete => ('-', change.old_index()),
        };
        let _ = write!(lines, "{sign}{} {}", index.unwrap_or_default()+1, change.value());
        if !change.value().ends_with('\n') { lines.push_str(" [no newline]\n"); }
    }
    let (out, mut about) = read(&lines, a, false)?;
    about["since_version"] = json!(version);
    about["changes"] = about["lines"].take();
    about["lines"] = json!(current.lines().count());
    about["key"] = json!("- old line number, + current line number. Ranges count changes.");
    Ok((out, about))
}

pub(super) fn write(r: &Reach, name: &str, a: &Args) -> Said<Vec<String>> {
    let pad = r.pad(a.must("pad")?)?;
    let access = api::pad_access(r.app, r.user, &pad.id).map_err(words_of)?;
    access.may_type().map_err(error)?;
    let snapshot = || r.app.pads.open(&access.owner, &pad.id).map_err(error);
    let open = snapshot()?;
    let mode = match name {
        "append_to_pad" | "edit_pad" => AgentEdit::Fit,
        "restore_pad_version" => {
            access.owners_only().map_err(error)?;
            AgentEdit::Restore
        }
        _ => AgentEdit::Checked,
    };
    let guarded = mode != AgentEdit::Fit;
    if guarded && a.must("changed")? != changed(&open) {
        return Err(stale(&open));
    }
    let text = if mode == AgentEdit::Restore {
        r.app.pads.version_text(&access.owner, &pad.id, a.must("version")?).map_err(error)?
    } else {
        prepare(name, a, &open.text)?
    };
    check_size(&text)?;
    let page = format!("agent-{}", r.key.id);
    let who = fileflop_shared::pad::PadAuthor { user: r.user.id.clone(), agent: r.key.name.clone(), name: String::new() };
    let result = r.app.pads.agent_edit(&access.owner, &who, &page, &open, mode, crate::pads::fine_diff(&open.text, &text), |e| {
        crate::pad_share::tell_edit(r.app, &access.audience, &r.user.id, e)
    });
    let saved = match result {
        Err(crate::pads::No::Behind) if guarded => return Err(stale(&snapshot()?)),
        other => other.map_err(error)?,
    };
    let verb = if name == "append_to_pad" { "Added to" } else { "Changed" };
    Ok(vec![
        format!("{verb} \"{}\".", pad.title),
        shown(&json!({"lines":saved.text.lines().count(),"changed":changed(&saved)})),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_and_section_edits_agree() {
        let text = "# A\n```\n# B\n```\n> # B\n## Next";
        assert_eq!(headings(text).collect::<Vec<_>>(), vec![(1, "# A"), (6, "## Next")]);
        let edit = Edit::Section { heading: "# A".into(), new_text: "answer".into() };
        assert_eq!(edit.apply(text).unwrap(), "# A\nanswer\n## Next");
        assert!(edit.apply("# A\n# A").is_err());
        assert_eq!(edit.apply("# A").unwrap(), "# A\nanswer");
    }
}
