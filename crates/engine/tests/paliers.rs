//! Les compteurs à paliers : des bonus qui dépendent de la valeur d'un
//! compteur, et non de son nombre de charges (`ResourceDef::paliers`), des PA
//! par valeur, et un compteur qui reboucle. Ainsi s'écrivent les effets d'objet
//! qui changent d'un tour à l'autre : la Surpryz aux trois premiers tours, la
//! Dofusteuse sur quatre, le Diadème de Ganymède un tour sur deux. Un banc
//! synthétique, un sort de 10 Eau fixe sans critique.

use dofus_damage::{DamageProfile, Element, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Ennemi};
use dofus_engine::*;
use dofus_ruleset::Ruleset;

fn banc(compteur: &str, pa: u8) -> Engine {
    banc_qui_pousse(compteur, pa, 0)
}

/// Le même, dont la Frappe pousse de tant de cases contre un obstacle.
fn banc_qui_pousse(compteur: &str, pa: u8, cases: u8) -> Engine {
    let (regles, build, scenario) = donnees(compteur, pa, cases);
    Engine::new(&regles, build, scenario).unwrap_or_else(|e| panic!("{e}"))
}

fn donnees(compteur: &str, pa: u8, cases: u8) -> (Ruleset, Build, Scenario) {
    let yaml = format!(
        r#"
schema_version: 1
game_version: "3.6.12"
class: test
name: {{ fr: "Test", en: "Test" }}
resources:
{compteur}
spells:
  - id: frappe
    name: {{ fr: "Frappe", en: "Frappe" }}
    ap_cost: {{ base: 3 }}
    casts_per_turn: 2
    crit: {{ base_rate: 0, can_crit: false }}
    pushes: [{{ cells: {cases} }}]
    lines:
      - element: water
        normal: [10, 10]
        critical: [10, 10]
    effects:
      - effect: damage
"#
    );
    let regles = Ruleset::from_yaml(&yaml).unwrap_or_else(|e| panic!("{e}"));
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile {
            elements: [ElementStats { characteristic: 0, flat_damage: 0 }; 5],
            ..Default::default()
        },
        base_ap: pa,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: vec!["frappe".into()],
    };
    let sc = Scenario {
        poussees_bloquees: cases > 0,
        targets: 1,
        horizon: 5,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    (regles, build, sc)
}

fn par_tour(moteur: &Engine) -> Vec<f64> {
    moteur.solve().turns.iter().map(|t| (t.opening_damage + t.damage).as_f64()).collect()
}

/// Un compteur qui monte d'un cran par tour et porte un palier par valeur :
/// +50 % de dommages finaux au tour 1, +20 % au tour 2, rien ensuite.
#[test]
fn un_palier_par_tour() {
    let compteur = r#"
  - id: phase
    scope: caster
    max: 4
    default: 0
    monotone: increasing
    gain_per_turn: 1
    paliers:
      - [{ kind: final_multiplier, percent: 150, finaux: true }]
      - [{ kind: final_multiplier, percent: 120, finaux: true }]
"#;
    assert_eq!(par_tour(&banc(compteur, 3)), [15.0, 12.0, 10.0, 10.0, 10.0]);
}

/// Un compteur qui reboucle sur deux : +10 % les tours impairs, +30 % les
/// pairs, sans fin.
#[test]
fn un_compteur_qui_reboucle() {
    let compteur = r#"
  - id: parite
    scope: caster
    max: 2
    default: 0
    gain_per_turn: 1
    cyclique: true
    paliers:
      - [{ kind: final_multiplier, percent: 110, finaux: true }]
      - [{ kind: final_multiplier, percent: 130, finaux: true }]
"#;
    assert_eq!(par_tour(&banc(compteur, 3)), [11.0, 13.0, 11.0, 13.0, 11.0]);
}

/// Un compteur qui en copie un autre en fin de tour : ce que celui-ci valait alors compte au
/// tour suivant, dans la limite de la copie, et lui garde sa valeur.
#[test]
fn une_copie_sert_au_tour_suivant() {
    let compteurs = |max: u8| {
        format!(
            r#"
  - id: parite
    scope: caster
    max: 3
    default: 0
    gain_per_turn: 1
    cyclique: true
  - id: copie
    scope: caster
    max: {max}
    default: 0
    copies_at_turn_end: parite
    paliers:
      - []
      - [{{ kind: flat_damage, amount: 5 }}]
      - [{{ kind: flat_damage, amount: 20 }}]
"#
        )
    };
    assert_eq!(par_tour(&banc(&compteurs(3), 3)), [10.0, 10.0, 15.0, 30.0, 10.0]);
    assert_eq!(par_tour(&banc(&compteurs(2), 3)), [10.0, 10.0, 15.0, 15.0, 10.0]);
}

