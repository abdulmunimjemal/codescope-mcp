//! The MCP server: one JSON message per line on stdin and stdout. It speaks
//! both the handshake versions of the protocol and the stateless one after.

use crate::project::{Cache, load};
use crate::{answer, change, explore, git, rename, routes, survey};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MODERN: &str = "2026-07-28";

const INSTRUCTIONS: &str = "Answers come from the files as they are now; there is no index to build or refresh. \
After editing code, call codescope with do=check: it says what the edits broke and which tests to run. \
Before changing something shared, do=uses says who depends on it. In code you do not know, start with do=explore.";

const DOES: &[&str] = &[
    "check", "uses", "explore", "find", "show", "tests", "callers", "calls", "path", "family", "routes", "history", "rename", "map",
    "unused",
];

fn tool() -> Value {
    json!({
        "name": "codescope",
        "title": "CodeScope",
        "description": "Follows code by meaning, not text: real imports, scopes and types in JavaScript, TypeScript, Python, Java, C#, C, C++, Rust, PHP and Go; \
    by name only in Ruby, Kotlin, Swift, Scala, Dart, Shell and others. Always reads the current files.\n\
    - check: compare the working tree with git and report what your edits broke (renamed or removed things still in use, \
    wrong imports, members that do not exist, wrong numbers of arguments or values, web addresses that nothing answers), what they affect, and which tests to run. Use after editing.\n\
    - uses: everything that uses a function, method, type, field or constant, with the code of each line. Use before changing it, instead of grep.\n\
    - explore: how something works, from a question in words: the likeliest code, and how it hangs together.\n\
    - find: the likeliest definitions for some words, without their code.\n\
    - show: source of definitions with what they use and who uses them; or the outline of a file.\n\
    - tests: the test files that run a definition, likeliest first.\n\
    - callers, calls: who calls it, or what it calls, several steps far. path: how one definition leads to another.\n\
    - family: types above and below a type, or the same method on them.\n\
    - routes: web addresses, what answers each and who asks for it.\n\
    - history: who changed it and why, and which files change along with it.\n\
    - rename: every edit a new name needs, proven on the whole project; nothing is written.\n\
    - map: the project at a glance. unused: what nothing uses.\n\
    Answers say when something could not be determined.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "do": { "type": "string", "enum": DOES },
                "what": { "type": "string", "description": "`name`, `Owner.name`, `file:name` or `file:line`. For find and explore: words. For show also a file, or several names separated by commas. For path: two names. For history also a file. For routes: an address, a method or a file; for unused: a folder; both may be left out." },
                "new": { "type": "string", "description": "For rename: the new name." },
                "base": { "type": "string", "description": "For check: branch or commit to compare with. Default: the last commit, or the branch point if nothing is uncommitted." },
                "all": { "type": "boolean", "description": "Do not shorten long lists." },
                "root": { "type": "string", "description": "Project directory, if it is not the one this server was started in (for example another worktree)." }
            },
            "required": ["do"],
            "additionalProperties": false
        },
        "annotations": { "readOnlyHint": true, "idempotentHint": true, "openWorldHint": false }
    })
}

/// Runs one question. `Err` is something the caller can correct.
pub fn ask(args: &Value, dir: &Path, cache: &Cache) -> Result<String, String> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let dir = text("root").map_or(dir.to_path_buf(), |r| dir.join(r));
    if !dir.is_dir() {
        return Err(format!("no such directory: {}", dir.display()));
    }
    let root = git::toplevel(&dir).unwrap_or(dir.clone());
    let all = args.get("all").and_then(Value::as_bool).unwrap_or(false);
    let what = || match text("what") {
        Some(w) => Ok(crate::project::from_here(&root, &dir, w)),
        None => Err("`what` is needed: a name, Owner.name, file:name or file:line".to_string()),
    };
    match text("do") {
        Some("check") => Ok(answer::check(&change::check(&root, text("base"), Some(cache))?, all)),
        Some("find") => what().map(|w| answer::find(&load(&root, Some(cache)), &w, all)),
        Some("uses") => what().map(|w| answer::uses_of(&load(&root, Some(cache)), &w, all)),
        Some("show") => what().map(|w| answer::show(&load(&root, Some(cache)), &w, all)),
        Some("tests") => what().map(|w| answer::tests_of(&load(&root, Some(cache)), &w, all)),
        Some("explore") => what().map(|w| explore::explore(&load(&root, Some(cache)), &w, all)),
        Some("path") => what().map(|w| explore::path(&load(&root, Some(cache)), &w)),
        Some("callers") => what().map(|w| explore::tree(&load(&root, Some(cache)), &w, false, all)),
        Some("calls") => what().map(|w| explore::tree(&load(&root, Some(cache)), &w, true, all)),
        Some("family") => what().map(|w| explore::family(&load(&root, Some(cache)), &w, all)),
        Some("history") => what().map(|w| explore::history(&load(&root, Some(cache)), &w, all)),
        Some("routes") => Ok(routes::routes(&load(&root, Some(cache)), &what().unwrap_or_default(), all)),
        Some("map") => Ok(survey::map(&load(&root, Some(cache)), all)),
        Some("unused") => Ok(survey::unused(&load(&root, Some(cache)), &what().unwrap_or_default(), all)),
        Some("rename") => {
            let new = text("new").ok_or("`new` is needed: the new name")?;
            let t = rename::rename(&root, &what()?, new, false, all, Some(cache))?;
            Ok(t.replace("`--write` does it", &format!("`codescope rename {} {new} --write` in a shell does it", what()?)))
        }
        Some(o) => Err(format!("`do` is one of {}, not `{o}`", DOES.join(", "))),
        None => Err(format!("`do` is needed: one of {}", DOES.join(", "))),
    }
}

