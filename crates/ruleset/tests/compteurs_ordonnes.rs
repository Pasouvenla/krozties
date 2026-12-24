//! Un compteur déclaré ordonné laisse la recherche écarter un état sans jouer sa suite.
//! Le chargement refuse la déclaration que la règle elle-même dément.

use dofus_ruleset::{
    ApBonus, AtCap, Condition, CostIncrease, Critere, Effect, ModeDef, Monotone, ResourceDef, Ruleset, SpellDef, Surplus,
};

/// Le compteur que chaque cas abîme : croissant, posé pour deux tours par son sort.
const SUJET: &str = "puissance";

fn iop() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    Ruleset::load(format!("{racine}/data/rulesets/iop.yaml")).unwrap_or_else(|e| panic!("{e}"))
}

fn compteur<'a>(rs: &'a mut Ruleset, id: &str) -> &'a mut ResourceDef {
    rs.resources.iter_mut().find(|r| r.id == id).unwrap()
}

fn sort<'a>(rs: &'a mut Ruleset, id: &str) -> &'a mut SpellDef {
    rs.spells.iter_mut().find(|s| s.id == id).unwrap()
}

fn effets_du_sort(rs: &mut Ruleset) -> &mut Vec<Effect> {
    &mut sort(rs, SUJET).effects
}

