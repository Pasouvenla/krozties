//! Les sorts du Huppermage qui changent l'état élémentaire de leur cible : Cycle
//! Élémentaire, Courant Quadramental et Supernova.

use dofus_damage::{DamageProfile, Element, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Ennemi};
use dofus_engine::*;
use dofus_grid::Case;
use dofus_ruleset::{snapshot::Snapshot, Effect, Ruleset};

const ETATS: [&str; 4] = ["etat_terre", "etat_eau", "etat_feu", "etat_air"];
const COMBINAISONS: [&str; 6] = [
    "comb_eruption",
    "comb_enlisement",
    "comb_carbonisation",
    "comb_ebullition",
    "comb_cristallisation",
    "comb_assechement",
];
const EGALES: [i32; 4] = [500; 4];

fn huppermage() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/huppermage.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-17.json")).unwrap());
    rs
}

/// `forces` : Terre, Feu, Eau, Air.
fn build(deck: &[&str], forces: [i32; 4]) -> Build {
    let mut profile = DamageProfile { level: 200, ..Default::default() };
    let elements = [Element::Earth, Element::Fire, Element::Water, Element::Air];
    for (element, characteristic) in elements.into_iter().zip(forces).chain([(Element::Neutral, forces[0])]) {
        profile.elements[element.index()] = ElementStats { characteristic, flat_damage: 0 };
    }
    Build {
        name: "banc".into(),
        profile,
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: -100,
        modifiers: vec![],
        deck: deck.iter().map(|s| s.to_string()).collect(),
    }
}

fn scenario(horizon: u8, dominance: bool) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        horizon,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance,
        prune_spells: dominance,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    }
}

/// Un tour ouvert, le lanceur au centre, un ou deux ennemis loin l'un de l'autre.
fn combat<'r>(rs: &'r Ruleset, deck: &[&str], forces: [i32; 4], ennemis: i16) -> Combat<'r> {
    let places = (0..ennemis).map(|i| Ennemi { case: ennemi(i), resistance: Resistance::NONE, present: true });
    let mut c = Combat::new(rs, build(deck, forces), scenario(3, false), Case::new(0, 0), places.collect())
        .unwrap_or_else(|e| panic!("{e}"));
    c.debut_de_tour().unwrap();
    c
}

fn ennemi(i: i16) -> Case {
    Case::new(2 - 2 * i, -4 * i)
}

/// Les états élémentaires que porte cet ennemi.
fn etats(c: &Combat, ennemi: usize) -> Vec<String> {
    c.de_l_ennemi(ennemi).into_iter().map(|p| p.id.to_string()).filter(|id| ETATS.contains(&id.as_str())).collect()
}

fn du_lanceur(c: &Combat, compteur: &str) -> u8 {
    c.du_lanceur().iter().filter(|p| p.id == compteur).map(|p| p.valeur).sum()
}

fn combinaisons(c: &Combat) -> Vec<&'static str> {
    COMBINAISONS.into_iter().filter(|x| du_lanceur(c, x) > 0).collect()
}

/// Terre, Eau, Feu, Air, et retour : dans un sens pour l'un, dans l'autre pour l'autre.
#[test]
fn l_etat_passe_au_suivant_sans_combinaison() {
    let rs = huppermage();
    for (sort, pas) in [("cycle_elementaire", 1), ("courant_quadramental", 3)] {
        for (i, depart) in ETATS.iter().enumerate() {
            let mut c = combat(&rs, &[sort], EGALES, 1);
            c.poser(0, depart, 1);
            for n in 1..=3 {
                c.lancer(sort, ennemi(0), &[]).unwrap();
                assert_eq!(etats(&c, 0), [ETATS[(i + n * pas) % 4]], "{sort} depuis {depart}, lancer {n}");
            }
            assert_eq!(combinaisons(&c), Vec::<&str>::new(), "{sort} depuis {depart}");
        }
    }
}