fn error(code: i32, message: &str) -> Value {
    json!({ "error": { "code": code, "message": message } })
}

fn answer_to(msg: &Value, dir: &Path, cache: &Cache) -> Value {
    let params = &msg["params"];
    let version = params["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str();
    if let Some(v) = version
        && v != MODERN
        && !LEGACY.contains(&v)
    {
        let supported: Vec<&str> = std::iter::once(MODERN).chain(LEGACY.iter().copied()).collect();
        return json!({ "error": { "code": -32022, "message": "Unsupported protocol version", "data": { "supported": supported, "requested": v } } });
    }
    let me = json!({ "name": "codescope", "version": env!("CARGO_PKG_VERSION") });
    let mut result = match msg["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let v = if LEGACY.contains(&asked) { asked } else { LEGACY[0] };
            return json!({ "result": { "protocolVersion": v, "capabilities": { "tools": {} }, "serverInfo": me, "instructions": INSTRUCTIONS } });
        }
        "server/discover" => json!({
            "supportedVersions": [MODERN],
            "capabilities": { "tools": {} },
            "_meta": { "io.modelcontextprotocol/serverInfo": me },
            "instructions": INSTRUCTIONS,
            "ttlMs": 3_600_000,
            "cacheScope": "public"
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [tool()], "ttlMs": 3_600_000, "cacheScope": "public" }),
        "tools/call" => {
            if params["name"].as_str() != Some("codescope") {
                return error(-32602, &format!("Unknown tool: {}", params["name"].as_str().unwrap_or("")));
            }
            let got = catch_unwind(AssertUnwindSafe(|| ask(&params["arguments"], dir, cache)))
                .unwrap_or_else(|_| Err("codescope failed on this question; other questions still work".into()));
            let (text, bad) = match got {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            json!({ "content": [{ "type": "text", "text": text.trim_end() }], "isError": bad })
        }
        m => return error(-32601, &format!("Method not found: {m}")),
    };
    // Older clients never ask for a version this way, and do not expect these.
    if version == Some(MODERN) {
        result["resultType"] = "complete".into();
    } else if let Some(o) = result.as_object_mut() {
        o.shift_remove("ttlMs");
        o.shift_remove("cacheScope");
    }
    json!({ "result": result })
}

/// What a message gets back, if anything.
fn reply(line: &[u8], dir: &Path, cache: &Cache) -> Option<Value> {
    let (mut r, id) = match serde_json::from_slice::<Value>(line) {
        Err(e) => (error(-32700, &format!("Parse error: {e}")), Value::Null),
        // An answer to something we never asked.
        Ok(m) if m.get("result").is_some() || m.get("error").is_some() => return None,
        Ok(m) if !m["method"].is_string() => {
            let id = m.get("id").filter(|i| i.is_string() || i.is_number());
            (error(-32600, "Invalid Request: a message is an object with a `method`"), id.cloned().unwrap_or_default())
        }
        // Without an id it is a notification, which gets no reply.
        Ok(m) => (answer_to(&m, dir, cache), m.get("id").is_some().then(|| m["id"].clone())?),
    };
    r["id"] = id;
    r["jsonrpc"] = "2.0".into();
    Some(r)
}

pub fn serve(dir: PathBuf) {
    let cache = Cache::default();
    let (stdin, mut stdout) = (std::io::stdin().lock(), std::io::stdout());
    for line in stdin.split(b'\n') {
        let Ok(line) = line else { break };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Some(r) = reply(&line, &dir, &cache) else { continue };
        if writeln!(stdout, "{r}").and_then(|_| stdout.flush()).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_gets_an_answer_and_nothing_else_does() {
        let of = |m: Value| reply(m.to_string().as_bytes(), Path::new("."), &Cache::default());
        let none = of(json!({"jsonrpc": "2.0", "id": 1})).unwrap();
        assert_eq!((&none["error"]["code"], &none["id"]), (&json!(-32600), &json!(1)));
        assert_eq!(of(json!([1])).unwrap()["id"], Value::Null);
        assert_eq!(of(json!({"id": 2, "method": "ping"})).unwrap(), json!({"result": {}, "id": 2, "jsonrpc": "2.0"}));
        assert_eq!(of(json!({"method": "notifications/initialized"})), None);
        assert_eq!(of(json!({"id": 3, "result": {}})), None);
    }
}
