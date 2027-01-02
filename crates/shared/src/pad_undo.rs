//! Undo and redo in one open pad: what was done on this page, taken back step by step.
//!
//! A step is kept as the edit that takes it back, never as a whole text. What arrives from elsewhere
//! (another tab, another person, an agent) is fitted into every step (`theirs`), the same way edits are
//! fitted on their way to the server: taking a step back then changes only what that step had changed.

use crate::pad::{diff, Operation, OperationSeq};

/// Steps kept for one pad.
const MOST_STEPS: usize = 500;
/// Text kept in the steps of one pad (bytes), about; the oldest steps go first.
const MOST_KEPT: usize = 4 * 1024 * 1024;
/// Typing (or erasing) that pauses this long (seconds) begins a new step.
const PAUSE: f64 = 2.0;

/// How a change was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
    /// Typed or erased by keys: what follows at once belongs to the same step.
    Keys,
    /// Pasted, cut, a box ticked, something put in: a step of its own.
    Whole,
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    In,
    Out,
}

/// What the next keys may join.
#[derive(Clone)]
struct Open {
    way: Way,
    /// Where the typing or erasing stands.
    at: usize,
    space: bool,
    when: f64,
}

#[derive(Clone, Default)]
pub struct PadUndo {
    undo: Vec<OperationSeq>,
    redo: Vec<OperationSeq>,
    open: Option<Open>,
}

/// The one changed place of an edit: where, what it puts in, how many characters it takes out.
fn changed(op: &OperationSeq) -> (usize, String, usize) {
    let (mut at, mut put, mut out, mut started) = (0, String::new(), 0, false);
    for part in op.ops() {
        match part {
            Operation::Retain(n) if !started => at += *n as usize,
            Operation::Retain(_) => {}
            Operation::Insert(s) => {
                put.push_str(s);
                started = true;
            }
            Operation::Delete(n) => {
                out += *n as usize;
                started = true;
            }
        }
    }
    (at, put, out)
}

/// The edit from `before` to `after` whose new text ends at `at`, when there is such a one: where the
/// cursor is left by typing, pasting and erasing.
fn ending_at(before: &str, after: &str, at: usize) -> Option<OperationSeq> {
    let (a, b): (Vec<char>, Vec<char>) = (before.chars().collect(), after.chars().collect());
    let rest = b.len().checked_sub(at)?;
    let end = a.len().checked_sub(rest)?;
    if a[end..] != b[at..] {
        return None;
    }
    let start = a[..end].iter().zip(&b[..at]).take_while(|(x, y)| x == y).count();
    let mut op = OperationSeq::default();
    op.retain(start as u64);
    op.delete((end - start) as u64);
    let put: String = b[start..at].iter().collect();
    if !put.is_empty() {
        op.insert(&put);
    }
    op.retain(rest as u64);
    Some(op)
}

/// Where the cursor belongs after `op`: behind the last thing it put in, or where it took something out.
fn cursor_after(op: &OperationSeq) -> usize {
    let (mut new, mut cursor) = (0, 0);
    for part in op.ops() {
        match part {
            Operation::Retain(n) => new += *n as usize,
            Operation::Insert(s) => {
                new += s.chars().count();
                cursor = new;
            }
            Operation::Delete(_) => cursor = new,
        }
    }
    cursor
}

fn size(op: &OperationSeq) -> usize {
    op.ops().iter().map(|o| if let Operation::Insert(s) = o { s.len() + 16 } else { 16 }).sum()
}

impl PadUndo {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The text here went from `before` to `after` by something done on this page, at `when` (seconds).
    pub fn did(&mut self, before: &str, after: &str, made: Made, when: f64) {
        self.did_at(before, after, None, made, when)
    }

    /// `did`, with where the cursor stands after it (characters). Among equal characters (blank lines)
    /// the two texts alone don't say where the change was made.
    pub fn did_at(&mut self, before: &str, after: &str, cursor: Option<usize>, made: Made, when: f64) {
        let Some(mut op) = diff(before, after) else { return };
        // The cursor may have moved on since the change (End, in the same frame): it is believed only
        // where it takes out no more than has to be.
        if let Some(there) = cursor.and_then(|at| ending_at(before, after, at)).filter(|there| changed(there).2 == changed(&op).2) {
            op = there;
        }
        let back = op.invert(before);
        self.redo.clear();
        let (at, put, out) = changed(&op);
        let way = if out == 0 { Way::In } else { Way::Out };
        let len = put.chars().count();
        // Keys that only type or only erase can join the step before: a word, or a run of Backspace.
        let keys = made == Made::Keys && (len == 0 || out == 0);
        let joins = keys
            && self.open.as_ref().is_some_and(|o| {
                o.way == way && when - o.when < PAUSE && match way {
                    Way::In => at == o.at && !put.starts_with('\n') && (!o.space || put.starts_with(char::is_whitespace)),
                    // (Backspace ends where the last one began; Delete stays in place.)
                    Way::Out => at + out == o.at || at == o.at,
                }
            });
        match self.undo.pop() {
            Some(top) if joins => self.undo.push(back.compose(&top).unwrap_or(back)),
            top => {
                self.undo.extend(top);
                self.undo.push(back);
            }
        }
        // Typing over a selection begins a step that the typing that follows joins.
        self.open = (made == Made::Keys && (keys || len > 0)).then(|| {
            let way = if len > 0 { Way::In } else { way };
            Open { way, at: at + len, space: put.ends_with(char::is_whitespace), when }
        });
        self.trim();
    }

