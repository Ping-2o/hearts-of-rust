//! Intelligence agencies, operatives, operations, crypto and the intel ledger.
//!
//! Data-driven from the shipped game files:
//! * `common/intelligence_agency_upgrades/intelligence_agency_upgrades.txt`
//!   (branch / upgrade / level modifier tree)
//! * `common/operations/*.txt` (mission definitions: days, network
//!   strength, operatives, risk, phases)
//! * `common/defines/00_defines.lua` (`NIntel`, `NOperatives`)
//!
//! Binary evidence (Binary Ninja, Mach-O x86_64, stripped):
//! * `CIntelligenceAgency` RTTI `0x102cd56f2`;
//!   `_vtable_for_CIntelligenceAgency{for CProfiledScopeObject}` at
//!   `0x103246720`, `_vtable_for_CIntelligenceAgency{for CPersistent}` at
//!   `0x10329d830`.
//! * `CIntelligenceAgencyUpgradeCommand` vtable `0x10322f160`,
//!   command registrator `0x100877650`.
//! * `CStrategicOperative` RTTI `0x102ca7898`,
//!   `CStrategicOperativeManager` RTTI `0x102ca7ed8`,
//!   `_vtable_for_CStrategicOperativeManager{for CPersistent}` at
//!   `0x10323a9a0`.
//! * `COperation` RTTI `0x102ca1ec0`, `COperationInstance` `0x102ca1ed8`,
//!   `_vtable_for_OperationsDatabase` at `0x103221d08`.
//! * `CCryptology` RTTI `0x102cd56e4`,
//!   `_vtable_for_CCryptology{for CPersistent}` at `0x10329d740`.
//! * `CIntelSource` RTTI `0x102cd2a09`, `CStaticIntelSourcePool`
//!   `0x102cd2a18`, `CDynamicIntelSourcePool` `0x102cd28f0`.
//!
//! Where a value is not present in shipped data or was not recovered from
//! the binary, the item is documented as `UNVERIFIED` and is a deliberate
//! model constant rather than a claim about the engine.

use crate::text_doc;
use cw_parser::model::Doc;
use std::collections::BTreeMap;
use std::path::Path;

// ---------------------------------------------------------------------------
// NOperatives / NIntel constants (00_defines.lua line numbers)
// ---------------------------------------------------------------------------

/// Days to create an intelligence agency (`NOperatives.AGENCY_CREATION_DAYS`, :3622).
pub const AGENCY_CREATION_DAYS: u32 = 30;
/// Days per agency upgrade (`NOperatives.AGENCY_UPGRADE_DAYS`, :3623).
pub const AGENCY_UPGRADE_DAYS: u32 = 30;
/// Civilian factories used while creating an agency (`AGENCY_CREATION_FACTORIES`, :3624).
pub const AGENCY_CREATION_FACTORIES: u32 = 5;
/// Upgrades needed per additional operative slot (`AGENCY_UPGRADE_PER_OPERATIVE_SLOT`, :3627).
pub const AGENCY_UPGRADE_PER_OPERATIVE_SLOT: u32 = 5;
/// Maximum operative slots gained from upgrades (`MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES`, :3628).
pub const MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES: u32 = 1;
/// Delay before a newly unlocked operative slot can recruit (`AGENCY_OPERATIVE_RECRUITMENT_TIME`, :3629).
pub const AGENCY_OPERATIVE_RECRUITMENT_TIME: u32 = 30;
/// Political power to become Spy Master (`BECOME_SPYMASTER_PP_COST`, :3630).
pub const BECOME_SPYMASTER_PP_COST: u32 = 50;
/// Minimum agency upgrades for Spy Master (`BECOME_SPYMASTER_MIN_UPGRADES`, :3632).
pub const BECOME_SPYMASTER_MIN_UPGRADES: u32 = 3;
/// Agency defense scales hostile-action cost by this factor per level
/// (`AGENCY_DEFENSE_EFFECT_ON_HOSTILE_ACTION_COST`, :3634).
pub const AGENCY_DEFENSE_EFFECT_ON_HOSTILE_ACTION_COST: f32 = 0.2;
/// Hard cap on recruited operatives (`MAX_RECRUITED_OPERATIVES`, :3737).
pub const MAX_RECRUITED_OPERATIVES: u32 = 10;
/// Days a captured operative is held (`OPERATIVE_CAPTURE_DURATION_IN_DAYS`, :3748, `9*30`).
pub const OPERATIVE_CAPTURE_DURATION_IN_DAYS: u32 = 270;
/// Base crypto strength of a country (`CRYPTO_BASE_CRYPTO_LEVEL`, :3739).
pub const CRYPTO_BASE_CRYPTO_LEVEL: f32 = 12000.0;
/// Crypto strength added per crypto upgrade (`CRYPTO_CRYPTO_LEVEL_PER_CRYPTO_UPGRADE`, :3740).
pub const CRYPTO_CRYPTO_LEVEL_PER_CRYPTO_UPGRADE: f32 = 4250.0;
/// Duration of an activated decryption bonus (`CRYPTO_CRYPTO_ACTIVE_BONUS_DURATION`, :3742).
pub const CRYPTO_ACTIVE_BONUS_DURATION: u32 = 30;
/// Progress retained after a decryption bonus activates (`CYRPTO_ACTIVE_BONUS_ACTIVATION_PROGRESS_RATIO`, :3743).
pub const CRYPTO_ACTIVE_BONUS_PROGRESS_RATIO: f32 = 0.5;
/// Flat intel bonus for a fully decrypted cipher (`NIntel.TARGET_INTEL_FROM_DECRYPTION`, :4565).
pub const TARGET_INTEL_FROM_DECRYPTION: f32 = 25.0;
/// Experience granted when an operation completes (`OPERATION_COMPLETION_XP`, :3746).
pub const OPERATION_COMPLETION_XP: f32 = 18.0;
/// Default cost increase per previous run against the same target (`DEFAULT_OPERATION_COST_MULTIPLIER`, :3753).
pub const DEFAULT_OPERATION_COST_MULTIPLIER: f32 = 0.15;
/// Default time increase per previous run against the same target (`DEFAULT_OPERATION_TIME_MULTIPLIER`, :3754).
pub const DEFAULT_OPERATION_TIME_MULTIPLIER: f32 = 0.0;
/// Per-category intel ceiling (`NIntel.COUNTRY_LEVEL_INTEL_MAXIMUMS`, :3797).
pub const COUNTRY_LEVEL_INTEL_MAXIMUM: f32 = 100.0;
/// Static broken-cipher ceilings (`STATIC_INTEL_SOURCE_BROKEN_CYPHER_MAXIMUMS`, :3815).
pub const BROKEN_CIPHER_MAXIMUMS: [f32; 4] = [60.0, 60.0, 60.0, 60.0];
/// Static radar ceilings (`STATIC_INTEL_SOURCE_RADAR_MAXIMUMS`, :3816).
pub const RADAR_MAXIMUMS: [f32; 4] = [10.0, 10.0, 20.0, 20.0];
/// Static intel-network ceilings (`STATIC_INTEL_SOURCE_INTEL_NETWORK_MAXIMUMS`, :3817).
pub const INTEL_NETWORK_MAXIMUMS: [f32; 4] = [30.0, 30.0, 40.0, 30.0];
/// Intel-network contribution ceilings (`NIntel.INTEL_NETWORK_MAX_*`, :3928-3931).
pub const INTEL_NETWORK_MAX_CIVILIAN_INTEL: f32 = 20.0;
pub const INTEL_NETWORK_MAX_ARMY_INTEL: f32 = 20.0;
pub const INTEL_NETWORK_MAX_NAVY_INTEL: f32 = 25.0;
pub const INTEL_NETWORK_MAX_AIRFORCE_INTEL: f32 = 15.0;
/// Network strength target per operative (`INTEL_NETWORK_STRENGTH_TARGET_OFFSET_PER_OPERATIVE`, :3639).
pub const INTEL_NETWORK_STRENGTH_TARGET_OFFSET_PER_OPERATIVE: f32 = 15.0;
/// Counter-intelligence contribution to the network strength target (:3641).
pub const INTEL_NETWORK_STRENGTH_TARGET_COUNTERINTELLIGENCE_FACTOR: f32 = -10.0;
/// Base network strength target (:3642).
pub const INTEL_NETWORK_STRENGTH_TARGET_COUNTERINTELLIGENCE_OFFSET: f32 = 90.0;
/// Minimum strength before an operative may deploy into a network (:3644).
pub const INTEL_NETWORK_MIN_STRENGTH_TO_TARGET: f32 = 101.0;

/// Base political-power cost of one agency upgrade.
///
/// UNVERIFIED: no shipped file or recovered binary constant gives this value;
/// the engine derives it internally. The model uses a flat base plus an
/// escalation per already-completed upgrade.
pub const AGENCY_UPGRADE_BASE_PP_COST: u32 = 5;

/// Political-power cost to recruit one operative.
///
/// UNVERIFIED: not present in shipped data; the engine's recruitment cost is
/// internal. Kept here as one documented model constant.
pub const OPERATIVE_RECRUIT_PP_COST: u32 = 25;

