# Benchmarks

How codescope is measured, what came out, and how to repeat it. The numbers are for version 1.0.0.

The rules:

- **The judge is never codescope.** It is the TypeScript compiler, pyright, Go's type checker, `javac`,
  Roslyn, clang, `cargo check` or PHPStan. For the agents' patches it is the test results that others published.
- **Projects are chosen first and seen once.** The tables marked *unseen* are the first run of a build that was
  frozen before it met those projects. Mistakes found there were not fixed and counted again.
- **What went wrong is in here too.**

## 1. Patches that coding agents wrote

Teams that build coding agents publish the patches they produced for
[SWE-bench Verified](https://github.com/swe-bench/experiments) (Python) and
[Multi-SWE-bench](https://github.com/multi-swe-bench/experiments) (Go, Java, TypeScript), with the list of those that
passed the hidden tests. Each patch was applied to the project as it was, and `codescope check` was asked what it broke.
Nothing was run or installed, so codescope did not see the projects' dependencies either.

| Language | Patches | Issues | Agents | All that failed | Objects, and it failed | Objects to scratch or test files only, and it failed | Says nothing, and it failed |
|---|--:|--:|--:|--:|--:|--:|--:|
| Python | 13,472 | 500 | 33 | 22.2% | 66 of 83 (79.5%) | 23 of 151 | 2,902 of 13,238 (21.9%) |
| Go | 3,000 | 428 | 9 | 92.2% | 901 of 901 (100.0%) | 187 of 203 | 1,677 of 1,896 (88.4%) |
| Java | 1,114 | 127 | 12 | 70.8% | 141 of 141 (100.0%) | 30 of 31 | 618 of 942 (65.6%) |
| TypeScript | 291 | 50 | 8 | 90.7% | 41 of 41 (100.0%) | 14 of 14 | 209 of 236 (88.6%) |
| All | 17,877 | 1,105 | 62 | 38.1% | 1,149 of 1,166 (98.5%) | 254 of 399 | 5,406 of 16,312 (33.1%) |

"Objects" means a problem in the project's own code. Many agents also leave scratch files behind (`reproduce_issue.py`,
a second `main` in Go). A patch where codescope found fault only with those, or only with test files, has its own
column. These say little about the fix itself.

What to know about this table:

- **These patches are not unseen.** They were used to find mistakes in codescope, and the mistakes were fixed. The first run over the
  Go, Java and TypeScript patches is worth more as evidence: it objected to 1,060, and all 1,060 had failed.
- The three languages of Multi-SWE-bench are hard ones: 92% of the Go patches fail anyway. So "all of those failed" says less there
  than it does for Python, where most patches pass.
- The Python patches were run with an earlier build of the same day, before the last work on C and C++. They were not run again.
- codescope objected to 17 Python patches that had passed. All 17 were read by hand. Sixteen hold something real: a method removed that is still
  called, a name that is never imported, the same method pasted into a file many times. One is codescope's mistake, in a matplotlib class that is
  only ever mixed into others.
- The maintainers' own fixes for the same issues are the control: codescope objected to 1 of 1,106.

```bash
node bench/agents.mjs run target/release/codescope DIR OUT     # the head of the file says what DIR holds
node bench/agents.mjs sum OUT.*
```

## 2. Edits that break something (unseen)

Random edits to real projects: something is renamed where it is defined and nowhere else, an import is dropped, a member
deleted, a parameter added, a name made up. The judge says which lines have an error now that had none before. An
edit counts as noticed when codescope names at least one of those lines.

| Language | Judge | Projects | Noticed, of the edits that broke something | Right, of the lines reported | Found, of the lines the judge names | Harmless edits it objected to |
|---|---|--:|--:|--:|--:|--:|
| TypeScript | TypeScript | 8 | 87.4% of 374 | 99.3% of 1,396 | 66.1% of 2,060 | 0 of 67 |
| JavaScript | TypeScript, reading JavaScript | 4 | 87.2% of 133 | 91.3% of 550 | 85.0% of 585 | 12 of 91 |
| Python | pyright | 4 | 91.6% of 167 | 89.2% of 1,043 | 96.4% of 965 | 1 of 73 |
| Go | go/types | 4 | 98.6% of 219 | 99.7% of 2,150 | 99.7% of 2,077 | 0 of 20 |
| Java | javac | 4 | 94.9% of 197 | 99.5% of 1,754 | 95.6% of 1,624 | 0 of 25 |
| C# | Roslyn | 3 | 95.0% of 100 | 99.6% of 253 | 97.3% of 259 | 0 of 79 |
| Rust | `cargo check` | 2 | 90.3% of 72 | 100.0% of 221 | 74.9% of 295 | 0 of 5 |
| C | clang | 5 | 86.9% of 137 | 99.9% of 896 | 76.1% of 1,120 | 0 of 63 |
| C++ | clang | 5 | 78.0% of 127 | 100.0% of 378 | 25.6% of 1,379 | 0 of 73 |
| PHP | PHPStan | 4 | 94.0% of 167 | 93.9% of 820 | 83.0% of 926 | 0 of 72 |

What to know about this table:

- **"Right" counts what the judge agrees with, and codescope is sometimes ahead of it.** In JavaScript the compiler confirms 502 of 550 lines. The other 48 were
  read by hand and are all real: it does not check what a plain JavaScript value has. The same goes for the 12 "harmless" edits it objected to there. In Python
  the 113 lines pyright does not confirm all name the thing that was removed, through a test fixture or a re-export whose type it does not know. A script checked that and
  a sample was read by hand. One of the 73 Python edits meant to be harmless did break something. In PHP, the 50 lines PHPStan does not confirm are of the same kinds as the ones it does.
- **"Found" is low for TypeScript, C and C++** because one edit can cause hundreds of errors in a chain: deleting `then` from one type, or changing one header.
  codescope names the first place that is wrong and not what follows from it.
- **C and C++ were weak at first.** The first projects they met came out at 36 to 100% noticed (libuv 21 of 36, CLI11 22 of 41, fmt 31 of 42, jansson 40 of 42,
  cJSON 42 of 42). Those five were then used to improve the engine and are not in the table. The table is the first look at ten others: jq, mpc, utf8proc,
  nanopb and mimalloc for C, and tinyxml2, googletest, cpp-httplib, json and Catch2 for C++.
- jq is one of those ten and was run twice with the same build and the same edits. Its `parser.c` is generated and carries marks that make clang report errors in
  another file. The marks were blanked for the second run, which is the one counted. The first gave 25 of 27.
- clang can only judge the sources it compiles without an error to begin with, and nothing was built or configured for it. That was 3 of 201
  sources in Catch2 (one of them is the whole library in one file), 10 of 151 in nanopb and 43 of 186 in json. In the others it was most of them.
- After the C and C++ run one false objection was fixed, found in the history of RocksDB. Many of the edits it missed were new names that a header
  missing from the machine might have declared. It now lists those under "needs a look". In a repeat of the same edits with the released build, 18 of the 47 it missed got a line there, and there was still no false objection. After the PHP run two causes of missed edits were fixed. The table still shows the first look.
- Rust: 2 projects and 72 edits is a small sample. `cargo check` runs build scripts, so only projects that could be shut in were used.
- C#: the weakest project was Humanizer with 76%. What source generators write is not there to read.

```bash
node bench/mutate.mjs PROJECT target/release/codescope 40 1                 # TypeScript: project, binary, edits, seed
python3 -I bench/mutate.py PROJECT target/release/codescope PYRIGHT 40 1
go run ./mutate PROJECT ../../target/release/codescope 40 1                 # in bench/go
```

For the others, the head of the file says how: `bench/java/Mutate.java`, `bench/csharp/Mutate.cs`, `bench/c/mutate.py` (C and C++),
`bench/rust/src/main.rs` and `bench/php/mutate.php`.

## 3. Who calls what (unseen)

Every call in the project, compared one by one with where the judge says it goes.

|  |  | codegraph | codescope |
|---|---|--:|--:|
| **TypeScript and JavaScript** | calls found, of 126,705 | 77.8% | 98.6% |
|  | calls it names with certainty that are right | 88.3% | 98.7% |
|  | functions whose every caller is found, of 18,632 | 80.7% | 99.4% |
|  | other uses found, of 115,643 | 21.4% | 97.4% |
| **Python** | calls found, of 4,138 | 85.4% | 99.3% |
|  | calls it names with certainty that are right | 97.9% | 99.5% |
|  | functions whose every caller is found, of 1,670 | 86.2% | 98.8% |
|  | other uses found, of 5,099 | 11.6% | 98.4% |
| **Go** | calls found, of 74,727 | 93.8% | 100.0% |
|  | calls it names with certainty that are right | 99.6% | 93.5% |
|  | functions whose every caller is found, of 8,841 | 86.0% | 99.9% |
|  | other uses found, of 156,708 | 22.2% | 100.0% |

A call is found when the right function is among the answers, for both tools. codegraph is
[colbymchenry/codegraph](https://github.com/colbymchenry/codegraph) 1.6.7, which works by name and reads many more languages. Where
the formats differ, the comparison leans its way: any kind of edge counts, and a target is right if its body covers the right line.

One of these projects, msw, crashed the frozen build. The figures use a build with that crash fixed.

One figure needs explaining: in Go, codegraph is ahead on "names with certainty". Nearly all of the difference is one package.
Prometheus has `labels` three times, for three build tags. codescope names all three, and the judge builds only one: 7,250 of the 7,256 answers
it does not confirm are the other two.

These figures are from a build of 31 December 2026, half a day before the release, and codegraph was not run again after that. C, C++, C#, Java, Rust
and PHP were not compared in this way.

## 4. Finding a place from a question

`codescope find` answers "where is that?" in words. For a test that nobody could tune to, all docstrings were taken out
of eight Python projects (aiohttp, anyio, attrs, networkx, poetry, pytest, textual, tornado). The first sentence of each
docstring became a question, and the function it stood in the only right answer. 1,824 questions, the same for each tool:

| | Right one first | In the first ten | Needs |
|---|--:|--:|---|
| codescope | **34.6%** | 65.0% | nothing |
| code-review-graph 2.4.0.1 with its language model | 29.9% | **70.8%** | an index and about 1 GB of packages |
| code-review-graph without it | 20.7% | 61.2% | an index |
| codegraph 1.6.7 | 20.3% | 45.3% | an index |

codescope's weights were set on 2,049 questions made in the same way from six other projects.

## 5. The competitors' own tests

These are the tests that codegraph and code-review-graph ship, with their questions and their rules for what counts.
Only tests that need no paid model could be repeated.

| Their test | Theirs | codescope |
|---|---|---|
| codegraph: 12 questions about Elasticsearch, half of the expected names must be there | 9 of 12, recall 0.76 (up to 80 names) | 12 of 12, recall 0.91 (`--all`, up to 40 names). 10 of 12, recall 0.78 with the usual 12 names |
| code-review-graph: search, 18 queries, mean reciprocal rank | 0.907 | **0.928** |
| code-review-graph: from a question to a place to its neighbours, 11 tasks | 0.909 | 0.909 |
| code-review-graph: files changed together, guessed from one of them, F1 | **0.159** | 0.074 |
| code-review-graph: tokens for a commit, 13 commits | 3,439 to 30,780 | **30 to 1,406** |

What to know about these:

- An independent review ran them first, before `find` existed. codescope then got 4 of 12, 0.676, 0 and 0.074. `find` was
  written because of that. On its first run it got 9 of 12 and recall 0.76, the same as codegraph.
- Elasticsearch was its `server/src/main` folder, 5,234 files. codegraph took 35 s and 568 MB of disk to prepare it.
- The tokens are not quite like for like. code-review-graph's answer contains source code, codescope's is a verdict.
- codescope has no command for "which files change together". Its answers were joined from `uses`.

```bash
python3 -I bench/search/questions.py PROJECT OUT          # OUT and OUT.json
codescope debug OUT --find OUT.json
```

## 6. Staying quiet

2,227 commits that had been merged into 20 projects were each checked against the commit before. codescope spoke up on 14. Read by
hand, 11 of those had a real problem at that commit and 3 were codescope's mistake.

These were TypeScript, JavaScript, Python and Go projects, and this is not a first look: the first complete round spoke up on 20, and the mistakes among
those were fixed before this one. For C and C++, 660 commits of 11 projects (curl, redis, libuv, jemalloc, systemd, RocksDB, abseil, fmt,
spdlog, SFML, CLI11) were replayed in the same way. The last round had one objection. It was wrong, in RocksDB, and is fixed too.

## 7. Speed and memory

|  | Files | `check` after an edit | Memory | `uses`, from nothing | Memory | codegraph, first index |
|---|--:|--:|--:|--:|--:|--:|
| Django | 2,988 | 0.46 s | 0.4 GB | 0.19 s | 0.3 GB | 11 s |
| Kubernetes | 13,995 | 1.93 s | 2.3 GB | 0.95 s | 2.0 GB | 58 s |
| VS Code | 16,474 | 3.91 s | 2.8 GB | 1.82 s | 2.6 GB | 179 s |

Median of five runs on an Apple M4 Pro with 14 cores, with the files in the system's cache. `check` reads the project twice, as it was and as it is.
The hook takes as long as `check`. codegraph then keeps its index up to date and answers from it in well under a second, so for many questions in a
row on a very large project an index is faster. The index takes 183 MB for Django, 1.2 GB for Kubernetes and 2.6 GB for VS Code. codescope keeps none.

## What this does not show

- Random edits are not the edits agents make, and benchmark patches are not your project. That is why both are here.
- "Lines right" counts what the judge agrees with. Some of the rest are real mistakes that pyright does not report.
- An edit that no tool can see by reading, such as a changed default value, is not part of any of these.
