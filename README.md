<h1 align="center">codescope</h1>

<p align="center"><b>Your coding agent just changed a function. What did it break?</b></p>

<p align="center">
  <a href="https://www.npmjs.com/package/codescope-mcp"><img src="https://img.shields.io/npm/v/codescope-mcp?color=2f6f4f&label=npm" alt="npm version"></a>
  <a href="https://github.com/abdulmunimjemal/codescope-mcp/actions/workflows/ci.yml"><img src="https://github.com/abdulmunimjemal/codescope-mcp/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/licence-MIT-2f6f4f" alt="MIT licence"></a>
  <a href="https://oss.munim.io/codescope/"><img src="https://img.shields.io/badge/docs-oss.munim.io-2f6f4f" alt="Documentation"></a>
</p>

<p align="center"><img src="https://raw.githubusercontent.com/abdulmunimjemal/codescope-mcp/main/docs/check.gif" width="860" alt="A method is renamed. codescope check names the three lines that still use the old name, and the test to run."></p>

codescope reads the code and answers before anything is run, in about 0.5 seconds on a project
the size of Django. It follows the code the way the language does (imports, scopes, types), compares
your files with the last commit, and names the lines it is sure are broken, the ones that need a look,
what else is affected and which tests to run.

Before the edit it answers what an agent would otherwise read twenty files for: who uses this, how does this
work, which function runs for this web address, what changes along with it.

