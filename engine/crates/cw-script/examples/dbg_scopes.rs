fn main() {
    for s in cw_script::scopes() {
        println!("scope {:?}: {} members: {:?}", s.name, s.members.len(),
            s.members.iter().take(3).map(|m| (m.index as u32, m.name.as_str())).collect::<Vec<_>>());
    }
}
