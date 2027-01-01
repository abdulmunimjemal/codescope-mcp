# Contributing to codescope

The most useful thing you can send is **a line codescope got wrong**: something it called broken that
is not, or something broken that it missed. A few lines of code that show it are enough.

## Setting up

You need a stable Rust toolchain. Some tests also use Go, a JDK or .NET if they are installed, and are
skipped if they are not. Nothing else is needed: no clang, no PHP.

```bash
git clone https://github.com/abdulmunimjemal/codescope-mcp.git
cd codescope-mcp
cargo build --profile fast      # a quick build. `--release` is smaller and a little faster
cargo test --profile fast
cargo fmt
```

Try it on any project:

```bash
target/fast/codescope check --root ../some-project
target/fast/codescope debug ../some-project --explain src/file.ts:12   # why it thinks what it thinks
target/fast/codescope debug ../some-project --audit                    # everything it would object to
```

`--audit` on a project that compiles should print nothing. Anything it prints is a bug in codescope, or
now and then in the project.

## Where things are

| Path | What it is |
|---|---|
| `src/extract.rs`, `markup.rs` | TypeScript, JavaScript, Vue, Svelte, Astro -> facts |
| `src/python.rs`, `src/goparse.rs`, `src/golang.rs` | Python and Go -> facts |
| `src/nom.rs`, `src/nom/` | Java and C#: languages where every type is declared |
| `src/c.rs`, `src/c/` | C and C++: includes, macros, `#if`, templates |
| `src/rust.rs`, `src/rust/` | Rust: crates, traits, inferred types |
| `src/php.rs`, `src/php/` | PHP: classes as Composer finds them, types from comments |
| `src/plain.rs` | 23 more languages, by name only |
| `src/facts.rs` | What is kept of a file: definitions, references, scopes, types |
| `src/link.rs` | Which definition does each reference mean? |
| `src/outside.rs`, `src/nom/depends.rs` | Installed packages and standard libraries |
| `src/change.rs` | The project as it was against the project as it is |
| `src/routes.rs` | Web addresses: who answers, who asks |
| `src/explore.rs`, `survey.rs`, `history.rs`, `rename.rs` | The questions before an edit |
| `src/answer.rs` | What is printed |
| `src/hook.rs`, `serve.rs`, `install.rs` | Agents |
| `bench/` | What measures it, see [BENCHMARKS.md](./BENCHMARKS.md) |

## Rules worth knowing

- **Proven or silent.** A claim that is wrong costs more than one that is missing. If a value cannot be
  followed for certain, it is `Unknown`, and nothing is said about it.
- **No special cases for a project or a library.** If a fix only helps one, it is the wrong fix.
- **Measure a change to `link.rs`** with the breakage test for that language before and after.
- A new language needs a judge: a compiler or type checker to compare with. Without one, nobody can say
  whether it is right.

## Pull requests

One thing for each. Add a test to `tests/` that fails without the change. Commit messages start with
`feat:`, `fix:`, `docs:`, `perf:`, `test:`, `bench:` or `chore:`.

By taking part you agree to the [Code of Conduct](./CODE_OF_CONDUCT.md).