// ---------------------------------------------------------------------------
// Intel categories and the 4-value intel ledger
// ---------------------------------------------------------------------------

/// The four intel domains, in the engine's array order
/// (`COUNTRY_LEVEL_INTEL_MAXIMUMS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IntelCategory {
    Civilian = 0,
    Army = 1,
    Navy = 2,
    Airforce = 3,
}

impl IntelCategory {
    pub const ALL: [IntelCategory; 4] = [
        IntelCategory::Civilian,
        IntelCategory::Army,
        IntelCategory::Navy,
        IntelCategory::Airforce,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Four intel values in engine array order (civilian, army, navy, airforce).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IntelValues(pub [f32; 4]);

impl IntelValues {
    pub const ZERO: IntelValues = IntelValues([0.0; 4]);

    #[inline]
    pub const fn new(civilian: f32, army: f32, navy: f32, airforce: f32) -> Self {
        IntelValues([civilian, army, navy, airforce])
    }

    #[inline]
    pub fn get(&self, category: IntelCategory) -> f32 {
        self.0[category.index()]
    }

    #[inline]
    pub fn set(&mut self, category: IntelCategory, value: f32) {
        self.0[category.index()] = value;
    }

    #[inline]
    pub fn add(&mut self, other: IntelValues) -> &mut Self {
        for (slot, value) in self.0.iter_mut().zip(other.0) {
            *slot += value;
        }
        self
    }

    /// Component-wise minimum (used to cap a source at its define maximum).
    #[inline]
    pub fn min(&self, other: IntelValues) -> IntelValues {
        let mut out = *self;
        for (slot, cap) in out.0.iter_mut().zip(other.0) {
            *slot = slot.min(cap);
        }
        out
    }

    /// Component-wise maximum.
    #[inline]
    pub fn max(&self, other: IntelValues) -> IntelValues {
        let mut out = *self;
        for (slot, floor) in out.0.iter_mut().zip(other.0) {
            *slot = slot.max(floor);
        }
        out
    }

    /// Component-wise clamp into `[0, cap]`.
    #[inline]
    pub fn clamp(&self, cap: IntelValues) -> IntelValues {
        let mut out = *self;
        for (slot, cap) in out.0.iter_mut().zip(cap.0) {
            *slot = slot.clamp(0.0, cap.max(0.0));
        }
        out
    }

    #[inline]
    pub fn total(&self) -> f32 {
        self.0.iter().sum()
    }
}

// ---------------------------------------------------------------------------
// Agency upgrades
// ---------------------------------------------------------------------------

/// One `level = { modifier = { … } }` step of an agency upgrade.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpgradeLevel {
    /// Flat numeric modifiers, e.g. `intelligence_agency_defense = 1.5`.
    pub modifiers: Vec<(String, f32)>,
    /// Whether the level carries a `complete_effect` block.
    pub has_complete_effect: bool,
}

/// A parsed intelligence-agency upgrade (`upgrade_form_department`, …).
#[derive(Clone, Debug, PartialEq)]
pub struct AgencyUpgrade {
    pub name: String,
    pub branch: String,
    /// One entry per `level` block, in file order.
    pub levels: Vec<UpgradeLevel>,
    /// `modifiers_during_progress` (e.g. `civilian_factory_use = 5`).
    pub progress_modifiers: Vec<(String, f32)>,
    /// `has_done_agency_upgrade` prerequisites, plus `tech:<name>` entries
    /// from `has_tech`.
    pub prerequisites: Vec<String>,
    /// `ai_will_do` factor (default 1).
    pub ai_factor: f32,
}

impl AgencyUpgrade {
    /// Maximum level (number of `level` blocks).
    #[inline]
    pub fn max_level(&self) -> u32 {
        self.levels.len() as u32
    }

    /// Sum of every modifier of the given key across completed `level`s.
    pub fn modifier_total(&self, completed_levels: u32, key: &str) -> f32 {
        self.levels
            .iter()
            .take(completed_levels as usize)
            .flat_map(|l| l.modifiers.iter())
            .filter(|(k, _)| k == key)
            .map(|(_, v)| *v)
            .sum()
    }
}

/// All agency upgrades plus the branch ordering from the shipped file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgencyUpgradeDb {
    /// Branch name -> upgrade names in declaration order.
    pub branches: BTreeMap<String, Vec<String>>,
    /// Upgrade name -> definition (unique across branches, per the file docs).
    pub upgrades: BTreeMap<String, AgencyUpgrade>,
}

impl AgencyUpgradeDb {
    /// Load every `common/intelligence_agency_upgrades/*.txt`.
    pub fn load(game_dir: &Path) -> Result<Self, crate::Error> {
        let dir = game_dir.join("common/intelligence_agency_upgrades");
        let mut db = AgencyUpgradeDb::default();
        for path in crate::sorted_txt(&dir) {
            let doc = text_doc(&path)?;
            db.merge_doc(&doc);
        }
        Ok(db)
    }

    /// Parse one document into this database (later files merge/override).
    pub fn merge_doc(&mut self, doc: &Doc) {
        for branch_member in doc.members_ro(doc.root()) {
            let Some(branch) = branch_member.key else {
                continue;
            };
            if doc.nodes[branch_member.idx as usize].nkids == 0 {
                continue;
            }
            let branch = branch.to_string();
            let entry = self.branches.entry(branch.clone()).or_default();
            for upgrade_member in doc.members_ro(branch_member.idx) {
                let Some(name) = upgrade_member.key else {
                    continue;
                };
                if doc.nodes[upgrade_member.idx as usize].nkids == 0 {
                    continue;
                }
                let upgrade = parse_upgrade(doc, &branch, name, upgrade_member.idx);
                if !entry.iter().any(|n| n == name) {
                    entry.push(name.to_string());
                }
                self.upgrades.insert(name.to_string(), upgrade);
            }
        }
    }

    /// Total number of defined upgrades.
    #[inline]
    pub fn len(&self) -> usize {
        self.upgrades.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.upgrades.is_empty()
    }
}

