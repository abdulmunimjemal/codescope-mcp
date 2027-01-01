//! A small git repository that goes away again.
#![allow(dead_code)]

use codescope::project;
use std::path::PathBuf;
use std::process::Command;

pub struct Repo(pub PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    pub fn with(files: &[(&str, &str)]) -> Repo {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("codescope-explore-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir.canonicalize().unwrap());
        files.iter().for_each(|(p, t)| r.write(p, t));
        r.git(&["init", "-q", "-b", "main"]);
        r.git(&["config", "core.autocrlf", "false"]);
        r.commit("start");
        r
    }

    pub fn git(&self, args: &[&str]) {
        let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        assert!(Command::new("git").arg("-C").arg(&self.0).args(set).args(args).status().unwrap().success(), "git {args:?}");
    }

    pub fn commit(&self, say: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", say]);
    }

    pub fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    pub fn load(&self) -> project::Project {
        project::load(&self.0, None)
    }
}
