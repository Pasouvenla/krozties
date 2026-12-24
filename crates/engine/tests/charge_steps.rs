//! Charges whose steps are not all worth the same.
//!
//! Read off the computed tooltip of Crâ's Flèche Punitive on one build: 454-501
//! with no charge, 737-784 at one, 1114-1162 at two. The gaps are 283 then 377,
//! and their ratio is exactly 32/24: the two values the game data carries for
//! effect 293, at delays 1 and 2. The ratio settles it, being invariant on one
//! build. Modelled as one flat amount per step, the second charge would add 24
//! again instead of 32.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn cra() -> Ruleset {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/cra.yaml"))
        .unwrap_or_else(|e| panic!("{e}"));
    let snap = Snapshot::load(format!("{root}/data/snapshots/breed-9.json")).unwrap();
    rs.merge_snapshot(&snap);
    rs
}

fn casts(spell: &str, deck: &[&str]) -> Vec<f64> {
    let build = Build {
        name: "Crâ".into(),
        profile: DamageProfile {
            power: 200,
            flat_crit_damage: 120,
            elements: [ElementStats {
                characteristic: 700,
                flat_damage: 90,
            }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 30,
        modifiers: vec![],
        deck: deck.iter().map(|s| s.to_string()).collect(),
    };
    let sc = Scenario {
        poussees_bloquees: false,
        horizon: 8,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(&cra(), build, sc)
        .unwrap_or_else(|e| panic!("{e}"))
        .solve()
        .turns
        .iter()
        .flat_map(|t| {
            t.casts
                .iter()
                .filter(|c| c.id == spell)
                .map(|c| c.damage.as_f64())
        })
        .collect()
}

/// The two steps are worth 24 and 32, so the second gap is a third larger than
/// the first. Checked as a ratio, which survives any build.
#[test]
fn punitive_steps_are_not_equal() {
    let d = casts("fleche_punitive", &["fleche_punitive", "fleche_glacee"]);
    assert!(d.len() >= 3, "need three casts, got {d:?}");
    let premier = d[1] - d[0];
    let second = d[2] - d[1];
    assert!(
        premier > 0.0 && second > 0.0,
        "both gaps must be positive: {d:?}"
    );
    let ratio = second / premier;
    let attendu = 32.0 / 24.0;
    assert!(
        (ratio - attendu).abs() < 0.02,
        "second gap over first is {ratio:.3}, expected {attendu:.3} (32/24): {d:?}"
    );
}

/// Flèche d'Expiation's steps ARE equal, at 36 each. Same shape of test, so a
/// change that flattened Punitive would not pass by looking like Expiation.
#[test]
fn expiation_steps_are_equal() {
    let d = casts(
        "fleche_d_expiation",
        &["fleche_d_expiation", "fleche_glacee"],
    );
    assert!(d.len() >= 3, "need three casts, got {d:?}");
    let premier = d[1] - d[0];
    let second = d[2] - d[1];
    assert!(
        (second / premier - 1.0).abs() < 0.02,
        "Expiation's steps are constant: {d:?}"
    );
}

/// What each cast of `spell` gains over a bare one, on a build that adds nothing to a
/// spell's base damage. One entry per turn, `true` when the spell is cast.
fn gains(spell: &str, turns: &[bool]) -> Vec<f64> {
    let build = Build {
        name: "Crâ".into(),
        profile: DamageProfile { elements: [ElementStats::default(); 5], ..Default::default() },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: vec![spell.into()],
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        horizon: turns.len() as u8,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    let engine = Engine::new(&cra(), build, scenario).unwrap_or_else(|e| panic!("{e}"));
    let casts: Vec<Vec<String>> = turns.iter().map(|&t| if t { vec![spell.to_string()] } else { vec![] }).collect();
    let played = engine.replay(&casts).unwrap_or_else(|e| panic!("{e}"));
    let damage: Vec<f64> = played.turns.iter().flat_map(|t| t.casts.iter().map(|c| c.damage.as_f64())).collect();
    damage.iter().map(|d| d - damage[0]).collect()
}

/// A bonus holds for its own turn alone: 1 and 2 turns after a cast for Punitive, 2 and 4
/// for Expiation. Casting late loses it.
#[test]
fn a_bonus_only_holds_on_its_own_turn() {
    const X: bool = true;
    const O: bool = false;
    let punitive = |turns: &[bool]| gains("fleche_punitive", turns);
    assert_eq!(punitive(&[X, X, X, X]), [0.0, 24.0, 56.0, 56.0]);
    assert_eq!(punitive(&[X, O, X, X]), [0.0, 32.0, 24.0]);
    assert_eq!(punitive(&[X, X, O, X]), [0.0, 24.0, 32.0]);
    assert_eq!(punitive(&[X, O, O, X]), [0.0, 0.0]);

    let expiation = |turns: &[bool]| gains("fleche_d_expiation", turns);
    assert_eq!(expiation(&[X, O, X, O, X, O, X]), [0.0, 36.0, 72.0, 72.0]);
    assert_eq!(expiation(&[X, O, O, X]), [0.0, 0.0]);
    assert_eq!(expiation(&[X, O, O, O, X]), [0.0, 36.0]);
    assert_eq!(expiation(&[X, O, X, O, O, X]), [0.0, 36.0, 0.0]);
}
