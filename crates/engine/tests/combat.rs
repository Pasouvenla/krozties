//! Le combat joué geste par geste contre la rotation : mêmes sorts, même
//! ennemi, mêmes dégâts, tour par tour.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Ennemi};
use dofus_engine::*;
use dofus_grid::tir::{tir, Contraintes};
use dofus_ruleset::{snapshot::Snapshot, Aim, Ruleset, SpellDef};

const CLASSES: &[(&str, u32)] = &[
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

const LANCEUR: Case = Case::new(-6, 0);

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let snap = Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
    rs.merge_snapshot(&snap);
    rs
}

fn build(deck: Vec<String>) -> Build {
    Build {
        name: "banc".into(),
        profile: DamageProfile {
            level: 200,
            power: 170,
            flat_crit_damage: 30,
            elements: [ElementStats {
                characteristic: 630,
                flat_damage: 56,
            }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 20,
        modifiers: vec![BuildModifier {
            id: "impairs".into(),
            percent: 120,
            when: When::OddTurns,
        }],
        deck,
    }
}

fn scenario(horizon: u8, placement: Option<Placement>) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        horizon,
        etalement: 0,
        placement,
        pm_depenses: 0,
        etats_declares: vec![],
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    }
}

fn ennemi(case: Case) -> Ennemi {
    Ennemi {
        case,
        resistance: Resistance::NONE,
        present: true,
    }
}

/// La case d'où ce sort touche le mieux un ennemi à l'origine : la sienne, ou la
/// plus proche quand la zone laisse son centre libre.
fn visee(def: &SpellDef) -> Case {
    let origine = Case::new(0, 0);
    if def.on_self {
        return LANCEUR;
    }
    let mut cases: Vec<Case> = (-8..=8)
        .flat_map(|x| (-8..=8).map(move |y| Case::new(x, y)))
        .filter(|c| def.aim != Some(Aim::EmptyCell) || *c != origine)
        .collect();
    cases.sort_by_key(|c| (origine.distance(*c), c.x, c.y));
    let valeur = |c: Case| -> u32 {
        def.lines
            .iter()
            .map(|l| match &l.area {
                None => u32::from(c == origine) * 100,
                Some(a) => tir(
                    a.shape,
                    u16::from(a.size.unwrap_or(0)),
                    u16::from(a.size2),
                    LANCEUR,
                    c,
                    &[origine],
                    Contraintes::libre(0, u16::MAX),
                )
                .map_or(0, |t| {
                    t.touches.first().map_or(0, |x| {
                        100 - u32::from(x.eloignement).min(u32::from(a.falloff_steps)) * u32::from(a.falloff_percent)
                    })
                }),
            })
            .sum()
    };
    let mut meilleure = cases[0];
    for c in &cases {
        if valeur(*c) > valeur(meilleure) {
            meilleure = *c;
        }
    }
    meilleure
}

/// Chaque classe, par paquets de sorts : la meilleure rotation de trois tours,
/// rejouée geste par geste sur un ennemi, donne les mêmes dégâts à chaque tour.
#[test]
fn la_rotation_rejouee_geste_par_geste_donne_les_memes_degats() {
    let mut vus = 0;
    let mut ecarts = Vec::new();
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        let ids: Vec<String> = rs.spells.iter().map(|s| s.id.clone()).collect();
        for paquet in ids.chunks(9) {
            let deck = paquet.to_vec();
            let placement = Placement {
                lanceur: LANCEUR,
                visee: Case::new(0, 0),
                ennemis: vec![Case::new(0, 0)],
                visees: rs
                    .spells
                    .iter()
                    .filter(|s| deck.contains(&s.id))
                    .map(|s| (s.id.clone(), visee(s)))
                    .collect(),
                poussees: Default::default(),
            };
            let visees = placement.visees.clone();
            let Ok(moteur) = Engine::new(&rs, build(deck.clone()), scenario(3, Some(placement))) else {
                continue;
            };
            let solution = moteur.solve();
            let mut combat =
                Combat::new(&rs, build(deck), scenario(3, None), LANCEUR, vec![ennemi(Case::new(0, 0))]).unwrap();
            for tour in &solution.turns {
                let ouverture = combat.debut_de_tour().unwrap();
                let recu: i64 = ouverture.iter().map(|c| c.degats.0).sum();
                if recu != tour.opening_damage.0 {
                    ecarts.push(format!(
                        "{classe}, ouverture du tour {} : {} contre {} ({:?})",
                        tour.turn,
                        recu as f64 / 1e4,
                        tour.opening_damage.as_f64(),
                        tour.opening_sources
                    ));
                }
                for cast in &tour.casts {
                    let sur_soi = combat.sorts().iter().any(|s| s.name.fr == cast.spell && s.on_self);
                    let case = if sur_soi { LANCEUR } else { visees[&cast.id] };
                    match combat.lancer(&cast.spell, case, &[]) {
                        Err(refus) => ecarts.push(format!("{classe}, tour {}, {} : {refus:?}", tour.turn, cast.spell)),
                        Ok(bilan) => {
                            let recu: i64 = bilan.coups.iter().map(|c| c.degats.0).sum();
                            if recu != cast.damage.0 || bilan.pa != cast.ap_left || bilan.cout != cast.ap_cost {
                                ecarts.push(format!(
                                    "{classe}, tour {}, {} : {} dégâts et {} PA contre {} et {} ({:?})",
                                    tour.turn,
                                    cast.spell,
                                    recu as f64 / 1e4,
                                    bilan.pa,
                                    cast.damage.as_f64(),
                                    cast.ap_left,
                                    cast.notes
                                ));
                            }
                        }
                    }
                    vus += 1;
                }
                combat.fin_de_tour().unwrap();
            }
        }
    }
    assert!(ecarts.is_empty(), "{} écarts sur {vus} lancers :\n{}", ecarts.len(), ecarts.join("\n"));
    assert!(vus > 400, "{vus} lancers seulement");
}
