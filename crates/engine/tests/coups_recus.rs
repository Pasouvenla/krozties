//! Les états de la cible qu'un coup du lanceur use ou fait répondre (`when_hit`).

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::combat::{Butee, Combat, Coup, Ennemi};
use dofus_engine::*;
use dofus_grid::Case;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

/// Des coups de 100, une faille qui ajoute 20 % au premier, une marque qui répond de près et
/// une braise que chaque coup Feu attise.
const REGLES: &str = r#"
schema_version: 1
game_version: "essai"
class: essai
name: { fr: "Essai", en: "Test" }
resources:
  - { id: cran, scope: caster, max: 3, default: 0, monotone: increasing }
  - id: colere
    scope: caster
    max: 3
    default: 0
    monotone: increasing
    modifies_damage: [{ kind: characteristic, amount: 50, element: air }]
  - id: ardeur
    scope: caster
    max: 4
    default: 0
    monotone: increasing
    modifies_damage: [{ kind: characteristic, amount: 50, element: fire }]
  - id: faille
    scope: target
    une_cible: true
    max: 1
    default: 0
    monotone: increasing
    duration: { turns: 1, refresh: on_apply, on_expire: reset_to_default }
    modifies_damage: [{ kind: final_multiplier, percent: 120 }]
    when_hit: [{ spent: true }]
  - id: plaie
    scope: target
    une_cible: true
    max: 1
    default: 0
    monotone: increasing
    modifies_damage: [{ kind: final_multiplier, percent: 110 }]
  - id: elan
    scope: caster
    max: 1
    default: 0
    monotone: increasing
    modifies_damage: [{ kind: domain_percent, percent: 50 }]
  - id: marque
    scope: target
    une_cible: true
    max: 1
    default: 0
    monotone: none
    when_hit:
      - { melee: true, spent: true, effects: [{ effect: gain, resource: colere }] }
  - id: braise
    scope: target
    une_cible: true
    max: 1
    default: 0
    monotone: none
    when_hit:
      - { element: fire, effects: [{ effect: gain, resource: ardeur }] }
spells: []
"#;

const UN: &str = "element: earth, normal: [100, 100], critical: [100, 100]";
const FEU: &str = "element: fire, normal: [100, 100], critical: [100, 100]";
const AIR: &str = "element: air, normal: [100, 100], critical: [100, 100]";
/// Trois ennemis au plus, tous au même taux.
const ZONE: &str = "area: { shape: C, size: 2, size2: 0, max_targets: 13, falloff_percent: 0, falloff_steps: 0 }";

/// Un sort à 1 PA, ces lignes et ces effets.
fn sort(id: &str, champs: &str, lignes: &[String], effets: &str) -> dofus_ruleset::SpellDef {
    let lignes = lignes.iter().map(|l| format!("{{ {l} }}")).collect::<Vec<_>>().join(", ");
    let texte = format!(
        "{{ id: {id}, name: {{ fr: {id}, en: {id} }}, ap_cost: {{ base: 1 }}, casts_per_turn: 5, \
         crit: {{ base_rate: 0, can_crit: false }}, {champs} lines: [{lignes}], effects: [{effets}] }}"
    );
    let entier = REGLES.replace("spells: []", &format!("spells: [{texte}]"));
    Ruleset::from_yaml(&entier).unwrap_or_else(|e| panic!("{e}")).spells.remove(0)
}

/// Les règles d'essai, avec un sort par état et par compteur (`+faille`), et `frapper`.
fn essai(champs: &str, lignes: &[String]) -> Ruleset {
    let mut rs = Ruleset::from_yaml(REGLES).unwrap_or_else(|e| panic!("{e}"));
    for id in ["cran", "colere", "ardeur", "faille", "plaie", "elan", "marque", "braise"] {
        rs.spells.push(sort(&format!("+{id}"), "", &[], &format!("{{ effect: gain, resource: {id} }}")));
    }
    rs.spells.push(sort("frapper", champs, lignes, "{ effect: damage }"));
    assert_eq!(rs.problems(), Vec::<String>::new());
    rs
}

