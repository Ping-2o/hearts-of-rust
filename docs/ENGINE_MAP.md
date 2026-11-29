# ENGINE_MAP.md — Clausewitz/HOI4 subsystem map (v1, from RTTI census)

Sources: `analysis/classes.txt` (19,935 unique RTTI type names,
extracted by `analysis/scripts/census.sh`, session 2026-10-22; binary
SHA-256 `5911cc…dea1`). Bucket lists: `analysis/subsystems/*.txt`.
Function counts and address anchors land when the Ghidra import
(`analysis/ghidra-project/`, log `analysis/ghidra_import.log`)
completes.

## How to read this

Every count below is measured from the binary's typeinfo symbols.
"Decomp value" = how much understanding the whole project gains per
unit of work. Difficulty assumes the stripped, LTO-optimized x86_64
binary.

## Composition of the 19,935 RTTI types

| Bucket | Count | Notes |
|---|---|---|
| Third-party templates (`std`, `tbb`, `boost`, `nlohmann`) | 9,206 | not ported; Rust std/rayon replace |
| `NDefines::CDefineRegistryHelper_*` | 4,369 | one per define → **complete define census** at `analysis/defines_names.txt` (4,368 names); data, not code |
| Pdx inline-buffer allocator boilerplate | 1,632 | `CPdxBase` 594, `CPdxHybrid` 581, `CPdxSmall` 457 — template noise |
| Lambda closure types | ~400 | artifacts of compiled closures |
| **Real engine + game classes** | **~4,300** | the decompilation surface, buckets below |

## Real-class buckets

### A. Script VM — 2,088 classes (`analysis/subsystems/script_vm.txt`)

The interpreter behind all `.txt` game scripts (events, decisions,
focus trees, national spirits — the actual gameplay language).

* Triggers: `CTrigger*` 578, `CHas*` 139, `CIs*` 103
* Effects: `CEffect*` 526, `CAdd*` 79, `CSet*` 70, `CCreate*` 13
* Commands/console: `CCommand*` 443
* Scope/flow: `CAny*` 51, `CEvery*` 22, `CFor*` 7, `CCheck*` 40,
  `CVariable*` 19, `CTarget*` 57, `CNum*` 24, `CText*` 60
* Key anchors: `CEventScope`, `CEffectEntry<NSubsystem>`,
  `CTriggerEntry<NSubsystem>` — typed per game subsystem
* Decomp value: **highest** (drives all gameplay). Difficulty:
  **high** (queue S7; largest single subsystem).

### B. GUI toolkit — 718 classes (`analysis/subsystems/gui.txt`)

* `*Window` 94, `*View` (list/detail/etc.), `CLegacy*` observer glue 490,
  `CScrollbar`, `CToolTip`, `CTacticsListView<T>` templates, clickable
  items, list widgets
* Anchors: `CContainerWindow`, `CGuiObject`, `CToolTip`,
  `CLegacyButtonObserverGlue<NSubsystem>`
* Loads the game's `.gui`/`.gfx` files (queue S4). Value: high for the
  playability end-state; difficulty: medium-high.

### C. Clausewitz core / Pdx runtime — 485 classes (`analysis/subsystems/pdx_core.txt`)

* Parsing: `CReader`, `CToken`, `LexerToken` (queue S1 — foundation;
  grammar already empirically known, see README.md quirks 1–2)
* Data: `CString`, `CRef<T>`, `CFixedPoint`, `CModifier`,
  `CPdxModifier<…>`, `CPdxArray`, `CPdxEvent`
* Concurrency: `CTaskThread`, `CTaskThread2/3` (TBB job wrappers)
* Utility: `CPdxScoped*`, `CPdxStatic*`, `CPdxResource*`
* Value: **highest per class** (everything builds on it). Difficulty:
  medium (hot paths are optimized but small).

### D. HOI4 game-logic namespaces — 296 classes across ~30 namespaces (`analysis/subsystems/hoi4_game.txt`)

