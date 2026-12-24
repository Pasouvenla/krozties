//! Un poison dont le montant suit le palier de son compteur.
//!
//! Les Toxines du Sram sont le seul sort du parc dans ce cas : six paliers, de 7-9 à
//! 37-39, qu'un dégât de piège monte un à un. Les dégâts d'un état se tabulent sur le
//! domaine de son compteur et se lisent à l'exécution : calculés une fois à compteurs
//! nuls, une ligne sous `active_at` n'y serait jamais active.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn sram() -> Ruleset {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/sram.yaml"))
        .unwrap_or_else(|e| panic!("{e}"));
    let snap = Snapshot::load(format!("{root}/data/snapshots/breed-4.json")).unwrap();
    rs.merge_snapshot(&snap);
    rs
}

/// Ce que le poison vaut à l'ouverture de chaque tour, sur un deck réduit aux Toxines.
fn tics(palier: Option<u8>, tours: &[&[&str]]) -> Vec<f64> {
    let build = Build {
        name: "Sram".into(),
        profile: DamageProfile {
            power: 170,
            flat_crit_damage: 0,
            elements: [ElementStats {
                characteristic: 630,
                flat_damage: 56,
            }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: vec!["toxines".into()],
    };
    let sc = Scenario {
        poussees_bloquees: false,
        horizon: tours.len() as u8,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: palier.map(|p| ("toxines".to_string(), p)).into_iter().collect(),
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    let tours: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let s = Engine::new(&sram(), build, sc).unwrap_or_else(|e| panic!("{e}")).replay(&tours).unwrap_or_else(|e| panic!("{e}"));
    s.turns.iter().map(|t| t.opening_damage.as_f64()).collect()
}

/// Six de base par palier, sur 7-9 : fois neuf pour 800 de caractéristique, plus 56.
#[test]
fn chaque_palier_frappe_a_sa_valeur() {
    for palier in 1..=6u8 {
        let base = 8.0 + 6.0 * f64::from(palier - 1);
        assert_eq!(tics(Some(palier), &[&[]]), [base * 9.0 + 56.0], "palier {palier}");
    }
}

/// Relancer les Toxines ne les monte pas : le poison repart de son premier palier, pour
/// deux tours.
#[test]
fn sans_piege_le_poison_reste_a_son_premier_palier() {
    let premier = 8.0 * 9.0 + 56.0;
    let lancer: &[&str] = &["toxines"];
    let joues = tics(None, &[lancer, lancer, lancer, &[], &[], &[]]);
    assert_eq!(joues, [0.0, premier, premier, premier, premier, 0.0]);
}
