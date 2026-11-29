# Clausewitz → Rust: Master Plan

Goal: translate the Hearts of Iron IV game engine (Clausewitz + HOI4 game
logic) into Rust, in four user-defined stages:

1. **Engine map** — full structural census of the binary.
2. **Subsystem work** — faithful Rust ports of engine subsystems,
   evidence-based (decompiled), one at a time.
3. **Recompilation/decompilation** — the Rust subsystems are assembled
   into a standalone engine ("clausewitz-rs"), verified against the
   original game via differential testing.
4. **Actual gaming** — the ported engine runs the original game's data
   and is playable.

Stages 1–3 are tractable and staged below. Stage 4 is the multi-year
horizon; this plan defines the honest path to it, not a promise of a
date.

---

## 0. Feasibility (settled, do not re-litigate)

The main binary is stripped and LTO-optimized: only ~1,010 named
functions survive, no DWARF. A full 1:1 decompilation of all
~150k–300k functions to compilable Rust is **not achievable** in any
realistic timeframe. The plan is therefore:

* **Map everything** (RTTI gives ~20k class names and full hierarchy).
* **Decompile + port subsystem by subsystem**, deepest-value-first,
  with differential tests against the live game.
* **Rebuild as a standalone Rust engine** that consumes the original
  game's data files — using the original game as an oracle, not as a
  component.

This mirrors how long-running community projects (OpenVic, the
SM64/GTA decomp projects) actually succeed: a permanent roadmap,
hundreds of small verified contributions, no shortcuts.

## 1. Target identity (verify before any analysis session)

| Property | Value |
|---|---|
| Binary | `$HOI4_DIR/hoi4.app/Contents/MacOS/hoi4` |
| SHA-256 | `5911cc2182505f0468151f4172e55d9300d2c87ca1ba8db30469e68ec17fdea1` |
| Mach-O UUID | `D7EC9213-B425-327C-BE2A-2DCF08F369E4` (x86_64) |
| Clausewitz rev | `5e61d7b7bedb2671996bccd75b7b49496457fdab` (clausewitz_rev.txt) |
| Size | 70,460,928 bytes; `__TEXT` 0x3198000 (~51.8 MB code), `__DATA` 0x544000 (~5.4 MB) |
| Symbols | 45,656 total: ~1,010 text (T), ~39,871 data (S — mostly RTTI/vtables) |
| RTTI types | ~19,935 unique class names recoverable |
| Game data | `hoi4.app/Contents/Game/` (~10 GB with DLC) |

Always `shasum -a 256` the binary first; if it differs (game updated),
re-run the census delta before trusting existing analysis.

## 2. Tooling available on this machine

* **Ghidra** — `/opt/homebrew/bin/ghidraRun` (headless via its
  `analyzeHeadless` driver; locate under the Homebrew Ghidra cask dir).
* **Binary Ninja 6.0.10601 Personal** — `/Applications/Binary
  Ninja.app` (has `binaryninja` headless Python API).
* **rabin2** (radare/rizin toolchain) — `/opt/homebrew/bin/rabin2`.
* **REA MCP tools** (rizin debugger, Frida, Ghidra bridges) — available
  inside agent sessions that load them.
* Original game runs on this Mac via `hoi4.app/Contents/MacOS/load`
  (x86_64 under Rosetta on Apple Silicon). It is the **oracle**: any
  ported behavior can be validated against the real game's output
  files (saves, logs, dumps).

## 3. Architecture overview (from RTTI census)

Single monolithic binary containing both engine and game logic:

* **Clausewitz core**: `CReader`/`CToken`/`LexerToken` (script lexer &
  parser), `CString`, `CPdxModifier` (modifier math), `NDefines`
  `CDefineRegistry` (defines loading), `CContainerWindow`/`CGuiObject`
  (GUI), `CTaskThread`/TBB job system, `CIdGenerator<N>`, `CRef<T>`
  smart pointers.
* **HOI4 game logic**: `NProject`, `NFactions` (research/projects),
  `CEventScope`/`CEffect*`/`C*Trigger` (script VM), ideas, `CAirWing`,
  `CCombatTactic`, units, states, diplomacy.
* **Third-party (do NOT port)**: libc++, TBB (`libtbb.dylib`),
  Steamworks (`libsteam_api.dylib`), Nakama (`libnakama-cpp.dylib`,
  multiplayer backend), CEF/PDX browser (`libPDXBrowser_IPC.dylib`,
  in-game UI views), Granny (animation), OpenGL/Metal/AppKit.
  The Rust engine substitutes its own: std, rayon/crossbeam, wgpu, etc.

Full census: `analysis/RECON.md`, living map: `docs/ENGINE_MAP.md`.

## 4. Phase 1 — Engine map (stage 1 of the user goal)

Deliverable: a complete subsystem taxonomy + cross-referenced map of
the binary, so every later task starts from knowledge instead of
rediscovery.

Steps (each is a good single-session task):

1. **RTTI census** → `analysis/classes.txt`: dump all `_ZTS` symbols,
   demangle, dedupe, group by namespace/class prefix. (Partially done;
   formalize as a script: `analysis/scripts/census.sh`.)
2. **Subsystem taxonomy** → `docs/ENGINE_MAP.md`: classify the ~20k
   types into subsystems (parser, defines, script VM, modifiers,
   database/common loading, map, simulation, GUI, netcode, audio,
   launcher, platform), with estimated size and difficulty per
   subsystem.
3. **Anchors**: Ghidra headless auto-analysis of the full binary →
   persistent project at `analysis/ghidra/` (one-time, hours). Export
   function list, imports, strings cross-refs → `analysis/`.
