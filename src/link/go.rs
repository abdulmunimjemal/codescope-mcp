//! What Go adds to the linker: packages that span files, methods declared away
//! from their type, and interfaces that types satisfy without saying so.

use super::*;

/// The packages of a snapshot.
#[derive(Default)]
pub(super) struct Packages {
    /// Package of each file; `NONE` for other languages.
    of: Vec<u32>,
    /// What each package calls itself.
    called: Vec<Name>,
    names: FxHashMap<(u32, Name), Vec<Gid>>,
}

const NONE: u32 = u32::MAX;

pub(super) fn packages(files: &[File], adds: &mut FxHashMap<Gid, Vec<Gid>>) -> Packages {
    let mut p = Packages { of: vec![NONE; files.len()], ..Packages::default() };
    let mut ids: FxHashMap<(&str, &str), u32> = FxHashMap::default();
    for (i, f) in files.iter().enumerate().filter(|(_, f)| f.facts.go) {
        let dir = f.path.rsplit_once('/').map_or("", |(d, _)| d);
        let id = *ids.entry((dir, &*f.facts.package)).or_insert_with(|| {
            p.called.push(nm(&f.facts.package));
            p.called.len() as u32 - 1
        });
        p.of[i] = id;
        for (n, e) in &f.facts.exports {
            if let Export::Def(def) = e {
                p.names.entry((id, *n)).or_default().push(Gid { file: i as u32, def: *def });
            }
        }
    }
    // A method written once per system: the one this machine builds comes first.
    for built in [true, false] {
        for (i, f) in files.iter().enumerate().filter(|(_, f)| f.facts.go && f.facts.built == built) {
            for (n, def) in &f.facts.parts {
                // `type Config = Base` in one file, `func (Config) Check()` in another.
                let mut n = *n;
                for _ in 0..4 {
                    let alias =
                        p.names.get(&(p.of[i], n)).into_iter().flatten().find(|g| files[g.file as usize].facts.aliases.contains(&g.def));
                    let Some(to) = alias.and_then(|g| aliased(&files[g.file as usize].facts, g.def)) else { break };
                    n = to;
                }
                for t in p.names.get(&(p.of[i], n)).into_iter().flatten() {
                    adds.entry(*t).or_default().push(Gid { file: i as u32, def: *def });
                }
            }
        }
    }
    p
}

/// `B` of `type A = B`, if that is a name in the same package.
fn aliased(facts: &FileFacts, d: DefIx) -> Option<Name> {
    match &facts.tys[facts.defs[d as usize].ty? as usize] {
        Ty::Sym(s, _) => Some(nm(&facts.syms[*s as usize].name)),
        Ty::GoName(n, false, _) => Some(*n),
        _ => None,
    }
}

impl<'g, 'a> Eval<'g, 'a> {
    /// What `name` means in Go file `f` when the file itself does not declare it.
    pub(super) fn go_defs(&self, f: u32, name: Name) -> Vec<Gid> {
        let p = &self.amb.go;
        let test = |g: u32| self.files[g as usize].path.ends_with("_test.go");
        if let Some(ds) = p.names.get(&(p.of[f as usize], name)) {
            let see_all = test(f);
            return ds.iter().filter(|g| see_all || !test(g.file)).copied().collect();
        }
        for s in &self.facts(f).stars {
            if let Dest::File(d) = self.dest(f, s) {
                let ds = self.go_export(d, name);
                if !ds.is_empty() {
                    return ds;
                }
            }
        }
        vec![]
    }

    /// `pkg.Name`, for the package file `d` belongs to.
    pub(super) fn go_export(&self, d: u32, name: Name) -> Vec<Gid> {
        let p = &self.amb.go;
        let ds = p.names.get(&(p.of[d as usize], name)).into_iter().flatten();
        let test = |f: u32| self.files[f as usize].path.ends_with("_test.go");
        ds.filter(|g| self.def(**g).exported && (test(d) || !test(g.file))).copied().collect()
    }

    /// The import of `f` whose package calls itself `name`, whatever its path says.
    pub(super) fn go_import(&self, f: u32, name: Name) -> Option<u32> {
        let p = &self.amb.go;
        self.facts(f).specs.iter().find_map(|s| match self.dest(f, s) {
            Dest::File(d) if p.called[p.of[d as usize] as usize] == name => Some(d),
            _ => None,
        })
    }

