# codescope

**Your coding agent just changed a function. What did it break?**

codescope answers that in a fraction of a second, before anything is run. It
follows the code the way the language does (imports, scopes, types), compares your
working tree with git, and says exactly which lines are wrong now, what else is
affected, and which tests to run.

For TypeScript, JavaScript, Python and Go, including the scripts in Vue, Svelte
and Astro files. It works through MCP, as a hook, or from the command line. No
index to build, no server to keep warm, no network, no telemetry.

```console
$ codescope check
Compared with the last commit: 1 source file changed.

BROKEN: 4 places
  Line.count (src/cart.ts:1): renamed to `quantity`, src/cart.ts:1
    src/receipt.ts:4: cart.lines.map((l) => `${l.count} x ${l.sku}: ${l.price}`).join('\n') + `\n${cart.total()}`
    test/checkout.test.ts:5: cart.add({ sku: 'tea', price: 5, count: 2 })
  Cart.total (src/cart.ts:6): removed, probably renamed to `sum`, src/cart.ts:6
    src/checkout.ts:4: const total = cart.total()
    src/receipt.ts:4: cart.lines.map((l) => `${l.count} x ${l.sku}: ${l.price}`).join('\n') + `\n${cart.total()}`

CALLS THAT DO NOT FIT: 1 place
  discount takes 3 (src/cart.ts:9)
    src/checkout.ts:5: return member ? discount(total, 10) : total  passes 2

TESTS TO RUN: 2 files, likeliest first
  test/checkout.test.ts  (through checkout, 1 step)
  test/receipt.test.ts  (through receipt, 1 step)
```

(Shortened: it also lists the missing member and what changed.)

## Set it up

```bash
npm install -g codescope-mcp
cd your-project
codescope install claude      # or codex, cursor, vscode
```

For Claude Code this adds the MCP server and a hook. The hook runs after each edit
and says nothing at all unless the edit left something broken. For the others it
adds the MCP server. `codescope uninstall claude` takes it out again and leaves your other settings alone.

`npx -y codescope-mcp install claude` works too; the hook then starts more slowly.

## What it answers

| | |
|---|---|
| `check` | What did my edits break? Renamed or removed things still in use, imports that lead nowhere, members that do not exist, calls that do not fit, missing required members, names declared twice. Then what the edits affect and which tests to run. |
| `uses NAME` | Everything that uses a function, method, type, field or constant, each with its line of code. |
| `show NAME` | The source of a definition, what it uses and who uses it. Or the outline of a file. |
| `tests NAME` | The test files that run a definition, likeliest first. |

A name can be `name`, `Owner.name`, `file:name` or `file:line`. The agent gets one
MCP tool with these four actions, which only reads.

## Is it right?

Tools like this are easy to claim things about, so every answer was compared with
the language's own judge: the TypeScript compiler, pyright, and Go's type checker.

**Finding who calls what.** 14 projects that were picked after the engine was
written, and scored with a build that was frozen before it saw them: redux, msw,
vite, unstorage, solid, trpc, aiohttp, networkx, textual, attrs, gorm, restic,
colly and prometheus.

