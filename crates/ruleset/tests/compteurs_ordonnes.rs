//! Un compteur déclaré ordonné laisse la recherche écarter un état sans jouer sa suite.
//! Le chargement refuse la déclaration que la règle elle-même dément.

use dofus_ruleset::{ApBonus, AtCap, Effect, Monotone, ResourceDef, Ruleset};

/// Le compteur que chaque cas abîme : croissant, posé pour deux tours par son sort.
const SUJET: &str = "puissance";

fn iop() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    Ruleset::load(format!("{racine}/data/rulesets/iop.yaml")).unwrap_or_else(|e| panic!("{e}"))
}

fn compteur<'a>(rs: &'a mut Ruleset, id: &str) -> &'a mut ResourceDef {
    rs.resources.iter_mut().find(|r| r.id == id).unwrap()
}

fn effets_du_sort(rs: &mut Ruleset) -> &mut Vec<Effect> {
    &mut rs.spells.iter_mut().find(|s| s.id == SUJET).unwrap().effects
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
        let refus = |rs: &Ruleset| rs.problems().iter().any(|p| p.contains(SUJET) && p.ends_with(raison));
        assert!(refus(&rs), "« {raison} » attendu : {:?}", rs.problems());
        // Sans ordre déclaré, la même règle passe.
        compteur(&mut rs, SUJET).monotone = Monotone::None;
        assert!(!refus(&rs), "{:?}", rs.problems());
    }
}
