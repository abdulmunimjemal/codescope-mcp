use codescope::facts::*;
use std::collections::BTreeMap;
fn main() {
    println!(
        "Ref {} Ex {} Ty {} Def {} Member {} Shape {} Func {} Sym {} FileFacts {}",
        size_of::<Ref>(),
        size_of::<Ex>(),
        size_of::<Ty>(),
        size_of::<Def>(),
        size_of::<Member>(),
        size_of::<Shape>(),
        size_of::<Func>(),
        size_of::<Sym>(),
        size_of::<FileFacts>()
    );
    let p = codescope::project::load(std::path::Path::new(&std::env::args().nth(1).unwrap()), None);
    let mut m: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut outside = 0;
    for (i, f) in p.files.iter().enumerate() {
        let f = &f.facts;
        if i >= p.own().len() {
            outside += 1;
        }
        let mut a = |n, len: usize, cap: usize, s: usize| {
            let e = m.entry(n).or_default();
            e.0 += len * s;
            e.1 += cap * s;
        };
        a("refs", f.refs.len(), f.refs.capacity(), size_of::<Ref>());
        a("exs", f.exs.len(), f.exs.capacity(), size_of::<Ex>());
        a("tys", f.tys.len(), f.tys.capacity(), size_of::<Ty>());
        a("defs", f.defs.len(), f.defs.capacity(), size_of::<Def>());
        a("syms", f.syms.len(), f.syms.capacity(), size_of::<Sym>());
        a("funcs", f.funcs.len(), f.funcs.capacity(), size_of::<Func>());
        a("shapes", f.shapes.len(), f.shapes.capacity(), size_of::<Shape>());
        for s in &f.shapes {
            a("members", s.members.len(), s.members.capacity(), size_of::<Member>());
        }
        a("ctxs", f.ctxs.len(), f.ctxs.capacity(), 16);
        a("facts", 1, 1, size_of::<FileFacts>());
    }
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut texts = 0;
    for f in p.own() {
        for e in &f.facts.exs {
            let s = format!("{e:?}");
            *kinds.entry(s.split(['(', ' ']).next().unwrap().to_string()).or_default() += 1;
        }
        texts +=
            f.facts.syms.iter().map(|s| s.name.len() + 16).sum::<usize>() + f.facts.defs.iter().map(|s| s.name.len() + 16).sum::<usize>();
    }
    println!("texts {} MB, call_ctx {}", texts >> 20, p.own().iter().map(|f| f.facts.call_ctx.len()).sum::<usize>());
    let mut k: Vec<_> = kinds.into_iter().collect();
    k.sort_by_key(|k| std::cmp::Reverse(k.1));
    println!("{:?}", &k[..14]);
    println!("outside files {outside}");
    for (k, (l, c)) in m {
        println!("{k:8} {:5} MB used {:5} MB held", l >> 20, c >> 20);
    }
}
