//! Runs when a session starts, to note what is broken already, and after an agent
//! edits a file or wants to stop. Says nothing unless the
//! edits left something broken, and never says the same thing twice while the
//! work goes on. A hook must not get in the way: any trouble here is silence.

use crate::{answer, change, git};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// What this session is remembered by, between one run of the hook and the next.
#[derive(Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Memory {
    /// Broken before the session began: somebody else's work.
    before: BTreeSet<String>,
    /// What was broken after the last edit; `None` until there is one.
    now: Option<BTreeSet<String>>,
}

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
    if !stop
        && event != "SessionStart"
        && let Some(p) = v["tool_input"]["file_path"].as_str()
    {
        if !crate::project::supported(p) {
            return None;
        }
        // The edited file decides which worktree this is about.
        if let Some(d) = dir.join(p).parent() {
            dir = d.to_path_buf();
        }
    }
    let store = memory(v["session_id"].as_str().unwrap_or(""));
    let was: Option<Memory> = store.as_ref().and_then(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok());
    let keep = |m: &Memory| {
        if let (Some(p), Ok(b)) = (&store, serde_json::to_vec(m)) {
            let _ = std::fs::write(p, b);
        }
    };
    if event == "SessionStart" {
        // It also starts again when it is resumed or made shorter.
        if was.is_none() {
            let root = git::toplevel(&dir)?;
            let clean = git::changes(&root, "HEAD").is_ok_and(|c| c.is_empty());
            let before = if clean { BTreeSet::new() } else { answer::problem_keys(&change::check(&root, Some("HEAD"), None).ok()?) };
            keep(&Memory { before, now: None });
        }
        return None;
    }
    let was = was.unwrap_or_default();
    // No edit was seen in this session, so what is broken is somebody else's work.
    if stop && was.now.is_none() {
        return None;
    }
    let root = git::toplevel(&dir)?;
    let c = change::check(&root, Some("HEAD"), None).ok()?;
    let all = answer::problem_keys(&c);
    let known = was.now.clone().unwrap_or_default();
    let ours: BTreeSet<String> = all.difference(&was.before).cloned().collect();
    // What was mended and breaks again is this session's.
    let is = Memory { before: was.before.intersection(&all).cloned().collect(), now: Some(ours.clone()) };
    if is != was {
        keep(&is);
    }
    if ours.is_empty() || !stop && ours.is_subset(&known) {
        return None;
    }
    let skip = if stop { is.before } else { known.union(&is.before).cloned().collect() };
    let text = answer::urgent(&c, &skip, stop)?;
    Some(if stop {
        json!({ "decision": "block", "reason": format!("The edits so far leave this broken:\n{text}\nFix it, or say why it is intended.") })
            .to_string()
    } else {
        json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": format!("codescope: after this edit, still to fix:\n{text}") } })
            .to_string()
    })
}
