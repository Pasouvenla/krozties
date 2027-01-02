//! Ce qu'un compteur fait de lui-même au début du tour (`at_turn_start`), compté par le moteur.

use dofus_damage::{DamageProfile, Resistance};
use dofus_engine::*;
use dofus_ruleset::Ruleset;

/// Souffler frappe de 1 et donne une braise, attiser donne un foyer. Au début du tour, chaque
/// braise fait d'un foyer une cendre, qui brûle pour 1 et ajoute 100 à la caractéristique :
/// une frappe de 10 en fait 20, puis 30.
const BRAISE: &str = r#"
  - id: braise
    scope: caster
    max: 3
    default: 0
    monotone: increasing
    rotation_only: true
    duration: { turns: 0, refresh: on_apply, on_expire: reset_to_default }
    at_turn_start:
      requires: { kind: caster_has, resource: foyer }
      effects: [{ effect: consume, resource: foyer }, { effect: gain, resource: cendre }]
    while_present:
      - { trigger: resource_consumed, resource: foyer, lines: [{ element: fire, normal: [1, 1], critical: [1, 1] }] }
"#;
const CENDRE: &str = r#"
  - id: cendre
    scope: caster
    max: 2
    default: 0
    monotone: none
    rotation_only: true
    modifies_damage: [{ kind: characteristic, amount: 100 }]
"#;
/// Au début du tour, un foyer brûle pour 5, quel qu'en soit le nombre.
const FOYER: &str = r#"
  - id: foyer
    scope: caster
    max: 3
    default: 0
    monotone: none
    rotation_only: true
    while_present:
      - { trigger: turn_start, lines: [{ element: fire, normal: [5, 5], critical: [5, 5] }] }
"#;

fn moteur(resources: &[&str], horizon: u8, dominance: bool) -> Engine {
    let sort = |id: &str, pa: u8, effets: &str| {
        format!(
            "  - id: {id}\n    name: {{ fr: \"{id}\", en: \"{id}\" }}\n    ap_cost: {{ base: {pa} }}\n    \
             casts_per_turn: 3\n    crit: {{ base_rate: 0, can_crit: false }}\n    effects: [{effets}]\n"
        )
    };
    let ligne = |n: u8| format!("    lines: [{{ element: fire, normal: [{n}, {n}], critical: [{n}, {n}] }}]\n");
    let regles = [
        "schema_version: 1\ngame_version: essai\nclass: essai\nname: { fr: Essai, en: Test }\nresources:",
        &resources.concat(),
        "spells:\n",
        &(sort("souffler", 1, "{ effect: damage }, { effect: gain, resource: braise }") + &ligne(1)),
        &sort("attiser", 1, "{ effect: gain, resource: foyer }"),
        &(sort("frapper", 2, "{ effect: damage }") + &ligne(10)),
    ]
    .concat();
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile::default(),
        base_ap: 6,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: ["souffler", "attiser", "frapper"].map(String::from).to_vec(),
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        etats_declares: vec![],
        horizon,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance,
        prune_spells: dominance,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    let regles = Ruleset::from_yaml(&regles).unwrap_or_else(|e| panic!("{e}"));
    Engine::new(&regles, build, scenario).unwrap_or_else(|e| panic!("{e}"))
}

