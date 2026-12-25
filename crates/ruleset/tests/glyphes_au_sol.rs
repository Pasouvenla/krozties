//! Les glyphes et ce qu'un sort sans ligne pose en zone : ce que le chargement en refuse, et
//! ce que la donnée en dit.

use dofus_ruleset::{
    arbre::Arbre, snapshot::Snapshot, AreaDef, Autour, Condition, DamageModifier, Effect, PoseAuSol, ResourceDef,
    Ruleset, Scope, SpellDef, StateTrigger, Sur,
};

const CLASSES: [(&str, u32); 20] = [
    ("feca", 1),
    ("osamodas", 2),
    ("enutrof", 3),
    ("sram", 4),
    ("xelor", 5),
    ("ecaflip", 6),
    ("eniripsa", 7),
    ("iop", 8),
    ("cra", 9),
    ("sadida", 10),
    ("sacrieur", 11),
    ("pandawa", 12),
    ("roublard", 13),
    ("zobal", 14),
    ("steamer", 15),
    ("eliotrope", 16),
    ("huppermage", 17),
    ("ouginak", 18),
    ("forgelance", 20),
    ("bellaphone", 21),
];

const RACINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn charger(classe: &str) -> Ruleset {
    Ruleset::load(format!("{RACINE}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"))
}

fn sort<'r>(rs: &'r mut Ruleset, id: &str) -> &'r mut SpellDef {
    rs.spells.iter_mut().find(|s| s.id == id).unwrap_or_else(|| panic!("aucun sort {id}"))
}

fn compteur<'r>(rs: &'r mut Ruleset, id: &str) -> &'r mut ResourceDef {
    rs.resources.iter_mut().find(|r| r.id == id).unwrap_or_else(|| panic!("aucun compteur {id}"))
}

/// Le gain de ce compteur par ce sort.
fn gain<'r>(rs: &'r mut Ruleset, id: &str, compteur: &str) -> &'r mut Effect {
    let mut effets = sort(rs, id).effects.iter_mut();
    effets.find(|e| matches!(e, Effect::Gain { resource, .. } if resource == compteur)).unwrap()
}

/// Ces règles se chargent, et cette faute s'y voit.
fn refuse(rs: &Ruleset, motif: &str, faute: impl FnOnce(&mut Ruleset)) {
    assert_eq!(rs.problems(), Vec::<String>::new());
    let mut rs = rs.clone();
    faute(&mut rs);
    let problemes = rs.problems();
    assert!(problemes.iter().any(|p| p.contains(motif)), "« {motif} » attendu, {problemes:?}");
}

/// Un glyphe est là ou n'y est pas, un temps, et n'est sur personne.
#[test]
fn un_glyphe_n_est_porte_par_personne() {
    let rs = charger("feca");
    let glyphe = |rs: &mut Ruleset, faute: fn(&mut ResourceDef)| faute(compteur(rs, "glyphe_vallee"));
    let formes: [fn(&mut ResourceDef); 4] =
        [|r| r.scope = Scope::Caster, |r| r.max = 2, |r| r.default = 1, |r| r.duration = None];
    for faute in formes {
        refuse(&rs, "un état de cible, de 0 à 1, avec une durée", |rs| glyphe(rs, faute));
    }
    let declencheurs: [fn(&mut ResourceDef); 2] = [
        |r| r.while_present.clear(),
        |r| r.while_present[0].trigger = StateTrigger::PushDamage { spends: 1 },
    ];
    for faute in declencheurs {
        refuse(&rs, "il frappe au début du tour ou quand un sort le déclenche", |rs| glyphe(rs, faute));
    }
    let portes: [fn(&mut ResourceDef); 6] = [
        |r| r.capped_by_targets = true,
        |r| r.game_states = vec![1],
        |r| r.modifies_damage = vec![DamageModifier::MinimumRolls],
        |r| r.while_present[0].lines[0].par_porteur = true,
        |r| r.while_present[0].lines[0].autour = Some(Autour::Cible),
        |r| r.while_present[0].lines[0].repeats_per = vec!["glyphe_prairie".into()],
    ];
    for faute in portes {
        refuse(&rs, "aucun ennemi ne le porte", |rs| glyphe(rs, faute));
    }
}