fn build(deck: &[String]) -> Build {
    let nu = DamageProfile {
        level: 200,
        elements: [ElementStats { characteristic: 0, flat_damage: 0 }; 5],
        ..Default::default()
    };
    Build {
        name: "banc".into(),
        profile: nu,
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: -100,
        modifiers: vec![],
        deck: deck.to_vec(),
    }
}

fn scenario(horizon: usize, reach: Reach, targets: u8) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        horizon: horizon as u8,
        targets,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach,
    }
}

fn moteur(rs: &Ruleset, tours: &[&[&str]], scenario: Scenario) -> Engine {
    let mut deck: Vec<String> = tours.concat().iter().map(|s| s.to_string()).collect();
    deck.sort_unstable();
    deck.dedup();
    Engine::new(rs, build(&deck), scenario).unwrap_or_else(|e| panic!("{e}"))
}

fn ecrits(tours: &[&[&str]]) -> Vec<Vec<String>> {
    tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect()
}

/// Les dégâts de chaque `frapper` de ces tours.
fn coups(rs: &Ruleset, reach: Reach, cibles: u8, tours: &[&[&str]]) -> Vec<f64> {
    let moteur = moteur(rs, tours, scenario(tours.len(), reach, cibles));
    let joues = moteur.replay(&ecrits(tours)).unwrap_or_else(|e| panic!("{e}"));
    let lancers = joues.turns.iter().flat_map(|t| &t.casts);
    lancers.filter(|c| c.id == "frapper").map(|c| c.damage.as_f64()).collect()
}

/// Ce que vaut un compteur après ces lancers, lu ou non par le deck.
fn compteur(rs: &Ruleset, reach: Reach, nom: &str, tour: &[&str]) -> u8 {
    let moteur = moteur(rs, &[tour], Scenario { dominance: false, ..scenario(1, reach, 1) });
    let restes = moteur.compteurs_a_la_reprise(&[], &ecrits(&[tour])[0]).unwrap_or_else(|e| panic!("{e}"));
    restes.iter().find(|(r, _)| r == nom).map_or(0, |(_, v)| *v)
}

fn lignes(lignes: &[&str]) -> Vec<String> {
    lignes.iter().map(|l| l.to_string()).collect()
}

#[test]
fn seul_le_premier_coup_prend_le_bonus_qu_il_use() {
    let rs = essai("", &lignes(&[UN, UN]));
    let vus = coups(&rs, Reach::Ranged, 1, &[&["frapper", "+faille", "frapper", "frapper"]]);
    assert_eq!(vus, [200.0, 220.0, 200.0]);
}

/// Ce que le coup n'use pas vaut pour chacun.
#[test]
fn les_autres_bonus_valent_pour_chaque_coup() {
    let rs = essai("", &lignes(&[UN, UN]));
    assert_eq!(coups(&rs, Reach::Ranged, 1, &[&["+plaie", "+faille", "frapper", "frapper"]]), [242.0, 220.0]);
    assert_eq!(coups(&rs, Reach::Ranged, 1, &[&["+elan", "+faille", "frapper", "frapper"]]), [330.0, 300.0]);
}

/// Déclaré par le joueur, l'état répond comme posé par un sort.
#[test]
fn un_etat_declare_repond_aussi() {
    let mut rs = essai("", &lignes(&[UN]));
    let faille = rs.resources.iter_mut().find(|r| r.id == "faille").unwrap();
    (faille.declared_by_player, faille.duration) = (true, None);
    let tour: &[&[&str]] = &[&["frapper", "frapper"]];
    let declare = Scenario { etats_declares: vec![("faille".into(), 1)], ..scenario(1, Reach::Ranged, 1) };
    let joues = moteur(&rs, tour, declare).replay(&ecrits(tour)).unwrap_or_else(|e| panic!("{e}"));
    let vus: Vec<f64> = joues.turns[0].casts.iter().map(|c| c.damage.as_f64()).collect();
    assert_eq!(vus, [120.0, 100.0]);
}

