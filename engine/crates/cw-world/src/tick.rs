//! The day-tick & hourly history executor (M2 / M1 live clock): drives a
//! world's timed history blocks and focus/research/production/event runtime
//! with the game clock, hour by hour or day by day.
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

use crate::commands::{execute_command, PendingEvent, PlayerCommand, TickOutcome};
use crate::exec::{dated_blocks, exec_dated_block, execute_setup, ExecConfig};
use crate::runtime::{DayTickReport, SimRuntime};
use crate::save::SandboxSnapshot;
use crate::{text_doc, CountryState, Error, GameDate, World};
use cw_parser::model::Doc;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Deref, DerefMut};
use std::path::Path;

/// One country's parsed history: its doc + date-indexed blocks.
struct CountryHistory {
    doc: Doc,
    /// date → block container indices (file order).
    dated: BTreeMap<GameDate, Vec<u32>>,
}

/// Persistent simulation runner state decoupled from `&mut World` so long-lived
/// shells (such as `cw-gui::MapView`) can hold both `World` and the runner
/// without recreating `SimRuntime` or reparsing history files on every tick.
pub struct HistoryRunnerState {
    pub cfg: ExecConfig,
    histories: BTreeMap<String, CountryHistory>,
    /// The focus/event runtime (session 46: nationalfocus.daily +
    /// the event MTTH roll), ticked after the dated blocks.
    pub sim: SimRuntime,
    /// Whether [`tick_day`] also runs the focus/event runtime pass
    /// (default true). The dated-block SELF-DIFFERENTIAL disables it
    /// — it asserts the pure dated-block law against the bulk
    /// fast-forward, which does not run the runtime.
    pub sim_enabled: bool,
    /// Human-controlled country tag (when `Some`, AI auto-pickers skip this
    /// tag and its triggered non-hidden events push into [`pending_events`]).
    pub player_tag: Option<String>,
    /// Per-country decision runtime timers, cooldowns, and `fire_only_once` flags.
    pub decisions_rt: HashMap<String, crate::decisions_rt::DecisionRuntimeState>,
    /// Player-facing event popups waiting for [`PlayerCommand::ChooseEventOption`].
    pub pending_events: Vec<PendingEvent>,
    /// Current campaign calendar date.
    pub date: GameDate,
    /// Current hour of day (`0..=23`).
    pub hour: u8,
    /// Whether top-level setup has been applied.
    pub setup_done: bool,
}

impl HistoryRunnerState {
    /// Parse every country's history doc once and construct the runtime
    /// (campaign seed 0 = deterministic).
    pub fn new(world: &mut World, cfg: &ExecConfig) -> Result<Self, Error> {
        Self::with_seed(world, cfg, 0)
    }

    /// Same with an explicit campaign seed (`game_unique_seed` analog).
    pub fn with_seed(world: &mut World, cfg: &ExecConfig, seed: i64) -> Result<Self, Error> {
        world.ensure_sim_loaded()?;
        let mut cfg = cfg.clone();
        cfg.focus_db = Some(world.focus_db.clone());
        cfg.event_db = Some(world.event_db.clone());
        let mut histories = BTreeMap::new();
        if !world.game_dir.as_os_str().is_empty() {
            let dir = world.game_dir.join("history/countries");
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
            for ((tag, _), hist) in existing.into_iter().zip(parsed.into_iter()) {
                histories.insert(tag, hist);
            }
        }
        // thread the world's tag registry (country_exists in the
        // state-local trigger evaluator)
        cfg.known_tags = world.tags.keys().cloned().collect();
        let sim = SimRuntime::new(world, &cfg, seed)?;
        let date = cfg.start_date;
        Ok(HistoryRunnerState {
            cfg,
            histories,
            sim,
            sim_enabled: true,
            player_tag: None,
            decisions_rt: HashMap::new(),
            pending_events: Vec::new(),
            date,
            hour: 0,
            setup_done: false,
        })
    }

    /// The top-level setup at the bookmark date, PLUS the blocks dated exactly
    /// on it (see `HistoryRunner::run_setup`).
    pub fn run_setup(&mut self, world: &mut World) -> usize {
        let mut cfg = self.cfg.clone();
        cfg.current_date = Some(cfg.start_date);
        let mut n = 0usize;
        let tags: Vec<String> = self.histories.keys().cloned().collect();
        let mut owned: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        for (id, s) in &world.states {
            if let Some(tag) = &s.owner {
                owned.entry(tag.clone()).or_default().insert(*id);
            }
        }
        let facts = crate::exec::StateFacts {
            buildings: world
                .states
                .iter()
                .map(|(id, s)| (*id, s.buildings.clone()))
                .collect(),
            cores: world
                .states
                .iter()
                .map(|(id, s)| (*id, s.cores.clone()))
                .collect(),
        };
        cfg.state_facts = Some(std::sync::Arc::new(facts));
        let mut peers: BTreeMap<String, CountryState> = BTreeMap::new();
        for tag in tags {
            let h = &self.histories[&tag];
            let mut st = execute_setup(&h.doc, &cfg);
            st.tag = tag.clone();
            st.owned_states = owned.get(&tag).cloned().unwrap_or_default();
            if let Some(blocks) = h.dated.get(&cfg.start_date) {
                for &idx in blocks {
                    exec_dated_block(&mut st, &h.doc, idx, &cfg);
                }
            }
            peers.insert(tag.clone(), st.clone());
            cfg.peers = Some(std::sync::Arc::new(peers.clone()));
            world.countries.get_mut(&tag).unwrap().state = Some(st);
            n += 1;
        }
        world.fixup_relations();
        self.date = self.cfg.start_date;
        self.hour = 0;
        self.setup_done = true;
        n
    }

