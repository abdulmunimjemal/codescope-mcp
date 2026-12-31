//! Languages that are read by name only: what is declared, who says the name, and that it is said so.

mod common;
use codescope::facts::{Kind, RefKind, Target, name};
use codescope::{answer, change, explore, plain, project::load, rename};
use common::Repo;

/// `kind name line-end`, with who it belongs to.
fn defs(path: &str, text: &str) -> Vec<String> {
    let f = plain::read(path, text);
    let one = |d: &codescope::facts::Def| {
        let owner = d.owner.map_or(String::new(), |o| format!("{}.", f.defs[o as usize].name));
        format!("{} {owner}{} {}-{}", d.kind.label(), d.name, d.line, d.end_line)
    };
    f.defs.iter().map(one).collect()
}

#[test]
fn what_is_declared() {
    let ruby = "module Shop\n  class Cart < Base::Thing\n    attr_reader :items, :owner\n    def total(tax) = 1\n    def self.make\n      x = <<~SQL\n        def not_here\n      SQL\n    rescue Oops\n      nil\n    end\n    def empty? # def nor_here\n      \"#{total(\"}\")} def x\" =~ /\"/\n    end\n    def <=>(o)\n    end\n  end\nend\n";
    assert_eq!(
        defs("a.rb", ruby),
        [
            "namespace Shop 1-18",
            "class Shop.Cart 2-17",
            "property Cart.items 3-3",
            "property Cart.owner 3-3",
            "method Cart.total 4-4",
            "method Cart.make 5-11",
            "method Cart.empty? 12-14",
            "method Cart.<=> 15-16"
        ]
    );
    let kotlin = "@Serializable\ndata class Cart(\n    val id: Int,\n) : Base(), Sums {\n    override suspend fun <T> List<T>.total(tax: Int): Int {\n        val x = 1\n        return x\n    }\n    val name get() = \"${total(1)}\"\n    companion object {\n        const val MAX = 1\n    }\n}\nfun String.shout() = uppercase()\ntypealias Id = Int\n";
    assert_eq!(
        defs("a.kt", kotlin),
        [
            "class Cart 2-13",
            "property Cart.id 3-3",
            "method Cart.total 5-8",
            "property Cart.name 9-9",
            "property Cart.MAX 11-11",
            "function shout 14-14",
            "type Id 15-15"
        ]
    );
    let swift = "extension Cart: Sums {\n  init(a: Int) { }\n  static func total<T>(\n    of x: T\n  ) -> Int {\n    let y = 1\n    return y\n  }\n  var name: String { \"\\(total(of: 1))\" }\n}\nenum E { \n  case a, b(Int)\n}\n";
    assert_eq!(
        defs("a.swift", swift),
        [
            "class Cart 1-10",
            "method Cart.init 2-2",
            "method Cart.total 3-8",
            "property Cart.name 9-9",
            "enum E 11-13",
            "property E.a 12-12",
            "property E.b 12-12"
        ]
    );
    let dart = "class Cart extends Base {\n  final int id;\n  const Cart(this.id);\n  Cart.empty() : id = 0;\n  Future<int> total(int tax) async {\n    return other(tax);\n  }\n  int get size => 1;\n}\nvoid main() => print('${Cart.empty().size}');\n";
    assert_eq!(
        defs("a.dart", dart),
        [
            "class Cart 1-9",
            "property Cart.id 2-2",
            "method Cart.Cart 3-3",
            "method Cart.empty 4-4",
            "method Cart.total 5-7",
            "property Cart.size 8-8",
            "function main 10-10"
        ]
    );
    let objc = "#import \"a.h\"\n@interface Cart ()\n@property (nonatomic) NSString *name;\n@end\n@implementation Cart {\n  int x;\n}\n- (int)total:(int)tax for:(id)x\n{\n  return [self other];\n}\n- (void)none {}\n@end\nstatic int helper(int a) {\n  return a;\n}\n";
    assert_eq!(
        defs("a.m", objc),
        [
            "class Cart 2-4",
            "property Cart.name 3-3",
            "class Cart 5-13",
            "method Cart.total 8-11",
            "method Cart.none 12-12",
            "function helper 14-16"
        ]
    );
    for (path, text, is) in [
        (
            "a.lua",
            "local M = {}\nfunction M.total(a)\n  return a\nend\nM.other = function() end\n",
            ["function total 2-4", "function other 5-5"],
        ),
        (
            "a.ex",
            "defmodule Shop.Cart do\n  def total([]), do: 0\n  def total([a | b]), do: a\nend\n",
            ["namespace Cart 1-4", "function Cart.total 2-3"],
        ),
        (
            "a.zig",
            "pub const Cart = struct {\n    pub fn total(self: Cart) u32 {\n        return 1;\n    }\n};\n",
            ["class Cart 1-5", "method Cart.total 2-4"],
        ),
        (
            "a.sh",
            "total() {\n  echo \"$(other \"a\")\"\n}\nfunction other-one {\n  :\n}\n",
            ["function total 1-3", "function other-one 4-6"],
        ),
        (
            "a.scala",
            "private[shop] class Cart(a: Int) extends Base:\n  def total(tax: Int): Int =\n    tax\nobject Cart\n",
            ["class Cart 1-3", "method Cart.total 2-3"],
        ),
        (
            "a.sol",
            "contract Cart is Base {\n  function total(uint a) public view returns (uint) {\n    return a;\n  }\n}\n",
            ["class Cart 1-5", "method Cart.total 2-4"],
        ),
        (
            "a.sql",
            "create table if not exists shop.cart (\n  id int\n);\nCREATE OR REPLACE FUNCTION total(a int) returns int as $$\n$$ language sql;\n",
            ["class cart 1-3", "function total 4-5"],
        ),
        ("a.tf", "resource \"aws_vpc\" \"main\" {\n  a = 1\n}\nvariable \"name\" {}\n", ["class main 1-3", "property name 4-4"]),
    ] {
        let got = defs(path, text);
        assert_eq!(got.iter().take(2).collect::<Vec<_>>(), is.iter().collect::<Vec<_>>(), "{path}");
    }
}