#[test]
fn le_bonus_attend_un_tour_puis_se_perd() {
    let rs = essai("", &lignes(&[UN]));
    assert_eq!(coups(&rs, Reach::Ranged, 1, &[&["+faille"], &["frapper", "frapper"]]), [120.0, 100.0]);
    assert_eq!(coups(&rs, Reach::Ranged, 1, &[&["+faille"], &[], &["frapper"]]), [100.0]);
}

#[test]
fn une_ligne_repetee_ne_le_prend_qu_une_fois() {
    let rs = essai("", &lignes(&[&format!("{UN}, repeats_per: cran")]));
    let trois = ["+cran", "+cran", "+cran", "+faille", "frapper"];
    assert_eq!(coups(&rs, Reach::Ranged, 1, &[&trois]), [320.0]);
}

/// Une ligne qui ne part pas n'use rien, celle d'après prend le bonus.
#[test]
fn une_ligne_qui_ne_frappe_pas_n_use_rien() {
    let eteintes = [
        format!("{UN}, active_at: {{ resource: cran, exactly: 1 }}"),
        format!("{UN}, repeats_per: cran"),
        format!("{UN}, invocation: 100"),
    ];
    let eteintes = eteintes.into_iter().chain([format!("{UN}, {ZONE}, targets_capped_by: [cran]")]);
    for (eteinte, en_plus) in eteintes.zip([0.0, 0.0, 100.0, 0.0]) {
        let rs = essai("", &[eteinte.clone(), UN.into()]);
        let vus = coups(&rs, Reach::Ranged, 1, &[&["+faille", "frapper", "frapper"]]);
        assert_eq!(vus, [120.0 + en_plus, 100.0 + en_plus], "{eteinte}");
        // Seule, elle laisse l'état en place.
        let rs = essai("", &[eteinte.clone()]);
        assert_eq!(compteur(&rs, Reach::Ranged, "faille", &["+faille", "frapper"]), 1, "{eteinte}");
    }
}

/// Le bonus tient à un ennemi : le coup de zone ne l'use que sur lui, et une ligne qui ne
/// frappe que les autres n'y touche pas.
#[test]
fn le_bonus_reste_sur_son_porteur() {
    let zone = format!("{UN}, {ZONE}");
    let rs = essai("", &[zone.clone(), zone.clone()]);
    assert_eq!(coups(&rs, Reach::Ranged, 3, &[&["+faille", "frapper", "frapper"]]), [620.0, 600.0]);

    // Deux fois 50 sur les deux autres, ou 50 sur celui du rebond.
    let faible = UN.replace("100", "50");
    let autour = format!("{faible}, {ZONE}, autour: cible");
    let rebond = format!("{faible}, rebound_within: 3");
    for (ligne, cibles, autres) in [(autour, 3, 100.0), (rebond, 2, 50.0)] {
        let rs = essai("", &[ligne.clone(), UN.into()]);
        let vus = coups(&rs, Reach::Ranged, cibles, &[&["+faille", "frapper", "frapper"]]);
        assert_eq!(vus, [autres + 120.0, autres + 100.0], "{ligne}");
        // Seule, elle laisse l'état en place.
        let mut rs = essai("", &[ligne.clone()]);
        rs.spells.push(sort("viser", "", &lignes(&[UN]), "{ effect: damage }"));
        let tour: &[&[&str]] = &[&["+faille", "frapper", "viser"]];
        let joues = moteur(&rs, tour, scenario(1, Reach::Ranged, cibles)).replay(&ecrits(tour)).unwrap();
        assert_eq!(joues.turns[0].casts[2].damage.as_f64(), 120.0, "{ligne}");
    }
}

