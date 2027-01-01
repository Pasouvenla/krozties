//! Un compteur dont chaque cumul tient sa propre durée ne connaît que des cumuls venus d'un
//! lancer. Le chargement refuse ce qui en donnerait ou en retirerait autrement.

use dofus_ruleset::{AtCap, DurationDef, Effect, ModeDef, OnExpire, Refresh, ResourceDef, Ruleset, SpellDef};

/// Le compteur que chaque cas abîme, le sort qui le monte, et un autre compteur.
const SUJET: &str = "fletrissement_cumul";
const SORT: &str = "fletrissement";
const AUTRE: &str = "glas_stacks";

fn xelor() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    Ruleset::load(format!("{racine}/data/rulesets/xelor.yaml")).unwrap_or_else(|e| panic!("{e}"))
}

fn compteur<'a>(rs: &'a mut Ruleset, id: &str) -> &'a mut ResourceDef {
    rs.resources.iter_mut().find(|r| r.id == id).unwrap()
}

fn sujet(rs: &mut Ruleset) -> &mut ResourceDef {
    compteur(rs, SUJET)
}

fn duree(rs: &mut Ruleset) -> &mut DurationDef {
    sujet(rs).duration.as_mut().unwrap()
}

fn sort(rs: &mut Ruleset) -> &mut SpellDef {
    rs.spells.iter_mut().find(|s| s.id == SORT).unwrap()
}

fn effet(ecrit: &str) -> Effect {
    serde_json::from_str(&ecrit.replace("SUJET", SUJET)).unwrap()
}

/// Le gain du compteur par son sort, changé.
fn gain(rs: &mut Ruleset, changer: impl Fn(&mut AtCap, &mut bool)) {
    for e in &mut sort(rs).effects {
        if let Effect::Gain { resource, at_cap, up_to_zone, .. } = e {
            if resource == SUJET {
                changer(at_cap, up_to_zone);
            }
        }
    }
}

