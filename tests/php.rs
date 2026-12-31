//! PHP: what `check` says after an edit of a small project.

use codescope::{answer, change, project};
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
        let dir = std::env::temp_dir().join(format!("codescope-check-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir.canonicalize().unwrap());
        files.iter().for_each(|(p, t)| r.write(p, t));
        r.git(&["init", "-q", "-b", "main"]);
        // Git for Windows rewrites files it checks out.
        r.git(&["config", "core.autocrlf", "false"]);
        r.commit();
        r
    }

    fn git(&self, args: &[&str]) {
        let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        let ok = Command::new("git").arg("-C").arg(&self.0).args(set).args(args).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "x"]);
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let t = self.read(path);
        assert!(t.contains(from), "{path} has no {from:?}");
        self.write(path, &t.replace(from, to));
    }

    fn undo(&self) {
        self.git(&["checkout", "-q", "--", "."]);
        self.git(&["clean", "-fdq"]);
    }

    fn check(&self) -> String {
        answer::check(&change::check(&self.0, None, None).unwrap(), false)
    }
}

/// The lines of one section of an answer.
fn section(text: &str, title: &str) -> String {
    let mut out = String::new();
    let mut on = false;
    for l in text.lines() {
        if !l.starts_with(' ') {
            on = l.starts_with(title);
        }
        if on {
            out += l;
            out.push('\n');
        }
    }
    out
}

fn quiet(text: &str) {
    for bad in ["BROKEN", "UNDECLARED", "NO SUCH", "DO NOT FIT", "MISSING A MEMBER"] {
        assert!(!text.contains(bad), "should not report {bad}:\n{text}");
    }
}

const COMPOSER: &str = r#"{"name": "acme/shop", "require": {"php": ">=8.1"},
 "autoload": {"psr-4": {"Acme\\": "src/"}, "files": ["src/helpers.php"]},
 "autoload-dev": {"psr-4": {"Acme\\Tests\\": "tests/"}}}"#;

const CART: &str = r#"<?php
declare(strict_types=1);

namespace Acme;

use Acme\Model\Item;
use Acme\Model\{Money, Priced};
use function Acme\format_money as fmt;
use const Acme\LIMIT;

final class Cart implements \Countable
{
    /** @var Item[] */
    private array $items = [];

    public function __construct(private readonly Store $store, protected ?Money $limit = null)
    {
    }

    public function add(Item $item, int $times = 1): static
    {
        if (count($this->items) >= LIMIT) {
            throw new CartFull('full');
        }
        for ($i = 0; $i < $times; $i++) {
            $this->items[] = $item;
        }
        return $this;
    }

    public function total(): Money
    {
        $sum = Money::zero();
        foreach ($this->items as $item) {
            $sum = $sum->plus($item->price());
        }
        return $sum;
    }

    public function save(): void
    {
        $this->store->write('cart', array_map(fn (Item $i) => $i->name, $this->items));
        $this->store?->flush();
    }

    public function count(): int
    {
        return count($this->items);
    }

    public function show(): string
    {
        return fmt($this->total());
    }
}
"#;

const MONEY: &str = r#"<?php
namespace Acme\Model;

final class Money
{
    public const CURRENCY = 'EUR';
    public static int $made = 0;

    public function __construct(public readonly int $cents)
    {
        self::$made++;
    }

    public static function zero(): self
    {
        return new self(0);
    }

    public function plus(Money $other): self
    {
        return new self($this->cents + $other->cents);
    }
}
"#;

const ITEM: &str = r#"<?php
namespace Acme\Model;

interface Priced
{
    public function price(): Money;
}

trait Named
{
    public string $name = '';

    public function rename(string $to): void
    {
        $this->name = $to;
        $this->changed();
    }
}

enum Size: string
{
    case Small = 's';
    case Large = 'l';

    public static function usual(): self
    {
        return self::Small;
    }

    public function label(): string
    {
        return match ($this) {
            self::Small => 'small',
            self::Large => 'large',
        };
    }
}

