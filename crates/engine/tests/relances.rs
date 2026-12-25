//! Les relances que change autre chose que le lancer du sort : un masque quitté, l'Appel de
//! la Meute, un piège qui part.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Ennemi, Refus};
use dofus_engine::*;
use dofus_grid::Case;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

const PSYCHOPATHE: &str = "masque_du_psychopathe";
const PLEUTRE: &str = "masque_du_pleutre";
const INTREPIDE: &str = "masque_de_l_intrepide";

/// Chaque masque quitté, avec chacun de ceux qui le remplacent.
fn changements() -> Vec<(&'static str, &'static str)> {
    let masques =
        [INTREPIDE, "masque_de_l_infatigable", PLEUTRE, "masque_du_couard", PSYCHOPATHE, "masque_de_l_hysterique"];
    masques.iter().flat_map(|a| masques.iter().filter(move |b| *b != a).map(move |b| (*a, *b))).collect()
}

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
    rs
}

/// Sans critique, et des coups assez gros pour que l'arrondi ne se voie pas.
fn build(deck: &[&str]) -> Build {
    Build {
        name: "banc".into(),
        profile: DamageProfile {
            level: 200,
            elements: [ElementStats { characteristic: 9_900, flat_damage: 0 }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: -100,
        modifiers: vec![],
        deck: deck.iter().map(|s| s.to_string()).collect(),
    }
}

fn scenario(horizon: usize, reach: Reach, dominance: bool) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        horizon: horizon as u8,
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance,
        prune_spells: false,
        mode: Mode::Expected,
        reach,
    }
}

/// Ces tours joués, ou le refus du premier lancer qui ne part pas.
fn jouer(rs: &Ruleset, reach: Reach, tours: &[&[&str]]) -> Result<Solution, String> {
    let lancers: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let mut deck = tours.concat();
    deck.sort_unstable();
    deck.dedup();
    let moteur = Engine::new(rs, build(&deck), scenario(tours.len(), reach, true)).unwrap_or_else(|e| panic!("{e}"));
    moteur.replay(&lancers)
}

fn part(rs: &Ruleset, tours: &[&[&str]]) -> bool {
    jouer(rs, Reach::Ranged, tours).is_ok()
}

/// Le masque quitté revient au tour suivant, qu'il ait attendu plus longtemps ou qu'il ait
/// déjà été prêt.
#[test]
fn un_masque_quitte_revient_au_tour_suivant() {
    let zobal = regles("zobal", 14);
    assert!(!part(&zobal, &[&[PSYCHOPATHE], &[PSYCHOPATHE]]), "gardé, il attend deux tours");
    for (quitte, neuf) in changements() {
        assert!(part(&zobal, &[&[quitte, neuf], &[quitte]]), "{quitte} puis {neuf}");
    }
    assert!(!part(&zobal, &[&[PSYCHOPATHE, PLEUTRE], &[PLEUTRE]]), "celui qui le remplace attend");
    assert!(!part(&zobal, &[&[PSYCHOPATHE], &[], &[PLEUTRE, PSYCHOPATHE]]));
    assert!(part(&zobal, &[&[PSYCHOPATHE], &[], &[PLEUTRE], &[PSYCHOPATHE]]));
}

/// Un tour de moins à chaque changement ; le premier masque n'en est pas un.
#[test]
fn chaque_changement_de_masque_avance_carnavalo() {
    let zobal = regles("zobal", 14);
    for sort in ["carnavalo", "transfiguration"] {
        assert!(part(&zobal, &[&[sort], &[], &[], &[], &[], &[sort]]));
        assert!(!part(&zobal, &[&[sort, PSYCHOPATHE], &[], &[], &[], &[sort]]), "{sort} : aucun masque quitté");
        for (quitte, neuf) in changements() {
            assert!(part(&zobal, &[&[sort, quitte, neuf], &[], &[], &[], &[sort]]), "{sort}, {quitte} puis {neuf}");
        }
        assert!(!part(&zobal, &[&[sort, PSYCHOPATHE, PLEUTRE], &[], &[], &[sort]]), "{sort}");
        // Avant le lancer, rien n'attend encore.
        assert!(!part(&zobal, &[&[PSYCHOPATHE, PLEUTRE, sort], &[], &[], &[], &[sort]]), "{sort}");
        // Quatre changements : le troisième tour l'ouvre dès qu'il a changé de masque.
        let debut: [&[&str]; 2] = [&[sort, PSYCHOPATHE, PLEUTRE], &[PSYCHOPATHE]];
        assert!(part(&zobal, &[debut[0], debut[1], &[PLEUTRE, sort]]), "{sort}");
        assert!(!part(&zobal, &[debut[0], debut[1], &[sort, PLEUTRE]]), "{sort}");
    }
}

#[test]
fn l_appel_de_la_meute_avance_le_roquet() {
    let ouginak = regles("ouginak", 18);
    assert!(part(&ouginak, &[&["lance_roquet", "appel_de_la_meute"], &[], &[], &["lance_roquet"]]));
    assert!(!part(&ouginak, &[&["lance_roquet", "appel_de_la_meute"], &[], &["lance_roquet"]]));
    assert!(!part(&ouginak, &[&["appel_de_la_meute", "lance_roquet"], &[], &[], &["lance_roquet"]]));
}

