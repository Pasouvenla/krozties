//! Le bouton « Annuler » : une recherche s'interrompt en cours de route.
//!
//! Seul test de ce fichier, exprès : le drapeau d'arrêt est unique pour tout le
//! processus, et chaque résolution l'oublie en démarrant. Un fichier de tests
//! d'intégration est un processus à part.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn regles() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/xelor.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-5.json")).unwrap());
    rs.pour_la_rotation();
    rs
}

fn moteur(rs: &Ruleset) -> Engine {
    let deck = [
        "gelure", "ralentissement", "compte_goutte", "permutation", "petrification",
        "clepsydre", "glas", "souvenir", "engrenage", "poussiere",
    ];
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile {
            power: 100,
            elements: [ElementStats { characteristic: 300, flat_damage: 0 }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: deck.map(String::from).to_vec(),
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        etats_declares: vec![],
        horizon: 8,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        targets: 2,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: rs.budgets.iter().map(|b| (b.id.clone(), b.default)).collect(),
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(rs, build, scenario).unwrap_or_else(|e| panic!("{e}"))
}

/// Une recherche qu'on arrête à son deuxième tour ne rend rien, et ne va pas au bout. La
/// suivante repart : l'arrêt demandé ne vaut que pour la recherche en cours.
#[test]
fn une_recherche_s_arrete_en_chemin_et_ne_rend_rien() {
    let rs = regles();
    let entiere = moteur(&rs);
    let complet = entiere.solve().total;

    let moteur = moteur(&rs);
    let arretee = std::thread::scope(|fils| {
        let recherche = fils.spawn(|| moteur.solve_annulable());
        while !recherche.is_finished() {
            let (tour, .., en_cours) = AVANCEMENT.lire();
            if en_cours && tour >= 2 {
                ARRET.demander();
                break;
            }
            std::thread::yield_now();
        }
        recherche.join().unwrap()
    });
    assert!(arretee.is_none(), "une recherche arrêtée ne rend pas de rotation");
    let (faits, tous) = (moteur.stats().nodes, entiere.stats().nodes);
    assert!(faits * 2 < tous, "l'arrêt a été lu trop tard : {faits} nœuds sur {tous}");

    assert_eq!(moteur.solve_annulable().map(|s| s.total), Some(complet));
}
