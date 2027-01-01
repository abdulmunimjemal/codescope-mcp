# Benchmarks

How codescope is measured, what came out, and how to repeat it. Sections 1 to 4, 10 and the Elasticsearch, search and token rows of 5
were measured with version 1.0.0. On ten projects in C, C++, C#, Go, Java, PHP, Python, Rust and TypeScript, 1.1.0 finds the same 1,312,632 links,
not one more or less, and objects to the same things, so they still hold. The C++ row of 2 and all of 6 are
1.2.0, as are the larger run of code-review-graph's tests in 5 and all of 12. The rest is 1.1.0.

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
| C++ | clang | 25 | 78.4% of 462 | 99.8% of 1,187 | see below | 0 of 264 |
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
- **C++ was measured again for 1.2**, on 25 projects instead of 5: 12 that one build had never met (180 of 231), and then 14 that the build after it had
  never met (182 of 231; in one of them, robin-map, clang could compile nothing, so it is not counted). Version 1.1.0 notices 333 of the same 462, 72.1%. The two lines
  that clang does not confirm are two classes in snappy that lack a method they must have, which clang only says where one is made.
  After learning from them 1.2 notices 384. It is still the weakest row: templates, and headers that are not on the machine.
  With five projects 1.0 had 78.0% of 127 here, which was luck in the choice of projects.
- jq is one of the ten of the first run and was run twice with the same build and the same edits. Its `parser.c` is generated and carries marks that make clang report errors in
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
of eight Python projects (dask, jinja, kombu, paramiko, sphinx, starlette, trio, xarray). The first sentence of each
docstring became a question, and the function it stood in the only right answer. 1,791 questions, the same for each tool:

| | Right one first | In the first ten | Needs |
|---|--:|--:|---|
| codescope | **33.9%** | **69.6%** | nothing |
| code-review-graph 2.4.0.1 with its language model | 25.0% | 66.4% | an index and about 1 GB of packages |
| code-review-graph without it | 18.6% | 55.2% | an index |
| codegraph 1.6.7 | 18.1% | 41.8% | an index |

- codescope 1.0 had 32.3% and 63.4% here. On eight other projects it had 34.6% and 65.0%, and code-review-graph with its model
  29.9% and 70.8%: better than codescope in the first ten. That is why the search was worked on.
- What changed: a list of which words stand for which in names, such as `delete` and `clear` for "remove". It was learned from the doc
  comments and names of other projects and is part of the program (`bench/search/learn.py`). And no more limit of three answers from one file.
- The weights were set on 2,041 questions from six projects that are in neither test. The projects above were asked about only after that.
- All questions are docstrings of Python projects. How people ask, and how other languages do, was not measured.

## 5. The competitors' own tests

These are the tests that codegraph and code-review-graph ship, with their questions and their rules for what counts.
Only tests that need no paid model could be repeated.

| Their test | Theirs | codescope |
|---|---|---|
| codegraph: 12 questions about Elasticsearch, half of the expected names must be there | 9 of 12, recall 0.76 (up to 80 names) | 12 of 12, recall 0.88 (`--all`, up to 40 names). 10 of 12, recall 0.78 with the usual 12 names |
| code-review-graph: search, 18 queries, mean reciprocal rank | 0.907 | **0.928** |
| code-review-graph: from a question to a place to its neighbours, 11 tasks | 0.909 | 0.909 |
| The same kind of task, 540 of them in four other projects | 0.703 | **0.823** |
| code-review-graph: files changed together, guessed from one of them, F1, 11 commits | 0.159 | **0.171** |
| The same test, 270 commits of twelve other projects | 0.127 | **0.272** |
| code-review-graph: tokens for a commit, 13 commits | 3,439 to 30,780 | **30 to 1,406** |

What to know about these:

- An independent review ran them first, before `find` existed. codescope then got 4 of 12, 0.676, 0 and 0.074. `find` was
  written because of that. On its first run it got 9 of 12 and recall 0.76, the same as codegraph.
