//! The units a .NET solution is compiled in: what a `.csproj` and the files it takes in say
//! of the code beside them. Each becomes a file without code whose [`Nom::unit`] says which
//! units it sees and what all its files import. Nothing is run: properties and simple
//! conditions are worked out here, and what cannot be is taken as met.

use super::packages::{Ask, For, Needs};
use super::*;
use crate::disk::Disk;
use std::path::{Path, PathBuf};

const NEWEST: &str = "net10.0";

/// What an SDK imports for every file when `ImplicitUsings` is on.
const COMMON: &str = "System System.IO System.Linq System.Collections.Generic System.Threading System.Threading.Tasks System.Net.Http";
const HOST: &str = "Microsoft.Extensions.Configuration Microsoft.Extensions.DependencyInjection Microsoft.Extensions.Hosting \
Microsoft.Extensions.Logging";
const WEB: &str = "System.Net.Http.Json Microsoft.AspNetCore.Builder Microsoft.AspNetCore.Hosting Microsoft.AspNetCore.Http \
Microsoft.AspNetCore.Routing";

/// The units, and what each of them needs to be compiled.
pub fn read<'a>(root: &Path, files: impl Iterator<Item = (&'a str, &'a Arc<FileFacts>)>, disk: &Disk) -> Vec<(String, FileFacts, Needs)> {
    let mut dirs: Vec<&str> = vec![""];
    for (path, _) in files.filter(|f| f.1.nom.as_ref().is_some_and(|n| n.lang == Lang::CSharp)) {
        let mut d = path;
        while let Some((up, _)) = d.rsplit_once('/') {
            dirs.push(up);
            d = up;
        }
    }
    dirs.sort_unstable();
    dirs.dedup();
    // The nearest of these files counts for all below.
    let mut near: FxHashMap<&str, [Option<PathBuf>; 3]> = FxHashMap::default();
    let mut out = vec![];
    let most = super::packages::installed(root);
    for dir in dirs {
        let at = root.join(dir);
        let mut shared = match dir.rsplit_once('/') {
            _ if dir.is_empty() => [None, None, None],
            Some((up, _)) => near[up].clone(),
            None => near[""].clone(),
        };
        let mut projects = vec![];
        for n in std::fs::read_dir(&at).into_iter().flatten().flatten().map(|e| e.file_name()) {
            let Some(n) = n.to_str() else { continue };
            match &*n.to_ascii_lowercase() {
                "directory.build.props" => shared[0] = Some(at.join(n)),
                "directory.build.targets" => shared[1] = Some(at.join(n)),
                "directory.packages.props" => shared[2] = Some(at.join(n)),
                l if l.ends_with(".csproj") => projects.push(n.to_owned()),
                _ => {}
            }
        }
        projects.sort();
        for p in projects {
            let take = |target: &str| {
                let mut all = Said { disk, props: FxHashMap::default(), parts: vec![], unsure: false };
                let set = |s: &mut Said, k: &str, v: &str| _ = s.props.insert(k.to_ascii_lowercase(), v.to_owned());
                set(&mut all, "TargetFramework", target);
                set(&mut all, "MSBuildProjectName", p.trim_end_matches(".csproj"));
                set(&mut all, "MSBuildProjectDirectory", &at.to_string_lossy());
                let own = at.join(&p);
                set(&mut all, "MSBuildProjectFullPath", &own.to_string_lossy().replace('\\', "/"));
                for f in [shared[0].as_deref(), shared[2].as_deref(), Some(&own), shared[1].as_deref()].into_iter().flatten() {
                    all.take_in(f, 0);
                }
                all
            };
            let mut all = take(NEWEST);
            // Built for several, it is looked at as it is for the newest.
            if let Some(t) = all.newest(most) {
                all = take(&t);
            }
            let name = all.props.get("assemblyname").filter(|n| !n.contains('$')).cloned();
            let (unit, mut needs) = all.unit(root, dir, name.as_deref().unwrap_or(p.trim_end_matches(".csproj")), most);
            (needs.dir, needs.file) = (at.clone(), p.trim_end_matches(".csproj").into());
            out.push((if dir.is_empty() { p } else { format!("{dir}/{p}") }, unit, needs));
        }
        near.insert(dir, shared);
    }
    out
}

/// One tag of a project file: its name, attributes, and whether it closes or stands alone.
pub struct Tag<'t> {
    pub name: &'t str,
    rest: &'t str,
    /// What follows it up to the next tag.
    after: &'t str,
    pub ends: bool,
    pub alone: bool,
}

