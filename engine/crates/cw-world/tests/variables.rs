//! Session 30 — the scoped-variable layer (S7 variables):
//! engine evidence: CSetVariableEffect family + resolver grammar
//! sub_1009300c0 (scopedvariable.cpp); storage empirically
//! confirmed as name-keyed F32 members in saves (USA save carries
//! `senators_total` etc.). Tests: the executed USA start state
//! carries exactly the Congress variables the shipped history
//! sets, and the full op family behaves on a synthetic file.

use cw_parser::Format;
use cw_world::{execute_history, ExecConfig};

fn game_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

#[test]
fn variables_layer_usa_congress() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let mut w = cw_world::World::load(&dir).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");
    let usa = w.countries["USA"].state.as_ref().expect("USA executed");

    // USA_1936.txt sets the Congress variables verbatim
    let expect = [
        ("senators_total", 96.0),
        ("senators_support", 48.0),
        ("representatives_total", 435.0),
        ("representatives_support", 218.0),
        ("quorum_low", 39.0),
        ("quorum_medium", 49.0),
        ("quorum_high", 58.0),
    ];
    for (name, v) in expect {
        assert_eq!(usa.variables.get(name), Some(&v), "USA variable {name}");
    }
    // the variable effects no longer sit in the honesty ledger
    assert!(!usa.skipped_effects.contains_key("set_variable"));
    assert!(!usa.skipped_effects.contains_key("add_to_variable"));
}

#[test]
fn variables_ops_arithmetic_and_forms() {
    // A synthetic country-root file exercising both syntax forms
    // and the whole op family, including bare-name references and
    // the variable triggers inside if/limit.
    let text = br#"
set_variable = { var = a value = 10 }
set_variable = { b = 5 }
add_to_variable = { var = a value = b }
subtract_from_variable = { var = a value = 2 }
multiply_variable = { var = a value = 3 }
divide_variable = { var = a value = 7 }
clamp_variable = { var = a min = 0 max = 10 }
set_temp_variable = { t = a }
add_to_temp_variable = { t = 1 }
set_variable = { var = c value = 100.4 }
round_variable = { var = c }
clear_variable = b
if = { limit = { has_variable = c check_variable = { c = 100 compare = equals } }
    set_variable = { var = gated value = 1 }
}
if = { limit = { check_variable = { var = a value = 11 compare = greater_than } }
    set_variable = { var = not_gated value = 1 }
}
"#;
    let parsed = cw_parser::text::parse(text, 0).expect("parse");
    let doc = cw_parser::Doc {
        path: String::new(),
        data: text.to_vec(),
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    };
    let st = execute_history(&doc, &ExecConfig::default());

    // a: ((10 + 5) - 2) * 3 / 7 = 13/7… = 5.571… → clamp [0,10] → same
    let a = *st.variables.get("a").expect("a set");
    assert!((a - ((10.0 + 5.0 - 2.0) * 3.0 / 7.0)).abs() < 1e-9, "a = {a}");
    assert!(st.variables.get("b").is_none(), "b cleared");
    // c: 100.4 → round → 100
    assert_eq!(st.variables.get("c"), Some(&100.0));
    // t: temp = a + 1
    assert_eq!(st.temp_variables.get("t"), Some(&(a + 1.0)));
    // the gated branch fired (has_variable + check_variable equals)
    assert_eq!(st.variables.get("gated"), Some(&1.0));
    // the not-gated branch did NOT (a < 11)
    assert!(st.variables.get("not_gated").is_none());
    // no variable effects or triggers landed in the honesty ledger
    assert!(!st.skipped_effects.contains_key("set_variable"));
    assert!(st.skipped_triggers.is_empty(), "{:?}", st.skipped_triggers);
}
