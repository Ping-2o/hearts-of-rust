//! The day-tick history executor (M2): drives a world's timed
//! history blocks with the game clock, day by day.
//!
//! Engine contract (evidence): a country history file's date-keyed
//! blocks (`1939.1.1 = {…}`) are timed entries — the engine applies
//! their effects when the game date reaches them (the observable
//! behavior: a 1936-start campaign that reaches 1939.1.1 shows the
//! 1939 block effects; the 1939 bookmark executes every block ≤
//! its date at setup, which is the differential the bulk
//! fast-forward `execute_history` models). The scheduling
//! mechanism was located end-to-end (CHistoryEntry::ReadMember
//! enqueues change objects, session 23), but the exact tick phase
//! that pops per-date entries is NOT yet instruction-verified —
//! this module fires a date's blocks on that date and asserts the
//! end state equals the bulk fast-forward (the self-differential in
//! tests/world.rs), which is the behavior the original game
//! exhibits.
//!
//! Ordering within a date is file order (`dated_blocks` keeps it);
//! countries are iterated in tag order (BN mapping of the engine's
//! per-country scheduling order is still open).

use crate::exec::{dated_blocks, exec_dated_block, execute_setup, ExecConfig};
use crate::runtime::SimRuntime;
use crate::{text_doc, CountryState, Error, GameDate, World};
use cw_parser::model::Doc;
use std::collections::{BTreeMap, BTreeSet};

/// One country's parsed history: its doc + date-indexed blocks.
struct CountryHistory {
    doc: Doc,
    /// date → block container indices (file order).
    dated: BTreeMap<GameDate, Vec<u32>>,
}

/// Incremental executor over a loaded [`World`]: runs the top-level
/// setup once, then advances the game date day by day, firing each
/// country's date-keyed blocks as the clock reaches them.
pub struct HistoryRunner<'a> {
    world: &'a mut World,
    cfg: ExecConfig,
    histories: BTreeMap<String, CountryHistory>,
    /// The focus/event runtime (session 46: nationalfocus.daily +
    /// the event MTTH roll), ticked after the dated blocks.
    pub sim: SimRuntime,
    /// Whether [`tick_day`] also runs the focus/event runtime pass
    /// (default true). The dated-block SELF-DIFFERENTIAL disables it
    /// — it asserts the pure dated-block law against the bulk
    /// fast-forward, which does not run the runtime.
    pub sim_enabled: bool,
}

impl<'a> HistoryRunner<'a> {
    /// Parse every country's history doc once (the runner keeps them
    /// for the whole run). The focus/event runtime loads with it
    /// (campaign seed 0 = deterministic).
    pub fn new(world: &'a mut World, cfg: &ExecConfig) -> Result<Self, Error> {
        Self::with_seed(world, cfg, 0)
    }

    /// Same with an explicit campaign seed (the save's
    /// `game_unique_seed` analog — seeds the per-country event RNGs).
    pub fn with_seed(world: &'a mut World, cfg: &ExecConfig, seed: i64) -> Result<Self, Error> {
        world.ensure_sim_loaded()?;
        let dir = world.game_dir.join("history/countries");
        let mut cfg = cfg.clone();
        cfg.focus_db = Some(world.focus_db.clone());
        cfg.event_db = Some(world.event_db.clone());
        let existing: Vec<(String, std::path::PathBuf)> = world
            .countries
            .iter()
            .filter_map(|(t, c)| {
                let path = dir.join(format!("{t} - {}.txt", c.name));
                path.exists().then(|| (t.clone(), path))
            })
            .collect();
        let paths: Vec<std::path::PathBuf> = existing.iter().map(|(_, p)| p.clone()).collect();
        let parsed = crate::par_map_indexed(&paths, |_i, path| -> Result<CountryHistory, Error> {
            let doc = text_doc(path)?;
            let dated: BTreeMap<GameDate, Vec<u32>> = dated_blocks(&doc)
                .into_iter()
                .fold(BTreeMap::new(), |mut m, (d, idx)| {
                    m.entry(d).or_default().push(idx);
                    m
                });
            Ok(CountryHistory { doc, dated })
        })?;
        let mut histories = BTreeMap::new();
        for ((tag, _), hist) in existing.into_iter().zip(parsed.into_iter()) {
            histories.insert(tag, hist);
        }
        // thread the world's tag registry (country_exists in the
        // state-local trigger evaluator)
        cfg.known_tags = world.tags.keys().cloned().collect();
        let sim = SimRuntime::new(world, &cfg, seed)?;
        Ok(HistoryRunner { world, cfg, histories, sim, sim_enabled: true })
    }

    /// Read one country's executed state through the runner (the
    /// runner holds the world borrow — tests and drivers inspect
    /// state mid-run through this).
    pub fn country(&self, tag: &str) -> Option<&crate::CountryState> {
        self.world.countries.get(tag)?.state.as_ref()
    }

