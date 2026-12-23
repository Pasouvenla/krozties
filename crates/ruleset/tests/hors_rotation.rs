//! Les sorts qui frappent hors de la rotation.
//!
//! La rotation suppose une cible immobile. Ce qui ne frappe que si l'adversaire
//! bouge ou frappe (pièges du Sram, Barrière du Féca, Vendetta du Crâ, Holmgang,
//! Parade du Forgelance) compte sous un réglage que le joueur déclare (« la cible
//! déclenche N pièges par tour », « la cible vous frappe en mêlée N fois par
//! tour »), et rien sans lui. Un sort hors rotation sort du dénominateur et reste
//! nommé, jamais en silence.

use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn couverture(nom: &str, breed: u32) -> dofus_ruleset::snapshot::Coverage {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/{nom}.yaml"))
        .unwrap_or_else(|e| panic!("{nom}: {e}"));
    let snap = Snapshot::load(format!("{root}/data/snapshots/breed-{breed}.json"))
        .unwrap_or_else(|e| panic!("breed-{breed}: {e}"));
    rs.merge_snapshot(&snap);
    snap.coverage(&rs)
}

/// Les onze pièges et la Concentration de Chakra du Sram comptent : 36 sorts
/// qui frappent, tous au dénominateur, aucun manquant.
#[test]
fn les_pieges_du_sram_comptent() {
    let c = couverture("sram", 4);
    assert!(c.outside_rotation.is_empty(), "{:?}", c.outside_rotation);
    assert_eq!(c.damaging, 36);
    for nom in ["Piège Sournois", "Calamité", "Concentration de Chakra"] {
        assert!(!c.missing.iter().any(|n| n == nom), "{nom} : {:?}", c.missing);
    }
}

/// La Barrière du Féca aussi.
#[test]
fn la_barriere_du_feca_compte() {
    let c = couverture("feca", 1);
    assert!(c.outside_rotation.is_empty(), "{:?}", c.outside_rotation);
    assert_eq!(c.damaging, 30);
}

/// Et Vendetta du Crâ, le Holmgang et la Parade du Forgelance.
#[test]
fn ce_qui_attend_un_geste_de_l_adversaire_compte_aussi() {
    for (nom, breed) in [("cra", 9), ("forgelance", 20)] {
        let c = couverture(nom, breed);
        assert!(c.outside_rotation.is_empty(), "{nom} : {:?}", c.outside_rotation);
        assert!(c.missing.is_empty(), "{nom} : {:?}", c.missing);
    }
}

/// Hors combat, Marée n'a plus qu'une façon de partir, et rien ne lit un compteur que
/// seul un combat suit.
#[test]
fn la_rotation_ignore_ce_que_seul_un_combat_suit() {
    let dossier = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets");
    let mut classes = 0;
    for f in std::fs::read_dir(dossier).unwrap() {
        let mut rs = Ruleset::load(f.unwrap().path()).unwrap_or_else(|e| panic!("{e}"));
        rs.pour_la_rotation();
        assert_eq!(rs.problems(), Vec::<String>::new(), "{}", rs.class);
        assert!(rs.resources.iter().all(|r| !r.fight_only));
        classes += 1;
    }
    assert_eq!(classes, 20);
    let mut rs = Ruleset::load(format!("{dossier}/steamer.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let maree = |rs: &Ruleset| rs.spells.iter().find(|s| s.id == "maree").unwrap().alternatives();
    let noms: Vec<String> = maree(&rs).into_iter().map(|s| s.name.fr).collect();
    assert_eq!(noms, ["Marée (sur une cible)", "Marée (sur soi)"]);
    rs.pour_la_rotation();
    let seule = maree(&rs);
    assert_eq!(seule.len(), 1);
    assert_eq!((seule[0].name.fr.as_str(), seule[0].effects.len()), ("Marée", 1));
    assert!(seule[0].extra_casts.is_none() && seule[0].blocked_by.is_none());
}