#[test]
fn une_marque_ne_repond_qu_a_un_coup_de_pres() {
    let rs = essai("", &lignes(&[UN, UN]));
    let marques = ["+marque", "frapper", "frapper"];
    assert_eq!(compteur(&rs, Reach::Melee, "colere", &marques), 1);
    assert_eq!(compteur(&rs, Reach::Melee, "marque", &marques), 0);
    assert_eq!(compteur(&rs, Reach::Ranged, "colere", &marques), 0);
    assert_eq!(compteur(&rs, Reach::Ranged, "marque", &marques), 1);
    assert_eq!(compteur(&rs, Reach::Melee, "colere", &["frapper", "+marque"]), 0);
    // Un sort qui ne part pas au contact ne frappe jamais de près.
    let rs = essai("range: [2, 6],", &lignes(&[UN]));
    assert_eq!(compteur(&rs, Reach::Melee, "colere", &marques), 0);
}

/// Chaque ligne de l'élément fait répondre l'état, et ce qu'il donne ne sert qu'aux lancers
/// suivants.
#[test]
fn chaque_ligne_de_l_element_fait_repondre() {
    let rs = essai("", &lignes(&[FEU, UN, FEU]));
    let vus = coups(&rs, Reach::Ranged, 1, &[&["frapper", "+braise", "frapper", "frapper", "frapper", "frapper"]]);
    // Deux lignes Feu à 100, puis à 200 et à 300, quatre crans au plus ; la Terre n'y gagne rien.
    assert_eq!(vus, [300.0, 300.0, 500.0, 700.0, 700.0]);
    let rs = essai("", &[format!("{FEU}, active_at: {{ resource: cran, exactly: 1 }}"), FEU.into()]);
    assert_eq!(compteur(&rs, Reach::Ranged, "ardeur", &["+braise", "frapper"]), 1);
    assert_eq!(compteur(&rs, Reach::Ranged, "ardeur", &["+cran", "+braise", "frapper"]), 2);
}

/// Les lignes d'un sort partent ensemble : ce qu'un état a donné à la première n'éteint pas
/// la suivante.
#[test]
fn une_reponse_n_eteint_pas_les_lignes_suivantes() {
    let rs = essai("", &[FEU.into(), format!("{FEU}, active_at: {{ resource: ardeur, exactly: 0 }}")]);
    assert_eq!(compteur(&rs, Reach::Ranged, "ardeur", &["+braise", "frapper"]), 2);
}

/// Les conditions d'une réponse se lisent dans l'ordre, chacune après ce que la précédente a
/// fait.
#[test]
fn une_reponse_suit_ses_conditions() {
    let mut rs = essai("", &lignes(&[UN]));
    let effets = r#"[
        {"effect": "gain", "resource": "ardeur", "requires": {"kind": "exactly", "resource": "colere", "amount": 2}},
        {"effect": "consume", "resource": "colere", "amount": 1, "requires": {"kind": "caster_has", "resource": "ardeur"}},
        {"effect": "reset", "resource": "cran", "requires": {"kind": "caster_has", "resource": "ardeur"}},
        {"effect": "gain", "resource": "elan", "requires": {"kind": "exactly", "resource": "colere", "amount": 0}}
    ]"#;
    let marque = rs.resources.iter_mut().find(|r| r.id == "marque").unwrap();
    marque.when_hit[0].effects = serde_json::from_str(effets).unwrap();
    assert_eq!(rs.problems(), Vec::<String>::new());
    let apres = |avant: &[&str]| {
        let tour = [&["+cran"], avant, &["+marque", "frapper"]].concat();
        ["ardeur", "colere", "cran", "elan"].map(|r| compteur(&rs, Reach::Melee, r, &tour))
    };
    assert_eq!(apres(&["+colere", "+colere"]), [1, 1, 0, 0]);
    assert_eq!(apres(&["+colere"]), [0, 1, 1, 0]);
    assert_eq!(apres(&[]), [0, 0, 1, 1]);
}

#[test]
fn un_gain_d_une_fois_par_tour_ne_se_prend_qu_une_fois() {
    let mut rs = essai("", &lignes(&[FEU, FEU]));
    rs.resources.iter_mut().find(|r| r.id == "ardeur").unwrap().gain_once_per_turn = true;
    assert_eq!(compteur(&rs, Reach::Ranged, "ardeur", &["+braise", "frapper", "frapper"]), 1);
}

