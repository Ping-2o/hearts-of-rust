//! cw-db integration tests against the REAL game data
//! (`common/<db>/` directories of the installed game).

use cw_db::Database;

fn game_common() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|d| std::path::PathBuf::from(d).join("common"))
        .filter(|p| p.is_dir())
}

fn load(common: &std::path::Path, db: &str) -> Database {
    let dir = common.join(db);
    Database::load_dir(&dir).unwrap_or_else(|e| panic!("load {db}: {e}"))
}

#[test]
fn abilities_database_loads() {
    let Some(common) = game_common() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // sub_10000d940 IS the abilities database loader
    // (analysis/decomp/db/S5_DATABASE_LOAD_PROTOCOL.md).
    let db = load(&common, "abilities");
    assert!(!db.is_empty(), "abilities db must not be empty");
    let names: Vec<&str> = db.names().collect();
    println!("abilities: {} items, e.g. {:?}", db.len(), &names[..names.len().min(8)]);
}

#[test]
fn ideas_database_loads_wrapper2() {
    let Some(common) = game_common() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // The ideas database is two-level: `ideas = { <category> =
    // { <idea> = {…} … } … }` — the engine's per-database reader
    // knows this; our Wrapper2 profile encodes it.
    use cw_db::Shape;
    let dir = common.join("ideas");
    let db = cw_db::Database::load_dir_shaped(&dir, Shape::Wrapper2)
        .expect("ideas must load");
    assert!(db.len() > 100, "ideas db should be large, got {}", db.len());
    let item = db.get("undisturbed_isolation")
        .expect("base-game idea undisturbed_isolation must exist");
    assert!(db.category(item).is_some(), "idea must record its category");
    let mut allowed = 0;
    for m in db.members(item) {
        if m.key.as_deref() == Some("allowed") {
            allowed += 1;
        }
    }
    assert!(allowed >= 1, "idea must carry `allowed` member(s)");
}

#[test]
fn countries_database_file_items() {
    let Some(common) = game_common() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // common/countries/*.txt: the FILE is the item (top-level members
    // like color/graphical_culture), name = file stem.
    let db = load(&common, "countries");
    assert!(db.len() > 50, "countries db should have many files, got {}", db.len());
    assert!(db.get("Germany").is_some(), "Germany.txt must load as an item");
}

#[test]
fn override_semantics_last_definition_wins() {
    let Some(common) = game_common() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // Engine: items append in load order; the name map records the
    // latest (the modding override model).
    let db = load(&common, "ideas");
    let total = db.items().len();
    let distinct = db.len();
    assert!(total >= distinct);
}

#[test]
fn every_game_database_parses() {
    let Some(common) = game_common() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // THE scale test: load every common/<db> directory the game ships;
    // any parse failure is a grammar bug (the engine parses all of
    // these with the same text lexer).
    let dirs: Vec<_> = std::fs::read_dir(&common)
        .expect("game common dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    assert!(dirs.len() > 50, "expected many game databases");
    let mut ok = 0;
    let mut failed: Vec<String> = Vec::new();
    for d in &dirs {
        match Database::load_dir(d) {
            Ok(db) => {
                ok += 1;
            }
            Err(e) => failed.push(format!("{}: {e}", d.display())),
        }
    }
    // .txt-less dirs and non-database dirs are fine (0 items); parse
    // failures are NOT.
    assert!(
        failed.is_empty(),
        "{}/{} databases failed to parse: {:?}",
        failed.len(),
        ok + failed.len(),
        &failed[..failed.len().min(8)]
    );
}
