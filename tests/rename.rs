//! A new name everywhere it is meant, or nowhere.

mod common;
use codescope::rename::rename;
use common::Repo;

fn read(r: &Repo, f: &str) -> String {
    std::fs::read_to_string(r.0.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"))
}

fn go(r: &Repo, what: &str, new: &str) -> String {
    rename(&r.0, what, new, true, false, None).unwrap_or_else(|e| e)
}

#[test]
fn typescript() {
    let files = [
        ("package.json", "{}"),
        ("tsconfig.json", "{ \"compilerOptions\": { \"jsx\": \"react\" } }"),
        (
            "src/cart.ts",
            "export interface Cart { total: number; owner?: string }\nexport function price(c: Cart) { return c.total }\nexport function make(total: number): Cart { return { total } }\n",
        ),
        ("src/index.ts", "export { price, make as build } from './cart'\nexport type { Cart } from './cart'\n"),
        (
            "src/use.ts",
            "import { price as cost, build, type Cart } from './index'\nconst { total } = build(1)\nexport const all = { price: 1, cost, total }\nexport const sum = (c: Cart) => cost(c) + c.total + total\n",
        ),
        (
            "src/view.tsx",
            "import { price } from './cart'\nexport function Row(p: { n: number }) { return <b>{p.n}</b> }\nexport const Two = () => <Row n={1}><Row n={price({ total: 2 })}></Row></Row>\nexport const shown = { price }\n",
        ),
    ];
    let r = Repo::with(&files);
    let t = go(&r, "price", "amount");
    assert!(t.contains("still lead where they led") && t.contains("Written."), "{t}");
    assert_eq!(read(&r, "src/index.ts"), "export { amount, make as build } from './cart'\nexport type { Cart } from './cart'\n");
    let used = read(&r, "src/use.ts");
    assert!(used.contains("import { amount as cost, build") && used.contains("{ price: 1, cost, total }"), "{used}");
    let view = read(&r, "src/view.tsx");
    assert!(view.contains("n={amount({ total: 2 })}") && view.contains("shown = { price: amount }"), "{view}");

    go(&r, "Cart.total", "sum_of_it");
    assert!(read(&r, "src/cart.ts").contains("return { sum_of_it: total }"), "{}", read(&r, "src/cart.ts"));
    let used = read(&r, "src/use.ts");
    assert!(used.contains("const { sum_of_it: total } = build(1)") && used.contains("c.sum_of_it + total"), "{used}");

    r.write("src/old.js", "const { price } = require('./lib')\nmodule.exports = { twice: () => price(1) + price(2), price }\n");
    r.write("src/lib.js", "function price(n) { return n }\nmodule.exports = { price }\n");
    let t = go(&r, "src/lib.js:price", "amount");
    let (lib, old) = (read(&r, "src/lib.js"), read(&r, "src/old.js"));
    assert!(lib.contains("function amount(n)") && lib.contains("{ price: amount }"), "{t}\n{lib}");
    assert!(
        old.contains("const { price: amount } = require('./lib')") && old.contains("amount(1) + amount(2), price: amount }"),
        "{t}\n{old}"
    );

    go(&r, "Row", "Line");
    assert!(
        read(&r, "src/view.tsx").contains("<Line n={1}><Line n={amount({ sum_of_it: 2 })}></Line></Line>"),
        "{}",
        read(&r, "src/view.tsx")
    );
}

#[test]
fn a_name_that_would_catch_something_else_is_refused() {
    let r = Repo::with(&[
        (
            "a.py",
            "def price(c):\n    return c\n\n\ndef cost(c):\n    return price(c)\n\n\ndef show(c):\n    amount = 2\n    return price(c) + amount\n",
        ),
        ("b.py", "from a import price\n\n\nclass Row:\n    def price(self):\n        return price(1)\n"),
    ]);
    for new in ["cost", "amount"] {
        let t = go(&r, "a.py:price", new);
        assert!((t.contains("NOT DONE") || t.contains("is there already: a.py:5")) && !t.contains("Written"), "{new}: {t}");
    }
    assert!(go(&r, "price", "worth").contains("2 have that name"), "{}", go(&r, "price", "worth"));
    assert!(go(&r, "a.py:price", "class").contains("cannot be a name"));
    assert!(go(&r, "a.py:price", "a b").contains("cannot be a name"));
    assert!(read(&r, "a.py").contains("def price(c)") && read(&r, "b.py").contains("import price"));
    // Said, and not written.
    let t = rename(&r.0, "a.py:price", "worth", false, false, None).unwrap();
    assert!(t.contains("4 edits in 2 files") || t.contains("5 edits in 2 files"), "{t}");
    assert!(read(&r, "a.py").contains("def price(c)"));
    go(&r, "a.py:price", "worth");
    assert_eq!(read(&r, "b.py"), "from a import worth\n\n\nclass Row:\n    def price(self):\n        return worth(1)\n");
}

#[test]
fn a_method_does_not_slip_under_another() {
    let r = Repo::with(&[("a.py", "class Base:\n    def go(self): ...\n\n\nclass Sub(Base):\n    def run(self): ...\n")]);
    let t = go(&r, "Base.go", "run");
    assert!(t.contains("NOT DONE") && t.contains("would override something else"), "{t}");
}

#[test]
fn what_has_to_be_named_alike_is() {
    let r = Repo::with(&[(
        "pay.py",
        "class Base:\n    def charge(self): ...\n\n\nclass Card(Base):\n    def charge(self):\n        return super().charge()\n\n\ndef run(b: Base, other):\n    b.charge()\n    other.charge()\n",
    )]);
    let t = go(&r, "Card.charge", "take");
    let now = read(&r, "pay.py");
    assert!(now.matches("def take").count() == 2 && now.contains("super().take()") && now.contains("b.take()"), "{now}");
    assert!(now.contains("other.charge()") && t.contains("may be meant") && t.contains("other.charge()"), "{t}");
}

#[test]
fn java_and_php_files_go_with_their_class() {
    let r = Repo::with(&[
        ("src/a/Cart.java", "package a;\npublic class Cart {\n  public Cart(int n) {}\n  static Cart empty() { return new Cart(0); }\n}\n"),
        ("src/b/Use.java", "package b;\nimport a.Cart;\nclass Use {\n  Cart c = new Cart(1);\n}\n"),
        ("composer.json", "{ \"autoload\": { \"psr-4\": { \"App\\\\\": \"app/\" } } }"),
        (
            "app/Order.php",
            "<?php\nnamespace App;\nclass Order {\n    public int $sum = 0;\n    public function add(int $n): self { $this->sum += $n; return $this; }\n}\n",
        ),
        ("app/Shop.php", "<?php\nnamespace App;\nuse App\\Order;\nfunction shop() { $o = new Order(); return $o->add(1)->sum; }\n"),
    ]);
    let t = go(&r, "Cart", "Basket");
    assert!(t.contains("src/a/Basket.java (was src/a/Cart.java)"), "{t}");
    let c = read(&r, "src/a/Basket.java");
    assert!(
        !r.0.join("src/a/Cart.java").exists()
            && c.contains("public Basket(int n)")
            && c.contains("static Basket empty() { return new Basket(0)"),
        "{c}"
    );
    assert!(read(&r, "src/b/Use.java").contains("import a.Basket;\nclass Use {\n  Basket c = new Basket(1);"));
    let t = go(&r, "Order.sum", "total");
    let o = read(&r, "app/Order.php");
    assert!(o.contains("public int $total = 0") && o.contains("$this->total += $n"), "{o}\n{t}");
    assert!(read(&r, "app/Shop.php").contains("->add(1)->total"));
}

#[test]
fn go_rust_c_and_csharp() {
    let r = Repo::with(&[
        ("go.mod", "module a\n\ngo 1.24\n"),
        (
            "main.go",
            "package main\n\nimport \"a/shop\"\n\nfunc main() {\n\tc := shop.Cart{Total: 1}\n\tprintln(c.Total, shop.Price(c))\n}\n",
        ),
        ("shop/shop.go", "package shop\n\ntype Cart struct{ Total int }\n\nfunc Price(c Cart) int { return c.Total }\n"),
    ]);
    go(&r, "Cart.Total", "Sum");
    go(&r, "Price", "Cost");
    assert!(read(&r, "main.go").contains("shop.Cart{Sum: 1}\n\tprintln(c.Sum, shop.Cost(c))"), "{}", read(&r, "main.go"));

    let r = Repo::with(&[
        ("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
        (
            "src/main.rs",
            "mod cart;\nuse cart::{Cart, price};\nfn main() {\n    let c = Cart { total: 1 };\n    let Cart { total } = &c;\n    println!(\"{}\", price(&c) + total);\n}\n",
        ),
        (
            "src/cart.rs",
            "pub struct Cart {\n    pub total: u32,\n}\npub fn price(c: &Cart) -> u32 {\n    c.total\n}\npub fn make(total: u32) -> Cart {\n    Cart { total }\n}\n",
        ),
    ]);
    go(&r, "Cart.total", "sum");
    go(&r, "price", "cost");
    let m = read(&r, "src/main.rs");
    assert!(
        m.contains("Cart { sum: 1 }")
            && m.contains("let Cart { sum: total } = &c")
            && m.contains("cost(&c) + total")
            && m.contains("{Cart, cost}"),
        "{m}"
    );
    assert!(read(&r, "src/cart.rs").contains("Cart { sum: total }"));

    let r = Repo::with(&[
        ("a.h", "int price(int n);\n"),
        ("a.c", "#include \"a.h\"\nint price(int n) { return n; }\n"),
        ("b.c", "#include \"a.h\"\nint main(void) { return price(1); }\n"),
    ]);
    let t = go(&r, "price", "cost");
    assert_eq!(
        (read(&r, "a.h"), read(&r, "b.c")),
        ("int cost(int n);\n".into(), "#include \"a.h\"\nint main(void) { return cost(1); }\n".into()),
        "{t}"
    );

    let r = Repo::with(&[(
        "A.cs",
        "namespace A;\ninterface IPay { int Take(int n); }\nclass Card : IPay {\n  public Card() {}\n  public int Take(int n) => n;\n}\nclass Use { int Run(IPay p) => p.Take(1) + new Card().Take(2); }\n",
    )]);
    go(&r, "Card.Take", "Charge");
    go(&r, "Card", "Visa");
    let t = read(&r, "A.cs");
    assert!(!t.contains("Take") && t.contains("public Visa() {}") && t.contains("new Visa().Charge(2)"), "{t}");
}