/// Une copie qui a une durée tient jusqu'à son terme quand l'autre retombe, ici dès le deuxième
/// tour.
#[test]
fn une_copie_tient_jusqu_a_son_terme() {
    let compteurs = |duree: &str| {
        format!(
            r#"
  - id: horloge
    scope: caster
    max: 9
    default: 0
    gain_per_turn: 1
  - id: source
    scope: caster
    max: 2
    default: 2
    lose_at_turn_start_while: horloge
  - id: copie
    scope: caster
    max: 1
    default: 0
    copies_at_turn_end: source
    {duree}
    modifies_damage: [{{ kind: flat_damage, amount: 5 }}]
"#
        )
    };
    let pour = |turns: u8| format!("duration: {{ turns: {turns}, refresh: on_apply, on_expire: reset_to_default }}");
    for (duree, attendu) in [
        (String::new(), [10.0, 15.0, 10.0, 10.0, 10.0]),
        (pour(0), [10.0, 15.0, 10.0, 10.0, 10.0]),
        (pour(1), [10.0, 15.0, 15.0, 10.0, 10.0]),
        (pour(2), [10.0, 15.0, 15.0, 15.0, 10.0]),
    ] {
        assert_eq!(par_tour(&banc(&compteurs(&duree), 3)), attendu, "{duree}");
    }
}

/// Un tirage dont l'issue n'est pas connue : chacune compte pour ses chances, et ce qui
/// n'en change rien aussi.
#[test]
fn un_tirage_compte_pour_sa_moyenne() {
    let tirage = r#"
  - id: tirage
    scope: caster
    max: 1
    default: 0
    monotone: increasing
    gain_per_turn: 1
    une_issue_sur: 4
    paliers:
      - [{ kind: characteristic, amount: 100 }, { kind: final_multiplier, percent: 200, finaux: true }]
      - [{ kind: flat_damage, amount: 5 }]
      - [{ kind: push_damage, amount: 100 }]
"#;
    // 40, 15, et deux fois 10.
    assert_eq!(par_tour(&banc(tirage, 3)), [18.75; 5]);
    // Quatre cases contre un obstacle : 32 de plus, et 132 sous les Dommages Poussée.
    assert_eq!(par_tour(&banc_qui_pousse(tirage, 3, 4)), [18.75 + 57.0; 5]);
}

/// Un tirage qui donne toujours quelque chose : en combat, le coup ne descend pas à ce
/// qu'il ferait sans lui.
#[test]
fn un_tirage_sans_issue_vide_ne_compte_que_les_siennes() {
    let tirage = r#"
  - id: tirage
    scope: caster
    max: 1
    default: 0
    monotone: increasing
    gain_per_turn: 1
    une_issue_sur: 2
    paliers:
      - [{ kind: flat_damage, amount: 5 }]
      - [{ kind: flat_damage, amount: 20 }]
"#;
    assert_eq!(par_tour(&banc(tirage, 3)), [22.5; 5]);
    let (regles, build, scenario) = donnees(tirage, 3, 0);
    let la = Case::new(3, 0);
    let ennemi = Ennemi { case: la, resistance: Resistance::NONE, present: true };
    let mut combat = Combat::new(&regles, build, scenario, Case::new(0, 0), vec![ennemi]).unwrap();
    combat.debut_de_tour().unwrap();
    let coup = &combat.lancer("frappe", la, &[]).unwrap().coups[0];
    assert_eq!((coup.degats.as_f64(), coup.normal), (22.5, (15, 30)));
}

/// Un tirage ne compte que pour les coups qu'il change : sa Force vaut aussi pour le Neutre.
#[test]
fn un_tirage_donne_sa_force_a_un_coup_neutre() {
    let tirage = r#"
  - id: tirage
    scope: caster
    max: 1
    default: 0
    monotone: increasing
    gain_per_turn: 1
    une_issue_sur: 4
    paliers:
      - [{ kind: characteristic, element: earth, amount: 100 }]
      - [{ kind: characteristic, element: fire, amount: 100 }]
"#;
    let (mut regles, build, scenario) = donnees(tirage, 3, 0);
    use Element::*;
    for (element, attendu) in [(Neutral, 12.5), (Earth, 12.5), (Fire, 12.5), (Water, 10.0)] {
        regles.spells[0].lines[0].element = Some(element);
        let moteur = Engine::new(&regles, build.clone(), scenario.clone()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(par_tour(&moteur), [attendu; 5], "{element:?}");
    }
}

/// Des PA par valeur : 3 de plus au premier tour seulement, de quoi lancer
/// la Frappe deux fois.
#[test]
fn des_pa_au_premier_tour() {
    let compteur = r#"
  - id: phase
    scope: caster
    max: 2
    default: 0
    monotone: increasing
    gain_per_turn: 1
    pa_par_valeur: [3]
"#;
    assert_eq!(par_tour(&banc(compteur, 3)), [20.0, 10.0, 10.0, 10.0, 10.0]);
}