class Item implements Priced
{
    use Named { rename as protected renameTo; }

    public function __construct(string $name, private Money $price, public Size $size = Size::Small)
    {
        $this->name = $name;
    }

    public function price(): Money
    {
        return $this->price;
    }

    protected function changed(): void
    {
    }
}

final class Gift extends Item
{
    public function price(): Money
    {
        return Money::zero();
    }

    public function plain(): Money
    {
        return parent::price();
    }
}
"#;

const STORE: &str = r#"<?php
namespace Acme;

abstract class Store
{
    abstract public function write(string $key, mixed $value): bool;

    public function flush(): void
    {
    }
}

class CartFull extends \RuntimeException
{
}
"#;

const FILES: &str = r#"<?php
namespace Acme;

class FileStore extends Store
{
    public function write(string $key, mixed $value): bool
    {
        return file_put_contents($key, json_encode($value)) !== false;
    }
}
"#;

const HELPERS: &str = r#"<?php
namespace Acme;

const LIMIT = 10;

function format_money(Model\Money $m, int $digits = 2): string
{
    return number_format($m->cents / 100, $digits) . ' ' . Model\Money::CURRENCY;
}

function total_of(Cart ...$carts): Model\Money
{
    $sum = Model\Money::zero();
    foreach ($carts as $cart) {
        $sum = $sum->plus($cart->total());
    }
    return $sum;
}
"#;

const TEST: &str = r#"<?php
namespace Acme\Tests;

use Acme\Cart;
use Acme\FileStore;
use Acme\Model\Item;
use Acme\Model\Money;
use PHPUnit\Framework\TestCase;

final class CartTest extends TestCase
{
    public function testTotal(): void
    {
        $cart = new Cart(new FileStore());
        $cart->add(new Item('a', new Money(100)))->add(new Item('b', new Money(50)), times: 2);
        $this->assertSame(200, $cart->total()->cents);
    }

    public function testShow(): void
    {
        $cart = new Cart(new FileStore());
        $this->assertSame('0.00 EUR', $cart->show());
    }
}
"#;

fn shop() -> Repo {
    Repo::with(&[
        ("composer.json", COMPOSER),
        ("src/Cart.php", CART),
        ("src/Model/Money.php", MONEY),
        ("src/Model/Item.php", ITEM),
        ("src/Store.php", STORE),
        ("src/FileStore.php", FILES),
        ("src/helpers.php", HELPERS),
        ("tests/CartTest.php", TEST),
    ])
}

/// After the edit, `title` must have a line with all of `words`.
#[track_caller]
fn says(r: &Repo, title: &str, words: &[&str]) {
    let all = r.check();
    let s = section(&all, title);
    assert!(s.lines().any(|l| words.iter().all(|w| l.contains(w))), "no {words:?} under {title}:\n{all}");
}

#[test]
fn code_that_works_is_left_alone() {
    let r = shop();
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    r.edit("src/Cart.php", "$sum = Money::zero();", "$sum = Money::zero();\n        $n = 0;");
    quiet(&r.check());
}

#[test]
fn removed_and_renamed_things() {
    let r = shop();
    for (file, from, to, at) in [
        ("src/Model/Money.php", "function plus", "function add", "src/Cart.php:"),
        ("src/Model/Money.php", "static function zero", "static function none", "src/helpers.php:"),
        ("src/Model/Money.php", "const CURRENCY", "const UNIT", "src/helpers.php:"),
        ("src/Model/Money.php", "readonly int $cents", "readonly int $amount", "tests/CartTest.php:"),
        ("src/Model/Item.php", "string $name = ''", "string $title = ''", "src/Cart.php:"),
        ("src/Store.php", "function flush", "function sync", "src/Cart.php:"),
        ("src/helpers.php", "function format_money", "function show_money", "src/Cart.php:"),
        ("src/helpers.php", "const LIMIT", "const MOST", "src/Cart.php:"),
        ("src/Store.php", "class CartFull", "class Full", "src/Cart.php:"),
        ("src/Cart.php", "function show(", "function print(", "tests/CartTest.php:"),
        ("src/Model/Money.php", "final class Money", "final class Cash", "src/Cart.php:"),
    ] {
        r.edit(file, from, to);
        says(&r, "BROKEN", &[at]);
        r.undo();
    }
}