fn parse_upgrade(doc: &Doc, branch: &str, name: &str, idx: u32) -> AgencyUpgrade {
    let mut levels = Vec::new();
    let mut progress_modifiers = Vec::new();
    let mut prerequisites = Vec::new();
    let mut ai_factor = 1.0;
    for member in doc.members_ro(idx) {
        let Some(key) = member.key else { continue };
        match key {
            "level" => {
                let mut level = UpgradeLevel::default();
                for sub in doc.members_ro(member.idx) {
                    let Some(sub_key) = sub.key else { continue };
                    match sub_key {
                        "modifier" => collect_numeric(doc, sub.idx, &mut level.modifiers),
                        "complete_effect" => level.has_complete_effect = true,
                        _ => {}
                    }
                }
                levels.push(level);
            }
            "modifiers_during_progress" => {
                collect_numeric(doc, member.idx, &mut progress_modifiers);
            }
            "available" => collect_prerequisites(doc, member.idx, &mut prerequisites),
            "ai_will_do" => {
                for sub in doc.members_ro(member.idx) {
                    if matches!(sub.key, Some("factor" | "base")) {
                        if let Some(v) = doc.val_num(sub.idx) {
                            ai_factor = v as f32;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    AgencyUpgrade {
        name: name.to_string(),
        branch: branch.to_string(),
        levels,
        progress_modifiers,
        prerequisites,
        ai_factor,
    }
}

fn collect_numeric(doc: &Doc, idx: u32, out: &mut Vec<(String, f32)>) {
    for member in doc.members_ro(idx) {
        let Some(key) = member.key else { continue };
        if doc.nodes[member.idx as usize].nkids > 0 {
            continue;
        }
        if let Some(value) = doc.val_num(member.idx) {
            out.push((key.to_string(), value as f32));
        }
    }
}

fn collect_prerequisites(doc: &Doc, idx: u32, out: &mut Vec<String>) {
    for member in doc.members_ro(idx) {
        let Some(key) = member.key else { continue };
        match key {
            "has_done_agency_upgrade" => {
                if let Some(value) = doc.val_str(member.idx) {
                    out.push(value.to_string());
                }
            }
            "has_tech" => {
                if let Some(value) = doc.val_str(member.idx) {
                    out.push(format!("tech:{value}"));
                }
            }
            _ => {}
        }
        if doc.nodes[member.idx as usize].nkids > 0 {
            collect_prerequisites(doc, member.idx, out);
        }
    }
}

// ---------------------------------------------------------------------------
// Intelligence agency state
// ---------------------------------------------------------------------------

/// Why an upgrade cannot be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpgradeBlock {
    /// The agency has not finished being created.
    AgencyNotCreated,
    /// Another upgrade is already in progress.
    AlreadyUpgrading,
    /// Unknown upgrade name.
    UnknownUpgrade,
    /// The upgrade is already at its maximum level.
    MaxLevel,
    /// A `has_done_agency_upgrade` prerequisite is missing.
    MissingUpgrade(String),
    /// A `has_tech` prerequisite is missing.
    MissingTech(String),
}

/// A country's intelligence agency (the `CIntelligenceAgency` persistent
/// object; vtable `0x10329d830`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Agency {
    pub country: String,
    /// Days of agency creation completed (`AGENCY_CREATION_DAYS` total).
    pub creation_days: u32,
    /// Completed level per upgrade name.
    pub levels: BTreeMap<String, u32>,
    /// Active upgrade: `(name, target_level, days_remaining)`.
    pub active_upgrade: Option<(String, u32, u32)>,
}

impl Agency {
    pub fn new(country: impl Into<String>) -> Self {
        Agency {
            country: country.into(),
            ..Agency::default()
        }
    }

    #[inline]
    pub fn is_created(&self) -> bool {
        self.creation_days >= AGENCY_CREATION_DAYS
    }

    /// Advance creation by one day; returns true when creation completes.
    pub fn tick_creation_day(&mut self) -> bool {
        if self.is_created() {
            return false;
        }
        self.creation_days += 1;
        self.is_created()
    }

    /// Total completed upgrade levels across all branches.
    pub fn total_upgrades(&self) -> u32 {
        self.levels.values().sum()
    }

    #[inline]
    pub fn level_of(&self, upgrade: &str) -> u32 {
        self.levels.get(upgrade).copied().unwrap_or(0)
    }

    /// Operative slots: `base` plus one per 5 upgrades, capped at +1
    /// (`AGENCY_UPGRADE_PER_OPERATIVE_SLOT`, `MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES`).
    pub fn operative_slots(&self, base_slots: u32) -> u32 {
        let from_upgrades = (self.total_upgrades() / AGENCY_UPGRADE_PER_OPERATIVE_SLOT)
            .min(MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES);
        base_slots + from_upgrades
    }

    #[inline]
    pub fn can_become_spymaster(&self) -> bool {
        self.total_upgrades() >= BECOME_SPYMASTER_MIN_UPGRADES
    }

    /// Sum of a modifier key over every completed upgrade level.
    pub fn modifier_total(&self, db: &AgencyUpgradeDb, key: &str) -> f32 {
        self.levels
            .iter()
            .filter_map(|(name, level)| {
                db.upgrades.get(name).map(|u| u.modifier_total(*level, key))
            })
            .sum()
    }

    /// Agency defense rating used against hostile operations
    /// (`AGENCY_DEFENSE_EFFECT_ON_HOSTILE_ACTION_COST`).
    pub fn defense(&self, db: &AgencyUpgradeDb) -> f32 {
        self.modifier_total(db, "intelligence_agency_defense")
    }

    /// Political-power cost of the next upgrade. UNVERIFIED escalation model:
    /// `AGENCY_UPGRADE_BASE_PP_COST * (1 + total_upgrades)`.
    pub fn next_upgrade_pp_cost(&self) -> u32 {
        AGENCY_UPGRADE_BASE_PP_COST * (1 + self.total_upgrades())
    }

    /// Check whether `upgrade` can be started, optionally resolving tech
    /// prerequisites through `has_tech`.
    pub fn can_start_upgrade(
        &self,
        db: &AgencyUpgradeDb,
        upgrade: &str,
        has_tech: impl Fn(&str) -> bool,
    ) -> Result<(), UpgradeBlock> {
        if !self.is_created() {
            return Err(UpgradeBlock::AgencyNotCreated);
        }
        if self.active_upgrade.is_some() {
            return Err(UpgradeBlock::AlreadyUpgrading);
        }
        let Some(def) = db.upgrades.get(upgrade) else {
            return Err(UpgradeBlock::UnknownUpgrade);
        };
        if self.level_of(upgrade) >= def.max_level() {
            return Err(UpgradeBlock::MaxLevel);
        }
        for prereq in &def.prerequisites {
            if let Some(tech) = prereq.strip_prefix("tech:") {
                if !has_tech(tech) {
                    return Err(UpgradeBlock::MissingTech(tech.to_string()));
                }
            } else if self.level_of(prereq) == 0 {
                return Err(UpgradeBlock::MissingUpgrade(prereq.clone()));
            }
        }
        Ok(())
    }

    /// Start an upgrade after `can_start_upgrade` succeeds.
    pub fn start_upgrade(
        &mut self,
        db: &AgencyUpgradeDb,
        upgrade: &str,
    ) -> Result<(), UpgradeBlock> {
        self.can_start_upgrade(db, upgrade, |_| true)?;
        let target = self.level_of(upgrade) + 1;
        self.active_upgrade = Some((upgrade.to_string(), target, AGENCY_UPGRADE_DAYS));
        Ok(())
    }

    /// Advance an in-progress upgrade; returns the completed upgrade name.
    pub fn tick_upgrade_day(&mut self) -> Option<(String, u32)> {
        let (name, target, remaining) = self.active_upgrade.as_mut()?;
        if *remaining > 1 {
            *remaining -= 1;
            return None;
        }
        let done = (name.clone(), *target);
        self.active_upgrade = None;
        self.levels.insert(done.0.clone(), done.1);
        Some(done)
    }
}

// ---------------------------------------------------------------------------
// Crypto / cipher state
// ---------------------------------------------------------------------------

/// What happened to a cipher on a given day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoEvent {
    /// Progress was made but the cipher is not solved.
    Progress,
    /// The cipher reached 100% and a bonus window was activated.
    Activated,
    /// The active-bonus window expired.
    Expired,
}

/// One country's crypto strength and its decryption progress against a
/// target (`CCryptology`, vtable `0x10329d740`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CipherState {
    /// Crypto strength of the owning country (defense).
    pub crypto_level: f32,
    /// Decryption progress against the target, `0.0..=1.0` (plus overrun).
    pub progress: f32,
    /// Remaining days of an activated decryption bonus.
    pub active_bonus_days: u32,
}

impl CipherState {
    pub fn new(crypto_upgrades: u32) -> Self {
        CipherState {
            crypto_level: crypto_level(crypto_upgrades),
            ..CipherState::default()
        }
    }

    #[inline]
    pub fn is_fully_decrypted(&self) -> bool {
        self.progress >= 1.0
    }

    #[inline]
    pub fn has_active_bonus(&self) -> bool {
        self.active_bonus_days > 0
    }

    /// Intel contributed by decryption: `TARGET_INTEL_FROM_DECRYPTION`
    /// scaled by progress, and only while the bonus is active.
    pub fn intel_bonus(&self) -> f32 {
        if !self.has_active_bonus() {
            return 0.0;
        }
        TARGET_INTEL_FROM_DECRYPTION * self.progress.clamp(0.0, 1.0)
    }

    /// Advance one day.
    ///
    /// Decryption gain is `decryption_power / target_crypto_level` (a
    /// fraction of the target's crypto strength per day). UNVERIFIED exact
    /// engine formula; the defining constants are the shipped
    /// `CRYPTO_*` values and `decryption_power` agency modifiers.
    pub fn tick_day(
        &mut self,
        decryption_power: f32,
        target_crypto_level: f32,
    ) -> Option<CryptoEvent> {
        if self.active_bonus_days > 0 {
            self.active_bonus_days -= 1;
            if self.active_bonus_days == 0 {
                return Some(CryptoEvent::Expired);
            }
        }
        if self.is_fully_decrypted() {
            return None;
        }
        if target_crypto_level <= 0.0 || decryption_power <= 0.0 {
            return None;
        }
        self.progress += decryption_power / target_crypto_level;
        if self.progress >= 1.0 {
            self.progress *= CRYPTO_ACTIVE_BONUS_PROGRESS_RATIO;
            self.active_bonus_days = CRYPTO_ACTIVE_BONUS_DURATION;
            return Some(CryptoEvent::Activated);
        }
        Some(CryptoEvent::Progress)
    }
}

/// Crypto strength for a number of `crypto_strength` upgrades
/// (`CRYPTO_BASE_CRYPTO_LEVEL + CRYPTO_CRYPTO_LEVEL_PER_CRYPTO_UPGRADE * n`).
#[inline]
pub fn crypto_level(crypto_upgrades: u32) -> f32 {
    CRYPTO_BASE_CRYPTO_LEVEL + CRYPTO_CRYPTO_LEVEL_PER_CRYPTO_UPGRADE * crypto_upgrades as f32
}

// ---------------------------------------------------------------------------
// Operatives
// ---------------------------------------------------------------------------

/// Experience needed per operative level. UNVERIFIED exact curve.
pub const OPERATIVE_XP_PER_LEVEL: f32 = 100.0;

/// Lifecycle state of an operative (`CStrategicOperative`, RTTI `0x102ca7898`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OperativeState {
    #[default]
    Active,
    /// Harmed and unavailable for this many days.
    Injured { days: u32 },
    /// Captured; held for up to `OPERATIVE_CAPTURE_DURATION_IN_DAYS`.
    Captured { days: u32 },
    /// Forced into hiding.
    Hiding { days: u32 },
    /// Dead; permanent.
    Killed,
}

impl OperativeState {
    #[inline]
    pub fn is_available(self) -> bool {
        matches!(self, OperativeState::Active)
    }

    #[inline]
    pub fn is_alive(self) -> bool {
        !matches!(self, OperativeState::Killed)
    }

    #[inline]
    pub fn days_disabled(self) -> u32 {
        match self {
            OperativeState::Injured { days }
            | OperativeState::Captured { days }
            | OperativeState::Hiding { days } => days,
            OperativeState::Active | OperativeState::Killed => 0,
        }
    }
}

/// A recruited operative.
#[derive(Clone, Debug, PartialEq)]
pub struct Operative {
    pub name: String,
    /// Tag of the agency that owns the operative.
    pub agency: String,
    /// Portrait sprite (`GFX_portrait_*`) when known.
    pub portrait: Option<String>,
    /// Trait ids (`operative_linguist`, `operative_tough`, …).
    pub traits: Vec<String>,
    /// Nationality tags the operative may serve.
    pub nationalities: Vec<String>,
    /// Accumulated experience.
    pub experience: f32,
    /// Loyalty, `0.0..=1.0`.
    pub loyalty: f32,
    pub state: OperativeState,
}

impl Operative {
    pub fn new(name: impl Into<String>, agency: impl Into<String>) -> Self {
        Operative {
            name: name.into(),
            agency: agency.into(),
            portrait: None,
            traits: Vec::new(),
            nationalities: Vec::new(),
            experience: 0.0,
            loyalty: 1.0,
            state: OperativeState::Active,
        }
    }

    #[inline]
    pub fn is_available(&self) -> bool {
        self.state.is_available()
    }

    /// Level derived from experience (1-based).
    #[inline]
    pub fn level(&self) -> u32 {
        1 + (self.experience / OPERATIVE_XP_PER_LEVEL).floor() as u32
    }

    pub fn add_experience(&mut self, xp: f32) {
        self.experience += xp.max(0.0);
    }

    /// Days before a recruited operative is usable
    /// (`AGENCY_OPERATIVE_RECRUITMENT_TIME`).
    #[inline]
    pub fn recruitment_days(&self) -> u32 {
        AGENCY_OPERATIVE_RECRUITMENT_TIME
    }

    /// Political-power cost to recruit (`OPERATIVE_RECRUIT_PP_COST`, UNVERIFIED).
    #[inline]
    pub fn recruit_pp_cost(&self) -> u32 {
        OPERATIVE_RECRUIT_PP_COST
    }

    pub fn injure(&mut self, days: u32) {
        self.state = OperativeState::Injured { days };
    }

    pub fn capture(&mut self) {
        self.state = OperativeState::Captured {
            days: OPERATIVE_CAPTURE_DURATION_IN_DAYS,
        };
    }

    pub fn hide(&mut self, days: u32) {
        self.state = OperativeState::Hiding { days };
    }

    pub fn kill(&mut self) {
        self.state = OperativeState::Killed;
    }

    /// Advance one day of a disabled state. Returns the new state when it
    /// changed. A released captive becomes available again after the
    /// capture duration (the engine's on-capture outcome table is
    /// `NOperatives.ON_CAPTURE_*`, not modelled here).
    pub fn tick_day(&mut self) -> Option<OperativeState> {
        let next = match self.state {
            OperativeState::Injured { days } | OperativeState::Hiding { days } if days > 1 => {
                let state = match self.state {
                    OperativeState::Injured { .. } => OperativeState::Injured { days: days - 1 },
                    _ => OperativeState::Hiding { days: days - 1 },
                };
                self.state = state;
                None
            }
            OperativeState::Captured { days } if days > 1 => {
                self.state = OperativeState::Captured { days: days - 1 };
                None
            }
            OperativeState::Injured { .. }
            | OperativeState::Hiding { .. }
            | OperativeState::Captured { .. } => {
                self.state = OperativeState::Active;
                Some(self.state)
            }
            OperativeState::Active | OperativeState::Killed => None,
        };
        next
    }
}

/// Operatives of one country plus the agency that governs their slots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperativeRoster {
    pub agency: Agency,
    /// Slots before agency-upgrade bonuses.
    pub base_slots: u32,
    pub operatives: Vec<Operative>,
}