    /// The top-level setup at the bookmark date, PLUS the blocks
    /// dated exactly on it (the engine applies same-day entries at
    /// setup — e.g. GRE/TUR's `1936.1.1 = {…}`; the bulk
    /// fast-forward fires everything `<= start_date`, which the
    /// self-differential test asserts equals this path).
    pub fn run_setup(&mut self) -> usize {
        let mut cfg = self.cfg.clone();
        cfg.current_date = Some(cfg.start_date);
        let mut n = 0usize;
        let tags: Vec<String> = self.histories.keys().cloned().collect();
        // the static 1936 state ownership (owns_state in the
        // state-local evaluator)
        let mut owned: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        for (id, s) in &self.world.states {
            if let Some(tag) = &s.owner {
                owned.entry(tag.clone()).or_default().insert(*id);
            }
        }
        // the state-facts snapshot (state-scope triggers) — the
        // 1936 buildings/cores
        let facts = crate::exec::StateFacts {
            buildings: self
                .world
                .states
                .iter()
                .map(|(id, s)| (*id, s.buildings.clone()))
                .collect(),
            cores: self
                .world
                .states
                .iter()
                .map(|(id, s)| (*id, s.cores.clone()))
                .collect(),
        };
        cfg.state_facts = Some(std::sync::Arc::new(facts));
        // cross-references resolve in entry order (the engine's
        // CHistory::ExecuteHistory applies entries in order —
        // later countries see earlier ones' setup)
        let mut peers: BTreeMap<String, CountryState> = BTreeMap::new();
        for tag in tags {
            let h = &self.histories[&tag];
            let mut st = execute_setup(&h.doc, &cfg);
            st.tag = tag.clone(); // S7 identity triggers (original_tag/tag)
            st.owned_states = owned.get(&tag).cloned().unwrap_or_default();
            if let Some(blocks) = h.dated.get(&cfg.start_date) {
                for &idx in blocks {
                    exec_dated_block(&mut st, &h.doc, idx, &cfg);
                }
            }
            // the peer snapshot grows incrementally (later countries
            // see earlier ones)
            peers.insert(tag.clone(), st.clone());
            cfg.peers = Some(std::sync::Arc::new(peers.clone()));
            self.world.countries.get_mut(&tag).unwrap().state = Some(st);
            n += 1;
        }
        // the relation/leader fixup (overlord / defensive wars /
        // leader traits) — the same pass as the bulk path
        self.world.fixup_relations();
        n
    }

    /// Fire every country's dated blocks for exactly `date` (the
    /// incremental step; [`tick_to`] drives it day by day), then run
    /// the focus/event runtime passes for the day. Returns the
    /// number of history blocks fired.
    pub fn tick_day(&mut self, date: GameDate) -> usize {
        let cfg = &self.cfg;
        let mut fired = 0usize;
        let tags: Vec<String> = self.histories.keys().cloned().collect();
        for tag in tags {
            let Some(h) = self.histories.get(&tag) else { continue };
            let Some(blocks) = h.dated.get(&date) else { continue };
            let mut st = self.world.countries[&tag].state.clone().unwrap_or_default();
            for &idx in blocks {
                exec_dated_block(&mut st, &h.doc, idx, cfg);
            }
            fired += blocks.len();
            self.world.countries.get_mut(&tag).unwrap().state = Some(st);
        }
        // relations may have changed via the dated blocks/rewards —
        // the fixup runs every day regardless of the sim toggle
        // (its reverse indexes are pure derived state)
        self.world.fixup_relations();
        // the session-46 runtime: nationalfocus.daily + the event
        // MTTH roll + the queued-event flush, per country
        if self.sim_enabled {
            self.cfg.peers = self.sim.cfg.peers.clone();
            self.sim.cfg.current_date = Some(date);
            SimRuntime::tick_day(&mut self.sim, self.world, date);
        }
        fired
    }

    /// Advance from `cfg.start_date` (exclusive) to `end`
    /// (inclusive), one day at a time, firing every dated block
    /// whose date the clock reaches. Returns `(days_ticked,
    /// blocks_fired)`.
    pub fn tick_to(&mut self, end: GameDate) -> (u64, usize) {
        let start = self.cfg.start_date;
        let s = cw_sim::days_from_civil(start.y, start.m, start.d);
        let e = cw_sim::days_from_civil(end.y, end.m, end.d);
        let mut fired = 0usize;
        for day in (s + 1)..=e {
            let (y, m, d) = cw_sim::civil_from_days(day);
            fired += self.tick_day(GameDate { y, m, d });
        }
        ((e - s).max(0) as u64, fired)
    }
}
