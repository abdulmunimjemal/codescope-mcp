//! Finding one's way: explore, path, callers, family, history, map and unused, on a small shop.

use codescope::{explore, project, survey};
use std::path::PathBuf;
use std::process::Command;

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn with(files: &[(&str, &str)]) -> Repo {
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

    fn git(&self, args: &[&str]) {
        let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        assert!(Command::new("git").arg("-C").arg(&self.0).args(set).args(args).status().unwrap().success(), "git {args:?}");
    }

    fn commit(&self, say: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", say]);
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn load(&self) -> project::Project {
        project::load(&self.0, None)
    }
}

const SHOP: &[(&str, &str)] = &[
    (
        "shop/orders.py",
        "from shop.pay import Gateway, Card\n\n\ndef place(cart, gateway: Gateway):\n    \"\"\"Place an order and take the money for it.\"\"\"\n    total = add_up(cart)\n    return gateway.charge(total)\n\n\ndef add_up(cart):\n    return sum(cart)\n\n\ndef forgotten(cart):\n    return len(cart)\n\n\ndef on_paid(event):\n    return event\n\n\ndef only_in_tests():\n    return 1\n",
    ),
    (
        "shop/pay.py",
        "from abc import ABC, abstractmethod\n\n\nclass Gateway(ABC):\n    @abstractmethod\n    def charge(self, amount): ...\n\n\nclass Card(Gateway):\n    def charge(self, amount):\n        return send(amount)\n\n\nclass Cash(Gateway):\n    def charge(self, amount):\n        return amount\n\n\ndef send(amount):\n    return round(amount)\n",
    ),
    (
        "shop/web.py",
        "from shop import orders\nfrom shop.orders import place\nfrom shop.pay import Card\n\n\ndef checkout(request):\n    return place(request.cart, Card())\n\n\ndef hear(kind, event):\n    return getattr(orders, f\"on_{kind}\")(event)\n\n\nif __name__ == \"__main__\":\n    checkout(None)\n    hear(\"paid\", 1)\n",
    ),
    (
        "tests/test_orders.py",
        "from shop.orders import add_up, only_in_tests\n\n\ndef test_sum():\n    assert add_up([1]) == only_in_tests()\n",
    ),
];

#[test]
fn a_question_is_answered_with_the_way_things_run() {
    let r = Repo::with(SHOP);
    let p = r.load();
    let t = explore::explore(&p, "how is an order placed and the money taken", false);
    assert!(t.contains("shop/orders.py:4 place"), "{t}");
    assert!(t.contains("total = add_up(cart)"), "{t}");

    // Through an abstract method, to one of those it stands for, and to what that calls.
    let t = explore::path(&p, "checkout send");
    assert!(t.starts_with("`checkout` leads to `send` in 4 steps"), "{t}");
    for l in [
        "shop/web.py:7: return place(",
        "shop/orders.py:7: return gateway.charge(total)",
        "stands for 2",
        "shop/pay.py:11: return send(amount)",
    ] {
        assert!(t.contains(l), "{l} in {t}");
    }
    let t = explore::path(&p, "send checkout");
    assert!(t.contains("Nothing leads from `send` to `checkout`. The other way round:"), "{t}");
    assert!(explore::path(&p, "forgotten send").starts_with("No way from"));
    assert!(explore::path(&p, "forgotten").contains("Two names"));
}

#[test]
fn callers_calls_and_family_are_trees() {
    let r = Repo::with(SHOP);
    let p = r.load();
    let t = explore::tree(&p, "send", false, false);
    let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s} in {t}"));
    assert!(at("Card.charge") < at("Gateway.charge") && at("Gateway.charge") < at(" place") && at(" place") < at(" checkout"), "{t}");
    let t = explore::tree(&p, "checkout", true, false);
    for d in ["place", "add_up", "Card.charge", "Cash.charge", "send"] {
        assert!(t.contains(d), "{d} in {t}");
    }
    let t = explore::family(&p, "Gateway", false);
    assert!(t.contains("Those that are one:") && t.contains("Card") && t.contains("Cash"), "{t}");
    let t = explore::family(&p, "Card.charge", false);
    assert!(t.contains("It is a:\n    shop/pay.py:6 Gateway.charge"), "{t}");
}

#[test]
fn the_past_says_what_belongs_together() {
    let r = Repo::with(SHOP);
    for i in 0..3 {
        for f in ["shop/pay.py", "shop/web.py"] {
            let t = std::fs::read_to_string(r.0.join(f)).unwrap();
            r.write(f, &format!("{t}\nX{i} = {i}\n"));
        }
        r.commit("fix: rounding");
    }
    let p = r.load();
    let t = explore::history(&p, "shop/pay.py", false);
    assert!(t.contains("shop/web.py") && t.contains("fix: rounding"), "{t}");
    assert!(!t.contains("tests/test_orders.py"), "{t}");
}

#[test]
fn the_map_says_what_there_is() {
    let r = Repo::with(SHOP);
    r.write("pyproject.toml", "[project.scripts]\nshop = \"shop.web:checkout\"\n");
    r.write("shop/a.py", "import shop.b\n");
    r.write("shop/b.py", "import shop.a\n");
    let t = survey::map(&r.load(), false);
    for l in ["Python 6", "shop: 5 files", "tests: 1 file  -> shop", "`shop` runs shop.web:checkout", "shop/web.py: a program by itself"] {
        assert!(t.contains(l), "{l} in {t}");
    }
    assert!(t.contains("IN A RING: 1") && t.contains("shop/a.py -> shop/b.py"), "{t}");
    assert!(survey::map(&Repo::with(&[("a.txt", "x")]).load(), false).contains("No source files"));
}

#[test]
fn unused_is_only_what_nothing_may_mean() {
    let r = Repo::with(SHOP);
    let t = survey::unused(&r.load(), "", false);
    let (sure, tests) = t.split_once("ONLY TESTS USE IT").unwrap();
    assert!(sure.contains(" forgotten ") && sure.contains(" Cash ") && sure.contains("2 definitions,"), "{t}");
    assert!(tests.contains("only_in_tests") && !tests.contains("add_up"), "{t}");
    // `f"on_{kind}"` may mean it.
    assert!(!t.contains("on_paid") && t.contains("Left out: 1 definition"), "{t}");
    // A name in a comment is enough to stay silent.
    r.write("docs/notes.md", "Call `forgotten` by hand.\n");
    assert!(!survey::unused(&r.load(), "", false).contains(" forgotten "));
    assert!(survey::unused(&r.load(), "shop/web.py", false).starts_with("Of "));
}