TypeScript, JavaScript, Python, Go, Java, C#, Rust, C, C++ and PHP by meaning, and
[23 more languages](https://oss.munim.io/codescope/languages/) by name. As a hook, over MCP, on the command
line or in CI. No index to build, no server to keep warm, no network calls, no telemetry.

## Set it up

```bash
npm install -g codescope-mcp
codescope install claude      # in your project. Or: codex, cursor, vscode
```

With Claude Code that is all. A hook runs after edits and shell commands, on each prompt and before the
agent stops. When something broke, it hands the agent the lines to fix. When nothing did, it says nothing
and adds nothing to the conversation. It keeps one small file per session in your temp folder.
The other agents get the MCP tool. `codescope uninstall claude` takes it out again.

## What it says

```console
$ codescope check
Compared with the last commit: 1 source file changed.

BROKEN: 3 places
  Cart.total (src/cart.ts:10): renamed to `grandTotal`, src/cart.ts:10
    src/checkout.ts:4: const due = cart.total()
    src/receipt.ts:5: return [...rows, `Total: ${cart.total()}`].join('\n')
    src/refund.ts:3: export const refund = (cart: Cart) => -cart.total()

TESTS TO RUN: 1 file, likeliest first
  test/checkout.test.ts  (through Cart, 1 step): 1 test
  npx vitest run test/checkout.test.ts
```

**BROKEN** means it followed the code and is certain. **NEEDS A LOOK** means a name went away and is still
used on something whose type it cannot tell. Those are for you or the agent to decide.

## What you can ask it

| After an edit | |
|---|---|
| `check` | What did my edits break, what do they affect, and which tests should run? |
| `tests NAME` | Which tests run this, and the command to run them. |

| Before one | |
|---|---|
| `uses NAME` | Who depends on this? Every line, by meaning and not by text. |
| `callers NAME`, `calls NAME` | Who calls it, and who calls those. Or the other way round. |
| `family NAME` | What is above and below a type, or the same method on them. |
| `history NAME` | Who changed it and why, and which files change along with it. |
| `rename NAME NEW` | The new name everywhere it is meant. It checks the whole project with it before `--write` writes anything. |

| To find your way | |
|---|---|
| `find WORDS` | Where is that, when you do not know its name? |
| `explore WORDS` | How does that work? The likeliest code, and how it hangs together. |
| `show NAME` | Its source, what it uses and who uses it. Or the outline of a file. |
| `path A B` | How does the one lead to the other? |
| `routes [ADDRESS]` | Which function answers this web address, and what asks for it, also from another language. |
| `map`, `unused` | What is in here, what most of it stands on, import cycles. What nothing uses. |

An agent gets all of them as one MCP tool, which only reads. Its description takes about 700 tokens. In CI,
`npx -y codescope-mcp check --base origin/main --exit-code` fails a pull request on what it breaks.
GitHub's checkout fetches a single commit, so give `actions/checkout` `fetch-depth: 0`.

`check` covers web addresses too. Rename a route in Python and it names the `fetch` in TypeScript that still asks for the old one.

## Does it catch what agents get wrong?

Coding agents publish the patches they wrote for SWE-bench and Multi-SWE-bench, and whether
each one passed its tests. We gave codescope 17,877 of them, by 62 agents, for real issues
in 26 projects. It saw the code only. It did not run anything or see the results.

| Patches in | How many | Of all, failed | codescope objected to | Of those, failed |
|---|--:|--:|--:|--:|
| Python | 13,472 | 22% | 83 | **80%** (66) |
| Go | 3,000 | 92% | 901 | **100%** (901) |
| Java | 1,114 | 71% | 141 | **100%** (141) |
| TypeScript | 291 | 91% | 41 | **100%** (41) |
| All | 17,877 | 38% | 1,166 | **99%** (1,149) |

Most of the Go patches fail anyway, so the Python row is the one to judge it by: there, 22% of the patches fail, and
80% of those that codescope objected to.

What it says nothing about can still be wrong. Most failing patches fit together perfectly well
and do the wrong thing, which only a test can tell.

Does an agent finish more with codescope installed? We have not shown that. In a first small trial, Claude Sonnet got all 19 tasks right
with it and all 19 without it, so those tasks were too easy to tell. [The trial](./BENCHMARKS.md#12-do-agents-finish-their-work-better-with-it).

It also found trouble in patches that had **passed**. One removed three methods of
matplotlib that are still called, so dropping a dragged annotation would crash. The tests did not
notice. codescope named the lines.

## Is it right?

Every answer was compared with the language's own judge, a compiler or type checker, on projects the
engine had not seen before.

| Edits that break something | Noticed | Reported lines that are right | Harmless edits it objected to |
|---|--:|--:|--:|
| TypeScript | **87%** of 374 | 99.3% of 1,396 | 0 of 67 |
| JavaScript | **87%** of 133 | 91.3% of 550 | 12 of 91 |
| Python | **92%** of 167 | 89.2% of 1,043 | 1 of 73 |
| Go | **99%** of 219 | 99.7% of 2,150 | 0 of 20 |
| Java | **95%** of 197 | 99.5% of 1,754 | 0 of 25 |
| C# | **95%** of 100 | 99.6% of 253 | 0 of 79 |
| Rust | **90%** of 72 | 100.0% of 221 | 0 of 5 |
| C | **87%** of 137 | 99.9% of 896 | 0 of 63 |
| C++ | **78%** of 462 | 99.8% of 1,187 | 0 of 264 |
| PHP | **94%** of 167 | 93.9% of 820 | 0 of 72 |

The edits are random: a name changed in one place, an import dropped, a parameter added. Each row is the first look at projects
that build had never seen. When codescope misses one, the usual reason is that something was hidden from it, such as a header that is not on
the machine, and then it does not guess. In JavaScript, Python and PHP the judge does not report everything. The 48 JavaScript lines
it did not confirm were read by hand, and all are real mistakes. [How the others were checked](./BENCHMARKS.md#2-edits-that-break-something-unseen).

Finding who calls what, over 205,570 calls in 14 other projects:

|  | Calls | codegraph finds | codescope finds |
|---|--:|--:|--:|
| TypeScript and JavaScript | 126,705 | 77.8% | **98.6%** |
| Python | 4,138 | 85.4% | **99.3%** |
| Go | 74,727 | 93.8% | **100.0%** |

**Which tests to run.** For 493 real bug fixes in twelve Python projects, the test file that the maintainers' own test went into came
first in the list for 70%, and was among the eight or fewer it showed for 90%.

**Renaming.** 132 functions, types and methods, picked at random in Go, TypeScript, Java, C, Rust and C# projects, were renamed with
`--write`. The compiler accepted 131. The other needed a type that could not be followed, and codescope now lists such places.

**Web addresses.** 65 open-source projects publish the list of their own addresses, 17,371 in all. We compared it with
what each tool reads from the code:

|  | Whole address | At least the end of it |
|---|--:|--:|
| codegraph 1.6.7 | 25% | 57% |
| codescope, before it had seen these projects | **49%** | |
| codescope now, after learning from them | **84%** | |

Expect the first number to vary by framework: in 25 of the 65 projects it had 95% or more at first sight, in 21 less than 10%.

**On the competitors' own tests.** codegraph ships 12 questions about Elasticsearch: it answers 9, codescope 10, or 12
when it may list 40 names (codegraph lists up to 80). code-review-graph ships a search test: it scores 0.907,
codescope 0.928. Two more of its tests were too small to tell the tools apart, so we ran them on more projects. Finding a place and then
everything that calls it, 540 questions: it scores 0.703, codescope 0.823. Guessing which files change together, 270 commits: 0.127 and 0.272.
On 1,791 questions made
from the docstrings of eight projects that were new to all of them, the right function came first for 34% with codescope, 25% with
code-review-graph and its language model, 18% with codegraph. In the first ten: 70%, 66% and 42%. [All of it](./BENCHMARKS.md).

**Staying quiet.** Over 2,227 commits that had been merged into 20 projects it spoke up on 14, and 11
of those had a real problem.

## Is it fast?

Nothing is kept between runs. Each answer reads the whole project:

|  | Files | What did I break? | Who uses this? |
|---|--:|--:|--:|
| Django | 2,988 | 0.5 s | 0.2 s |
| Kubernetes | 13,995 | 1.9 s | 1.0 s |
| VS Code | 16,474 | 3.9 s | 1.8 s |

How all of this was measured, and how to repeat it: [BENCHMARKS.md](./BENCHMARKS.md).

## What it does not do

- **It is not a type checker.** It reports names, members, imports, calls and required members that
  no longer fit. Keep `tsc`, pyright, `go build` and your compiler for the rest.
- **It does not judge behaviour.** That is why `check` ends with the tests to run.
- **It does not guess.** Where the code cannot be followed (`any`, `getattr`, names built from
  strings) it says "possible" or stays silent.
- **It is only sure about ten languages.** Ruby, Kotlin, Swift, Scala, Dart, Lua, shell and 16 others are read by name, without
  types. It finds and follows things there, but never calls anything BROKEN.

## Coming from 0.5

It is a new program under the same name since 1.0. Settings that start `codescope mcp .` keep working, and you can
delete the `.codescope/` folder. It has one MCP tool instead of eleven. [What changed](https://oss.munim.io/codescope/upgrading/). The old one is still there:
`npm install -g codescope-mcp@0.5`.

## Build it

```bash
cargo build --release
cargo test
```

Written in Rust. It stands on [oxc](https://oxc.rs), the parser of
[ruff](https://github.com/astral-sh/ruff), [tree-sitter](https://tree-sitter.github.io) and
[typeshed](https://github.com/python/typeshed). To help, start with [CONTRIBUTING.md](./CONTRIBUTING.md). The most useful thing
you can send is a line it got wrong.

MIT. What comes from others is listed in [`licenses/`](./licenses).