    /// `type IDs []ID`: what a named type is made of.
    pub(super) fn under(&mut self, v: V<'a>) -> V<'a> {
        let mut v = v;
        for _ in 0..8 {
            let N::Inst(g, args) = *v.0 else { break };
            let d = self.def(g);
            let (true, Some(t)) = (self.facts(g.file).go, d.ty) else { break };
            let env = self.bind(g.file, &d.tparams, args);
            v = self.ty(g.file, t, env);
        }
        v
    }

    /// The first or second value of `range v`; the first is also `<-v`.
    pub(super) fn range(&mut self, v: V<'a>, i: u8) -> V<'a> {
        let v = self.under(v);
        // `T{a, b}`: from two on, the fields of a struct.
        if i >= 2 {
            let of = match *v.0 {
                N::Inst(g, args) if self.def(g).kind == Kind::Class => {
                    self.def(g).shape.map(|s| (g.file, s, self.bind(g.file, &self.def(g).tparams, args)))
                }
                N::Shape(f, s, env) => Some((f, s, env)),
                _ => None,
            };
            if let Some((f, s, env)) = of {
                let t = self.facts(f).shapes[s as usize].members.get(i as usize - 2).and_then(|m| m.ty);
                return t.map_or(self.unknown, |t| self.ty(f, t, env));
            }
            return self.range(v, 1);
        }
        match *v.0 {
            N::Std(Std::Array | Std::Tuple, _) => {
                if i == 0 {
                    self.prim
                } else {
                    self.elem(v)
                }
            }
            N::Std(Std::Map, a) => a.get(i as usize).copied().unwrap_or(self.unknown),
            N::Std(Std::Set, a) => a.first().copied().unwrap_or(self.unknown),
            // `func(yield func(K, V) bool)`
            N::Fn(..) | N::Over(..) => {
                let y = self.param_of(v, 0);
                let y = self.under(y);
                self.param_of(y, i as u32)
            }
            N::Union(u) => {
                let vs = u.iter().map(|v| self.range(*v, i)).collect();
                self.known(vs)
            }
            N::Str | N::Lit(_) | N::Prim => self.prim,
            N::Ext => self.ext,
            _ => self.unknown,
        }
    }

    /// `x[i]`, or `F[int]` when `x` is generic.
    pub(super) fn go_at(&mut self, v: V<'a>, f: u32, ts: &'g [TyId]) -> V<'a> {
        if let N::Over(g, env) = *v.0 {
            let Some(fx) = self.def(g).funcs.first() else { return v };
            let args = self.tys(f, ts, &[]);
            let ps = &self.facts(g.file).funcs[*fx as usize].tparams;
            let mut env = env.to_vec();
            env.extend(ps.iter().zip(args).map(|(p, a)| ((g.file, *p), a)));
            let env = self.arena.alloc_slice_copy(&env);
            return self.v(N::Over(g, env));
        }
        let u = self.under(v);
        match *u.0 {
            N::Str | N::Lit(_) => self.prim,
            _ => self.index(u),
        }
    }

    /// Does `{name: ..}` after a value of this type name a field?
    pub(super) fn go_has_fields(&mut self, v: V<'a>) -> bool {
        !matches!(self.under(v).0, N::Std(..) | N::Unknown | N::Ext | N::Prim | N::Str | N::GoError)
    }

    /// Are `Name` keys in a literal of this type values, not fields? An outside type
    /// may be either: it is a map when every key is a constant or variable here.
    pub(super) fn go_is_map(&mut self, v: V<'a>, f: u32, all: ExId) -> bool {
        match *self.under(v).0 {
            N::Std(..) => true,
            N::Ext | N::Unknown | N::Prim => {
                let Ex::Array(keys) = &self.facts(f).exs[all as usize] else { return false };
                keys.iter().all(|k| {
                    let ds = self.resolve(f, Target::Ex(*k)).0;
                    ds.iter().any(|d| self.def(*d).kind == Kind::Variable)
                        || matches!(&self.facts(f).exs[*k as usize], Ex::Sym(s) if self.facts(f).syms[*s as usize].defs.is_empty())
                })
            }
            _ => false,
        }
    }

    /// Fields and methods of `v`: its own, then level by level those of what it
    /// embeds, so that the shallowest wins.
    pub(super) fn go_look(&mut self, v: V<'a>, name: Name, out: &mut Look<'a>, d: u32) -> bool {
        let mut level = vec![v];
        let mut seen: Vec<V<'a>> = vec![];
        let mut open = false;
        for _ in 0..12 {
            let mut next = vec![];
            for v in std::mem::take(&mut level) {
                if seen.contains(&v) {
                    continue;
                }
                seen.push(v);
                let N::Inst(g, args) = *v.0 else {
                    let mut one = Look::default();
                    if self.look(v, name, &mut one, d + 1) {
                        out.hits.extend(one.hits);
                        out.values.extend(one.values);
                        return true;
                    }
                    open |= !one.unknown;
                    continue;
                };
                for g in std::iter::once(g).chain(self.amb.adds.get(&g).into_iter().flatten().copied()) {
                    let def = self.def(g);
                    let env = self.bind(g.file, &def.tparams, args);
                    if let Some(s) = def.shape
                        && self.shape_member(g.file, s, name, false, env, out, d)
                    {
                        return true;
                    }
                }
                let def = self.def(g);
                let env = self.bind(g.file, &def.tparams, args);
                next.extend(self.bases(g, env));
                // `type A B` has the fields of `B`.
                if def.ty.is_some() {
                    let u = self.under(v);
                    if u != v && !matches!(u.0, N::Std(..) | N::Str | N::Prim | N::Fn(..)) {
                        next.push(u);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            level = next;
        }
        if open {
            out.values.push(self.ext);
        } else {
            out.unknown = true;
        }
        false
    }

    /// The methods a value needs to go where interface `v` is asked for.
    pub(super) fn go_wanted(&mut self, v: V<'a>) -> Option<Vec<(Name, Gid)>> {
        if let N::GoError = *v.0 {
            return Some(vec![(GO_ERROR_METHOD, self.amb.go_error?)]);
        }
        if let N::Shape(f, s, _) = *v.0 {
            let mut out = vec![];
            if self.facts(f).go && self.facts(f).shapes[s as usize].asks {
                self.go_methods(v, 0, &mut out);
            }
            return (!out.is_empty()).then_some(out);
        }
        let N::Inst(g, _) = *v.0 else { return None };
        let v = if self.def(g).ty.is_some() { self.under(v) } else { v };
        let N::Inst(g, _) = *v.0 else { return None };
        if self.def(g).kind != Kind::Interface || !self.facts(g.file).go {
            return None;
        }
        let mut out = vec![];
        self.go_methods(v, 0, &mut out);
        (!out.is_empty()).then_some(out)
    }

    /// Those that `have` does not have (or, if `.1`, has with other parameters).
    pub(super) fn go_lacks(&mut self, have: V<'a>, need: &[(Name, Gid)]) -> Vec<(Gid, bool)> {
        if !matches!(have.0, N::Inst(..)) || self.keys(have, 0).is_none() {
            return vec![];
        }
        let mut ms = vec![];
        self.go_methods(have, 0, &mut ms);
        // Private methods of installed packages are not read.
        let N::Inst(t, _) = *have.0 else { return vec![] };
        let hidden = |w: Gid| !self.def(w).exported && t.file.max(w.file) as usize >= self.amb.own;
        let lack = |(n, w): &(Name, Gid)| match ms.iter().find(|m| m.0 == *n) {
            None => Some((*w, false)),
            Some((_, h)) => (takes(self.files, *h) != takes(self.files, *w)).then_some((*w, true)),
        };
        need.iter().filter(|(_, w)| !hidden(*w)).filter_map(lack).collect()
    }

    /// Every method of a type or interface, its own before those it embeds.
    fn go_methods(&mut self, v: V<'a>, d: u32, out: &mut Vec<(Name, Gid)>) {
        if let (N::GoError, Some(g)) = (v.0, self.amb.go_error) {
            out.push((GO_ERROR_METHOD, g));
        }
        if let N::Shape(f, s, _) = *v.0
            && d <= 6
        {
            let facts = self.facts(f);
            let shape = &facts.shapes[s as usize];
            for m in &shape.members {
                if let Some(def) = m.def.filter(|d| facts.defs[*d as usize].kind == Kind::Method) {
                    out.push((m.name, Gid { file: f, def }));
                }
            }
            for x in &shape.spreads {
                let v = self.ex(f, *x);
                let mut more = vec![];
                self.go_methods(v, d + 1, &mut more);
                more.retain(|m| !out.iter().any(|o| o.0 == m.0));
                out.extend(more);
            }
            return;
        }
        let N::Inst(g, args) = *v.0 else { return };
        if d > 6 || !self.facts(g.file).go {
            return;
        }
        for g in std::iter::once(g).chain(self.amb.adds.get(&g).into_iter().flatten().copied()) {
            let facts = self.facts(g.file);
            let Some(s) = self.def(g).shape else { continue };
            for m in &facts.shapes[s as usize].members {
                if let Some(def) = m.def
                    && facts.defs[def as usize].kind == Kind::Method
                    && !out.iter().any(|(n, _)| *n == m.name)
                {
                    out.push((m.name, Gid { file: g.file, def }));
                }
            }
        }
        let env = self.bind(g.file, &self.def(g).tparams, args);
        // `type A B` has the methods of an interface `B`, and of what a struct `B` embeds.
        if self.def(g).ty.is_some() {
            let u = self.under(v);
            match *u.0 {
                N::GoError => self.go_methods(u, d + 1, out),
                N::Inst(b, _) if u != v && self.def(b).kind == Kind::Interface => self.go_methods(u, d + 1, out),
                N::Inst(b, args) if u != v => {
                    let env = self.bind(b.file, &self.def(b).tparams, args);
                    for b in self.bases(b, env) {
                        self.go_methods(b, d + 1, out);
                    }
                }
                _ => {}
            }
        }
        for b in self.bases(g, env) {
            self.go_methods(b, d + 1, out);
        }
    }

    /// Is this call given the right number of arguments? Go allows no other.
    pub(super) fn go_misfit(&mut self, f: u32, e: ExId, r: &Ref) -> Option<(Gid, Why)> {
        let facts = self.facts(f);
        let argc = match (r.argc, facts.handed_on.get(&r.pos)) {
            (Some(n), _) => Some(n as usize),
            (None, Some(x)) => match *self.ex(f, *x).0 {
                N::Std(Std::Tuple, vs) => Some(vs.len()),
                N::Unknown | N::Ext => None,
                _ => Some(1),
            },
            _ => None,
        };
        let v = self.ex(f, e);
        let v = self.under(v);
        let mut called = String::new();
        let (g, fun) = match *v.0 {
            N::Over(g, _) => (g, &self.facts(g.file).funcs[*self.def(g).funcs.first()? as usize]),
            // A field, parameter or variable that holds a function.
            N::Fn(cf, fx, _) => {
                let fun = &self.facts(cf).funcs[fx as usize];
                match (self.resolve(f, r.target).0.first(), &facts.exs[e as usize], r.from) {
                    (Some(g), ..) => (*g, fun),
                    (None, Ex::Sym(s), Some(def)) => {
                        called = format!(" to `{}`", facts.syms[*s as usize].name);
                        (Gid { file: f, def }, fun)
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        // What another build calls may be another variant of it.
        let variants = |x: &Self| {
            let named = x.amb.go.names.get(&(x.amb.go.of[g.file as usize], nm(&x.def(g).name)));
            named.is_some_and(|v| v.iter().filter(|o| o.file != g.file).count() > 0)
        };
        let elsewhere = |x: &Self| !facts.built && (g.file as usize >= x.amb.own || variants(x));
        if let Some(n) = argc {
            // `T.Method(x, ..)` takes the receiver first.
            let on_type = match facts.exs[e as usize] {
                Ex::Member(o, _) => matches!(self.ex(f, o).0, N::Static(_)),
                _ => false,
            };
            let need = fun.required as usize + on_type as usize;
            if (n < need || n > need && !fun.rest) && !elsewhere(self) {
                return Some((g, (format!("passes {n}{called}, takes {need}{}", if fun.rest { " or more" } else { "" }), None)));
            }
        }
        let room = *facts.fills.get(&r.pos)?;
        (room != fun.gives && !elsewhere(self)).then(|| {
            let of = if called.is_empty() { String::new() } else { called.replace(" to ", "") + " " };
            (
                g,
                (
                    format!(
                        "{of}gives {} value{}, and {room} {} expected",
                        fun.gives,
                        if fun.gives == 1 { "" } else { "s" },
                        if room == 1 { "is" } else { "are" }
                    ),
                    None,
                ),
            )
        })
    }
}

/// Parameters, whether the last takes any number, and results.
fn takes(files: &[File], g: Gid) -> Option<(usize, bool, usize)> {
    let facts = &files[g.file as usize].facts;
    let f = &facts.funcs[*facts.defs[g.def as usize].funcs.first()? as usize];
    Some((f.params.len(), f.rest, f.gives as usize))
}

/// Method of a type -> the method it stands behind in every interface it satisfies.
pub(super) fn implementations(files: &[File], own: usize, amb: &Ambient, out: &mut Links) {
    if !files[..own].iter().any(|f| f.facts.go) {
        return;
    }
    let arena = Bump::new();
    let mut ev = Eval::new(files, amb, &arena);
    let (mut faces, mut types) = (vec![], vec![]);
    for (i, f) in files.iter().enumerate().filter(|(_, f)| f.facts.go) {
        let far = i >= own;
        let made_here = |d: &u32| !f.facts.parts.iter().any(|p| p.1 == *d) && !f.facts.aliases.contains(d);
        for def in (0..f.facts.defs.len() as u32).filter(made_here) {
            let g = Gid { file: i as u32, def };
            let kind = ev.def(g).kind;
            if !matches!(kind, Kind::Interface | Kind::Class | Kind::Type) || far && kind != Kind::Interface {
                continue;
            }
            ev.start();
            let v = ev.inst(g, &[]);
            let mut ms = vec![];
            ev.go_methods(v, 0, &mut ms);
            if ms.is_empty() {
                continue;
            }
            if kind == Kind::Interface { faces.push((g, ms)) } else { types.push(ms) }
        }
    }
    let mut having: FxHashMap<Name, Vec<u32>> = FxHashMap::default();
    for (i, ms) in types.iter().enumerate() {
        ms.iter().for_each(|m| having.entry(m.0).or_default().push(i as u32));
    }
    let takes = |g: Gid| takes(files, g);
    for (face, want) in &faces {
        // An embedded interface from outside asks for more than is known here.
        ev.start();
        let v = ev.inst(*face, &[]);
        if ev.keys(v, 0).is_none() {
            continue;
        }
        let Some(rare) = want.iter().map(|m| having.get(&m.0).map_or(&[][..], |v| v)).min_by_key(|v| v.len()) else { continue };
        for t in rare {
            let have = &types[*t as usize];
            let pairs: Vec<(Gid, Gid)> =
                want.iter().filter_map(|(n, w)| have.iter().find(|h| h.0 == *n && takes(h.1) == takes(*w)).map(|h| (h.1, *w))).collect();
            if pairs.len() == want.len() {
                if face.file as usize >= own {
                    out.outward.extend(pairs.into_iter().map(|p| p.0).filter(|m| (m.file as usize) < own));
                    continue;
                }
                out.overrides.extend(pairs.into_iter().filter(|(a, b)| a != b && (a.file.max(b.file) as usize) < own));
            }
        }
    }
}

/// The names `x` of every `x.y` that no scope of the file declares.
pub fn qualifiers(facts: &FileFacts) -> FxHashSet<Name> {
    let of_ex = facts.exs.iter().filter_map(|e| match e {
        Ex::Member(o, _) => match facts.exs[*o as usize] {
            Ex::Global(n) => Some(n),
            _ => None,
        },
        _ => None,
    });
    let of_ty = facts.tys.iter().filter_map(|t| match t {
        Ty::Qual(q, ..) => match facts.tys[*q as usize] {
            Ty::GoName(n, ..) => Some(n),
            _ => None,
        },
        _ => None,
    });
    of_ex.chain(of_ty).collect()
}

/// Is a name that nothing here declares surely a mistake? Only when every way it
/// could come into the file is known.
pub fn undeclared(files: &[File], f: u32, r: &Ref) -> bool {
    let file = &files[f as usize];
    let facts = &file.facts;
    if facts.parse_errors > 0
        || facts.specs.iter().any(|s| &**s == "C")
        || facts.stars.iter().any(|s| !matches!(file.dests.get(s), Some(Dest::File(_))))
    {
        return false;
    }
    let name = match r.target {
        Target::Ex(e) => match facts.exs[e as usize] {
            Ex::Global(n) => n,
            Ex::MapKey(_, key, _) => match facts.exs[key as usize] {
                Ex::Global(n) => n,
                _ => return false,
            },
            _ => return false,
        },
        Target::Ty(t) => match facts.tys[t as usize] {
            Ty::GoName(n, ..) => n,
            _ => return false,
        },
        _ => return false,
    };
    // A name nothing is asked of is not a package's.
    if !qualifiers(facts).contains(&name) {
        return true;
    }
    // The package at `example.com/go-yaml` may well call itself `yaml`: an import
    // whose expected name is never used has another one.
    let used = |s: SymIx| {
        facts.refs.iter().any(|r| match r.target {
            Target::Ex(e) => matches!(facts.exs[e as usize], Ex::Sym(x) if x == s),
            Target::Ty(t) => matches!(facts.tys[t as usize], Ty::Sym(x, _) if x == s),
            _ => false,
        })
    };
    let mut imports = facts.syms.iter().enumerate().filter_map(|(i, s)| match &s.src {
        SymSrc::Import(spec, _) => Some((i as u32, spec)),
        _ => None,
    });
    !imports.any(|(i, spec)| match file.dests.get(spec) {
        Some(Dest::File(d)) => nm(&files[*d as usize].facts.package) == name,
        _ => !used(i),
    })
}
