# THE ROADMAP TO A PLAYABLE GAME — what remains on the rewritten engine

The definitive next-sessions work list. State as of session 50: the engine
loads the ENTIRE real game, executes history to concrete 1936/1939 start
states, runs the deterministic day-tick (focus execution, event firing,
research, production, construction, weather), and writes/reads saves
round-trip. **What follows is everything between us and "a human can play
a campaign."** Companion docs: `RUST_INVENTORY.md` (what exists),
`analysis/inject/EXPERIMENT.md` (the measured cost table).

---

## THE PLAYABILITY MILESTONES

| Milestone | What the player can do | Blocking subsystems |
|---|---|---|
| **M3 — headless war** (no player) | the world fights WW2 by itself; wars resolve | combat (land/naval/air), fronts/orders, supply, capitulation, war AI |
| **M4 — minimal interactive** | pick a country, see the map, pause/speed, click states/provinces | the GUI shell + map renderer |
| **M5 — the management loop** | focuses, research, production, construction, decisions, events via UI | the GUI views (mostly thin layers over the existing runtime) |
| **M6 — command the war** | move divisions, draw fronts, battle plans, air/naval orders | the orders layer + unit movement + combat UI |
| **M7 — the long game** | diplomacy, trade, peace conferences, achievements-grade polish | diplomacy depth, economy, peace conference, occupation |

M3 and M4 are independent — run the GUI in parallel with the war layer.

---

## 1. COMBAT & WAR EXECUTION (the biggest sim gap — M3's core)

