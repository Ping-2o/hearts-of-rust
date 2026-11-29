// production-facts diagnostic
use cw_world::{World, ExecConfig};
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mut w = World::load(std::path::Path::new(&dir)).unwrap();
    let cfg = ExecConfig::default();
    w.execute_start_state(&cfg).unwrap();
    let st = w.countries["GER"].state.clone().unwrap();
    println!("GER owned_states: {}", st.owned_states.len());
    let mut f = 0;
    for id in &st.owned_states {
        f += w.states.get(id).and_then(|s| s.buildings.get("arms_factory")).copied().unwrap_or(0);
    }
    println!("GER arms_factory sum: {f}");
    let mut needs: Vec<String> = Vec::new();
    println!("GER oob refs: {:?}", w.countries["GER"].oobs.iter().map(|r| r.name.clone()).collect::<Vec<_>>());
    for r in &w.countries["GER"].oobs {
        if let Some(o) = w.oobs.get(&r.name) {
            println!("oob {} loaded: {} templates, {} divisions", r.name, o.templates.len(), o.divisions.len());
            for d in &o.divisions {
                if let Some(t) = o.templates.iter().find(|t| t.name == d.template) {
                    for s in t.regiments.iter().chain(t.support.iter()) {
                        if let Some(sub) = w.subunits.get(&s.unit_type) {
                            needs.extend(sub.equipment.keys().cloned());
                        } else {
                            println!("  missing subunit {}", s.unit_type);
                        }
                    }
                }
            }
        } else {
            println!("oob {} NOT LOADED", r.name);
        }
    }
    needs.sort(); needs.dedup();
    println!("needs: {needs:?}");
    for n in &needs {
        let e = w.subunits.values().find(|_| false);
        let _ = e;
        println!("  {n}: subunit? {}", w.subunits.contains_key(n));
    }
}
