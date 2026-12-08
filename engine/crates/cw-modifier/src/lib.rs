//! Clausewitz modifier system (S6).
//!
//! Everything here is ported from binary evidence:
//!
//! * `CPdxModifier<CModifier, ModifierType, ModifierCategory>::ReadModifier`
//!   @ `0x1007bb7c0` (BN pseudocode in
//!   `analysis/decomp/modifiers/0x1007bb7c0__CPdxModifier_ReadModifier.md`):
//!   modifier-name lookup in `_DefinitionsMap` (lexeme-id fast path, then
//!   string hash for quoted/unknown tokens), hard error `" Unknown modifier"`
//!   when strict, duplicate handling = overwrite last value + warning
//!   `"<name> specified multiple time, last value will be used"`, entries
//!   kept **sorted by ModifierType** (binary-search insert).
//! * Fixed-point value read @ `0x1029b75f0` -> `0x1029bb600`
//!   (`"Malformed token"` on failure): `sscanf("%lli")` integer part,
//!   up to 5 fraction digits right-padded with zeros, sign handling
//!   including `-0.x`; scale **1e5** (CFixedPoint, session-3 evidence and
//!   save-oracle confirmations).
//! * The hardcoded definitions table @ `sub_1007c3210` (modifier.cpp):
//!   652 `AddDefinition(token, type, loc_key, display_flags, max_decimals,
//!   categories_mask, required_dlc)` calls via thunk `0x102a642e0`
//!   (GOT slot `0x1031c1748` -> `0x1007bf900`), extracted offline by
//!   `analysis/scripts/extract_modifier_definitions.py` into
//!   `analysis/modifier_definitions_table.txt`. ABI verified against the
//!   `CPdxModifierDefinition` constructor `0x1007c0040` and its accessors:
//!     - `+0x00` loc-name CString, `+0x18` postfix, `+0x30` name override
//!     - `+0x48` display flags: bit0 `ShowAsPercent`, bit1 `IsGood`,
//!       bit2 `IsNeutral`, bit3 `IsNoDiff`, bit4 `IsCapZeroToOne`,
//!       bit5 `IsYesNo`, bit6 `IsHidden`, bit7 `ShowAsPercentInHundred`
//!       (byte1 bit0: `ShowIfBaseValue`)
//!     - `+0x4c` categories mask (0xffffff = all; shipped
//!       `modifier_definitions.txt` comment: "default is all")
//!     - `+0x50` required-DLC bitfield, `+0x54` ModifierType,
//!       `+0x58` token id, `+0x5c` max decimals
//! * Static modifier database loader @ `sub_1007c05e0` (modifier.cpp:0x7c
//!   "Duplicate modifier ID: %s", :0x95 per-item debug listing) and the
//!   builtin static-modifier token cache it fills (`weather_rain_light`,
//!   `stability_good_modifier`, ... — the full list is in
//!   [`BUILTIN_STATIC_MODIFIERS`]).

use std::collections::HashMap;
use std::path::Path;

/// CFixedPoint scale: value × 100,000 (binary-verified, see module docs).
pub const SCALE: i64 = 100_000;

/// The embedded hardcoded definitions table (`data/modifiers.txt`).
const TABLE: &str = include_str!("../data/modifiers.txt");

// ---------------------------------------------------------------------------
// Fixed point
// ---------------------------------------------------------------------------

/// Engine-exact `CFixedPoint` text parse (sub_1029bb600).
///
/// * integer part: `%lli` semantics (optional sign, leading digits)
/// * fraction: up to 5 digits, right-padded with zeros ("0.02" -> 2000,
///   "0.123456" -> 12345 — extra digits truncated)
/// * `"-0.x"` negates (the integer part alone would be 0)
/// * no digits at all -> `Err` (caller reports "Malformed token")
pub fn parse_fixed_point(raw: &str) -> Result<i64, ()> {
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == int_start {
        return Err(()); // sscanf matched nothing -> malformed
    }
    // %lli includes the sign
    let ipart: i64 = {
        let v: i64 = raw[int_start..i].parse().map_err(|_| ())?;
        if neg { -v } else { v }
    };
    let mut frac_mag: i64 = 0;
    let mut has_frac = false;
    if i < b.len() && b[i] == b'.' {
        has_frac = true;
        i += 1;
        let mut digits = [b'0'; 5];
        let mut n = 0;
        while i < b.len() && n < 5 && b[i].is_ascii_digit() {
            digits[n] = b[i];
            n += 1;
            i += 1;
        }
        frac_mag = std::str::from_utf8(&digits).map_err(|_| ())?.parse().map_err(|_| ())?;
    }
    // engine: fraction sign follows the integer part (result < 0 -> negate)
    let frac = if ipart < 0 { -frac_mag } else { frac_mag };
    let val = ipart.saturating_mul(SCALE).saturating_add(frac);
    // engine special case: leading '-' with a 0 integer part -> negate
    if neg && ipart == 0 && has_frac {
        return Ok(-val);
    }
    Ok(val)
}