/// La recherche trouve ce que trouve celle qui n'écarte rien.
#[test]
fn la_recherche_n_y_perd_rien() {
    let mut rs = essai("", &lignes(&[UN, FEU]));
    // Plus fort au même prix, jamais de près : seul le coup de mêlée fait répondre la marque.
    rs.spells.push(sort("tirer", "range: [2, 6],", &[AIR.replace("100, 100", "230, 230")], "{ effect: damage }"));
    let mut sous_condition = rs.clone();
    let marque = sous_condition.resources.iter_mut().find(|r| r.id == "marque").unwrap();
    let voulu = r#"[{"effect": "gain", "resource": "colere", "amount": 2, "requires": {"kind": "caster_has", "resource": "cran"}}]"#;
    marque.when_hit[0].effects = serde_json::from_str(voulu).unwrap();
    let deck = ["+faille", "+marque", "+braise", "+cran", "frapper", "tirer"];
    // Un autre sort fait mieux que le coup qui répond, au même prix.
    let mut depasse = essai("", &lignes(&[UN]));
    let viser = [UN.replace("100, 100", "130, 130")];
    depasse.spells.push(sort("viser", "range: [2, 6],", &viser, "{ effect: damage }"));
    let rager = "requires: { kind: caster_has, resource: cran },";
    let effets = "{ effect: damage }, { effect: reset, resource: cran }";
    depasse.spells.push(sort("rager", rager, &[UN.replace("100, 100", "900, 900")], effets));
    let marque = depasse.resources.iter_mut().find(|r| r.id == "marque").unwrap();
    marque.when_hit[0].effects = serde_json::from_str(r#"[{"effect": "gain", "resource": "cran"}]"#).unwrap();
    let court = ["+marque", "frapper", "viser", "rager"];
    let (mut repondent, mut ecartes) = (0, 0);
    for (mut rs, deck) in [(rs, &deck[..]), (sous_condition, &deck), (depasse, &court)] {
        let deck: Vec<String> = deck.iter().map(|s| s.to_string()).collect();
        rs.pour_le_deck(&deck);
        assert_eq!(rs.problems(), Vec::<String>::new());
        let mut solution = |reach, pa, complete: bool| {
            let build = Build { base_ap: pa, ..build(&deck) };
            let scenario = Scenario { dominance: !complete, prune_spells: !complete, ..scenario(2, reach, 1) };
            let moteur = Engine::new(&rs, build, scenario).unwrap_or_else(|e| panic!("{e}"));
            ecartes += moteur.pruned().len();
            moteur.solve()
        };
        for reach in [Reach::Melee, Reach::Ranged] {
            for pa in 2..=5 {
                let reduite = solution(reach, pa, false);
                assert_eq!(reduite.total, solution(reach, pa, true).total, "{reach:?}, {pa} PA");
                repondent += usize::from(reduite.turns.iter().flat_map(|t| &t.casts).any(|c| c.id == "+marque"));
            }
        }
    }
    assert!(repondent > 4 && ecartes > 0, "{repondent} marques posées, {ecartes} sorts écartés");
}

// ------------------------------------------------------------------ les trois sorts

fn classe(nom: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{nom}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
    rs
}

/// La première attaque de la Flèche du Jugement est celle des PM restants, 36 à 40.
#[test]
fn le_tir_percant_ne_vaut_que_pour_la_premiere_attaque() {
    let cra = classe("cra", 9);
    let fleche = "fleche_du_jugement";
    for (tours, premiere) in [
        (&[&[fleche][..]][..], 38.0),
        // 41, 42, 43, 44 ou 46 : chaque jet perd ses décimales.
        (&[&["tir_percant", fleche]], 43.2),
        (&[&["tir_percant"], &[fleche]], 43.2),
        (&[&["tir_percant"], &[], &[fleche]], 38.0),
    ] {
        let moteur = moteur(&cra, tours, scenario(tours.len(), Reach::Ranged, 1));
        let joues = moteur.replay(&ecrits(tours)).unwrap_or_else(|e| panic!("{e}"));
        let vus: Vec<f64> = joues.turns.iter().flat_map(|t| &t.casts).map(|c| c.damage.as_f64()).collect();
        assert_eq!(vus.last(), Some(&(premiere + 21.0)), "{tours:?}");
    }
}

#[test]
fn l_aboiement_donne_un_cran_de_rage_au_premier_coup_de_melee() {
    let ouginak = classe("ouginak", 18);
    let apres = |reach, tour: &[&str]| {
        let c = |nom| compteur(&ouginak, reach, nom, tour);
        (c("rage"), c("forme_bestiale"), c("aboiement"))
    };
    assert_eq!(apres(Reach::Melee, &["carcasse"]), (0, 0, 0));
    assert_eq!(apres(Reach::Melee, &["aboiement"]), (0, 0, 1));
    assert_eq!(apres(Reach::Melee, &["aboiement", "carcasse", "carcasse"]), (1, 0, 0));
    assert_eq!(apres(Reach::Ranged, &["aboiement", "carcasse"]), (0, 0, 1));
    // Deux crans : la Forme Bestiale, que rien ne fait plus monter.
    assert_eq!(apres(Reach::Melee, &["molosse", "molosse"]), (2, 0, 0));
    assert_eq!(apres(Reach::Melee, &["molosse", "molosse", "aboiement", "carcasse"]), (0, 1, 0));
    assert_eq!(apres(Reach::Melee, &["molosse", "molosse", "rogne", "aboiement", "carcasse"]), (0, 1, 0));
}

#[test]
fn la_sublimation_donne_la_caracteristique_et_l_etat_de_chaque_coup() {
    let huppermage = classe("huppermage", 17);
    let c = |nom, tour: &[&str]| compteur(&huppermage, Reach::Ranged, nom, tour);
    let tour = &["sublimation", "meteore", "glacier"];
    assert_eq!(c("sublimation_terre", tour), 1);
    assert_eq!(c("sublimation_eau", tour), 1);
    assert_eq!(c("sublimation_feu", tour), 0);
    // Le Glacier trouve l'état Terre : la combinaison part avant qu'il pose le sien.
    assert_eq!((c("comb_enlisement", tour), c("combinaisons_generees", tour)), (1, 1));
    assert_eq!((c("etat_terre", tour), c("etat_eau", tour)), (0, 1));
    // Sans elle, la combinaison emporte aussi l'état du Glacier.
    let sans = &["meteore", "glacier"];
    assert_eq!((c("combinaisons_generees", sans), c("etat_eau", sans)), (1, 0));
    assert_eq!(c("sublimation_eau", sans), 0);

    // La caractéristique vient après le coup, tient encore au tour suivant, et pas à celui
    // d'après.
    let tours: &[&[&str]] = &[&["meteore", "sublimation", "meteore"], &["meteore"], &["meteore"]];
    let joues = moteur(&huppermage, tours, scenario(3, Reach::Ranged, 1)).replay(&ecrits(tours)).unwrap();
    let vus = joues.turns.iter().flat_map(|t| &t.casts).filter(|c| c.id == "meteore").map(|c| c.damage.as_f64());
    let vus: Vec<f64> = vus.collect();
    assert_eq!([vus[1], vus[3]], [vus[0]; 2], "{vus:?}");
    assert!((vus[2] / vus[0] - 1.5).abs() < 0.02, "{vus:?}");
}

// ---------------------------------------------------------------------- en combat

/// Un tour ouvert, le lanceur au centre, un ennemi par case.
fn combat<'r>(rs: &'r Ruleset, deck: &[&str], ennemis: &[(i16, i16)]) -> Combat<'r> {
    let ennemi = |&(x, y): &(i16, i16)| Ennemi { case: Case::new(x, y), resistance: Resistance::NONE, present: true };
    let deck: Vec<String> = deck.iter().map(|s| s.to_string()).collect();
    let regle = scenario(3, Reach::Ranged, 1);
    let mut c = Combat::new(rs, build(&deck), regle, Case::new(0, 0), ennemis.iter().map(ennemi).collect())
        .unwrap_or_else(|e| panic!("{e}"));
    c.debut_de_tour().unwrap();
    c
}

