//! Adds codescope to an agent's settings in this project. Settings belong to the
//! user: a file that cannot be read as plain JSON is left alone, and what was
//! there before stays as it was written.

use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const AGENTS: &[&str] = &["claude", "codex", "cursor", "vscode"];

const EDIT: &str = "Edit|Write|MultiEdit";
const SHELL: &str = "Bash|PowerShell";
const EDIT_OR_SHELL: &str = "Edit|Write|MultiEdit|Bash|PowerShell";

/// The file's text without the mark some editors begin it with, and what it holds.
fn read(path: &Path) -> Result<(String, Map<String, Value>), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let text = text.trim_start_matches('\u{feff}').to_string();
    if text.trim().is_empty() {
        return Ok((String::new(), Map::new()));
    }
    match serde_json::from_str(&text) {
        Ok(Value::Object(m)) => Ok((text, m)),
        _ => Err(format!("{} is not plain JSON (perhaps it has comments), so it was left as it is", path.display())),
    }
}

/// Writes beside the file and swaps it in, so a crash cannot leave half a file.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let e = |e: std::io::Error| format!("{}: {e}", path.display());
    // Follow a link, so that it stays one.
    let path = crate::disk::canonical(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(e)?;
    }
    let tmp = path.with_extension("codescope-tmp");
    std::fs::write(&tmp, text).map_err(e)?;
    if let Ok(m) = std::fs::metadata(&path) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, &path).map_err(e)
}

/// Nothing but ours was in it. Its folder goes too, if that leaves it empty.
fn drop_file(path: &Path) -> Result<String, String> {
    std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(d) = path.parent().filter(|d| d.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))) {
        let _ = std::fs::remove_dir(d);
    }
    Ok(format!("{}: removed, nothing else was in it", path.display()))
}

/// Changes a JSON settings file and says what happened.
fn edit(path: &Path, f: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>) -> Result<String, String> {
    let (text, old) = read(path)?;
    let mut new = old.clone();
    f(&mut new)?;
    if new == old {
        return Ok(format!("{}: nothing to change", path.display()));
    }
    if new.is_empty() {
        return drop_file(path);
    }
    write(path, &crate::json::rewrite(&text, &new))?;
    Ok(format!("{}: updated", path.display()))
}

fn object<'a>(m: &'a mut Map<String, Value>, k: &str) -> Result<&'a mut Map<String, Value>, String> {
    m.entry(k).or_insert_with(|| json!({})).as_object_mut().ok_or(format!("`{k}` is not an object, so nothing was changed"))
}

fn server(path: &Path, key: &str, entry: Value, add: bool) -> Result<String, String> {
    edit(path, |m| {
        if add {
            let of = object(m, key)?;
            // What somebody added to it stays, `env` for example.
            match (of.get_mut("codescope").and_then(Value::as_object_mut), entry) {
                (Some(old), Value::Object(new)) => old.extend(new),
                (_, entry) => _ = of.insert("codescope".into(), entry),
            }
        } else if let Some(s) = m.get_mut(key).and_then(Value::as_object_mut) {
            if s.shift_remove("codescope").is_some() && s.is_empty() {
                m.shift_remove(key);
            }
        }
        Ok(())
    })
}

fn is_ours(hook: &Value) -> bool {
    const ENDS: [&str; 5] = ["codescope hook", "codescope\" hook", "codescope.exe hook", "codescope.exe\" hook", "codescope-mcp hook"];
    hook["command"].as_str().is_some_and(|c| ENDS.iter().any(|e| c.ends_with(e)))
}

/// When the hook runs. `quick`: it starts at once. Through npx it takes too long for
/// every shell command, and what one broke is then found at the next edit or the end.
fn events(quick: bool) -> Vec<(&'static str, Option<&'static str>)> {
    let mut v = vec![("SessionStart", None), ("UserPromptSubmit", None)];
    v.push(("PostToolUse", Some(if quick { EDIT_OR_SHELL } else { EDIT })));
    if quick {
        // A command that failed may have changed files all the same.
        v.push(("PostToolUseFailure", Some(SHELL)));
    }
    v.push(("Stop", None));
    v
}