- Elasticsearch was its `server/src/main` folder, 5,234 files. codegraph took 35 s and 568 MB of disk to prepare it.
- The tokens are not quite like for like. code-review-graph's answer contains source code, codescope's is a verdict.
- **Eleven tasks say little, so two of its tests were run again on more**, with its own code where it has some (`bench/neighbours/`).
  - *Files changed together*: the latest commits with 2 to 20 files, 30 each of attrs, axios, axum, chi, click, cobra, gson, koa, requests, rich,
    viper and zustand. Both start from the same file, the one its code picks. 90 commits have no such file or one that holds no code, and are left out. codescope is better on
    143 of the 270, code-review-graph on 52. Its graph is one of today's project, as in its own test, so it knows what came later. codescope sees only the commits before.
  - *Question, place, callers*: questions from the docstrings of attrs, click, requests and rich, which are then taken out. The callers are what pyright says.
    code-review-graph has its language model; without it, it scores 0.615. Both have the place among the first ten equally often (83.5% for it, 83.0% for codescope).
    Then codescope names 99% of the callers and it names 84%.
  - Both were new to codescope, and nothing was changed after seeing them.
- codescope 1.0 got 0.074 for files changed together, because it had no such command. Now `codescope history FILE` answers it from the commits
  before that one. How many files it names was set on 1,144 commits of eight other projects.

```bash
python3 -I bench/search/questions.py PROJECT OUT          # OUT and OUT.json
codescope debug OUT --find OUT.json
```

## 6. Web addresses

Many projects publish a description of their own web API (OpenAPI), made from the running program or kept by hand. That is a list of addresses
nobody at codescope wrote. `codescope routes` reads the same addresses from the code. An address counts when method and path agree,
with parameters of any name. What a description leaves out at the start of all its addresses, such as `/api`, is allowed for, for both tools.

Projects were taken in five rounds. Each round is given twice: the first run of a build that had never met those projects, and
the build after it, once their patterns had been worked in.

| Round | Projects | Addresses | codegraph 1.6.7, whole address | codegraph, at least the end of it | codescope, first run | codescope 1.2.0 |
|---|--:|--:|--:|--:|--:|--:|
| 1 | 11 | 3,744 | 840 | 2,523 | **2,640** | 3,523 |
| 2 | 14 | 3,511 | 613 | 2,239 | **1,203** | 3,393 |
| 3 | 11 | 3,073 | 586 | 1,557 | **1,201** | 1,605 |
| 4 | 15 | 4,901 | 1,387 | 2,569 | **2,469** | 4,346 |
| 5 | 14 | 2,142 | 922 | 1,088 | **1,004** | 1,705 |
| All | 65 | 17,371 | 25.0% | 57.4% | **49.0%** | 83.9% |

- **Expect the first-run column on a project of your own**, and expect it to depend on the framework. At first sight 25 of the 65 projects had
  95% or more, and 21 had less than 10%. The last column is not a fair test: those projects were looked at.
- **Learning from some projects helps with others, up to a point.** Round 5 was kept closed until the work on round 4 was done. Version 1.1 finds 654 of
  its addresses (31%), fewer than codegraph's 922 (43%). The build that had learned from round 4 finds 1,004 (47%). In 8 of the 14 projects that is 93% or more, and
  the rest use something it did not know yet.
- codegraph keeps an address as it stands at the route, mostly without what the router is mounted under. "At least the end of it" counts those.
- 1,194 of the 1,468 still missing in round 3 are authentik's, which registers its views in a way of its own.
- What codescope lists and a description does not have was checked by hand in five projects, by sample: all were real addresses that the project keeps out of
  its public description.
