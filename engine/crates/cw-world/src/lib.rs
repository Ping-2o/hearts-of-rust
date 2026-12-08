//! cw-world — the game world state (M2, PLAN.md §7).
//!
//! Loads the real game's start-state data:
//! * `common/country_tags/*.txt` — the tag registry (`TAG =
//!   "countries/Name.txt"`)
//! * `history/states/*.txt` — states (id, name, manpower, owner,
//!   cores, provinces, buildings) in the 1936 setup
//! * `map/definition.csv` + `map/continent.txt` — the province
//!   table (id, color, land/sea/lake, coastal, terrain, continent)
//! * `history/units/*.txt` — orders of battle (division templates,
//!   divisions, air wings, fleets — see [`oob`])
//! * date-keyed timed blocks in `history/countries/*.txt`
//!   (`1939.1.1 = {…}` — effects that fire when the game date
//!   reaches them; static keyword inventory in
//!   [`Country::dated_events`])
//!
//! All shapes mirror the engine's data files and are parsed with the
//! engine-faithful text grammar (cw-parser).

mod characters;
mod exec;
mod oob;
mod provinces;
mod strategic;
mod subunits;
mod focus;
mod events;
mod tick;
mod weather;
pub mod commands;
pub mod weather_gen;
pub mod typed;
pub mod triggers;
pub mod save;
pub mod weight;
pub mod runtime;
pub mod economy;
pub mod decisions_rt;
pub mod units;
pub mod recruit;
pub mod diplomacy;
pub mod war_ai;
pub mod war_loop;
pub mod supply;
pub mod fronts;
pub mod air;
pub mod naval;
pub mod trade;
pub mod occupation;
pub mod intel;
pub mod peace;
pub mod strategic_ai;
pub mod designers;
pub mod mio;
pub mod special_projects;

pub use commands::{PendingEvent, PendingEventOption, PlayerCommand, TickOutcome};
pub use tick::{HistoryRunner, HistoryRunnerState};

pub use focus::{load_focus_db, load_focus_db_with_docs, Focus, FocusDb, FocusTree};
pub use events::{load_event_db, load_event_db_with_docs, EventDb, GameEvent};

pub use characters::{load_characters, CharRole, Character, Portraits};
pub use exec::{execute_history, CountryState, CreatedLeader, CreatedUnit, BuildingConstruction, ConstructionLine, ExecConfig, PoliticsState, Popularities, ResearchSlot, TechBonus, StateFacts, eval_trigger_public, parse_division_string_public};
pub use triggers::{TriggerCtx, TriggerVerdict};
pub use strategic::{
    load_strategic_regions, load_supply_areas, load_supply_nodes, StrategicRegion, SupplyArea,
    SupplyNode, WeatherPeriod,
};
pub use subunits::{load_subunits, SubUnit};
pub use weather::{WeatherConfig, WeatherSettings, WeatherTerrainModifiers};
pub use oob::{
    load_oobs, AirEquipment, AirWing, Division, DivisionTemplate, Fleet, Oob, Ship, Slot,
    TaskForce,
};
pub use provinces::{
    load_continents, load_definition_csv, Continents, Province, ProvinceKind,
};

use cw_parser::model::{Doc, Format, Val};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A country tag registration.
#[derive(Clone, Debug)]
pub struct CountryTag {
    /// 3-letter tag (GER, ENG, SOV…).
    pub tag: String,
    /// Country history file path (`countries/Germany.txt` —
    /// relative to the game's `history/` dir).
    pub history_file: String,
}

/// One map state (history/states/*.txt).
#[derive(Clone, Debug, Default)]
pub struct State {
    pub id: i64,
    /// Localization key (`STATE_1`).
    pub name: String,
    pub manpower: i64,
    pub category: String,
    /// 1936 owner tag (from `history.owner`), if any.
    pub owner: Option<String>,
    /// `add_core_of` tags.
    pub cores: Vec<String>,
    /// Province ids (`provinces = { 3838 9851 … }`).
    pub provinces: Vec<i64>,
    /// Simple building levels from `history.buildings`
    /// (infrastructure, industrial_complex, …).
    pub buildings: BTreeMap<String, i64>,
}

