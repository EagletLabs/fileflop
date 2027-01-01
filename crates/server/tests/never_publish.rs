//! The release script's never-publish check (`scripts/never-publish.sh`): its own tests, made-up words only.
#![cfg(unix)]

use std::process::Command;

#[test]
fn never_publish_check_holds() {
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/tests/never-publish.sh");
    let run = Command::new("bash").arg(tests).output().expect("bash");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}