fn hooks(path: &Path, command: &str, add: bool) -> Result<String, String> {
    edit(path, |m| {
        if !add && !m.contains_key("hooks") {
            return Ok(());
        }
        let all = object(m, "hooks")?;
        let wanted = if add { events(!command.starts_with("npx ")) } else { vec![] };
        // What an older version put anywhere goes, and the new one takes its place.
        let mut places: Vec<(String, usize)> = vec![];
        let names: Vec<String> = all.keys().cloned().collect();
        for event in names {
            let Some(list) = all[&event].as_array_mut() else {
                if wanted.iter().any(|w| w.0 == event) {
                    return Err(format!("`hooks.{event}` is not a list, so nothing was changed"));
                }
                continue;
            };
            let mut i = 0;
            let had = list.len();
            while i < list.len() {
                let Some(of) = list[i]["hooks"].as_array_mut().filter(|h| h.iter().any(is_ours)) else {
                    i += 1;
                    continue;
                };
                of.retain(|h| !is_ours(h));
                if of.is_empty() {
                    list.remove(i);
                    places.push((event.clone(), i));
                } else {
                    i += 1;
                }
            }
            if list.is_empty() && had > 0 && !wanted.iter().any(|w| w.0 == event) {
                all.shift_remove(&event);
            }
        }
        for (event, matcher) in wanted {
            let mut group = json!({ "hooks": [{ "type": "command", "command": command, "timeout": 20 }] });
            if let Some(x) = matcher {
                group["matcher"] = x.into();
            }
            let list = all.entry(event).or_insert_with(|| json!([])).as_array_mut().expect("looked at above");
            let at = places.iter().find(|p| p.0 == event).map_or(list.len(), |p| p.1.min(list.len()));
            list.insert(at, group);
        }
        if all.is_empty() {
            m.shift_remove("hooks");
        }
        Ok(())
    })
}

/// TOML keeps comments, so it is changed as text: one block of our own.
fn codex(path: &Path, command: &[String], add: bool) -> Result<String, String> {
    let old = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    const HEAD: &str = "[mcp_servers.codescope]";
    let mut kept = vec![];
    let mut ours = false;
    for l in old.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            ours = t.starts_with(HEAD) || !add && t.starts_with("[mcp_servers.codescope.");
        }
        if !ours {
            kept.push(l);
        }
    }
    let mut new = kept.join("\n").trim_end().to_string();
    if add {
        if !new.is_empty() {
            new += "\n\n";
        }
        let args: Vec<_> = command[1..].iter().map(String::as_str).chain(["serve"]).map(|a| json!(a).to_string()).collect();
        new += &format!("{HEAD}\ncommand = {}\nargs = [{}]", json!(command[0]), args.join(", "));
    }
    if !new.is_empty() {
        new += "\n";
    }
    if new == old || new.is_empty() && old.is_empty() {
        return Ok(format!("{}: nothing to change", path.display()));
    }
    if new.is_empty() {
        return drop_file(path);
    }
    write(path, &new)?;
    Ok(format!("{}: updated", path.display()))
}

/// How an agent should start this program. These settings are often committed, so
/// a name that works on every machine comes before a path on this one.
/// `launcher` is the script npm starts, which then starts `exe`.
pub fn command(exe: &Path, launcher: Option<&Path>, path: &[PathBuf]) -> Vec<String> {
    let real = |p: &Path| p.canonicalize().ok();
    let me = [real(exe), launcher.and_then(real)];
    // npx runs from its cache and puts that on the PATH, for as long as it runs.
    let passing = |p: &Path| p.components().any(|c| c.as_os_str() == "_npx");
    let named = |d: &PathBuf| {
        !passing(d)
            && ["codescope", "codescope.exe", "codescope.cmd"]
                .iter()
                .any(|n| real(&d.join(n)).is_some_and(|p| me.contains(&Some(p.clone())) || launcher.is_some() && n.ends_with(".cmd")))
    };
    if path.iter().any(named) {
        vec!["codescope".into()]
    } else if launcher.is_some() {
        ["npx", "-y", "codescope-mcp"].map(String::from).to_vec()
    } else {
        vec![exe.to_string_lossy().into_owned()]
    }
}