/// How a country history file references an order of battle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OobKind {
    /// `set_oob = "…"` (land divisions).
    Army,
    /// `set_air_oob = "…"`.
    Air,
    /// `set_naval_oob = "…"`.
    Naval,
    /// Legacy bare `oob = "…"` (old saves/history).
    Legacy,
}

/// An OOB reference from a country history file.
#[derive(Clone, Debug)]
pub struct OobRef {
    pub kind: OobKind,
    /// OOB file stem (`GER_1936_nsb` → `history/units/GER_1936_nsb.txt`).
    pub name: String,
}

/// A game date key (`1939.1.1`, also zero-padded `1936.05.05`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GameDate {
    pub y: i64,
    pub m: u32,
    pub d: u32,
}

impl GameDate {
    /// Parse a date-keyed block key; rejects non-date keys.
    pub fn parse(s: &str) -> Option<GameDate> {
        let mut it = s.split('.');
        let (y, m, d) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
        if !digits(y) || !digits(m) || !digits(d) {
            return None;
        }
        Some(GameDate {
            y: y.parse().ok()?,
            m: m.parse().ok()?,
            d: d.parse().ok()?,
        })
    }
}

/// A country's 1936 start state (static parts of its history script).
#[derive(Clone, Debug, Default)]
pub struct Country {
    pub tag: String,
    /// Country display name from the history filename
    /// (`GER - Germany.txt` → "Germany").
    pub name: String,
    /// `capital = <state id>` (GER = 64, Berlin).
    pub capital: Option<i64>,
    /// `set_oob` / `set_air_oob` / `set_naval_oob` references.
    pub oobs: Vec<OobRef>,
    /// Date-keyed timed blocks: date → direct effect keywords of the
    /// block (339 files carry a `1939.1.1` block; execution is M2
    /// sim work — this is the static inventory).
    pub dated_events: BTreeMap<GameDate, Vec<String>>,
    /// Top-level effect keywords used in the history file
    /// (a static inventory; full script evaluation is S7/M2 work).
    pub effects_used: Vec<String>,
    /// The executed 1936 start state (S7-lite evaluator, `exec`
    /// module). `None` until [`World::execute_start_state`] runs.
    pub state: Option<CountryState>,
}

impl World {
    /// Load per-country history scripts (static extraction).
    pub fn load_countries(&mut self, game_dir: &Path) -> Result<(), Error> {
        let dir = game_dir.join("history/countries");
        let files: Vec<(String, String, PathBuf)> = sorted_txt(&dir)
            .into_iter()
            .filter_map(|file| {
                let fname = file.file_name()?.to_string_lossy();
                // "GER - Germany.txt" (also "AFG - Afghanistan.txt")
                let (tag, name) = fname.split_once(" - ")?;
                if !self.tags.contains_key(tag) {
                    return None;
                }
                let name = name.trim_end_matches(".txt").to_string();
                Some((tag.to_string(), name, file))
            })
            .collect();
        let paths: Vec<PathBuf> = files.iter().map(|(_, _, p)| p.clone()).collect();
        let parsed = par_map_indexed(&paths, |i, file| -> Result<(String, Country), Error> {
            let (tag, name, _) = &files[i];
            let doc = text_doc(file)?;
            let mut c = Country { tag: tag.clone(), name: name.clone(), ..Default::default() };
            for m in doc.members_ro(0) {
                let Some(key) = m.key else { continue };
                // date-keyed timed block: `1939.1.1 = {…}`
                if let Some(date) = GameDate::parse(key) {
                    let mut keywords = Vec::new();
                    if doc.is_container(m.idx) {
                        for k in doc.members_ro(m.idx) {
                            if let Some(kk) = k.key {
                                keywords.push(kk.to_owned());
                            }
                        }
                    }
                    c.dated_events.entry(date).or_default().extend(keywords);
                    continue;
                }
                match key {
                    "capital" => c.capital = doc.val_int(m.idx),
                    "set_oob" | "set_air_oob" | "set_naval_oob" | "oob" => {
                        if let Some(n) = ro_text(&doc, m.idx) {
                            let kind = match key {
                                "set_air_oob" => OobKind::Air,
                                "set_naval_oob" => OobKind::Naval,
                                "oob" => OobKind::Legacy,
                                _ => OobKind::Army,
                            };
                            c.oobs.push(OobRef { kind, name: n });
                        }
                    }
                    _ => c.effects_used.push(key.to_owned()),
                }
            }
            Ok((tag.clone(), c))
        })?;
        for (tag, c) in parsed {
            self.countries.insert(tag, c);
        }
        Ok(())
    }
}

