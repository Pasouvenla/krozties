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
        (
            "is copied by one that follows another order",
            Box::new(move |rs| compteur(rs, "precipitation_en_cours").copies_at_turn_end = sujet()),
        ),
        ("costs another its stacks", Box::new(move |rs| compteur(rs, "destin").reset_at_turn_start_while = sujet())),
        ("costs another its stacks", Box::new(move |rs| compteur(rs, "destin").lose_at_turn_start_while = sujet())),
        (
            "decides what another leaves",
            Box::new(move |rs| {
                compteur(rs, "precipitation_en_cours").duration.as_mut().unwrap().then_gain_while = sujet();
            }),
        ),
        (
            "is switched off by casting again",
            Box::new(|rs| effets_du_sort(rs).push(Effect::Toggle { resource: SUJET.into() })),
        ),
        ("refuses at its maximum a gain that brings more", Box::new(|rs| refuser_au_plafond(rs, None))),
        (
            "refuses at its maximum a gain that brings more",
            Box::new(|rs| {
                compteur(rs, SUJET).duration = None;
                refuser_au_plafond(rs, Some(ApBonus { amount: 1, once_per_spell_per_turn: false, per_target: false }));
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

/// Un compteur en copie un autre, qui existe et suit le même ordre ; pour plusieurs tours, il ne
/// dit que présent ou absent.
#[test]
fn une_copie_de_fin_de_tour_se_definit() {
    let dits = |abimer: &dyn Fn(&mut ResourceDef)| {
        let mut rs = iop();
        compteur(&mut rs, "destin").copies_at_turn_end = Some(SUJET.into());
        abimer(compteur(&mut rs, "destin"));
        rs.problems()
    };
    let duree = compteur(&mut iop(), SUJET).duration.clone();
    assert_eq!(dits(&|_| ()), Vec::<String>::new());
    assert_eq!(dits(&|r| r.copies_at_turn_end = Some("inconnu".into())), ["resource `destin` copies unknown resource `inconnu`"]);
    let pour_des_tours = |max: u8| dits(&|r| (r.duration, r.max) = (duree.clone(), max));
    assert_eq!(pour_des_tours(1), Vec::<String>::new());
    assert_eq!(pour_des_tours(2), ["resource `destin` copies `puissance` for more than a turn: its maximum must be 1"]);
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

/// Un compteur plein ne perd rien à refuser les PA que le tour lui a donnés en s'ouvrant,
/// quand le même lancer renouvelle sa durée.
#[test]
fn des_pa_donnes_a_l_ouverture_ne_dementent_pas_l_ordre() {
    let gain = |suite: &str| format!(r#"{{"effect": "gain", "resource": "{SUJET}"{suite}}}"#);
    let sous = |clauses: &str| format!(r#", "requires": {{"kind": "all", "all": [{clauses}]}}"#);
    let tenu = format!(r#"{{"kind": "caster_has", "resource": "{SUJET}"}}"#);
    let plein = |amount: u8| format!(r#"{{"kind": "at_least", "scope": "caster", "resource": "{SUJET}", "amount": {amount}}}"#);
    let (destin, elan) = (r#"{"kind": "caster_has", "resource": "destin"}"#, r#"{"kind": "caster_has", "resource": "elan_divin"}"#);
    // Un gain d'abord, un autre refusé au plafond et ses PA, ceux de l'ouverture, et si l'ordre tombe.
    let refus = |pa: u8, suite: &str| gain(&format!(r#", "at_cap": "skip", "ap_bonus": {{"amount": {pa}}}{suite}"#));
    let cas: Vec<(Option<String>, String, Option<u8>, bool)> = vec![
        (Some(gain("")), refus(2, ""), Some(2), false),
        (Some(gain("")), refus(1, ""), Some(2), false),
        (Some(gain("")), refus(2, ""), Some(1), true),
        (Some(gain("")), refus(1, ""), None, true),
        (None, refus(2, ""), Some(2), true),
        (Some(gain(&sous(&tenu))), refus(2, ""), Some(2), false),
        (Some(gain(&sous(&plein(1)))), refus(2, ""), Some(2), false),
        (Some(gain(&sous(&plein(2)))), refus(2, ""), Some(2), true),
        (Some(gain(&sous(&format!("{tenu}, {destin}")))), refus(2, &sous(destin)), Some(2), false),
        (Some(gain(&sous(&tenu))), refus(2, &sous(destin)), Some(2), false),
        (Some(gain(&sous(&format!("{tenu}, {destin}")))), refus(2, &sous(elan)), Some(2), true),
        (Some(gain(&sous(&format!("{tenu}, {destin}")))), refus(2, ""), Some(2), true),
        (Some(gain(r#", "in_aura": true"#)), refus(2, r#", "in_aura": true"#), Some(2), false),
        (Some(gain(r#", "in_aura": true"#)), refus(2, ""), Some(2), true),
        (Some(gain(r#", "on_critical": true"#)), refus(2, ""), Some(2), true),
        (Some(gain(r#", "on_push_damage": true"#)), refus(2, ""), Some(2), true),
        (Some(gain(r#", "up_to_zone": true"#)), refus(2, ""), Some(2), true),
        (Some(gain(r#", "per_target_cap": 2"#)), refus(2, ""), Some(2), true),
        (Some(gain(r#", "budget": "echos""#)), refus(2, ""), Some(2), true),
        (Some(gain(r#", "at_cap": "skip""#)), refus(2, ""), Some(2), true),
        (Some(gain("").replace(SUJET, "destin")), refus(2, ""), Some(2), true),
    ];
    for (avant, refuse_au_plafond, a_l_ouverture, attendu) in cas {
        for dans_un_mode in [false, true] {
            let mut rs = iop();
            compteur(&mut rs, SUJET).grants_ap = a_l_ouverture;
            let effets: Vec<Effect> =
                avant.iter().chain([&refuse_au_plafond]).map(|e| serde_json::from_str(e).unwrap()).collect();
            if dans_un_mode {
                sort(&mut rs, SUJET).modes = vec![ModeDef { effects: effets, ..facon(r#""lines": []"#) }];
                effets_du_sort(&mut rs).clear();
            } else {
                *effets_du_sort(&mut rs) = effets;
            }
            let dit = refuse(&rs, "refuses at its maximum a gain that brings more");
            assert_eq!(dit, attendu, "{avant:?} puis {refuse_au_plafond}, {a_l_ouverture:?} : {:?}", rs.problems());
        }
    }
    // Le gain qui renouvelle vient juste avant : rien n'a changé entre les deux.
    for effets in [
        [refus(2, ""), gain(""), gain("").replace(SUJET, "destin")],
        [gain(""), gain("").replace(SUJET, "destin"), refus(2, "")],
    ] {
        let mut rs = iop();
        compteur(&mut rs, SUJET).grants_ap = Some(2);
        *effets_du_sort(&mut rs) = effets.iter().map(|e| serde_json::from_str(e).unwrap()).collect();
        assert!(refuse(&rs, "refuses at its maximum a gain that brings more"), "{effets:?}");
    }
    // Sans durée, il n'y a que les PA à perdre.
    let mut rs = iop();
    compteur(&mut rs, SUJET).duration = None;
    compteur(&mut rs, SUJET).grants_ap = Some(1);
    refuser_au_plafond(&mut rs, Some(ApBonus { amount: 1, once_per_spell_per_turn: false, per_target: false }));
    assert!(!refuse(&rs, "refuses at its maximum a gain that brings more"), "{:?}", rs.problems());
}

/// Un sort qui reprend, en l'ôtant, ce que le compteur a donné à l'ouverture du tour ne coûte
/// rien de plus.
#[test]
fn reprendre_les_pa_donnes_a_l_ouverture_ne_dement_pas_l_ordre() {
    let oter = |requires: Option<Condition>| Effect::Reset { resource: SUJET.into(), requires };
    let sous_destin = Some(Condition::CasterHas { resource: "destin".into() });
    for (surcout, a_l_ouverture, effet, attendu) in [
        (2, Some(2), Some(oter(None)), false),
        (1, Some(2), Some(oter(None)), false),
        (2, Some(1), Some(oter(None)), true),
        (1, None, Some(oter(None)), true),
        (2, Some(2), None, true),
        (2, Some(2), Some(oter(sous_destin)), true),
        (2, Some(2), Some(Effect::Reset { resource: "destin".into(), requires: None }), true),
    ] {
        let mut rs = iop();
        compteur(&mut rs, SUJET).grants_ap = a_l_ouverture;
        let cher = sort(&mut rs, "bond");
        cher.ap_cost.increased_by = Some(CostIncrease { resource: SUJET.into(), per_stack: surcout, ceiling: surcout });
        cher.effects.extend(effet.clone());
        assert_eq!(refuse(&rs, EN_MONTANT), attendu, "{surcout}, {a_l_ouverture:?}, {effet:?}");
        // Toutes les façons de le lancer doivent l'ôter.
        sort(&mut rs, "bond").modes = vec![facon(r#""lines": []"#)];
        assert!(refuse(&rs, EN_MONTANT));
    }
}