- Round 1: Answer, Cal.com, Coolify, Frigate, InvokeAI, Komga, NetBox, Prowlarr, Radarr, Qdrant, Windmill. Round 2: Dispatch, Casdoor, Traccar, Karakeep,
  Polar, Flagsmith, Convoy, Novu, Prefect, Gitea, evcc, Langflow, Harness, Umbraco. Round 3: Audiobookshelf, Seerr, Gotify, crates.io, NocoDB,
  Authelia, authentik, changedetection.io, Superset, LibrePhotos, Grafana. Round 4: Vikunja, Immich, Moby, Chatwoot, Mattermost, Kavita, Zulip, Airflow,
  Halo, PhotoPrism, Trilium, Lightdash, Weblate, Invoice Ninja, Medusa. Round 5: listmonk, Hydra, CrowdSec, BTCPay Server, Nextcloud, Forem, GrowthBook,
  Formbricks, Ollama, Langfuse, Argo CD, Solidus, Harbor, eShop.
- Still not found: servers that are generated from the description when the program is built (Harbor, where codegraph finds 20 of 208 and codescope 3), and
  addresses put together while the program runs (Halo, 6 of 427).

```bash
python3 bench/routes/spec.py target/release/codescope PROJECT=ITS_OPENAPI_FILE ...
```

## 7. Renaming

Functions, types, methods and fields were drawn at random from all that something uses, renamed with `codescope rename NAME NEW --write`, and the
project was compiled. The compiler has to accept it.

| Language | Renamed | Edits | Accepted |
|---|--:|--:|--:|
| Go | 25 | 212 | 25 |
| TypeScript | 25 | 155 | 25 |
| Java | 25 | 321 | 25 |
| C | 25 | 302 | 25 |
| Rust | 12 | 568 | 12 |
| C# | 20 | 108 | 19 |

The one that was not: a method on a value whose type codescope could not follow. It now lists such places under "NOT CHANGED, and may be meant".
In C it refused seven more, because a macro puts the name together.

```bash
python3 bench/rename/compile.py target/release/codescope PROJECT 25 1 -- go build ./...
```

## 8. Which tests to run

500 fixes from SWE-bench Verified, twelve Python projects. codescope gets the fix without its test, and is asked which tests to run. Right means
the test file that the maintainers' own test for the fix is in, for the 493 fixes where that file was there before.

| | First in the list | Among those shown (8 at most, 7 on average) |
|---|--:|--:|
| codescope 1.0.0 | 58% | 80% |
| codescope 1.1.0 | **70%** | **90%** |

The order was set on 289 of these fixes, in five projects. The 204 in the other seven are the fairer half:

| | First in the list | Among those shown |
|---|--:|--:|
| codescope 1.0.0 | 70% | 87% |
| codescope 1.1.0 | **80%** | **92%** |

1.1 also looks at which tests used to change with the code.

## 9. Languages by name

For 23 languages codescope reads names and not types. The judge is the full grammar of each language (tree-sitter): how many of its functions, methods and
types does codescope see on the same line?

| Found | |
|---|---|
| 99.7% or more | Ruby, Kotlin, Swift, Scala, Objective-C, Elixir, Erlang, Lua, R, Perl, shell, Solidity, Terraform, Protobuf, GraphQL, Haskell, Julia |
| 95.5% | Dart (what it misses are functions inside of functions) |
| 93.8% | OCaml (modules and values inside of others) |

33,572 declarations in 2,758 files of 19 projects. Groovy, SQL, Zig and Cython were not measured. Who uses what was not measured for any of them,
because there is no judge for it that reads by name.

```bash
PYTHONPATH=GRAMMARS python3 bench/plain/defs.py target/release/codescope ruby=PROJECT ...
```

## 10. Staying quiet

2,227 commits that had been merged into 20 projects were each checked against the commit before. codescope spoke up on 14. Read by
hand, 11 of those had a real problem at that commit and 3 were codescope's mistake.

