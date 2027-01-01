//! Les Téléfrags du Xélor : les PA qu'ils rendent, tout de suite ou au tour suivant, et ce
//! qu'ils font de la Synchro, du Cadran et des relances.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

const SUR_SOI: &str = "Rembobinage (sur soi)";
const EXPLOSER: &str = "Synchro (explosion)";
const REINVOQUER: &str = "Synchro (explosion, puis réinvocation)";

/// Ceux qui déplacent l'ennemi : la Synchro peut se trouver à l'autre bout de l'échange.
const DEPLACENT_L_ENNEMI: [&str; 13] = [
    "gelure", "compte_goutte", "souvenir", "engrenage", "poussiere", "distorsion", "frappe_de_xelor", "perturbation",
    "rouage", "sables_du_temps", "raulebaque", "desynchronisation", "paradoxe",
];

/// Ceux qui se lancent aussi sur une cible sans Téléfrag.
const RETIRENT_S_IL_Y_EST: [&str; 4] = ["dessechement", "gousset", "rayon_obscur", "regulateur"];

fn xelor() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/xelor.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-5.json")).unwrap());
    rs
}

/// À 12 PA, sans caractéristique ni critique, et ce nombre de Téléfrags par tour.
fn moteur(rs: &Ruleset, budget: u8, deck: Vec<String>, tours: usize) -> Engine {
    let nu = DamageProfile {
        level: 200,
        elements: [ElementStats { characteristic: 0, flat_damage: 0 }; 5],
        ..Default::default()
    };
    let build = Build {
        name: "banc".into(),
        profile: nu,
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: -100,
        modifiers: vec![],
        deck,
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        horizon: tours as u8,
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![("telefrag_per_turn".into(), budget)],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(rs, build, scenario).unwrap_or_else(|e| panic!("{e}"))
}

fn jouer(budget: u8, tours: &[&[&str]]) -> Result<Vec<TurnPlan>, String> {
    jouer_avec(xelor(), budget, tours)
}

fn jouer_avec(mut rs: Ruleset, budget: u8, tours: &[&[&str]]) -> Result<Vec<TurnPlan>, String> {
    let lancers: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let sort = |nom: &String| {
        let vus = |s: &&dofus_ruleset::SpellDef| s.id == *nom || s.alternatives().iter().any(|a| a.name.fr == *nom);
        rs.spells.iter().find(vus).unwrap_or_else(|| panic!("aucun sort {nom}")).id.clone()
    };
    let mut deck: Vec<String> = lancers.concat().iter().map(sort).collect();
    deck.sort();
    deck.dedup();
    rs.pour_le_deck(&deck);
    Ok(moteur(&rs, budget, deck, tours.len()).replay(&lancers)?.turns)
}

/// Les PA qui restent à chaque tour.
fn restes(budget: u8, tours: &[&[&str]]) -> Vec<i16> {
    let joues = jouer(budget, tours).unwrap_or_else(|e| panic!("{tours:?} : {e}"));
    joues.iter().map(|t| t.ap_left).collect()
}

/// Les dégâts du dernier lancer.
fn dernier(tours: &[&[&str]]) -> i64 {
    dernier_avec(6, tours)
}

fn dernier_avec(budget: u8, tours: &[&[&str]]) -> i64 {
    let joues = jouer(budget, tours).unwrap_or_else(|e| panic!("{tours:?} : {e}"));
    joues.last().unwrap().casts.last().unwrap().damage.round()
}

fn refuse(tours: &[&[&str]]) -> bool {
    jouer(6, tours).is_err()
}

#[test]
fn un_telefrag_rend_deux_pa_une_fois_par_sort_et_par_tour() {
    for sort in ["teleportation", "astrolabe", "raulebaque", "rembobinage", "desynchronisation"] {
        assert_eq!(restes(6, &[&["permutation"], &[sort]]), [10, 12], "{sort}");
    }
    assert_eq!(restes(6, &[&["desynchronisation", "desynchronisation"]]), [10]);
    // Raulebaque et les autres veulent un déplacement avant eux, au premier tour.
    for sort in ["raulebaque", "rembobinage", SUR_SOI, "remanence", "espace_temps", "instabilite"] {
        assert!(refuse(&[&[sort]]), "{sort}");
        for avant in ["desynchronisation", "astrolabe"] {
            assert!(!refuse(&[&[avant, sort]]), "{sort} après {avant}");
        }
    }
    // Ce qu'un Téléfrag apporte de plus ne s'annonce que s'il a lieu.
    let mentions = |tour: &[&str]| -> Vec<Vec<String>> {
        let joues = jouer(6, &[&["permutation"], tour]).unwrap_or_else(|e| panic!("{e}"));
        joues[1].casts.iter().map(|c| c.notes.clone()).collect()
    };
    assert_eq!(mentions(&["desynchronisation", "desynchronisation"]), [["+2 PA"], ["sans génération"]]);
    assert_eq!(mentions(&["desynchronisation", "raulebaque"])[0], ["+2 PA"]);
    assert_eq!(mentions(&["espace_temps", "ralentissement"])[1], ["+2 PA"]);
    // Sur une cible déjà Téléfrag aussi.
    assert_eq!(restes(6, &[&["permutation"], &["raulebaque", "rembobinage", "astrolabe"]]), [10, 12]);
}

/// Trois de base en plus dans les quatre éléments du Glas, pour chaque Téléfrag retiré.
#[test]
fn un_telefrag_retire_donne_un_cran_de_glas() {
    for sort in ["petrification", "clepsydre", "refraction", "horloge"].iter().chain(&RETIRENT_S_IL_Y_EST) {
        assert_eq!(dernier(&[&["rouage", sort, "glas"]]), 4 * (3 + 3), "{sort}");
    }
    for sort in RETIRENT_S_IL_Y_EST {
        assert!(refuse(&[&[sort, "glas"]]), "{sort} sans Téléfrag");
    }
}

/// Lancé sans Téléfrag à retirer, un sort ne réveille pas l'Aiguille et n'avance pas le Sablier.
#[test]
fn sans_telefrag_rien_ne_repond_au_retrait() {
    for sort in RETIRENT_S_IL_Y_EST {
        assert_eq!(dernier(&[&["aiguille", sort]]), dernier(&[&[sort]]), "{sort}");
        assert!(dernier(&[&["aiguille", "rouage", sort]]) > dernier(&[&["rouage", sort]]), "{sort}");
        let ouvertures = |tour: &[&str]| -> Vec<bool> {
            let joues = jouer(6, &[tour, &[], &[]]).unwrap_or_else(|e| panic!("{e}"));
            joues.iter().map(|t| t.opening_damage.round() > 0).collect()
        };
        assert_eq!(ouvertures(&["sablier", sort]), [false, false, true], "{sort}");
        assert_eq!(ouvertures(&["sablier", "rouage", sort]), [false, true, false], "{sort}");
    }
}

/// Un sort qui a déjà rendu ses PA à une cible déjà Téléfrag n'y prend rien.
#[test]
fn le_budget_ne_compte_que_les_telefrags_qui_servent() {
    assert_eq!(restes(1, &[&["permutation"], &["raulebaque", "rembobinage"]]), [10, 10]);
    assert_eq!(restes(2, &[&["permutation"], &["desynchronisation", "desynchronisation", "raulebaque"]]), [10, 10]);
}

/// Sans limite, le nombre de Téléfrags du tour ne sépare plus deux états qui se valent.
#[test]
fn sans_limite_la_recherche_ne_compte_rien() {
    let deck = ["frappe_de_xelor", "gelure", "petrification"].map(String::from);
    let chercher = |budget| {
        let moteur = moteur(&xelor(), budget, deck.to_vec(), 2);
        (moteur.solve().total, moteur.stats().nodes)
    };
    let ((avec, comptes), (sans, nus)) = (chercher(u8::MAX - 1), chercher(u8::MAX));
    assert_eq!(avec, sans);
    assert!(nus < comptes, "{nus} et {comptes}");
}

/// Ceux-là s'ajoutent au budget. Le Flou Temporel rend des PA sans Téléfrag, l'Instabilité
/// l'inverse.
#[test]
fn ce_qui_se_prepare_arrive_au_tour_suivant() {
    for (sort, cout, pa, telefrag) in [
        ("premonition", 2, 2, true),
        (SUR_SOI, 2, 2, true),
        ("remanence", 3, 2, true),
        ("flou_temporel", 2, 2, false),
        ("instabilite", 3, 0, true),
    ] {
        assert_eq!(restes(0, &[&["permutation"], &[sort], &[], &[]]), [8, 12 - cout, 12 + pa, 12], "{sort}");
        let frappe = jouer(0, &[&["permutation"], &[sort], &["clepsydre"]]);
        assert_eq!(frappe.is_ok(), telefrag, "{sort}");
        // Posé au début du tour, il en dure deux ; à la fin de celui d'avant, un seul.
        let frappe = jouer(0, &[&["permutation"], &[sort], &[], &["clepsydre"]]);
        assert_eq!(frappe.is_ok(), sort == "premonition", "{sort}");
    }
    let tous: &[&str] = &["premonition", "flou_temporel", SUR_SOI, "remanence"];
    assert_eq!(restes(0, &[&["permutation"], tous, &[], &[]]), [8, 3, 20, 12]);
    // Le plus long des deux l'emporte.
    for deux in [["premonition", "instabilite"], [SUR_SOI, "fuite_du_temps"]] {
        assert!(jouer(0, &[&["permutation"], &deux, &[], &["clepsydre"]]).is_ok(), "{deux:?}");
    }
    // Un Téléfrag préparé n'arrive qu'une fois.
    assert!(jouer(0, &[&["premonition"], &["clepsydre"], &["clepsydre"]]).is_err());
}

#[test]
fn la_synchro_explose_selon_les_tours_qui_l_ont_renforcee() {
    let tours: [&[&str]; 4] =
        [&["synchro", "desynchronisation"], &["raulebaque"], &["permutation", "souvenir"], &["gelure"]];
    for (n, degats) in [(1, 138), (2, 414), (3, 690), (4, 966)] {
        let finir = |fin: &[&'static str]| {
            let mut joues: Vec<Vec<&str>> = tours[..n].iter().map(|t| t.to_vec()).collect();
            joues[n - 1].extend(fin);
            dernier(&joues.iter().map(|t| t.as_slice()).collect::<Vec<_>>())
        };
        assert_eq!(finir(&[EXPLOSER]), degats);
        // Réinvoquée, elle repart de rien, et sa relance court encore les premiers tours.
        if n == 4 {
            assert_eq!((finir(&[REINVOQUER]), finir(&[REINVOQUER, "desynchronisation", EXPLOSER])), (966, 138));
        }
    }
    // Deux échanges du même tour ne comptent qu'une fois, et quatre tours au plus.
    assert_eq!(dernier(&[&["synchro", "desynchronisation", "souvenir"], &["raulebaque", EXPLOSER]]), 414);
    assert_eq!(dernier(&[&tours[..], &[&["rouage", EXPLOSER]]].concat()), 966);
    // Un seul sort ne la renforce qu'une fois.
    let seul = "desynchronisation";
    assert_eq!(dernier(&[&["synchro", seul], &[seul], &[seul, EXPLOSER]]), 138);
}

/// Il lui faut un échange du tour, et rien ne se lance après.
#[test]
fn la_synchro_explose_en_dernier_et_une_seule_fois() {
    assert!(refuse(&[&["synchro", EXPLOSER]]));
    assert!(refuse(&[&["synchro", "desynchronisation"], &[EXPLOSER]]));
    assert!(refuse(&[&["synchro", "desynchronisation", EXPLOSER, "permutation"]]));
    assert!(refuse(&[&["synchro", "desynchronisation", EXPLOSER], &["raulebaque", EXPLOSER]]));
    // Une autre invocation remplace la première ; réinvoquée, elle attend un nouvel échange.
    let tours: &[&[&str]] = &[&["synchro", "desynchronisation"], &["raulebaque"], &["souvenir"]];
    assert_eq!(dernier(&[tours, &[&["synchro", "desynchronisation", EXPLOSER]]].concat()), 138);
    assert!(refuse(&[tours, &[&["desynchronisation", REINVOQUER, EXPLOSER]]].concat()));
    assert!(refuse(&[tours, &[&["desynchronisation", "synchro", EXPLOSER]]].concat()));
    for invoquer in ["synchro", REINVOQUER] {
        assert_eq!(dernier(&[tours, &[&["desynchronisation", invoquer], &["gelure", EXPLOSER]]].concat()), 138);
    }
    assert_eq!(restes(6, &[&["synchro", "desynchronisation", EXPLOSER], &["permutation"]]), [10, 10]);
}

/// Elle part d'elle-même : dite à part des lancers, elle ne se propose à la place d'aucun.
#[test]
fn l_explosion_n_est_pas_un_lancer() {
    let tour = ["synchro", "desynchronisation", EXPLOSER];
    let joues = jouer(6, &[&tour]).unwrap();
    assert_eq!(joues[0].casts.iter().map(|c| c.apart).collect::<Vec<_>>(), [false, false, true]);
    let mut rs = xelor();
    let deck = ["synchro", "desynchronisation"].map(String::from).to_vec();
    rs.pour_le_deck(&deck);
    let sorts = moteur(&rs, 6, deck, 1).remplacants(&[tour.map(String::from).to_vec()], 0, 2).unwrap();
    assert_eq!(sorts.iter().map(|c| c.spell.as_str()).collect::<Vec<_>>(), ["Désynchronisation"]);
}

/// Tous ceux qui échangent deux places la renforcent, ceux qui déplacent l'ennemi la touchent.
#[test]
fn chaque_generateur_renforce_la_synchro() {
    let les_autres = ["permutation", "pendule", "teleportation", "astrolabe", "rembobinage"];
    for sort in DEPLACENT_L_ENNEMI.into_iter().chain(les_autres) {
        // La Fuite du Temps la touche au tour d'après, sans rien prendre au budget.
        let ensuite: &[&[&str]] = &[&["permutation", "complice"], &["synchro", sort, "fuite_du_temps"], &[EXPLOSER]];
        assert_eq!((dernier_avec(6, ensuite), dernier_avec(0, ensuite)), (414, 138), "{sort}");
        let aussitot: &[&[&str]] = &[&["permutation", "complice"], &["synchro", sort, EXPLOSER]];
        if les_autres.contains(&sort) {
            assert!(refuse(aussitot), "{sort}");
        } else {
            assert_eq!(dernier(aussitot), 138, "{sort}");
            assert!(jouer(0, aussitot).is_err(), "{sort} hors budget");
        }
    }
    assert!(refuse(&[&["permutation", "complice"], &["synchro", "ralentissement", EXPLOSER]]));
    // C'est le Téléfrag manqué qui compte, pas un gain d'avant lui.
    let mut rs = xelor();
    let raulebaque = rs.spells.iter_mut().find(|s| s.id == "raulebaque").unwrap();
    raulebaque.effects.insert(0, serde_json::from_str(r#"{"effect": "gain", "resource": "xelor_telefrag"}"#).unwrap());
    let tours: &[&[&str]] = &[&["cadran_de_xelor"], &["synchro", "raulebaque", EXPLOSER]];
    assert!(jouer_avec(rs.clone(), 1, tours).is_ok());
    assert!(jouer_avec(rs, 0, tours).is_err());
}

/// Un Téléfrag la renforce au tour où il arrive : la fin de celui-ci, ou le suivant. Seule la
/// Fuite du Temps, qui déplace l'ennemi, la touche.
#[test]
fn un_telefrag_prepare_renforce_la_synchro_a_son_arrivee() {
    for (sort, a_la_fin_de_ce_tour) in
        [("fuite_du_temps", false), ("premonition", false), ("instabilite", false), (SUR_SOI, true), ("remanence", true)]
    {
        let debut: [&[&str]; 2] = [&["permutation"], &["synchro", sort]];
        let puis = |suite: &[&[&'static str]]| dernier(&[&debut, suite].concat());
        let explosion: &[&str] = &["desynchronisation", EXPLOSER];
        assert_eq!(puis(&[explosion]), if a_la_fin_de_ce_tour { 414 } else { 138 }, "{sort}");
        for attente in [1, 2] {
            assert_eq!(puis(&[vec![&[] as &[&str]; attente], vec![explosion]].concat()), 414, "{sort}");
        }
        assert!(refuse(&[&["permutation"], &["synchro", sort, EXPLOSER]]), "{sort}");
        assert_eq!(refuse(&[&["permutation"], &["synchro", sort], &[EXPLOSER]]), sort != "fuite_du_temps", "{sort}");
    }
    assert_eq!(dernier(&[&["permutation"], &["synchro", "fuite_du_temps"], &[EXPLOSER]]), 138);
    assert!(refuse(&[&["permutation"], &["synchro", "fuite_du_temps"], &[], &[EXPLOSER]]));
    assert_eq!(dernier(&[&["permutation"], &["synchro", "flou_temporel"], &[], &["desynchronisation", EXPLOSER]]), 138);
    // Sans position précédente, la Fuite du Temps ne prépare rien.
    assert!(refuse(&[&["synchro", "fuite_du_temps"], &[EXPLOSER]]));
}

/// La Faille la renforce, mais rien ne la touche jusqu'à la fin du tour.
#[test]
fn la_faille_protege_la_synchro_pour_le_tour() {
    assert!(refuse(&[&["complice", "synchro"], &["faille", "desynchronisation", EXPLOSER]]));
    assert!(refuse(&[&["complice", "synchro"], &["desynchronisation", "faille", EXPLOSER]]));
    assert_eq!(dernier(&[&["complice", "synchro"], &["faille"], &["desynchronisation", EXPLOSER]]), 414);
    // Invoquée après elle, la Synchro n'est pas protégée.
    let ensuite: &[&str] = &["faille", "synchro", "desynchronisation", EXPLOSER];
    assert_eq!(dernier(&[&["complice"], ensuite]), 138);
    assert_eq!(dernier(&[&["complice", "synchro"], &[], &[], ensuite]), 138);
}

/// Deux PA pour deux tours, sans cumul, à chaque tour où il voit le Xélor Téléfrag.
#[test]
fn le_cadran_rend_des_pa_au_xelor_telefrag() {
    assert_eq!(restes(6, &[&["cadran_de_xelor"], &[], &[]]), [9, 12, 12]);
    assert_eq!(restes(6, &[&["cadran_de_xelor", "permutation"], &[], &[], &[], &[]]), [7, 14, 14, 14, 12]);
    assert_eq!(restes(6, &[&["cadran_de_xelor"], &["momification"], &[], &[], &[]]), [9, 10, 14, 14, 12]);
    assert_eq!(restes(6, &[&["cadran_de_xelor"], &["momification", "permutation"], &[]]), [9, 8, 14]);
    // La Prémonition ne le rend Téléfrag qu'au tour suivant, où ses PA à elle arrivent aussi.
    let tours: &[&[&str]] = &[&["cadran_de_xelor"], &["premonition"], &[], &[], &[], &[], &[]];
    assert_eq!(restes(6, tours), [9, 10, 14, 14, 14, 14, 12]);
    // Les préparés rendent aussi leurs PA, au même tour.
    for (sort, pa) in [
        ("teleportation", 14),
        ("astrolabe", 14),
        ("pendule", 14),
        ("faille", 14),
        (SUR_SOI, 16),
        ("remanence", 16),
        ("raulebaque", 12),
    ] {
        assert_eq!(restes(6, &[&["cadran_de_xelor"], &["desynchronisation", sort], &[]])[2], pa, "{sort}");
    }
}

/// Chaque coup d'après rend la cible Téléfrag ; les 2 PA ne tombent qu'une fois.
#[test]
fn l_espace_temps_repond_aux_coups_qui_suivent() {
    let coups = |budget| restes(budget, &[&["permutation"], &["espace_temps", "ralentissement", "ralentissement"]])[1];
    assert_eq!((coups(0), coups(1), coups(6)), (6, 8, 8));
    // Ces PA sont les siens, pas ceux d'un autre sort qui a déjà rendu les siens.
    assert_eq!(restes(6, &[&["desynchronisation", "espace_temps", "ralentissement"]]), [10]);
    assert!(refuse(&[&["desynchronisation"], &["ralentissement", "espace_temps", "synchro", EXPLOSER]]));
    let tours: &[&[&str]] = &[&["desynchronisation"], &["espace_temps", "synchro", "ralentissement", EXPLOSER]];
    assert_eq!(dernier(tours), 138);
    assert!(jouer(0, tours).is_err());
    // Le coup part après le Téléfrag qu'il consomme, et le repose.
    let deux_fois = |budget| jouer(budget, &[&["permutation"], &["raulebaque", "espace_temps", "clepsydre", "clepsydre"]]);
    assert!(deux_fois(1).is_err() && deux_fois(2).is_ok());
    assert!(refuse(&[&["permutation"], &["raulebaque", "clepsydre", "clepsydre"]]));
    // Il ne dure que le tour.
    assert!(refuse(&[&["desynchronisation"], &["espace_temps"], &["synchro", "ralentissement", EXPLOSER]]));
}

#[test]
fn paradoxe_et_faille_veulent_une_invocation() {
    for sort in ["paradoxe", "faille"] {
        assert!(refuse(&[&[], &[sort]]), "{sort}");
        for invoquer in ["complice", "cadran_de_xelor"] {
            assert!(!refuse(&[&[invoquer], &[sort]]), "{sort} avec {invoquer}");
        }
    }
    // Le Paradoxe recommence au tour suivant, sans PA ; la Faille ne touche que le Xélor.
    assert!(!refuse(&[&["complice"], &["paradoxe", "clepsydre"], &["clepsydre"]]));
    assert!(refuse(&[&["permutation"], &["raulebaque", "clepsydre"], &["clepsydre"]]));
    assert_eq!(restes(6, &[&["complice"], &["paradoxe"], &[]]), [10, 12, 12]);
    assert_eq!(restes(6, &[&["complice"], &["faille"], &[]]), [10, 10, 12]);
    assert!(refuse(&[&["complice"], &["faille", "clepsydre"]]));
}

/// Leur propre Téléfrag la leur remet : il ne reste que leur limite par tour.
#[test]
fn un_telefrag_remet_la_relance_de_teleportation_et_d_astrolabe() {
    let tours: &[&[&str]] = &[&["permutation"], &["teleportation"], &["astrolabe", "teleportation"], &["astrolabe"]];
    assert_eq!(restes(6, tours), [10, 12, 12, 12]);
    assert_eq!(restes(6, &[&["permutation"], &["astrolabe"], &["astrolabe"]]), [10, 12, 12]);
    assert!(jouer(0, tours).is_err());
    assert!(refuse(&[&["permutation"], &["teleportation", "teleportation"]]));
}
