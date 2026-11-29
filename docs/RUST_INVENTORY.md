# THE RUST ENGINE INVENTORY — what we have, what to do next

The complete state of the port (session 49) + the measured priority list
for the next work. Sources: the session ledger (analysis/PROGRESS.md), the
live-game profiler table (analysis/inject/EXPERIMENT.md), the crate sources.

---

## WHAT WE ALREADY HAVE (working, tested, in the repo)

### The parser/data foundation (S1–S5) — COMPLETE
| Crate | What it does | Verification |
|---|---|---|
| `cw-tokens` | the 10,772-token static table (name↔id, case-insensitive FNV-1a) | resolves against the whole game |
| `cw-parser` | engine-faithful text + binary grammar (comments, BOM, operators, `@`-constants); the Doc model with the **borrowed allocation-free hot-path accessors**; the save Builder | **byte-perfect round-trips on real ironman saves** |
| `cw-defines` | the full defines loader (Lua subset + pairs-merge) | 4,368/4,368 names resolve |
| `cw-db` | the generic database loader | **79/79 game databases** parse |
| `cw-script` | the script-language registry | **1,085 keywords** (527 effects + 556 triggers), 961 with the engine's own docs |
| `cw-modifier` | the S6 modifier system | 652 hardcoded + file defs + composed families; 5 differentials |
| `cw-map` | the S8 map data layer | provinces.bmp contiguity graph (39,554 edges), railways, adjacencies |
| `cw-sim` | the S9 tick pipeline (hour clock, phase gates) | binary-verified gates; real-save date fixtures |

### The world + runtime (M2/M3) — WORKING, END-TO-END
| Module | What it does | Verification |
|---|---|---|
| `cw-world` static layer | 352 tags, 1,046 states, 13,382 provinces, 603 OOBs (780 templates, 4,965 divisions, 511 air wings, 692 task forces), 5,144 characters, 298 regions + supply, 125 subunits, 63 focus trees + shared pool, 12.6k events, ideas/techs/buildings/equipment/decisions views | shipped-data differentials (each in tests/) |
| `exec.rs` | the effect executor: **50+ effects** + the state-local trigger evaluator (~100 triggers, peer-aware, tag-scope, state-scope iterators, sibling else-chains) — the **allocation-free borrowed core** (the 86%-profile fix) | the reward census: the residue is each a NAMED subsystem |
| `triggers.rs` | the world-aware evaluator (top-30 census triggers + iterators, scripted-trigger inlining) | the 4 gate-family sweeps: ~96–99.5% of shipped gates resolve |
| `tick.rs` | HistoryRunner: dated blocks + the day tick | the self-differential (tick == bulk) |
| `runtime.rs` | **focus execution** (cost×7, ai_will_do selection, rewards), **event firing** (MTTH verbatim, 20-day cadence, ai_chance, queue), **research** (110×cost law, bonuses, ahead penalty, AI pick, the bank), **production** (lines, efficiency, stockpile), **construction** (into world states), timed-idea expiry | engine-decompile ports w/ unit oracles + the census |
| `save.rs` | the save writer + readback inverse | identity + ticked-world + stockpile round-trips |
| `weather_gen.rs` | the full deterministic weather model | full-year window differential |
| `cw-engine` | the census driver: full load + 1936→1939 headless tick + census lines | ~150s cold |
| `hoi4tools` | the byte-perfect save editor (CLI + GUI) | 19 tests + ironman round-trip |
| `inject/` | the live-game profiler (dylib + offline patcher + craft guide) | **captured the real 1946 table: 222M events, 355 phases** |

**Test state: 125 workspace tests green + root 19 + ironman byte-perfect.**

### The decompile evidence base (what makes all of the above trustworthy)
~40 sessions of BN decompiles in `analysis/decomp/` (parser, defines, DB
protocol, script VM, focus execution, event firing, research, production,
weather, AI dispatch + strategy map, OOB readers, save format, units,
history scheduling) + the extraction scripts (offline census/effect/
trigger/define registries) + the live profiler.

---

## WHAT WE SHOULD DO NEXT (priority = the MEASURED table)

The live 1946 table (named thread-time 1137s): **AI 61%, script gates 17%,
main pipeline 14%, module dailies 4%, AI strategy scripts 3%.**

### Tier A — the hybrid: replace the measured hot spots (biggest gains, our code mostly exists)
1. **Inject the trigger-list evaluator** (`sub_101665ef0`, the vtable+0xa0
   family; entries/scope ABI): 17% of the session at a **measured 10–25×**
   headroom (engine 26µs/gate vs our borrowed core ~1µs). Our core is DONE
   (`exec.rs` HotM path); the missing piece is the adapter for the engine's
   `CTriggerEntry` layout (session-39: sub-trigger arrays +0x8/+0x14,
   scope-source bitmask +0x24) + the live A/B. **This is the first injected
   subsystem — everything learned in the craft guide applies.**
2. **The AI desire loops** (`CAICore.update_parallel` = 161k×2.1ms = the
   #1 cost; SubScheduledDailyUpdate = #2): the sessions-39–41 map covers
   the dispatch + UpdateStrategy/UpdateFocusWeights/CreateTechStrategies;
   the work is the pass bodies + a flat country-array Rust port.
   The biggest single prize (61%).
3. **AI weight scoring** (ai_will_do/ai_chance — WeightBlock exists):
   rides along with #2 (the scores are what the loops call).
4. **adjacency_check** (15.6s, 792k calls): cw-map's graph already answers
   these O(1) — a thin adapter.
5. **division_names.update** (7.9s, 658k calls): the name tracker is
   modeled (session-22 decompile).

### Tier B — port completeness (the honest-gap ledger)
6. The residue subsystems: special projects/mastery (GD layer), equipment
   variants (the designer), railways, opinion modifiers.
7. The AI production driver decompile (untraced in the session-47 evidence).
8. The save writer's equipment-instance TYPE table (engine type registry).
9. Profiler v3: the inlined-timer coverage + the 187M "(unnamed)" family
   classification.

### Tier C — the stages after
10. **The GUI** (the stated next stage — the state model it needs is
    complete and round-trips through saves).
11. The fidelity unlock (config once gates are fast): daily event checks
    (`EVENT_PROCESS_OFFSET 20→1`), exact MTTH, per-day AI weights.
12. The CStrategicAI 26 pass bodies + naval/air movement bodies (S9 depth).

---

## THE DECISION FRAME

The measured table says: **the main pipeline we ported (14%) is healthy —
the disease is the AI (61%) and the script VM (17%).** The port built the
right foundation (every hot subsystem now has a proven Rust core + the
injection toolchain); the leverage is now in Tier A items 1–2: one adapter
to prove the injected evaluator (days of work, ~16% measured gain), then
the AI loops (the 61% prize).