    /// Fire every country's dated blocks for `date`, then run the focus/event
    /// runtime passes for the day. Returns `(blocks_fired, DayTickReport)`.
    pub fn tick_day_with_report(&mut self, world: &mut World, date: GameDate) -> (usize, DayTickReport) {
        let cfg = &self.cfg;
        let mut fired = 0usize;
        let tags: Vec<String> = self.histories.keys().cloned().collect();
        for tag in tags {
            let Some(h) = self.histories.get(&tag) else { continue };
            let Some(blocks) = h.dated.get(&date) else { continue };
            let mut st = world.countries[&tag].state.clone().unwrap_or_default();
            for &idx in blocks {
                exec_dated_block(&mut st, &h.doc, idx, cfg);
            }
            fired += blocks.len();
            world.countries.get_mut(&tag).unwrap().state = Some(st);
        }
        world.fixup_relations();
        self.date = date;
        let report = if self.sim_enabled {
            self.cfg.peers = self.sim.cfg.peers.clone();
            self.sim.cfg.current_date = Some(date);
            let rep = self.sim.tick_day_for_player(
                world,
                date,
                self.player_tag.as_deref(),
                Some(&mut self.decisions_rt),
            );
            if !rep.player_events.is_empty() {
                self.pending_events.extend(rep.player_events.iter().cloned());
            }
            rep
        } else {
            DayTickReport::default()
        };
        (fired, report)
    }

    /// Fire every country's dated blocks for `date` and tick the daily runtime.
    pub fn tick_day(&mut self, world: &mut World, date: GameDate) -> usize {
        self.tick_day_with_report(world, date).0
    }

    /// Advance the simulation clock by one hour (`0..=23`). On midnight
    /// rollover (`23 -> 0`), advances `self.date` by one calendar day and
    /// executes the daily tick.
    pub fn tick_one_hour(&mut self, world: &mut World) -> TickOutcome {
        self.hour = self.hour.saturating_add(1);
        if self.hour >= 24 {
            self.hour = 0;
            let next_day = cw_sim::days_from_civil(self.date.y, self.date.m, self.date.d) + 1;
            let (y, m, d) = cw_sim::civil_from_days(next_day);
            let new_date = GameDate { y, m, d };
            let (_fired, report) = self.tick_day_with_report(world, new_date);
            let new_events = report.player_events.len();
            TickOutcome {
                day_changed: true,
                new_events,
                focus_completed: report.player_focus_completed,
                tech_completed: report.player_techs_completed,
                should_pause: new_events > 0,
            }
        } else {
            TickOutcome::default()
        }
    }

    /// Advance from `self.date` by `days` calendar days (daily ticks only).
    /// Returns `(days_ticked, blocks_fired)`.
    pub fn tick_days_from_current(&mut self, world: &mut World, days: i64) -> (u64, usize) {
        if days <= 0 {
            return (0, 0);
        }
        let s = cw_sim::days_from_civil(self.date.y, self.date.m, self.date.d);
        let mut fired = 0usize;
        for step in 1..=days {
            let (y, m, d) = cw_sim::civil_from_days(s + step);
            fired += self.tick_day(world, GameDate { y, m, d });
        }
        (days as u64, fired)
    }

    /// Advance from `cfg.start_date` (exclusive) to `end` (inclusive), one day
    /// at a time. Returns `(days_ticked, blocks_fired)`.
    pub fn tick_to(&mut self, world: &mut World, end: GameDate) -> (u64, usize) {
        let start = self.cfg.start_date;
        let s = cw_sim::days_from_civil(start.y, start.m, start.d);
        let e = cw_sim::days_from_civil(end.y, end.m, end.d);
        let mut fired = 0usize;
        for day in (s + 1)..=e {
            let (y, m, d) = cw_sim::civil_from_days(day);
            fired += self.tick_day(world, GameDate { y, m, d });
        }
        ((e - s).max(0) as u64, fired)
    }