impl<'t> Tag<'t> {
    pub fn get(&self, name: &str) -> Option<&'t str> {
        let mut at = self.rest;
        while let Some(i) = at.find(name) {
            let value = at[i + name.len()..].trim_start().strip_prefix('=').map(str::trim_start);
            if at[..i].ends_with([' ', '\t', '\r', '\n'])
                && let Some(v) = value
                && let Some(q) = v.chars().next().filter(|q| matches!(q, '"' | '\''))
            {
                return v[1..].split(q).next();
            }
            at = &at[i + name.len()..];
        }
        None
    }
}

pub fn tags(text: &str) -> Vec<Tag<'_>> {
    let mut out = vec![];
    let mut at = text;
    while let Some(i) = at.find('<') {
        at = &at[i + 1..];
        if let Some(c) = at.strip_prefix("!--") {
            at = c.split_once("-->").map_or("", |c| c.1);
            continue;
        }
        // A `>` may be part of a condition.
        let mut quote = None;
        let end = at.bytes().position(|b| match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
                false
            }
            None if matches!(b, b'"' | b'\'') => {
                quote = Some(b);
                false
            }
            None => b == b'>',
        });
        let Some(end) = end else { break };
        let whole = &at[..end];
        at = &at[end + 1..];
        let body = whole.trim_start_matches('/').trim_end_matches('/');
        let cut = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
        let after = at.split('<').next().unwrap_or("");
        out.push(Tag { name: &body[..cut], rest: &body[cut..], after, ends: whole.starts_with('/'), alone: whole.ends_with('/') });
    }
    out
}

/// What a project file and all it takes in say.
struct Said<'d> {
    disk: &'d Disk,
    props: FxHashMap<String, String>,
    /// Their texts, in order, and where they are.
    parts: Vec<(Arc<str>, PathBuf)>,
    /// Something could not be found that may add units or imports.
    unsure: bool,
}

/// `a/b/../c` as `a/c`.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => _ = out.pop(),
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