/// Ce que chaque ennemi prend de ces coups.
fn par_ennemi(coups: &[Coup], ennemis: usize) -> Vec<(i64, f64)> {
    let siens = |e| coups.iter().filter(move |c| c.ennemi == e);
    (0..ennemis).map(|e| (siens(e).map(|c| c.normal.0).sum(), siens(e).map(|c| c.degats.as_f64()).sum())).collect()
}

fn du_lanceur(c: &Combat, compteur: &str) -> u8 {
    c.du_lanceur().iter().filter(|p| p.id == compteur).map(|p| p.valeur).sum()
}

#[test]
fn en_combat_le_bonus_suit_son_porteur() {
    let zone = format!("{UN}, {ZONE}");
    let rs = essai("", &[zone, UN.into()]);
    let (a, b) = (Case::new(3, 0), Case::new(4, 0));
    for vise in [a, b] {
        let mut c = combat(&rs, &["+faille", "frapper"], &[(3, 0), (4, 0)]);
        c.lancer("+faille", a, &[]).unwrap();
        let mut frapper = || {
            let vus = par_ennemi(&c.lancer("frapper", vise, &[]).unwrap().coups, 2);
            vus.iter().for_each(|(normal, attendu)| assert_eq!(*normal as f64, *attendu));
            (vus[0].0, vus[1].0)
        };
        let de_plus = if vise == a { (100, 0) } else { (0, 100) };
        assert_eq!(frapper(), (120 + de_plus.0, 100 + de_plus.1));
        assert_eq!(frapper(), (100 + de_plus.0, 100 + de_plus.1));
    }
}