/// Un sort pose son glyphe à coup sûr, et rien d'autre ne l'ôte ni ne le compte.
#[test]
fn un_glyphe_ne_fait_que_se_poser() {
    let rs = charger("feca");
    let motif = "ne peut que poser le glyphe `glyphe_paturage`, sans condition";
    let sous_condition: [fn(&mut Effect); 4] = [
        |e| {
            let Effect::Gain { requires, .. } = e else { unreachable!() };
            *requires = Some(Condition::CasterHas { resource: "sur_le_glyphe_aura".into() });
        },
        |e| {
            let Effect::Gain { on_critical, .. } = e else { unreachable!() };
            *on_critical = true;
        },
        |e| {
            let Effect::Gain { sur, .. } = e else { unreachable!() };
            *sur = Some(Sur::Autres);
        },
        |e| {
            let Effect::Gain { resource, .. } = e else { unreachable!() };
            *e = Effect::Consume { resource: resource.clone(), amount: 1, requires: None, sur: None };
        },
    ];
    for faute in sous_condition {
        refuse(&rs, motif, |rs| faute(gain(rs, "paturage", "glyphe_paturage")));
    }
    refuse(&rs, motif, |rs| {
        let pose = gain(rs, "paturage", "glyphe_paturage").clone();
        sort(rs, "refuge").trap_effects.push(pose);
    });
}

/// Ce qu'un glyphe donne va au lanceur, et vient d'un sort qui en pose un.
#[test]
fn seul_un_glyphe_donne_du_glyphe() {
    let rs = charger("feca");
    let faute = |rs: &mut Ruleset| {
        sort(rs, "paturage").effects.retain(|e| !e.resources().contains(&"glyphe_paturage"));
    };
    refuse(&rs, "spell `paturage` ne pose aucun glyphe qui donne `aura_paturage` au lanceur", faute);
    refuse(&rs, "ne pose aucun glyphe qui donne `glyphe_refuge` au lanceur", |rs| {
        let Effect::Gain { du_glyphe, .. } = gain(rs, "refuge", "glyphe_refuge") else { unreachable!() };
        *du_glyphe = true;
    });
}

/// L'`area` d'un sort ne dit que qui reçoit les états qu'il pose sans frapper.
#[test]
fn la_zone_d_un_sort_est_celle_de_ses_etats() {
    let iop = charger("iop");
    let zone = iop.spells.iter().find(|s| s.id == "bond").unwrap().area;
    assert!(zone.is_some());
    refuse(&iop, "spell `pression` porte une `area`", |rs| sort(rs, "pression").area = zone);
    refuse(&iop, "spell `bond` porte une `area`", |rs| sort(rs, "bond").effects.clear());
}

/// Des étiquettes sous condition supposent des étiquettes, et un compteur connu.
#[test]
fn une_etiquette_sous_condition_se_lit() {
    let feca = charger("feca");
    let motif = "spell `mise_en_garde` porte un `tags_require`";
    refuse(&feca, motif, |rs| sort(rs, "mise_en_garde").tags.clear());
    refuse(&feca, motif, |rs| {
        sort(rs, "mise_en_garde").tags_require = Some(Condition::CasterHas { resource: "rien_de_tel".into() });
    });
}

/// Un dégât, tous éléments compris, volé ou non.
fn frappe(effet: u32) -> bool {
    (91..=100).contains(&effet) || matches!(effet, 2822 | 2832)
}

