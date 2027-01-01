//! La valeur critique d'un modificateur d'état : c'est le lancer qui pose l'état qui critique ou
//! non, et qui fixe ce qu'il vaut, quel que soit le taux du sort qui frappe ensuite.
//!
//! Les Tirs Puissants du Crâ donnent 250 Puissance, ou 300 sur un critique : le solveur applique
//! une seule valeur, la critique au seuil de `CRITICAL_EFFECT_THRESHOLD`.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::Ruleset;

/// Un état de 250 Puissance, 300 en critique, et de quinze points de taux, posé par un sort à
/// `poseur` % puis lu par un sort à `coup` %, dont le jet est le même en critique.
fn degats(poseur: &str, coup: u8) -> f64 {
    let rs = Ruleset::from_yaml(&format!(
        r#"
schema_version: 1
game_version: "3.1.4"
class: test
name: {{ fr: "Test", en: "Test" }}
resources:
  - id: nerf
    scope: caster
    max: 1
    default: 0
    monotone: increasing
    duration: {{ turns: 3, refresh: on_apply, on_expire: reset_to_default }}
    modifies_damage:
      - {{ kind: critical_rate, percent: 15 }}
      - {{ kind: characteristic, amount: 250, critical_amount: 300 }}
spells:
  - id: poseur
    name: {{ fr: "Poseur", en: "Setter" }}
    ap_cost: {{ base: 1 }}
    casts_per_turn: 1
    crit: {{ {poseur} }}
    lines: []
    effects:
      - {{ effect: gain, resource: nerf }}
  - id: coup
    name: {{ fr: "Coup", en: "Hit" }}
    ap_cost: {{ base: 3 }}
    casts_per_turn: 1
    crit: {{ base_rate: {coup} }}
    lines:
      - {{ element: water, critical: [10, 10], normal: [10, 10] }}
    effects:
      - effect: damage
"#
    ))
    .unwrap_or_else(|e| panic!("{e}"));
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile {
            elements: [ElementStats { characteristic: 100, flat_damage: 0 }; 5],
            ..Default::default()
        },
        base_ap: 4,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: vec!["poseur".into(), "coup".into()],
    };
    let sc = Scenario {
        poussees_bloquees: false,
        targets: 1,
        horizon: 1,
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
    Engine::new(&rs, build, sc).unwrap_or_else(|e| panic!("{e}")).solve().total.as_f64()
}

/// Dix de base, 100 de caractéristique : 45 avec 250 Puissance, 50 avec 300.
#[test]
fn le_sort_qui_pose_l_etat_choisit_sa_valeur() {
    for (poseur, coup, attendu) in [
        ("base_rate: 78", 5, 50.0),
        ("base_rate: 77", 5, 45.0),
        // Ni le taux de celui qui frappe, ni les quinze points que l'état donne.
        ("base_rate: 70", 80, 45.0),
        ("base_rate: 0, can_crit: false", 80, 45.0),
    ] {
        let vu = degats(poseur, coup);
        assert!((vu - attendu).abs() < 0.01, "{poseur}, puis {coup} % : {vu} contre {attendu}");
    }
}