#[test]
fn a_text_that_does_not_end_costs_one_line() {
    let f = plain::read("a.rb", "def a\n  x = \"no end\n  y\nend\ndef b\nend\n");
    assert_eq!(f.defs.iter().map(|d| &*d.name).collect::<Vec<_>>(), ["a", "b"]);
    // Whatever the text is, it is read without a fall.
    for e in [
        "rb", "kt", "swift", "m", "dart", "lua", "ex", "erl", "zig", "sh", "r", "jl", "hs", "ml", "pl", "sol", "sql", "tf", "proto", "gql",
        "pyx", "scala", "groovy",
    ] {
        for t in [
            "",
            "\"",
            "'",
            "def",
            "class",
            "\"#{",
            "\"${",
            "\"\\(",
            "<<A",
            "(((",
            "é = 'é",
            "/*",
            "def é(",
            "class é {\n é",
            "fun <",
            "`a",
            "resource \"",
            "- (",
            "@",
            "@interface",
            "#import\n- (é",
            "case a,",
            "type (",
            "let",
            "create table é",
        ] {
            plain::read(&format!("a.{e}"), t);
            plain::read(&format!("a.{e}"), &format!("{t}\n{t}"));
        }
    }
}

const CART: &str = "module Shop\n  class Cart\n    def total(tax)\n      tax\n    end\n  end\nend\n";
const PAY: &str = "class Checkout\n  def pay\n    charge(\"#{@cart.total(1)} USD\")\n  end\n  def charge(text)\n    puts text\n  end\nend\nclass Big < Shop::Cart\nend\n";

#[test]
fn uses_and_edits() {
    let r = Repo::with(&[
        ("app/cart.rb", CART),
        ("app/pay.rb", PAY),
        ("spec/cart_spec.rb", "describe Shop::Cart do\n  it { Shop::Cart.new.total(2) }\nend\n"),
        // The same word of another language is another thing.
        ("web/a.ts", "export class Row { total() { return 1 } }\nexport const f = (x: any) => x.total()\n"),
    ]);
    let p = load(&r.0, None);
    let t = answer::uses_of(&p, "Cart.total", false);
    assert!(t.contains("Ruby is read by name): 2 uses in 2 files") && !t.contains("web/a.ts"), "{t}");
    let t = answer::uses_of(&p, "Row.total", false);
    assert!(!t.contains("app/pay.rb\n") && t.contains("searched as plain text"), "{t}");
    let t = explore::family(&p, "Cart", false);
    assert!(t.contains("app/pay.rb:9 Big"), "{t}");
    let t = explore::path(&p, "pay charge");
    assert!(t.contains("in 1 step"), "{t}");
    let t = answer::tests_of(&p, "Cart.total", false);
    assert!(t.contains("spec/cart_spec.rb") && t.contains("bundle exec rspec spec/cart_spec.rb"), "{t}");
    assert!(answer::find(&p, "charge text", false).contains("Checkout.charge"));

    r.write("app/cart.rb", &CART.replace("total", "sum_all"));
    let c = change::check(&r.0, None, None).unwrap();
    let t = answer::check(&c, false);
    assert!(t.contains("NEEDS A LOOK, may be broken: 2 places") && t.contains("found by name only"), "{t}");
    assert!(answer::problem_keys(&c).is_empty(), "by name nothing is certain");
    r.write("app/cart.rb", CART);
    let t = rename::rename(&r.0, "Cart.total", "sum_all", true, false, None).unwrap();
    assert!(t.contains("3 edits in 3 files") && t.contains("Ruby is read by name"), "{t}");
    let c = change::check(&r.0, None, None).unwrap();
    assert!(!answer::check(&c, false).contains("NEEDS A LOOK"));
}

#[test]
fn what_is_above() {
    let above = |path: &str, text: &str| -> Vec<&'static str> {
        let f = plain::read(path, text);
        let all = ["Base", "One", "Two", "Not"];
        let is = |r: &&codescope::facts::Ref| r.kind == RefKind::Extends;
        let of = |r: &codescope::facts::Ref| all.into_iter().find(|n| matches!(r.target, Target::Nom(_, x) if x == name(n)));
        assert!(f.defs.iter().any(|d| matches!(d.kind, Kind::Class | Kind::Interface)));
        f.refs.iter().filter(is).filter_map(of).collect()
    };
    assert_eq!(above("a.kt", "class A<T : Not>(val x: Not) : Base<Not>(Not()), One {\n  val y: Two\n}\n"), ["Base", "One"]);
    assert_eq!(above("a.rb", "class A < Not::Base\nend\n"), ["Base"]);
    assert_eq!(above("a.scala", "class A(x: Not) extends Base[Not](1) with One {\n}\n"), ["Base", "One"]);
    assert_eq!(above("a.sol", "contract A is Base, One {\n}\n"), ["Base", "One"]);
    assert_eq!(above("a.swift", "struct A<T: Not>: Base, One where T: Not {\n}\n"), ["Base", "One"]);
}