/// Deux taux, deux groupes de lignes : le bonus ne sert qu'une fois.
#[test]
fn en_combat_le_bonus_ne_sert_qu_une_fois() {
    let attenuee = format!("{UN}, {}", ZONE.replace("falloff_percent: 0, falloff_steps: 0", "falloff_percent: 10, falloff_steps: 4"));
    for lignes in [[attenuee.clone(), UN.into()], [format!("{UN}, {ZONE}"), attenuee.clone()]] {
        let rs = essai("", &lignes);
        // La faille est à une case du centre : 90 % de la ligne atténuée.
        let mut c = combat(&rs, &["+faille", "frapper"], &[(3, 0), (4, 0)]);
        c.lancer("+faille", Case::new(4, 0), &[]).unwrap();
        let vus = par_ennemi(&c.lancer("frapper", Case::new(3, 0), &[]).unwrap().coups, 2);
        let attendu = if lignes[1] == UN { 108 } else { 120 + 90 };
        assert_eq!(vus[1], (attendu, attendu as f64), "{lignes:?}");
    }
    let rs = essai("", &lignes(&[&format!("{UN}, repeats_per: cran")]));
    let mut c = combat(&rs, &["+faille", "+cran", "frapper"], &[(3, 0)]);
    c.donner("cran", 3);
    c.lancer("+faille", Case::new(3, 0), &[]).unwrap();
    assert_eq!(par_ennemi(&c.lancer("frapper", Case::new(3, 0), &[]).unwrap().coups, 1), [(320, 320.0)]);

    // Un coup en % de vie use l'état sans rien y gagner.
    let vie = "element: earth, percent_of_life: { percent: 10, of: base }";
    let rs = essai("", &lignes(&[vie, UN]));
    let mut c = combat(&rs, &["+faille", "frapper"], &[(3, 0)]);
    c.lancer("+faille", Case::new(3, 0), &[]).unwrap();
    let mut frapper = || par_ennemi(&c.lancer("frapper", Case::new(3, 0), &[]).unwrap().coups, 1);
    let premier = frapper();
    assert_eq!(premier[0].0 as f64, premier[0].1);
    assert_eq!(premier, frapper());
}

