//! The few things needed from git, through the `git` command so that worktrees,
//! submodules and odd configurations behave exactly as they do for the user.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hunk {
    pub old: u32,
    pub old_len: u32,
    pub new: u32,
    pub new_len: u32,
}

/// One changed file. `None` on a side where it does not exist.
#[derive(Debug, Clone, Default)]
pub struct FileChange {
    pub old: Option<String>,
    pub new: Option<String>,
    pub hunks: Vec<Hunk>,
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// What git answers, as text.
pub fn said(root: &Path, args: &[&str]) -> Option<String> {
    Some(String::from_utf8_lossy(&git(root, args).ok()?).into_owned())
}

fn line(root: &Path, args: &[&str]) -> Option<String> {
    let s = String::from_utf8(git(root, args).ok()?).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Top of the working tree that contains `dir`.
pub fn toplevel(dir: &Path) -> Option<PathBuf> {
    line(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

/// The commit where this branch left the default branch.
pub fn branch_point(root: &Path) -> Option<(String, String)> {
    let head = line(root, &["rev-parse", "HEAD"])?;
    ["origin/HEAD", "origin/main", "origin/master", "main", "master"].iter().find_map(|b| {
        let c = line(root, &["merge-base", "HEAD", b])?;
        (c != head).then(|| (c, b.to_string()))
    })
}

/// The commit to compare with for a base the user named.
pub fn base(root: &Path, name: &str) -> Result<String, String> {
    if name.starts_with('-') {
        return Err(format!("not a commit: {name}"));
    }
    if let Some(c) = line(root, &["merge-base", "HEAD", name]) {
        return Ok(c);
    }
    let shallow = line(root, &["rev-parse", "--is-shallow-repository"]).as_deref() == Some("true");
    let tip = line(root, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]);
    // A merge says what it merged, even where the history is cut off below it.
    let head = git(root, &["cat-file", "commit", "HEAD"]).unwrap_or_default();
    let head = String::from_utf8_lossy(&head).into_owned();
    let parents: Vec<&str> = head.lines().take_while(|l| !l.is_empty()).filter_map(|l| l.strip_prefix("parent ")).collect();
    match tip {
        Some(t) if parents.len() > 1 && parents.contains(&t.as_str()) => return Ok(t),
        // Not the tip: what others did there since would look as if undone here.
        Some(t) if !shallow => return Ok(t),
        _ => {}
    }
    // GitHub checks a pull request out as its merge into the branch it is for.
    let short = name.strip_prefix("origin/").unwrap_or(name);
    if tip.is_none()
        && parents.len() == 2
        && std::env::var("GITHUB_BASE_REF").is_ok_and(|b| b == short)
        && let Some(c) = line(root, &["rev-parse", "--verify", "--quiet", "HEAD^1^{commit}"])
    {
        return Ok(c);
    }
    let what = match tip {
        Some(_) => format!("cannot tell where this branch left `{name}`"),
        None => format!("git does not know `{name}`"),
    };
    let known = line(root, &["remote"]).is_some_and(|r| r.lines().any(|r| name.starts_with(&format!("{r}/"))));
    Err(match (shallow, known) {
        (true, _) => format!(
            "{what}: this is a shallow clone, without the older commits.\n\
             In GitHub Actions give `actions/checkout` the setting `fetch-depth: 0`. Elsewhere run:\n  \
             git fetch --unshallow origin +refs/heads/{short}:refs/remotes/origin/{short}"
        ),
        (_, true) => format!("{what}. Fetch it first:\n  git fetch origin +refs/heads/{short}:refs/remotes/origin/{short}"),
        _ => what,
    })
}

pub fn has_head(root: &Path) -> bool {
    line(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_some()
}

/// What git says of the working tree, told apart by one number.
pub struct State {
    pub mark: u64,
    /// The last commit.
    pub head: String,
    /// No file that matters differs from the last commit.
    pub clean: bool,
}

/// The files that differ from the last commit: a cheap look, which reads none of them.
/// `None` without a commit.
pub fn state(root: &Path, matters: impl Fn(&str) -> bool) -> Option<State> {
    use std::hash::{Hash, Hasher};
    let out = git(
        root,
        &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=all", "--", "."],
    );
    let out = out.ok()?;
    let mut h = std::hash::DefaultHasher::new();
    let (mut clean, mut last) = (true, String::new());
    for l in String::from_utf8_lossy(&out).split('\0') {
        if let Some(head) = l.strip_prefix("# branch.oid ") {
            if head == "(initial)" {
                return None;
            }
            last = head.into();
            last.hash(&mut h);
        }
        let path = match l.get(..2) {
            Some("? ") => l.get(2..),
            Some("1 ") => l.splitn(9, ' ').nth(8),
            Some("u ") => l.splitn(11, ' ').nth(10),
            _ => None,
        };
        let Some(path) = path.filter(|p| matters(p)) else { continue };
        clean = false;
        path.hash(&mut h);
        if let Ok(m) = std::fs::metadata(root.join(path)) {
            m.len().hash(&mut h);
            m.modified().ok().hash(&mut h);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                (m.ino(), m.ctime(), m.ctime_nsec()).hash(&mut h);
            }
        }
    }
    Some(State { mark: h.finish(), head: last, clean })
}

/// Were commits made here all that happened to the branch since `from` was its last one?
pub fn only_commits(root: &Path, from: &str) -> bool {
    let Some(log) = line(root, &["reflog", "-n", "60", "--format=%H %gs", "HEAD"]) else { return false };
    let mut steps = log.lines().take_while(|l| !l.starts_with(from));
    let made = steps.all(|l| l.split_once(' ').is_some_and(|(_, s)| s.starts_with("commit") && !s.starts_with("commit (merge)")));
    made && log.lines().any(|l| l.starts_with(from)) && line(root, &["merge-base", "HEAD", from]).as_deref() == Some(from)
}

/// Files of which something else is staged than is on disk now, so that a commit
/// takes what nobody looked at.
pub fn staged(root: &Path) -> Vec<String> {
    let out = git(root, &["status", "--porcelain=v2", "-z", "--untracked-files=no", "--no-renames", "--ignore-submodules=all", "--", "."]);
    let out = out.unwrap_or_default();
    let both = |l: &&str| l.starts_with("1 ") && l.as_bytes().get(2..4).is_some_and(|b| !b.contains(&b'.'));
    String::from_utf8_lossy(&out).split('\0').filter(both).filter_map(|l| l.splitn(9, ' ').nth(8)).map(str::to_string).collect()
}

/// Does an ignore rule cover this file, which is not there? Then a tool makes it.
pub fn is_ignored(root: &Path, p: &Path) -> bool {
    let named = |e: &str| format!("{}{e}", p.display());
    let ask = ["", ".ts", ".tsx", ".js", ".d.ts"].map(named);
    let run =
        Command::new("git").arg("-C").arg(root).args(["check-ignore", "--"]).args(ask).stdout(Stdio::null()).stderr(Stdio::null()).status();
    run.is_ok_and(|s| s.success())
}

/// Files git keeps although an ignore rule matches them.
pub fn kept(root: &Path) -> Vec<String> {
    let all = git(root, &["ls-files", "-z", "--cached", "--ignored", "--exclude-standard"]).unwrap_or_default();
    String::from_utf8_lossy(&all).split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect()
}

/// Every difference between `commit` and the working tree, untracked files included.
/// Paths are relative to `root`.
pub fn changes(root: &Path, commit: &str) -> Result<Vec<FileChange>, String> {
    let diff =
        git(root, &["diff", "--relative", "-U0", "-M", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/", commit, "--"])?;
    let mut out = parse_diff(&String::from_utf8_lossy(&diff));
    let new = git(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    for p in String::from_utf8_lossy(&new).split('\0') {
        // A folder is another checkout inside this one, with changes of its own.
        if p.is_empty() || p.ends_with('/') {
            continue;
        }
        out.push(FileChange { old: None, new: Some(p.to_string()), hunks: vec![] });
    }
    Ok(out)
}

fn parse_diff(text: &str) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = vec![];
    // Lines of a hunk still to skip, so that content is never read as a header.
    let mut skip = 0;
    for l in text.lines() {
        if skip > 0 {
            if l.starts_with('-') || l.starts_with('+') {
                skip -= 1;
            }
            continue;
        }
        if let Some(rest) = l.strip_prefix("diff --git ") {
            // Empty and mode-only changes have no `---` line: read the names here.
            let half = rest.len() / 2;
            let (a, b) = (&rest[..half], rest.get(half + 1..).unwrap_or(""));
            let same = a.strip_prefix("a/").is_some() && a.get(2..) == b.get(2..);
            out.push(FileChange { old: same.then(|| a[2..].to_string()), new: same.then(|| b[2..].to_string()), hunks: vec![] });
            continue;
        }
        let Some(c) = out.last_mut() else { continue };
        let name = |s: &str, p: &str| s.trim_end_matches('\t').strip_prefix(p).map(str::to_string);
        if l.starts_with("new file") {
            c.old = None;
        } else if l.starts_with("deleted file") {
            c.new = None;
        } else if let Some(p) = l.strip_prefix("rename from ") {
            c.old = Some(p.to_string());
        } else if let Some(p) = l.strip_prefix("rename to ") {
            c.new = Some(p.to_string());
        } else if let Some(p) = l.strip_prefix("--- ") {
            c.old = name(p, "a/");
        } else if let Some(p) = l.strip_prefix("+++ ") {
            c.new = name(p, "b/");
        } else if let Some(h) = l.strip_prefix("@@ -")
            && let Some(h) = parse_hunk(h)
        {
            skip = h.old_len + h.new_len;
            c.hunks.push(h);
        }
    }
    out
}

fn parse_hunk(s: &str) -> Option<Hunk> {
    let mut it = s.split(' ');
    let pair = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let (old, old_len) = pair(it.next()?)?;
    let (new, new_len) = pair(it.next()?.strip_prefix('+')?)?;
    Some(Hunk { old, old_len, new, new_len })
}

/// Contents of files at `commit`, in one git process.
pub fn show(root: &Path, commit: &str, paths: &[&str]) -> Result<Vec<Option<String>>, String> {
    let prefix = line(root, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let ask: String = paths.iter().map(|p| format!("{commit}:{prefix}{p}\n")).collect();
    let writer = std::thread::spawn(move || stdin.write_all(ask.as_bytes()));
    let out = child.wait_with_output().map_err(|e| e.to_string())?.stdout;
    let _ = writer.join();
    let mut at = 0;
    let mut res = vec![];
    for _ in paths {
        let Some(nl) = out[at..].iter().position(|b| *b == b'\n') else {
            return Err("git gave a short answer".into());
        };
        let head = String::from_utf8_lossy(&out[at..at + nl]).to_string();
        at += nl + 1;
        match head.rsplit(' ').next().and_then(|n| n.parse::<usize>().ok()) {
            Some(n) if !head.ends_with("missing") => {
                res.push(Some(String::from_utf8_lossy(&out[at..at + n]).to_string()));
                at += n + 1;
            }
            _ => res.push(None),
        }
    }
    Ok(res)
}

/// Where an old line is now. `None` if it was changed or deleted.
pub fn moved(hunks: &[Hunk], line: u32) -> Option<u32> {
    let mut shift = 0i64;
    for h in hunks {
        // With no old lines, `old` names the line the insertion follows.
        let start = if h.old_len == 0 { h.old + 1 } else { h.old };
        if line < start {
            break;
        }
        if line < start + h.old_len {
            return None;
        }
        shift += h.new_len as i64 - h.old_len as i64;
    }
    Some((line as i64 + shift) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_renames_deletions_and_lookalike_content() {
        let d = parse_diff(
            "diff --git a/a.ts b/b.ts\nsimilarity index 90%\nrename from a.ts\nrename to b.ts\n--- a/a.ts\n+++ b/b.ts\n@@ -3 +3,2 @@ x\n--- a/fake.ts\n+one\n+two\ndiff --git a/gone.ts b/gone.ts\ndeleted file mode 100644\n--- a/gone.ts\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\ndiff --git a/empty.ts b/empty.ts\nnew file mode 100644\n",
        );
        assert_eq!(d.len(), 3);
        assert_eq!((d[0].old.as_deref(), d[0].new.as_deref()), (Some("a.ts"), Some("b.ts")));
        assert_eq!(d[0].hunks, [Hunk { old: 3, old_len: 1, new: 3, new_len: 2 }]);
        assert_eq!((d[1].old.as_deref(), d[1].new.as_deref()), (Some("gone.ts"), None));
        assert_eq!((d[2].old.as_deref(), d[2].new.as_deref()), (None, Some("empty.ts")));
    }

    #[test]
    fn maps_old_lines_to_new() {
        let h = [Hunk { old: 3, old_len: 1, new: 3, new_len: 2 }, Hunk { old: 10, old_len: 0, new: 12, new_len: 1 }];
        assert_eq!(moved(&h, 2), Some(2));
        assert_eq!(moved(&h, 3), None);
        assert_eq!(moved(&h, 4), Some(5));
        assert_eq!(moved(&h, 10), Some(11));
        assert_eq!(moved(&h, 11), Some(13));
    }
}
