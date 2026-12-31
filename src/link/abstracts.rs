//! Python: classes that leave out what the abstract classes they are based on ask for.

use super::*;

impl<'g, 'a> Eval<'g, 'a> {
    pub(super) fn link_abstract(&mut self, f: u32, out: &mut Links) {
        let facts = self.facts(f);
        if !facts.py {
            return;
        }
        for (i, d) in facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Class) {
            if d.extends.is_none() && d.bases.is_empty() {
                continue;
            }
            self.start();
            let me = Gid { file: f, def: i as u32 };
            let v = self.inst(me, &[]);
            let line = self.order(v, 0);
            out.based_on.extend(line[1..].iter().filter_map(|v| if let N::Inst(g, _) = *v.0 { Some(g) } else { None }));
            let Some((need, met)) = self.left_out(line).filter(|_| !self.limited && !self.tainted) else { continue };
            if need.is_empty() && met {
                out.complete.insert(me);
            }
            let lack = |member| Lack { file: f, line: d.line, member, by: Some(me), differs: false, made: None };
            out.unmade.extend(need.into_iter().map(lack));
        }
    }

    /// What a class with this order of lookup still has to define, and does it define
    /// anything that was asked for. `None` where Python would not mind, or something
    /// about it is not known.
    fn left_out(&mut self, line: &[V<'a>]) -> Option<(Vec<Gid>, bool)> {
        let mut strict = false;
        let (mut need, mut met) = (vec![], false);
        let mut seen: FxHashMap<Name, bool> = FxHashMap::default();
        for v in line {
            let N::Inst(c, _) = *v.0 else { return None };
            let facts = self.facts(c.file);
            let none = PyClass::default();
            let k = facts.classes.get(&c.def).unwrap_or(&none);
            let shape = &facts.shapes[self.def(c).shape? as usize];
            // Only `object` itself looks at what is left out.
            let own_way = shape.members.iter().any(|m| m.name == DUNDER_NEW);
            if own_way || shape.open || k.open || k.std.is_some() || k.meta.is_some() || facts.dynamic || self.is_odd(c) {
                return None;
            }
            strict |= k.strict;
            let mut here = vec![];
            for m in &shape.members {
                let asked = k.asks.contains(&m.name);
                match seen.get(&m.name) {
                    Some(before) => met |= asked && !before,
                    None => {
                        here.push((m.name, asked));
                        // `Shape.area = ..` further down comes too late: Python looks once.
                        if asked {
                            need.extend(m.def.map(|def| Gid { file: c.file, def }));
                        }
                    }
                }
            }
            seen.extend(here);
        }
        need.sort_unstable();
        need.dedup();
        strict.then_some((need, met))
    }
}

/// Tells the classes that are certainly in use from those that others are to finish.
pub(super) fn sort_out(files: &[File], out: &mut Links) {
    let mut made: FxHashMap<Gid, (u32, u32)> = FxHashMap::default();
    let wanted: FxHashSet<Gid> = out.unmade.iter().filter_map(|l| l.by).collect();
    if wanted.is_empty() {
        return;
    }
    for e in out.edges.iter().filter(|e| wanted.contains(&e.to)) {
        let facts = &files[e.file as usize].facts;
        let r = &facts.refs[e.rf as usize];
        if r.kind == RefKind::Call && !facts.excused.contains(&r.line) {
            made.entry(e.to).or_insert((e.file, r.line));
        }
    }
    let (used, rest): (Vec<Lack>, Vec<Lack>) =
        std::mem::take(&mut out.unmade).into_iter().partition(|l| l.by.is_some_and(|c| made.contains_key(&c)));
    out.lacking.extend(used.into_iter().map(|l| Lack { made: l.by.and_then(|c| made.get(&c).copied()), ..l }));
    // One that asks for something itself is for others to finish.
    let asks = |c: &Gid| files[c.file as usize].facts.classes.get(&c.def).is_some_and(|k| !k.asks.is_empty());
    out.unmade = rest.into_iter().filter(|l| l.by.is_some_and(|c| !out.based_on.contains(&c) && !asks(&c))).collect();
    out.unmade.sort_unstable();
}