/// Sets one agent up for the project at `root`, or takes that back: what was done to
/// each file, or why nothing was.
pub fn set(root: &Path, agent: &str, command: &[String], add: bool) -> Result<Vec<Result<String, String>>, String> {
    let args: Vec<&str> = command[1..].iter().map(String::as_str).chain(["serve"]).collect();
    let entry = json!({ "command": command[0], "args": args });
    let quoted: Vec<String> = command.iter().map(|c| if c.contains(' ') { format!("\"{c}\"") } else { c.clone() }).collect();
    let hook = format!("{} hook", quoted.join(" "));
    let json = |file: &str, key: &str| {
        let by_hand = format!("Add to it yourself: {}", json!({ key: { "codescope": &entry } }));
        by_hand_too(server(&root.join(file), key, entry.clone(), add), &root.join(file), add, by_hand)
    };
    Ok(match agent {
        "claude" => {
            let file = root.join(".claude/settings.json");
            let on: Vec<_> = events(command[0] != "npx").iter().map(|e| e.1.map_or(e.0.into(), |m| format!("{} ({m})", e.0))).collect();
            let by_hand = format!("Add to it yourself: the command `{hook}` as a hook for {}", on.join(", "));
            if !add {
                crate::hook::forget_tree(root);
            }
            vec![json(".mcp.json", "mcpServers"), by_hand_too(hooks(&file, &hook, add), &file, add, by_hand)]
        }
        "cursor" => vec![json(".cursor/mcp.json", "mcpServers")],
        "vscode" => vec![json(".vscode/mcp.json", "servers")],
        "codex" => vec![codex(&root.join(".codex/config.toml"), command, add)],
        a => return Err(format!("unknown agent `{a}`: use {}", AGENTS.join(", "))),
    })
}

