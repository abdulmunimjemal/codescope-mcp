//! Runs when a session starts or the user writes, to note what is broken already;
//! after an agent edits a file or runs a command; and when it wants to stop. Says
//! nothing unless this session left something broken, and never says the same thing
//! twice while the work goes on. A hook must not get in the way: any trouble here is
//! silence.

use crate::{answer, change, git};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What a session is remembered by for one working tree, between runs of the hook.
#[derive(Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Memory {
    /// Broken by somebody else.
    before: BTreeSet<String>,
    /// What this session has broken, as of the last look.
    now: BTreeSet<String>,
    /// [`git::State::mark`] at the last look. While it is the same there is nothing to see.
    mark: u64,
    /// The commit its work is compared with: the last one before it made any itself.
    from: String,
}

/// By the path of the working tree.
type Session = BTreeMap<String, Memory>;

/// Files of sessions that nobody came back to for this long are removed.
const FORGET: Duration = Duration::from_secs(7 * 24 * 3600);

fn file_of(session: &str) -> Option<PathBuf> {
    let id: String = session.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(80).collect();
    (!id.is_empty()).then(|| std::env::temp_dir().join(format!("codescope-{id}.json")))
}

fn recall(file: &Path) -> Option<Session> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Swapped in whole: several tools may finish at once.
fn keep(file: &Path, root: &str, m: Memory) {
    let mut all = recall(file).unwrap_or_default();
    if all.get(root) == Some(&m) {
        return;
    }
    all.insert(root.into(), m);
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    let done = serde_json::to_vec(&all).is_ok_and(|b| std::fs::write(&tmp, b).is_ok() && std::fs::rename(&tmp, file).is_ok());
    if !done {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Removes the files of sessions this holds for.
fn forget(of: impl Fn(&Path) -> bool) {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        if n.starts_with("codescope-") && n.ends_with(".json") && e.file_type().is_ok_and(|t| t.is_file()) && of(&e.path()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Forgets every session that worked on this tree, for when the hook is taken out.
pub fn forget_tree(root: &Path) {
    let root = crate::disk::canonical(root).unwrap_or_else(|_| root.to_path_buf());
    let root = crate::disk::slashed(&root).into_owned();
    forget(|p| recall(p).is_some_and(|s| s.contains_key(&root)));
}

/// Does this problem lie in the file, or come from something in it?
fn is_about(key: &str, path: &str) -> bool {
    key.match_indices(path).any(|(i, _)| {
        let edge = |c: Option<char>| c.is_none_or(|c| matches!(c, '|' | '(' | ')' | ' '));
        edge(key[..i].chars().next_back()) && edge(key[i + path.len()..].chars().next())
    })
}

/// What to print, if anything, for this event.
pub fn run(input: &str) -> Option<String> {
    let v: Value = serde_json::from_str(input).ok()?;
    let mut dir = PathBuf::from(v["cwd"].as_str()?);
    let event = v["hook_event_name"].as_str().unwrap_or("PostToolUse");
    let stop = matches!(event, "Stop" | "SubagentStop");
    // Nothing this session did happened between its last look and this.
    let theirs = matches!(event, "SessionStart" | "UserPromptSubmit");
    // It has already been sent back once: do not keep it from finishing.
    if stop && v["stop_hook_active"].as_bool() == Some(true) {
        return None;
    }
    // Others still work for it, and wake it up when they are done.
    let at_work = |t: &Value| matches!(t["type"].as_str(), Some("subagent" | "workflow" | "teammate")) && t["status"] == "running";
    if stop && v["background_tasks"].as_array().is_some_and(|t| t.iter().any(at_work)) {
        return None;
    }
    let shell = matches!(v["tool_name"].as_str(), Some("Bash" | "PowerShell"));
    // The files this tool surely wrote.
    let mut wrote: Vec<PathBuf> = vec![];
    if !stop && !theirs {
        if shell {
            let told = v["tool_response"]["bashEditDiff"]["changedFiles"].as_array();
            wrote.extend(told.into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from));
        } else if let Some(p) = v["tool_input"]["file_path"].as_str() {
            if !crate::project::supported(p) {
                return None;
            }
            let p = dir.join(p);
            // The edited file decides which worktree this is about.
            if let Some(d) = p.parent() {
                dir = d.to_path_buf();
            }
            wrote.push(p);
        }
    }
    if event == "SessionStart" {
        let old =
            |p: &Path| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|d| d > FORGET));
        forget(old);
    }
    // Without asking git, which takes as long as all the rest when nothing changed.
    let dir = crate::disk::canonical(&dir).unwrap_or(dir);
    let root = match dir.ancestors().find(|d| d.join(".git").exists()) {
        Some(d) => d.to_path_buf(),
        None => git::toplevel(&dir)?,
    };
    let name = crate::disk::slashed(&root).into_owned();
    let file = file_of(v["session_id"].as_str().unwrap_or(""));
    let was = file.as_deref().and_then(recall).and_then(|mut s| s.remove(&name));
    // Making the conversation shorter does not interrupt the work.
    if was.is_some() && v["source"] == "compact" {
        return None;
    }
    // Looked at before the files are read: what changes meanwhile is seen next time.
    let state = git::state(&root, change::matters)?;
    if let Some(w) = &was
        && w.mark == state.mark
        && (!stop || w.now.is_empty())
        && (!theirs || w.from == state.head)
    {
        return None;
    }
    let remember = |m: Memory| {
        if let Some(f) = &file {
            keep(f, &name, m);
        }
    };
    let known = was.as_ref().filter(|_| !theirs).map(|w| &w.from).filter(|f| **f != state.head && !f.is_empty());
    let from = known.filter(|f| git::only_commits(&root, f)).unwrap_or(&state.head).clone();
    if state.clean && from == state.head {
        remember(Memory { mark: state.mark, from, ..Memory::default() });
        return None;
    }
    let c = change::check(&root, Some(&from), None).ok()?;
    let all = answer::problem_keys(&c);
    if theirs {
        let now: BTreeSet<String> = was.map(|w| &w.now & &all).unwrap_or_default();
        remember(Memory { before: &all - &now, now, mark: state.mark, from });
        return None;
    }
    let was = was.unwrap_or_else(|| {
        // The first look comes after an edit: only what that file has to do with can be its doing.
        let wrote: Vec<String> = wrote
            .iter()
            .filter_map(|p| Some(crate::disk::canonical(p.parent()?).ok()?.join(p.file_name()?)))
            .filter_map(|p| Some(crate::disk::slashed(p.strip_prefix(&root).ok()?).into_owned()))
            .collect();
        let before = all.iter().filter(|k| !wrote.iter().any(|p| is_about(k, p))).cloned().collect();
        Memory { before, ..Memory::default() }
    });
    let ours = &all - &was.before;
    // What was mended and breaks again is this session's.
    let before = &was.before & &all;
    remember(Memory { before: before.clone(), now: ours.clone(), mark: state.mark, from });
    if ours.is_empty() || !stop && ours.is_subset(&was.now) {
        return None;
    }
    let skip = if stop { before } else { &was.now | &before };
    let text = answer::urgent(&c, &skip, stop)?;
    Some(if stop {
        json!({ "decision": "block", "reason": format!("The edits so far leave this broken:\n{text}\nFix it, or say why it is intended.") })
            .to_string()
    } else {
        let after = if shell { "after this command" } else { "after this edit" };
        json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": format!("codescope: {after}, still to fix:\n{text}") } })
            .to_string()
    })
}