/// Tout sort qui pose un glyphe qui frappe le dit dans ses règles, et lui seul : 401 au début
/// du tour, 402 à la fin.
#[test]
fn chaque_glyphe_qui_frappe_est_au_sol() {
    let mut vus = 0;
    for (classe, breed) in CLASSES {
        let rs = charger(classe);
        let arbre = Arbre::load(format!("{RACINE}/data/arbres/breed-{breed}.json")).unwrap();
        let qui_frappe = |id: i32, grade: i32| {
            let lance = |s: &&dofus_ruleset::arbre::SousSort| (s.id as i32, i32::from(s.grade)) == (id, grade);
            arbre.subspells.iter().find(lance).is_some_and(|s| s.real_effects.iter().any(|e| frappe(e.id)))
        };
        for s in &rs.spells {
            let Some(source) = s.dofusdb_id else { continue };
            let atteints = arbre.atteints(source);
            let poses = atteints.iter().filter(|a| matches!(a.effet.id, 401 | 402));
            let du_jeu = poses.filter(|a| qui_frappe(a.effet.dice_num.unwrap_or(0), a.effet.dice_side.unwrap_or(0))).count();
            let au_sol = |id: &&str| rs.resource(id).is_some_and(|r| r.au_sol.is_some());
            let des_regles = s.effects.iter().flat_map(Effect::resources).filter(au_sol).count();
            assert_eq!(des_regles, du_jeu, "{classe}, `{}` : glyphes qui frappent", s.id);
            vus += des_regles;
        }
    }
    assert_eq!(vus, 9, "neuf glyphes attendus");
}

/// Contre un ennemi, le glyphe de la Vigie se pose sous le lanceur ; les autres se posent où
/// l'on vise.
#[test]
fn seule_la_vigie_se_pose_sous_le_lanceur() {
    let rs = charger("feca");
    let sous_lui = rs.resources.iter().filter(|r| r.au_sol == Some(PoseAuSol::LanceurSiEnnemi));
    assert_eq!(sous_lui.map(|r| r.id.as_str()).collect::<Vec<_>>(), ["glyphe_vigie"]);
}

/// Un sort sans ligne qui pose en zone un état d'ennemi (950) ou des dommages subis en plus
/// (1163) porte la zone de sa fiche, et un sort qui n'en pose que sur la case visée n'en porte
/// pas.
#[test]
fn un_etat_pose_en_zone_a_celle_de_la_fiche() {
    let mut vus = Vec::new();
    for (classe, breed) in CLASSES {
        let rs = charger(classe);
        let fiche = Snapshot::load(format!("{RACINE}/data/snapshots/breed-{breed}.json")).unwrap();
        for s in rs.spells.iter().filter(|s| s.lines.is_empty() && s.modes.is_empty()) {
            let d_ennemi = |id: &str| rs.resource(id).is_some_and(|r| r.scope == Scope::Target && r.au_sol.is_none());
            if !s.effects.iter().any(|e| matches!(e, Effect::Gain { resource, .. } if d_ennemi(resource))) {
                continue;
            }
            let Some(niveau) = fiche.spells.iter().find(|f| Some(f.id) == s.dofusdb_id).and_then(|f| f.levels.last())
            else {
                continue;
            };
            let pose = niveau.other_effects.iter().filter(|e| matches!(e.id, 950 | 1163));
            let zones: Vec<AreaDef> = pose
                .filter(|e| e.target.as_deref() == Some("A"))
                .filter_map(|e| e.zone)
                .filter(|z| z.cells != Some(1))
                .map(|z| AreaDef {
                    shape: z.shape,
                    size: z.size,
                    size2: z.size2,
                    max_targets: z.cells,
                    falloff_percent: z.falloff_percent,
                    falloff_steps: z.falloff_steps,
                })
                .collect();
            assert_eq!(s.area, zones.first().copied(), "{classe}, `{}` : {zones:?}", s.id);
            if s.area.is_some() {
                vus.push(s.id.clone());
            }
        }
    }
    assert_eq!(vus, ["bond", "miasmes"]);
}
