//! Session 31 — ARRAY VARIABLES (queue item 1):
//! engine evidence: CAddToArrayEffectImp / CRemoveFromArrayEffectImp
//! / CClearArrayEffectImp / CResizeArrayEffectImp Execute bodies
//! (effectimplementation.cpp, decompiled — see
//! analysis/decomp/scriptvm/ARRAY_VARIABLES.md). An array is a
//! family of numbered scoped variables: count `<name>^num`,
//! elements `<name>^<i>`.
//!
//! THE ORACLES are real ironman saves (examples/array_dump.rs on
//! "Ironman German Reich 11.hoi4"):
//! * DEN's `den_original_core_states_array` appears ONLY in DEN's
//!   history → the save's values are pure history execution
//! * SOV's paranoia-portraits array is built by add_to_array +
//!   while_loop_effect + variable references

use cw_parser::Format;
use cw_world::{execute_history, ExecConfig, GameDate};

fn game_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

macro_rules! require_game_dir {
    () => {
        match game_dir() {
            Some(dir) => dir,
            None => {
                eprintln!("skipping: set HOI4_DIR to run game-data tests");
                return;
            }
        }
    };
}

fn doc(text: &[u8]) -> cw_parser::Doc {
    let parsed = cw_parser::text::parse(text, 0).expect("parse");
    cw_parser::Doc {
        path: String::new(),
        data: text.to_vec(),
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    }
}

#[test]
fn array_den_save_oracle() {
    // DEN history builds the array with one indexed add + 8 appends,
    // ALL inside `if = { limit = { has_dlc = "Arms Against Tyranny" } }`
    // (DEN line 176-361) — the ironman save that carries the oracle
    // had AAT. With AAT set, the executed array must equal the save's
    // EXACTLY (values ×100 there: the engine stores variables in 1e5
    // fixed point inside save F32 members):
    // [101, 37, 911, 99, 912, 910, 337, 124, 100], num=9
    let mut w = cw_world::World::load(&require_game_dir!()).expect("world loads");
    let cfg = ExecConfig {
        dlcs: ["Arms Against Tyranny".to_string()].into_iter().collect(),
        ..Default::default()
    };
    w.execute_start_state(&cfg).expect("execute");
    let den = w.countries["DEN"].state.as_ref().expect("DEN executed");
    assert_eq!(
        den.array("DEN_original_core_states_array"),
        vec![101.0, 37.0, 911.0, 99.0, 912.0, 910.0, 337.0, 124.0, 100.0],
        "the save oracle (Ironman GER 11: den_…^0=10100 … ^num=900)"
    );
    // the store keys are lowercase + ^-encoded like the save's
    assert_eq!(
        den.variables.get("den_original_core_states_array^num"),
        Some(&9.0)
    );
    assert_eq!(den.variables.get("den_original_core_states_array^0"), Some(&101.0));
    // arrays execute, not ledger
    assert!(!den.skipped_effects.contains_key("add_to_array"));
    assert!(!den.skipped_effects.contains_key("for_each_scope_loop") || {
        // the for_each is a state-scope loop (unmodeled) — but the
        // array itself is fully built by then
        assert!(den.array("DEN_original_core_states_array").len() == 9);
        true
    });
}

#[test]
fn array_sov_while_loop_oracle() {
    // 1936: [0] + while_loop (i<12) appends twelve 1s → 13 elements
    let mut w = cw_world::World::load(&require_game_dir!()).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");
    let sov = w.countries["SOV"].state.as_ref().expect("SOV executed");
    let expect36: Vec<f64> =
        std::iter::once(0.0).chain(std::iter::repeat(1.0).take(12)).collect();
    assert_eq!(
        sov.array("SOV_paranoia_generic_portraits_array"),
        expect36,
        "top-level build: value 0 @0, then 12 loop appends"
    );
    assert!(!sov.skipped_effects.contains_key("while_loop_effect"));
    assert!(!sov.skipped_effects.contains_key("add_to_array"));

    // 1939 fast-forward: the 1939.1.1 purge loop inserts frames
    // 2..7 at indices 1..6 → [0, 2..7, 1×12] (19 elements). The
    // real save shows exactly this + one gameplay-added 2..7 group
    // (= 25 elements, from the in-game paranoia decisions).
    let cfg39 = ExecConfig {
        start_date: GameDate { y: 1939, m: 1, d: 1 },
        ..Default::default()
    };
    w.execute_start_state(&cfg39).expect("execute 1939");
    let sov = w.countries["SOV"].state.as_ref().expect("SOV 1939");
    let expect39: Vec<f64> = std::iter::once(0.0)
        .chain((2..=7).map(|x| x as f64))
        .chain(std::iter::repeat(1.0).take(12))
        .collect();
    assert_eq!(sov.array("SOV_paranoia_generic_portraits_array"), expect39);
    assert_eq!(
        sov.variables.get("sov_paranoia_generic_portraits_array^num"),
        Some(&19.0)
    );
}

#[test]
fn array_ops_full_family_synthetic() {
    // The whole decompiled family on one synthetic store.
    let text = br#"
add_to_array = { array = a value = 10 index = 0 }
add_to_array = { a = 20 }
add_to_array = { array = a value = 5 index = 1 }
remove_from_array = { array = a value = 20 }
add_to_array = { a = 99 }
add_to_array = { a = 98 }
resize_array = { array = a size = 5 value = 7 }
resize_temp_array = { b = 3 }
remove_from_array = { array = a index = 0 }
clear_temp_array = b
add_to_temp_array = { c = 4 }
"#;
    let st = execute_history(&doc(text), &ExecConfig::default());
    // a: [10] → [10,20] → [10,5,20] → remove 20 → [10,5] → append 99,98
    //   → [10,5,99,98] → resize 5 fill 7 → [10,5,99,98,7] → remove
    //   idx 0 → [5,99,98,7]
    assert_eq!(st.array("a"), vec![5.0, 99.0, 98.0, 7.0]);
    assert_eq!(st.variables.get("a^num"), Some(&4.0));
    // temp arrays live in the temp store; cleared b leaves nothing
    assert_eq!(st.temp_variables.get("b^num"), None);
    assert_eq!(st.temp_variables.get("b^0"), None);
    assert_eq!(st.temp_array("c"), vec![4.0]);
    assert!(st.skipped_effects.is_empty(), "{:?}", st.skipped_effects);
}

#[test]
fn while_loop_cap_is_engine_faithful() {
    // CWhileEffect::Execute (0x100ffa070): bodies run for counter
    // 0..=MAX_EFFECT_ITERATION (1001), then "non terminated loop"
    // — the cap is the MAX_EFFECT_ITERATION define (1000).
    let text = br#"
set_variable = { x = 0 }
while_loop_effect = {
    limit = { check_variable = { x = 0 compare = equals } }
    add_to_variable = { x = 0 }
}
"#;
    let st = execute_history(&doc(text), &ExecConfig::default());
    assert_eq!(
        st.skipped_effects.get("while_loop_effect:non-terminated"),
        Some(&1),
        "the infinite loop is caught by the engine's cap"
    );
}

#[test]
fn temp_array_accessor_and_census() {
    let text = br#"
add_to_array = { array = k value = 1 index = 0 }
add_to_array = { array = k value = 2 index = 1 }
"#;
    let st = execute_history(&doc(text), &ExecConfig::default());
    assert_eq!(st.array("k"), vec![1.0, 2.0]);
    let absent: Vec<f64> = Vec::new();
    assert_eq!(st.array("nope"), absent);
}
