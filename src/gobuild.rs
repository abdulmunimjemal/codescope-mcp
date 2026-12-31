//! Which Go files belong to a build on this machine: `_windows.go`, `//go:build !linux`.

/// What a file is built by: tags somebody may pass, and which Go 1.x it is.
#[derive(Clone, Copy)]
struct With {
    custom: Option<bool>,
    go: u32,
}

/// Until the Go in use is known, it is new enough for everything.
const NEWEST: u32 = u32::MAX;

/// Without extra tags.
pub fn is_built(path: &str, text: &str) -> bool {
    judge(path, text, With { custom: Some(false), go: NEWEST }) == Some(true)
}

/// With whatever tags anyone may pass.
pub fn may_be_built(path: &str, text: &str) -> bool {
    judge(path, text, With { custom: None, go: NEWEST }) != Some(false)
}

/// The `//go:build` line, where it asks for a version of Go.
pub fn by_version(text: &str) -> Option<&str> {
    condition(text).filter(|x| x.contains("go1."))
}

/// `is_built` and `may_be_built` by Go 1.`go`, of a file with that line.
pub fn by_go(path: &str, line: &str, go: u32) -> (bool, bool) {
    let text = format!("//go:build {line}\n");
    let one = |custom| judge(path, &text, With { custom, go });
    let built = one(Some(false)) == Some(true);
    (built, built || one(None) != Some(false))
}

fn os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        o => o,
    }
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        a => a,
    }
}

fn is_os(w: &str) -> bool {
    matches!(
        w,
        "aix"
            | "android"
            | "darwin"
            | "dragonfly"
            | "freebsd"
            | "hurd"
            | "illumos"
            | "ios"
            | "js"
            | "linux"
            | "nacl"
            | "netbsd"
            | "openbsd"
            | "plan9"
            | "solaris"
            | "wasip1"
            | "windows"
            | "zos"
    )
}

fn is_arch(w: &str) -> bool {
    matches!(
        w,
        "386"
            | "amd64"
            | "arm"
            | "arm64"
            | "loong64"
            | "mips"
            | "mips64"
            | "mips64le"
            | "mipsle"
            | "ppc"
            | "ppc64"
            | "ppc64le"
            | "riscv"
            | "riscv64"
            | "s390"
            | "s390x"
            | "sparc"
            | "sparc64"
            | "wasm"
    )
}

/// `None`: depends on a tag that somebody may pass.
fn tag(w: &str, with: With) -> Option<bool> {
    let unix = !matches!(os(), "windows" | "plan9" | "js" | "wasip1");
    match w {
        _ if is_os(w) => Some(w == os()),
        _ if is_arch(w) => Some(w == arch()),
        "unix" => Some(unix),
        "cgo" | "gc" => Some(true),
        // By custom, what nothing ever passes.
        "ignore" | "gccgo" | "compiler_bootstrap" | "appengine" => Some(false),
        // The race detector and the like swap one file for another with the same names.
        "race" | "msan" | "asan" | "purego" => Some(false),
        _ => match w.strip_prefix("go1.") {
            Some(n) => Some(n.parse().is_ok_and(|n: u32| n <= with.go)),
            None => with.custom,
        },
    }
}

fn judge(path: &str, text: &str, with: With) -> Option<bool> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).trim_end_matches(".go");
    let name = name.strip_suffix("_test").unwrap_or(name);
    // `linux.go` itself is for every system.
    let mut parts = name.split('_').skip(1).collect::<Vec<_>>();
    if let Some(a) = parts.last().filter(|w| is_arch(w)) {
        if *a != arch() {
            return Some(false);
        }
        parts.pop();
    }
    if parts.last().is_some_and(|o| is_os(o) && *o != os()) {
        return Some(false);
    }
    condition(text).map_or(Some(true), |x| Expr { s: x.as_bytes(), i: 0, with }.or())
}

/// What the `//go:build` line says.
fn condition(text: &str) -> Option<&str> {
    let head = text.lines().map(str::trim).take_while(|l| !l.starts_with("package "));
    head.into_iter().find_map(|l| l.strip_prefix("//go:build "))
}

struct Expr<'s> {
    s: &'s [u8],
    i: usize,
    with: With,
}

impl Expr<'_> {
    fn eat(&mut self, w: &[u8]) -> bool {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
        let yes = self.s[self.i..].starts_with(w);
        if yes {
            self.i += w.len();
        }
        yes
    }

    fn or(&mut self) -> Option<bool> {
        let mut v = self.and();
        while self.eat(b"||") {
            v = match (v, self.and()) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            };
        }
        v
    }

    fn and(&mut self) -> Option<bool> {
        let mut v = self.not();
        while self.eat(b"&&") {
            v = match (v, self.not()) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        v
    }

    fn not(&mut self) -> Option<bool> {
        if self.eat(b"!") {
            return self.not().map(|v| !v);
        }
        if self.eat(b"(") {
            let v = self.or();
            self.eat(b")");
            return v;
        }
        let at = self.i;
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.')) {
            self.i += 1;
        }
        tag(std::str::from_utf8(&self.s[at..self.i]).unwrap_or(""), self.with)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_lines_and_names() {
        let (me, other) = (os(), if os() == "plan9" { "linux" } else { "plan9" });
        assert!(is_built(&format!("a/x_{me}.go"), "package a"));
        assert!(!may_be_built(&format!("a/x_{other}.go"), "package a"));
        assert!(!may_be_built(&format!("a/x_{other}_test.go"), "package a"));
        assert!(is_built(&format!("a/{other}.go"), "package a"));
        let line = |l: &str| format!("// Copyright\n\n//go:build {l}\n\npackage a\n");
        assert!(is_built("a.go", &line(&format!("({me} || {other}) && !ignore"))));
        assert!(!may_be_built("a.go", &line(&format!("{other} && fancy"))));
        assert!(!is_built("a.go", &line("fancy")) && may_be_built("a.go", &line("fancy")));
        assert!(is_built("a.go", &line("!fancy")) && may_be_built("a.go", &line("!fancy")));
        assert!(!may_be_built("a.go", &line("ignore")));
        assert_eq!(by_version(&line("go1.27")), Some("go1.27"));
        assert_eq!(by_version(&line("fancy")), None);
        assert_eq!(by_go("a.go", "go1.27", 26), (false, false));
        assert_eq!(by_go("a.go", "!go1.27", 26), (true, true));
        assert_eq!(by_go("a.go", "go1.27 && fancy", 27), (false, true));
        assert_eq!(by_go(&format!("a_{other}.go"), "go1.20", 27), (false, false));
    }
}
