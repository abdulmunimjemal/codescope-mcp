//! Names a build tool imports without being asked: Nuxt, and the `unplugin` ones.
//!
//! What they generate to say so is not in git, so this follows their conventions.

use crate::facts::{Name, name};
use crate::link::{Dest, File};
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Debug, Default)]
pub struct Auto {
    /// The file and what it exports as that.
    pub names: FxHashMap<Name, (u32, Name)>,
    /// Packages every export of which is there.
    pub whole: Vec<u32>,
    /// What the framework or another module gives instead.
    pub not: Vec<Name>,
}

const TOOLS: &[&str] = &["nuxt", "nuxt-nightly", "nuxt-edge", "unplugin-auto-import", "unplugin-vue-components"];

/// Gives the files of each app that uses such a tool the names it may use.
/// `wanted`: what the `package.json` of each folder asks for, the folder as files have it.
pub fn find(files: &mut [File], own: usize, wanted: &[(String, Vec<String>)]) {
    let apps = wanted.iter().filter(|(_, w)| w.iter().any(|n| TOOLS.contains(&n.as_str())));
    let mut apps: Vec<_> = apps.map(|(d, w)| (d.as_str(), w)).collect();
    // The innermost app a file is in is the one it belongs to.
    apps.sort_by_key(|(d, _)| std::cmp::Reverse(d.len()));
    for (dir, wants) in apps {
        let inside = |p: &str| dir.is_empty() || p.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
        let rel = |p: &str| if dir.is_empty() { p.to_string() } else { p[dir.len() + 1..].to_string() };
        let mine: Vec<u32> = (0..own as u32).filter(|f| files[*f as usize].auto.is_none() && inside(&files[*f as usize].path)).collect();
        let nuxt = wants.iter().any(|w| w.starts_with("nuxt"));
        let mut client = Found::default();
        let mut server = Found::default();
        for &f in &mine {
            let file = &files[f as usize];
            let path = rel(&file.path);
            if file.facts.py || file.facts.go || crate::extract::is_test_path(&path) || path.ends_with(".d.ts") {
                continue;
            }
            let src = ["app/", "src/"].iter().find_map(|s| path.strip_prefix(s)).unwrap_or(&path);
            if file.facts.component.is_some() {
                if let Some(rest) = src.strip_prefix("components/") {
                    for (n, far) in component_names(rest) {
                        client.add(&n, far, f, name("default"));
                    }
                }
                continue;
            }
            let both = path.starts_with("shared/utils/") || path.starts_with("shared/types/");
            let theirs = path.starts_with("server/utils/");
            let ours = ["composables/", "utils/", "stores/", "store/", "hooks/"].iter().any(|d| src.starts_with(d));
            let far = path.matches('/').count();
            for (n, _) in file.facts.exports.iter().filter(|(n, _)| ![name("default"), name("module.exports")].contains(n)) {
                if ours || both {
                    client.add_name(*n, far, f, *n);
                }
                if theirs || both {
                    server.add_name(*n, far, f, *n);
                }
            }
            if (ours || theirs)
                && let Some((n, _)) = file.facts.exports.iter().find(|(n, _)| *n == name("default"))
            {
                let stem = path.rsplit('/').next().unwrap_or("").split('.').next().unwrap_or("");
                let to = if theirs { &mut server } else { &mut client };
                to.add(&camel(stem), far, f, *n);
            }
        }
        // Read already because some file asks for them by name.
        let mut packages = vec!["vue"];
        if wants.iter().any(|w| w == "@vueuse/nuxt") {
            packages.push("@vueuse/core");
        }
        if nuxt {
            packages.push("vue-router");
        }
        let whole: Vec<u32> = packages
            .iter()
            .filter_map(|p| {
                files[..own].iter().find_map(|f| match f.dests.get(*p) {
                    Some(Dest::File(d)) => Some(*d),
                    _ => None,
                })
            })
            .collect();
        let mut not: Vec<Name> = NUXT_OWN.iter().filter(|_| nuxt).map(|n| name(n)).collect();
        if wants.iter().any(|w| w == "@nuxtjs/color-mode") {
            not.push(name("useColorMode"));
        }
        let client = Arc::new(Auto { names: client.sure(), whole, not });
        let server = Arc::new(Auto { names: server.sure(), whole: vec![], not: vec![] });
        for f in mine {
            let on_server = nuxt && rel(&files[f as usize].path).starts_with("server/");
            files[f as usize].auto = Some(if on_server { server.clone() } else { client.clone() });
        }
    }
}

/// Nuxt has its own of these, and `@vueuse/nuxt` leaves them alone.
const NUXT_OWN: [&str; 5] = ["useFetch", "useCookie", "useHead", "useStorage", "useImage"];

/// By name: how far down, the file, what it exports as that, and whether another is as near.
#[derive(Default)]
struct Found(FxHashMap<Name, (usize, u32, Name, bool)>);

impl Found {
    fn add(&mut self, n: &str, far: usize, f: u32, export: Name) {
        self.add_name(name(n), far, f, export);
    }

    fn add_name(&mut self, n: Name, far: usize, f: u32, export: Name) {
        let e = self.0.entry(n).or_insert((far, f, export, false));
        if far < e.0 {
            *e = (far, f, export, false);
        } else if far == e.0 && f != e.1 {
            e.3 = true;
        }
    }

    fn sure(self) -> FxHashMap<Name, (u32, Name)> {
        self.0.into_iter().filter(|(_, e)| !e.3).map(|(n, e)| (n, (e.1, e.2))).collect()
    }
}

/// `base/foo/BaseFooButton.vue` and `base/foo/Button.vue` are both `BaseFooButton`,
/// and, with other settings, `Button`.
fn component_names(path: &str) -> Vec<(String, usize)> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let file = parts.pop().unwrap_or("");
    let stem = file.split('.').next().unwrap_or("");
    let last = if stem == "index" { String::new() } else { pascal(stem) };
    let dirs: Vec<String> = parts.iter().map(|d| pascal(d)).collect();
    let mut full = last.clone();
    for d in dirs.iter().rev() {
        if !full.starts_with(d.as_str()) {
            full = format!("{d}{full}");
        }
    }
    let mut out = vec![(format!("Lazy{full}"), 0), (full.clone(), 0)];
    if !last.is_empty() && last != full {
        out.push((last, 1));
    }
    out
}

fn pascal(s: &str) -> String {
    s.split(['-', '_', ' '])
        .map(|p| {
            let mut c = p.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
        })
        .collect()
}

fn camel(s: &str) -> String {
    let p = pascal(s);
    let mut c = p.chars();
    c.next().map_or(String::new(), |f| f.to_lowercase().collect::<String>() + c.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_are_named_by_their_folders() {
        let names = |p: &str| component_names(p).into_iter().map(|n| n.0).collect::<Vec<_>>();
        assert_eq!(names("base/foo/Button.vue"), ["LazyBaseFooButton", "BaseFooButton", "Button"]);
        assert_eq!(names("status/StatusCard.vue"), ["LazyStatusCard", "StatusCard"]);
        assert_eq!(names("nav/index.client.vue"), ["LazyNav", "Nav"]);
        assert_eq!(camel("use-dark-mode"), "useDarkMode");
    }
}
