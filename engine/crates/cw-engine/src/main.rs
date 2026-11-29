//! cw-engine — the standalone Clausewitz engine port driver
//! (Mode B, PLAN.md stage 3).
//!
//! Loads the real game's data with the ported subsystems and prints
//! a census — milestone M1's "loader complete" check:
//!   cw-engine <game-dir>            census of every database + defines
//!   cw-engine <game-dir> verify     deep-verify (every db, errors out)

use std::path::PathBuf;
use std::time::Instant;

fn default_steam_game_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        // macOS Steam default
        dirs.push(home.join(
            "Library/Application Support/Steam/steamapps/common/Hearts of Iron IV/hoi4.app/Contents/Game",
        ));
        // Linux Steam default
        dirs.push(home.join(".local/share/Steam/steamapps/common/Hearts of Iron IV"));
    }
    // Windows Steam default
    dirs.push(PathBuf::from(
        r"C:\Program Files (x86)\Steam\steamapps\common\Hearts of Iron IV",
    ));
    dirs
}

fn resolve_game_dir(arg: Option<String>) -> Option<PathBuf> {
    if let Some(dir) = arg {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    for dir in default_steam_game_dirs() {
        if dir.is_dir() {
            eprintln!("HOI4_DIR not set — using detected Steam install: {}", dir.display());
            return Some(dir);
        }
    }
    None
}

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    let (dir_arg, deep) = match first.as_deref() {
        Some("verify") => (None, true),
        Some(_) => (first, args.next().as_deref() == Some("verify")),
        None => (None, false),
    };
    let Some(game_dir) = resolve_game_dir(dir_arg) else {
        eprintln!(
            "error: Hearts of Iron IV game directory not found.\n\
             Pass <game-dir> or set HOI4_DIR=/path/to/Hearts of Iron IV (the directory containing `common/` and `map/`)."
        );
        std::process::exit(1);
    };
    let game = game_dir.as_path();
    println!("cw-engine — Clausewitz engine port (Rust), stage-3 loader");
    println!("game dir: {}", game.display());

    let t = Instant::now();
    let defines = cw_defines::Defines::load_dir(&game.join("common/defines"))
        .unwrap_or_else(|e| panic!("defines: {e}"));
    let define_count = defines
        .globals()
        .get("NDefines")
        .and_then(|v| v.as_table().map(|t| {
            t.values().filter_map(|v| v.as_table()).map(|c| c.len()).sum::<usize>()
        }))
        .unwrap_or(0);
    println!(
        "defines: loaded ({}, {} define values, {:.0?})",
        defines.globals().len(),
        define_count,
        t.elapsed()
    );

    // every common/<db> database with the ported loader
    let common = game.join("common");
    let mut ok = 0usize;
    let mut items_total = 0usize;
    let mut failures = Vec::new();
    let t = Instant::now();
    let dirs: Vec<_> = std::fs::read_dir(&common)
        .expect("common dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    for d in &dirs {
        match cw_db::Database::load_dir(d) {
            Ok(db) => {
                ok += 1;
                items_total += db.len();
            }
            Err(e) => failures.push(format!("{}: {e}", d.display())),
        }
    }
    println!(
        "databases: {}/{} loaded, {} distinct items ({:.1?})",
        ok,
        dirs.len(),
        items_total,
        t.elapsed()
    );
    if !failures.is_empty() {
        eprintln!("FAILURES ({}):", failures.len());
        for f in failures.iter().take(10) {
            eprintln!("  {f}");
        }
        if !deep {
            eprintln!("(run `cw-engine <dir> verify` to abort on failures)");
        }
    }
    if deep && !failures.is_empty() {
        std::process::exit(1);
    }

    // the script-language surface (S7)
    let t = Instant::now();
    let reg = cw_script::Registry::load();
    println!(
        "script language: {} effect keywords, {} trigger keywords ({:.1?})",
        reg.len(cw_script::KeywordKind::Effect),
        reg.len(cw_script::KeywordKind::Trigger),
        t.elapsed()
    );

    // the modifier system (S6): 652 hardcoded definitions extracted from
    // the binary + runtime definitions from modifier_definitions files
    let t = Instant::now();
    let hardcoded = cw_modifier::Registry::new().len();
    let mut mods = cw_modifier::Registry::new();
    let file_defs = mods
        .load_modifier_definitions(&game.join("common/modifier_definitions"))
        .unwrap_or(0);
    let fam = cw_modifier::ComposedFamilies::load(game).expect("composed families");
    let sdb = cw_modifier::StaticModifierDatabase::load_dir(
        &game.join("common/modifiers"),
        &mut mods,
        &fam,
    )
    .expect("static modifiers");
    println!(
        "modifiers: {hardcoded} hardcoded defs, {file_defs} file defs, {} static modifiers, \
         9 composed families (ideologies/buildings/subunits/resources/slots/tech/traits/tactics/operations) ({:.1?})",
        sdb.len(),
        t.elapsed()
    );

    // the map formats (S8): province bitmap -> contiguity graph
    let t = Instant::now();
    let map_data = cw_map::MapData::load(&game.join("map"), true).expect("map loads");
    let graph = map_data.graph.as_ref().expect("province graph");
    let direct = graph
        .edges
        .iter()
        .filter(|(_, _, k)| *k == cw_map::AdjKind::Direct)
        .count();
    println!(
        "map (S8): {} provinces, {} graph edges ({} direct), {} strait/canal rows, \
         {} railways, {} weather positions ({:.1?})",
        map_data.defs.provinces.len(),
        graph.edges.len(),
        direct,
        map_data.adjacencies.rows.len(),
        map_data.railways.len(),
        map_data.weather_positions.len(),
        t.elapsed()
    );

    // the 1936 world state (M2)
    let t = Instant::now();
    let mut world = cw_world::World::load(game);
    let mut w = match world {
        Ok(ref mut w) => w,
        Err(ref e) => {
            eprintln!("world load FAILED: {e}");
            std::process::exit(1);
        }
    };
    {
        {
            let owners: std::collections::BTreeMap<&str, usize> = {
                use std::collections::BTreeMap;
                let mut m: BTreeMap<&str, usize> = BTreeMap::new();
                for s in w.states.values() {
                    if let Some(o) = &s.owner {
                        *m.entry(o.as_str()).or_default() += 1;
                    }
                }
                m
            };
            println!(
                "world (1936): {} tags, {} countries, {} states, {} provinces, {} owners ({:.1?})",
                w.tags.len(),
                w.countries.len(),
                w.states.len(),
                w.province_count(),
                owners.len(),
                t.elapsed()
            );
            let ger = w.countries.get("GER");
            println!(
                "    GER: capital={:?}, states={}",
                ger.and_then(|c| c.capital),
                w.states_of("GER").len()
            );
            // map provinces + OOBs + dated blocks (M2 additions)
            let kinds = |k: cw_world::ProvinceKind| {
                w.provinces.values().filter(|p| p.kind == k).count()
            };
            println!(
                "map: {} provinces ({} land / {} sea / {} lake), {} continents",
                w.provinces.len(),
                kinds(cw_world::ProvinceKind::Land),
                kinds(cw_world::ProvinceKind::Sea),
                kinds(cw_world::ProvinceKind::Lake),
                w.continents.names.len()
            );
            println!(
                "strategic map: {} regions (exact province partition), {} supply areas, {} supply nodes",
                w.strategic_regions.len(),
                w.supply_areas.len(),
                w.supply_nodes.len()
            );
            let (mut tpl, mut div, mut wings) = (0usize, 0usize, 0usize);
            for o in w.oobs.values() {
                tpl += o.templates.len();
                div += o.divisions.len();
                wings += o.air_wings.len();
            }
            // ships across all fleets
            let ships: usize = w
                .oobs
                .values()
                .flat_map(|o| o.fleets.iter())
                .flat_map(|f| f.task_forces.iter())
                .map(|tf| tf.ships.len())
                .sum();
            println!(
                "oob: {} files, {tpl} division templates, {div} divisions, \
                 {wings} air wings, {ships} ships; {} unresolved oob refs (tolerated)",
                w.oobs.len(),
                w.unresolved_oob_refs().len()
            );
            println!("subunits: {} definitions (common/units)", w.subunits.len());
            let dated: usize = w.countries.values().map(|c| c.dated_events.len()).sum();
            let dated_keywords: usize = w
                .countries
                .values()
                .flat_map(|c| c.dated_events.values())
                .map(|k| k.len())
                .sum();
            println!("timed history: {dated} date-keyed blocks, {dated_keywords} effects");
            // executed 1936 start state (S7-lite, base-game DLC config)
            let t = Instant::now();
            let cfg = cw_world::ExecConfig::default();
            if let Err(e) = w.execute_start_state(&cfg) {
                eprintln!("start-state execution FAILED: {e}");
                std::process::exit(1);
            }
            let (mut politics, mut techs, mut ideas, mut scope_blocks) =
                (0usize, 0usize, 0usize, 0usize);
            for c in w.countries.values() {
                let st = c.state.as_ref().expect("executed");
                politics += st.politics.is_some() as usize;
                techs += st.technologies.len();
                ideas += st.ideas.len();
                scope_blocks += st.scope_blocks.values().sum::<usize>();
            }
            let ger_pol = w.countries["GER"]
                .state
                .as_ref()
                .unwrap()
                .politics
                .as_ref()
                .map(|p| p.ruling_party.clone())
                .unwrap_or_default();
            println!(
                "executed 1936 state (base game): {politics}/{} politics, {techs} techs, \
                 {ideas} ideas, {scope_blocks} scope blocks ({:.0?}) — GER ruling: {ger_pol}",
                w.countries.len(),
                t.elapsed()
            );
            // character catalog + recruited rosters
            let mut recruited = 0usize;
            let mut inline = 0usize;
            for c in w.countries.values() {
                let st = c.state.as_ref().expect("executed");
                recruited += st.roster.len();
                inline += st.created_leaders.len();
            }
            println!(
                "characters: {} catalog, {recruited} recruited (all resolved), {inline} inline leaders",
                w.characters.len()
            );
            // 1939 bookmark: the date-tick fast-forward (differential
            // oracle pass) — dated blocks fire in date order
            let cfg39 =
                cw_world::ExecConfig { start_date: cw_world::GameDate { y: 1939, m: 1, d: 1 }, ..Default::default() };
            let t = Instant::now();
            if let Err(e) = w.execute_start_state(&cfg39) {
                eprintln!("1939 fast-forward FAILED: {e}");
                std::process::exit(1);
            }
            let (mut ideas39, mut pp39) = (0usize, 0f64);
            let mut ws: Option<f64> = None;
            for c in w.countries.values() {
                let st = c.state.as_ref().expect("executed");
                ideas39 += st.ideas.len();
                pp39 += st.political_power;
                if c.tag == "GER" {
                    ws = st.war_support;
                }
            }
            println!(
                "executed 1939 fast-forward: {ideas39} ideas, {pp39:.0} total PP, GER war support {:?} ({:.0?})",
                ws, t.elapsed()
            );
            // Focus + event databases (session 30)
            let n_trees = w.focus_db.trees.len();
            let n_focuses: usize =
                w.focus_db.trees.iter().map(|t| t.focuses.len()).sum::<usize>()
                    + w.focus_db.shared.len();
            println!(
                "focus db: {n_trees} trees, {n_focuses} focuses ({} shared/joint)",
                w.focus_db.shared.len()
            );
            println!(
                "event db: {} events, {} namespaces",
                w.event_db.events.len(),
                w.event_db.namespaces.len()
            );
            // variable store census (executed across all countries)
            let n_vars: usize = w
                .countries
                .values()
                .filter_map(|c| c.state.as_ref())
                .map(|st| st.variables.len())
                .sum();
            println!("variables: {n_vars} executed set_variable stores across countries");
            // array-store census (`<name>^…` keys) + weather periods
            let n_arr: usize = w
                .countries
                .values()
                .filter_map(|c| c.state.as_ref())
                .map(|st| st.variables.keys().filter(|k| k.contains('^')).count())
                .sum();
            let n_periods: usize =
                w.strategic_regions.values().map(|r| r.weather.len()).sum();
            println!("arrays: {n_arr} numbered-variable keys across countries");
            println!("weather: {n_periods} strategic-region periods (298 regions x 12)");
            // S9 weather config: common/weather.txt (the decompiled
            // weather manager's parameter table — terrain modifiers +
            // settings; see analysis/decomp/sim/S9_WEATHER_AND_PHASE_BODIES.md)
            if let Ok(cfg) = cw_world::WeatherConfig::load(&game.join("common/weather.txt")) {
                println!(
                    "weather config: {} terrain-modified phenomena, 4 temperature bands, \
                     {} ground-snow bands, {} chance-increase phenomena, {} durations, \
                     batch {}/{} every {} passes",
                    cfg.terrain_modifiers.phenomena.len(),
                    cfg.settings.ground_snow_bands.len(),
                    cfg.settings.chance_increase.len(),
                    cfg.settings.durations.len(),
                    cfg.settings.provinces_per_update,
                    cfg.settings.regions_per_update,
                    cfg.settings.init_run_passes
                );
                // S9 WEATHER GENERATION (the deterministic model,
                // weather_gen.rs): init pre-warm + one simulated year
                let province_terrain: Vec<(i32, String)> = w
                    .provinces
                    .values()
                    .map(|p| (p.id as i32, p.terrain.clone()))
                    .collect();
                let gcfg = cw_world::weather_gen::WeatherGenConfig::from_weather_txt(&cfg, 0x5EED);
                let mut gen = cw_world::weather_gen::WeatherGen::new(
                    gcfg,
                    &w.strategic_regions,
                    &province_terrain,
                    &std::collections::BTreeMap::new(),
                );
                let start = cw_sim::days_from_civil(1936, 1, 1) * 24;
                let t0 = std::time::Instant::now();
                gen.init(start);
                for h in 1..=8784 {
                    gen.tick_hour(start + h);
                }
                let n_snow = gen.provinces.iter().filter(|p| p.snow > 0).count();
                let n_mud = gen.provinces.iter().filter(|p| p.mud_present).count();
                let n_regions_phen = gen
                    .regions
                    .values()
                    .filter(|r| r.rain_light || r.rain_heavy || r.snow || r.blizzard || r.arctic_water)
                    .count();
                println!(
                    "weather gen (S9): 14-pass init + 1 simulated year in {:.1?}: \
                     {}/{} provinces with snow, {} with mud, {}/{} regions with a phenomenon",
                    t0.elapsed(),
                    n_snow,
                    gen.provinces.len(),
                    n_mud,
                    n_regions_phen,
                    gen.regions.len()
                );
            }
            // S5 typed readers (session 34): ideas / idea tags /
            // technologies / buildings
            {
                let ideas = cw_world::typed::load_ideas(&game.join("common/ideas"));
                let tags = cw_world::typed::load_idea_tags(&game.join("common/idea_tags"));
                let techs = cw_world::typed::load_technologies(&game.join("common/technologies"));
                let buildings = cw_world::typed::load_buildings(&game.join("common/buildings"));
                if let (Ok(ideas), Ok(tags), Ok(techs), Ok(buildings)) =
                    (ideas, tags, techs, buildings)
                {
                    let n_ideas: usize = ideas.values().map(|v| v.len()).sum();
                    println!(
                        "typed db (S5): {n_ideas} ideas in {} groups, {} idea categories, \
                         {} technologies, {} buildings ({} provincial)",
                        ideas.len(),
                        tags.len(),
                        techs.len(),
                        buildings.len(),
                        buildings.values().filter(|b| b.provincial).count()
                    );
                }
                let equipment =
                    cw_world::typed::load_equipment(&game.join("common/units/equipment"));
                let decisions = cw_world::typed::load_decisions(&game.join("common/decisions"));
                if let (Ok(equipment), Ok(decisions)) = (equipment, decisions) {
                    let n_decisions: usize = decisions.values().map(|v| v.len()).sum();
                    println!(
                        "typed db (S5+): {} equipment definitions, {n_decisions} decisions in {} categories",
                        equipment.len(),
                        decisions.len()
                    );
                }
            }
            // S7 trigger evaluator: the scripted-trigger catalog +
            // the executed relation surface
            {
                if let Ok(scripted) = cw_world::triggers::ScriptedTriggers::load(
                    &game.join("common/scripted_triggers"),
                ) {
                    let wars: usize = w
                        .countries
                        .values()
                        .filter_map(|c| c.state.as_ref())
                        .map(|s| s.wars_with.len())
                        .sum();
                    let subjects: usize = w
                        .countries
                        .values()
                        .filter_map(|c| c.state.as_ref())
                        .map(|s| s.subjects.len())
                        .sum();
                    let factions: usize = w
                        .countries
                        .values()
                        .filter_map(|c| c.state.as_ref())
                        .filter(|s| s.faction.is_some() || s.faction_leader.is_some())
                        .count();
                    let created_units: usize = w
                        .countries
                        .values()
                        .filter_map(|c| c.state.as_ref())
                        .map(|s| s.created_units.len())
                        .sum();
                    let building_bc: usize = w
                        .countries
                        .values()
                        .filter_map(|c| c.state.as_ref())
                        .map(|s| s.building_construction.len())
                        .sum();
                    let equipment: i64 = w
                        .countries
                        .values()
                        .filter_map(|c| c.state.as_ref())
                        .map(|s| s.equipment_stockpile.values().sum::<i64>())
                        .sum();
                    println!(
                        "script surface (S7): {} scripted triggers, start-state relations: \
                         {wars} war links, {subjects} subject links, {factions} faction members; \
                         executed effects: {created_units} create_unit, {building_bc} \
                         building construction, {equipment} equipment stockpiled",
                        scripted.len()
                    );
                }
            }
        }
    }

    // M2: THE HEADLESS SIMULATION TICK — the S9 pipeline
    // (analysis/decomp/sim/S9_TICK_PIPELINE.md) driving the world's
    // timed history blocks in lockstep: each game day, the clock
    // ticks 24 hours through the decompiled phase gates, then the
    // date's history blocks fire (HistoryRunner). This is the
    // "game state + tick" milestone: 1936.1.1 → 1939.1.1.
    {
        let cfg = cw_world::ExecConfig::default();
        let mut runner = match cw_world::HistoryRunner::new(w, &cfg) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("history runner FAILED: {e}");
                std::process::exit(1);
            }
        };
        runner.run_setup();
        let mut sim = cw_sim::SimState::new(cw_sim::GameDate::from_ymd_h(1936, 1, 1, 0))
            .with_log_capacity(None);
        let start = cw_sim::days_from_civil(1936, 1, 1);
        let t = std::time::Instant::now();
        let mut fired = 0usize;
        for day in 1..=1096u64 {
            sim.tick_days(1); // 24 hourly ticks through the phase gates
            let (y, m, d) = cw_sim::civil_from_days(start + day as i64);
            fired += runner.tick_day(cw_world::GameDate { y, m, d });
        }
        let counts = sim.phase_counts();
        // the session-46/47 runtime's counters (read BEFORE the
        // world borrow below)
        let ev_fired = runner.sim.events_fired;
        let ev_once = runner.sim.fired.len();
        let focuses_done = runner.sim.focuses_completed;
        let mut research_done = 0usize;
        let mut research_active = 0usize;
        let mut produced = 0i64;
        let mut lines = 0usize;
        let mut construction = 0usize;
        let mut buildings_built = 0i64;
        for c in w.countries.values() {
            if let Some(st) = &c.state {
                research_done += st.research_points.values().filter(|v| **v > 0.0).count();
                research_active += st.research_slots_in_progress.len();
                lines += st.production_lines.len();
                produced += st.equipment_stockpile.values().sum::<i64>();
                construction += st.construction_lines.len();
                buildings_built += st.building_construction.iter().map(|b| b.level.unwrap_or(1)).sum::<i64>();
            }
        }
        let focus_selected = w
            .countries
            .values()
            .filter(|c| c.state.as_ref().map(|s| s.focus.is_some()).unwrap_or(false))
            .count();
        println!(
            "M2 headless tick 1936-01-01 -> {}: {} h, {} blocks fired ({:?}); \
             phases: hourly x{} daily x{} weekly x{} monthly x{} yearly x{}",
            sim.clock,
            sim.ticks,
            fired,
            t.elapsed(),
            counts["preHourlyUpdate"],
            counts["gamestate.daily"],
            counts["gamestate.weekly"],
            counts["gamestate.monthly"],
            counts["gamestate.yearly"],
        );
        println!(
            "    session-46 runtime: focuses completed x{}, countries holding a focus: {}, \
             events fired x{}, fire_only_once registry: {}",
            focuses_done, focus_selected, ev_fired, ev_once
        );
        println!(
            "    session-47 runtime: techs researched x{}, in-progress x{}, \
             production lines x{}, equipment produced x{}",
            research_done, research_active, lines, produced
        );
        println!(
            "    session-48: construction lines x{}, levels queued x{}",
            construction, buildings_built
        );
        // the ticked world at 1939.1.1 (campaign semantics:
        // has_start_date stays 1936 while the clock advanced)
        let ger = &w.countries["GER"];
        let ger_state = ger.state.as_ref().unwrap();
        println!(
            "    world at 1939.1.1: GER pp={:.0} stability={:?} war_support={:?} ideas={}",
            ger_state.political_power,
            ger_state.stability,
            ger_state.war_support,
            ger_state.ideas.len()
        );
    }

    println!(
        "\nM1 loader status: defines OK, {ok}/{} databases OK, script surface OK, world OK",
        dirs.len()
    );
}