impl OperativeRoster {
    pub fn new(agency: Agency, base_slots: u32) -> Self {
        OperativeRoster {
            agency,
            base_slots,
            operatives: Vec::new(),
        }
    }

    /// Total slots including agency-upgrade bonuses.
    #[inline]
    pub fn slots(&self) -> u32 {
        self.agency
            .operative_slots(self.base_slots)
            .min(MAX_RECRUITED_OPERATIVES)
    }

    #[inline]
    pub fn available(&self) -> usize {
        self.operatives.iter().filter(|o| o.is_available()).count()
    }

    pub fn can_recruit(&self) -> bool {
        self.operatives.len() < self.slots() as usize
    }

    /// Recruit an operative into the first free slot.
    pub fn recruit(&mut self, operative: Operative) -> Result<usize, RosterError> {
        if !self.can_recruit() {
            return Err(RosterError::NoFreeSlot);
        }
        self.operatives.push(operative);
        Ok(self.operatives.len() - 1)
    }

    /// Advance every disabled operative by one day.
    pub fn tick_day(&mut self) {
        for operative in &mut self.operatives {
            operative.tick_day();
        }
        self.operatives.retain(|o| o.state.is_alive());
    }
}

/// Why an operative cannot be recruited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RosterError {
    NoFreeSlot,
    AgencyNotCreated,
}

// ---------------------------------------------------------------------------
// Intel sources and the intel ledger
// ---------------------------------------------------------------------------

/// Every intel source named by `NIntel`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IntelSourceKind {
    Event,
    LandCombat,
    NavalCombat,
    AirCombat,
    AirRecon,
    CapturedOperative,
    OperationTokens,
    BrokenCipher,
    Radar,
    IntelNetwork,
}

impl IntelSourceKind {
    pub const ALL: [IntelSourceKind; 10] = [
        IntelSourceKind::Event,
        IntelSourceKind::LandCombat,
        IntelSourceKind::NavalCombat,
        IntelSourceKind::AirCombat,
        IntelSourceKind::AirRecon,
        IntelSourceKind::CapturedOperative,
        IntelSourceKind::OperationTokens,
        IntelSourceKind::BrokenCipher,
        IntelSourceKind::Radar,
        IntelSourceKind::IntelNetwork,
    ];

    /// Dynamic sources accumulate into a decaying pool; the rest are static.
    #[inline]
    pub fn is_dynamic(self) -> bool {
        matches!(
            self,
            IntelSourceKind::Event
                | IntelSourceKind::LandCombat
                | IntelSourceKind::NavalCombat
                | IntelSourceKind::AirCombat
                | IntelSourceKind::AirRecon
                | IntelSourceKind::CapturedOperative
        )
    }

    /// Per-source ceiling, when the define array is non-empty.
    pub fn static_maximums(self) -> Option<IntelValues> {
        match self {
            IntelSourceKind::BrokenCipher => Some(IntelValues(BROKEN_CIPHER_MAXIMUMS)),
            IntelSourceKind::Radar => Some(IntelValues(RADAR_MAXIMUMS)),
            IntelSourceKind::IntelNetwork => Some(IntelValues(INTEL_NETWORK_MAXIMUMS)),
            _ => None,
        }
    }

    /// Decay / aggregation parameters (`NIntel.DYNAMIC_INTEL_SOURCE_*`).
    pub fn dynamic_parameters(self) -> Option<IntelPoolParameters> {
        Some(match self {
            IntelSourceKind::Event => IntelPoolParameters {
                flat_decay: 0.0,
                mult_decay: 0.985,
                aggregat_log_factor: 0.0,
                aggregat_divisor: 1.0,
                maximums: IntelValues::new(40.0, 40.0, 40.0, 40.0),
                absolute_maximums: IntelValues::new(50.0, 50.0, 50.0, 50.0),
            },
            IntelSourceKind::LandCombat => IntelPoolParameters {
                flat_decay: 0.0,
                mult_decay: 0.985,
                aggregat_log_factor: 0.25,
                aggregat_divisor: 10.0,
                maximums: IntelValues::new(0.0, 30.0, 5.0, 10.0),
                absolute_maximums: IntelValues::new(0.0, 40.0, 10.0, 15.0),
            },
            IntelSourceKind::NavalCombat => IntelPoolParameters {
                flat_decay: 0.0,
                mult_decay: 0.985,
                aggregat_log_factor: 0.02,
                aggregat_divisor: 200.0,
                maximums: IntelValues::new(10.0, 0.0, 40.0, 20.0),
                absolute_maximums: IntelValues::new(15.0, 0.0, 45.0, 25.0),
            },
            IntelSourceKind::AirCombat => IntelPoolParameters {
                flat_decay: 0.0,
                mult_decay: 0.985,
                aggregat_log_factor: 1.0,
                aggregat_divisor: 2.0,
                maximums: IntelValues::new(0.0, 0.0, 0.0, 25.0),
                absolute_maximums: IntelValues::new(0.0, 0.0, 0.0, 30.0),
            },
            IntelSourceKind::AirRecon => IntelPoolParameters {
                flat_decay: 0.0,
                mult_decay: 0.995,
                aggregat_log_factor: 0.05,
                aggregat_divisor: 200.0,
                maximums: IntelValues::new(25.0, 20.0, 30.0, 20.0),
                absolute_maximums: IntelValues::new(30.0, 25.0, 35.0, 25.0),
            },
            IntelSourceKind::CapturedOperative => IntelPoolParameters {
                flat_decay: 0.0,
                mult_decay: 0.95,
                aggregat_log_factor: 1.0,
                aggregat_divisor: 2.0,
                maximums: IntelValues::new(50.0, 40.0, 40.0, 30.0),
                absolute_maximums: IntelValues::new(50.0, 40.0, 40.0, 30.0),
            },
            _ => return None,
        })
    }
}

