//! Un bonus de dommages réservé aux tours impairs ne vaut qu'à ceux-là, et celui
//! des tours pairs qu'aux autres, selon la parité du premier tour.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

/// Les dégâts de deux tours de Pression sous un bonus de 50 % réservé à `quand`.
fn deux_tours(quand: When, premier_impair: bool) -> (f64, f64) {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/iop.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{root}/data/snapshots/breed-8.json")).unwrap());
    let build = Build {
        name: "test".into(),
        profile: DamageProfile {
            elements: [ElementStats {
                characteristic: 400,
                flat_damage: 60,
            }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![BuildModifier {
            id: "bonus".into(),
            percent: 150,
            when: quand,
        }],
        deck: vec!["pression".into()],
    };
    let sc = Scenario {
        poussees_bloquees: false,
        horizon: 2,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        targets: 1,
        starting_turn_is_odd: premier_impair,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    let s = Engine::new(&rs, build, sc).unwrap_or_else(|e| panic!("{e}")).solve();
    (s.turns[0].damage.as_f64(), s.turns[1].damage.as_f64())
}

#[test]
fn un_bonus_ne_vaut_qu_aux_tours_qu_il_vise() {
    let de_moitie = |fort: f64, faible: f64| (fort / faible - 1.5).abs() < 0.01;
    for (quand, premier_impair, le_premier) in [
        (When::OddTurns, true, true),
        (When::EvenTurns, true, false),
        (When::OddTurns, false, false),
        (When::EvenTurns, false, true),
    ] {
        let (un, deux) = deux_tours(quand, premier_impair);
        let (fort, faible) = if le_premier { (un, deux) } else { (deux, un) };
        assert!(de_moitie(fort, faible), "{quand:?}, premier tour impair {premier_impair} : {un} puis {deux}");
    }
    let (un, deux) = deux_tours(When::Always, true);
    assert_eq!(un, deux);
}
