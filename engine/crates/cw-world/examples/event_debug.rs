use cw_world::{World, ExecConfig};
fn main() {
    let dir = std::env::var("HOI4_DIR").unwrap();
    let date = std::env::var("DATE").unwrap_or_else(|_| "1936.1.1".into());
    let mut w = World::load(std::path::Path::new(&dir)).unwrap();
    let cfg = ExecConfig {
        start_date: cw_world::GameDate::parse(&date).unwrap(),
        ..ExecConfig::default()
    };
    w.execute_start_state(&cfg).unwrap();
    let db = cw_world::load_event_db(std::path::Path::new(&dir)).unwrap();
    let mut n = 0;
    for (tag, c) in &w.countries {
        if let Some(st) = &c.state {
            for (id, days) in &st.queued_events {
                println!("QUEUED {tag}: {id} days={days:?} resolves={}", db.get(id).is_some());
                n += 1;
            }
            for k in st.skipped_effects.keys().filter(|k| k.contains("event")) {
                println!("UNRESOLVED {tag}: {k}");
            }
        }
    }
    println!("total queued: {n}");
}
