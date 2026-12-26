//! Un état de la cible répond aux coups du lanceur (`when_hit`) : ce que les règles
//! refusent, et ce qu'un deck en garde.

use dofus_ruleset::{Ruleset, WhenHit};

const REGLES: &str = r#"
schema_version: 1
game_version: "essai"
class: essai
name: { fr: "Essai", en: "Test" }
resources:
  - { id: colere, scope: caster, max: 3, default: 0, monotone: increasing }
  - id: marque
    scope: target
    une_cible: true
    max: 1
    default: 0
    monotone: none
    when_hit:
      - melee: true
        spent: true
        effects:
          - { effect: gain, resource: colere }
  - id: faille
    scope: target
    une_cible: true
    max: 1
    default: 0
    monotone: increasing
    modifies_damage: [{ kind: final_multiplier, percent: 120 }]
    when_hit: [{ spent: true }]
spells:
  - id: marquer
    name: { fr: "Marquer", en: "Mark" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: marque }]
  - id: fendre
    name: { fr: "Fendre", en: "Split" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: faille }]
  - id: frapper
    name: { fr: "Frapper", en: "Strike" }
    ap_cost: { base: 3 }
    casts_per_turn: 3
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: earth, normal: [10, 10], critical: [10, 10] }]
    effects: [{ effect: damage }]
  - id: s_enrager
    name: { fr: "S'enrager", en: "Enrage" }
    ap_cost: { base: 1 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: colere }]
  - id: rager
    name: { fr: "Rager", en: "Rage" }
    ap_cost: { base: 3 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    requires: { kind: at_least, scope: caster, resource: colere, amount: 1 }
    lines: [{ element: earth, normal: [30, 30], critical: [30, 30] }]
    effects: [{ effect: damage }, { effect: reset, resource: colere }]
"#;

fn regles() -> Ruleset {
    Ruleset::from_yaml(REGLES).unwrap_or_else(|e| panic!("{e}"))
}

/// Ce que dit le chargement une fois la réponse de cet état changée.
fn refus(etat: &str, reponse: &str) -> Vec<String> {
    let mut rs = regles();
    let reponse: WhenHit = serde_json::from_str(reponse).unwrap();
    rs.resources.iter_mut().find(|r| r.id == etat).unwrap().when_hit = vec![reponse];
    rs.problems()
}

#[test]
fn une_reponse_ne_fait_que_changer_des_compteurs() {
    assert_eq!(regles().problems(), Vec::<String>::new());
    let gain = |champs: &str| format!(r#"{{"effects": [{{"effect": "gain", "resource": "colere"{champs}}}]}}"#);
    assert_eq!(refus("marque", &gain("")), Vec::<String>::new());
    for champs in [
        r#", "ap_bonus": {"amount": 1}"#,
        r#", "budget": "essai""#,
        r#", "at_cap": "skip""#,
        r#", "up_to_zone": true"#,
        r#", "on_critical": true"#,
        r#", "on_push_damage": true"#,
        r#", "per_target_cap": 2"#,
        r#", "in_aura": true"#,
        r#", "du_glyphe": true"#,
        r#", "sur": "autres""#,
    ] {
        let vus = refus("marque", &gain(champs));
        assert!(vus.iter().any(|p| p.contains("plain `gain`")), "{champs} : {vus:?}");
    }
    for effet in [r#"{"effect": "damage"}"#, r#"{"effect": "consume", "resource": "colere", "sur": "autres"}"#] {
        let vus = refus("marque", &format!(r#"{{"effects": [{effet}]}}"#));
        assert!(vus.iter().any(|p| p.contains("plain `gain`")), "{effet} : {vus:?}");
    }
}

#[test]
fn une_reponse_nomme_des_compteurs_connus() {
    for effet in [
        r#"{"effect": "gain", "resource": "personne"}"#,
        r#"{"effect": "reset", "resource": "colere", "requires": {"kind": "caster_has", "resource": "personne"}}"#,
    ] {
        let vus = refus("marque", &format!(r#"{{"effects": [{effet}]}}"#));
        assert!(vus.iter().any(|p| p.contains("unknown resource `personne`")), "{effet} : {vus:?}");
    }
    let quatre = r#"{"kind": "caster_has", "resource": "colere"},"#.repeat(4);
    let quatre = quatre.trim_end_matches(',');
    let vus = refus(
        "marque",
        &format!(r#"{{"effects": [{{"effect": "gain", "resource": "colere", "requires": {{"kind": "all", "all": [{quatre}]}}}}]}}"#),
    );
    assert!(vus.iter().any(|p| p.contains("au plus trois conditions")), "{vus:?}");
}

#[test]
fn une_reponse_ne_retire_rien_de_ce_qu_un_etat_ecoute() {
    let mut rs = regles();
    let ecoute = r#"{"trigger": "resource_consumed", "resource": "colere", "lines": []}"#;
    rs.resources[2].while_present.push(serde_json::from_str(ecoute).unwrap());
    assert_eq!(rs.problems(), Vec::<String>::new());
    let retire: WhenHit = serde_json::from_str(r#"{"effects": [{"effect": "consume", "resource": "colere"}]}"#).unwrap();
    rs.resources[1].when_hit = vec![retire];
    let vus = rs.problems();
    assert!(vus.iter().any(|p| p.contains("another state listens to")), "{vus:?}");
}

#[test]
fn seul_un_etat_d_une_cible_repond() {
    for abimer in [
        |r: &mut dofus_ruleset::ResourceDef| r.une_cible = false,
        |r: &mut dofus_ruleset::ResourceDef| r.scope = dofus_ruleset::Scope::Caster,
    ] {
        let mut rs = regles();
        abimer(&mut rs.resources[1]);
        let vus = rs.problems();
        assert!(vus.iter().any(|p| p.contains("a state of a single target")), "{vus:?}");
    }
    let vus = refus("marque", "{}");
    assert!(vus.iter().any(|p| p.contains("with nothing")), "{vus:?}");
}

#[test]
fn un_pa_rendu_par_cible_l_est_une_fois_par_tour() {
    let avec = |une_fois: bool| {
        let rendu = format!(r#"{{"effect": "gain", "resource": "colere", "ap_bonus": {{"amount": 1, "once_per_spell_per_turn": {une_fois}, "per_target": true}}}}"#);
        let mut rs = regles();
        rs.spells[0].effects.push(serde_json::from_str(&rendu).unwrap());
        rs.problems()
    };
    assert_eq!(avec(true), Vec::<String>::new());
    assert!(avec(false).iter().any(|p| p.contains("`per_target` needs")), "{:?}", avec(false));
}

/// Le bonus du premier coup part avec lui, d'où qu'il vienne : le moteur ne le compte que sur
/// une ligne.
#[test]
fn un_bonus_qui_part_au_coup_vaut_pour_tous_les_coups() {
    for reponse in [r#"{"spent": true, "melee": true}"#, r#"{"spent": true, "element": "fire"}"#] {
        let vus = refus("faille", reponse);
        assert!(vus.iter().any(|p| p.contains("spends its bonus")), "{reponse} : {vus:?}");
    }
    for bonus in [
        r#"{"kind": "final_multiplier", "percent": 120, "finaux": true}"#,
        r#"{"kind": "final_multiplier", "percent": 120, "in_aura": true}"#,
        r#"{"kind": "characteristic", "amount": 50}"#,
    ] {
        let mut rs = regles();
        rs.resources[2].modifies_damage = vec![serde_json::from_str(bonus).unwrap()];
        let vus = rs.problems();
        assert!(vus.iter().any(|p| p.contains("spends its bonus")), "{bonus} : {vus:?}");
    }
}

/// Un état qui donne quelque chose en partant peut valoir moins, présent, qu'absent.
#[test]
fn un_etat_qui_donne_ne_s_ordonne_pas() {
    let vus = refus("faille", r#"{"effects": [{"effect": "gain", "resource": "colere"}]}"#);
    assert!(vus.iter().any(|p| p.contains("it gives something when it is hit")), "{vus:?}");
}

/// Sans le sort qui le pose, l'état ne retient ni lui-même ni ce qu'il donnerait.
#[test]
fn un_deck_ne_garde_que_les_etats_qu_il_pose() {
    let gardes = |deck: &[&str]| {
        let mut rs = regles();
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        // Aucun état gardé ne nomme un compteur parti.
        assert!(!rs.problems().iter().any(|p| p.starts_with("resource")), "{:?}", rs.problems());
        rs.resources.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(gardes(&["frapper"]), Vec::<String>::new());
    assert_eq!(gardes(&["frapper", "rager"]), ["colere"]);
    assert_eq!(gardes(&["frapper", "s_enrager", "rager"]), ["colere"]);
    assert_eq!(gardes(&["frapper", "marquer"]), ["colere", "marque"]);
    assert_eq!(gardes(&["frapper", "marquer", "rager"]), ["colere", "marque"]);
    assert_eq!(gardes(&["frapper", "fendre"]), ["faille"]);
}

/// Une façon de lancer que seule ouvre la réponse d'un état reste au deck qui le pose.
#[test]
fn ce_que_donne_un_coup_ouvre_une_facon_de_lancer() {
    let facons = |deck: &[&str]| {
        let mut rs = regles();
        let frapper = rs.spells.iter_mut().find(|s| s.id == "frapper").unwrap();
        frapper.mode_name = Some(frapper.name.clone());
        frapper.modes = vec![
            serde_json::from_str(
                r#"{"name": {"fr": "En colère", "en": "Angry"}, "lines": [], "effects": [{"effect": "reset", "resource": "colere"}],
                    "requires": {"kind": "caster_has", "resource": "colere"}}"#,
            )
            .unwrap(),
        ];
        assert_eq!(rs.problems(), Vec::<String>::new());
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        rs.spells.iter().find(|s| s.id == "frapper").unwrap().modes.len()
    };
    assert_eq!(facons(&["frapper", "marquer"]), 1);
    assert_eq!(facons(&["frapper", "s_enrager"]), 1);
    assert_eq!(facons(&["frapper", "fendre"]), 0);
}
