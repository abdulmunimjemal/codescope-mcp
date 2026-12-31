//! What a project loads from installed packages: `outside DIR`.
use codescope::project::load;
use std::collections::BTreeMap;
fn main() {
    let p = load(std::path::Path::new(&std::env::args().nth(1).expect("DIR")), None);
    let mut by: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    for f in &p.files[p.own..] {
        let e = by.entry(f.path.rsplit_once('/').map_or("", |x| x.0)).or_default();
        e.0 += 1;
        e.1 += std::fs::metadata(&f.path).map_or(0, |m| m.len());
    }
    let mut v: Vec<_> = by.into_iter().collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1.1));
    println!("{} packages, {} files, {} KB", v.len(), v.iter().map(|x| x.1.0).sum::<usize>(), v.iter().map(|x| x.1.1).sum::<u64>() / 1024);
    for (d, (n, b)) in v.iter().take(12) {
        println!("  {:>6} KB {n:>4} files {d}", b / 1024);
    }
}
