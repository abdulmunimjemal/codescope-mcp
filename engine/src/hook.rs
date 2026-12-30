//! Runs after an agent edits a file or wants to stop. Says nothing unless the
//! edits left something broken, and never says the same thing twice while the
//! work goes on. A hook must not get in the way: any trouble here is silence.

use crate::{answer, change, git};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn memory(session: &str) -> Option<PathBuf> {
    let id: String = session.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(80).collect();
    (!id.is_empty()).then(|| std::env::temp_dir().join(format!("codescope-{id}.json")))
}

/// What to print, if anything, for this event.
pub fn run(input: &str) -> Option<String> {
    let v: Value = serde_json::from_str(input).ok()?;
    let dir = PathBuf::from(v["cwd"].as_str()?);
    let event = v["hook_event_name"].as_str().unwrap_or("PostToolUse");
    let stop = matches!(event, "Stop" | "SubagentStop");
    // It has already been sent back once: do not keep it from finishing.
    if stop && v["stop_hook_active"].as_bool() == Some(true) {
        return None;
    }
    let mut dir = dir;
    if !stop && let Some(p) = v["tool_input"]["file_path"].as_str() {
        if !crate::project::supported(p) {
            return None;
        }
        // The edited file decides which worktree this is about.
        if let Some(d) = dir.join(p).parent() {
            dir = d.to_path_buf();
        }
    }
    let store = memory(v["session_id"].as_str().unwrap_or(""));
    // No edit was seen in this session, so what is broken is somebody else's work.
    if stop && !store.as_ref().is_some_and(|p| p.exists()) {
        return None;
    }
    let root = git::toplevel(&dir)?;
    let c = change::check(&root, Some("HEAD"), None).ok()?;
    let told: BTreeSet<String> = answer::problem_keys(&c);
    let before: BTreeSet<String> =
        store.as_ref().and_then(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok()).unwrap_or_default();
    if let Some(p) = &store
        && (told != before || !p.exists())
    {
        let _ = std::fs::write(p, serde_json::to_vec(&told).ok()?);
    }
    if told.is_empty() || !stop && told.is_subset(&before) {
        return None;
    }
    let text = answer::urgent(&c, if stop { None } else { Some(&before) })?;
    Some(if stop {
        json!({ "decision": "block", "reason": format!("The edits so far leave this broken:\n{text}\nFix it, or say why it is intended.") })
            .to_string()
    } else {
        json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": format!("codescope: after this edit, still to fix:\n{text}") } })
            .to_string()
    })
}