    fn trim(&mut self) {
        let mut kept: usize = self.undo.iter().map(size).sum();
        while self.undo.len() > 1 && (self.undo.len() > MOST_STEPS || kept > MOST_KEPT) {
            kept -= size(&self.undo.remove(0));
        }
    }

    /// An edit from elsewhere was applied to the text: every step is fitted to it. A step whose whole
    /// work is gone already is dropped.
    pub fn theirs(&mut self, op: &OperationSeq) {
        self.open = None;
        for stack in [&mut self.undo, &mut self.redo] {
            let mut incoming = op.clone();
            // (From the top: each step applies to the text the one above it leaves.)
            let mut kept = Vec::with_capacity(stack.len());
            while let Some(step) = stack.pop() {
                let Ok((step, past)) = step.transform(&incoming) else {
                    // It doesn't fit: this and everything under it can't be trusted.
                    stack.clear();
                    break;
                };
                incoming = past;
                if !step.is_noop() {
                    kept.push(step);
                }
            }
            kept.reverse();
            *stack = kept;
        }
    }

    fn step(&mut self, text: &str, undo: bool, most: usize) -> Option<(String, usize)> {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let op = from.pop()?;
        let Ok(new) = op.apply(text) else {
            self.clear();
            return None;
        };
        // (More than a pad holds, after others added to it: the step stays for later.)
        if new.len() > most && new.len() > text.len() {
            from.push(op);
            return None;
        }
        to.push(op.invert(text));
        self.open = None;
        Some((new, cursor_after(&op)))
    }

    /// Takes the last step back: the new text and where the cursor goes (characters).
    pub fn undo(&mut self, text: &str, most: usize) -> Option<(String, usize)> {
        self.step(text, true, most)
    }

    /// Does the step that was taken back last again.
    pub fn redo(&mut self, text: &str, most: usize) -> Option<(String, usize)> {
        self.step(text, false, most)
    }

