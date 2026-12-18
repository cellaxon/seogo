//! Opt-in comparison against a real workspace and a reference command.
//! Off unless SEOGO_COMPARE_WORKSPACE is set. Example:
//!   SEOGO_COMPARE_WORKSPACE=/path/to/ws
//!   SEOGO_COMPARE_BUNDLE="room:Some room"
//!   SEOGO_COMPARE_COMMAND="python scripts/make_context.py --room x"   (run in the workspace)
//! The command's stdout (newlines normalised) must equal the bundle exactly.

#[test]
fn bundle_matches_reference_command() {
    let Ok(ws) = std::env::var("SEOGO_COMPARE_WORKSPACE") else {
        eprintln!("skipped: SEOGO_COMPARE_WORKSPACE not set");
        return;
    };
    let spec = std::env::var("SEOGO_COMPARE_BUNDLE").expect("SEOGO_COMPARE_BUNDLE=name:target");
    let cmd = std::env::var("SEOGO_COMPARE_COMMAND").expect("SEOGO_COMPARE_COMMAND");
    let (name, target) = spec.split_once(':').expect("name:target");
    let w = seogo::store::Workspace::open(std::path::Path::new(&ws), None).unwrap();
    let ours = seogo::tools::bundle(&w, name, target, &[], &[]).unwrap();
    let parts: Vec<&str> = cmd.split_whitespace().collect();
    let out = std::process::Command::new(parts[0]).args(&parts[1..]).current_dir(&ws).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let theirs = String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n");
    assert_eq!(ours.replace("\r\n", "\n"), theirs);
}
