# Changelog

What changed in codescope, newest first. It follows [Semantic Versioning](https://semver.org).

## 1.0.0

A new program under the same name, written from nothing in Rust.

- **New question.** `codescope check` says what an edit broke: things that were renamed, moved or
  removed and are still used, imports that lead nowhere, members that do not exist, calls that do not
  fit, required members that are missing, names declared twice. Then what is affected and which tests
  to run, with the command to run them.
- **By meaning, not by name.** Scopes, imports, re-exports, inheritance and types are followed the way
  each language does it: TypeScript, JavaScript, Python, Java, C#, C++, C, Go, Rust and PHP. Each is
  measured against its own compiler or type checker.
- **`codescope find`** answers "where is that?" for a question in words, without an index or a model.
- **No index.** Every answer reads the files as they are. There is no `.codescope/` folder and no watcher.
- **A hook for Claude Code** that speaks up after an edit only if the edit broke something.
- **One MCP tool** with five questions, instead of eleven tools.
- **`check --exit-code`** for CI and **`check --json`** for programs.
- Installs as one compiled program, for macOS, Linux and Windows.

Changed or gone:

- `search`, `get`, `callers`, `callees`, `impact`, `neighborhood`, `context`, `affected`, `index`,
  `watch` and `stats` are replaced by `check`, `uses`, `find`, `show` and `tests`. `codescope mcp .` still
  starts the server.
- 10 of the 21 languages that 0.5 read by name are not read any more: Ruby, Scala, Solidity, Zig,
  Kotlin, Objective-C, Lua, Bash, OCaml, ReScript. 0.5 stays on npm.
- There is no JavaScript API.

## 0.5.1

- The GitHub repo was renamed to **`codescope-mcp`** to match the npm package
  (GitHub redirects the old URL). Updated repository/homepage/bug-tracker
  metadata, badges, and clone instructions accordingly.

## 0.5.0 - renamed on npm

- Published unscoped as **`codescope-mcp`** instead of
  `@abdulmunimjemal/codescope` (the bare `codescope` name is taken on npm). The
  CLI command (`codescope`), repository, and docs are unchanged - only the npm
  install id differs. The old scoped package is deprecated and points here.
- The `install` command now writes `npx -y codescope-mcp …` into agent configs.

## 0.4.2

- **Fix:** the worker-thread parse pool engaged too eagerly (>24 files); its
  startup cost made small/medium repos *slower*. Raised the threshold so the pool
  only runs on large monorepos - small/medium repos use the faster single-threaded
  path. Found via cross-codebase benchmarking (gin, requests, zustand, got,
  ripgrep). See BENCHMARKS.md → "Does it generalize?".

## 0.4.1

- Publish the accuracy-documented README (callers accuracy measured against the
  TypeScript compiler as ground truth).

## 0.4.0 - performance

- **Parallel parsing** via a worker-thread pool (parsing is ~85% of index time);
  ~2–3× faster full index on large repos, with a single-threaded fallback.
- SQLite write tuning (WAL + `synchronous=NORMAL`, larger cache, mmap).
- Callers output grouped by file - fewer tokens, easier to scan.
- Added **ReScript** (21 languages); generalized bare-call extraction so any
  leaf-identifier grammar yields call edges.

## 0.3.0 - coverage & tooling

- Expanded to **20 languages** (Scala, Solidity, Zig, Kotlin, Objective-C, Lua,
  Bash, OCaml).
- `affected` - given changed files, find the impacted test files (call-graph +
  import-graph reachability).
- `install` - auto-wire codescope into Claude Code and Cursor MCP configs.

## 0.2.0 - graph tools

- `callees`, `impact` (transitive blast radius), and `context` (token-budgeted
  task relevance map) tools, with call-site centrality ranking.
- Leaner, lower-token output across tools.

## 0.1.0 - first release

- Local codebase knowledge-graph MCP server: tree-sitter → SQLite + FTS5 → MCP.
- Tools: `search_symbols`, `get_symbol`, `find_callers`, `find_references`,
  `file_outline`, `neighborhood`, `stats`.
- Watch-first incremental indexing; 12 languages (TS/JS/TSX, Python, Go, Rust,
  Java, Ruby, C, C++, C#, PHP).
