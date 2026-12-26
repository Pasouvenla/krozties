//! Un compteur agit de lui-même au début du tour (`at_turn_start`) : ce que les règles
//! refusent, et ce qu'un deck, un combat ou une mécanique écartée en gardent.

use dofus_ruleset::{AtTurnStart, ResourceDef, Ruleset};

const REGLES: &str = r#"
schema_version: 1
game_version: "essai"
class: essai
name: { fr: "Essai", en: "Test" }
costly:
  - { id: braises, name: { fr: "Braises", en: "Embers" }, spell: attiser, resources: [braise, cendre], note: "" }
resources:
  - { id: colere, scope: caster, max: 3, default: 0, monotone: increasing }
  - id: braise
    scope: caster
    max: 1
    default: 0
    monotone: none
    rotation_only: true
    duration: { turns: 0, refresh: on_apply, on_expire: reset_to_default }
    at_turn_start:
      requires: { kind: caster_has, resource: foyer }
      effects:
        - { effect: gain, resource: cendre }
        - { effect: reset, resource: foyer }
  - { id: cendre, scope: caster, max: 3, default: 0, monotone: none, rotation_only: true }
  - { id: foyer, scope: caster, max: 1, default: 0, monotone: none, rotation_only: true }
spells:
  - id: attiser
    name: { fr: "Attiser", en: "Stoke" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: foyer }]
  - id: souffler
    name: { fr: "Souffler", en: "Blow" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects: [{ effect: gain, resource: braise }, { effect: gain, resource: colere }]
  - id: disperser
    name: { fr: "Disperser", en: "Scatter" }
    ap_cost: { base: 2 }
    casts_per_turn: 1
    crit: { base_rate: 0, can_crit: false }
    lines: [{ element: fire, normal: [20, 20], critical: [20, 20] }]
    effects: [{ effect: damage }, { effect: reset, resource: colere }]
    mode_name: { fr: "la colère", en: "the anger" }
    modes:
      - name: { fr: "les cendres", en: "the ashes" }
        requires: { kind: at_least, scope: caster, resource: cendre, amount: 1 }
        lines: [{ element: fire, normal: [10, 10], critical: [10, 10] }]
        effects: [{ effect: damage }]
"#;

fn regles() -> Ruleset {
    Ruleset::from_yaml(REGLES).unwrap_or_else(|e| panic!("{e}"))
}

/// Ce que dit le chargement une fois changé ce que fait la braise.
fn refus(agit: &str) -> Vec<String> {
    let mut rs = regles();
    let agit: AtTurnStart = serde_json::from_str(agit).unwrap();
    rs.resources.iter_mut().find(|r| r.id == "braise").unwrap().at_turn_start = Some(agit);
    rs.problems()
}

fn agit(rs: &Ruleset) -> bool {
    rs.resource("braise").is_some_and(|r| r.at_turn_start.is_some())
}

#[test]
fn un_debut_de_tour_ne_fait_que_changer_des_compteurs_de_la_rotation() {
    assert_eq!(regles().problems(), Vec::<String>::new());
    let gain = |champs: &str| format!(r#"{{"effects": [{{"effect": "gain", "resource": "cendre"{champs}}}]}}"#);
    assert_eq!(refus(&gain("")), Vec::<String>::new());
    for (agit, dit) in [
        (r#"{"effects": []}"#.to_string(), "does nothing"),
        (r#"{"effects": [{"effect": "damage"}]}"#.into(), "plain `gain`"),
        (gain(r#", "ap_bonus": {"amount": 1}"#), "plain `gain`"),
        (gain(r#", "up_to_zone": true"#), "plain `gain`"),
        (r#"{"effects": [{"effect": "gain", "resource": "personne"}]}"#.into(), "unknown resource `personne`"),
        (gain(r#", "requires": {"kind": "caster_has", "resource": "personne"}"#), "unknown resource `personne`"),
        (
            r#"{"requires": {"kind": "caster_has", "resource": "personne"}, "effects": [{"effect": "gain", "resource": "cendre"}]}"#.into(),
            "unknown resource `personne`",
        ),
    ] {
        let vus = refus(&agit);
        assert!(vus.iter().any(|p| p.contains(dit)), "{agit} : {vus:?}");
    }
    let limiter: [&dyn Fn(&mut ResourceDef); 2] = [
        &|cendre| cendre.gain_once_per_turn = true,
        &|cendre| {
            cendre.duration = serde_json::from_str(
                r#"{"turns": 1, "refresh": "per_stack", "on_expire": "reset_to_default"}"#,
            )
            .unwrap()
        },
    ];
    for limite in limiter {
        let mut rs = regles();
        limite(rs.resources.iter_mut().find(|r| r.id == "cendre").unwrap());
        assert!(rs.problems().iter().any(|p| p.contains("whose stacks or limit")), "{:?}", rs.problems());
    }
    // Posé avant le tour, un état qui ne dure que le sien est déjà parti ; le retirer se peut.
    let avant_le_tour = |ephemere: &str| {
        let mut rs = regles();
        let duree = r#"{"turns": 0, "refresh": "on_apply", "on_expire": "reset_to_default"}"#;
        let compteur = |rs: &Ruleset, id: &str| rs.resources.iter().position(|r| r.id == id).unwrap();
        let (i, braise) = (compteur(&rs, ephemere), compteur(&rs, "braise"));
        rs.resources[i].duration = serde_json::from_str(duree).unwrap();
        assert_eq!(rs.problems(), Vec::<String>::new());
        rs.resources[braise].at_turn_start.as_mut().unwrap().before_turn = true;
        rs.problems()
    };
    assert_eq!(avant_le_tour("foyer"), Vec::<String>::new());
    assert!(avant_le_tour("cendre").iter().any(|p| p.contains("which lasts no longer")));
    // La perte du foyer s'écoute, mais ni une seule fois par tour, ni pour avancer une charge.
    let ecoute = |une_fois: bool| {
        let mut rs = regles();
        let detente = format!(r#"{{"trigger": "resource_consumed", "resource": "foyer", "lines": [], "once_per_turn": {une_fois}}}"#);
        rs.resources[1].while_present.push(serde_json::from_str(&detente).unwrap());
        rs.problems()
    };
    assert_eq!(ecoute(false), Vec::<String>::new());
    assert!(ecoute(true).iter().any(|p| p.contains("only a cast follows")));
    let mut avancee = regles();
    let charge = r#"{"effect": "schedule", "id": "feu", "delay": 2, "payload": [],
        "accelerated_by": [{"on_consumed": "foyer", "reduce_by": 1}]}"#;
    avancee.spells[0].effects.push(serde_json::from_str(charge).unwrap());
    assert!(avancee.problems().iter().any(|p| p.contains("only a cast follows")));
    // Retirer un compteur à durée ne demande pas qu'elle parte.
    assert_eq!(refus(r#"{"effects": [{"effect": "reset", "resource": "braise"}]}"#), Vec::<String>::new());
    let quatre = [r#"{"kind": "caster_has", "resource": "foyer"}"#; 4].join(",");
    let quatre = gain(&format!(r#", "requires": {{"kind": "all", "all": [{quatre}]}}"#));
    assert!(refus(&quatre).iter().any(|p| p.contains("au plus trois conditions")));
}

/// Un combat ne rejoue pas ces débuts de tour : un compteur qu'il suit n'y change que ceux de
/// la rotation. Celui de la rotation, qu'il ignore, en change d'autres.
#[test]
fn ce_qu_un_combat_suit_n_agit_que_sur_la_rotation() {
    let colere = r#"{"effects": [{"effect": "gain", "resource": "colere"}]}"#;
    assert_eq!(refus(colere), Vec::<String>::new());
    let mut rs = regles();
    rs.resources[1].rotation_only = false;
    assert_eq!(rs.problems(), Vec::<String>::new());
    rs.resources[1].at_turn_start = serde_json::from_str(colere).unwrap();
    assert!(rs.problems().iter().any(|p| p.contains("which a fight follows too")), "{:?}", rs.problems());
}

/// Un compteur que le deck ne pose jamais n'agit pas, ni celui dont la condition ne peut pas
/// tenir.
#[test]
fn un_deck_n_agit_que_par_ce_qu_il_pose() {
    let avec = |deck: &[&str]| {
        let mut rs = regles();
        // Chaque compteur reste, que la mécanique soit celle du deck ou non.
        rs.costly.clear();
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        rs
    };
    assert!(agit(&avec(&["attiser", "souffler", "disperser"])));
    assert!(!agit(&avec(&["attiser", "disperser"])), "aucune braise");
    assert!(!agit(&avec(&["souffler", "disperser"])), "aucun foyer");
    // Ce que le début du tour change se suit comme ce que change un sort.
    let entier = avec(&["attiser", "souffler", "disperser"]);
    assert!(["braise", "cendre", "foyer"].iter().all(|r| entier.resource(r).is_some()));
    let facons = |rs: &Ruleset| rs.spells.iter().find(|s| s.id == "disperser").unwrap().modes.len();
    assert_eq!((facons(&entier), facons(&avec(&["attiser", "disperser"]))), (1, 0), "sans braise, aucune cendre");
}

/// Un deck sans le sort qui ouvre une mécanique n'en garde rien : ni compteur, ni façon de
/// lancer, ni recherche écourtée.
#[test]
fn sans_son_sort_une_mecanique_disparait() {
    let avec = |deck: &[&str]| {
        let mut rs = regles();
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        rs
    };
    let entier = avec(&["attiser", "souffler", "disperser"]);
    assert!(agit(&entier) && entier.costly.len() == 1);
    let sans = avec(&["souffler", "disperser"]);
    assert!(sans.costly.is_empty() && !["braise", "cendre"].iter().any(|r| sans.resource(r).is_some()));
    let sort = |id: &str| sans.spells.iter().find(|s| s.id == id).unwrap().clone();
    assert_eq!(sort("souffler").effects.len(), 1, "la colère seule");
    assert!(sort("disperser").modes.is_empty(), "sans cendre");

    let mut inconnu = regles();
    inconnu.costly[0].spell = Some("personne".into());
    assert!(inconnu.problems().iter().any(|p| p.contains("unknown spell `personne`")));
}

/// Un combat ne connaît pas ces compteurs, et une mécanique écartée ne peut plus rien changer.
#[test]
fn ailleurs_que_dans_la_rotation_rien_n_agit() {
    let mut combat = regles();
    combat.pour_le_combat();
    assert!(combat.resource("braise").is_none() && combat.problems().is_empty());
    // Un compteur du combat ne change plus ceux qu'il oublie.
    let mut melange = regles();
    melange.resources.iter_mut().find(|r| r.id == "braise").unwrap().rotation_only = false;
    assert!(agit(&melange));
    melange.pour_le_combat();
    assert!(melange.resource("braise").is_some() && !agit(&melange));

    let mut ecartable = regles();
    ecartable.costly[0].resources = vec!["cendre".into()];
    assert!(agit(&ecartable.avec_mecaniques(&["braises".to_string()])));
    assert!(!agit(&ecartable.sans_mecaniques_couteuses()));
}

/// Plus de crans valent mieux quand ils ne font que monter des compteurs croissants, puis
/// se vident ; pas s'ils en baissent un autre, ni si ce qu'ils lisent ou montent n'a pas
/// d'ordre.
#[test]
fn un_compteur_garde_son_ordre_quand_il_n_agit_que_pour_le_mieux() {
    let pour_le_mieux = |agit: &str| {
        let mut rs = regles();
        rs.resources[1].at_turn_start = serde_json::from_str(agit).unwrap();
        rs.agit_pour_le_mieux(&rs.resources[1])
    };
    let monter = |requires: &str| format!(r#"{{"effect": "gain", "resource": "colere"{requires}}}"#);
    let si = |id: &str| format!(r#", "requires": {{"kind": "caster_has", "resource": "{id}"}}"#);
    let vider = r#"{"effect": "reset", "resource": "braise"}"#;
    assert!(pour_le_mieux(&format!(r#"{{"effects": [{}, {vider}]}}"#, monter(&si("colere")))));
    assert!(regles().agit_pour_le_mieux(&regles().resources[0]));
    for agit in [
        r#"{"effects": [{"effect": "reset", "resource": "colere"}]}"#.to_string(),
        r#"{"effects": [{"effect": "gain", "resource": "cendre"}]}"#.to_string(),
        r#"{"effects": [{"effect": "gain", "resource": "braise"}]}"#.to_string(),
        format!(r#"{{"effects": [{}]}}"#, monter(&si("foyer"))),
        format!(r#"{{"requires": {{"kind": "caster_has", "resource": "foyer"}}, "effects": [{}]}}"#, monter("")),
        format!(r#"{{"requires": {{"kind": "none_of", "none_of": ["colere"]}}, "effects": [{}]}}"#, monter("")),
    ] {
        assert!(!pour_le_mieux(&agit), "{agit}");
    }
    // Celui qu'il monte agit aussi : ce qu'il en fait n'est pas suivi.
    let mut rs = regles();
    rs.resources[1].at_turn_start = serde_json::from_str(&format!(r#"{{"effects": [{}]}}"#, monter(""))).unwrap();
    rs.resources[0].at_turn_start = regles().resources[1].at_turn_start.clone();
    assert!(!rs.agit_pour_le_mieux(&rs.resources[1]));
}

/// Un cran par sort du deck qui monte un de ces compteurs, un au moins, et jamais plus que le
/// maximum.
#[test]
fn un_compteur_ne_monte_qu_une_fois_par_sort() {
    let maximum = |deck: &[&str]| {
        let mut rs = regles();
        rs.resources[0].one_per_spell = vec!["foyer".into(), "braise".into()];
        rs.resources[0].max = 2;
        for (sort, compteur) in [(2, "foyer"), (2, "braise")] {
            let monter = format!(r#"{{"effect": "gain", "resource": "{compteur}"}}"#);
            rs.spells[sort].modes[0].effects.push(serde_json::from_str(&monter).unwrap());
        }
        assert_eq!(rs.problems(), Vec::<String>::new());
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        rs.resource("colere").unwrap().max
    };
    assert_eq!(maximum(&["disperser"]), 1);
    assert_eq!(maximum(&["souffler", "disperser"]), 2);
    assert_eq!(maximum(&["attiser", "souffler", "disperser"]), 2);
    let mut rs = regles();
    rs.resources[0].one_per_spell = vec!["foyer".into()];
    rs.pour_le_deck(&["souffler".to_string(), "disperser".to_string()]);
    assert_eq!(rs.resource("colere").unwrap().max, 1);
    // Un sort qui le vide ne le monte pas.
    let mut rs = regles();
    rs.resources[2].one_per_spell = vec!["colere".into()];
    rs.pour_le_deck(&["attiser", "souffler", "disperser"].map(String::from));
    assert_eq!(rs.resource("cendre").unwrap().max, 1);

    let mut rs = regles();
    rs.resources[0].one_per_spell = vec!["personne".into()];
    assert!(rs.problems().iter().any(|p| p.contains("unknown resource `personne`")), "{:?}", rs.problems());
}