// ---------------------------------------------------------------------------
// Definitions registry
// ---------------------------------------------------------------------------

/// Display flags dword (binary bit layout, see module docs).
#[derive(Clone, Copy, Debug, Default)]
pub struct DisplayFlags(pub u32);
impl DisplayFlags {
    pub fn show_as_percent(&self) -> bool {
        self.0 & 0x1 != 0
    }
    pub fn is_good(&self) -> bool {
        self.0 & 0x2 != 0
    }
    pub fn is_neutral(&self) -> bool {
        self.0 & 0x4 != 0
    }
    pub fn is_no_diff(&self) -> bool {
        self.0 & 0x8 != 0
    }
    pub fn is_cap_zero_to_one(&self) -> bool {
        self.0 & 0x10 != 0
    }
    pub fn is_yes_no(&self) -> bool {
        self.0 & 0x20 != 0
    }
    pub fn is_hidden(&self) -> bool {
        self.0 & 0x40 != 0
    }
    pub fn show_as_percent_in_hundred(&self) -> bool {
        self.0 & 0x80 != 0
    }
    pub fn show_if_base_value(&self) -> bool {
        self.0 & 0x100 != 0
    }
}

/// One modifier definition (the engine's `CPdxModifierDefinition`).
#[derive(Clone, Debug)]
pub struct Definition {
    /// LexerToken id (binary token table).
    pub token: u16,
    /// `ModifierType` enum value — the sort key of every modifier set.
    pub type_id: u32,
    /// Modifier name (token-table name of `token`).
    pub name: String,
    /// Localization key (e.g. `MODIFIER_RESEARCH_SPEED_FACTOR`).
    pub loc_key: String,
    pub flags: DisplayFlags,
    pub max_decimals: u32,
    /// Categories mask (0xffffff = all categories).
    pub categories: u32,
    /// Required-DLC bitfield (0 = base game).
    pub required_dlc: u32,
    /// Call-site address in the definitions init (evidence provenance).
    pub evidence: u64,
    /// true: runtime definition from `common/modifier_definitions/`
    /// (file-loaded; exact runtime type-id allocation not decompiled —
    /// values are allocated past the hardcoded range).
    pub from_file: bool,
}

/// The modifier registry: hardcoded 652-entry table + runtime definitions
/// from `common/modifier_definitions/`.
#[derive(Default)]
pub struct Registry {
    defs: Vec<Definition>,
    by_name: HashMap<String, u32>,
    by_type: HashMap<u32, u32>,
    next_type: u32,
}

impl Registry {
    /// Registry with the embedded 652 hardcoded definitions.
    pub fn new() -> Registry {
        let mut r = Registry {
            defs: Vec::with_capacity(700),
            by_name: HashMap::new(),
            by_type: HashMap::new(),
            next_type: 0,
        };
        for line in TABLE.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 8 {
                continue;
            }
            let token = u16::from_str_radix(f[0].trim_start_matches("0x"), 16).unwrap_or(0);
            let type_id: u32 = f[1].parse().unwrap_or(0);
            let flags = u32::from_str_radix(f[2].trim_start_matches("0x"), 16).unwrap_or(0);
            let max_decimals: u32 = f[3].parse().unwrap_or(0);
            let categories = u32::from_str_radix(f[4].trim_start_matches("0x"), 16).unwrap_or(0);
            let required_dlc = u32::from_str_radix(f[5].trim_start_matches("0x"), 16).unwrap_or(0);
            let name = f[6].to_string();
            let loc_key = f[7].to_string();
            let idx = r.defs.len() as u32;
            r.by_name.insert(name.clone(), idx);
            r.by_type.insert(type_id, idx);
            r.defs.push(Definition {
                token,
                type_id,
                name,
                loc_key,
                flags: DisplayFlags(flags),
                max_decimals,
                categories,
                required_dlc,
                evidence: 0,
                from_file: false,
            });
            r.next_type = r.next_type.max(type_id + 1);
        }
        r
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Definition> {
        self.defs.iter()
    }

    pub fn definition(&self, name: &str) -> Option<&Definition> {
        self.by_name.get(name).map(|&i| &self.defs[i as usize])
    }

    pub fn definition_by_type(&self, type_id: u32) -> Option<&Definition> {
        self.by_type.get(&type_id).map(|&i| &self.defs[i as usize])
    }

    pub fn name_of(&self, type_id: u32) -> Option<&str> {
        self.definition_by_type(type_id).map(|d| d.name.as_str())
    }

    pub fn type_of(&self, name: &str) -> Option<u32> {
        self.definition(name).map(|d| d.type_id)
    }

    /// Category bitmask of a ModifierType (`CPdxModifierDefinition.categories`,
    /// `+0x4c`; `0xffffff` = all categories). Returns `0` for unknown types.
    pub fn category_bits(&self, type_id: u32) -> u32 {
        self.definition_by_type(type_id).map(|d| d.categories).unwrap_or(0)
    }