/// Le PA revient au premier changement de chaque cible, et à nouveau au tour suivant.
#[test]
fn le_pa_revient_une_fois_par_cible_et_par_tour() {
    let par_cible = huppermage();
    // La même règle sans `per_target` : une fois par tour, toutes cibles comprises.
    let mut en_tout = huppermage();
    for effet in en_tout.spells.iter_mut().flat_map(|s| &mut s.effects) {
        if let Effect::Gain { ap_bonus: Some(b), .. } = effet {
            b.per_target = false;
        }
    }
    for (rs, attendus) in [(&par_cible, [12, 11, 11, 10]), (&en_tout, [12, 11, 10, 9])] {
        for sort in ["cycle_elementaire", "courant_quadramental"] {
            let mut c = combat(rs, &[sort], EGALES, 2);
            (0..2).for_each(|e| c.poser(e, "etat_terre", 1));
            for tour in 1..=2 {
                let mut pa = Vec::new();
                for cible in [0, 0, 1, 1] {
                    c.lancer(sort, ennemi(cible), &[]).unwrap();
                    pa.push(c.pa());
                }
                assert_eq!(pa, attendus, "{sort}, tour {tour}");
                c.fin_de_tour().unwrap();
                c.debut_de_tour().unwrap();
            }
        }
    }
}

/// Sans état, la cible prend celui de la dernière rune posée, où qu'elle soit, et le
/// lancer se paie.
#[test]
fn sans_etat_la_cible_prend_celui_de_la_derniere_rune() {
    let rs = huppermage();
    let runes = [("meteore", "etat_terre"), ("lance_flamme", "etat_feu"), ("glacier", "etat_eau"), ("lame_astrale", "etat_air")];
    for (sort, etat) in runes {
        let deck = ["cycle_elementaire", sort];
        let mut c = combat(&rs, &deck, EGALES, 2);
        c.lancer("cycle_elementaire", ennemi(1), &[]).unwrap();
        assert_eq!((etats(&c, 1), c.pa()), (vec![], 11), "aucune rune");
        c.lancer(sort, ennemi(0), &[]).unwrap();
        let avant = c.pa();
        c.lancer("cycle_elementaire", ennemi(1), &[]).unwrap();
        assert_eq!((etats(&c, 1), c.pa()), (vec![etat.to_string()], avant - 1), "{sort}");
        // Le changement qui suit est le premier de cette cible.
        c.lancer("cycle_elementaire", ennemi(1), &[]).unwrap();
        assert_eq!(c.pa(), avant - 1, "{sort}");
    }
}

/// Le meilleur élément pose son état, le pire le combine avec le sien et laisse sa rune.
#[test]
fn la_supernova_combine_ses_deux_elements() {
    let rs = huppermage();
    // Forces, état de départ, combinaisons, états laissés, dernière rune.
    for (forces, depart, attendues, reste, rune) in [
        ([900, 500, 500, 100], None, vec!["comb_assechement"], vec![], 4),
        ([900, 500, 500, 100], Some("etat_terre"), vec!["comb_assechement"], vec![], 4),
        ([900, 500, 500, 100], Some("etat_feu"), vec!["comb_eruption"], vec!["etat_air"], 4),
        ([500, 100, 900, 500], None, vec!["comb_ebullition"], vec![], 2),
        ([100, 900, 500, 500], None, vec!["comb_eruption"], vec![], 1),
        ([500, 500, 100, 900], None, vec!["comb_cristallisation"], vec![], 3),
    ] {
        let mut c = combat(&rs, &["supernova", "cycle_elementaire", "torrent_arcanique"], forces, 1);
        depart.into_iter().for_each(|e| c.poser(0, e, 1));
        c.lancer("supernova", ennemi(0), &[]).unwrap();
        assert_eq!(combinaisons(&c), attendues, "{forces:?} sur {depart:?}");
        assert_eq!(etats(&c, 0), reste, "{forces:?} sur {depart:?}");
        assert_eq!(du_lanceur(&c, "derniere_rune"), rune, "{forces:?} sur {depart:?}");
        assert!(!c.de_l_ennemi(0).iter().any(|p| p.id == "supernova"), "son repère ne reste pas");
    }
}

/// Un seul élément dans le deck ne combine rien sans eux, et l'élagage n'y perd rien.
#[test]
fn la_rotation_s_en_sert_pour_combiner() {
    let rs = huppermage();
    let total = |deck: &[&str], dominance| {
        let moteur = Engine::new(&rs, build(deck, [900, 100, 100, 100]), scenario(3, dominance)).unwrap();
        moteur.solve().total.as_f64()
    };
    let nu = total(&["meteore"], true);
    for sort in ["cycle_elementaire", "courant_quadramental"] {
        let deck = ["meteore", sort];
        assert!(total(&deck, true) > nu * 1.05, "{sort}");
        assert_eq!(total(&deck, true), total(&deck, false), "{sort}");
    }
    let deck = ["meteore", "supernova"];
    assert_eq!(total(&deck, true), total(&deck, false));
}