    pub fn clear(&mut self) {
        *self = PadUndo::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: usize = 1 << 20;

    /// Types `more` at the end, one key at a time, a tenth of a second apart.
    fn type_in(undo: &mut PadUndo, text: &mut String, more: &str, mut when: f64) {
        for c in more.chars() {
            let before = text.clone();
            text.push(c);
            when += 0.1;
            undo.did(&before, text, Made::Keys, when);
        }
    }

    fn back(undo: &mut PadUndo, text: &mut String) -> usize {
        let (new, at) = undo.undo(text, MOST).expect("something to take back");
        *text = new;
        at
    }

    fn again(undo: &mut PadUndo, text: &mut String) -> usize {
        let (new, at) = undo.redo(text, MOST).expect("something to do again");
        *text = new;
        at
    }

    fn change(undo: &mut PadUndo, text: &mut String, new: &str, made: Made, when: f64) {
        undo.did(text, new, made, when);
        *text = new.to_string();
    }

    #[test]
    fn among_blank_lines_the_cursor_says_where_the_change_was() {
        // Enter on the second of several blank lines.
        let (mut undo, mut text) = (PadUndo::default(), "a\n\n\n\n\nb".to_string());
        let before = text.clone();
        text.insert(2, '\n');
        undo.did_at(&before, &text, Some(3), Made::Keys, 0.0);
        assert_eq!(back(&mut undo, &mut text), 2);
        assert_eq!(text, before);
        assert_eq!(again(&mut undo, &mut text), 3);
        // Backspace there.
        let (mut undo, mut text) = (PadUndo::default(), before.clone());
        text.remove(2);
        undo.did_at(&before, &text, Some(2), Made::Keys, 0.0);
        assert_eq!(back(&mut undo, &mut text), 3);
        assert_eq!(text, before);
        // A cursor that doesn't fit the change is not believed.
        let mut undo = PadUndo::default();
        undo.did_at("abc", "abcd", Some(0), Made::Keys, 0.0);
        assert_eq!(undo.undo("abcd", MOST).unwrap().0, "abc");
    }

    #[test]
    fn typing_is_taken_back_a_word_or_a_burst_at_a_time() {
        let (mut undo, mut text) = (PadUndo::default(), String::new());
        type_in(&mut undo, &mut text, "oat milk and", 0.0);
        assert_eq!(back(&mut undo, &mut text), 9);
        assert_eq!(text, "oat milk ");
        back(&mut undo, &mut text);
        assert_eq!(text, "oat ");
        assert_eq!(again(&mut undo, &mut text), 9);
        assert_eq!(text, "oat milk ");
        // A pause, and a new line, begin new steps.
        let (mut undo, mut text) = (PadUndo::default(), String::new());
        type_in(&mut undo, &mut text, "ab", 0.0);
        type_in(&mut undo, &mut text, "cd", 10.0);
        type_in(&mut undo, &mut text, "\nef", 10.3);
        back(&mut undo, &mut text);
        assert_eq!(text, "abcd\n");
        back(&mut undo, &mut text);
        assert_eq!(text, "abcd");
        back(&mut undo, &mut text);
        assert_eq!(text, "ab");
        back(&mut undo, &mut text);
        assert_eq!(text, "");
        assert!(!undo.can_undo() && undo.can_redo());
        // Something typed after taking back: nothing to do again.
        type_in(&mut undo, &mut text, "x", 20.0);
        assert!(!undo.can_redo());
    }

    #[test]
    fn paste_cut_and_erasing_are_steps_of_their_own() {
        let (mut undo, mut text) = (PadUndo::default(), String::new());
        type_in(&mut undo, &mut text, "ab", 0.0);
        change(&mut undo, &mut text, "abPASTED", Made::Whole, 0.3);
        type_in(&mut undo, &mut text, "cd", 0.4);
        // Backspace twice is one step; then a cut.
        change(&mut undo, &mut text, "abPASTEDc", Made::Keys, 0.8);
        change(&mut undo, &mut text, "abPASTED", Made::Keys, 0.9);
        change(&mut undo, &mut text, "abED", Made::Whole, 1.0);
        assert_eq!(back(&mut undo, &mut text), 6);
        assert_eq!(text, "abPASTED");
        assert_eq!(back(&mut undo, &mut text), 10);
        assert_eq!(text, "abPASTEDcd");
        back(&mut undo, &mut text);
        assert_eq!(text, "abPASTED");
        assert_eq!(back(&mut undo, &mut text), 2);
        assert_eq!(text, "ab");
        // A selection typed over, and what is typed on, go back together.
        let (mut undo, mut text) = (PadUndo::default(), "one two".to_string());
        change(&mut undo, &mut text, "one x", Made::Keys, 0.0);
        type_in(&mut undo, &mut text, "yz", 0.0);
        back(&mut undo, &mut text);
        assert_eq!(text, "one two");
    }

    #[test]
    fn what_came_from_elsewhere_stays() {
        let theirs = |undo: &mut PadUndo, text: &mut String, new: &str| {
            undo.theirs(&diff(text, new).unwrap());
            *text = new.to_string();
        };
        let (mut undo, mut text) = (PadUndo::default(), "top\n".to_string());
        type_in(&mut undo, &mut text, "mine", 0.0);
        theirs(&mut undo, &mut text, "agent was here\ntop\nmine");
        theirs(&mut undo, &mut text, "agent was here\ntop\nmine\nand after");
        back(&mut undo, &mut text);
        assert_eq!(text, "agent was here\ntop\n\nand after", "only my word went");
        again(&mut undo, &mut text);
        assert_eq!(text, "agent was here\ntop\nmine\nand after");
        // Someone took away what I typed: that step is gone, and undo doesn't bring anything back.
        let (mut undo, mut text) = (PadUndo::default(), "keep ".to_string());
        type_in(&mut undo, &mut text, "oops", 0.0);
        theirs(&mut undo, &mut text, "keep ");
        assert!(!undo.can_undo());
        // I deleted something; they wrote elsewhere: both are there after taking the delete back.
        let (mut undo, mut text) = (PadUndo::default(), "alpha beta".to_string());
        change(&mut undo, &mut text, "alpha", Made::Whole, 0.0);
        theirs(&mut undo, &mut text, "ALPHA");
        back(&mut undo, &mut text);
        assert_eq!(text, "ALPHA beta");
    }

    #[test]
    fn a_step_that_no_longer_fits_the_size_waits() {
        let (mut undo, mut text) = (PadUndo::default(), "abcdef".to_string());
        change(&mut undo, &mut text, "a", Made::Whole, 0.0);
        assert!(undo.undo(&text, 3).is_none());
        assert!(undo.can_undo());
    }

    /// Whatever another writer does meanwhile, taking everything back never takes away what they wrote.
    #[test]
    fn a_cursor_that_has_moved_on_never_lets_undo_touch_what_others_did() {
        for seed in 1..400u64 {
            let mut dice = seed;
            let mut roll = move |below: usize| {
                dice = dice.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((dice >> 33) as usize) % below.max(1)
            };
            // Every character is different: mine from one range, theirs from another.
            let (mut mine_next, mut theirs_next) = (0x4e00u32, 0x0100u32);
            let theirs = |c: &char| (*c as u32) < 0x4e00;
            let (mut undo, mut text) = (PadUndo::default(), String::new());
            let mut removed_by_them = std::collections::HashSet::new();
            for turn in 0..60 {
                let chars: Vec<char> = text.chars().collect();
                let at = roll(chars.len() + 1);
                let others = |t: &str| t.chars().filter(theirs).collect::<String>();
                match roll(5) {
                    // I type, or erase what I typed, and the cursor may have moved on by the time it is read.
                    0 | 1 => {
                        let take = chars[at..].iter().take(roll(4)).take_while(|c| !theirs(c)).count();
                        let put: String = (0..roll(3)).map(|_| {
                            mine_next += 1;
                            char::from_u32(mine_next).unwrap()
                        }).collect();
                        let new: String = chars[..at].iter().collect::<String>() + &put + &chars[at + take..].iter().collect::<String>();
                        let cursor = if roll(2) == 0 { at + put.chars().count() } else { roll(new.chars().count() + 1) };
                        undo.did_at(&text, &new, Some(cursor), Made::Keys, turn as f64);
                        text = new;
                    }
                    2 => {
                        let take = roll(4).min(chars.len() - at);
                        let put = (0..roll(3)).map(|_| {
                            theirs_next += 1;
                            char::from_u32(theirs_next).unwrap()
                        }).collect::<String>();
                        removed_by_them.extend(chars[at..at + take].iter().copied());
                        let new: String = chars[..at].iter().collect::<String>() + &put + &chars[at + take..].iter().collect::<String>();
                        if let Some(op) = diff(&text, &new) {
                            undo.theirs(&op);
                            text = new;
                        }
                    }
                    n => {
                        let step = if n == 3 { undo.undo(&text, MOST) } else { undo.redo(&text, MOST) };
                        if let Some((new, _)) = step {
                            assert_eq!(others(&new), others(&text), "seed {seed}, turn {turn}");
                            assert!(!new.chars().any(|c| removed_by_them.contains(&c)), "seed {seed}, turn {turn}: brought back");
                            text = new;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn undo_never_takes_another_writers_characters() {
        for seed in 1..200u64 {
            let mut dice = seed;
            let mut roll = move |below: usize| {
                dice = dice.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((dice >> 33) as usize) % below.max(1)
            };
            let (mut undo, mut text) = (PadUndo::default(), "abc def".to_string());
            let mut theirs_put = 0;
            for turn in 0..80 {
                let chars: Vec<char> = text.chars().collect();
                let at = roll(chars.len() + 1);
                let take = roll(4).min(chars.len() - at);
                let mine = roll(2) == 0;
                // (Theirs are capitals, which I never type.)
                let put = if mine { ["x", "é ", "\n", ""][roll(4)] } else { ["Q", "ZZ", ""][roll(3)] };
                let new: String = chars[..at].iter().collect::<String>() + put + &chars[at + take..].iter().collect::<String>();
                if mine {
                    match roll(6) {
                        0 => {
                            if let Some((t, _)) = undo.undo(&text, MOST) {
                                text = t;
                            }
                        }
                        1 => {
                            if let Some((t, c)) = undo.redo(&text, MOST) {
                                assert!(c <= t.chars().count());
                                text = t;
                            }
                        }
                        _ => change(&mut undo, &mut text, &new, Made::Keys, turn as f64 * 0.1),
                    }
                } else if let Some(op) = diff(&text, &new) {
                    undo.theirs(&op);
                    theirs_put += 1;
                    text = new;
                }
            }
            let capitals = |t: &str| t.chars().filter(|c| c.is_ascii_uppercase()).count();
            let before = capitals(&text);
            while let Some((t, _)) = undo.undo(&text, MOST) {
                text = t;
            }
            assert!(capitals(&text) >= before, "seed {seed}, {theirs_put} edits of theirs");
        }
    }
}