/// 10 % de plus en mêlée sous le Psychopathe, à distance sous le Pleutre, ce tour et le
/// suivant ; un changement de masque remplace l'un par l'autre et repart pour deux tours.
#[test]
fn transfiguration_suit_le_masque() {
    let zobal = regles("zobal", 14);
    // Ce que chaque Brincadeira prend de plus que sans Transfiguration, en %.
    let gains = |reach: Reach, tours: &[&[&str]]| -> Vec<f64> {
        let coups = |tours: &[&[&str]]| -> Vec<f64> {
            let s = jouer(&zobal, reach, tours).unwrap_or_else(|e| panic!("{e}"));
            s.turns.iter().flat_map(|t| &t.casts).filter(|c| c.id == "brincadeira").map(|c| c.damage.as_f64()).collect()
        };
        let sans: Vec<Vec<&str>> =
            tours.iter().map(|t| t.iter().copied().filter(|s| *s != "transfiguration").collect()).collect();
        let sans: Vec<&[&str]> = sans.iter().map(Vec::as_slice).collect();
        coups(tours).iter().zip(coups(&sans)).map(|(a, b)| (a / b * 100.0).round() - 100.0).collect()
    };
    let coup = "brincadeira";
    let tours: &[&[&str]] = &[&[PLEUTRE, "transfiguration", coup], &[coup], &[coup]];
    assert_eq!(gains(Reach::Ranged, tours), [10.0, 10.0, 0.0]);
    assert_eq!(gains(Reach::Melee, tours), [0.0; 3]);
    // Le changement du deuxième tour, juste avant la fin, prend sa place et repart.
    let tours: &[&[&str]] = &[&[PSYCHOPATHE, "transfiguration"], &[PLEUTRE, coup], &[coup], &[coup]];
    assert_eq!(gains(Reach::Ranged, tours), [10.0, 10.0, 0.0]);
    // Trop tard, il ne fait plus rien ; sous l'Intrépide, l'effet s'en va.
    let tours: &[&[&str]] = &[&[PSYCHOPATHE, "transfiguration"], &[], &[PLEUTRE, coup]];
    assert_eq!(gains(Reach::Ranged, tours), [0.0]);
    let tours: &[&[&str]] = &[&[PLEUTRE, "transfiguration", coup, INTREPIDE, coup]];
    assert_eq!(gains(Reach::Ranged, tours), [10.0, 0.0]);
    // Sans masque, l'effet attend le premier.
    let tours: &[&[&str]] = &[&["transfiguration", PLEUTRE, coup]];
    assert_eq!(gains(Reach::Ranged, tours), [10.0]);
}

/// En combat, le refus dit combien de tours il reste ; un piège qui part en retire un.
#[test]
fn un_combat_dit_ce_qu_il_reste_a_attendre() {
    let combat = |rs: &'static Ruleset, deck: &[&str]| {
        let ennemi = Ennemi { case: Case::new(2, 0), resistance: Resistance::NONE, present: true };
        let mut c = Combat::new(rs, build(deck), scenario(8, Reach::Ranged, true), Case::new(0, 0), vec![ennemi]).unwrap();
        c.debut_de_tour().unwrap();
        c
    };
    let regles = |classe, breed| -> &'static Ruleset { Box::leak(Box::new(regles(classe, breed))) };
    let (ici, la) = (Case::new(0, 0), Case::new(2, 0));

    let mut c = combat(regles("zobal", 14), &["carnavalo", PSYCHOPATHE, PLEUTRE]);
    c.lancer("carnavalo", la, &[]).unwrap();
    assert_eq!(c.lancer("carnavalo", la, &[]).unwrap_err(), Refus::ParTour(1));
    c.lancer(PSYCHOPATHE, ici, &[]).unwrap();
    c.lancer(PLEUTRE, ici, &[]).unwrap();
    c.fin_de_tour().unwrap();
    c.debut_de_tour().unwrap();
    assert_eq!(c.lancer("carnavalo", la, &[]).unwrap_err(), Refus::Relance(3));
    c.lancer(PSYCHOPATHE, ici, &[]).unwrap();
    assert_eq!(c.lancer("carnavalo", la, &[]).unwrap_err(), Refus::Relance(2));

    let mut c = combat(regles("sram", 4), &["injection_toxique"]);
    c.lancer("injection_toxique", la, &[]).unwrap();
    c.compter_les_pieges(1).unwrap();
    c.fin_de_tour().unwrap();
    c.debut_de_tour().unwrap();
    assert_eq!(c.lancer("injection_toxique", la, &[]).unwrap_err(), Refus::Relance(3));
    c.compter_les_pieges(2).unwrap();
    assert_eq!(c.lancer("injection_toxique", la, &[]).unwrap_err(), Refus::Relance(1));
    c.compter_les_pieges(2).unwrap();
    c.lancer("injection_toxique", la, &[]).unwrap();
}

/// La recherche complète et celle qui écarte les états dominés trouvent le même total.
#[test]
fn les_relances_suivies_ne_trompent_pas_la_recherche() {
    let zobal = regles("zobal", 14);
    for deck in [
        &["carnavalo", "transfiguration", PSYCHOPATHE, PLEUTRE, "brincadeira"][..],
        &["carnavalo", "transfiguration", PSYCHOPATHE, INTREPIDE, "transe"],
    ] {
        let total = |dominance| {
            let sc = scenario(4, Reach::Ranged, dominance);
            let build = Build { base_ap: 6, ..build(deck) };
            Engine::new(&zobal, build, sc).unwrap_or_else(|e| panic!("{e}")).solve().total
        };
        assert_eq!(total(true), total(false), "{deck:?}");
    }
}