#[test]
fn names_ignore_case_where_php_does() {
    let r = shop();
    r.edit("src/Cart.php", "Money::zero()", "MONEY::Zero()");
    quiet(&r.check());
    r.undo();
    r.edit("src/helpers.php", "Money::CURRENCY", "Money::Currency");
    says(&r, "NO SUCH MEMBER", &["src/helpers.php:"]);
}

#[test]
fn calls_that_do_not_fit() {
    let r = shop();
    r.edit("src/Store.php", "write(string $key, mixed $value)", "write(string $key, mixed $value, int $ttl)");
    r.edit("src/FileStore.php", "write(string $key, mixed $value)", "write(string $key, mixed $value, int $ttl)");
    says(&r, "CALLS THAT DO NOT FIT", &["src/Cart.php:", "write"]);
    r.undo();
    r.edit("src/Cart.php", "int $times = 1", "int $count = 1");
    r.edit("src/Cart.php", "$i < $times", "$i < $count");
    says(&r, "CALLS THAT DO NOT FIT", &["tests/CartTest.php:", "times"]);
    r.undo();
    r.edit("src/Model/Money.php", "plus(Money $other)", "plus()");
    says(&r, "CALLS THAT DO NOT FIT", &["src/Cart.php:", "plus"]);
    r.undo();
    r.edit("src/Model/Money.php", "public function plus", "private function plus");
    says(&r, "CALLS THAT DO NOT FIT", &["src/Cart.php:", "private"]);
}

#[test]
fn a_new_abstract_method_has_to_be_written() {
    let r = shop();
    r.edit(
        "src/Store.php",
        "    public function flush",
        "    abstract public function read(string $key): mixed;\n\n    public function flush",
    );
    says(&r, "MISSING A MEMBER", &["src/FileStore.php"]);
    r.undo();
    r.edit(
        "src/Model/Item.php",
        "    public function price(): Money;",
        "    public function price(): Money;\n    public function tax(): Money;",
    );
    says(&r, "MISSING A MEMBER", &["src/Model/Item.php"]);
}

#[test]
fn names_that_are_nowhere() {
    let r = shop();
    r.edit(
        "src/Cart.php",
        "$sum = Money::zero();",
        "$sum = Money::zero();\n        $this->store->sink();\n        $x = new Bucket();\n        strlenn('a');\n        echo $tottal;",
    );
    let all = r.check();
    for w in ["sink", "Bucket", "strlenn", "$tottal"] {
        assert!(all.lines().any(|l| l.contains(w)), "{w} in\n{all}");
    }
    r.undo();
    // What PHP brings is there.
    r.edit("src/Cart.php", "$sum = Money::zero();", "$sum = Money::zero();\n        $d = new \\DateTimeImmutable();\n        $d->modify('+1 day')->format(\\DATE_ATOM);\n        preg_match('/a/', 'a', $found);\n        echo $found[0], PHP_EOL, \\strlen('a');");
    quiet(&r.check());
}

#[test]
fn what_is_not_certain_is_quiet() {
    let r = shop();
    r.edit(
        "src/helpers.php",
        "function total_of",
        r#"function loose($x, object $o, string $class)
{
    $x->anything()->more;
    $o->whatever();
    $m = new $class();
    $m->run();
    if (method_exists($o, 'boot')) {
        $o->boot();
    }
    if (class_exists(\Redis2::class)) {
        new \Redis2();
    }
    if (function_exists('igbinary')) {
        \igbinary('x');
    }
    $old = new Model\Money(1);
    if (!method_exists(Model\Money::class, 'plus')) {
        $old->add($old);
    }
    $magic = new class { public function __call($n, $a) { return 1; } public function __get($n) { return 2; } };
    $magic->foo();
    return $magic->bar;
}

function total_of"#,
    );
    quiet(&r.check());
}