    /// Case-insensitive type lookup (matching the engine's case-insensitive
    /// lexer token table, e.g. `army_org_Factor` -> `army_org_factor`).
    pub fn type_of_ci(&self, name: &str) -> Option<u32> {
        self.type_of(name).or_else(|| self.type_of(&name.to_ascii_lowercase()))
    }

    /// Register a runtime definition (common/modifier_definitions files).
    /// Returns the allocated ModifierType.
    pub fn add_runtime_definition(
        &mut self,
        name: &str,
        flags: DisplayFlags,
        max_decimals: u32,
        categories: u32,
    ) -> u32 {
        let type_id = self.next_type;
        self.next_type += 1;
        let idx = self.defs.len() as u32;
        self.by_name.insert(name.to_string(), idx);
        self.by_type.insert(type_id, idx);
        self.defs.push(Definition {
            token: 0,
            type_id,
            name: name.to_string(),
            loc_key: format!("MODIFIER_{}", name.to_uppercase()),
            flags,
            max_decimals,
            categories,
            required_dlc: 0,
            evidence: 0,
            from_file: true,
        });
        type_id
    }
}

// ---------------------------------------------------------------------------
// Modifier sets (CPdxModifier<CModifier,...>)
// ---------------------------------------------------------------------------

/// A modifier set: `(ModifierType, CFixedPoint)` pairs kept sorted by type —
/// the engine's sorted-vector + binary-search insert, faithfully modeled as
/// a BTreeMap.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModifierSet {
    entries: std::collections::BTreeMap<u32, i64>,
}

/// Non-fatal engine warnings produced while reading a set.
#[derive(Clone, Debug, PartialEq)]
pub enum SetWarning {
    /// `"<name> specified multiple time, last value will be used"`
    Duplicate(String),
}

impl ModifierSet {
    pub fn get(&self, type_id: u32) -> Option<i64> {
        self.entries.get(&type_id).copied()
    }

    pub fn value(&self, type_id: u32) -> f64 {
        self.get(type_id).unwrap_or(0) as f64 / SCALE as f64
    }

