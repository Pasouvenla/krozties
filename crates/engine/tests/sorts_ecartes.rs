//! Les sorts que la recherche d'un tour n'essaie pas : ceux qui ne rapportent rien à personne,
//! et ceux qui ne partiront plus. Une recherche complète les essaie tous.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

/// `danse` n'a pas d'effet mais exige un `elan` : sans elle, ni `souffle` ni le salut sur soi,
/// qui le donnent, n'en ont non plus.
const SANS_EFFET: &str = r#"
  - id: souffle
    name: { fr: "Souffle", en: "Breath" }
    ap_cost: { base: 1 }
    casts_per_turn: 2
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: elan }]
  - id: danse
    name: { fr: "Danse", en: "Dance" }
    ap_cost: { base: 1 }
    casts_per_turn: 2
    crit: { base_rate: 0, can_crit: false }
    requires: { kind: at_least, scope: caster, resource: elan, amount: 1 }
    lines: []
    effects: []
  - id: salut
    name: { fr: "Salut", en: "Bow" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [40, 40], normal: [40, 40] }]
    effects: [{ effect: damage }]
    mode_name: { fr: "sur un ennemi", en: "on an enemy" }
    modes:
      - name: { fr: "sur soi", en: "on self" }
        on_self: true
        effects: [{ effect: gain, resource: elan }]
"#;

/// `appel` donne deux `elan`. Ensuite `relais` fait gagner des PA, `dague` coûte moins cher et
/// `echo` part une fois de plus.
const ROUVERTS: &str = r#"
  - id: appel
    name: { fr: "Appel", en: "Call" }
    ap_cost: { base: 3 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [30, 30], normal: [30, 30] }]
    effects: [{ effect: damage }, { effect: gain, resource: elan, amount: 2 }]
  - id: relais
    name: { fr: "Relais", en: "Relay" }
    ap_cost: { base: 1 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    requires: { kind: at_least, scope: caster, resource: elan, amount: 1 }
    lines: []
    effects: [{ effect: gain, resource: elan, ap_bonus: { amount: 4 } }]
  - id: massue
    name: { fr: "Massue", en: "Mace" }
    ap_cost: { base: 4 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [500, 500], normal: [500, 500] }]
    effects: [{ effect: damage }]
  - id: dague
    name: { fr: "Dague", en: "Dagger" }
    ap_cost: { base: 5, reduced_by: { resource: elan, per_stack: 1, floor: 1 } }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [300, 300], normal: [300, 300] }]
    effects: [{ effect: damage }]
  - id: echo
    name: { fr: "Écho", en: "Echo" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    extra_casts: { resource: elan, per_stack: 1, cap: 1 }
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [80, 80], normal: [80, 80] }]
    effects: [{ effect: damage }]
"#;

fn regles(sorts: &str) -> Ruleset {
    let entete = r#"
schema_version: 1
game_version: "3.6.12"
class: test
name: { fr: "Test", en: "Test" }
resources:
  - { id: elan, scope: caster, max: 3, default: 0, monotone: increasing }
spells:
  - id: coup
    name: { fr: "Coup", en: "Hit" }
    ap_cost: { base: 3 }
    casts_per_turn: 2
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [100, 100], normal: [100, 100] }]
    effects: [{ effect: damage }]
"#;
    Ruleset::from_yaml(&format!("{entete}{}", sorts.trim_start_matches('\n'))).unwrap_or_else(|e| panic!("{e}"))
}

/// Un seul tour, à tant de PA.
fn moteur(rs: &Ruleset, deck: &[&str], pa: u8, dominance: bool, prune_spells: bool) -> Engine {
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile { elements: [ElementStats::default(); 5], ..Default::default() },
        base_ap: pa,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: deck.iter().map(|s| s.to_string()).collect(),
    };
    let scenario = Scenario {
        poussees_bloquees: true,
        targets: 1,
        horizon: 1,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance,
        prune_spells,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(rs, build, scenario).unwrap_or_else(|e| panic!("{e}"))
}

const TOUS: &[&str] = &["coup", "souffle", "danse", "salut"];

fn joues(solution: &Solution) -> Vec<&str> {
    solution.turns.iter().flat_map(|t| &t.casts).map(|c| c.spell.as_str()).collect()
}

/// Avec les sorts sans effet ou sans eux, la même recherche : ni dégâts perdus, ni lancer
/// essayé en plus.
#[test]
fn un_sort_sans_effet_ne_s_essaie_pas() {
    let rs = regles(SANS_EFFET);
    let complete = moteur(&rs, TOUS, 8, false, true);
    let (avec, sans) = (moteur(&rs, TOUS, 8, true, true), moteur(&rs, &["coup", "salut"], 8, true, true));
    let trouvee = avec.solve();
    assert_eq!(trouvee.total, complete.solve().total);
    assert_eq!(joues(&trouvee), joues(&sans.solve()));
    assert_eq!(avec.stats().nodes, sans.stats().nodes);
    assert!(avec.stats().nodes < complete.stats().nodes);
}

/// Un tour imposé les lance, avec ce qu'ils coûtent et ce qu'ils exigent.
#[test]
fn un_tour_impose_lance_les_sorts_sans_effet() {
    let moteur = moteur(&regles(SANS_EFFET), TOUS, 8, true, false);
    let tour = |sorts: &[&str]| vec![sorts.iter().map(|s| s.to_string()).collect::<Vec<_>>()];
    let joue = moteur.replay(&tour(&["souffle", "danse", "coup"])).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(joue.turns[0].ap_left, 3);
    assert!(moteur.replay(&tour(&["danse"])).is_err(), "la danse exige un élan");
    assert!(joues(&moteur.solve()).iter().all(|s| ["Coup", "Salut (sur un ennemi)"].contains(s)));
}

/// Épouvante pousse contre un obstacle, Décadence fait frapper la marque de Monnaie Sonnante :
/// sans effet propre, ils rapportent quand même.
#[test]
fn celui_qui_pousse_ou_declenche_se_cherche() {
    for (classe, id, deck) in [("pandawa", 12, &["epouvante"][..]), ("enutrof", 3, &["monnaie_sonnante", "decadence"][..])] {
        let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data");
        let mut rs = Ruleset::load(format!("{racine}/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
        rs.merge_snapshot(&Snapshot::load(format!("{racine}/snapshots/breed-{id}.json")).unwrap());
        let total = |deck: &[&str], dominance| moteur(&rs, deck, 8, dominance, true).solve().total;
        let avec = total(deck, true);
        assert_eq!(avec, total(deck, false), "{classe}");
        assert!(avec > total(&deck[..deck.len() - 1], true), "{classe} : {avec:?}");
    }
}

/// Un sort trop cher ou déjà lancé peut redevenir jouable dans le tour : il reste cherché tant
/// que c'est possible.
#[test]
fn un_sort_qui_peut_repartir_se_cherche_encore() {
    let rs = regles(ROUVERTS);
    for (deck, pa, dit) in [
        (&["appel", "relais", "massue"][..], 4, 530.0),
        (&["appel", "dague"][..], 6, 330.0),
        (&["appel", "echo"][..], 7, 190.0),
    ] {
        let total = |dominance| moteur(&rs, deck, pa, dominance, true).solve().total.as_f64();
        assert_eq!((total(true), total(false)), (dit, dit), "{deck:?}");
    }
}