#[test]
fn a_dropped_import() {
    let r = shop();
    r.edit("src/Cart.php", "use Acme\\Model\\Item;\n", "");
    let all = r.check();
    assert!(all.lines().any(|l| l.contains("src/Cart.php") && l.contains("Item")), "{all}");
}

#[test]
fn a_file_that_is_required() {
    let r = Repo::with(&[
        ("index.php", "<?php\nrequire __DIR__ . '/lib/a.php';\nrequire_once dirname(__FILE__) . '/lib/b.php';\nhello('x');\n"),
        ("lib/a.php", "<?php\nfunction hello($who) { return \"hi $who\"; }\n"),
        ("lib/b.php", "<?php\n"),
    ]);
    quiet(&r.check());
    std::fs::remove_file(r.0.join("lib/b.php")).unwrap();
    says(&r, "BROKEN", &["index.php:3"]);
    r.undo();
    r.edit("lib/a.php", "function hello", "function greet");
    says(&r, "BROKEN", &["index.php:4"]);
}

#[test]
fn the_tests_to_run() {
    let r = shop();
    r.edit("src/helpers.php", "/ 100", "/ 100.0");
    let all = r.check();
    assert!(all.contains("vendor/bin/phpunit --filter 'testShow' tests/CartTest.php"), "{all}");
}

#[test]
fn who_uses_it() {
    let r = shop();
    let p = project::load(&r.0, None);
    for (what, at) in [
        ("Acme\\Model\\Money::plus", "src/Cart.php"),
        ("Cart::add", "tests/CartTest.php"),
        ("format_money", "src/Cart.php"),
        ("Money::$made", "src/Model/Money.php"),
        ("Size::Small", "src/Model/Item.php"),
    ] {
        let s = answer::uses_of(&p, what, false);
        assert!(s.contains(at), "{what}:\n{s}");
    }
}

#[test]
fn what_php_itself_expects() {
    let r = shop();
    r.edit("src/Cart.php", "return count($this->items);", "return count();");
    says(&r, "CALLS THAT DO NOT FIT", &["src/Cart.php:", "count"]);
    r.undo();
    r.edit("src/Cart.php", "return count($this->items);", "return strlen('a', 'b');");
    says(&r, "CALLS THAT DO NOT FIT", &["src/Cart.php:", "strlen"]);
    r.undo();
    // `Countable` asks for it.
    r.edit("src/Cart.php", "public function count(): int", "public function size(): int");
    says(&r, "MISSING A MEMBER", &["src/Cart.php:11", "has none"]);
}

#[test]
fn what_an_override_must_keep() {
    let r = shop();
    r.edit("src/FileStore.php", "public function write", "protected function write");
    says(&r, "MISSING A MEMBER", &["src/FileStore.php"]);
    r.undo();
    r.edit("src/FileStore.php", "mixed $value): bool", "mixed $value, int $ttl): bool");
    says(&r, "MISSING A MEMBER", &["src/FileStore.php"]);
    r.undo();
    r.edit("src/FileStore.php", "mixed $value): bool", "mixed $value, int $ttl = 0): bool");
    quiet(&r.check());
}

#[test]
fn a_parameter_whose_uses_stay() {
    let r = shop();
    r.edit("src/helpers.php", ", int $digits = 2)", ")");
    let all = r.check();
    assert!(all.lines().any(|l| l.contains("src/helpers.php") && l.contains("$digits")), "{all}");
    r.undo();
    r.edit("src/helpers.php", "number_format($m->cents / 100, $digits)", "$m->x()->show($digits, [1][$digits] ?? 0)");
    r.commit();
    r.edit("src/helpers.php", ", int $digits = 2)", ")");
    let all = r.check();
    assert!(all.lines().any(|l| l.contains("src/helpers.php") && l.contains("$digits")), "{all}");
    r.undo();
    // It may come from anywhere here.
    r.edit("src/helpers.php", "return $m", "extract($_GET);\n    echo $other;\n    return $m");
    quiet(&r.check());
}