4. **Class↔address map**: extract vtables (`_ZTV` symbols), map each
   class to its vtable address; use Ghidra xrefs to recover member
   function clusters per class. Output `analysis/vtable_map.txt`.
5. **String audit** → locate game-data filename strings, console
   command handlers, log tags per subsystem (helps anchor everything).

## 5. Phase 2 — Subsystem queue (stage 2)

Rule: one subsystem at a time; each port must be **evidence-based**
(every function ported cites the binary addresses / decompilation it
was derived from) and **differentially tested** against real game data.

Queue (order chosen for leverage & tractability):

| # | Subsystem | Why / difficulty |
|---|---|---|
| S1 | **Lexer/Parser** (`CReader`, `CToken`, `LexerToken`, binary & text grammars) | Foundation for everything; `src/binary.rs` + `src/text.rs` already implement its observed grammar byte-perfectly (the two quirks: string keys, 6-byte F32). Low-medium. |
| S2 | **Defines registry** (`NDefines::CDefineRegistry*`) | Bounded, data-driven, huge explanatory payoff for all game numbers. Medium. |
| S3 | **Token/lexeme table** (10,772 entries, `tokens/`) | Mostly done (hoi4tools); link into engine workspace. Low. |
| S4 | **.gfx/.gui/.asset resource loaders** | Medium; unlocks UI understanding. |
| S5 | **Database loading** (`common/*` formats: ideas, units, tech, focus trees) | Large but mechanical; text formats already parse. Medium. |
| S6 | **Modifier system** (`CPdxModifier`, `CModifier`, `CFixedPoint`) | Hot path, optimized, high difficulty. Key to gameplay parity. |
| S7 | **Script VM** (`CEventScope`, `CEffect*`, `C*Trigger`) | The interpreter behind all `.txt` game scripts; largest single subsystem. High. |
| S8 | **Map** (province/binary map formats, adjacencies, states) | Undocumented binary formats; needs Ghidra + empirical work. High. |
| S9+ | Simulation (day tick, fronts, AI), netcode, UI, audio | Very high; scheduled only after S1–S8 are solid. |

Per-subsystem protocol (written into AGENTS.md):

1. Identify target classes/functions (Phase 1 map + Ghidra).
2. Decompile with Ghidra/Binja; save evidence to
   `analysis/decomp/<subsystem>/` (annotations, pseudocode).
3. Port to Rust crate; unit tests assert behaviors seen in the
   decompilation *and* in live-game outputs.
4. Differential test: run against real game data files; compare
   against the original game's outputs where observable (saves, logs,
   console dumps).
5. Update `analysis/PROGRESS.md` (done / partial / todo).

## 6. Phase 3 — Recompilation / decompilation (stage 3)

Two complementary integration modes:

* **Mode A — interposition (verification harness):** build Rust
  subsystems as dylibs that the real game loads (swap via
  `DYLD_INSERT_LIBRARIES` on the x86_64 binary, SIP caveats; or
  patch-in-place with Binary Ninja/LIEF to call Rust `.a` code).
  Lets us prove "the Rust parser behaves identically" against the
  live game before the engine is standalone. Use sparingly — patched
  game copies stay local.
* **Mode B — standalone engine (`engine/` workspace, "clausewitz-rs"):**
  a Rust binary that mounts the original game directory read-only and
  loads its data. This is the real "recompiled engine" and the path to
  stage 4.

Crate layout (Cargo workspace; hoi4tools stays as-is):

```
engine/
  crates/
    cw-tokens/     lexeme table (absorb tokens/)
    cw-parser/     Clausewitz lexer+parser (absorb src/binary.rs, src/text.rs)
    cw-defines/    defines registry (S2)
    cw-script/     script VM (S7)
    cw-db/         common/* database loaders (S5)
    cw-modifier/   modifier math, fixed point (S6)
    cw-map/        map formats (S8)
    cw-engine/     standalone engine binary (Mode B driver)
```

## 7. Phase 4 — Actual gaming (stage 4, the horizon)

Honest milestones, in order of reachability:

1. **Loader complete**: engine loads defines, common/*, history, map,
   events, focus trees from the real game dir; errors on nothing.
2. **Headless sim**: ticks 1936 start deterministically; states,
   countries, production, research, focus tree progress evolve
   plausibly; can *write a `.hoi4` save* that the original game opens
   (the original game as oracle for our save writer).
3. **Interactive**: minimal map rendering + console + time controls
   (wgpu or macroquad; UI in the game's own terms only as far as
   needed).
4. **Playable HOI4**: full game loop with UI. Multi-year horizon;
   community projects of this scale (OpenVic) run for years — this
   plan is structured so every session moves toward it.

## 8. Verification doctrine

* Every claim about engine behavior must be **evidence-backed**:
  a decompilation citation (address + tool), an empirical test against
  game data, or both. No invented behavior.
* The original game is the oracle: saves it writes must round-trip
  through our parser; saves we write must load in the game (from
  milestone 2).
* Existing byte-perfect guarantees of hoi4tools must never regress.

## 9. Legal posture (user-asserted)

Reverse engineering for personal, non-distributive purposes; user has
checked Paradox policy and EU law (Directive 2009/24/EC-style
interoperability exceptions). Rules that follow from it:

* **Nothing from this repo is distributed** — no decompiled source,
  no game assets, no patched binaries.
* The repo contains only: our own Rust code, analysis notes,
  and hashes/names. No Paradox copyrighted content.
* Patched game copies (Mode A) stay on this machine, private.

## 10. Session protocol

See `AGENTS.md`. Progress ledger: `analysis/PROGRESS.md` — every
session appends what it did and the next task.