Top namespaces by class count: `NProject` 54, `NIndustrialOrganisation`
54, `NInternationalMarket` 39, `NDoctrines` 22, `NCareerProfile` 20,
`NAiNavalGoals` 12, `NRaids` 10, `NFactions` 9, `NAirSelectionUI` 7,
`NCombatLogView` 5, `NGameItem` 5, `NDebugMapMode` 4… plus combat
tactics, units, states (queue S5/S9+).

### E. Defines & static data — `analysis/defines_names.txt`

4,368 define names (`NAIACCESS_SCORE_*`, …), recovered completely from
registry-helper template instantiations. Queue S2 targets
`NDefines::CDefineRegistry*` to learn how they load from
`common/defines/` — this file is the cross-check oracle.

### F. Not yet bucketed (~700)

Misc `C*` classes without RTTI anchors (many plain structs and
non-polymorphic classes never appear in RTTI at all — they are only
visible after Ghidra auto-analysis; refine this map then).

## Missing pieces (blocked on Ghidra import)

* Function counts per subsystem (expect ~150k–300k total functions;
  RTTI names only ~1,010 text symbols).
* Class→vtable→member-function clusters (needs `_ZTV` + xrefs).
* Plain (non-RTTI) structs: database records, map types.

## Physical code layout (session 5, evidence: analysis/source_regions.txt)

The binary is linked in source-tree order: `hoi4/source/*` game logic
occupies 0x100000000–0x1023…, then the `clausewitz/*` engine libs up
to 0x102a…. Per-directory `.cpp` regions (files with ≥3 cpps
referenced; from 40,810 LEA refs to 1,092 source files):

```
0x10001-0x100b1  source (core game logic, 169 cpps)
0x100b1-0x100d0  source/ai/* (22+8+5 cpps, navy/theatre)
0x100d0-0x100d4  source/characters (17)
0x100e5-0x100f0  source/diplomacy (+factions)
0x100f1-0x10105  source/effects (12 cpps, 590 refs — biggest)
0x1010f-0x10119  source/geography (10)
0x1011b-0x1011f  source/international_market
0x10120-0x10122  source/operatives
0x10123-0x10127  source/peaceconference (9)
0x10128-0x10130  source/politics (16)
0x10133-0x10236  source/production (+lines, industrial_orgs)
0x1013a-0x10141  source/raids
0x1014a-0x1014e  source/special_projects/projects
0x10152-0x1015a  source/supply (10)
0x1015b-0x102a5  source/technology
0x10161-0x1016f  source/triggers (16 cpps, 311 refs)
0x1016f-0x10177  source/units (12)
0x1017e-0x10194  source/graphics (30)
0x101d1-0x10229  source/interfaces (70 cpps — UI)
0x1022a-0x10231  source/map_graphics
0x10254-0x1025d  clausewitzlib (29)
0x1025d-0x10275  clausewitzlib/graphics (49)
0x10277-0x10278  pdx_localize
0x10279-0x1027a  pdx_audio
0x10283-0x1028f  pdx_gfx
0x10299-0x1029a  pdx_pops_wrapper
0x1029aa-0x1029b9 pdx_parser (lexer 0x1029aa9e4+, parser 0x1029af848+,
                  pdx_script_concepts 0x1029b8b28, persistent 0x1029b9640)
0x1029c-0x102a1  pdx_core (18 cpps)
```

Use: any function address now gets a first-cut subsystem assignment
by range; exact per-function attribution needs BN's function table
(export via BN headless Python to CSV — do NOT paginate through MCP).

## Feeds the queue (PLAN.md §5)

S1 parser (`CReader`/`CToken`) → S2 defines → S4 gfx/gui loaders →
S5 database/common → S6 modifiers → S7 script VM (A) → S8 map →
S9+ simulation/netcode/audio. GUI (B) and game logic (D) follow their
queue slots.

## S9 — simulation tick (session 29, evidence: analysis/decomp/sim/S9_TICK_PIPELINE.md)

gamestate.cpp region (0x10069c893–0x1006d3cdc) decoded:

* **Clock**: CGameState+0x428 = HOUR counter (save member `date`,
  token 0x284A); epoch 0x29C55C0 = 0001-01-01 proleptic Gregorian —
  empirically confirmed on 36 real ironman saves.
* **TickHour (0x1006b8740)** → HourlyUpdate (0x1006ba7e0,
  `gamestate.hourly`), DailyUpdate (0x1006bba80, 7 phase tags),
  WeeklyUpdate (0x1006bfe90, Mondays: days%7==0), MonthlyUpdate
  (0x1006c0150), YearlyUpdate (0x1006c04d0); app vtable hooks
  +0x218/+0x220/+0x228/+0x230/+0x238/+0x240.
* **Drivers**: AdvanceDays(n) = 0x100719990 (n×0x18 TickHours);
  per-hour gameplay driver 0x100a6f9b0 (speed-gated, fn-ptr
  registered, MP lag-check).
* **Hourly phases** (engine's own timer tags): preHourlyUpdate →
  hourly_parallel → DoCountryHourlyUpdates → HourlyUpdateSerial →
  hourlyUpdateUnits → postHourlyUpdate → ai_update →
  ProcessDeferredTargetedDecisions.
* **Daily phases**: strategic air/navy/railway → state.daily_parallel
  → daily.strategic_region_update (weather) → daily.occupation_update
  → states.daily → tech_share.daily → country.daily_parallel →
  country.post_daily_parallel.
* Ported to Rust: `engine/crates/cw-sim` (clock + pipeline gates,
  12 tests incl. real-save fixtures); census wired into cw-engine.

## Session 30 additions

* **S9 per-element methods** (evidence: analysis/decomp/sim/
  S9_TICK_PIPELINE.md §8): CCountry::HourlyUpdate 0x10111d1f0;
  CArmy hourly = vtable+0x100 staggered (army+0x1c) mod 24;
  CStrategicRegion::DailyUpdate 0x1011954d0 (weather decay
  0x10233f220); CState::DailyUpdate 0x10117cae0;
  CCountry::PostDailyUpdate 0x101128eb0; CWeatherManager::
  HourlyUpdate 0x100ae3280 (seeded, _bDisabled, nInitPasses).
* **Scoped-variable grammar** (sub_1009300c0, scopedvariable.cpp):
  var:/temp_var:/token:/mtth:/mio:/sp:/constant:/bare via scope
  links; storage = name-keyed F32 members in country save blocks.
* **Focus data layer**: joint_focus = 3rd block kind (joint
  national focuses, CONGO_* cross-tree prereqs); @-constants used
  as values (cost = @tier1) — loader substitutes, parser stays
  engine-faithful (annotations skipped).
* **Event data layer**: events/ = top-level country_event /
  news_event / unit_leader_event / operative_leader_event /
  state_event blocks + add_namespace (6,470 events shipped).

## Session 32 additions

* **S9 weather subsystem COMPLETE** (evidence: analysis/decomp/sim/
  S9_WEATHER_AND_PHASE_BODIES.md): CWeatherManager object map; the hourly
  pass loop = rotating province batches (cursor +0x58, batch +0x2f0) +
  region batches; **CProvinceWeatherUpdateThreaded** (lambda execute
  0x100af1130 → leaf 0x100af0880 → generation core 0x100af0a60) with the
  PER-PROVINCE DAY-STAGGERED clock (date − idx×24), seeded noise hash
  (province id + idx + seed(+0x308)), temperature clamped to the period
  range + per-province adjustment, snow/mud accumulation bands;
  **CRegionWeatherUpdateThreaded** (0x100af1e50 → leaf 0x100aece30);
  the period lookup = **sub_100ae3a90** (first-match window scan at hour
  precision, "No weather period found for region …"); the phenomenon
  presence roll = sub_100aec0c0 (probability vs the SAME seeded hash);
  **CDayNightUpdateThreaded** (sub_100ae1f50 = sunrise/sunset by
  day-of-year). CStrategicRegion::DailyUpdate decay = per-node
  data_10342f738 × age (0x10233f220).
* **Country/state daily clusters identified**: 0x1006d0290/0x1006d0dd0 =
  CShipTypeCounter merge; 0x1006d1100–0x1006d1530 = SCountryIntelInstance
  merge + bucketed hash (0x1006d1720 rehash). CCountry::HourlyUpdate =
  write-locked, name-group + character updates; CState::DailyUpdate =
  the seeded periodic resistance tick (state+0x760 == day % cycle) +
  countdown timers + dynamic-modifier double-buffer swap.
* **Dated-history execution CLOSED** (evidence: analysis/decomp/history/
  DATED_BLOCK_EXECUTION.md): date-sorted child lists (AddChild 0x10071c1a0,
  sorted insert 0x10071c2c0); the executor = **CHistory::ExecuteHistory
  0x10071c5c0** firing entries in the half-open window (from, to] via
  [vptr+0x90]; called ONLY at game setup (gameapplication.cpp
  "Resetting game", sub_100614f90 — byte-scan: exactly 2 call sites);
  **no per-tick history pop exists** — the engine applies all dated
  blocks ≤ start date at campaign start.
* **Save F32 = 8-byte CFixedPoint** (evidence: analysis/decomp/save/
  F32_PAYLOAD_RESOLUTION.md): token 0x000D payload = plain i64 = value ×
  100,000; the old "6-byte + tail" model was a mis-framing (the i64's high
  u16 was read as a bare token); cw-parser corrected (width 8, scale 1e5),
  byte-perfect round-trip retained, stability/war_support/representatives
  oracles confirm the scale.
* **Save-side unit readers**: CAirWing::ReadMember = 0x100055c40 (the
  0x1000556f0 attribution corrected — that is the WRITER; dispatch =
  secondary vtable +0x20 → generic loop 0x1029b9370 → ReadMember thunk);
  CShip::ReadMember = 0x10094c280 (vtable 0x103237660). Full member tables
  in analysis/decomp/units/.

## Session 33 additions

* **S6 MODIFIER SYSTEM COMPLETE** (evidence: analysis/decomp/modifiers/
  S6_MODIFIER_SYSTEM.md + analysis/modifier_definitions_table.txt):
  the hardcoded definitions init = **sub_1007c3210** (modifier.cpp,
  652 `AddDefinition` calls through lazy-binding thunk 0x102a642e0 →
  GOT 0x1031c1748 → 0x1007bf900 — no direct E8s exist, which is why
  plain xref scanning never found it). ABI fully mapped:
  `AddDefinition(token, ModifierType, loc_key, display_flags,
  max_decimals, categories_mask, required_dlc)` against ctor 0x1007c0040
  and its accessors (+0x48 flags dword, +0x4c categories, +0x50 DLC,
  +0x54 type, +0x58 token, +0x5c decimals). ModifierType range 0–650;
  runtime definitions (sub_1007eb4b0, "invalid postfix"
  modifier.cpp:0x880) allocate from **0x28b + counter**. The fixed-point
  value read = 0x1029b75f0 → 0x1029bb600 (%lli + ≤5 fraction digits,
  scale 1e5). **Composed families** (<ideology>_drift, <slot>_cost_factor,
  production_speed_<building>_factor, sub-unit/trait/tactic/operation
  …) registered at DB-load time (hardcoded FNV lookups of composed
  names at 0x10016b660). Rust: **cw-modifier** crate (652-entry embedded
  registry, ModifierSet semantics, static-modifier DB with the 50-name
  builtin cache + valid_relation_trigger, ComposedFamilies,
  case-insensitive fallback) — all differentials green; shipped-data
  honesty ledger: command_power (154 uses) is NOT in the engine
  registry (dead/legacy), `army_org_Factor` ships (case-insensitivity
  is load-bearing), `modifier = {}` inside ai_will_do is script-VM.
* **S8 MAP FORMATS COMPLETE (data layer)** (evidence: analysis/decomp/
  map/S8_MAP_FORMATS.md): **cw-map** crate — 24-bit BMP reader,
  definition.csv province table, the provinces.bmp contiguity graph
  (39,554 direct edges; 11.5M-pixel census: ZERO unknown colors, all
  13,382 provinces own pixels), adjacencies.csv (242 strait/canal rows,
  only 2 also bitmap-contiguous), railways.txt = **PROVINCE CHAINS**
  (900 rows, 99.8% of consecutive pairs bitmap-adjacent — format
  discovery: the numbers are ids, not pixels), default.map,
  weatherpositions, colors, adjacency_rules (9 rules), ambient/seasons/
  unitstacks censuses. **FORMAT DISCOVERY: the shipped provinces.bmp has
  NO black border lines** (id 0 owns zero pixels) — adjacency is pure
  direct contact. 193 of 10,122 land provinces are islands with no
  land neighbor (1.9% — shipped ground truth).
* **S9 weather define-mapping RESOLVED**: the weather manager's
  "+0x138/+0x280/+0x228 offsets" question from session 29 maps to
  **common/weather.txt** (not Lua defines): the temperature bands
  (weather_extreme_cold … weather_extreme_hot), ground-snow intensity
  bands, mud water-gain/dryout, and the per-province TERRAIN
  adjustments (temperature in °C, phenomena in probability deltas) —
  ported as cw-world::WeatherConfig with 3 differentials (terrain
  names cross-check against common/terrain; static-modifier band ids
  cross-check against the S6 builtin cache).
* Cross-crate differentials now span subsystems: weather.txt terrain
  names ↔ terrain DB; weather.txt bands ↔ S6 static-modifier builtins;
  modifier composed families ↔ ideologies/idea_tags/buildings/units/
  resources/technology_tags/unit_leader/combat_tactics/operations.

## Session 34 additions (S5/S7/S9 completion pass)

* **S9 WEATHER GENERATION COMPLETE** (evidence:
  analysis/decomp/sim/S9_WEATHER_GENERATION.md): the full
  deterministic model ported (`cw-world::weather_gen`). Seeded hash
  verbatim (logical shifts; dice [0,1e5); quantized noise units);
  staggered clock = passes-remaining (0 steady, init pre-warm
  backward); sub_100af1640 = the MODIFIER-recompute pass (S6
  bridge via temperature/ground-snow static-modifier bands);
  window `between` D.M string-parsed with end-day-23:00 ends;
  leap Feb 29 uncovered (engine quirk, ported); region dice with
  warmth/terrain-composition scaling + arctic hysteresis +
  min-of-two-dice durations. Corrected: data_10342f738 =
  NNavy.DOMINANCE_DAILY_GAIN_FACTOR (region+0xe0 decay is NAVAL
  dominance, not weather).
* **DEFINE MAP**: analysis/define_targets.txt — all 4,368 Lua
  defines → storage globals (name ↔ data_ address), offline
  script analysis/scripts/extract_define_targets.py.
* **S5 typed readers** (`cw-world::typed`): ideas/idea_categories/
  technologies/buildings semantic views with referential-integrity
  differentials (573 techs zero-dangling, S6 composed families
  resolve for every building; non-modifier member classes
  characterized: xp_*, sub_tech_index, sp_* runtime family).
* **S7 world trigger evaluator** (`cw-world::triggers`): census
  top-30 triggers evaluated against the loaded world (identity,
  wars mirrored, factions, subjects via overlord's set_autonomy,
  state ownership, focus/tech/idea/flag/leader/variables) +
  scripted-trigger inlining (875 definitions) + scope keys +
  wrapper triggers + if-chains; 6,403 shipped idea gates ~97%
  resolved, residue characterized. Executor gains the relation
  effects (declare_war_on, factions, puppet/set_autonomy,
  swap_ideas, add_popularity, add_dynamic_modifier,
  set_global_flag, set_cosmetic_tag).

## Session 35 additions (S9 movement architecture + S7 top effects)

* **S9 movement**: CGameState::HourlyUpdate fully mapped
  (sub_1006c0ed0 — evidence: analysis/decomp/sim/
  S9_UNITS_MOVEMENT.md): hourlyUpdateUnits = CCountry::UpdateUnits
  (army vtable+0xe0 hourly, serial) then the ARMIES parallel-for
  with (army_id+1)%24 == hour stagger (army vtable+0x100 =
  daily). CCreateUnitEffect::Execute fully decompiled: the
  EVENT-SCOPE RNG (counter+seed cascade), FindBestLocation dice,
  division alloc/parse/register chain, the fake-unit fallback.
* **S7 top effects**: create_unit / add_building_construction /
  add_equipment_to_stockpile ported as data-model effects; full
  shipped-data sweeps — 2,111 create_unit (division strings parse,
  template refs resolve vs the 621-name global definition space;
  only Paradox's 6 debug-file dangling refs remain, engine-
  tolerated), 4,629 buildings (zero unresolved), 1,349 equipment
  (zero beyond the characterized designer-variant/var:/legacy
  classes). S5 gains the equipment catalog view.

## Session 36 additions (S9 CArmy + S7 scopes + S5 decisions)

* **S9**: CArmy identified ("5CArmy", vtable 0x1031cef90, dual
  CSupplyConsumer/COrdersGroupMember) — the HOI4 division.
  CArmy::HourlyUpdate (sub_100086300) + DailyUpdate (sub_100080f00)
  + the division-transfer step (sub_100075e80) decompiled; ctor
  fields resolved via the define map (SUPPLY_GRACE,
  FUEL_PENALTY_START_RATIO, XP_GAIN_PER_OVERRUN_UNIT).
* **S7**: state-scope trigger blocks (numeric keys), ROOT/THIS,
  any_neighbor_country/any_enemy_country/any_owned_state
  iterators, has_allowed_idea_with_traits (slot-count via the S5
  idea catalog), num_of_military_factories, date. The idea-gate
  residue: 160 → 31 uses (99.5% of the shipped gate surface
  resolves); the decision-gate differential runs the evaluator
  over the 540 direct-tag gates.
* **S5**: decisions view — 3,759 decisions / 519 categories with
  the category-catalog cross-check; equipment census (308 defs).

## Session 37 additions (S9 phase map complete + the S7 event surface)

* **S9 COMPLETE at the phase-map level**: the ai_update phase
  body decompiled (sub_1006c2af0: the "Short Task" scheduling +
  spin-wait) and ProcessAIHourlyUpdate identified (sub_1006c3160:
  two tbb stages over CCountryAI*). Every phase of the
  hourly/daily/weekly/monthly/yearly pipelines now has its
  dispatch decompiled or its worker named. The transfer's unit
  aggregation + the unit-container protocol (+0xb0) closed.
  Next-depth queue: the CCountryAI desire/execute stages.
* **S7 event surface measured**: the grammar-correct sweep over
  all 121 event files — 11,253 events, 16,628 leaf trigger uses,
  96.3% resolve; the residue characterized by class (runtime
  sim-state, scope iterators, character scopes, diplomacy,
  from.from chains). The FROM scope link plumbed into TriggerCtx.

## Session 38 additions (S7 event residue batch)

* The event-layer surface: 621 → 392 unknown uses (97.6% resolves).
  New evaluator triggers: any_country, capital_scope,
  is_puppet/is_puppet_of, has_country_leader_ideology,
  num_of_controlled_states, has_manpower, has_political_power,
  is_owned_by, is_controlled_by_root_or_subject, is_on_continent,
  is_coastal, overlord, and the ideology-popularity comparison
  keys (democratic/communism/fascism/neutrality — 86 uses).
* The CIsMajorTrigger decompile trail: vtable 0x1032da300; the
  tooltip generator + CTrigger::GetCountryFromScope
  (trigger.cpp:0x355, the scope-source bitmask at +0x24) +
  SetScopeFromContext documented; the criterion body still open.
* Remaining event residue classes: dynamic/civil-war tags,
  character-name scopes, from.from chains, state-scope
  owner/controller, and the runtime sim/combat/diplomacy layer.

## Session 39 additions (AI dispatch layer opened)

* The trigger VM's evaluation architecture pinned: the entry's
  sub-trigger list evaluates via vtable+0xa0; GetCountryFromScope
  (trigger.cpp:0x355) resolves the scope-source bitmask
  (trigger+0x24).
* The AI dispatch chain mapped: ProcessAIHourlyUpdate's two stages
  = CCountryAI vtable +0x90/+0x98 → the CStrategicAI sub-object
  (+0xac0) dispatching via +0x68's vtable +0x10/+0x18
  (ai/ai_country.cpp identified). CCountryAI vtable 0x103245570;
  strategy surface: GetStrategy/GetStrategyAI/GetIrrationality/
  GetStrategyValue.

## Session 40 additions (the strategic AI master map)

* CStrategicAI::UpdateStrategy decompiled (ai_strategy.cpp:0x1d2):
  110 STRATEGIC_DATA_TYPES desire-commit protocol (vtable+0x20
  AddStrategicData with per-type delta buffers), the inline
  UpdateFocusWeights stage, 26 named update passes, the desire
  structures, and the CStrategicAIOperative sub-object. The AI
  subsystem now has tick-pipeline-depth mapping; the pass bodies
  are the next-depth queue.

## Session 41 additions (AI stage bodies + module inventory)

* CStrategicAI::UpdateFocusWeights decompiled: the per-focus
  ai_will_do evaluation into the 9-slot weight accumulator — the
  AI's focus-choice layer consumes the S7 script surface.
* CreateTechStrategies decompiled: per-tech ai_will_do with the
  parent-tech gate into _StrategyData[STRATEGY_RESEARCH_TECH].
* The AI module inventory: 9 focus flavors, 5 strategy passes,
  22 module files — the full AI subsystem map.

## Session 42 additions (the focus-gate surface)

* The 4th gate family: 8,790 focus-tree gate blocks (all 63
  trees) evaluated — ~80% resolve. Evaluator gains: the
  country-form state-control triggers (state-id values), the
  num_of_factories family, and the any/all state + country
  iterator family.
* The residue is the live-sim frontier: capitulation, civil war,
  power balance, surrender, tension, resistance — runtime values
  by design; each an identified subsystem.

## Session 46-47 additions (focus/event/research/production runtime + the save writer)

The four gameplay-runtime layers now run in Rust (cw-world/src/runtime.rs, driven by
HistoryRunner.tick_day), each ported from its session-46/47 decompile:

* **Focus execution** — nationalfocus.daily (sub_1012d69e0): progress +1 day/day,
  cost = script cost × FOCUS_POINT_DAYS(7), available-gate → paused, idle bank ≤ 10,
  completion = AddCompletedFocus + completion_reward via CEffectList::Execute +
  bypass-instant completion; AI selection per-tree + tree-referenced shared blocks,
  ai_will_do-scored. Evidence: analysis/decomp/focus/FOCUS_EXECUTION.md.
* **Event firing** — AddEventsToFire (0x1005c1f90) every EVENT_PROCESS_OFFSET(20) days:
  MTTH verbatim (mean = add + mean×factor per passing modifier → ppm = clamp(20×1e6/mean,
  1, 1e6)), dice%1e6 roll on the per-country event-scope RNG (counter×0xb5297a4d cascade;
  final SIMD tail UNPINNED — deterministic, not engine-bit-identical); PerformEvent
  (0x1005c0ba0): immediate + ai_chance-weighted dice%100 option walk + fire_only_once
  registry + days=N queue with next-day flush. Evidence: analysis/decomp/events/EVENT_FIRING.md.
* **Research** — tech.daily (sub_1015c1a10): daily = max(0.1, (1+Σbonuses)/(1+penalty)),
  completion at 110 × research_cost (100% empirical law), the empty-slot bank (30 cap,
  withdrawal head start), AI pick via ai_will_do + the leads_to parent map.
  Evidence: analysis/decomp/research/RESEARCH_DAILY_MATH.md.
* **Production** — production.daily_serial (sub_10137f050/sub_10133f730): military lines,
  efficiency ∈ [0.10, 0.50] +0.01/day, speed = 3.5 × factories × avg_eff, units =
  speed/build_cost_ic, stockpile banking; line creation = documented model choice (the AI
  driver is untraced). Evidence: analysis/decomp/production/PRODUCTION_LINE_MATH.md.
* **Save writer** — cw-parser::binary::Builder (the write side; token keys / QUOTED string
  keys; CFixedPoint) + cw-world::save (state → HOI4 save + read-back inverse; the empirical
  save schema: focus/technology/politics/production member shapes, the canonical top-level
  order, checksum LAST). Ironman byte-perfect round-trip retained.

## Session 48 additions (the honest-gap closure)

The executor's evaluator is now peer-aware: eval_one_ro (read-only core) +
per-day Arc peer snapshots in ExecConfig — tag-scope blocks, any_country/
any_other_country/any_enemy_country iterators and ROOT/THIS/PREV links evaluate
against the peer states; the setup paths use incremental (entry-order) peers.
World::fixup_relations derives overlord/defensive_wars/leader_traits/navy_size
each day. The trigger family grew (has_country_leader both forms, check_variable,
has_idea_with_trait via the common/ideas index, state-scope blocks + the
state-facts snapshot, sibling if/else_if chains), the effect family grew
(state-scope iterators with limit gates + ambient routing, timed ideas with
expiry, set_major, promote/retire_character), and the CONSTRUCTION runtime
completes buildings into the world's states daily. The save writer gained the
equipment-instance registry + the stockpile round-trip. The measured residue is
each a named subsystem: special projects/mastery, equipment variants, railways,
opinion modifiers, tooltips.

## Session 51 additions — LAND COMBAT (the M3 war core, evidence: analysis/decomp/combat/LAND_COMBAT_ROUND.md)

The land-combat subsystem's physical layout is mapped end-to-end:
combat.cpp 0x1000fce82+ (CCombat base), combatland.cpp 0x1001047e9+
(CLandCombat/CLandCombatant), combatmanager.cpp 0x100126f73+
(CCombatManager), combattactics.cpp 0x10012bd25+ (CCombatTactic).
The hourly round chain is instruction-pinned:
CLandCombat vtable+0x58 (0x1031d2e20 slots) → CCombat::Update
(sub_1000fe800: per-division CalculateActiveUnitStats via division
vtable+0x100, then both combatants' UpdateHourly) → CCombat::Round
(sub_1000ff4a0: the +0xb8 stat pass = sub_100103e00 (518 bb:
frontage shares, bombardment, reinforce rates, recon/fort/river/
weather/CAS/trait-composed stat collection, the 1e5 fixed-point
throughout), then the +0xa0 damage pass = sub_10010afc0 (Fisher-Yates
target shuffle + per-division hits), then +0x78 (XP/equipment) and
+0x108). The per-hit law (sub_100108e00): raw = attack ×
(tactic+1) × share × defender-mix; hits = whole + Bernoulli(frac);
armor bands via the data_10342d738 table. THE COMBAT RNG = the same
seeded cascade as events and weather (0xb5297a4d+seed → 0x68e31da4 →
0x1b56c4e9 → 0x92d68ca2), seeded by the source-line hash
(sub_1025a9b90("combatland.cpp", line)). Tactic selection
(sub_10010d720): per-tactic allow-trigger evaluation (the S7
evaluator!) + weights with leader-preferred/counter multipliers (the
S6 tactic_* composed families). Manager: CreateCombat =
sub_100127c00 ("DONT CALL THIS FOR NAVIES" assert); CLandCombat
removal = sub_1001112e0; save-side ReadMember = sub_1000a4790
(combatant refs resolve through CGameState::GetCombat). Remaining:
the manager's hourly iteration body, the round tail slots (+0xc0/
+0xc8/+0x108), the side-aggregate bodies — then the cw-combat crate.