/// Ce que font, au second tour, son ouverture puis une frappe.
fn second_tour(resources: &[&str], premier: &[&str]) -> (f64, f64) {
    let lancers = [premier, &["frapper"]].map(|t| t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let joues = moteur(resources, 2, true).replay(&lancers).unwrap_or_else(|e| panic!("{e}"));
    let tour = &joues.turns[1];
    let ouverture: f64 = tour.opening_sources.iter().map(|(_, d)| d.as_f64()).sum();
    assert!((ouverture - tour.opening_damage.as_f64()).abs() < 1e-9, "le détail et le total de l'ouverture");
    assert_eq!(tour.opening.len(), tour.opening_sources.len(), "{:?}", tour.opening);
    (ouverture, tour.casts[0].damage.as_f64())
}

/// Chaque cran agit une fois, tant que la condition tient, et sans dépasser le plafond de ce
/// qu'il donne.
#[test]
fn chaque_cran_agit_une_fois() {
    let ordre = [BRAISE, CENDRE, FOYER];
    let (s, a) = ("souffler", "attiser");
    assert_eq!(second_tour(&ordre, &[s]), (0.0, 10.0), "aucun foyer");
    assert_eq!(second_tour(&ordre, &[a]), (5.0, 10.0), "aucune braise");
    assert_eq!(second_tour(&ordre, &[s, a]), (1.0, 20.0));
    assert_eq!(second_tour(&ordre, &[s, s, a]), (1.0, 20.0), "un seul foyer");
    assert_eq!(second_tour(&ordre, &[s, a, a]), (6.0, 20.0), "une seule braise");
    assert_eq!(second_tour(&ordre, &[s, s, a, a]), (2.0, 30.0));
    assert_eq!(second_tour(&ordre, &[s, s, s, a, a, a]), (3.0, 30.0), "deux cendres au plus");
    // Un effet lit aussi sa propre condition.
    let une_seule = BRAISE.replace("cendre }]", "cendre, requires: { kind: none_of, none_of: [cendre] } }]");
    assert_eq!(second_tour(&[&une_seule, CENDRE, FOYER], &[s, s, a, a]), (2.0, 20.0));
    // Et rien ne brûle quand il n'y avait pas de foyer à prendre.
    let sans_condition = BRAISE.replace("      requires: { kind: caster_has, resource: foyer }\n", "");
    assert_eq!(second_tour(&[&sans_condition, CENDRE, FOYER], &[s]), (0.0, 20.0));
}

/// Un compteur agit avant ceux qui le suivent dans les règles, et après ses propres dégâts.
#[test]
fn les_compteurs_agissent_dans_l_ordre_des_regles() {
    let tour = ["souffler", "attiser", "attiser"];
    assert_eq!(second_tour(&[FOYER, BRAISE, CENDRE], &tour), (6.0, 20.0), "le foyer brûle d'abord");
    let un_foyer = ["souffler", "attiser"];
    assert_eq!(second_tour(&[BRAISE, FOYER, CENDRE], &un_foyer), (1.0, 20.0), "déjà éteint");
    assert_eq!(second_tour(&[FOYER, BRAISE, CENDRE], &un_foyer), (6.0, 20.0));
    let qui_brule = BRAISE.to_string()
        + "      - { trigger: turn_start, requires: { kind: caster_has, resource: foyer }, \
           lines: [{ element: fire, normal: [7, 7], critical: [7, 7] }] }\n";
    assert_eq!(second_tour(&[&qui_brule, FOYER, CENDRE], &un_foyer), (8.0, 20.0), "ses dégâts d'abord");
}

/// Porter plus d'un compteur qui agit n'est pas toujours mieux, et ce qu'il lit compte : la
/// recherche réduite trouve ce que trouve l'entière.
#[test]
fn la_recherche_suit_ce_qui_agit_de_soi_meme() {
    // Ici une cendre affaiblit, et seul un foyer unique brûle : mieux vaut laisser un PA que
    // d'en faire une braise.
    let froide = CENDRE.replace("amount: 100", "amount: -60");
    let unique = FOYER.replace("turn_start,", "turn_start, requires: { kind: exactly, resource: foyer, amount: 1 },");
    // Et là, rien d'autre ne lit la braise ni le foyer.
    let [braise, foyer] = [BRAISE, FOYER].map(|r| r.split("    while_present").next().unwrap());
    for (resources, attendu) in
        [([BRAISE, CENDRE, FOYER], 289.0), ([BRAISE, &froide, &unique], 125.0), ([braise, CENDRE, foyer], 282.0)]
    {
        let total = |dominance| moteur(&resources, 4, dominance).solve().total.as_f64();
        assert_eq!((total(true), total(false)), (attendu, attendu));
    }
}
