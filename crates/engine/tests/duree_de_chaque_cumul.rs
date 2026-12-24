//! Des cumuls qui tiennent chacun leur propre durée (`refresh: per_stack`) : un lancer
//! ne prolonge que le sien, et remplace le plus ancien quand le compteur est plein.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::Ruleset;

/// `force` : +10 % par cumul, deux au plus, pour trois tours. `plaie` : un poison de dix
/// par cumul, deux au plus, qui frappe deux fois.
fn regles() -> Ruleset {
    Ruleset::from_yaml(
        r#"
schema_version: 1
game_version: "3.6.12"
class: test
name: { fr: "Test", en: "Test" }
resources:
  - id: force
    scope: caster
    max: 2
    default: 0
    monotone: increasing
    duration: { turns: 2, refresh: per_stack }
    modifies_damage:
      - kind: final_multiplier
        percent: 110
        finaux: true
  - id: plaie
    scope: target
    max: 2
    default: 0
    monotone: increasing
    duration: { turns: 1, refresh: per_stack }
    while_present:
      - trigger: turn_start
        lines:
          - { element: water, critical: [10, 10], normal: [10, 10], repeats_per: [plaie] }
spells:
  - id: coup
    name: { fr: "Coup", en: "Hit" }
    ap_cost: { base: 1 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: water, critical: [100, 100], normal: [100, 100] }]
    effects: [{ effect: damage }]
  - id: elan
    name: { fr: "Élan", en: "Momentum" }
    ap_cost: { base: 1 }
    casts_per_turn: 3
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: force }]
  - id: souffle
    name: { fr: "Souffle", en: "Breath" }
    ap_cost: { base: 1 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: reset, resource: force }]
  - id: morsure
    name: { fr: "Morsure", en: "Bite" }
    ap_cost: { base: 1 }
    casts_per_turn: 3
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: plaie }]
"#,
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn moteur(horizon: usize, dominance: bool) -> Engine {
    essayer(&regles(), horizon, dominance).unwrap_or_else(|e| panic!("{e}"))
}

fn essayer(regles: &Ruleset, horizon: usize, dominance: bool) -> Result<Engine, EngineError> {
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile { elements: [ElementStats::default(); 5], ..Default::default() },
        base_ap: 3,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: ["coup", "elan", "souffle", "morsure"].map(String::from).to_vec(),
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        targets: 1,
        horizon: horizon as u8,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(regles, build, scenario)
}

/// Ce que chaque tour frappe : le poison de son début, puis ses lancers.
fn tours(lancers: &[&str]) -> Vec<(f64, f64)> {
    let lancers: Vec<Vec<String>> = lancers.iter().map(|t| t.split_whitespace().map(String::from).collect()).collect();
    let joue = moteur(lancers.len(), true).replay(&lancers).unwrap_or_else(|e| panic!("{e}"));
    joue.turns.iter().map(|t| (t.opening_damage.as_f64(), t.casts.iter().map(|c| c.damage.as_f64()).sum())).collect()
}

fn coups(lancers: &[&str]) -> Vec<f64> {
    tours(lancers).into_iter().map(|(_, coups)| coups).collect()
}

#[test]
fn un_lancer_ne_prolonge_que_son_cumul() {
    // Le premier tient les tours 1 à 3, le second les tours 3 à 5.
    let joues = coups(&["elan coup", "coup", "elan coup", "coup", "coup", "coup"]);
    assert_eq!(joues, [110.0, 110.0, 120.0, 110.0, 110.0, 100.0]);
}

#[test]
fn plein_le_compteur_perd_son_plus_ancien_cumul() {
    // Au tour 2, le nouveau cumul remplace l'un des deux du tour 1 : au tour 4, il reste seul.
    let joues = coups(&["elan elan", "elan coup", "coup", "coup", "coup"]);
    assert_eq!(joues, [0.0, 120.0, 120.0, 110.0, 100.0]);
    // Le plus ancien part le premier : celui du tour 2 tient encore au tour 4.
    let joues = coups(&["elan", "elan", "elan coup", "coup", "coup", "coup"]);
    assert_eq!(joues, [0.0, 0.0, 120.0, 120.0, 110.0, 100.0]);
    // Deux nouveaux les remplacent tous les deux.
    let joues = coups(&["elan elan", "elan elan coup", "coup", "coup", "coup"]);
    assert_eq!(joues, [0.0, 120.0, 120.0, 120.0, 100.0]);
    // Un troisième dans le même tour ne change rien.
    let joues = coups(&["elan elan elan", "coup", "coup", "coup"]);
    assert_eq!(joues, [0.0, 120.0, 120.0, 100.0]);
}

#[test]
fn une_remise_a_zero_emporte_tous_les_cumuls() {
    let joues = coups(&["elan elan", "souffle elan coup", "coup", "coup", "coup"]);
    assert_eq!(joues, [0.0, 110.0, 110.0, 110.0, 100.0]);
    let joues = coups(&["elan", "elan souffle coup", "coup"]);
    assert_eq!(joues, [0.0, 100.0, 100.0]);
}

#[test]
fn chaque_poison_frappe_ses_deux_fois() {
    let tics = |lancers: &[&str]| -> Vec<f64> { tours(lancers).into_iter().map(|(tic, _)| tic).collect() };
    assert_eq!(tics(&["morsure", "", "", ""]), [0.0, 10.0, 10.0, 0.0]);
    assert_eq!(tics(&["morsure", "morsure", "", "", ""]), [0.0, 10.0, 20.0, 10.0, 0.0]);
    // Le poison du tour 1 frappe encore au début du tour 3, puis laisse sa place.
    assert_eq!(tics(&["morsure", "", "morsure", "", ""]), [0.0, 10.0, 10.0, 10.0, 10.0]);
    // Plein, un nouveau poison remplace le plus ancien.
    assert_eq!(tics(&["morsure morsure", "morsure", "", ""]), [0.0, 20.0, 20.0, 10.0]);
}

/// La recherche qui n'écarte rien trouve le même total, à tous les horizons.
#[test]
fn la_recherche_ne_perd_rien() {
    for horizon in 1..=7 {
        let total = |dominance| moteur(horizon, dominance).solve().total.as_f64();
        assert_eq!(total(true), total(false), "{horizon} tours");
    }
}

/// Le moteur ne suit pas plus de compteurs qu'il n'a de places.
#[test]
fn un_compteur_de_trop_se_refuse() {
    let mut rs = regles();
    let force = rs.resource("force").unwrap().clone();
    while rs.resources.len() < MAX_CUMULS {
        let id = format!("force_{}", rs.resources.len());
        rs.resources.push(dofus_ruleset::ResourceDef { id, ..force.clone() });
    }
    assert!(essayer(&rs, 1, true).is_ok());
    rs.resources.push(dofus_ruleset::ResourceDef { id: "de_trop".into(), ..force });
    let refus = essayer(&rs, 1, true).err().map(|e| e.to_string());
    assert!(refus.as_ref().is_some_and(|e| e.contains("stacks keep their own duration")), "{refus:?}");
}