impl Said<'_> {
    /// With the values of the properties in it.
    fn fill(&self, s: &str) -> String {
        let mut out = String::new();
        let mut at = s;
        while let Some(i) = at.find("$(") {
            out.push_str(&at[..i]);
            let rest = &at[i + 2..];
            match rest.find(|c: char| !c.is_alphanumeric() && c != '_') {
                Some(e) if rest[e..].starts_with(')') => {
                    out.push_str(self.props.get(&rest[..e].to_ascii_lowercase()).map_or("", |v| v));
                    at = &rest[e + 1..];
                }
                _ => {
                    let known = self.asked(rest);
                    out.push_str(known.as_ref().map_or("$(", |k| &k.0));
                    at = known.map_or(rest, |k| k.1);
                }
            }
        }
        out + at
    }

    /// `[System.IO.Path]::DirectorySeparatorChar)`, or `MSBuildProjectName.EndsWith('Tests'))`: what that is, and what follows.
    fn asked<'t>(&self, s: &'t str) -> Option<(String, &'t str)> {
        const BETWEEN: &str = "[System.IO.Path]::DirectorySeparatorChar)";
        if let Some(rest) = s.strip_prefix(BETWEEN) {
            return Some(("/".into(), rest));
        }
        let (of, rest) = s.split_once('.')?;
        let v = self.props.get(&of.to_ascii_lowercase())?;
        let (how, rest) = rest.split_once('(')?;
        let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
        let (word, rest) = rest[1..].split_once(quote)?;
        let word = word.replace("$([System.IO.Path]::DirectorySeparatorChar)", "/");
        let is = match how {
            "EndsWith" => v.ends_with(&word),
            "StartsWith" => v.starts_with(&word),
            "Contains" => v.contains(&word),
            _ => return None,
        };
        Some((if is { "true" } else { "false" }.into(), rest.strip_prefix("))")?))
    }

    /// `Condition="'$(A)' == 'b' And ..."`
    fn holds(&self, t: &Tag) -> bool {
        let Some(c) = t.get("Condition") else { return true };
        let c = self.fill(c);
        let one = |c: &str| {
            let c = c.trim();
            let (no, there) = c.strip_prefix('!').map_or((false, c), |r| (true, r.trim()));
            if let Some(p) = there.strip_prefix("Exists(").map(|p| p.trim_end_matches(')').trim_matches('\'')) {
                return p.contains("$(") || self.disk.text(Path::new(&p.replace('\\', "/"))).is_ok() != no;
            }
            for (op, same) in [("==", true), ("!=", false)] {
                if let Some((a, b)) = c.split_once(op) {
                    let word = |s: &str| s.trim().trim_matches(['\'', '(', ')', ' ']).to_ascii_lowercase();
                    return a.contains("$(") || b.contains("$(") || (word(a) == word(b)) == same;
                }
            }
            !c.trim_matches(['\'', '(', ')', ' ']).eq_ignore_ascii_case("false")
        };
        let or = |c: &str| c.replace(" or ", " Or ").replace(" OR ", " Or ").split(" Or ").any(one);
        c.replace(" and ", " And ").replace(" AND ", " And ").split(" And ").all(or)
    }

    /// Goes through the tags that count, one after the other: `f` is told if it is in a group of that name.
    fn each<'t>(&mut self, text: &'t str, path: &Path, group: &str, mut f: impl FnMut(&mut Self, &Tag<'t>, bool)) {
        let dir = path.parent().unwrap_or(path).to_string_lossy().into_owned() + "/";
        self.props.insert("msbuildthisfiledirectory".into(), dir);
        let all = tags(text);
        // Where the tag that does not count ends.
        let mut skip: Option<(&str, u32)> = None;
        let (mut inside, mut hidden) = (false, false);
        for t in &all {
            if let Some((name, depth)) = &mut skip {
                // `Condition="'$(A)' != ''"`: who starts the build may say which one.
                if hidden && t.name == "ProjectReference" {
                    let to = t.get("Include").map(|i| self.fill(i));
                    self.unsure |= to.is_some_and(|i| i.is_empty() || i.contains("$("));
                }
                if t.name == *name && !t.alone {
                    *depth = if t.ends { *depth - 1 } else { *depth + 1 };
                }
                if *depth == 0 {
                    skip = None;
                }
                continue;
            }
            if t.name == group {
                inside = !t.ends && !t.alone;
            }
            if t.ends {
                continue;
            }
            // What a target does is only known when it is run.
            if t.name == "Target" || !self.holds(t) {
                hidden = group == "ItemGroup" && t.name == group && !t.alone;
                if !t.alone {
                    skip = Some((t.name, 1));
                }
                continue;
            }
            f(self, t, inside && t.name != group);
        }
    }

    /// Notes what the file at `path` says of the properties, with the files it takes in.
    fn take_in(&mut self, path: &Path, depth: u32) {
        let Ok(text) = self.disk.text(path) else {
            self.unsure = true;
            return;
        };
        let text: Arc<str> = text.into();
        if depth > 8 || self.parts.iter().any(|p| p.1 == path) {
            return;
        }
        self.parts.push((text.clone(), path.to_owned()));
        self.each(&text, path, "PropertyGroup", |s, t, inside| {
            if inside {
                let v = s.fill(t.after.trim());
                s.props.insert(t.name.to_ascii_lowercase(), v);
            } else if t.name == "Import"
                && let Some(p) = t.get("Project")
            {
                if p.contains("GetPathOfFileAbove") {
                    let name = path.file_name().unwrap_or_default();
                    let up = path.ancestors().skip(2).map(|d| d.join(name)).find(|p| p.is_file());
                    up.iter().for_each(|p| s.take_in(p, depth + 1));
                    return;
                }
                // `$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildProjectDirectory), 'All.slnx'))\props\Common.props`
                let above = || {
                    let (call, rest) = p.split_once("GetDirectoryNameOfFileAbove(")?.1.split_once("))")?;
                    let name = call.rsplit_once(',')?.1.trim().trim_matches('\'');
                    let dir = path.ancestors().skip(1).find(|d| d.join(name).is_file())?;
                    Some(dir.to_string_lossy().into_owned() + rest)
                };
                let to = above().unwrap_or_else(|| s.fill(p)).replace('\\', "/");
                if to.contains("$(") || t.get("Sdk").is_some() {
                    return;
                }
                let at = plain(&path.parent().unwrap_or(path).join(&to));
                s.take_in(&at, depth + 1);
                let dir = path.parent().unwrap_or(path).to_string_lossy().into_owned() + "/";
                s.props.insert("msbuildthisfiledirectory".into(), dir);
            }
        });
    }

    /// Of several versions of .NET it is built for, the newest that `most` can build, if that is not the one that
    /// was taken for it.
    fn newest(&self, most: Option<u32>) -> Option<String> {
        let all = self.props.get("targetframeworks")?;
        let best = For::best_with(all, most)?;
        let name = all.split(';').map(str::trim).find(|t| For::best(t) == Some(best))?;
        (!matches!(best, For::Old(_)) && name != NEWEST && self.props.get("targetframework").is_some_and(|t| t == NEWEST))
            .then(|| name.into())
    }

    fn unit(mut self, root: &Path, dir: &str, name_of: &str, most: Option<u32>) -> (FileFacts, Needs) {
        let mut needs = Needs::default();
        let mut r = Reader::new(Lang::CSharp, "");
        let import = |path: &str, name: Option<Name>, members: bool| Import { path: path.into(), name, members };
        let mut common: Vec<Import> = vec![];
        if self.props.get("implicitusings").is_some_and(|v| matches!(&*v.to_ascii_lowercase(), "enable" | "true")) {
            let sdk = self.parts.iter().filter_map(|p| p.0.split_once("Sdk=\"")?.1.split('"').next()).next().unwrap_or("");
            let (web, host) = (sdk.contains(".Web"), sdk.contains(".Web") || sdk.contains(".Worker"));
            let more = [COMMON, if host { HOST } else { "" }, if web { WEB } else { "" }];
            common.extend(more.iter().flat_map(|m| m.split_whitespace()).map(|p| import(p, None, false)));
        }
        let (mut sees, mut packages, mut drops) = (vec![], vec![], vec![]);
        let yes = |p: &str| self.props.get(p).is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let sdks: Vec<&str> =
            self.parts.iter().flat_map(|p| p.0.split("Sdk=\"").skip(1).filter_map(|s| s.split(['"', '/']).next())).collect();
        // Those of before there were SDKs name every part of .NET they use.
        let has = |w: &str| self.parts.iter().any(|p| p.0.contains(w));
        let by_hand = sdks.is_empty() && !has("<Sdk ") && has("<Reference Include=\"System\"");
        const KNOWN: [&str; 5] = ["", ".Web", ".Worker", ".Razor", ".BlazorWebAssembly"];
        let mut loose = sdks.iter().any(|s| s.strip_prefix("Microsoft.NET.Sdk").is_none_or(|r| !KNOWN.contains(&r)))
            || ["usemaui", "usewpf", "usewindowsforms", "isaspirehost"].into_iter().any(yes)
            || self.parts.iter().any(|p| p.0.contains("<Sdk "));
        needs.web = sdks.iter().any(|s| s.contains(".Web") || s.contains(".Razor"));
        for (text, path) in std::mem::take(&mut self.parts) {
            // Which package the tags inside one speak of.
            let mut last = String::new();
            self.each(&text, &path, "ItemGroup", |s, t, inside| {
                if !inside {
                    return;
                }
                let list = |a: &str| t.get(a).map(|v| s.fill(v)).unwrap_or_default();
                ask(&mut needs, t, &mut last, |v| s.fill(v));
                if t.name == "Compile" {
                    let gone = list("Remove").replace('\\', "/");
                    let gone = gone
                        .split(';')
                        .map(|g| g.trim().split('*').next().unwrap_or("").to_owned())
                        .filter(|g| !g.is_empty() && !g.contains("$("));
                    drops.extend(
                        gone.map(|g| plain(&root.join(dir).join(&g)))
                            .filter_map(|g| Some(Str::from(g.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/")))),
                    );
                }
                let all = list("Include");
                let all = all.split(';').map(str::trim).filter(|i| !i.is_empty());
                match t.name {
                    "Using" => {
                        let gone = list("Remove");
                        common.retain(|c| !gone.split(';').any(|g| *g.trim() == *c.path));
                        let members = t.get("Static").is_some_and(|s| s.eq_ignore_ascii_case("true"));
                        for i in all {
                            let alias = t.get("Alias").map(name);
                            if let Some(a) = alias {
                                let ty = r.ty(T::Path(parts(i).into(), [].into(), 0));
                                r.n.aliases.push((0, a, ty));
                            }
                            common.push(import(i, alias, members));
                        }
                    }
                    // One of a given version is not what is made here, whatever its name.
                    "PackageReference" => {
                        // Some import their own names for every file.
                        for (p, spaces) in IMPORTING {
                            if all.clone().any(|x| x.to_ascii_lowercase().starts_with(p)) {
                                common.extend(spaces.split(' ').map(|s| import(s, None, false)));
                            }
                        }
                        let given = t.get("Version").or(t.get("VersionOverride")).is_some();
                        packages.extend(all.map(|p| if given { format!("{p}@").into() } else { Str::from(p) }))
                    }
                    "ProjectReference"
                        if t.get("OutputItemType").is_some()
                            || t.get("ReferenceOutputAssembly").is_some_and(|v| v.eq_ignore_ascii_case("false")) =>
                    {
                        loose |= t.get("OutputItemType").is_some_and(|v| v == "Analyzer");
                    }
                    "Reference" => packages.extend(all.map(|p| Str::from(p.split(',').next().unwrap_or(p)))),
                    "ProjectReference" | "Compile" => {
                        for p in all {
                            let p = p.replace('\\', "/");
                            if p.contains("$(") {
                                s.unsure |= t.name == "ProjectReference";
                                continue;
                            }
                            // Files of another unit compiled here as well: it is as if that were seen.
                            let at = plain(&root.join(dir).join(&p));
                            // `../Modules/**/Domain/*.csproj` is every unit in a place like that.
                            let any = t.name == "ProjectReference";
                            let to = at.ancestors().skip(1).find(|a| any || !a.to_string_lossy().contains('*'));
                            let to = to.and_then(|a| a.strip_prefix(root).ok()).map(|a| a.to_string_lossy().replace('\\', "/"));
                            sees.extend(to.filter(|a| a != dir).map(Str::from));
                        }
                    }
                    _ => {}
                }
            });
        }
        r.n.common = common;
        let sees = if self.unsure { None } else { Some(sees) };
        let said = |p: &str| self.props.get(p).map_or("", |v| v);
        let targets = [said("targetframeworks"), said("targetframework")].into_iter().find(|t| !t.is_empty()).unwrap_or("");
        let is_old = |t: &str| t.trim().strip_prefix("net").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit()));
        let also = targets.split(';').any(is_old);
        let old = targets.split(';').filter(|t| !t.trim().is_empty()).all(is_old)
            || targets == NEWEST && (said("targetframeworkversion").starts_with('v') || by_hand);
        let sets = said("defineconstants").split([';', ',']).map(|s| name(s.trim())).collect();
        needs.target = For::best_with(targets, most);
        needs.targets = targets.into();
        let unit = Unit { dir: dir.into(), name: name_of.into(), sees, packages, old, also, loose, drops, sets, ..Default::default() };
        r.n.unit = Some(unit);
        (r.done(), needs)
    }
}