These were TypeScript, JavaScript, Python and Go projects, and this is not a first look: the first complete round spoke up on 20, and the mistakes among
those were fixed before this one. For C and C++, 660 commits of 11 projects (curl, redis, libuv, jemalloc, systemd, RocksDB, abseil, fmt,
spdlog, SFML, CLI11) were replayed in the same way. The last round had one objection. It was wrong, in RocksDB, and is fixed too.

For 1.2 the newest commits of eight more large projects were replayed: Home Assistant, pandas, Zulip, Sentry, Grafana, Strapi, Keycloak and EF Core.
**Two mistakes came out that the 20 projects had not shown**, and 1.0 and 1.1 have both. In Home Assistant they object to every single commit, because one test file has many classes
of the same name and only some of them are complete. And they say that a module which exists only as Cython or as a stub is not there, as in pandas.
Both are fixed, with tests. After that, 359 commits of nine Python projects (pandas, Django, Home Assistant, Zulip, Sphinx, pip, Rich, attrs, click) and 150 of Sentry, Grafana,
Strapi, Keycloak and EF Core had no objection.

## 11. Speed and memory

|  | Files | `check` after an edit | Memory | `uses`, from nothing | Memory | codegraph, first index |
|---|--:|--:|--:|--:|--:|--:|
| Django | 2,988 | 0.46 s | 0.4 GB | 0.19 s | 0.3 GB | 11 s |
| Kubernetes | 13,995 | 1.93 s | 2.3 GB | 0.95 s | 2.0 GB | 58 s |
| VS Code | 16,474 | 3.91 s | 2.8 GB | 1.82 s | 2.6 GB | 179 s |

Median of five runs on an Apple M4 Pro with 14 cores, with the files in the system's cache. `check` reads the project twice, as it was and as it is.
The hook takes as long as `check`. codegraph then keeps its index up to date and answers from it in well under a second, so for many questions in a
row on a very large project an index is faster. The index takes 183 MB for Django, 1.2 GB for Kubernetes and 2.6 GB for VS Code. codescope keeps none.

## 12. Do agents finish their work better with it?

**Not in this trial: it is a tie.** Claude Sonnet, in Claude Code, did 19 tasks in Django, Sphinx, Twisted, pip and Rich, once with codescope 1.2 installed and once
without. Ten asked for every call of a function. Nine asked for a new required parameter, with all callers brought along. About half of the
functions share their name with others. The tasks were picked before any agent ran, and pyright judged the results.

|  | Fully right, with | Fully right, without | Time, with | Time, without | Cost, with | Cost, without |
|---|--:|--:|--:|--:|--:|--:|
| Find every call (10) | 10 | 10 | 100 s | 126 s | $0.44 | $0.51 |
| Change and bring callers along (9) | 9 | 9 | 505 s | 381 s | $1.53 | $1.42 |

The agent missed none of the 263 calls either way. Finding was somewhat quicker with codescope, in 8 of 10 tasks. Changing took longer with it, in 6 of 9. Each task
was run once per side, so small differences in time and cost may be chance.

What to take from it: for a clear task with 6 to 30 calls, a current model with `grep` does not need codescope to get it right. These tasks were too easy to show
whether it helps on harder ones, and that is not proven. What codescope does show is in section 1: it finds
breakage in patches that agents had handed in as finished.

```bash
python3 -I bench/trial/trial.py bench/trial/tasks.json SOURCES PYRIGHT_DIR codescope OUT.jsonl --model sonnet --each 1.00 --total 20   # costs money
python3 -I bench/trial/trial.py --sum bench/trial/sonnet.jsonl   # every run of this table
```

## What this does not show

- That agents finish more work with codescope. The one trial so far is a tie (section 12).
- Random edits are not the edits agents make, and benchmark patches are not your project. That is why both are here.
- "Lines right" counts what the judge agrees with. Some of the rest are real mistakes that pyright does not report.
- An edit that no tool can see by reading, such as a changed default value, is not part of any of these.