Nothing of war *execution* is ported yet (wars declare; they don't fight).

### 1a. Land combat
* **Decompile first** (evidence exists but not opened): the combat loop
  classes — save schema anchors: `combat = { land_combat = {…} × N,
  naval_combat = {…} }` (per-battle containers), `combat_data_entry`
  (×1164 in the reference save), `front_index`/`order_index`/`land_combat_id`
  counters. Session-36 decompiled `CArmy::HourlyUpdate` (combat bookkeeping,
  **division destruction at strength ≤ 0x63**, transfer steps) — that's the
  frame; the battle resolution itself (rounds, damage dice, combat width,
  tactics — `tactic_<tactic>_preferred_weight` modifiers exist in the S6
  composed families) is unopened.
* **Port**: the battle object model, per-hour combat rounds (it lives in
  the hourly tick — probably `hourly_parallel`-adjacent; the profiler
  showed no combat ScopedTimers, so locate via `sample` on a warring
  session or hook the battle-array walk).
* Estimated: **4–7 sessions** (2–3 decompile, 2–4 port + oracles). Oracle:
  replay a real save's war (the 1946 Ironman has 5 land_combat instances!)
  and reproduce its casualties.

### 1b. Fronts & orders (the player's war surface — M6's core)
* `order_index`/`front_index` in saves; the front data model (fronts,
  front segments, orders) — completely unopened.
* Unit MOVEMENT: the S9 queue item from session 36 — the path/segment
  model (`sub_101718960` aggregation), `CArmy` transfer steps
  (`sub_100075e80`, XP math), division positions (we already compute
  start-deployment state from OOB locations).
* Estimated: **3–5 sessions**.

### 1c. Air & naval warfare
* Air: `strategic_air` containers per country in saves; air wings exist
  as data (511 wings loaded); missions/air superiority unopened. The
  air_manager measured 16ms/tick in 1946 — worth it.
* Naval: fleets/task forces/ships are data; naval combat resolution +
  patrols + convoys (convoy raiding hooks the convoy counts we track).
* Estimated: **3–5 sessions** combined.

### 1d. War resolution: capitulation, peace conferences
* Capitulation/surrender machinery (we know `has_capitulated` flips only
  in-play; the surrender_progress machinery exists as trigger surface),
  `peace_conference` save containers, wargoals (we track declarations).
* Estimated: **2–4 sessions**.

## 2. SUPPLY & LOGISTICS (war's circulatory system)

* Data layer DONE (supply areas, nodes, railways). Missing: the supply
  SIMULATION — flow from capitals, attrition, fuel (fuel_status containers
  in saves), the `supply_system_2` member. `logistics.postdailythreaded`
  measured 0.9ms/tick in 1946 — small but a war-feel dependency.
* Estimated: **2–3 sessions**.

## 3. THE AI (the measured 61% — do it WITH the port, not before)

* We HAVE: focus selection (ai_will_do), tech strategies (the pick),
  production line assignment (the model-choice driver), the CStrategicAI
  dispatch + UpdateStrategy + UpdateFocusWeights + CreateTechStrategies
  DECOMPILED (sessions 39–41), the 26 pass bodies enumerated, the module
  inventory (35 files) named.
* Missing: the pass BODIES (desire recompute for each STRATEGIC_DATA_TYPE,
  front/equipment/template-design AI, the diplomatic AI), the AI's army
  management (orders), and our own data-oriented layout (this is where the
  port BEATS the original rather than matching it).
* Estimated: **5–10 sessions**, interleavable with GUI work.

## 4. GUI (M4/M5 — the stated next stage)

* **The shell**: window, game clock, pause/speed control, save/load
  menu (all state exists and round-trips).
* **The map**: render `provinces.bmp` (we have the full color→province
  graph + the adjacency), pan/zoom, province hover/select via the pixel
  graph (O(1) — no polygon math needed for v1), state/country overlays
  from our state model.
* **The views** (thin layers over existing runtime): country view
  (politics/popularities/stability — all fields exist), focus tree
  (pick/progress/available gates — evaluator ready), research slots,
  production lines, construction, decisions, event popups (the event
  runtime + option picking ready).
* Tech choice: reuse the existing `hoi4gui` (egui) shell or graduate to
  a map-capable stack (bevy_reticulum or raw wgpu). Estimated: **6–12
  sessions** to M5 quality.

## 5. ECONOMY & DIPLOMACY DEPTH (M7)

* Trade/market (opinions, resource trade — the `equipment_market`,
  trade-route counters in saves), economy resources flow, construction
  queue UI semantics, occupation/resistance simulation (the seeded
  resistance tick is DECOMPILED — session 29 — needs the occupied-state
  layer), collaboration, intel (the merge consumers measured).
* Estimated: **4–8 sessions** for M7-grade depth.

## 6. PORT HYGIENE (small, parallel, from the ledger)

* The named residue subsystems: special projects/mastery (GD), equipment
  variants/designer, railways, opinion modifiers, the 4 minor trigger
  families.
* Save writer v4: the equipment-instance TYPE table, units in saves
  (division templates serialize — we have the readers), pending_events.
* Profiler v3: combat-phase hooks (no ScopedTimer there), the 187M
  unnamed family classification, inlined-timer coverage.
* The fidelity unlock (once the GUI runs): `EVENT_PROCESS_OFFSET 20→1`,
  exact MTTH, daily AI weights — **config changes on OUR engine**; test
  what breaks (this is our chance to be BETTER, not just equal).

---

## RECOMMENDED SESSION ORDER (the critical path)

1. **Land combat decompile batch** (1a decompile half) — the biggest
   unknown; everything war-related depends on it.
2. **GUI shell + map** (M4) — start in parallel; the state model is
   ready and this de-risks the biggest visible deliverable.
3. **Land combat port + fronts/orders** (1a/1b port halves) — M3 lands.
4. **AI pass bodies** — interleaved with 3 (the AI drives the war).
5. **Supply** (2), then **air/naval** (1c), then **capitulation** (1d).
6. **GUI views** (4) — continuous alongside 3–5.
7. **Economy/diplomacy depth** (5) + hygiene (6) + the fidelity unlock.

**Rough totals to M3 (headless war): ~10–15 sessions. To M4 (interactive):
+6–10. To M6 (command a war yourself): ~25–40 sessions cumulative.**

## THE STRATEGIC BETS ALREADY WON

* The save format, script VM, and data layer — the classic failure points
  of engine rewrites — are DONE and differentially verified.
* The live profiler gives ground truth for every subsystem decision from
  here on (the AI's 61%, the gates' 17%, the healthy main pipeline).
* Our engine is already deterministic + testable (125 tests) — every new
  subsystem lands with oracles the original can't have.