/// Packages that import something for every file of the unit, by how their names start.
const IMPORTING: [(&str, &str); 2] =
    [("xunit.v3", "Xunit"), ("tunit", "TUnit.Core TUnit.Core.HookType TUnit.Assertions TUnit.Assertions.Extensions")];

/// Notes what a tag says of the packages a unit needs.
fn ask(needs: &mut Needs, t: &Tag, last: &mut String, fill: impl Fn(&str) -> String) {
    let get = |a: &str| t.get(a).map(&fill);
    let of = |a: Option<String>| -> Vec<String> {
        a.iter().flat_map(|a| a.split(';')).map(|i| i.trim().to_ascii_lowercase()).filter(|i| !i.is_empty()).collect()
    };
    // `runtime; build; analyzers`: is what it is compiled with not among them?
    let without = |v: &str| {
        let mut all = v.split([';', ',']).map(|x| x.trim().to_ascii_lowercase());
        !all.any(|x| x == "all" || x == "compile")
    };
    let with = |v: &str| !without(v);
    match t.name {
        "PackageReference" | "GlobalPackageReference" => {
            for id in of(get("Remove")) {
                needs.asks.retain(|a| a.id != id);
            }
            for id in of(get("Include")).into_iter().chain(of(get("Update"))) {
                let at = needs.asks.iter().position(|a| a.id == id);
                if at.is_none() && t.get("Update").is_some() {
                    continue;
                }
                let at = at.unwrap_or_else(|| {
                    needs.asks.push(Ask { id: id.clone(), ..Default::default() });
                    needs.asks.len() - 1
                });
                let a = &mut needs.asks[at];
                a.version = get("VersionOverride").or(get("Version")).unwrap_or(std::mem::take(&mut a.version));
                a.hidden |= get("IncludeAssets").is_some_and(|v| without(&v)) || get("ExcludeAssets").is_some_and(|v| with(&v));
                *last = id;
            }
            if t.alone {
                last.clear();
            }
        }
        "PackageVersion" => {
            for id in of(get("Include")).into_iter().chain(of(get("Update"))) {
                needs.central.insert(id, get("Version").unwrap_or_default());
            }
        }
        "FrameworkReference" => needs.web |= get("Include").is_some_and(|i| i == "Microsoft.AspNetCore.App"),
        "Version" | "VersionOverride" | "IncludeAssets" | "ExcludeAssets" if !last.is_empty() => {
            let v = fill(t.after.trim());
            if let Some(a) = needs.asks.iter_mut().find(|a| a.id == *last) {
                match t.name {
                    "IncludeAssets" => a.hidden |= without(&v),
                    "ExcludeAssets" => a.hidden |= with(&v),
                    _ => a.version = v,
                }
            }
        }
        _ => {}
    }
}
