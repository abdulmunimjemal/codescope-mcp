//! Prints what the Go parser saw, for comparing it with Go's own: `goparse FILE..`
use codescope::goparse;
fn main() {
    let list = std::fs::read_to_string(std::env::args().nth(1).expect("a file with paths")).expect("readable");
    let texts: Vec<(&str, String)> = list.lines().filter_map(|p| Some((p, std::fs::read_to_string(p).ok()?))).collect();
    let bytes: usize = texts.iter().map(|t| t.1.len()).sum();
    let t = std::time::Instant::now();
    let trees: Vec<_> = texts.iter().map(|(p, t)| (p, goparse::parse(t))).collect();
    let took = t.elapsed();
    let mut out = String::new();
    for (p, f) in &trees {
        let n: Vec<String> = goparse::names(f).iter().map(|n| n.to_string()).collect();
        out += &format!("{p} {} {}\n", f.errors.count, n.join(","));
    }
    print!("{out}");
    eprintln!("{} files, {bytes} bytes in {took:?}: {:.0} MB/s on one thread", trees.len(), bytes as f64 / 1e6 / took.as_secs_f64());
}