| | calls found | functions with every caller found | other uses and types found |
|---|---:|---:|---:|
| TypeScript, 126,705 calls | **98.6%** | **99.4%** | **97.4%** |
| Python, 4,138 calls | **99.3%** | **98.8%** | **98.4%** |
| Go, 74,727 calls | **100.0%** | **99.9%** | **100.0%** |
| [codegraph](https://github.com/colbymchenry/codegraph) 1.6.7, TypeScript | 77.8% | 80.7% | 21.4% |
| codegraph 1.6.7, Python | 85.4% | 86.2% | 11.6% |
| codegraph 1.6.7, Go | 93.8% | 86.0% | 22.2% |

For both tools, a call is found when the right function is among the answers. One of
the 14, msw, crashed the frozen build. The figures use a build with that
crash fixed. codegraph reads far more languages than codescope and is the better
choice for those.

**Finding what an edit broke.** 660 random edits to 11 other projects the engine was
not tuned on: renames, dropped imports, deleted members, new parameters, invented
names. 541 of them broke something.

| | edits that broke something | noticed |
|---|---:|---:|
| Go: mux, logrus, bubbletea | 169 | **99.4%** |
| Python: httpie, poetry, mkdocs, tornado | 178 | **92.1%** |
| TypeScript: ky, jotai, h3, swr | 194 | **90.2%** |

Of the 6,379 lines it reported, the compiler or pyright objected to 97.4%. Of 98 edits
that broke nothing by their account, it spoke up on 5. Read by hand, four of those
are real mistakes in code that pyright passes over, and one is a name that happens to
exist twice.

**Staying quiet.** Over 2,227 commits that had been merged in 20 projects it spoke up
on 14, and 11 of those had a real problem.

**Speed.** Nothing is kept between runs: each answer reads the whole project. On a
laptop with an Apple M-series chip, running on battery:

| | files | read everything | check an edit |
|---|---:|---:|---:|
| Django | 2,988 | 0.2 s | 0.4 s |
| Kubernetes | 13,995 | 1.1 s | 1.8 s |
| VS Code | 16,324 | 2.0 s | 3.6 s |

For comparison, codegraph 1.6.7 took 11, 62 and 183 seconds to build its index of the
same three. After that it answers from the index.

Checking an edit in VS Code takes about 3.3 GB of memory while it runs.

The harnesses are in [`bench/`](./bench). Each takes any project you have.

## What it does not do

- It reads three languages. When you change a file it cannot read, it says so.
- It is not a type checker. It reports names, members, imports, calls and required
  members that no longer fit, and leaves the rest to `tsc`, pyright or `go build`.
- Where types cannot be followed (`any`, `eval`, `getattr`, untyped libraries) it
  says "possible" or stays silent. It does not guess and call it a fact.
- `probably renamed to` is a guess from similar code, and is worded as one.
- Go code is read for all build tags and systems, so an answer may point at a file
  your own build leaves out.

## What it knows of Java's library

Class files, not a list somebody wrote: the JDK the project is built with (`JAVA_HOME`,
`java` on the `PATH`, or the usual places) and the jars that `pom.xml`, the Gradle files
or `gradle.lockfile` name, as far as Maven or Gradle have downloaded them already. Only
the classes your code can get to are read. Nothing is run and nothing is fetched.

A type that is not found stays unknown; it is never said not to exist. When the version of
a jar cannot be told for sure, nothing is said to be missing from it. Gradle files are read
as text, so a dependency that a script works out is not seen. `gradle.properties` and
`settings.xml` are not opened, as people keep passwords there.

Two settings go before all that:

- `CODESCOPE_JDK`: the folder of the JDK. Empty: use none, only a short list of common classes.
- `CODESCOPE_JARS`: folders of jars to use instead of the ones the build files name.

## What it knows of PHP

Classes are found as `composer.json` says (PSR-4, PSR-0, classmap, files), read as text: no
autoloader, script or plugin is run. Of the packages in `vendor` only what other code can see
is read, and only of the classes your code leads to. PHP's own functions and classes come from
a list made of the stubs in php-src.

- What a comment says (`@var`, `@param`, `@return`, `@property`, `@method`, `@template`) is
  used, and trusted less than a declared type: a member that is missing there is told under
  "cannot tell", unless it was there before your edit.
- `__call`, `__get`, `$object->$name`, facades and containers hide what is meant. It is silent there,
  and lists texts such as `[$this, 'save']` as possible uses.
- An argument too many is told where the call was right before: PHP itself passes over it.
- When packages are not installed, or more than one version of one will do (`^2 || ^3`), a class
  that may be theirs is not said to be missing.
- A class whose file or namespace no longer fits what Composer looks for is told.
- A function whose name stands in a text, such as a WordPress hook, is listed as a possible use.
  Services, routes and events that a framework finds by other names are not followed.

## What it knows of Rust

`Cargo.toml` (read as text) says which crates there are, what each may use and which
features are on when the whole workspace is built. The declarations of `core`, `alloc` and
`std` are built in, taken from Rust 1.101. Crates from outside are read from cargo's own
download folder (`CARGO_HOME`, or `~/.cargo`) in the version that `Cargo.lock` names.
Nothing is run and nothing is fetched: no build script, no macro, no compiler.

What it cannot see it stays quiet about:

- What stands inside a macro call is read for the macros of the standard library and for
  simple ones of your own (`($a:expr, $b:expr)`). In all others a name is at most "possible".
- What a derive, an attribute, a build script or a macro makes. A name that only such a
  thing could give is reported when it was clear before your edit, and not otherwise.
- Code under a `#[cfg]` that is off, or not known to be on, for this machine and these features.
- Types that do not fit, borrows, lifetimes and whether every variant is matched: that is
  for `cargo check`.

## Coming from 0.5

This is a new program under the same name. Settings that start `codescope mcp .`
keep working. What is different:

- It reads three languages properly instead of 21 by name.
- One MCP tool, `codescope`, instead of eleven.
- There is no `.codescope/` folder any more; you can delete it.
- There is no JavaScript API. `codescope check --json` gives programs the same answers.

If you need the old one: `npm install -g codescope-mcp@0.5`.

## Build it

```bash
cargo build --release     # in engine/
cargo test
```

MIT. The types and names of the standard libraries come from TypeScript and
typeshed (Apache 2.0), those of PHP from php-src (PHP licence) and phpstorm-stubs
(Apache 2.0), those of Rust from Rust (MIT), see [`licenses/`](./licenses).