/// The loaded world. `Clone` — test binaries load it once and hand
/// out clones (the load is a multi-second full parse of the game's
/// text data; see tests/common/mod.rs).
#[derive(Clone, Default)]
pub struct World {
    /// The game root the world was loaded from (kept for
    /// `execute_start_state` re-walks).
    pub game_dir: PathBuf,
    /// The national focus database (common/national_focus).
    pub focus_db: FocusDb,
    /// The event database (events/).
    pub event_db: EventDb,
    /// tag → registration (later files override).
    pub tags: BTreeMap<String, CountryTag>,
    /// state id → state.
    pub states: BTreeMap<i64, State>,
    /// province id → definition row (map/definition.csv).
    pub provinces: BTreeMap<i64, Province>,
    /// The continent list (map/continent.txt, 1-based indexed by
    /// definition.csv's continent column).
    pub continents: Continents,
    /// OOB name → loaded order of battle (history/units/*.txt by stem).
    pub oobs: BTreeMap<String, Oob>,
    /// Character id → catalog entry (common/characters/*.txt).
    pub characters: BTreeMap<String, Character>,
    /// Strategic region id → region (map/strategicregions/*.txt).
    pub strategic_regions: BTreeMap<i64, StrategicRegion>,
    /// Supply area id → area (map/supplyareas/*.txt).
    pub supply_areas: BTreeMap<i64, SupplyArea>,
    /// Supply nodes (map/supply_nodes.txt, `<area> <province>` pairs).
    pub supply_nodes: Vec<SupplyNode>,
    /// Subunit key → definition (common/units/*.txt).
    pub subunits: BTreeMap<String, SubUnit>,
    /// tag → 1936 start state (static extraction).
    pub countries: BTreeMap<String, Country>,
    /// Cached per-tag ship counts (navy_size) — ships don't change
    /// in this model; the OOB prefix scan runs once.
    pub navy_cache: Option<BTreeMap<String, i64>>,
    /// Whether the sim-only databases (`focus_db`, `event_db`,
    /// `strategic_regions`, `supply_areas`, `supply_nodes`,
    /// `subunits`) have been loaded into this `World`.
    /// `true` after [`World::load`] or [`World::ensure_sim_loaded`];
    /// `false` after [`World::load_for_gui`].
    pub sim_loaded: bool,
}

/// Deferred simulation-only databases loaded by [`World::load_sim_dbs`]
/// and attached via [`World::apply_sim_dbs`] (or automatically via
/// [`World::ensure_sim_loaded`]).
///
/// Allows GUI callers (`cw-gui`) to start up immediately with
/// [`World::load_for_gui`] and optionally pre-warm `SimDbs` on a
/// background thread without blocking rendering or locking `World`.
#[derive(Clone, Default)]
pub struct SimDbs {
    pub strategic_regions: BTreeMap<i64, StrategicRegion>,
    pub supply_areas: BTreeMap<i64, SupplyArea>,
    pub supply_nodes: Vec<SupplyNode>,
    pub subunits: BTreeMap<String, SubUnit>,
    pub focus_db: FocusDb,
    pub event_db: EventDb,
}