#[test]
fn ce_qui_donne_ou_retire_des_cumuls_sans_lancer_se_refuse() {
    let id = || Some(SUJET.to_string());
    let autre = || Some(AUTRE.to_string());
    type Cas = (&'static str, Vec<Box<dyn Fn(&mut Ruleset)>>);
    let ajouter = |ecrit: &'static str| -> Box<dyn Fn(&mut Ruleset)> {
        Box::new(move |rs| sort(rs).effects.push(effet(ecrit)))
    };
    let detente = |ecrite: &'static str| -> Box<dyn Fn(&mut Ruleset)> {
        Box::new(move |rs| sujet(rs).while_present.push(serde_json::from_str(ecrite).unwrap()))
    };
    let cas: Vec<Cas> = vec![
        (
            "has too many stacks or turns to follow",
            vec![
                Box::new(|rs| (sujet(rs).max, duree(rs).turns) = (16, 1)),
                Box::new(|rs| duree(rs).turns = 4),
                Box::new(|rs| (sujet(rs).max, duree(rs).turns) = (7, 3)),
            ],
        ),
        (
            "holds stacks that no cast gave",
            vec![
                Box::new(|rs| sujet(rs).default = 1),
                Box::new(|rs| sujet(rs).declared_by_player = true),
                Box::new(|rs| sujet(rs).cyclique = true),
            ],
        ),
        ("has a maximum that follows the targets", vec![Box::new(|rs| sujet(rs).capped_by_targets = true)]),
        (
            "rises without a cast",
            vec![
                Box::new(|rs| sujet(rs).gain_per_turn = Some(1)),
                Box::new(|rs| sujet(rs).gain_at_turn_end = Some(1)),
                Box::new(move |rs| sujet(rs).copies_at_turn_end = autre()),
                Box::new(|rs| sujet(rs).gain_per_trap = Some(1)),
                Box::new(|rs| sort(rs).trap_effects.push(effet(r#"{"effect": "gain", "resource": "SUJET"}"#))),
            ],
        ),
        (
            "does more than leave when it ends",
            vec![
                Box::new(|rs| duree(rs).on_expire = OnExpire::DecrementOne),
                Box::new(move |rs| duree(rs).then_gain = autre()),
                Box::new(|rs| duree(rs).then_reset_cooldowns = vec![SORT.into()]),
            ],
        ),
        (
            "is tied to another counter from turn to turn",
            vec![
                Box::new(move |rs| sujet(rs).shifts_into = autre()),
                Box::new(move |rs| sujet(rs).drains = autre()),
                Box::new(move |rs| sujet(rs).ages_in = autre()),
                Box::new(move |rs| sujet(rs).reset_at_turn_start_while = autre()),
                Box::new(move |rs| sujet(rs).lose_at_turn_start_while = autre()),
                Box::new(move |rs| compteur(rs, AUTRE).shifts_into = id()),
                Box::new(move |rs| compteur(rs, AUTRE).drains = id()),
                Box::new(move |rs| compteur(rs, AUTRE).ages_in = id()),
                Box::new(move |rs| compteur(rs, AUTRE).reset_at_turn_start_while = id()),
                Box::new(move |rs| compteur(rs, AUTRE).lose_at_turn_start_while = id()),
                Box::new(move |rs| compteur(rs, "horloge").duration.as_mut().unwrap().then_gain = id()),
            ],
        ),
        (
            "gains or loses stacks otherwise than one cast at a time",
            vec![
                ajouter(r#"{"effect": "consume", "resource": "SUJET"}"#),
                ajouter(r#"{"effect": "toggle", "resource": "SUJET"}"#),
                ajouter(r#"{"effect": "schedule_gain", "resource": "SUJET", "amount": 1, "delay": 1}"#),
                ajouter(r#"{"effect": "consume_across", "resources": ["SUJET"], "amount": 1}"#),
                Box::new(|rs| gain(rs, |_, zone| *zone = true)),
                Box::new(|rs| gain(rs, |plein, _| *plein = AtCap::Skip)),
                detente(r#"{"trigger": "spell_tagged", "tag": "x", "lines": []}"#),
                detente(r#"{"trigger": "push_damage", "lines": []}"#),
                detente(r#"{"trigger": "trap_damage", "gains": 1, "lines": []}"#),
                Box::new(|rs| {
                    let mode: ModeDef = serde_json::from_str(
                        &r#"{"name": {"fr": "", "en": ""}, "effects": [{"effect": "consume", "resource": "SUJET"}]}"#
                            .replace("SUJET", SUJET),
                    )
                    .unwrap();
                    sort(rs).modes.push(mode);
                }),
            ],
        ),
    ];
    let refuse = |rs: &Ruleset, raison: &str| rs.problems().iter().any(|p| p.contains(SUJET) && p.ends_with(raison));
    for (raison, abimes) in cas {
        for (rang, abimer) in abimes.iter().enumerate() {
            let mut rs = xelor();
            assert_eq!(duree(&mut rs).refresh, Refresh::PerStack);
            assert_eq!(rs.problems(), Vec::<String>::new());
            abimer(&mut rs);
            assert!(refuse(&rs, raison), "« {raison} », {rang} : {:?}", rs.problems());
            // Les cumuls qui partent ensemble n'ont pas ces limites.
            duree(&mut rs).refresh = Refresh::OnApply;
            assert!(!refuse(&rs, raison), "« {raison} », {rang} : {:?}", rs.problems());
        }
    }
}

/// Une détente qui ne dépense rien laisse chaque cumul à sa durée.
#[test]
fn un_poison_ne_change_rien_aux_cumuls() {
    let mut rs = xelor();
    for ecrite in [
        r#"{"trigger": "turn_start", "lines": []}"#,
        r#"{"trigger": "push_damage", "spends": 0, "lines": []}"#,
        r#"{"trigger": "trap_damage", "lines": []}"#,
    ] {
        sujet(&mut rs).while_present.push(serde_json::from_str(ecrite).unwrap());
    }
    assert_eq!(rs.problems(), Vec::<String>::new());
}

/// Un compteur qui monte et qui s'use suit la durée de chaque lancer. Les autres partent d'un
/// bloc : leur valeur n'est pas un nombre de lancers.
#[test]
fn chaque_lancer_garde_sa_duree() {
    let d_un_bloc = [
        // Ce que le dernier lancer a donné.
        ("bellaphone", "inspiration_a"),
        ("bellaphone", "inspiration_b"),
        ("bellaphone", "ovation_ocre"),
        ("bellaphone", "ovation_pourpre"),
        ("bellaphone", "ovation_turquoise"),
        // Un par ennemi.
        ("eniripsa", "peintures"),
        // Ce qu'il reste à déclencher.
        ("enutrof", "eboulement"),
        ("enutrof", "monnaie_sonnante"),
        ("enutrof", "orpaillage"),
        // Tous du même lancer, un par ennemi.
        ("huppermage", "contribution_pa"),
        ("huppermage", "contribution_puissance"),
        // L'élément de la rune.
        ("huppermage", "rune"),
        // Tous pris dans le tour du lancer, que sa relance sépare du suivant.
        ("huppermage", "sublimation_air"),
        ("huppermage", "sublimation_eau"),
        ("huppermage", "sublimation_feu"),
        ("huppermage", "sublimation_terre"),
        // Un cran de moins par tour sans le lancer.
        ("iop", "fureur_enchainee"),
        // Le palier du poison.
        ("sram", "toxines"),
    ];
    let mut trouves = Vec::new();
    for fichier in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets")).unwrap() {
        let chemin = fichier.unwrap().path();
        let rs = Ruleset::load(&chemin).unwrap_or_else(|e| panic!("{e}"));
        let classe = chemin.file_stem().unwrap().to_str().unwrap().to_string();
        for r in rs.resources.iter().filter(|r| r.max > 1) {
            if r.duration.as_ref().is_some_and(|d| d.turns > 0 && d.refresh == Refresh::OnApply) {
                trouves.push((classe.clone(), r.id.clone()));
            }
        }
    }
    trouves.sort();
    let attendus: Vec<(String, String)> = d_un_bloc.map(|(classe, id)| (classe.into(), id.into())).to_vec();
    assert_eq!(trouves, attendus);
}