/// Decay and aggregation constants for one dynamic intel pool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntelPoolParameters {
    pub flat_decay: f32,
    pub mult_decay: f32,
    pub aggregat_log_factor: f32,
    pub aggregat_divisor: f32,
    pub maximums: IntelValues,
    pub absolute_maximums: IntelValues,
}

impl IntelPoolParameters {
    /// `Aggregat = LOG_FACTOR * log(1 + IntelOfTheDay) + IntelOfTheDay / DIVISOR`
    /// (divisor zero contributes zero).
    #[inline]
    pub fn aggregate(&self, intel_of_day: f32) -> f32 {
        let scaled = if self.aggregat_divisor == 0.0 {
            0.0
        } else {
            intel_of_day / self.aggregat_divisor
        };
        self.aggregat_log_factor * (1.0 + intel_of_day.max(0.0)).ln() + scaled
    }
}

/// One decaying intel pool (`CDynamicIntelSourcePool`, RTTI `0x102cd28f0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DynamicIntelPool {
    pub kind: IntelSourceKind,
    pub value: IntelValues,
    pub parameters: IntelPoolParameters,
}

impl DynamicIntelPool {
    pub fn new(kind: IntelSourceKind) -> Option<Self> {
        kind.dynamic_parameters()
            .map(|parameters| DynamicIntelPool {
                kind,
                value: IntelValues::ZERO,
                parameters,
            })
    }

    /// Apply one day of generated intel:
    /// `NextIntel = (Intel - FLAT_DECAY) * MULT_DECAY` then add the aggregate.
    pub fn add_day(&mut self, generated: IntelValues) {
        for category in IntelCategory::ALL {
            let i = category.index();
            let aggregated = self.parameters.aggregate(generated.0[i]);
            let next = (self.value.0[i] - self.parameters.flat_decay) * self.parameters.mult_decay
                + aggregated;
            self.value.0[i] = next.clamp(0.0, self.parameters.absolute_maximums.0[i].max(0.0));
        }
    }

    /// What this pool contributes to the final intel (capped by `MAXIMUMS`).
    #[inline]
    pub fn contribution(&self) -> IntelValues {
        self.value.min(self.parameters.maximums)
    }
}

/// Aggregate intel ledger for one observing country against one target
/// (`CStaticIntelSourcePool` + `CDynamicIntelSourcePool`, RTTI
/// `0x102cd2a18` / `0x102cd28f0`).
#[derive(Clone, Debug, PartialEq)]
pub struct IntelLedger {
    pub static_sources: BTreeMap<IntelSourceKind, IntelValues>,
    pub dynamic_pools: BTreeMap<IntelSourceKind, DynamicIntelPool>,
    pub country_maximums: IntelValues,
}

impl Default for IntelLedger {
    fn default() -> Self {
        IntelLedger {
            static_sources: BTreeMap::new(),
            dynamic_pools: BTreeMap::new(),
            country_maximums: IntelValues([COUNTRY_LEVEL_INTEL_MAXIMUM; 4]),
        }
    }
}

impl IntelLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a static source, capped at its per-source maximum.
    pub fn set_static(&mut self, kind: IntelSourceKind, values: IntelValues) {
        let capped = match kind.static_maximums() {
            Some(max) => values.clamp(max),
            None => values.max(IntelValues::ZERO),
        };
        self.static_sources.insert(kind, capped);
    }

    pub fn add_static(&mut self, kind: IntelSourceKind, values: IntelValues) {
        let mut current = self
            .static_sources
            .get(&kind)
            .copied()
            .unwrap_or(IntelValues::ZERO);
        self.set_static(kind, *current.add(values));
    }

    /// Feed one day of generated intel into a dynamic pool.
    pub fn add_dynamic_day(&mut self, kind: IntelSourceKind, generated: IntelValues) {
        if let Some(pool) = self.dynamic_pools.get_mut(&kind) {
            pool.add_day(generated);
            return;
        }
        if let Some(mut pool) = DynamicIntelPool::new(kind) {
            pool.add_day(generated);
            self.dynamic_pools.insert(kind, pool);
        }
    }

    /// Total intel per category, clamped to the country-level maximum.
    pub fn total(&self) -> IntelValues {
        let mut sum = IntelValues::ZERO;
        for values in self.static_sources.values() {
            sum.add(*values);
        }
        for pool in self.dynamic_pools.values() {
            sum.add(pool.contribution());
        }
        sum.clamp(self.country_maximums)
    }

    #[inline]
    pub fn category(&self, category: IntelCategory) -> f32 {
        self.total().get(category)
    }
}

/// Intel-network ceilings for one target (`INTEL_NETWORK_MAX_*`).
pub fn intel_network_maximums(covers_naval_base: bool) -> IntelValues {
    IntelValues::new(
        INTEL_NETWORK_MAX_CIVILIAN_INTEL,
        INTEL_NETWORK_MAX_ARMY_INTEL,
        if covers_naval_base {
            INTEL_NETWORK_MAX_NAVY_INTEL
        } else {
            0.0
        },
        INTEL_NETWORK_MAX_AIRFORCE_INTEL,
    )
}

/// Network strength target for `operatives` agents against a target whose
/// counter-intelligence rating is `counter_intelligence`:
/// `BaseStrengthTarget = -10 * CI + 90 + 15 * operatives`.
pub fn intel_network_strength_target(operatives: u32, counter_intelligence: f32) -> f32 {
    INTEL_NETWORK_STRENGTH_TARGET_COUNTERINTELLIGENCE_OFFSET
        + INTEL_NETWORK_STRENGTH_TARGET_COUNTERINTELLIGENCE_FACTOR * counter_intelligence
        + INTEL_NETWORK_STRENGTH_TARGET_OFFSET_PER_OPERATIVE * operatives as f32
}

// ---------------------------------------------------------------------------
// Operations and missions
// ---------------------------------------------------------------------------

/// One conditional factor of an operation phase (`modifier = { … factor = 0 }`).
#[derive(Clone, Debug, PartialEq)]
pub struct PhaseModifier {
    pub factor: f32,
    /// Flattened trigger leaves, e.g. `ROOT.has_equipment.transport_plane_equipment = 1`.
    pub conditions: Vec<String>,
}

/// One phase option of an operation (`infiltration_border`, `exfiltration_air_pickup`, …).
#[derive(Clone, Debug, PartialEq)]
pub struct OperationPhase {
    pub name: String,
    pub base: f32,
    pub modifiers: Vec<PhaseModifier>,
}

impl OperationPhase {
    /// Weight after applying modifiers whose conditions are met.
    pub fn weight(&self, is_met: impl Fn(&str) -> bool) -> f32 {
        self.modifiers
            .iter()
            .filter(|m| m.conditions.is_empty() || m.conditions.iter().all(|c| is_met(c)))
            .fold(self.base, |acc, m| acc * m.factor)
    }
}

/// A parsed operation definition (`COperation`, RTTI `0x102ca1ec0`).
#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    /// Top-level script key.
    pub key: String,
    /// Localisation key from `name`.
    pub name: String,
    pub days: u32,
    pub network_strength: f32,
    pub operatives: u32,
    pub risk_chance: f32,
    pub experience: f32,
    pub priority: i32,
    pub prevent_captured_operative_to_die: bool,
    /// Override of `DEFAULT_OPERATION_COST_MULTIPLIER` per previous run.
    pub cost_multiplier: Option<f32>,
    /// Override of `DEFAULT_OPERATION_TIME_MULTIPLIER` per previous run.
    pub time_multiplier: Option<f32>,
    /// Equipment required (`transport_plane_equipment = 1`, …).
    pub equipment: BTreeMap<String, u32>,
    /// Phase groups in file order (infiltration, execution, exfiltration).
    pub phase_groups: Vec<Vec<OperationPhase>>,
}

