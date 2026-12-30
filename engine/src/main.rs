mod extract;
mod facts;
mod link;
mod project;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let p = project::load(std::path::Path::new(&root));
    if std::env::args().nth(2).as_deref() == Some("--explain") {
        let a = std::env::args().nth(3).unwrap();
        let (path, line) = a.rsplit_once(':').unwrap();
        print!("{}", link::explain(&p.files, path, line.parse().unwrap()));
        return;
    }
    let t = p.times;
    let defs: usize = p.files.iter().map(|f| f.facts.defs.len()).sum();
    let refs: usize = p.files.iter().map(|f| f.facts.refs.len()).sum();
    println!(
        "files={} defs={defs} refs={refs} proven={} possible={} limited={} | walk {:?} parse {:?} resolve {:?} link {:?}",
        p.files.len(), p.links.edges.len(), p.links.possible.len(), p.links.limited, t.walk, t.parse, t.resolve, t.link
    );
    if std::env::args().nth(2).as_deref() == Some("--dump") {
        let pos = |f: u32, r: u32| serde_json::json!([p.files[f as usize].path, p.files[f as usize].facts.refs[r as usize].pos]);
        let list = |keys: bool| -> Vec<_> { p.links.edges.iter().filter(|e| (p.files[e.file as usize].facts.refs[e.rf as usize].kind == facts::RefKind::Key) == keys).map(|e| {
            let (f, d) = (&p.files[e.file as usize], &p.files[e.to.file as usize]);
            let def = &d.facts.defs[e.to.def as usize];
            let mut to = vec![format!("{}:{}", d.path, def.line)];
            to.extend(def.more_lines.iter().map(|l| format!("{}:{l}", d.path)));
            serde_json::json!([f.path, f.facts.refs[e.rf as usize].pos, to])
        }).collect() };
        let (proven, keys) = (list(false), list(true));
        let possible: Vec<_> = p.links.possible.iter().map(|&(f, r)| pos(f, r)).collect();
        let seen: Vec<_> = p.files.iter().enumerate().flat_map(|(i, f)| (0..f.facts.refs.len()).map(move |r| (i as u32, r as u32))).map(|(f, r)| pos(f, r)).collect();
        let out = serde_json::json!({"proven": proven, "possible": possible, "seen": seen, "keys": keys});
        std::fs::write(std::env::args().nth(3).unwrap(), out.to_string()).unwrap();
    }
}