#[test]
fn what_only_a_comment_says() {
    let r = shop();
    r.edit(
        "src/helpers.php",
        "function total_of",
        "/** @param Model\\Money $m */\nfunction loose($m)\n{\n    return $m->centz;\n}\n\nfunction total_of",
    );
    let all = r.check();
    quiet(&all);
    assert!(section(&all, "NEEDS A LOOK").contains("centz"), "{all}");
}

#[test]
fn a_trait_and_those_that_use_it() {
    let r = shop();
    r.edit("src/Model/Item.php", "$this->changed();", "$this->chnged();");
    says(&r, "NO SUCH MEMBER", &["chnged"]);
    r.undo();
    r.edit("src/Model/Item.php", "protected function changed(): void", "protected function moved(): void");
    says(&r, "BROKEN", &["src/Model/Item.php:"]);
}

#[test]
fn a_remark_that_excuses_a_line() {
    let r = shop();
    let at = "$sum = Money::zero();";
    r.edit("src/Cart.php", at, "$sum = Money::zero();\n        // @phpstan-ignore method.notFound\n        $sum->nope();");
    quiet(&r.check());
    r.undo();
    r.edit("src/Cart.php", at, "$sum = Money::zero();\n        // @phpstan-ignore possiblyImpure.method\n        $sum->nope();");
    says(&r, "NO SUCH MEMBER", &["nope"]);
}