/// Le lanceur gagne ce que donne chaque ennemi marqué qu'il touche de près, visé ou non.
#[test]
fn en_combat_chaque_ennemi_marque_repond() {
    let rs = essai("", &[format!("{UN}, {ZONE}")]);
    let deck = ["+marque", "frapper"];
    let colere = |ennemis: &[(i16, i16)], marques: &[usize], vise: usize| {
        let mut c = combat(&rs, &deck, ennemis);
        for &e in marques {
            c.lancer("+marque", Case::new(ennemis[e].0, ennemis[e].1), &[]).unwrap();
        }
        for _ in 0..2 {
            c.lancer("frapper", Case::new(ennemis[vise].0, ennemis[vise].1), &[]).unwrap();
        }
        du_lanceur(&c, "colere")
    };
    // Au contact, à deux cases, puis au contact de l'autre côté.
    let trois = [(1, 0), (2, 0), (0, 1)];
    assert_eq!(colere(&trois, &[], 0), 0);
    assert_eq!(colere(&trois, &[0], 0), 1);
    assert_eq!(colere(&trois, &[0], 1), 1);
    assert_eq!(colere(&trois, &[1], 0), 0);
    assert_eq!(colere(&trois, &[1], 1), 0);
    assert_eq!(colere(&trois, &[0, 2], 0), 2);
    assert_eq!(colere(&trois, &[0, 1, 2], 0), 2);
    // Le troisième est hors de la zone.
    assert_eq!(colere(&trois, &[0, 1, 2], 1), 1);
}

/// Ni un piège, ni une poussée, ni un effet d'objet ne profitent de l'état, et ils ne
/// l'usent pas.
#[test]
fn seuls_les_sorts_font_repondre() {
    let rs = essai("", &lignes(&[UN]));
    let ligne = sort("objet", "", &lignes(&[UN]), "").lines;
    let ici = Case::new(1, 0);
    let mut c = combat(&rs, &["+faille", "+marque", "frapper"], &[(1, 0)]);
    c.lancer("+faille", ici, &[]).unwrap();
    c.lancer("+marque", ici, &[]).unwrap();
    let piege = c.pieger("piège", Some(dofus_damage::Element::Earth), (100, 100), 0).unwrap();
    let objet = c.frapper_hors_sort("objet", &ligne, None, &[(0, 100)]).unwrap();
    assert_eq!((par_ennemi(&piege, 1), par_ennemi(&objet, 1)), (vec![(100, 100.0)], vec![(100, 100.0)]));
    c.pousser("bouclier", &[Butee { ennemi: 0, cases: 2, rang: 0 }]).unwrap();
    assert_eq!(du_lanceur(&c, "colere"), 0);
    let coups = c.lancer("frapper", ici, &[]).unwrap().coups;
    assert_eq!((par_ennemi(&coups, 1), du_lanceur(&c, "colere")), (vec![(120, 120.0)], 1));
}

/// À 5 PA, la marque en laisse 2 et le premier coup en rend autant : le gros coup, renforcé,
/// part encore.
#[test]
fn la_recherche_compte_les_pa_que_rendra_un_coup() {
    let mut rs = essai("", &lignes(&[UN]));
    let rendre = r#"{ "effects": [{ "effect": "gain", "resource": "colere",
        "ap_bonus": { "amount": 2, "once_per_spell_per_turn": true } }] }"#;
    rs.resources.iter_mut().find(|r| r.id == "marque").unwrap().when_hit = vec![serde_json::from_str(rendre).unwrap()];
    let gros = "element: air, normal: [500, 500], critical: [500, 500]";
    rs.spells.push(sort("gros", "", &lignes(&[gros]), "{ effect: damage }"));
    for s in rs.spells.iter_mut().filter(|s| ["gros", "+marque"].contains(&s.id.as_str())) {
        s.ap_cost.base = 3;
    }
    assert_eq!(rs.problems(), Vec::<String>::new());
    let deck = ["+marque", "frapper", "gros"].map(String::from);
    let build = Build { base_ap: 5, ..build(&deck) };
    let moteur = Engine::new(&rs, build, scenario(1, Reach::Melee, 1)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(moteur.solve().total.round(), 850);
}