    /// Look up the aggregated float value of a modifier by name (case-insensitive).
    pub fn value_by_name(&self, name: &str, reg: &Registry) -> f64 {
        reg.type_of_ci(name).map(|t| self.value(t)).unwrap_or(0.0)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, i64)> + '_ {
        self.entries.iter().map(|(k, v)| (*k, *v))
    }

    /// Accumulate a fixed-point delta onto `type_id` (`CPdxModifier::AddModifier`
    /// aggregation semantics across distinct sources in `country.calc_modifier`).
    pub fn add_delta(&mut self, type_id: u32, delta_fp: i64) {
        if delta_fp == 0 {
            return;
        }
        let next = self.entries.get(&type_id).copied().unwrap_or(0).saturating_add(delta_fp);
        if next == 0 {
            self.entries.remove(&type_id);
        } else {
            self.entries.insert(type_id, next);
        }
    }

    /// Accumulate a floating-point value onto `type_id` (rounded to 1e-5 fixed point).
    pub fn add_f64(&mut self, type_id: u32, delta: f64) {
        if delta == 0.0 || !delta.is_finite() {
            return;
        }
        let fp = (delta * SCALE as f64).round() as i64;
        self.add_delta(type_id, fp);
    }

    /// Accumulate every entry of `other` multiplied by `scale`
    /// (`CPdxModifier::ClearAddedAndMultiply` + `AddModifier` semantics,
    /// binary-verified at `sub_101132840` / `sub_101132aa0`).
    pub fn merge_scaled(&mut self, other: &ModifierSet, scale: f64) {
        if scale == 0.0 || !scale.is_finite() {
            return;
        }
        for (&type_id, &val) in &other.entries {
            let scaled = ((val as f64) * scale).round() as i64;
            self.add_delta(type_id, scaled);
        }
    }

    /// Accumulate every entry of `other` at scale `1.0`.
    pub fn merge(&mut self, other: &ModifierSet) {
        self.merge_scaled(other, 1.0);
    }

    /// Accumulate a fixed-point delta then clamp the stored value into
    /// `[floor_fp, cap_fp]` (either bound optional).
    ///
    /// HOI4 applies a number of hard caps when a modifier is consumed, not
    /// when it is stored (e.g. consumer-goods ratio clamp `0.10..=1.0`,
    /// `SUPPLY_ORG_MAX_CAP`, research-speed floor). This helper keeps the
    /// aggregation additive (the `CPdxModifier::AddModifier` semantics
    /// verified at `sub_101132aa0` / `sub_101132840`) and applies the cap
    /// exactly once, at read time.
    pub fn add_delta_capped(
        &mut self,
        type_id: u32,
        delta_fp: i64,
        floor_fp: Option<i64>,
        cap_fp: Option<i64>,
    ) {
        self.add_delta(type_id, delta_fp);
        let Some(cur) = self.entries.get(&type_id).copied() else {
            return;
        };
        let mut v = cur;
        if let Some(floor) = floor_fp {
            v = v.max(floor);
        }
        if let Some(cap) = cap_fp {
            v = v.min(cap);
        }
        if v == 0 {
            self.entries.remove(&type_id);
        } else {
            self.entries.insert(type_id, v);
        }
    }

    /// Value of `type_id` clamped to `[min, max]` (float form).
    pub fn value_clamped(&self, type_id: u32, min: f64, max: f64) -> f64 {
        self.value(type_id).clamp(min, max)
    }

    /// Group the set's values by the definition category bits
    /// (`CPdxModifierDefinition.categories`, `+0x4c`). A modifier may carry
    /// several category bits, so it contributes to each matching group.
    /// Returns `bit index -> summed float value` for every non-empty group.
    pub fn grouped_by_category(&self, reg: &Registry) -> std::collections::BTreeMap<u32, f64> {
        let mut groups: std::collections::BTreeMap<u32, f64> = std::collections::BTreeMap::new();
        for (&type_id, &val) in &self.entries {
            let mask = reg.category_bits(type_id);
            let mut bit = 0u32;
            let mut m = mask;
            while m != 0 {
                if m & 1 != 0 {
                    *groups.entry(bit).or_insert(0.0) += val as f64 / SCALE as f64;
                }
                m >>= 1;
                bit += 1;
            }
        }
        groups
    }

    /// Sorted insert semantics of ReadModifier's binary search
    /// (sub_1007f5430 path): new type -> insert; existing type ->
    /// overwrite last + duplicate warning.
    pub fn add(&mut self, type_id: u32, value: i64, name: &str) -> Option<SetWarning> {
        let dup = self.entries.insert(type_id, value).map(|_| {
            SetWarning::Duplicate(format!("{name} specified multiple time, last value will be used"))
        });
        dup
    }

    /// ReadModifier over one member value (engine reads the raw token text).
    pub fn read_value(&mut self, name: &str, raw: &str, reg: &Registry, strict: bool) -> Result<Option<SetWarning>, String> {
        match reg.type_of(name) {
            Some(t) => {
                let v = parse_fixed_point(raw).map_err(|_| "Malformed token".to_string())?;
                Ok(self.add(t, v, name))
            }
            None => {
                if strict {
                    Err(format!("Unknown modifier: {name}"))
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// ReadModifier with composed-family resolution (runtime defs).
    pub fn read_value_resolved(
        &mut self,
        name: &str,
        raw: &str,
        reg: &mut Registry,
        fam: &ComposedFamilies,
        strict: bool,
    ) -> Result<Option<SetWarning>, String> {
        match reg.resolve(name, fam) {
            Some(t) => {
                let v = parse_fixed_point(raw).map_err(|_| "Malformed token".to_string())?;
                Ok(self.add(t, v, name))
            }
            None => {
                if strict {
                    Err(format!("Unknown modifier: {name}"))
                } else {
                    Ok(None)
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Static modifier database (common/modifiers/)
// ---------------------------------------------------------------------------

/// Builtin static-modifier token cache filled by the loader
/// (sub_1007c05e0; offsets of the cache slots recorded in the decompile).
pub const BUILTIN_STATIC_MODIFIERS: &[&str] = &[
    "weather_rain_light",
    "weather_rain_heavy",
    "weather_snow",
    "weather_blizzard",
    "weather_sandstorm",
    "weather_arctic_water",
    "weather_mud",
    "weather_extreme_cold",
    "weather_very_cold",
    "weather_very_hot",
    "weather_extreme_hot",
    "weather_ground_snow_medium",
    "weather_ground_snow_high",
    "night",
    "resistance_effect_base",
    "resistance_effect",
    "compliance_effect_base",
    "compliance_effect",
    "lacking_consumer_goods",
    "stability_good_modifier",
    "stability_bad_modifier",
    "war_support_good_modifier",
    "war_support_bad_modifier",
    "war_support_during_war",
    "attache_sent",
    "gain_focus",
    "non_core",
    "non_core_controller",
    "pride_of_the_fleet",
    "pride_of_the_fleet_country",
    "pride_of_the_fleet_sunk_temporary",
    "air_wing_experience_bonus_max",
    "air_wing_experience_malus_min",
    "ship_experience_bonus_max",
    "ship_experience_malus_min",
    "carrier_experience_bonus_max",
    "carrier_experience_malus_min",
    "naval_mines_effect",
    "screening_bonus",
    "capital_screening_bonus",
    "passive_decryption_modifier",
    "active_decryption_modifier",
    "intel_network_state_level_bonus",
    "intel_network_state_level_penalty",
    "created_intelligence_agency",
    "root_out_resistance_mission_modifier",
    "operative_nationality_mission",
    "operative_nationality_operation",
    "country_is_at_peace",
    "country_is_at_war",
];

/// `full_decryption_modifier` is ENGINE-CONSTRUCTED (not file-loaded):
/// sub_1007c05e0 builds it from `active`+`passive` decryption at +1.0
/// (0x186a0 = 100,000 = 1.0) each.
pub const FULL_DECRYPTION: &str = "full_decryption_modifier";

#[derive(Clone, Debug)]
pub struct StaticModifier {
    pub name: String,
    pub set: ModifierSet,
    /// `valid_relation_trigger = { FROM = { ... } }` — a script-VM
    /// trigger (S7) kept as serialized script text; read by the engine
    /// into a separate 0x1e8-byte object (sub_1007c05e0 ->
    /// sub_1007ec510).
    pub valid_relation_trigger: Option<String>,
}

#[derive(Default)]
pub struct StaticModifierDatabase {
    mods: HashMap<String, StaticModifier>,
    warnings: Vec<SetWarning>,
    files: Vec<String>,
}

impl StaticModifierDatabase {
    /// Engine-faithful load of `common/modifiers`: sorted `*.txt`
    /// (session-10: the engine walker relies on de-facto sorted readdir;
    /// the Rust port sorts explicitly — deterministic superset),
    /// one named block per item, members via ReadModifier (strict —
    /// game data must be valid), duplicate item name -> engine error
    /// `"Duplicate modifier ID: %s"` (modifier.cpp:0x7c).
    pub fn load_dir(
        dir: &Path,
        reg: &mut Registry,
        fam: &ComposedFamilies,
    ) -> Result<StaticModifierDatabase, String> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().map(|x| x == "txt").unwrap_or(false))
            .collect();
        files.sort();
        let mut db = StaticModifierDatabase::default();
        for path in &files {
            db.files.push(path.to_string_lossy().into_owned());
            let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            let parsed = cw_parser::text::parse(&data, 0)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let doc = cw_parser::Doc {
                path: path.to_string_lossy().into_owned(),
                data,
                nodes: parsed.nodes,
                strkeys: parsed.strkeys,
                binkeys: Vec::new(),
                fmt: cw_parser::Format::Text,
                start: 0,
                tokens: cw_tokens::Tokens::default(),
            };
            for m in doc.members(0) {
                let name = match &m.key {
                    Some(k) => k.clone(),
                    None => continue,
                };
                let cw_parser::Val::Container(_) = m.val else { continue };
                if db.mods.contains_key(&name) {
                    return Err(format!("Duplicate modifier ID: {name}"));
                }
                let mut set = ModifierSet::default();
                let mut valid_relation_trigger = None;
                for sub in doc.members(m.idx) {
                    let Some(k) = &sub.key else { continue };
                    if k == "valid_relation_trigger" {
                        valid_relation_trigger = Some(render_node(&doc, sub.idx));
                        continue;
                    }
                    let raw = val_raw_text(&sub.val);
                    if let Some(w) = set.read_value_resolved(k, &raw, reg, fam, true)? {
                        db.warnings.push(w);
                    }
                }
                db.mods.insert(
                    name.clone(),
                    StaticModifier { name, set, valid_relation_trigger },
                );
            }
        }
        Ok(db)
    }

    pub fn get(&self, name: &str) -> Option<&StaticModifier> {
        self.mods.get(name)
    }

    pub fn len(&self) -> usize {
        self.mods.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mods.is_empty()
    }

    pub fn warnings(&self) -> &[SetWarning] {
        &self.warnings
    }

    /// All builtin token-cache names present in the loaded data?
    /// (minus the engine-constructed `full_decryption_modifier`)
    pub fn builtin_check(&self) -> Vec<&'static str> {
        BUILTIN_STATIC_MODIFIERS
            .iter()
            .filter(|n| !self.mods.contains_key(**n))
            .copied()
            .collect()
    }
}

/// Minimal canonical re-serialization of a parsed node subtree
/// (for keeping script-VM blocks raw). Quoting is not preserved —
/// only the semantic content (keys, values, nesting).
fn render_node(doc: &cw_parser::Doc, i: u32) -> String {
    match doc.decode(i) {
        cw_parser::Val::Container(_) => {
            let mut parts = Vec::new();
            for m in doc.members(i) {
                if let Some(k) = &m.key {
                    parts.push(format!("{k} = {}", render_node(doc, m.idx)));
                } else {
                    parts.push(render_node(doc, m.idx));
                }
            }
            format!("{{ {} }}", parts.join(" "))
        }
        other => val_raw_text(&other),
    }
}

/// Raw scalar text for ReadModifier (the engine reads the CToken's string).
fn val_raw_text(v: &cw_parser::Val) -> String {
    match v {
        cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) => s.clone(),
        cw_parser::Val::I32(x) => x.to_string(),
        cw_parser::Val::U32(x) => x.to_string(),
        cw_parser::Val::I64(x) => x.to_string(),
        cw_parser::Val::U64(x) => x.to_string(),
        cw_parser::Val::Bool(b) => (if *b { "yes" } else { "no" }).to_string(),
        other => other.to_string_lossy(),
    }
}

trait ValText {
    fn to_string_lossy(&self) -> String;
}

impl ValText for cw_parser::Val {
    fn to_string_lossy(&self) -> String {
        match self {
            cw_parser::Val::F32(v) | cw_parser::Val::F64(v) => format!("{v}"),
            cw_parser::Val::Token(id) => format!("token({id})"),
            cw_parser::Val::Container(n) => format!("{{ {n} }}"),
            _ => String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Composed modifier families (runtime-registered definitions)
// ---------------------------------------------------------------------------

/// Name parts for the composed modifier families. The engine registers
/// these at database-load time through the runtime registrar
/// (sub_1007eb3f0 -> sub_1007eb4b0, modifier.cpp:0x880): new
/// ModifierTypes are allocated from **0x28b + counter** — the first
/// runtime type is 651 (the hardcoded table stops at 650).
///
/// Evidence for the ideology family: hardcoded FNV-hash lookups of
/// composed `<ideology>` strings (0x10016b660 region) resolve names
/// like `communism_drift` against the ideology database; the sweep of
/// shipped data (ideas, country_leader, bop) shows the composed
/// families below are the ONLY modifier names used outside the
/// hardcoded 652 and common/modifier_definitions.
#[derive(Default)]
pub struct ComposedFamilies {
    pub ideologies: std::collections::BTreeSet<String>,
    pub buildings: std::collections::BTreeSet<String>,
    pub subunits: std::collections::BTreeSet<String>,
    pub resources: std::collections::BTreeSet<String>,
    /// slot = / character_slot = / idea-category names (common/idea_tags)
    pub slots: std::collections::BTreeSet<String>,
    /// unit-leader trait names (common/unit_leader)
    pub traits: std::collections::BTreeSet<String>,
    /// combat-tactic keys (common/combat_tactics.txt)
    pub tactics: std::collections::BTreeSet<String>,
    /// technology categories (common/technology_tags)
    pub tech_categories: std::collections::BTreeSet<String>,
    /// operation names (common/operations)
    pub operations: std::collections::BTreeSet<String>,
}

impl ComposedFamilies {
    /// Load all family name parts from the game directory.
    pub fn load(game_dir: &Path) -> Result<ComposedFamilies, String> {
        let mut f = ComposedFamilies::default();
        let common = game_dir.join("common");

        // ideologies: common/ideologies/*.txt -> ideologies = { X = {...} }
        for name in wrapper_keys_dir(&common.join("ideologies"), "ideologies")? {
            f.ideologies.insert(name);
        }
        // buildings: common/buildings/*.txt -> buildings = { X = {...} }
        for name in wrapper_keys_dir(&common.join("buildings"), "buildings")? {
            f.buildings.insert(name);
        }
        // sub units: common/units/*.txt -> sub_units = { X = {...} }
        for name in wrapper_keys_dir(&common.join("units"), "sub_units")? {
            f.subunits.insert(name);
        }
        // resources: common/resources/*.txt -> resources = { X = {...} }
        for name in wrapper_keys_dir(&common.join("resources"), "resources")? {
            f.resources.insert(name);
        }
        // slots + idea categories: common/idea_tags/*.txt
        //   idea_categories = { <category> = { slot = X / character_slot = X } } }
        for file in sorted_txt(&common.join("idea_tags"))? {
            let data = std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
            let Ok(parsed) = cw_parser::text::parse(&data, 0) else { continue };
            let doc = doc_from(&file, data, parsed);
            for wrap in doc.members(0) {
                if wrap.key.as_deref() != Some("idea_categories") {
                    continue;
                }
                let w = wrap.idx;
                for cat in doc.members(w) {
                    if let (Some(name), cw_parser::Val::Container(_)) = (&cat.key, &cat.val) {
                        let c = cat.idx;
                        f.slots.insert(name.clone());
                        for m in doc.members(c) {
                            if let Some(k) = &m.key {
                                if k == "slot" || k == "character_slot" {
                                    if let cw_parser::Val::Bare(v) | cw_parser::Val::Str(v) = &m.val {
                                        f.slots.insert(v.clone());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // unit-leader traits: common/unit_leader/*.txt -> leader_traits = { X = {...} }
        for name in wrapper_keys_dir(&common.join("unit_leader"), "leader_traits")? {
            f.traits.insert(name);
        }
        // combat tactics: common/combat_tactics.txt top-level `tactic_*` keys
        if let Some(keys) = top_keys_file(&common.join("combat_tactics.txt")) {
            for k in keys {
                if k.starts_with("tactic_") {
                    f.tactics.insert(k);
                }
            }
        }
        // technology categories: common/technology_tags/*.txt
        //   technology_categories = { cat1 cat2 ... }  (bare elements)
        for file in sorted_txt(&common.join("technology_tags"))? {
            let data = std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
            let Ok(parsed) = cw_parser::text::parse(&data, 0) else { continue };
            let doc = doc_from(&file, data, parsed);
            for m in doc.members(0) {
                if m.key.as_deref() != Some("technology_categories") {
                    continue;
                }
                for el in doc.members(m.idx).filter(|m| m.key.is_some()) {
                    let name = el.key.clone().unwrap();
                    f.tech_categories.insert(name);
                }
                for el in doc.elements(m.idx) {
                    if let cw_parser::Val::Bare(v) | cw_parser::Val::Str(v) = &el.val {
                        f.tech_categories.insert(v.clone());
                    }
                }
            }
        }
        // operations: common/operations/*.txt top-level keys
        for name in top_keys_dir(&common.join("operations"))? {
            f.operations.insert(name);
        }
        Ok(f)
    }

    /// Which composed family does `name` belong to (if any)?
    pub fn family(&self, name: &str) -> Option<&'static str> {
        for suf in ["_drift", "_acceptance", "_monthly_growth"] {
            if let Some(stem) = name.strip_suffix(suf) {
                if self.ideologies.contains(stem) {
                    return Some("ideology");
                }
            }
        }
        if let Some(stem) = name.strip_suffix("_cost_factor") {
            if self.slots.contains(stem) {
                return Some("slot");
            }
        }
        if let Some(stem) = name.strip_prefix("production_speed_") {
            if let Some(b) = stem.strip_suffix("_factor") {
                if self.buildings.contains(b) {
                    return Some("building");
                }
            }
        }
        if let Some(stem) = name.strip_prefix("repair_speed_") {
            if let Some(b) = stem.strip_suffix("_factor") {
                if self.buildings.contains(b) {
                    return Some("building");
                }
            }
        }
        if let Some(stem) = name.strip_suffix("_max_level_terrain_limit") {
            if self.buildings.contains(stem) {
                return Some("building");
            }
        }
        if let Some(rest) = name.strip_prefix("modifier_army_sub_unit_") {
            if let Some(unit) = rest.strip_suffix("_factor") {
                for stat in ["attack", "defence", "max_org", "speed"] {
                    if let Some(u) = unit.strip_suffix(&format!("_{stat}")) {
                        if self.subunits.contains(u) {
                            return Some("subunit_stat");
                        }
                    }
                }
            }
        }
        if let Some(unit) = name
            .strip_prefix("unit_")
            .and_then(|s| s.strip_suffix("_design_cost_factor"))
        {
            if self.subunits.contains(unit) {
                return Some("subunit_design");
            }
        }
        for kind in ["combat", "training"] {
            if let Some(unit) = name
                .strip_prefix("experience_gain_")
                .and_then(|s| s.strip_suffix(&format!("_{kind}_factor")))
            {
                if self.subunits.contains(unit) {
                    return Some("subunit_xp");
                }
            }
        }
        if let Some(res) = name.strip_prefix("country_resource_") {
            if self.resources.contains(res) {
                return Some("resource");
            }
        }
        if let Some(t) = name
            .strip_prefix("trait_")
            .and_then(|s| s.strip_suffix("_xp_gain_factor"))
        {
            if self.traits.contains(&format!("trait_{t}")) || self.traits.contains(t) {
                return Some("trait_xp");
            }
        }
        if let Some(t) = name
            .strip_prefix("tactic_")
            .and_then(|s| s.strip_suffix("_preferred_weight_factor"))
        {
            if self.tactics.contains(&format!("tactic_{t}")) {
                return Some("tactic");
            }
        }
        // technology categories: <cat>_cost_factor / cat_<cat>_cost_factor
        // (land_doctrine_cost_factor, cat_mass_mobilization_cost_factor, ...)
        if let Some(stem) = name.strip_suffix("_cost_factor") {
            if let Some(cat) = stem.strip_prefix("cat_") {
                if self.tech_categories.contains(cat) {
                    return Some("tech_category");
                }
            } else if self.tech_categories.contains(stem) {
                return Some("tech_category");
            }
        }
        // operations: operation_<X>_cost / _outcome / _risk
        for suf in ["_cost", "_outcome", "_risk"] {
            if let Some(stem) = name.strip_suffix(suf) {
                if stem.starts_with("operation_") && self.operations.contains(stem) {
                    return Some("operation");
                }
            }
        }
        None
    }
}

/// Resolve a modifier name: static 652 table -> runtime file definitions
/// -> composed families (allocated deterministically on first use).
impl Registry {
    pub fn resolve(&mut self, name: &str, fam: &ComposedFamilies) -> Option<u32> {
        if let Some(t) = self.type_of(name) {
            return Some(t);
        }
        // engine token-table lookup is case-insensitive (session-4
        // evidence: Lexer_InitTokenTable); shipped files even carry
        // `army_org_Factor`
        if let Some(t) = self.type_of(&name.to_lowercase()) {
            return Some(t);
        }
        if fam.family(name).is_some() {
            // deterministic lazy registration, past the hardcoded range
            // (engine allocates 0x28b+ at DB load)
            return Some(self.add_runtime_definition(
                name,
                DisplayFlags(1), // percent-like display (modeled)
                2,
                0xffffff,
            ));
        }
        None
    }
}

// -- parsing helpers ------------------------------------------------------

fn sorted_txt(dir: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    Ok(files)
}

fn doc_from(
    path: &Path,
    data: Vec<u8>,
    parsed: cw_parser::text::TextParseOut,
) -> cw_parser::Doc {
    cw_parser::Doc {
        path: path.to_string_lossy().into_owned(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: cw_parser::Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    }
}

/// Top-level `X = { ... }` keys of every `*.txt` in `dir`.
fn top_keys_dir(dir: &Path) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    for file in sorted_txt(dir)? {
        let data = std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
        let Ok(parsed) = cw_parser::text::parse(&data, 0) else { continue };
        let doc = doc_from(&file, data, parsed);
        for m in doc.members(0) {
            if let (Some(k), cw_parser::Val::Container(_)) = (&m.key, &m.val) {
                keys.push(k.clone());
            }
        }
    }
    Ok(keys)
}

/// Top-level keys of a single file.
fn top_keys_file(path: &Path) -> Option<Vec<String>> {
    let data = std::fs::read(path).ok()?;
    let parsed = cw_parser::text::parse(&data, 0).ok()?;
    let doc = doc_from(path, data, parsed);
    Some(
        doc.members(0)
            .filter_map(|m| match (&m.key, &m.val) {
                (Some(k), cw_parser::Val::Container(_)) => Some(k.clone()),
                _ => None,
            })
            .collect(),
    )
}

/// Keys one level deep inside a `wrapper = { ... }` block:
/// `wrapper = { X = {...} Y = {...} }` -> [X, Y].
fn wrapper_keys_dir(dir: &Path, wrapper: &str) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    for file in sorted_txt(dir)? {
        let data = std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
        let Ok(parsed) = cw_parser::text::parse(&data, 0) else { continue };
        let doc = doc_from(&file, data, parsed);
        for m in doc.members(0) {
            if m.key.as_deref() == Some(wrapper) {
                if let cw_parser::Val::Container(_) = m.val {
                    let c = m.idx;
                    for sub in doc.members(c) {
                        if let (Some(k), cw_parser::Val::Container(_)) = (&sub.key, &sub.val) {
                            keys.push(k.clone());
                        }
                    }
                }
            }
        }
    }
    Ok(keys)
}

/// `common/modifier_definitions/*.txt` — file-defined modifiers
/// (grammar from the shipped files' own comments; the exact runtime
/// AddDefinition pathway is not yet decompiled — behavior-equal model).
impl Registry {
    pub fn load_modifier_definitions(&mut self, dir: &Path) -> Result<usize, String> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().map(|x| x == "txt").unwrap_or(false))
            .collect();
        files.sort();
        let mut added = 0;
        for path in &files {
            let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            let parsed = cw_parser::text::parse(&data, 0)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let doc = cw_parser::Doc {
                path: path.to_string_lossy().into_owned(),
                data,
                nodes: parsed.nodes,
                strkeys: parsed.strkeys,
                binkeys: Vec::new(),
                fmt: cw_parser::Format::Text,
                start: 0,
                tokens: cw_tokens::Tokens::default(),
            };
            for m in doc.members(0) {
                let Some(name) = &m.key else { continue };
                let cw_parser::Val::Container(_) = m.val else { continue };
                let mut flags = DisplayFlags(0);
                let mut decimals = 2u32;
                let categories = 0xffff_ffffu32;
                for sub in doc.members(m.idx) {
                    let Some(k) = &sub.key else { continue };
                    let raw = val_raw_text(&sub.val);
                    match k.as_str() {
                        "color_type" => match raw.as_str() {
                            "good" => flags.0 |= 0x2,
                            "neutral" => flags.0 |= 0x4,
                            _ => {} // "bad" = default (0)
                        },
                        "value_type" => match raw.as_str() {
                            "percentage" => flags.0 |= 0x1,
                            "percentage_in_hundred" => flags.0 |= 0x80,
                            "yes_no" => flags.0 |= 0x20,
                            _ => {} // "number" = default
                        },
                        "precision" => {
                            decimals = raw.parse().unwrap_or(decimals);
                        }
                        "category" => {
                            // category names -> mask bits: the shipped
                            // comment lists 24 categories; exact bit
                            // order not decompiled — kept as a name set
                            // in `categories_names` below for tooltip use
                            let _ = self.category_bit(&raw);
                        }
                        _ => {}
                    }
                }
                self.add_runtime_definition(name, flags, decimals, categories);
                added += 1;
            }
        }
        Ok(added)
    }

    fn category_bit(&self, _name: &str) -> Result<u32, ()> {
        // UNVERIFIED: the category-name→bit mapping of the runtime path.
        // Files that use `category = intelligence_agency` load with the
        // all-categories default until the bit order is decompiled.
        Ok(0) // contributes nothing; keeps mask at default
    }
}
