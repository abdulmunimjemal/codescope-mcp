//! TypeScript: `private`, `protected` and `abstract`.

use super::*;

impl<'g, 'a> Eval<'g, 'a> {
    /// Classes that leave out what the abstract classes they extend ask for.
    pub(super) fn link_unfinished(&mut self, f: u32, out: &mut Links) {
        let facts = self.facts(f);
        if facts.py || facts.go || self.unchecked(f) || self.files[f as usize].path.ends_with(".d.ts") {
            return;
        }
        for (i, d) in facts.defs.iter().enumerate() {
            if d.kind != Kind::Class || d.extends.is_none() || facts.abstracts.contains_key(&(i as u32)) {
                continue;
            }
            self.start();
            let me = Gid { file: f, def: i as u32 };
            let need = self.still_abstract(me);
            if !self.limited && !self.tainted {
                out.lacking.extend(need.into_iter().map(|member| Lack {
                    file: f,
                    line: d.line,
                    member,
                    by: Some(me),
                    differs: false,
                    made: None,
                }));
            }
        }
    }

    /// Members that the classes above `me` ask for, and that nothing nearer has.
    fn still_abstract(&mut self, me: Gid) -> Vec<Gid> {
        let (mut need, mut seen) = (vec![], FxHashSet::default());
        let mut at = me;
        for _ in 0..24 {
            let d = self.def(at);
            let Some(s) = d.shape else { return vec![] };
            let facts = self.facts(at.file);
            let shape = &facts.shapes[s as usize];
            // An interface of the same name says that the members are there.
            if shape.open || self.amb.adds.contains_key(&at) {
                return vec![];
            }
            let asked = facts.abstracts.get(&at.def);
            for m in shape.members.iter().filter(|m| !m.is_static) {
                if seen.insert(m.name)
                    && let Some(def) = m.def.filter(|d| asked.is_some_and(|a| a.contains(d)))
                {
                    need.push(Gid { file: at.file, def });
                }
            }
            if d.extends.is_none() {
                break;
            }
            match self.bases(at, &[]).first().map(|b| *b.0) {
                Some(N::Inst(up, _)) if self.def(up).kind == Kind::Class => at = up,
                // What stands above the last known class does not change what that one asks for.
                _ => break,
            }
        }
        need
    }
}

pub(super) fn uses(files: &[File], edges: &[Edge]) -> Vec<((u32, u32), Gid)> {
    let shut = |e: &Edge| {
        let there = &files[e.to.file as usize].facts;
        let (from, r) = (&files[e.file as usize], &files[e.file as usize].facts.refs[e.rf as usize]);
        if there.kept.is_empty() && there.abstracts.is_empty() || from.facts.unchecked || is_script(&from.path) {
            return None;
        }
        let d = &there.defs[e.to.def as usize];
        // The member that says so, and the class around it.
        let (d, class, private) = if d.kind == Kind::Class {
            if r.kind != RefKind::New {
                return None;
            }
            if there.abstracts.contains_key(&e.to.def) {
                return Some(e.to);
            }
            let maker = there.shapes[d.shape? as usize].members.iter().find(|m| m.name == nm("constructor"))?.def?;
            (maker, e.to.def, *there.kept.get(&maker)?)
        } else {
            // `x["get"]` is a way around it that the language allows.
            if !matches!(r.target, Target::Ex(x) if matches!(from.facts.exs[x as usize], Ex::Member(..)))
                || from.facts.quoted.contains(&r.pos)
            {
                return None;
            }
            (e.to.def, d.owner?, *there.kept.get(&e.to.def)?)
        };
        let inside = |c: &Def| c.kind == Kind::Class && c.start <= r.pos && r.pos < c.end;
        let allowed = match private {
            true => e.file == e.to.file && inside(&there.defs[class as usize]),
            // Any class may be one that extends it.
            false => from.facts.defs.iter().any(inside),
        };
        (!allowed).then_some(Gid { file: e.to.file, def: d })
    };
    // A value that may be one of several things: only when none of them allows it.
    let mut of: FxHashMap<(u32, u32), Gid> = FxHashMap::default();
    for e in edges {
        if let Some(d) = shut(e) {
            of.insert((e.file, e.rf), d);
        }
    }
    for e in edges {
        if of.contains_key(&(e.file, e.rf)) && shut(e).is_none() {
            of.remove(&(e.file, e.rf));
        }
    }
    let mut out: Vec<_> = of.into_iter().collect();
    out.sort_unstable();
    out
}
