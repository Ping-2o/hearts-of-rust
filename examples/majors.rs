// which countries carry major = yes in a real save
use hoi4tools::model::*;
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
    let countries = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("countries"))
        .unwrap();
    let mut majors = Vec::new();
    for c in doc.members(countries.idx) {
        let Some(tag) = c.key.clone() else { continue };
        for m in doc.members(c.idx) {
            if m.key.as_deref() == Some("major") {
                if let Val::Bool(true) = m.val {
                    majors.push(tag.clone());
                }
            }
        }
    }
    majors.sort();
    println!("majors ({})", majors.len());
    for m in majors {
        println!("  {m}");
    }
}