#[derive(Debug)]
pub struct Error(pub String);

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error(s)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for Error {}

pub fn text_doc(path: &Path) -> Result<Doc, Error> {
    let data = std::fs::read(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    let parsed = cw_parser::text::parse(&data, 0)
        .map_err(|e| Error(format!("{}: {e}", path.display())))?;
    Ok(Doc {
        path: path.to_string_lossy().into_owned(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    })
}

/// Borrowed-first string extraction: zero-alloc fast path via `doc.val_str`,
/// falling back to `doc.decode` for escaped or non-UTF-8 text strings.
#[inline]
pub(crate) fn ro_text(doc: &Doc, idx: u32) -> Option<String> {
    if let Some(s) = doc.val_str(idx) {
        return Some(s.to_owned());
    }
    match doc.decode(idx) {
        Val::Bare(s) | Val::Str(s) => Some(s),
        _ => None,
    }
}

/// Borrowed-first boolean flag (`Val::Bool(b)` or text `"yes"`).
#[inline]
pub(crate) fn ro_flag_yes(doc: &Doc, idx: u32) -> Option<bool> {
    let n = &doc.nodes[idx as usize];
    if n.lex == cw_parser::model::BOOL {
        return Some(doc.data[(n.off + 2) as usize] != 0);
    }
    if let Some(s) = doc.val_str(idx) {
        return Some(s == "yes");
    }
    match doc.decode(idx) {
        Val::Bool(b) => Some(b),
        Val::Bare(s) | Val::Str(s) => Some(s == "yes"),
        _ => None,
    }
}

/// Map `f(index, &path)` over `files` in parallel using `std::thread::scope`
/// with dynamic work-stealing, returning results in exact `0..files.len()`
/// sorted order (and reporting the lowest-index error deterministically).
pub(crate) fn par_map_indexed<T, E, F>(files: &[PathBuf], f: F) -> Result<Vec<T>, E>
where
    T: Send,
    E: Send,
    F: Fn(usize, &Path) -> Result<T, E> + Sync,
{
    let n = files.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let workers = std::thread::available_parallelism()
        .map(|c| c.get())
        .unwrap_or(4)
        .min(n);
    if workers <= 1 || n <= 4 {
        let mut out = Vec::with_capacity(n);
        for (i, p) in files.iter().enumerate() {
            out.push(f(i, p)?);
        }
        return Ok(out);
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let f_ref = &f;
    let batches: Vec<Vec<(usize, Result<T, E>)>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let next = &next;
            handles.push(s.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    local.push((i, f_ref(i, &files[i])));
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("cw-world loader thread panicked"))
            .collect()
    });
    let mut slots: Vec<Option<Result<T, E>>> = (0..n).map(|_| None).collect();
    for batch in batches {
        for (i, res) in batch {
            slots[i] = Some(res);
        }
    }
    let mut out = Vec::with_capacity(n);
    for slot in slots {
        out.push(slot.expect("every index processed")?);
    }
    Ok(out)
}

impl World {
    /// Load the full start state: all GUI-essential world data AND
    /// all simulation databases (`focus_db`, `event_db`,
    /// `strategic_regions`, `supply_areas`, `supply_nodes`,
    /// `subunits`).
    pub fn load(game_dir: &Path) -> Result<World, Error> {
        let mut w = Self::load_for_gui(game_dir)?;
        w.ensure_sim_loaded()?;
        Ok(w)
    }

    /// Fast GUI-oriented loader: loads everything needed for map
    /// rendering and UI data binding (`tags`, `states`, `provinces`,
    /// `continents`, `countries`, `oobs`, `characters`) in parallel,
    /// deferring the heaviest simulation-only databases (`focus_db`,
    /// `event_db`, `strategic_regions`, `supply_areas`, `supply_nodes`,
    /// `subunits`).
    ///
    /// Call [`World::ensure_sim_loaded`] (or pre-warm on a background
    /// thread with [`World::load_sim_dbs`] + [`World::apply_sim_dbs`])
    /// before accessing sim-only fields. [`World::execute_start_state`]
    /// and [`HistoryRunner::with_seed`] auto-call `ensure_sim_loaded()`
    /// transparently, so ticking never loses behavior.
    pub fn load_for_gui(game_dir: &Path) -> Result<World, Error> {
        let mut w = World { game_dir: game_dir.to_path_buf(), ..Default::default() };
        w.load_country_tags(&game_dir.join("common/country_tags"))?;
        w.load_states(&game_dir.join("history/states"))?;
        w.load_provinces(&game_dir.join("map"))?;
        w.load_oobs(&game_dir.join("history/units"))?;
        w.characters = load_characters(&game_dir.join("common/characters"))?;
        w.load_countries(game_dir)?;
        w.sim_loaded = false;
        Ok(w)
    }

    /// Load the deferred simulation-only databases from `game_dir`
    /// without mutating a [`World`] — safe to run on a background
    /// thread while `cw-gui` renders, then attach with
    /// [`World::apply_sim_dbs`].
    pub fn load_sim_dbs(game_dir: &Path) -> Result<SimDbs, Error> {
        let strategic_regions = load_strategic_regions(&game_dir.join("map/strategicregions"))?;
        let supply_areas = load_supply_areas(&game_dir.join("map/supplyareas"))?;
        let supply_nodes = load_supply_nodes(&game_dir.join("map/supply_nodes.txt"))?;
        let subunits = load_subunits(&game_dir.join("common/units"))?;
        let focus_db = load_focus_db(game_dir).map_err(Error)?;
        let event_db = load_event_db(game_dir).map_err(Error)?;
        Ok(SimDbs {
            strategic_regions,
            supply_areas,
            supply_nodes,
            subunits,
            focus_db,
            event_db,
        })
    }

    /// Attach previously loaded [`SimDbs`] into this `World` and mark
    /// `sim_loaded = true`.
    pub fn apply_sim_dbs(&mut self, dbs: SimDbs) {
        self.strategic_regions = dbs.strategic_regions;
        self.supply_areas = dbs.supply_areas;
        self.supply_nodes = dbs.supply_nodes;
        self.subunits = dbs.subunits;
        self.focus_db = dbs.focus_db;
        self.event_db = dbs.event_db;
        self.sim_loaded = true;
    }

    /// Ensure the simulation-only databases are loaded. Idempotent
    /// no-op if already loaded (or if `game_dir` is empty for synthetic
    /// test worlds).
    pub fn ensure_sim_loaded(&mut self) -> Result<(), Error> {
        if self.sim_loaded || self.game_dir.as_os_str().is_empty() {
            return Ok(());
        }
        let dbs = Self::load_sim_dbs(&self.game_dir)?;
        self.apply_sim_dbs(dbs);
        Ok(())
    }

    /// Whether the simulation-only databases have been loaded.
    pub fn is_sim_loaded(&self) -> bool {
        self.sim_loaded
    }

    /// Load the province table (`map/definition.csv` +
    /// `map/continent.txt`).
    fn load_provinces(&mut self, map_dir: &Path) -> Result<(), Error> {
        self.continents = load_continents(map_dir)?;
        for p in load_definition_csv(&map_dir.join("definition.csv"), &self.continents)? {
            self.provinces.insert(p.id, p);
        }
        Ok(())
    }

    /// Load all orders of battle (`history/units/*.txt`).
    fn load_oobs(&mut self, units_dir: &Path) -> Result<(), Error> {
        self.oobs = load_oobs(units_dir)?;
        Ok(())
    }

    /// Ship count across the country's OOBs (file-stem tag prefix —
    /// GER_1936_naval → GER; the session-47 production-facts
    /// convention): Σ ships over all task forces of all fleets.
    /// Cached per tag (ships don't change in this model).
    pub fn oob_ship_count(&self, tag: &str) -> i64 {
        if let Some(cache) = &self.navy_cache {
            return cache.get(tag).copied().unwrap_or(0);
        }
        // uncached: the direct prefix walk (World::load callers)
        let prefix = format!("{tag}_");
        let mut n = 0i64;
        for (name, oob) in &self.oobs {
            if !name.starts_with(&prefix) {
                continue;
            }
            for f in &oob.fleets {
                for tf in &f.task_forces {
                    n += tf.ships.len() as i64;
                }
            }
        }
        n
    }

    /// Populate the navy cache (called by the fixup's first run; the
    /// fixup is on `&mut self`).
    pub fn prime_navy_cache(&mut self) {
        if self.navy_cache.is_none() {
            let w = &*self;
            self.navy_cache = Some(w.oob_ship_count_all());
        }
    }

    fn oob_ship_count_all(&self) -> BTreeMap<String, i64> {
        let mut out: BTreeMap<String, i64> = BTreeMap::new();
        for (name, oob) in &self.oobs {
            let Some(tag) = name.split('_').next() else { continue };
            let n = oob
                .fleets
                .iter()
                .map(|f| f.task_forces.iter().map(|tf| tf.ships.len() as i64).sum::<i64>())
                .sum::<i64>();
            if n > 0 {
                *out.entry(tag.to_string()).or_insert(0) += n;
            }
        }
        out
    }

    /// The idea-trait index (trait → idea names, from
    /// common/ideas) — `has_idea_with_trait`. Shared by both setup
    /// paths and the runtime.
    pub fn idea_trait_index(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        if let Ok(ideas) = typed::load_ideas(&self.game_dir.join("common/ideas")) {
            for list in ideas.values() {
                for idea in list {
                    for t in &idea.traits {
                        out.entry(t.to_ascii_lowercase())
                            .or_default()
                            .insert(idea.name.clone());
                    }
                }
            }
        }
        out
    }

    /// The relation/leader fixup pass (session-48): reverse-index
    /// subjects → overlord and declare-wars → defensive_wars,
    /// and collect the country-leader trait surface. Runs AFTER all
    /// states are executed (both setup paths call it) and per tick
    /// day (dated blocks and rewards change relations).
    pub fn fixup_relations(&mut self) {
        // pass 1 (immutable): the reverse indexes + the leader
        // trait sets + navy (all read-only; the old pass-2 did the
        // character/roster scans and the OOB prefix walks per
        // country PER DAY)
        self.prime_navy_cache();
        let navy = self.navy_cache.as_ref().expect("primed");
        let mut overlords: BTreeMap<String, String> = BTreeMap::new();
        let mut defensive: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut traits: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (tag, c) in &self.countries {
            let Some(st) = &c.state else { continue };
            for subject in st.subjects.keys() {
                overlords.insert(subject.clone(), tag.clone());
            }
            for foe in &st.wars_with {
                defensive.entry(foe.clone()).or_default().insert(tag.clone());
            }
            let mut set: BTreeSet<String> = BTreeSet::new();
            for l in &st.created_leaders {
                set.extend(l.traits.iter().cloned());
            }
            for r in &st.roster {
                if let Some(ch) = self.characters.get(r) {
                    for role in &ch.roles {
                        if role.kind == "country_leader" {
                            set.extend(role.traits.iter().cloned());
                        }
                    }
                }
            }
            traits.insert(tag.clone(), set);
        }
        // pass 2 (mutable): apply
        let tags: Vec<String> = self.countries.keys().cloned().collect();
        for tag in tags {
            let Some(c) = self.countries.get_mut(&tag) else { continue };
            let Some(st) = &mut c.state else { continue };
            st.overlord = overlords.get(&tag).cloned();
            st.defensive_wars = defensive.get(&tag).cloned().unwrap_or_default();
            st.navy_size = navy.get(&tag).copied().unwrap_or(0);
            st.leader_traits = traits.get(&tag).cloned().unwrap_or_default();
        }
    }

    /// Execute every country's history script to its concrete 1936
    /// start state under `cfg` (DLC set). Date-keyed blocks are NOT
    /// executed (they are timed events — the date-tick executor's
    /// job); unmodeled effects land in the per-country honesty
    /// ledger (`CountryState::skipped_effects`).
    pub fn execute_start_state(&mut self, cfg: &ExecConfig) -> Result<(), Error> {
        self.ensure_sim_loaded()?;
        let dir = self.game_dir.join("history/countries");
        // attach the loaded databases (focus/event resolution)
        let mut cfg = cfg.clone();
        if cfg.focus_db.is_none() {
            cfg.focus_db = Some(self.focus_db.clone());
        }
        if cfg.event_db.is_none() {
            cfg.event_db = Some(self.event_db.clone());
        }
        let idea_index = self.idea_trait_index();
        cfg.idea_trait_index = idea_index;
        cfg.state_facts = Some(std::sync::Arc::new({
            let mut buildings = BTreeMap::new();
            let mut cores = BTreeMap::new();
            for (id, s) in &self.states {
                buildings.insert(*id, s.buildings.clone());
                cores.insert(*id, s.cores.clone());
            }
            crate::exec::StateFacts { buildings, cores }
        }));
        // the static 1936 state ownership (owns_state in the
        // state-local evaluator — parity with the runner's setup)
        let mut owned: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        for (id, s) in &self.states {
            if let Some(tag) = &s.owner {
                owned.entry(tag.clone()).or_default().insert(*id);
            }
        }
        // Parse country history docs in parallel; execute sequentially in
        // sorted tag order so incremental peer snapshots are 100% deterministic.
        let existing: Vec<(String, PathBuf)> = self
            .countries
            .iter()
            .filter_map(|(tag, c)| {
                let path = dir.join(format!("{tag} - {}.txt", c.name));
                path.exists().then(|| (tag.clone(), path))
            })
            .collect();
        let paths: Vec<PathBuf> = existing.iter().map(|(_, p)| p.clone()).collect();
        let docs = par_map_indexed(&paths, |_i, path| text_doc(path))?;
        // cross-references resolve in entry order (parity with the
        // runner's setup — the incremental peer snapshot)
        let mut peers: BTreeMap<String, CountryState> = BTreeMap::new();
        for ((tag, _), doc) in existing.into_iter().zip(docs.into_iter()) {
            let mut state = execute_history(&doc, &cfg);
            state.tag = tag.clone(); // S7 identity triggers (original_tag/tag)
            state.owned_states = owned.get(&tag).cloned().unwrap_or_default();
            peers.insert(tag.clone(), state.clone());
            cfg.peers = Some(std::sync::Arc::new(peers.clone()));
            self.countries.get_mut(&tag).unwrap().state = Some(state);
        }
        // the relation/leader fixup (overlord / defensive wars /
        // leader traits) over the executed states
        self.fixup_relations();
        Ok(())
    }

    /// Country OOB references that point at no shipped file — the
    /// engine tolerates these (releasable countries: 10 top-level
    /// refs in the base game, e.g. AZR_1936; more refs live inside
    /// conditional `if` blocks, invisible to static extraction).
    pub fn unresolved_oob_refs(&self) -> Vec<(&str, &str)> {
        let mut out = Vec::new();
        for c in self.countries.values() {
            for r in &c.oobs {
                if !self.oobs.contains_key(&r.name) {
                    out.push((c.tag.as_str(), r.name.as_str()));
                }
            }
        }
        out.sort();
        out
    }

    /// Division template refs that resolve nowhere in the union of
    /// ALL loaded OOBs — the engine's resolution scope. Shipped-data
    /// finding: 32 division instances reference 3 template names
    /// declared nowhere ("Rats of Tobruk" ×2 files loaded by the AST
    /// focus tree; "Swiss Citizen Militia" — its declaration is
    /// commented out in SWI_1939_BBA.txt) → the engine tolerates
    /// missing templates rather than erroring.
    pub fn unresolved_template_refs(&self) -> Vec<(&str, &str)> {
        let names: std::collections::BTreeSet<&str> = self
            .oobs
            .values()
            .flat_map(|o| o.templates.iter().map(|t| t.name.as_str()))
            .collect();
        let mut out = Vec::new();
        for o in self.oobs.values() {
            for d in &o.divisions {
                if !names.contains(d.template.as_str()) {
                    out.push((o.name.as_str(), d.template.as_str()));
                }
            }
        }
        out.sort();
        out
    }

    fn load_country_tags(&mut self, dir: &Path) -> Result<(), Error> {
        for file in sorted_txt(dir) {
            let doc = text_doc(&file)?;
            for m in doc.members_ro(0) {
                let Some(tag) = m.key else { continue };
                if tag.len() == 3 && tag.bytes().all(|b| b.is_ascii_uppercase()) {
                    if let Some(hist) = ro_text(&doc, m.idx) {
                        self.tags.insert(
                            tag.to_owned(),
                            CountryTag { tag: tag.to_owned(), history_file: hist },
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn load_states(&mut self, dir: &Path) -> Result<(), Error> {
        let files = sorted_txt(dir);
        let parsed = par_map_indexed(&files, |_i, file| -> Result<Option<State>, Error> {
            let doc = text_doc(file)?;
            // shape: `state = { … }` — the single top-level container
            let Some(item) = doc.members_ro(0).find(|m| m.key.is_some()) else {
                return Ok(None);
            };
            if !doc.is_container(item.idx) {
                return Ok(None);
            }
            let state_idx = item.idx;
            let mut st = State::default();
            let mut hist_idx = None;
            for m in doc.members_ro(state_idx) {
                match m.key {
                    Some("id") => st.id = doc.val_int(m.idx).unwrap_or(0),
                    Some("name") => st.name = ro_text(&doc, m.idx).unwrap_or_default(),
                    Some("manpower") => st.manpower = doc.val_int(m.idx).unwrap_or(0),
                    Some("state_category") => st.category = ro_text(&doc, m.idx).unwrap_or_default(),
                    Some("history") => hist_idx = Some(m.idx),
                    Some("provinces") => {
                        for p in doc.members_ro(m.idx) {
                            if p.key.is_none() {
                                if let Some(pid) = doc.val_int(p.idx) {
                                    st.provinces.push(pid);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some(h) = hist_idx {
                for m in doc.members_ro(h) {
                    match m.key {
                        Some("owner") => st.owner = ro_text(&doc, m.idx),
                        Some("add_core_of") => {
                            if let Some(c) = ro_text(&doc, m.idx) {
                                st.cores.push(c);
                            }
                        }
                        Some("buildings") => {
                            for b in doc.members_ro(m.idx) {
                                if let (Some(name), Some(level)) = (b.key, doc.val_int(b.idx)) {
                                    st.buildings.insert(name.to_owned(), level);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(if st.id != 0 { Some(st) } else { None })
        })?;
        for st in parsed.into_iter().flatten() {
            self.states.insert(st.id, st);
        }
        Ok(())
    }

    /// Provinces per state, summed.
    pub fn province_count(&self) -> usize {
        self.states.values().map(|s| s.provinces.len()).sum()
    }

    /// States owned by a tag in 1936.
    pub fn states_of(&self, tag: &str) -> Vec<&State> {
        self.states.values().filter(|s| s.owner.as_deref() == Some(tag)).collect()
    }
}

fn sorted_txt(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}
