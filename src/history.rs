//! What git remembers: which files change together, and how often something had to be fixed.
//! Read when it is asked for. Nothing is kept.

use rustc_hash::FxHashMap;
use std::path::Path;

pub struct Commit {
    pub id: String,
    /// Seconds since 1970.
    pub when: i64,
    pub who: String,
    pub subject: String,
    pub files: Vec<String>,
}

/// How far back a question looks.
const COMMITS: &str = "--skip=6000";
/// A commit of more files is a rename, a new format or a release, and says nothing of two of them.
const WIDE: usize = 40;

/// The last commits of the project that touched one of `files`, or any at all, newest first.
pub fn commits(root: &Path, files: &[&str], most: usize) -> Vec<Commit> {
    let ask = |a: &[&str]| crate::git::said(root, a).unwrap_or_default();
    let from = ask(&["rev-list", "-n", "1", COMMITS, "HEAD"]);
    let range = if from.trim().is_empty() { "HEAD".to_string() } else { format!("{}..HEAD", from.trim()) };
    let most = most.to_string();
    let mut args = vec![
        "--literal-pathspecs",
        "log",
        "--no-merges",
        "--no-renames",
        "--full-diff",
        "--relative",
        "--name-only",
        "--format=%x01%h%x02%ct%x02%an%x02%s",
        "-n",
        &most,
        &range,
        "--",
    ];
    args.extend(files);
    let read = |c: &str| {
        let (head, files) = c.split_once('\n').unwrap_or((c, ""));
        let mut h = head.splitn(4, '\u{2}');
        let mut next = || h.next().unwrap_or_default().to_string();
        let (id, when, who, subject) = (next(), next(), next(), next());
        let files = files.lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
        Commit { id, when: when.parse().unwrap_or_default(), who, subject, files }
    };
    ask(&args).split('\u{1}').skip(1).map(read).collect()
}

/// A file that was committed with the ones asked about.
#[derive(Debug, Clone)]
pub struct Beside {
    pub path: String,
    /// In how many of the commits.
    pub times: usize,
    /// From 0 to 1. A commit of few files says more, and a single one says little.
    pub share: f32,
}

/// What changes with `files`, most often first, and in how many commits that could be seen.
pub fn together(commits: &[Commit], files: &[&str]) -> (Vec<Beside>, usize) {
    let mut with: FxHashMap<&str, (usize, f32)> = FxHashMap::default();
    let (mut all, mut n) = (0.0, 0);
    for c in commits.iter().filter(|c| c.files.len() <= WIDE && c.files.iter().any(|f| files.contains(&f.as_str()))) {
        // What was long ago says less.
        let says = 0.97f32.powi(n as i32) / (1.0 + c.files.len() as f32).ln();
        all += says;
        n += 1;
        for f in c.files.iter().filter(|f| !files.contains(&f.as_str())) {
            let w = with.entry(f).or_default();
            *w = (w.0 + 1, w.1 + says);
        }
    }
    let mut out: Vec<Beside> =
        with.into_iter().map(|(p, (times, w))| Beside { path: p.to_string(), times, share: w / (all + 1.0) }).collect();
    out.sort_by(|a, b| b.share.total_cmp(&a.share).then_with(|| a.path.cmp(&b.path)));
    (out, n)
}

/// Does the subject of a commit say that it repairs something?
pub fn is_fix(subject: &str) -> bool {
    let s = subject.to_lowercase();
    let words = || s.split(|c: char| !c.is_alphanumeric());
    words().any(|w| matches!(w, "fix" | "fixes" | "fixed" | "bugfix" | "hotfix" | "regression" | "crash" | "revert" | "reverts"))
}

/// The commits that changed these lines, newest first, as git follows them back.
pub fn of_lines(root: &Path, path: &str, from: u32, to: u32, most: usize) -> Vec<Commit> {
    let lines = format!("{from},{to}:{path}");
    let most = most.to_string();
    let said = crate::git::said(root, &["log", "--no-merges", "-s", "--format=%h%x02%ct%x02%an%x02%s", "-n", &most, "-L", &lines]);
    let read = |l: &str| {
        let mut h = l.splitn(4, '\u{2}').map(str::to_string);
        let mut next = || h.next().unwrap_or_default();
        let (id, when, who, subject) = (next(), next(), next(), next());
        Commit { id, when: when.parse().unwrap_or_default(), who, subject, files: vec![] }
    };
    said.unwrap_or_default().lines().filter(|l| l.contains('\u{2}')).map(read).collect()
}