impl Operation {
    /// Weights of one phase group after modifiers.
    pub fn phase_weights(&self, group: usize, is_met: impl Fn(&str) -> bool) -> Vec<(String, f32)> {
        self.phase_groups
            .get(group)
            .map(|phases| {
                phases
                    .iter()
                    .map(|p| (p.name.clone(), p.weight(&is_met)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Pick one phase of `group` deterministically using base weights
    /// (modifiers ignored; use [`Operation::phase_weights`] to apply them).
    pub fn choose_phase(&self, group: usize, rng: &mut DeterministicRng) -> Option<String> {
        let phases = self.phase_groups.get(group)?;
        let total: f32 = phases.iter().map(|p| p.base.max(0.0)).sum();
        if total <= 0.0 {
            return phases.first().map(|p| p.name.clone());
        }
        let mut roll = rng.next_f32() * total;
        for phase in phases {
            roll -= phase.base.max(0.0);
            if roll <= 0.0 {
                return Some(phase.name.clone());
            }
        }
        phases.last().map(|p| p.name.clone())
    }
}

/// All shipped operation definitions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperationsDb {
    pub operations: BTreeMap<String, Operation>,
}

impl OperationsDb {
    /// Load every `common/operations/*.txt`.
    pub fn load(game_dir: &Path) -> Result<Self, crate::Error> {
        let dir = game_dir.join("common/operations");
        let mut db = OperationsDb::default();
        for path in crate::sorted_txt(&dir) {
            let doc = text_doc(&path)?;
            db.merge_doc(&doc);
        }
        Ok(db)
    }

    pub fn merge_doc(&mut self, doc: &Doc) {
        for member in doc.members_ro(doc.root()) {
            let Some(key) = member.key else { continue };
            if doc.nodes[member.idx as usize].nkids == 0 {
                continue;
            }
            let operation = parse_operation(doc, key, member.idx);
            if operation.days > 0 {
                self.operations.insert(key.to_string(), operation);
            }
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.operations.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }
}

fn parse_operation(doc: &Doc, key: &str, idx: u32) -> Operation {
    let mut operation = Operation {
        key: key.to_string(),
        name: key.to_string(),
        days: 0,
        network_strength: 0.0,
        operatives: 1,
        risk_chance: 0.0,
        experience: 1.0,
        priority: 0,
        prevent_captured_operative_to_die: false,
        cost_multiplier: None,
        time_multiplier: None,
        equipment: BTreeMap::new(),
        phase_groups: Vec::new(),
    };
    for member in doc.members_ro(idx) {
        let Some(field) = member.key else { continue };
        let is_container = doc.nodes[member.idx as usize].nkids > 0;
        match field {
            "name" => {
                if let Some(value) = doc.val_str(member.idx) {
                    operation.name = value.to_string();
                }
            }
            "days" => operation.days = doc.val_num(member.idx).unwrap_or(0.0) as u32,
            "network_strength" => {
                operation.network_strength = doc.val_num(member.idx).unwrap_or(0.0) as f32
            }
            "operatives" => operation.operatives = doc.val_num(member.idx).unwrap_or(1.0) as u32,
            "risk_chance" => operation.risk_chance = doc.val_num(member.idx).unwrap_or(0.0) as f32,
            "experience" => operation.experience = doc.val_num(member.idx).unwrap_or(1.0) as f32,
            "priority" => operation.priority = doc.val_num(member.idx).unwrap_or(0.0) as i32,
            "cost_multiplier" => {
                operation.cost_multiplier = doc.val_num(member.idx).map(|v| v as f32)
            }
            "time_multiplier" => {
                operation.time_multiplier = doc.val_num(member.idx).map(|v| v as f32)
            }
            "prevent_captured_operative_to_die" => {
                operation.prevent_captured_operative_to_die =
                    doc.val_str(member.idx) == Some("yes");
            }
            "equipment" if is_container => {
                for item in doc.members_ro(member.idx) {
                    let Some(item_key) = item.key else { continue };
                    if let Some(amount) = doc.val_num(item.idx) {
                        operation
                            .equipment
                            .insert(item_key.to_string(), amount as u32);
                    }
                }
            }
            "phases" if is_container => {
                let mut group = Vec::new();
                for phase in doc.members_ro(member.idx) {
                    let Some(phase_name) = phase.key else {
                        continue;
                    };
                    group.push(parse_phase(doc, phase_name, phase.idx));
                }
                if !group.is_empty() {
                    operation.phase_groups.push(group);
                }
            }
            _ => {}
        }
    }
    operation
}

fn parse_phase(doc: &Doc, name: &str, idx: u32) -> OperationPhase {
    let mut phase = OperationPhase {
        name: name.to_string(),
        base: 1.0,
        modifiers: Vec::new(),
    };
    for member in doc.members_ro(idx) {
        let Some(field) = member.key else { continue };
        match field {
            "base" => phase.base = doc.val_num(member.idx).unwrap_or(1.0) as f32,
            "modifier" => {
                let mut modifier = PhaseModifier {
                    factor: 1.0,
                    conditions: Vec::new(),
                };
                collect_phase_modifier(doc, member.idx, &mut modifier);
                phase.modifiers.push(modifier);
            }
            _ => {}
        }
    }
    phase
}

fn collect_phase_modifier(doc: &Doc, idx: u32, modifier: &mut PhaseModifier) {
    for member in doc.members_ro(idx) {
        let Some(key) = member.key else { continue };
        if key == "factor" {
            if let Some(value) = doc.val_num(member.idx) {
                modifier.factor = value as f32;
            }
            continue;
        }
        if doc.nodes[member.idx as usize].nkids > 0 {
            collect_conditions(
                doc,
                member.idx,
                &format!("{key}."),
                &mut modifier.conditions,
            );
        } else {
            modifier
                .conditions
                .push(format!("{key} = {}", doc.plain(member.idx)));
        }
    }
}

fn collect_conditions(doc: &Doc, idx: u32, prefix: &str, out: &mut Vec<String>) {
    for member in doc.members_ro(idx) {
        let Some(key) = member.key else { continue };
        let path = format!("{prefix}{key}");
        if doc.nodes[member.idx as usize].nkids > 0 {
            collect_conditions(doc, member.idx, &format!("{path}."), out);
        } else {
            out.push(format!("{path} = {}", doc.plain(member.idx)));
        }
    }
}

// ---------------------------------------------------------------------------
// Mission resolution
// ---------------------------------------------------------------------------

/// xorshift64* PRNG; the same seed always produces the same mission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeterministicRng(u64);

impl DeterministicRng {
    #[inline]
    pub fn new(seed: u64) -> Self {
        DeterministicRng(seed.max(1))
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform `[0, 1)`.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }
}

/// Inputs of one operation launch.
#[derive(Clone, Debug)]
pub struct MissionRequest<'a> {
    pub operation: &'a Operation,
    /// Operatives assigned (must be at least `operation.operatives`).
    pub operatives: u32,
    /// Intel-network strength at the target.
    pub network_strength: f32,
    /// Previous runs of this operation against the same target.
    pub previous_runs: u32,
    /// Flat risk modifier from agency upgrades / target strength.
    pub risk_modifier: f32,
    /// Target's agency defense rating (`Agency::defense`).
    pub target_agency_defense: f32,
}

impl<'a> MissionRequest<'a> {
    pub fn new(operation: &'a Operation, operatives: u32, network_strength: f32) -> Self {
        MissionRequest {
            operation,
            operatives,
            network_strength,
            previous_runs: 0,
            risk_modifier: 0.0,
            target_agency_defense: 0.0,
        }
    }

    /// Whether the operation meets its operative and network requirements.
    pub fn requirements_met(&self) -> bool {
        self.operatives >= self.operation.operatives
            && self.network_strength >= self.operation.network_strength
    }

    /// Effective per-operative detection risk, clamped to `[0, 1]`.
    pub fn detection_risk(&self) -> f32 {
        let defense = self.target_agency_defense * AGENCY_DEFENSE_EFFECT_ON_HOSTILE_ACTION_COST;
        (self.operation.risk_chance * (1.0 + self.risk_modifier + defense)).clamp(0.0, 1.0)
    }

    /// Duration in days, increased by `time_multiplier` per previous run.
    pub fn duration_days(&self) -> u32 {
        let multiplier = self
            .operation
            .time_multiplier
            .unwrap_or(DEFAULT_OPERATION_TIME_MULTIPLIER);
        (self.operation.days as f32 * (1.0 + multiplier * self.previous_runs as f32)).round() as u32
    }

    /// Equipment cost, increased by `cost_multiplier` per previous run.
    pub fn equipment_cost(&self) -> f32 {
        let multiplier = self
            .operation
            .cost_multiplier
            .unwrap_or(DEFAULT_OPERATION_COST_MULTIPLIER);
        let base: f32 = self.operation.equipment.values().sum::<u32>() as f32;
        base * (1.0 + multiplier * self.previous_runs as f32)
    }
}

/// Result of one operation resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct MissionOutcome {
    pub launched: bool,
    pub success: bool,
    pub detected: u32,
    pub killed: u32,
    pub injured: u32,
    pub captured: u32,
    pub days: u32,
    pub experience: f32,
    pub equipment_cost: f32,
    /// Chosen phase name per phase group.
    pub phases: Vec<String>,
}

impl MissionOutcome {
    pub fn not_launched() -> Self {
        MissionOutcome {
            launched: false,
            success: false,
            detected: 0,
            killed: 0,
            injured: 0,
            captured: 0,
            days: 0,
            experience: 0.0,
            equipment_cost: 0.0,
            phases: Vec::new(),
        }
    }
}

/// Resolve an operation deterministically.
///
/// Model (UNVERIFIED exact engine roll): each operative independently
/// faces `detection_risk`; a detected operative is killed / injured /
/// captured on a further roll. The mission succeeds when at least half of
/// the assigned operatives stay available. Experience is the operation's
/// own value plus `OPERATION_COMPLETION_XP` on success.
pub fn resolve_mission(request: &MissionRequest<'_>, seed: u64) -> MissionOutcome {
    if !request.requirements_met() {
        return MissionOutcome::not_launched();
    }
    let mut rng = DeterministicRng::new(seed);
    let risk = request.detection_risk();
    let mut outcome = MissionOutcome {
        launched: true,
        success: false,
        detected: 0,
        killed: 0,
        injured: 0,
        captured: 0,
        days: request.duration_days(),
        experience: request.operation.experience,
        equipment_cost: request.equipment_cost(),
        phases: (0..request.operation.phase_groups.len())
            .filter_map(|group| request.operation.choose_phase(group, &mut rng))
            .collect(),
    };
    for _ in 0..request.operatives {
        if rng.next_f32() >= risk {
            continue;
        }
        outcome.detected += 1;
        let casualty = rng.next_f32();
        if casualty < 0.34 {
            outcome.killed += 1;
        } else if casualty < 0.67 {
            outcome.injured += 1;
        } else {
            outcome.captured += 1;
        }
    }
    let survivors = request
        .operatives
        .saturating_sub(outcome.killed + outcome.captured);
    outcome.success = survivors * 2 >= request.operatives;
    if outcome.success {
        outcome.experience += OPERATION_COMPLETION_XP;
    }
    outcome
}

// ---------------------------------------------------------------------------
// Intel effects
// ---------------------------------------------------------------------------

/// Maximum combat bonus from a full intel advantage. UNVERIFIED model cap:
/// the engine applies intel through several modifier stacks rather than one
/// constant.
pub const MAX_INTEL_COMBAT_BONUS: f32 = 0.15;
/// Planning-speed bonus at 100 army intel. UNVERIFIED model constant.
pub const MAX_INTEL_PLANNING_BONUS: f32 = 0.10;
/// Production-efficiency intel bonus at 100 civilian intel. UNVERIFIED model.
pub const MAX_INTEL_PRODUCTION_BONUS: f32 = 0.05;
/// Base spotting from decryption (`NCountry.BASE_SPOTTING_FROM_DECRYPTION`, :1983).
pub const BASE_SPOTTING_FROM_DECRYPTION: f32 = 10.0;

/// Per-category intel advantage in the range `[-1, 1]`.
#[inline]
pub fn intel_advantage(ours: IntelValues, theirs: IntelValues) -> IntelValues {
    let mut out = IntelValues::ZERO;
    for category in IntelCategory::ALL {
        let i = category.index();
        out.0[i] = ((ours.0[i] - theirs.0[i]) / COUNTRY_LEVEL_INTEL_MAXIMUM).clamp(-1.0, 1.0);
    }
    out
}

/// Combat bonus from intel advantage in one domain:
/// `advantage * MAX_INTEL_COMBAT_BONUS`.
#[inline]
pub fn combat_intel_bonus(ours: IntelValues, theirs: IntelValues, category: IntelCategory) -> f32 {
    intel_advantage(ours, theirs).get(category) * MAX_INTEL_COMBAT_BONUS
}

/// Planning bonus from army intel (0 at 0 intel, `MAX_INTEL_PLANNING_BONUS`
/// at 100).
#[inline]
pub fn planning_intel_bonus(army_intel: f32) -> f32 {
    (army_intel / COUNTRY_LEVEL_INTEL_MAXIMUM).clamp(0.0, 1.0) * MAX_INTEL_PLANNING_BONUS
}

/// Production-efficiency intel bonus from civilian intel.
#[inline]
pub fn production_intel_bonus(civilian_intel: f32) -> f32 {
    (civilian_intel / COUNTRY_LEVEL_INTEL_MAXIMUM).clamp(0.0, 1.0) * MAX_INTEL_PRODUCTION_BONUS
}

/// Spotting bonus from decryption, interpolated between the
/// `NAVY_INTEL_BASE_SPOTTING_BONUS_*_FOR_BONUS` bounds with
/// `BASE_SPOTTING_FROM_DECRYPTION` at full effect.
pub fn spotting_bonus_from_decryption(intel_difference: f32) -> f32 {
    let min = 5.0;
    let max = 40.0;
    let ratio = ((intel_difference - min) / (max - min)).clamp(0.0, 1.0);
    ratio * BASE_SPOTTING_FROM_DECRYPTION
}

/// Aggregated intel effects for one country pair.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IntelEffects {
    pub army_combat: f32,
    pub navy_combat: f32,
    pub air_combat: f32,
    pub planning: f32,
    pub production: f32,
    pub naval_spotting: f32,
}

impl IntelEffects {
    pub fn from_intel(ours: IntelValues, theirs: IntelValues) -> Self {
        IntelEffects {
            army_combat: combat_intel_bonus(ours, theirs, IntelCategory::Army),
            navy_combat: combat_intel_bonus(ours, theirs, IntelCategory::Navy),
            air_combat: combat_intel_bonus(ours, theirs, IntelCategory::Airforce),
            planning: planning_intel_bonus(ours.get(IntelCategory::Army)),
            production: production_intel_bonus(ours.get(IntelCategory::Civilian)),
            naval_spotting: spotting_bonus_from_decryption(
                ours.get(IntelCategory::Navy) - theirs.get(IntelCategory::Navy),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_parser::model::{Doc, Format};
    use std::path::PathBuf;

    fn test_doc(text: &str) -> Doc {
        let data = text.as_bytes().to_vec();
        let parsed = cw_parser::text::parse(&data, 0).expect("parse test text");
        Doc {
            path: "<test>".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        }
    }

    const UPGRADES: &str = r#"
branch_crypto = {
    upgrade_form_department = {
        ai_will_do = { base = 2 }
        modifiers_during_progress = { civilian_factory_use = 8 }
        level = {
            modifier = { crypto_department_enabled = 1 crypto_strength = 1 decryption_power = 25 }
        }
    }
    upgrade_decryption_boost = {
        available = { has_done_agency_upgrade = upgrade_form_department }
        level = { modifier = { decryption_power = 25 } }
        level = { modifier = { decryption_power = 10 } }
    }
}
branch_defense = {
    upgrade_passive_defense = {
        level = { modifier = { intelligence_agency_defense = 1.5 } }
        level = { modifier = { intelligence_agency_defense = 1.25 } }
    }
}
"#;

    #[test]
    fn parses_upgrade_branches_levels_and_prerequisites() {
        let doc = test_doc(UPGRADES);
        let mut db = AgencyUpgradeDb::default();
        db.merge_doc(&doc);
        assert_eq!(db.branches.len(), 2);
        assert_eq!(db.upgrades.len(), 3);
        let form = &db.upgrades["upgrade_form_department"];
        assert_eq!(form.branch, "branch_crypto");
        assert_eq!(form.ai_factor, 2.0);
        assert_eq!(
            form.progress_modifiers,
            vec![("civilian_factory_use".to_string(), 8.0)]
        );
        assert_eq!(form.max_level(), 1);
        assert_eq!(form.modifier_total(1, "decryption_power"), 25.0);
        let boost = &db.upgrades["upgrade_decryption_boost"];
        assert_eq!(
            boost.prerequisites,
            vec!["upgrade_form_department".to_string()]
        );
        assert_eq!(boost.max_level(), 2);
        assert_eq!(boost.modifier_total(2, "decryption_power"), 35.0);
    }

    #[test]
    fn agency_creation_slots_and_upgrade_gating() {
        let mut db = AgencyUpgradeDb::default();
        db.merge_doc(&test_doc(UPGRADES));
        let mut agency = Agency::new("GER");
        assert!(!agency.is_created());
        assert_eq!(
            agency.start_upgrade(&db, "upgrade_form_department"),
            Err(UpgradeBlock::AgencyNotCreated)
        );
        for _ in 0..AGENCY_CREATION_DAYS {
            agency.tick_creation_day();
        }
        assert!(agency.is_created());
        assert_eq!(agency.operative_slots(3), 3);
        assert_eq!(
            agency.start_upgrade(&db, "upgrade_decryption_boost"),
            Err(UpgradeBlock::MissingUpgrade(
                "upgrade_form_department".into()
            ))
        );
        agency
            .start_upgrade(&db, "upgrade_form_department")
            .unwrap();
        assert_eq!(
            agency.start_upgrade(&db, "upgrade_passive_defense"),
            Err(UpgradeBlock::AlreadyUpgrading)
        );
        for _ in 0..AGENCY_UPGRADE_DAYS {
            agency.tick_upgrade_day();
        }
        assert_eq!(agency.level_of("upgrade_form_department"), 1);
        assert_eq!(
            agency.modifier_total(&db, "intelligence_agency_defense"),
            0.0
        );
        assert!(agency
            .start_upgrade(&db, "upgrade_decryption_boost")
            .is_ok());
        assert_eq!(
            agency.next_upgrade_pp_cost(),
            AGENCY_UPGRADE_BASE_PP_COST * 2
        );
        assert!(!agency.can_become_spymaster());
    }

    #[test]
    fn intel_ledger_caps_static_sources_and_country_total() {
        let mut ledger = IntelLedger::new();
        ledger.set_static(
            IntelSourceKind::BrokenCipher,
            IntelValues::new(100.0, 10.0, 0.0, 0.0),
        );
        // Broken cipher is capped at 60 per category.
        assert_eq!(ledger.category(IntelCategory::Civilian), 60.0);
        ledger.add_static(
            IntelSourceKind::Radar,
            IntelValues::new(8.0, 4.0, 0.0, 10.0),
        );
        assert_eq!(ledger.category(IntelCategory::Civilian), 68.0);
        // Intel network is capped by STATIC_INTEL_SOURCE_INTEL_NETWORK_MAXIMUMS.
        ledger.set_static(
            IntelSourceKind::IntelNetwork,
            IntelValues::new(50.0, 50.0, 50.0, 50.0),
        );
        let total = ledger.total();
        assert_eq!(total.get(IntelCategory::Civilian), 98.0);
        assert_eq!(total.get(IntelCategory::Navy), 40.0);
        assert!((total.get(IntelCategory::Army) - 44.0).abs() < 1e-4);
    }

    #[test]
    fn dynamic_pool_aggregates_and_decays() {
        let mut pool = DynamicIntelPool::new(IntelSourceKind::LandCombat).unwrap();
        pool.add_day(IntelValues::new(0.0, 100.0, 0.0, 0.0));
        let after_one = pool.value.get(IntelCategory::Army);
        // 0.25 * ln(101) + 100/10 = 1.1538 + 10
        assert!((after_one - 11.1538).abs() < 1e-3);
        pool.add_day(IntelValues::ZERO);
        assert!((pool.value.get(IntelCategory::Army) - after_one * 0.985).abs() < 1e-3);
        // Contribution is capped at MAXIMUMS (army 30).
        for _ in 0..50 {
            pool.add_day(IntelValues::new(0.0, 100.0, 0.0, 0.0));
        }
        assert_eq!(pool.contribution().get(IntelCategory::Army), 30.0);
        assert_eq!(pool.contribution().get(IntelCategory::Civilian), 0.0);
    }

    #[test]
    fn crypto_strength_and_decryption_bonus_cycle() {
        assert_eq!(crypto_level(0), CRYPTO_BASE_CRYPTO_LEVEL);
        assert_eq!(
            crypto_level(2),
            CRYPTO_BASE_CRYPTO_LEVEL + 2.0 * CRYPTO_CRYPTO_LEVEL_PER_CRYPTO_UPGRADE
        );
        let mut cipher = CipherState::new(1);
        let target = crypto_level(3);
        let mut activated = false;
        for _ in 0..2000 {
            if cipher.tick_day(1000.0, target) == Some(CryptoEvent::Activated) {
                activated = true;
                break;
            }
        }
        assert!(
            activated,
            "1000 decryption power should solve a 12000+ level cipher"
        );
        assert!(cipher.has_active_bonus());
        assert!(
            (cipher.intel_bonus() - TARGET_INTEL_FROM_DECRYPTION * cipher.progress).abs() < 1e-4
        );
        for _ in 0..CRYPTO_ACTIVE_BONUS_DURATION {
            cipher.tick_day(0.0, target);
        }
        assert!(!cipher.has_active_bonus());
        assert_eq!(cipher.intel_bonus(), 0.0);
    }

    #[test]
    fn operative_lifecycle_and_roster_slots() {
        let mut agency = Agency::new("FRA");
        agency.creation_days = AGENCY_CREATION_DAYS;
        for _ in 0..AGENCY_UPGRADE_PER_OPERATIVE_SLOT {
            let name = format!("u{}", agency.total_upgrades());
            agency.levels.insert(name, 1);
        }
        let mut roster = OperativeRoster::new(agency, 2);
        assert_eq!(roster.slots(), 3);
        let mut op = Operative::new("Jeannie Rousseau", "FRA");
        op.add_experience(250.0);
        assert_eq!(op.level(), 3);
        assert_eq!(op.recruitment_days(), AGENCY_OPERATIVE_RECRUITMENT_TIME);
        roster.recruit(op).unwrap();
        let captured = &mut roster.operatives[0];
        captured.capture();
        assert_eq!(
            captured.state.days_disabled(),
            OPERATIVE_CAPTURE_DURATION_IN_DAYS
        );
        for _ in 0..OPERATIVE_CAPTURE_DURATION_IN_DAYS {
            roster.tick_day();
        }
        assert!(roster.operatives.is_empty() || roster.operatives[0].is_available());
    }

    const OPERATION: &str = r#"
operation_test = {
    name = operation_test
    priority = 4
    days = 75
    network_strength = 50
    operatives = 2
    equipment = { transport_plane_equipment = 2 }
    risk_chance = 0.1
    experience = 2
    cost_multiplier = 0.05
    phases = {
        infiltration_border = { base = 25 }
        infiltration_paradrop = {
            base = 25
            modifier = {
                ROOT = { has_equipment = { transport_plane_equipment < 1 } }
                factor = 0
            }
        }
    }
    phases = { execution = { base = 100 } }
}
"#;

    #[test]
    fn parses_operation_and_resolves_deterministically() {
        let doc = test_doc(OPERATION);
        let mut db = OperationsDb::default();
        db.merge_doc(&doc);
        assert_eq!(db.len(), 1);
        let op = &db.operations["operation_test"];
        assert_eq!(op.days, 75);
        assert_eq!(op.operatives, 2);
        assert_eq!(op.equipment["transport_plane_equipment"], 2);
        assert_eq!(op.phase_groups.len(), 2);
        assert_eq!(op.phase_groups[0].len(), 2);
        let weights = op.phase_weights(0, |_| true);
        assert_eq!(weights[0], ("infiltration_border".to_string(), 25.0));
        assert_eq!(weights[1], ("infiltration_paradrop".to_string(), 0.0));
        let weights_unmet = op.phase_weights(0, |_| false);
        assert_eq!(
            weights_unmet[1],
            ("infiltration_paradrop".to_string(), 25.0)
        );

        let mut request = MissionRequest::new(op, 3, 60.0);
        assert!(request.requirements_met());
        assert_eq!(request.duration_days(), 75);
        assert_eq!(request.equipment_cost(), 2.0);
        request.previous_runs = 2;
        assert!((request.duration_days() as f32 - 75.0).abs() < 1e-4);
        assert!((request.equipment_cost() - 2.2).abs() < 1e-4);

        let a = resolve_mission(&request, 42);
        let b = resolve_mission(&request, 42);
        assert_eq!(a, b);
        assert!(a.launched);
        assert_eq!(a.days, 75);
        assert_eq!(a.phases.len(), 2);
        assert_eq!(a.killed + a.injured + a.captured, a.detected);

        let weak = MissionRequest::new(op, 1, 10.0);
        assert_eq!(resolve_mission(&weak, 42), MissionOutcome::not_launched());
    }

    #[test]
    fn intel_effects_scale_with_advantage() {
        let ours = IntelValues::new(50.0, 80.0, 20.0, 10.0);
        let theirs = IntelValues::new(50.0, 30.0, 20.0, 10.0);
        let effects = IntelEffects::from_intel(ours, theirs);
        assert!((effects.army_combat - 0.5 * MAX_INTEL_COMBAT_BONUS).abs() < 1e-5);
        assert_eq!(effects.navy_combat, 0.0);
        assert!((effects.planning - 0.8 * MAX_INTEL_PLANNING_BONUS).abs() < 1e-5);
        assert!((effects.production - 0.5 * MAX_INTEL_PRODUCTION_BONUS).abs() < 1e-5);
        assert_eq!(effects.naval_spotting, 0.0);
    }

    #[test]
    fn real_hoi4_intel_data_loads_and_runs_one_mission() {
        let Some(game_dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from) else {
            return;
        };
        if !game_dir.is_dir() {
            return;
        }
        let upgrades = AgencyUpgradeDb::load(&game_dir).expect("load agency upgrades");
        assert_eq!(upgrades.branches.len(), 5, "five shipped branches");
        assert!(
            upgrades.upgrades.len() >= 20,
            "got {} upgrades",
            upgrades.upgrades.len()
        );
        let form = &upgrades.upgrades["upgrade_form_department"];
        assert_eq!(form.modifier_total(1, "decryption_power"), 25.0);

        let operations = OperationsDb::load(&game_dir).expect("load operations");
        assert_eq!(operations.len(), 39, "39 shipped operations");
        let rescue = &operations.operations["operation_rescue_operative"];
        assert!(rescue.prevent_captured_operative_to_die);
        let infiltrate = &operations.operations["operation_infiltrate_civilian"];
        assert_eq!((infiltrate.days, infiltrate.operatives), (90, 2));
        assert_eq!(infiltrate.network_strength, 35.0);

        let mut agency = Agency::new("GER");
        agency.creation_days = AGENCY_CREATION_DAYS;
        agency.levels.insert("upgrade_form_department".into(), 1);
        agency.levels.insert("upgrade_passive_defense".into(), 2);
        assert_eq!(agency.defense(&upgrades), 2.75);
        assert_eq!(
            agency.operative_slots(2),
            2,
            "3 upgrades still below the 5-upgrade slot"
        );

        let mut request = MissionRequest::new(infiltrate, 3, 60.0);
        request.target_agency_defense = agency.defense(&upgrades);
        let first = resolve_mission(&request, 1936);
        let second = resolve_mission(&request, 1936);
        assert_eq!(first, second, "mission resolution is deterministic");
        assert!(first.launched && first.days == 90 && first.phases.len() == 3);
        assert_eq!(
            first.killed + first.injured + first.captured,
            first.detected
        );
    }
}