#[test]
fn pest() {
    let r = Repo::with(&[
        ("composer.json", r#"{"autoload": {"psr-4": {"Acme\\": "src/"}}, "require-dev": {"pestphp/pest": "^3.0"}}"#),
        (
            "src/Sum.php",
            "<?php\nnamespace Acme;\n\nclass Sum\n{\n    public static function of(int ...$all): int\n    {\n        return array_sum($all);\n    }\n}\n",
        ),
        ("tests/SumTest.php", "<?php\nuse Acme\\Sum;\n\nit('adds up', function () {\n    expect(Sum::of(1, 2))->toBe(3);\n});\n"),
    ]);
    r.edit("src/Sum.php", "array_sum($all)", "array_sum($all) + 0");
    let all = r.check();
    assert!(all.contains("vendor/bin/pest"), "{all}");
    quiet(&all);
}

#[test]
fn a_function_that_is_declared_twice() {
    let r = Repo::with(&[
        ("composer.json", r#"{"autoload": {"files": ["a.php"]}}"#),
        (
            "a.php",
            "<?php\nif (PHP_VERSION_ID > 80000) {\n    function pick($a) { return $a; }\n} else {\n    function pick($a, $b = 1) { return $a; }\n}\n",
        ),
        ("b.php", "<?php\npick(1);\npick(1, 2);\n"),
    ]);
    quiet(&r.check());
    r.edit("b.php", "pick(1);", "pick();");
    says(&r, "CALLS THAT DO NOT FIT", &["b.php:2", "pick"]);
    r.undo();
    r.edit("b.php", "pick(1);", "pick(2, 3);");
    quiet(&r.check());
}

#[test]
fn a_closure_outside_of_the_class() {
    let r = shop();
    r.write("run.php", "<?php\nuse Acme\\Cart;\n\nreturn function (Cart $cart) {\n    return $cart->show();\n};\n");
    r.commit();
    r.edit("src/Cart.php", "public function show", "private function show");
    says(&r, "CALLS THAT DO NOT FIT", &["run.php:5", "private"]);
    r.undo();
    r.write(
        "run.php",
        "<?php\nuse Acme\\Cart;\n\nreturn \\Closure::bind(function (Cart $cart) {\n    return $cart->show();\n}, null, Cart::class);\n",
    );
    r.commit();
    r.edit("src/Cart.php", "public function show", "private function show");
    assert!(!section(&r.check(), "CALLS THAT DO NOT FIT").contains("run.php"), "{}", r.check());
}

#[test]
fn a_function_named_by_a_text() {
    let r = Repo::with(&[
        (
            "plugin.php",
            "<?php\nfunction shop_boot() {}\nclass Shop {\n    function __construct() { add_action('init', [$this, 'start']); }\n    function start() {}\n}\n",
        ),
        ("hooks.php", "<?php\nadd_action('init', 'shop_boot');\n"),
    ]);
    r.edit("plugin.php", "shop_boot", "shop_start");
    says(&r, "CANNOT TELL", &["the text 'shop_boot'", "hooks.php:2"]);
    quiet(&r.check());
    r.undo();
    r.edit("plugin.php", "function start", "function begin");
    says(&r, "CANNOT TELL", &["start", "plugin.php:4"]);
}

#[test]
fn a_package_that_is_not_installed() {
    let r = Repo::with(&[
        ("composer.json", r#"{"require": {"other/tools": "^1.0"}, "autoload": {"psr-4": {"Acme\\": "src/"}}}"#),
        ("src/A.php", "<?php\nnamespace Acme;\n\nfunction one() { return 1; }\n"),
    ]);
    r.edit("src/A.php", "return 1;", "return strlenn('a') + new \\Other\\Tool();");
    let all = r.check();
    quiet(&all);
    assert!(section(&all, "NEEDS A LOOK").contains("`strlenn`, but it may be of a package"), "{all}");
    r.undo();
    r.edit("src/A.php", "return 1;", "return new \\Acme\\Tol();");
    let all = r.check();
    assert!(all.contains("Tol"), "{all}");
}

#[test]
fn a_variable_before_it_is_given() {
    let r = Repo::with(&[(
        "a.php",
        "<?php\nfunction f(array $all) {\n    if ($all) {\n        echo 1;\n    }\n    foreach ([1, 2] as $i) {\n        echo $i > 1 ? $last : 0;\n        $last = fn () => $i > 1 ? $last : 0;\n    }\n    preg_match('/a/', 'a', $m);\n    echo $m[0];\n    $m = 1;\n    $all['x'] = 1;\n    return $all;\n}\n",
    )]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("a.php", "function f(array $all)", "function f()");
    let all = r.check();
    assert!(all.contains("a.php:3") && !all.contains("a.php:13"), "{all}");
}

#[test]
fn a_class_and_its_file() {
    let r = shop();
    r.edit("src/Store.php", "class CartFull", "final class CartFull");
    r.edit("src/Model/Money.php", "final class Money", "final class Cash");
    says(&r, "COMPOSER WILL NOT FIND IT", &["src/Model/Money.php:4"]);
    r.undo();
    r.write("src/Model/Cash.php", &MONEY.replace("final class Money", "final class Cash"));
    std::fs::remove_file(r.0.join("src/Model/Money.php")).unwrap();
    assert!(!r.check().contains("COMPOSER"), "{}", r.check());
}

#[test]
fn what_other_code_taught() {
    let r = Repo::with(&[
        ("composer.json", r#"{"autoload": {"psr-4": {"Acme\\": "src/"}}}"#),
        (
            "vendor/composer/installed.json",
            r#"{"packages": [
            {"name": "sa/vo", "install-path": "../sa/vo", "autoload": {"psr-4": {"Vo\\": "lib"}}},
            {"name": "phpstan/phpstan", "install-path": "../phpstan/phpstan", "autoload": {"files": ["bootstrap.php"]}},
            {"name": "phpstan/more", "install-path": "../phpstan/more", "autoload": {"psr-4": {"PHPStan\\": "src"}}}]}"#,
        ),
        ("vendor/sa/vo/lib/Node.php", "<?php\nnamespace Vo;\nabstract class Node { public function up(): ?Node { return null; } }\n"),
        ("vendor/sa/vo/lib/Day.php", "<?php\nnamespace Vo;\nclass Day extends Node { public function getDate() { return 1; } }\n"),
        ("vendor/phpstan/phpstan/bootstrap.php", "<?php\n"),
        ("vendor/phpstan/more/src/Rule.php", "<?php\nnamespace PHPStan;\ninterface Rule {}\n"),
        (
            "src/A.php",
            r#"<?php
namespace Acme;

use PHPStan\Trinary;
use Vo\Node;

abstract class A
{
    protected const MAP = [];

    public static function f(Node $n, \DateInterval $i, ?Trinary $t, A $a)
    {
        $s = preg_replace('/a/', 'b', 'c', count: $count);
        return $n->getDate() . $i->days . $s . $count;
    }
}

function g(A $a) { return $a::MAP; }
"#,
        ),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("src/A.php", "$i->days", "$i->dayz\n            . $n->getDat()");
    let all = r.check();
    assert!(all.contains("dayz") && all.contains("getDat`"), "{all}");
}

#[test]
fn an_example_with_packages_of_its_own() {
    let r = Repo::with(&[
        ("composer.json", r#"{"autoload": {"psr-4": {"Acme\\": "src/"}}}"#),
        ("examples/composer.json", r#"{"require": {"other/tools": "^1.0"}}"#),
        ("examples/run.php", "<?php\nfunction run() { return 1; }\n"),
        ("src/A.php", "<?php\nnamespace Acme;\n\nfunction one() { return 1; }\n"),
    ]);
    r.edit("src/A.php", "return 1;", "return strlenn('a');");
    r.edit("examples/run.php", "return 1;", "return strlenn('a');");
    let all = r.check();
    assert!(section(&all, "UNDECLARED").contains("src/A.php") && section(&all, "NEEDS A LOOK").contains("examples/run.php"), "{all}");
}

#[test]
fn a_package_in_more_than_one_version() {
    let r = Repo::with(&[
        ("composer.json", r#"{"require": {"amp/amp": "^2 || ^3"}, "autoload": {"psr-4": {"Acme\\": "src/"}}}"#),
        (
            "vendor/composer/installed.json",
            r#"{"packages": [{"name": "amp/amp", "install-path": "../amp/amp", "autoload": {"psr-4": {"Amp\\": "src"}}}]}"#,
        ),
        ("vendor/amp/amp/src/Future.php", "<?php\nnamespace Amp;\nclass Future { public function await() {} }\n"),
        ("src/A.php", "<?php\nnamespace Acme;\n\nfunction one() { return new \\Amp\\Loop(); }\n"),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("src/A.php", "\\Amp\\Loop", "\\Amp\\Futur");
    let all = r.check();
    quiet(&all);
    assert!(section(&all, "NEEDS A LOOK").contains("Futur"), "{all}");
    r.edit("composer.json", "^2 || ^3", "^3");
    r.commit();
    r.edit("src/A.php", "\\Amp\\Futur", "\\Amp\\Futre");
    says(&r, "UNDECLARED", &["Futre"]);
}

#[test]
fn a_list_that_is_filled_later() {
    let r = Repo::with(&[(
        "a.php",
        r#"<?php
class B { function b() {} }
class C { function c() {} }
function fill(array &$r) { $r[] = new C(); }
function f(array $in) {
    $items = [];
    foreach ($in as $x) { $items[] = $x; }
    $last = new B();
    foreach ($items as $i) { $last = $i; }
    $last->c();
    $more = [];
    fill($more);
    $last = new B();
    foreach ($more as $i) { $last = $i; }
    $last->c();
    $own = [];
    array_push($own, new C());
    $last = new B();
    foreach ($own as $i) { $last = $i; }
    $last->c();
}
"#,
    )]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
}

#[test]
fn a_variable_that_others_change_too() {
    let r = Repo::with(&[(
        "a.php",
        r#"<?php
class B { function b() {} }
class C { function c() {} }
class H {
    static $s;
    private $v;
    function go() { self::$s = new B(); $this->other(); self::$s->c(); }
    function own() { $this->v = new B(); $this->other(); $this->v->c(); }
    function other() { self::$s = new C(); $this->v = new C(); }
    static function fill(&$x) { $x = new C(); }
}
function change(&$x) { $x = new C(); }
function keep($x) {}
function by_call() { $x = new B(); change($x); $x->c(); }
function by_method() { $x = new B(); $ok = H::fill($x); $x->c(); }
function by_check() { $x = new B(); if (!H::fill($x)) return; $x->c(); }
function by_other_name() { $x = new B(); $y = &$x; $y = new C(); $x->c(); }
function by_global() { global $x; $x = new B(); set(); $x->c(); }
function set() { global $x; $x = new C(); }
function by_text($k) { $x = new B(); $$k = new C(); $x->c(); }
function by_extract() { $x = new B(); extract(['x' => new C()]); $x->c(); }
function not_changed() { $x = new B(); keep($x); $x->c(); }
"#,
    )]);
    let told = change::audit(&project::load(&r.0, None));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("a.php:22"), "{told:?}");
}

#[test]
fn several_classes_in_a_file_of_a_class_map() {
    let r = Repo::with(&[
        ("composer.json", r#"{"name":"a/b","require":{"c/d":"*"},"autoload":{"psr-4":{"Acme\\":"src/"}}}"#),
        ("vendor/c/d/composer.json", r#"{"name":"c/d","autoload":{"classmap":["src/"],"psr-4":{"Acme\\":"src/"}}}"#),
        ("vendor/c/d/src/exceptions.php", "<?php\nnamespace Acme;\nclass Wrong extends \\Exception {}\nenum Site { case A; }\n"),
        (
            "src/A.php",
            "<?php\nnamespace Acme;\nclass A {\n    private Site $s = Site::A;\n    function a() { throw new Wrong('x'); }\n    function b() { throw new Wrogn('x'); }\n}\n",
        ),
    ]);
    let told = change::audit(&project::load(&r.0, None));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("src/A.php:6"), "{told:?}");
}

#[test]
fn parts_of_a_project_in_packages_of_their_own() {
    let r = Repo::with(&[
        ("composer.json", r#"{"name":"a/b","autoload":{"psr-4":{"Acme\\":"src/"}}}"#),
        (
            "src/All.php",
            "<?php\nnamespace Acme;\nclass All {\n    const L = [Bridge\\A\\F::class, Bridge\\B\\F::class, Bridge\\C\\F::class, Bridge\\D\\F::class];\n    function a() { return new Nothing(); }\n}\n",
        ),
        ("tests/Fixtures/view.html.php", "<?php echo new Message('x'); ?>\n"),
    ]);
    let told = change::audit(&project::load(&r.0, None));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("src/All.php:5"), "{told:?}");
}

#[test]
fn a_key_that_exists_says_nothing_of_a_class() {
    let r = Repo::with(&[(
        "src/Routes.php",
        "<?php\nclass Routes\n{\n    public const NAME = '_name';\n    public const LEAST_VERSION = '7.66';\n\n    public function add(array $more): string\n    {\n        if (array_key_exists(self::NAME, $more)) {\n            return $more[self::NAME];\n        }\n        return version_compare($more[0], self::LEAST_VERSION, '<') ? '' : 'x';\n    }\n}\n",
    )]);
    quiet(&r.check());
    r.edit("src/Routes.php", "return $more[self::NAME];", "return $more[self::NAEM];");
    says(&r, "NO SUCH", &["src/Routes.php:10"]);
    r.undo();
    r.edit("src/Routes.php", "const LEAST_VERSION", "const FIRST_VERSION");
    says(&r, "BROKEN", &["src/Routes.php:12"]);
}

#[test]
fn a_variable_that_a_package_fills() {
    let r = Repo::with(&[("src/Find.php", "<?php\nuse Acme\\Pcre\\Preg;\n\nfunction find(string $s): string\n{\n    return $s;\n}\n")]);
    r.edit(
        "src/Find.php",
        "    return $s;",
        "    if (Preg::isMatch('{a}', $s, $match)) {\n        return $match[0];\n    }\n    return $s;",
    );
    quiet(&r.check());
}