    /// Execute a [`PlayerCommand`] for country `tag` against `world` + `self`.
    pub fn apply_command(
        &mut self,
        world: &mut World,
        tag: &str,
        cmd: PlayerCommand,
    ) -> Result<(), String> {
        if let PlayerCommand::TakeDecision(ref decision_id) = cmd {
            if !world.game_dir.as_os_str().is_empty() {
                let tag_u = tag.to_ascii_uppercase();
                let rt = self.decisions_rt.entry(tag_u.clone()).or_default();
                crate::decisions_rt::take_decision(world, rt, &tag_u, decision_id)?;
                let day = cw_sim::days_from_civil(self.date.y, self.date.m, self.date.d);
                if let Some(st) = world
                    .countries
                    .get_mut(&tag_u)
                    .and_then(|c| c.state.as_mut())
                {
                    let queued: Vec<(String, Option<i64>)> =
                        std::mem::take(&mut st.queued_events);
                    for (id, days) in queued {
                        self.sim.pending.push(crate::runtime::PendingEvent {
                            due_day: day + days.unwrap_or(0),
                            id,
                            tag: tag_u.clone(),
                        });
                    }
                }
                world.fixup_relations();
                return Ok(());
            }
        }
        execute_command(
            world,
            &mut self.sim,
            &mut self.pending_events,
            self.date,
            tag,
            cmd,
        )
    }

    /// Capture and write a full sandbox snapshot of `world` + runner state to `path`.
    pub fn save_sandbox(&self, world: &World, path: &Path) -> Result<(), String> {
        let snap = SandboxSnapshot::capture(
            world,
            self.date,
            self.hour,
            self.player_tag.clone(),
            &self.pending_events,
            &self.sim.fired,
            &self.sim.pending,
            self.sim.campaign_seed,
        );
        snap.save_sandbox(path)
    }

    /// Load a sandbox snapshot from `path` and apply it to `world` + runner state.
    pub fn load_sandbox(
        &mut self,
        world: &mut World,
        path: &Path,
    ) -> Result<SandboxSnapshot, String> {
        let snap = SandboxSnapshot::load_sandbox(path)?;
        snap.apply_to_world(world);
        self.date = snap.date;
        self.hour = snap.hour;
        self.player_tag = snap.player_tag.clone();
        self.pending_events = snap.pending_events.clone();
        self.sim.fired = snap.fired_events.clone();
        self.sim.pending = snap.queued_events.clone();
        self.sim.campaign_seed = snap.campaign_seed;
        self.setup_done = true;
        Ok(snap)
    }
}

/// Incremental executor over a loaded [`World`]: runs the top-level
/// setup once, then advances the game date hour by hour or day by day,
/// firing each country's date-keyed blocks as the clock reaches them.
pub struct HistoryRunner<'a> {
    world: &'a mut World,
    state: HistoryRunnerState,
}

impl Deref for HistoryRunner<'_> {
    type Target = HistoryRunnerState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl DerefMut for HistoryRunner<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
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
        let state = HistoryRunnerState::with_seed(world, cfg, seed)?;
        Ok(HistoryRunner { world, state })
    }

    /// Wrap an existing [`HistoryRunnerState`] around a mutable [`World`] borrow.
    pub fn from_state(world: &'a mut World, state: HistoryRunnerState) -> Self {
        HistoryRunner { world, state }
    }

    /// Detach the persistent [`HistoryRunnerState`] without dropping runtime caches.
    pub fn into_state(self) -> HistoryRunnerState {
        self.state
    }

    /// Read one country's executed state through the runner (the
    /// runner holds the world borrow — tests and drivers inspect
    /// state mid-run through this).
    pub fn country(&self, tag: &str) -> Option<&crate::CountryState> {
        self.world.countries.get(tag)?.state.as_ref()
    }

    pub fn world(&self) -> &World {
        self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        self.world
    }

    /// The top-level setup at the bookmark date, PLUS the blocks
    /// dated exactly on it.
    pub fn run_setup(&mut self) -> usize {
        self.state.run_setup(self.world)
    }

    /// Fire every country's dated blocks for exactly `date`, then run
    /// the focus/event runtime passes for the day.
    pub fn tick_day(&mut self, date: GameDate) -> usize {
        self.state.tick_day(self.world, date)
    }

    /// Advance the clock by one hour (`0..=23`); on day rollover runs
    /// the daily tick and returns a [`TickOutcome`].
    pub fn tick_one_hour(&mut self) -> TickOutcome {
        self.state.tick_one_hour(self.world)
    }

    /// Advance from `cfg.start_date` (exclusive) to `end` (inclusive),
    /// one day at a time.
    pub fn tick_to(&mut self, end: GameDate) -> (u64, usize) {
        self.state.tick_to(self.world, end)
    }

    /// Execute a [`PlayerCommand`] for country `tag`.
    pub fn apply_command(&mut self, tag: &str, cmd: PlayerCommand) -> Result<(), String> {
        self.state.apply_command(self.world, tag, cmd)
    }

    /// Save a complete sandbox snapshot of the current campaign to `path`.
    pub fn save_sandbox(&self, path: &Path) -> Result<(), String> {
        self.state.save_sandbox(self.world, path)
    }

    /// Load a sandbox snapshot from `path` into this runner + world.
    pub fn load_sandbox(&mut self, path: &Path) -> Result<SandboxSnapshot, String> {
        self.state.load_sandbox(self.world, path)
    }
}
