//! Les vulnérabilités (« Dommages subis x N % ») que les sorts posent sur leur
//! cible : elles amplifient ce qui les suit, le temps que dit le jeu.
//!
//! Le Coupe-gorge dure un tour (`turns: 0`), le Fer Rouge deux (`turns: 1`), la
//! Décimation trois (`turns: 2`) ; le Gibier reste sur sa Proie.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn classe(nom: &str, breed: u32) -> Ruleset {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/{nom}.yaml"))
        .unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(
        &Snapshot::load(format!("{root}/data/snapshots/breed-{breed}.json")).unwrap(),
    );
    rs
}

fn moteur(rs: &Ruleset, deck: &[&str], horizon: u8) -> Engine {
    moteur_avec(rs, deck, horizon, 1, vec![])
}

fn moteur_avec(rs: &Ruleset, deck: &[&str], horizon: u8, targets: u8, etats: Vec<(String, u8)>) -> Engine {
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile {
            power: 100,
            flat_crit_damage: 0,
            elements: [ElementStats {
                characteristic: 500,
                flat_damage: 0,
            }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: deck.iter().map(|s| s.to_string()).collect(),
    };
    let sc = Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: etats,
        horizon,
        targets,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(rs, build, sc).unwrap_or_else(|e| panic!("{e}"))
}

/// Elle amplifie ce qui la suit DANS LE MEME TOUR.
#[test]
fn la_vulnerabilite_amplifie_les_lancers_suivants() {
    let rs = classe("sram", 4);
    // Coupe-gorge pose x110 %. Sournoiserie, mono-ligne, sert de temoin.
    let s = moteur(&rs, &["coupe_gorge", "sournoiserie"], 1).solve();
    let lancers = &s.turns[0].casts;
    let apres: Vec<i64> = lancers
        .iter()
        .skip_while(|c| c.id != "coupe_gorge")
        .skip(1)
        .filter(|c| c.id == "sournoiserie")
        .map(|c| c.damage.0)
        .collect();
    let nu = moteur(&rs, &["sournoiserie"], 1).solve().turns[0].casts[0]
        .damage
        .0;
    assert!(
        !apres.is_empty(),
        "il faut au moins un lancer apres le Coupe-gorge : {lancers:?}"
    );
    for d in &apres {
        assert!(
            *d > nu,
            "un lancer sous vulnerabilite doit depasser le meme lancer sans : {d} contre {nu}"
        );
    }
}

/// Et elle ne survit PAS au tour.
///
/// C'est la moitie du sujet : une vulnerabilite qu'on croit permanente gonfle
/// toute la rotation. Le test compare le premier lancer de chaque tour, celui
/// qui tombe avant que le Coupe-gorge n'ait rien pu poser.
#[test]
fn elle_ne_survit_pas_au_tour() {
    let rs = classe("sram", 4);
    let s = moteur(&rs, &["coupe_gorge", "sournoiserie"], 3).solve();
    let premiers: Vec<i64> = s
        .turns
        .iter()
        .filter_map(|t| t.casts.first())
        .map(|c| c.damage.0)
        .collect();
    assert!(premiers.len() >= 3, "trois tours attendus : {premiers:?}");
    assert!(
        premiers.windows(2).all(|w| w[0] == w[1]),
        "le premier lancer de chaque tour doit valoir autant : si le second monte, \
         c'est que la vulnerabilite a survecu a la nuit ({premiers:?})"
    );
}

/// Posée au tour 1, chaque vulnérabilité multiplie le même coup jusqu'au tour où
/// elle s'éteint, et plus après.
#[test]
fn chacune_tient_le_temps_que_dit_le_jeu() {
    // Classe, sort qui pose, sort témoin, facteur, dernier tour où elle tient.
    let cas = [
        (("sram", 4), "coupe_gorge", "sournoiserie", 1.10, 1),
        (("sram", 4), "marque_mortuaire", "sournoiserie", 1.02, 2),
        (("iop", 8), "massacre", "pression", 1.15, 2),
        (("sacrieur", 11), "decimation", "assaut", 1.03, 3),
        (("pandawa", 12), "brassage", "eviction", 1.10, 2),
        (("forgelance", 20), "fer_rouge", "fente", 1.07, 2),
        (("ouginak", 18), "gibier", "molosse", 1.07, 5),
    ];
    for ((nom, breed), pose, temoin, facteur, dernier) in cas {
        let rs = classe(nom, breed);
        let moteur = moteur(&rs, &[pose, temoin], 5);
        let coup = |premier: &[&str], tour: usize| {
            let mut tours = vec![vec![temoin.to_string()]; 5];
            tours[0] = premier.iter().map(|s| s.to_string()).collect();
            let s = moteur.replay(&tours).unwrap_or_else(|e| panic!("{pose} : {e}"));
            s.turns[tour].casts.last().unwrap().damage.as_f64()
        };
        for tour in 0..5 {
            let (avec, sans) = (coup(&[pose, temoin], tour), coup(&[temoin], tour));
            let attendu = sans * if tour < dernier { facteur } else { 1.0 };
            // Chaque borne s'arrondit à l'entier inférieur.
            assert!((avec - attendu).abs() < 1.0, "{pose}, tour {} : {avec}, attendu {attendu}", tour + 1);
        }
    }
}

/// La Marque Mortuaire monte d'un palier par piège parti, et celle du tour précédent
/// agit encore : rien ne la plafonne dans la donnée.
#[test]
fn deux_marques_mortuaires_de_suite_agissent_ensemble() {
    let rs = classe("sram", 4);
    let (marque, coup) = ("marque_mortuaire", "sournoiserie");
    let joue = |pieges: u8, tours: &[&[&str]], cibles: u8| -> Vec<f64> {
        let etats = vec![("pieges_marque_mortuaire".to_string(), pieges)];
        let tours: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
        let m = moteur_avec(&rs, &[marque, coup], tours.len() as u8, cibles, etats);
        let s = m.replay(&tours).unwrap_or_else(|e| panic!("{pieges} pièges : {e}"));
        s.turns.iter().map(|t| t.casts.last().unwrap().damage.as_f64()).collect()
    };
    for (pieges, facteur) in [(0u8, 1.02), (1, 1.04), (2, 1.06), (3, 1.08), (4, 1.10)] {
        let nu = joue(pieges, &[&[coup]], 1)[0];
        let vus = joue(pieges, &[&[marque, coup], &[marque, coup], &[coup], &[coup]], 1);
        for (vu, attendu) in vus.iter().zip([facteur, facteur * facteur, facteur, 1.0]) {
            assert!((vu - nu * attendu).abs() < 1.5, "{pieges} pièges : {vu}, attendu {}", nu * attendu);
        }
        // Le second lancer du tour part sur une autre cible : la première garde sa marque.
        assert_eq!(joue(pieges, &[&[marque, marque, coup]], 2), joue(pieges, &[&[marque, coup]], 2));
    }
}

/// Le Brassage n'augmente les dommages subis que lancé Sobre.
#[test]
fn le_brassage_saoul_n_augmente_rien() {
    let rs = classe("pandawa", 12);
    let moteur = moteur(&rs, &["picole", "brassage", "eviction"], 1);
    let coup = |sorts: &[&str]| {
        let tour = sorts.iter().map(|s| s.to_string()).collect();
        moteur.replay(&[tour]).unwrap_or_else(|e| panic!("{e}")).turns[0].casts.last().unwrap().damage.0
    };
    assert_eq!(coup(&["picole", "brassage", "eviction"]), coup(&["picole", "eviction"]));
    assert!(coup(&["brassage", "eviction"]) > coup(&["eviction"]));
}
