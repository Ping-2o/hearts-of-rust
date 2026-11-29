# AGENTS.md — operating instructions for agent sessions in this repo

## What this is

Long-running project: translating the HOI4 game engine (Clausewitz,
Mach-O x86_64, stripped) into Rust. You are one session of many.
Read order for a fresh session:

1. `PLAN.md` — the master roadmap, feasibility verdict, phase/subsystem
   queue, verification doctrine.
2. `analysis/RECON.md` — hard facts about the target binary (paths,
   hashes, sizes, symbol counts). Verify the binary hash before any
   analysis; if it changed (game patched), re-run a census delta first.
3. `analysis/PROGRESS.md` — the ledger. Find the next task there.
   **Append your results to it before ending your session.**
4. `docs/ENGINE_MAP.md` — the living subsystem map (once it exists).

## Where things are

* Target binary:
  `$HOI4_DIR/hoi4.app/Contents/MacOS/hoi4`
  (SHA-256 `5911cc…dea1` — full value in RECON.md). Game data lives in
  `$HOI4_DIR` (`…/hoi4.app/Contents/Game/`, ~10 GB).
* This repo (`<repo-root>`) already
  contains a working, byte-perfect HOI4 save/profile editor
  (`hoi4tools` CLI + `hoi4gui` egui app) whose parser embodies two
  empirically discovered engine quirks (string-key members, 6-byte F32
  payloads). That parser knowledge is the foundation for subsystem S1 —
  do not regress it; `cargo test` must stay green.

## Tooling (verified present on this machine)

* **Ghidra** via MCP (`tools.ghidra.*` after `connect_instance`) — a
  Ghidra MCP instance typically runs (unix socket in
  `$TMPDIR/ghidra-mcp-$USER/`); import the binary into it for
  headless analysis, decompilation, symbol work. Also installable
  CLI-side: `/opt/homebrew/bin/ghidraRun` (headless driver
  `analyzeHeadless` under the Homebrew Ghidra install).
* **Binary Ninja 6.0.10601 Personal** — `/Applications/Binary
  Ninja.app`, headless API available. Use for a second decompilation
  opinion; Ghidra's is the default citation format.
* **rabin2** — `/opt/homebrew/bin/rabin2` (symbol/segment quick facts).
* **REA MCP** — rizin debugger, Frida, Ghidra bridge tools; load the
  tool groups before use (`load_tool_group`). For live-game dynamic
  analysis (the game runs via `hoi4.app/Contents/MacOS/load`, x86_64
  under Rosetta on this Apple Silicon Mac).
* macOS 27.0, zsh. Rust via cargo — note `cargo` is NOT on the default
  PATH in agent shells; use `~/.cargo/bin/cargo`.

## Golden rules

1. **Evidence or it didn't happen.** Every ported function or claimed
   behavior must cite: binary address(es) + which tool decompiled it,
   or an empirical test against real game data. Never invent engine
   behavior to fill gaps — mark it `UNVERIFIED` in PROGRESS.md.
2. **One subsystem at a time** (queue in PLAN.md §5). Finish its
   evidence + port + tests before starting another.
3. **Differential testing.** The original game is the oracle. Saves it
   writes must round-trip our parser; our outputs must load in the
   game where applicable.
4. **Never regress hoi4tools** byte-perfect round-trips; run
   `cargo test` before ending any session that touches src/.
5. **No distribution.** No Paradox assets, game data, decompiled
   blobs, or patched binaries leave this machine or enter any public
   repo. Our code, notes, and hashes only (PLAN.md §9).
6. **Scope discipline.** "Full decompile of the whole engine in one
   session" is settled as infeasible (PLAN.md §0) — don't attempt it;
   pick (or continue) the current queue task instead.

## Conventions

* Rust engine work goes under `engine/crates/<crate>` (layout in
  PLAN.md §6). hoi4tools stays as the tool CLI; shared parsing code
  migrates into `cw-parser` only behind a feature flag or re-export,
  never a copy-paste fork.
* Decompilation evidence lives in `analysis/decomp/<subsystem>/`,
  one file per class/function cluster, named by address:
  `0x1001234__CToken_read_text.md` with: demangled signature guess,
  pseudocode, source of truth (Ghidra/Binja), notes, status.
* Cross-session state: `analysis/PROGRESS.md` entries are
  `date | task | status(done/partial/todo) | evidence path | next`.

## Ending a session

Append to `analysis/PROGRESS.md`: what was done, evidence files
produced, verification run (and its result), and the recommended next
task. If you created or changed analysis scripts, say so. Leave the
repo `cargo test`-clean.