/// Says with a failure what is left to do. Nothing is, where there is nothing of ours to take out.
fn by_hand_too(did: Result<String, String>, file: &Path, add: bool, how: String) -> Result<String, String> {
    did.or_else(|e| match add {
        true => Err(format!("{e}.\n  {how}")),
        false if !std::fs::read_to_string(file).is_ok_and(|t| t.contains("codescope")) => {
            Ok(format!("{}: nothing to change", file.display()))
        }
        false => Err(format!("{e}. Take the lines that name codescope out yourself")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("codescope-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn by_name() -> Vec<String> {
        vec!["codescope".into()]
    }

    #[test]
    fn agents_get_a_command_that_works_elsewhere_too() {
        let d = dir("command");
        let put = |p: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
            p
        };
        let exe = put("lib/node_modules/codescope-mcp-x/bin/codescope");
        let script = put("lib/node_modules/codescope-mcp/codescope.js");
        assert_eq!(command(&exe, None, &[]), [exe.to_string_lossy()]);
        assert_eq!(command(&exe, None, &[exe.parent().unwrap().into()]), ["codescope"]);
        assert_eq!(command(&exe, Some(&script), &[]), ["npx", "-y", "codescope-mcp"]);
        #[cfg(unix)]
        {
            for bin in ["bin", "_npx/1/node_modules/.bin"] {
                std::fs::create_dir_all(d.join(bin)).unwrap();
                std::os::unix::fs::symlink(&script, d.join(bin).join("codescope")).unwrap();
            }
            assert_eq!(command(&exe, Some(&script), &[d.join("bin")]), ["codescope"]);
            assert_eq!(command(&exe, Some(&script), &[d.join("_npx/1/node_modules/.bin")]), ["npx", "-y", "codescope-mcp"]);
        }
        // Another program of that name is not this one.
        put("other/codescope");
        assert_eq!(command(&exe, Some(&script), &[d.join("other")]), ["npx", "-y", "codescope-mcp"]);

        let npx = command(&exe, Some(&script), &[]);
        for agent in AGENTS {
            set(&d, agent, &npx, true).unwrap();
        }
        let read = |p: &str| std::fs::read_to_string(d.join(p)).unwrap();
        assert!(read(".claude/settings.json").contains("\"npx -y codescope-mcp hook\""));
        assert!(read(".codex/config.toml").contains("command = \"npx\"\nargs = [\"-y\", \"codescope-mcp\", \"serve\"]"));
        // Installed properly later: one entry, not two.
        set(&d, "claude", &by_name(), true).unwrap();
        assert!(!read(".claude/settings.json").contains("npx") && !read(".mcp.json").contains("npx"));
        // Nobody else's settings were there, so nothing stays behind.
        for agent in AGENTS {
            set(&d, agent, &npx, false).unwrap();
        }
        for f in [".mcp.json", ".claude", ".cursor", ".codex", ".vscode"] {
            assert!(!d.join(f).exists(), "{f} is still there");
        }
    }

    #[test]
    fn keeps_what_was_there_and_undoes_itself() {
        let d = dir("keep");
        let settings = d.join(".claude/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let before = "{\n    \"zeta\": 1,\n    \"hooks\": {\n        \"Stop\": [\n            {\n                \"hooks\": [\n                    {\n                        \"type\": \"command\",\n                        \"command\": \"mine\"\n                    }\n                ]\n            }\n        ]\n    },\n    \"alpha\": 2\n}\n";
        std::fs::write(&settings, before).unwrap();
        set(&d, "claude", &by_name(), true).unwrap();
        let once = std::fs::read_to_string(&settings).unwrap();
        assert!(once.contains("\"mine\"") && once.contains("codescope hook") && once.find("zeta") < once.find("alpha"));
        set(&d, "claude", &by_name(), true).unwrap();
        assert_eq!(once, std::fs::read_to_string(&settings).unwrap(), "installing twice changes nothing");
        set(&d, "claude", &by_name(), false).unwrap();
        assert_eq!(before, std::fs::read_to_string(&settings).unwrap(), "uninstalling restores the file exactly");
    }

    #[test]
    fn an_older_hook_is_replaced_wherever_it_is() {
        let d = dir("older");
        let p = d.join(".claude/settings.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        // One of ours beside one of theirs, one alone, and one for an event no longer used.
        let text = r#"{"hooks": {
  "PostToolUse": [
    {"matcher": "Edit", "hooks": [{"type": "command", "command": "/old/codescope hook"}]},
    {"matcher": "Write", "hooks": [{"type":"command","command":"mine"}, {"type": "command", "command": "npx -y codescope-mcp hook"}]}
  ],
  "PreToolUse": [{"hooks": [{"type": "command", "command": "codescope hook"}]}]
}}"#;
        std::fs::write(&p, text).unwrap();
        set(&d, "claude", &by_name(), true).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["hooks"]["PostToolUse"][0]["matcher"], "Edit|Write|MultiEdit|Bash|PowerShell");
        assert_eq!(v["hooks"]["PostToolUse"][1]["hooks"], json!([{"type": "command", "command": "mine"}]));
        assert!(v["hooks"].get("PreToolUse").is_none() && t.matches("codescope hook").count() == 5, "{t}");
        assert!(!t.contains("/old/") && !t.contains("npx") && t.contains("{\"type\":\"command\",\"command\":\"mine\"}"), "{t}");
        // Through npx it is too slow to run after every command.
        set(&d, "claude", &["npx", "-y", "codescope-mcp"].map(String::from), true).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(!t.contains("Bash") && !t.contains("PostToolUseFailure") && t.contains("UserPromptSubmit"), "{t}");
        set(&d, "claude", &by_name(), false).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("mine") && !t.contains("codescope"), "{t}");
    }

    #[test]
    fn what_was_added_to_our_entry_stays() {
        let d = dir("env");
        let p = d.join(".mcp.json");
        std::fs::write(&p, "{\"mcpServers\":{\"codescope\":{\"command\":\"/x/codescope\",\"args\":[\"serve\"],\"env\":{\"A\":\"1\"}}}}")
            .unwrap();
        set(&d, "claude", &by_name(), true).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert_eq!(t, "{\"mcpServers\":{\"codescope\":{\"command\":\"codescope\",\"args\":[\"serve\"],\"env\":{\"A\":\"1\"}}}}");
    }

    #[test]
    fn leaves_files_with_comments_alone() {
        let d = dir("comments");
        let p = d.join(".vscode/mcp.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let text = "{\n  // my servers\n  \"servers\": {}\n}\n";
        std::fs::write(&p, text).unwrap();
        let said = set(&d, "vscode", &by_name(), true).unwrap();
        assert!(said[0].as_ref().unwrap_err().contains("left as it is"));
        assert!(said[0].as_ref().unwrap_err().contains("\"codescope\""), "it says what to add");
        assert_eq!(text, std::fs::read_to_string(&p).unwrap());
        assert!(set(&d, "vscode", &by_name(), false).unwrap()[0].is_ok(), "nothing of ours is in it");
    }

    #[test]
    fn toml_keeps_comments_and_other_servers() {
        let d = dir("toml");
        let p = d.join(".codex/config.toml");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let text = "# mine\nmodel = \"x\"\n\n[mcp_servers.other]\ncommand = \"o\" # keep\n";
        std::fs::write(&p, text).unwrap();
        set(&d, "codex", &by_name(), true).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.starts_with(text) && t.contains("[mcp_servers.codescope]"));
        set(&d, "codex", &by_name(), false).unwrap();
        assert_eq!(text, std::fs::read_to_string(&p).unwrap());
    }
}
