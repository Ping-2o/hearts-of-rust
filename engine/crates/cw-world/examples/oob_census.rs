//! OOB census — evidence tool: totals across all history/units files
//! plus the unresolved-template differential (which template refs do
//! NOT resolve within the union of all loaded OOBs).

fn main() {
    let game_dir = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("HOI4_DIR").ok())
        .expect("pass <game-dir> or set HOI4_DIR");
    let w = cw_world::World::load(std::path::Path::new(&game_dir)).expect("world loads");

    let (mut templates, mut divisions, mut wings, mut fleets, mut task_forces, mut ships) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for o in w.oobs.values() {
        templates += o.templates.len();
        divisions += o.divisions.len();
        wings += o.air_wings.len();
        fleets += o.fleets.len();
        for f in &o.fleets {
            task_forces += f.task_forces.len();
            ships += f.task_forces.iter().map(|t| t.ships.len()).sum::<usize>();
        }
    }
    println!(
        "oobs: {} files, {templates} templates, {divisions} divisions, \
         {wings} air wings, {fleets} fleets, {task_forces} task forces, {ships} ships",
        w.oobs.len()
    );

    // template refs that resolve nowhere in the union of all OOBs
    let all: std::collections::BTreeSet<&str> = w
        .oobs
        .values()
        .flat_map(|o| o.templates.iter().map(|t| t.name.as_str()))
        .collect();
    let mut unresolved = Vec::new();
    for o in w.oobs.values() {
        for d in &o.divisions {
            if !all.contains(d.template.as_str()) {
                unresolved.push(format!("{}: {:?}", o.name, d.template));
            }
        }
    }
    println!("unresolved template refs (union of all oobs): {}", unresolved.len());
    for u in &unresolved {
        println!("  {u}");
    }
}