/// Une autre façon de lancer un sort, sous cette condition.
fn facon(ecrite: &str) -> ModeDef {
    serde_json::from_str(&format!(r#"{{"name": {{"fr": "", "en": ""}}, "effects": [], {ecrite}}}"#)).unwrap()
}

fn refuse(rs: &Ruleset, raison: &str) -> bool {
    rs.problems().iter().any(|p| p.contains(SUJET) && p.ends_with(raison))
}

/// Le gain du compteur se refuse à son plafond, et donne ces PA quand il passe.
fn refuser_au_plafond(rs: &mut Ruleset, pa: Option<ApBonus>) {
    for e in effets_du_sort(rs) {
        if let Effect::Gain { at_cap, ap_bonus, .. } = e {
            (*at_cap, *ap_bonus) = (AtCap::Skip, pa.clone());
        }
    }
}

#[test]
fn une_declaration_que_la_regle_dement_se_refuse() {
    let sujet = || Some(SUJET.to_string());
    let cas: Vec<(&str, Box<dyn Fn(&mut Ruleset)>)> = vec![
        ("starts over past its maximum", Box::new(|rs| compteur(rs, SUJET).cyclique = true)),
        (
            "gives something when it ends",
            Box::new(|rs| compteur(rs, SUJET).duration.as_mut().unwrap().then_gain = Some("destin".into())),
        ),
        (
            "gives something when it ends",
            Box::new(|rs| compteur(rs, SUJET).duration.as_mut().unwrap().then_reset_cooldowns = vec!["bond".into()]),
        ),
        ("rises without renewing its duration", Box::new(|rs| compteur(rs, SUJET).gain_per_turn = Some(1))),
        ("rises without renewing its duration", Box::new(|rs| compteur(rs, SUJET).gain_at_turn_end = Some(1))),
        ("rises without renewing its duration", Box::new(move |rs| compteur(rs, "destin").shifts_into = sujet())),
        ("rises without renewing its duration", Box::new(move |rs| compteur(rs, "destin").ages_in = sujet())),
        ("has a duration to outlast", Box::new(|rs| compteur(rs, SUJET).monotone = Monotone::Decreasing)),
        (
            "drains another as it ends",
            Box::new(|rs| {
                compteur(rs, SUJET).shifts_into = Some("destin".into());
                compteur(rs, "destin").drains = Some("elan_divin".into());
            }),
        ),
        ("costs another its stacks", Box::new(move |rs| compteur(rs, "destin").reset_at_turn_start_while = sujet())),
        ("costs another its stacks", Box::new(move |rs| compteur(rs, "destin").lose_at_turn_start_while = sujet())),
        (
            "is switched off by casting again",
            Box::new(|rs| effets_du_sort(rs).push(Effect::Toggle { resource: SUJET.into() })),
        ),
        ("refuses at its maximum a gain that brings more", Box::new(|rs| refuser_au_plafond(rs, None))),
        (
            "refuses at its maximum a gain that brings more",
            Box::new(|rs| {
                compteur(rs, SUJET).duration = None;
                refuser_au_plafond(rs, Some(ApBonus { amount: 1, once_per_spell_per_turn: false }));
            }),
        ),
    ];
    for (raison, abimer) in cas {
        let mut rs = iop();
        abimer(&mut rs);
        assert!(refuse(&rs, raison), "« {raison} » attendu : {:?}", rs.problems());
        // Sans ordre déclaré, la même règle passe.
        compteur(&mut rs, SUJET).monotone = Monotone::None;
        assert!(!refuse(&rs, raison), "{:?}", rs.problems());
    }
}

const EN_MONTANT: &str = "keeps a spell from being cast as it rises";
const EN_DESCENDANT: &str = "keeps a spell from being cast as it falls";

/// Un compteur qui ferme un sort, ou le renchérit, dans le sens qu'on dit bon ferait écarter
/// l'état d'où ce sort partait encore.
#[test]
fn un_compteur_ne_ferme_pas_un_sort_dans_le_sens_qu_on_dit_bon() {
    let sujet = || Some(SUJET.to_string());
    let clause = |ecrite: &str| -> Condition {
        serde_json::from_str(&ecrite.replace("SUJET", &format!(r#""resource": "{SUJET}""#))).unwrap()
    };
    let exige = |c: Condition| -> Box<dyn Fn(&mut Ruleset)> {
        Box::new(move |rs| sort(rs, "bond").requires = Some(c.clone()))
    };
    let critere = |a_zero: bool, present: bool| -> Box<dyn Fn(&mut Ruleset)> {
        Box::new(move |rs| {
            let r = compteur(rs, SUJET);
            *(if a_zero { &mut r.game_states_when_zero } else { &mut r.game_states }) = vec![42];
            sort(rs, "bond").cast_criterion = Some(Critere::Et(vec![Critere::Etat { etat: 42, present }]));
        })
    };
    let depasser = |resource: &'static str, than: &'static str| -> Box<dyn Fn(&mut Ruleset)> {
        Box::new(move |rs| {
            sort(rs, "bond").requires_more_than = Some(Surplus { resource: resource.into(), than: than.into() })
        })
    };
    let mode = |ecrit: String| -> Box<dyn Fn(&mut Ruleset)> {
        Box::new(move |rs| sort(rs, "bond").modes.push(facon(&ecrit)))
    };
    let au_plus = clause(r#"{"kind": "at_most", SUJET, "amount": 0}"#);
    let au_moins = clause(r#"{"kind": "at_least", "scope": "caster", SUJET, "amount": 1}"#);
    let avec = |c: &Condition| Condition::All { all: vec![Condition::CasterHas { resource: "destin".into() }, c.clone()] };
    // Ce qui abîme la règle, puis si c'est en montant et si c'est en descendant.
    let cas: Vec<(&str, Box<dyn Fn(&mut Ruleset)>, bool, bool)> = vec![
        ("interdit", Box::new(move |rs| sort(rs, "bond").blocked_by = sujet()), true, false),
        ("interdit plein", Box::new(move |rs| sort(rs, "bond").blocked_at_max = sujet()), true, false),
        ("à dépasser", depasser("destin", SUJET), true, false),
        ("à dépasser d'un autre", depasser(SUJET, "destin"), false, true),
        ("à zéro", exige(clause(r#"{"kind": "exactly", SUJET, "amount": 0}"#)), true, false),
        ("à un", exige(clause(r#"{"kind": "exactly", SUJET, "amount": 1}"#)), true, true),
        ("au plus", exige(au_plus.clone()), true, false),
        ("au moins", exige(au_moins.clone()), false, true),
        ("absent", exige(Condition::NoneOf { none_of: vec![SUJET.into()] }), true, false),
        ("sur le lanceur", exige(clause(r#"{"kind": "caster_has", SUJET}"#)), false, true),
        ("sur la cible", exige(clause(r#"{"kind": "target_has", SUJET}"#)), false, true),
        ("au plus, avec un autre", exige(avec(&au_plus)), true, false),
        ("au moins, avec un autre", exige(avec(&au_moins)), false, true),
        (
            "plus cher",
            Box::new(|rs| {
                sort(rs, "bond").ap_cost.increased_by =
                    Some(CostIncrease { resource: SUJET.into(), per_stack: 1, ceiling: 1 })
            }),
            true,
            false,
        ),
        (
            "moins cher",
            Box::new(|rs| {
                let baisse = format!(r#"{{"resource": "{SUJET}"}}"#);
                sort(rs, "bond").ap_cost.reduced_by = Some(serde_json::from_str(&baisse).unwrap())
            }),
            false,
            true,
        ),
        (
            "lancers en plus",
            Box::new(|rs| {
                let lancers = format!(r#"{{"resource": "{SUJET}"}}"#);
                sort(rs, "bond").extra_casts = Some(serde_json::from_str(&lancers).unwrap())
            }),
            false,
            true,
        ),
        ("sans son état", critere(false, false), true, false),
        ("avec son état", critere(false, true), false, true),
        ("sans l'état qu'il a à zéro", critere(true, false), false, true),
        ("avec l'état qu'il a à zéro", critere(true, true), true, false),
        ("une façon interdite", mode(format!(r#""blocked_by": "{SUJET}""#)), true, false),
        (
            "une façon qui l'exige",
            mode(format!(r#""requires": {{"kind": "caster_has", "resource": "{SUJET}"}}"#)),
            false,
            true,
        ),
        // Son propre sort, une fois l'état fini, manquerait aussi.
        ("son sort", Box::new(move |rs| sort(rs, SUJET).blocked_by = sujet()), true, false),
    ];
    for (nom, abimer, en_montant, en_descendant) in cas {
        for (ordre, raison, attendu) in [
            (Monotone::Increasing, EN_MONTANT, en_montant),
            (Monotone::Decreasing, EN_DESCENDANT, en_descendant),
            (Monotone::None, EN_MONTANT, false),
            (Monotone::None, EN_DESCENDANT, false),
        ] {
            let mut rs = iop();
            compteur(&mut rs, SUJET).monotone = ordre;
            assert!(!refuse(&rs, raison), "{:?}", rs.problems());
            abimer(&mut rs);
            assert_eq!(refuse(&rs, raison), attendu, "{nom}, {ordre:?} : {:?}", rs.problems());
        }
    }
}

/// Un sort qui ne fait que poser un état sans fin n'a plus rien à donner une fois l'état posé.
/// Un sort qui frappe aussi y perd ses dégâts. Et une façon fermée ne coûte rien quand une autre
/// s'ouvre à mesure.
#[test]
fn un_sort_qui_n_y_perd_rien_ne_dement_pas_l_ordre() {
    let mut rs = iop();
    compteur(&mut rs, SUJET).duration = None;
    sort(&mut rs, SUJET).blocked_by = Some(SUJET.into());
    assert!(!refuse(&rs, EN_MONTANT), "{:?}", rs.problems());
    sort(&mut rs, SUJET).lines = sort(&mut rs, "epee_divine").lines.clone();
    assert!(refuse(&rs, EN_MONTANT));

    let mut rs = iop();
    sort(&mut rs, "bond").blocked_at_max = Some(SUJET.into());
    assert!(refuse(&rs, EN_MONTANT));
    sort(&mut rs, "bond")
        .modes
        .push(facon(&format!(r#""requires_more_than": {{"resource": "{SUJET}", "than": "destin"}}"#)));
    assert!(!refuse(&rs, EN_MONTANT), "{:?}", rs.problems());
}
