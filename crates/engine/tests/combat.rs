//! Le combat joué geste par geste contre la rotation : mêmes sorts, même
//! ennemi, mêmes dégâts, tour par tour.

use std::collections::hash_map::{Entry, HashMap};
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};

use dofus_damage::{DamageProfile, ElementStats, Resistance, SCALE};
use dofus_engine::combat::{Atteinte, Butee, Combat, Coup, Ennemi, Origine, Refus};
use dofus_engine::*;
use dofus_grid::tir::{tir, Contraintes};
use dofus_ruleset::{snapshot::Snapshot, Aim, Effect, ResourceDef, Ruleset, Scope, SpellDef, StateTrigger};
use serde_json::json;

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

/// Où l'on se tient : le lanceur loin de tous, ou collé à chacun pour la classe dont
/// l'aura compte ceux qui sont dedans. Le premier ennemi est à l'origine.
struct Place {
    lanceur: Case,
    ennemis: [Case; 3],
    portee: Reach,
}

fn place(rs: &Ruleset) -> Place {
    if rs.aura.is_some() {
        Place {
            lanceur: Case::new(-1, 0),
            ennemis: [Case::new(0, 0), Case::new(-2, 0), Case::new(-1, 1)],
            portee: Reach::Melee,
        }
    } else {
        Place {
            lanceur: Case::new(-6, 0),
            ennemis: [Case::new(0, 0), Case::new(1, 0), Case::new(0, 2)],
            portee: Reach::Ranged,
        }
    }
}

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
fn visee(def: &SpellDef, lanceur: Case) -> Case {
    let origine = Case::new(0, 0);
    if def.on_self {
        return lanceur;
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
                    lanceur,
                    c,
                    &[origine],
                    Contraintes::libre(0, u16::MAX),
                )
                .map_or(0, |t| {
                    t.touches.first().map_or(0, |x| {
                        100 - u32::from(x.crans).min(u32::from(a.falloff_steps)) * u32::from(a.falloff_percent)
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

/// Chaque classe, par paquets de sorts : la meilleure rotation de trois tours, ou une bonne
/// quand la meilleure se fait attendre, donne les mêmes dégâts à chaque tour une fois rejouée
/// geste par geste sur un ennemi.
#[test]
fn la_rotation_rejouee_geste_par_geste_donne_les_memes_degats() {
    let mut vus = 0;
    let mut ecarts = Vec::new();
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        let ou = place(&rs);
        let regle = |placement| Scenario { reach: ou.portee, pm_depenses: 1, ..scenario(3, placement) };
        let ids: Vec<String> = rs.spells.iter().map(|s| s.id.clone()).collect();
        for paquet in ids.chunks(9) {
            let deck = paquet.to_vec();
            let placement = Placement {
                lanceur: ou.lanceur,
                visee: Case::new(0, 0),
                ennemis: vec![Case::new(0, 0)],
                visees: rs
                    .spells
                    .iter()
                    .filter(|s| deck.contains(&s.id))
                    .map(|s| (s.id.clone(), visee(s, ou.lanceur)))
                    .collect(),
                jets: rs
                    .spells
                    .iter()
                    .filter(|s| s.lines.iter().any(|l| l.jette.is_some()))
                    .map(|s| (s.id.clone(), EnnemiJete { ennemi: 0, case: Case::new(0, 0), poussees: vec![] }))
                    .collect(),
                arrivees: Default::default(),
                a_portee: Default::default(),
                poussees: Default::default(),
            };
            let visees = placement.visees.clone();
            let Ok(moteur) = Engine::new(&rs, build(deck.clone()), regle(Some(placement))) else {
                continue;
            };
            let moteur = moteur.sous_budget(1_000_000);
            let solution = moteur.solve_annulable().unwrap_or_else(|| {
                moteur.sans_budget();
                moteur.solve_approchee(1).expect("rien ne l'interrompt")
            });
            let mut combat =
                Combat::new(&rs, build(deck), regle(None), ou.lanceur, vec![ennemi(Case::new(0, 0))]).unwrap();
            for tour in &solution.turns {
                let ouverture = combat.debut_de_tour().unwrap();
                combat.compter_les_pm(3, 1);
                let recu: i64 = ouverture.iter().map(|c| c.degats.0).sum();
                if !proches(recu, tour.opening_damage.0) {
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
                    let case = if sur_soi { ou.lanceur } else { visees[&cast.id] };
                    match combat.lancer(&cast.spell, case, &[]) {
                        Err(refus) => ecarts.push(format!("{classe}, tour {}, {} : {refus:?}", tour.turn, cast.spell)),
                        Ok(bilan) => {
                            let recu: i64 = bilan.coups.iter().map(|c| c.degats.0).sum();
                            if !proches(recu, cast.damage.0) || bilan.pa != cast.ap_left || bilan.cout != cast.ap_cost {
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

/// Sans ses fourchettes, un coup garde son espérance, d'où qu'il parte et quoi que chacun
/// porte : ce qui a déjà été chiffré ne sert que dans les mêmes conditions.
#[test]
fn sans_ses_fourchettes_un_coup_garde_son_esperance() {
    let (origine, cases) = (Case::new(0, 0), [Case::new(1, 0), Case::new(3, 0), Case::new(1, 2)]);
    let departs = [origine, Case::new(-4, 0), Case::new(2, 1)];
    let faible = Resistance { percent: [10, 20, 30, 40, 50], ..Resistance::NONE };
    let mut vus = 0;
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        let ids: Vec<String> = rs.spells.iter().map(|s| s.id.clone()).collect();
        for deck in ids.chunks(12) {
            let ennemis = || {
                let mut ennemis = cases.map(ennemi).to_vec();
                ennemis[1].resistance = faible;
                ennemis
            };
            let large = Build { base_ap: 60, ..build(deck.to_vec()) };
            // Les bonus d'une aura ne valent que dedans.
            let etats_declares = rs.lineages.iter().filter_map(|l| Some((l.resource.clone()?, 1))).collect();
            let regle = Scenario { etats_declares, ..scenario(3, None) };
            let ouvrir = || Combat::new(&rs, large.clone(), regle.clone(), origine, ennemis());
            let (Ok(mut entier), Ok(mut seul)) = (ouvrir(), ouvrir()) else { continue };
            seul.sans_fourchettes();
            let degats = |coups: &[Coup]| -> Vec<_> { coups.iter().map(|c| (c.ennemi, c.degats)).collect() };
            for tour in 0..3 {
                let ouverts = [&mut entier, &mut seul].map(|c| degats(&c.debut_de_tour().unwrap()));
                assert_eq!(ouverts[0], ouverts[1], "{classe}, ouverture du tour {tour}");
                for i in 0..seul.sorts().len() {
                    let sort = &seul.sorts()[i];
                    let (nom, sur_soi) = (sort.name.fr.clone(), sort.on_self);
                    for (lanceur, (du_tour, depenses)) in
                        departs.into_iter().flat_map(|d| [(6, 0), (6, 4), (8, 4)].map(|pm| (d, pm)))
                    {
                        for c in [&mut entier, &mut seul] {
                            c.placer_le_lanceur(lanceur);
                            c.compter_les_pm(du_tour, depenses);
                        }
                        // À côté d'un ennemi, puis entre deux : une zone en prend un, ou plusieurs.
                        for vise in cases.into_iter().chain([Case::new(1, -1), Case::new(2, 0)]) {
                            let case = if sur_soi { lanceur } else { vise };
                            let estimes = [&entier, &seul].map(|c| c.estimer(i, case, &[]).map(|c| degats(&c)));
                            assert_eq!(estimes[0], estimes[1], "{classe}, tour {tour}, {nom} depuis {lanceur:?}");
                            vus += estimes[0].as_ref().map_or(0, Vec::len);
                        }
                    }
                    for _ in 0..3 {
                        let case = if sur_soi { departs[2] } else { cases[(i + tour) % 3] };
                        let joues = [&mut entier, &mut seul].map(|c| c.lancer(&nom, case, &[]).map(|b| degats(&b.coups)));
                        assert_eq!(joues[0], joues[1], "{classe}, tour {tour}, {nom}");
                    }
                }
                for c in [&mut entier, &mut seul] {
                    c.fin_de_tour().unwrap();
                }
            }
        }
    }
    assert!(vus > 10_000, "{vus} coups seulement");
}

/// Un bonus par ennemi touché compte ceux du dernier lancer qui l'a donné, dans un coup déjà
/// chiffré aussi.
#[test]
fn un_bonus_par_ennemi_suit_le_dernier_lancer() {
    let rs = regles("forgelance", 20);
    let (soi, un) = (Case::new(0, 0), Case::new(1, 0));
    let deck = ["terre_du_milieu", "fente"];
    let mut c = combat(&rs, &deck, build(vec![]), scenario(5, None), soi, &[un, Case::new(9, 9)]);
    c.sans_fourchettes();
    // Deux tours du même rang : un ennemi autour du lanceur, puis deux.
    let mut coup = |autour: Case| {
        c.placer(1, autour);
        c.lancer("terre_du_milieu", soi, &[]).unwrap();
        let degats = c.estimer(1, un, &[]).unwrap()[0].degats;
        tour_suivant(&mut c);
        tour_suivant(&mut c);
        degats
    };
    let seul = coup(Case::new(9, 9));
    assert!(coup(Case::new(0, 1)) > seul);
    assert_eq!(coup(Case::new(9, 9)), seul);
}

/// Plus de compteurs que le moteur n'en tient : la rotation et le combat le disent.
#[test]
fn trop_de_compteurs_est_refuse() {
    let refuses = |compteurs: usize| {
        let mut rs = regles("iop", 8);
        let modele = ResourceDef { player_label: None, scope: Scope::Target, ..rs.resources[0].clone() };
        for k in rs.resources.len()..compteurs {
            rs.resources.push(ResourceDef { id: format!("compteur_{k}"), ..modele.clone() });
        }
        let build = || build(vec!["pression".into()]);
        [
            Engine::new(&rs, build(), scenario(1, None)).is_err(),
            Combat::new(&rs, build(), scenario(1, None), Case::new(0, 0), vec![ennemi(Case::new(1, 0))]).is_err(),
        ]
    };
    assert_eq!(refuses(MAX_RESOURCES), [false, false]);
    assert_eq!(refuses(MAX_RESOURCES + 1), [true, true]);
    assert_eq!(refuses(2 * MAX_RESOURCES), [true, true]);
}

/// Un poison frappe avec les bonus qu'avait son lancer : ni ceux qui viennent après, ni la fin
/// des siens n'y changent rien, et chaque cumul a les siens. Un jet de 32 fait 32 x 9 + 56,
/// x 1,2 pour un lancer d'un tour impair.
#[test]
fn un_poison_garde_les_bonus_qu_avait_son_lancer() {
    let (moi, lui) = (Case::new(0, 0), Case::new(0, 4));
    let jouer = |classe: &str, breed: u32, tours: &[&[&str]]| -> Vec<(i64, i64)> {
        let rs = regles(classe, breed);
        let mut deck = tours.concat();
        deck.sort_unstable();
        deck.dedup();
        let mut c = combat(&rs, &deck, build(vec![]), scenario(5, None), moi, &[lui]);
        let mut tour = |sorts: &&[&str]| {
            for sort in *sorts {
                let sur_soi = c.sorts().iter().any(|s| s.id == *sort && s.on_self);
                c.lancer(sort, if sur_soi { moi } else { lui }, &[]).unwrap();
            }
            sur(&tour_suivant(&mut c), 0)
        };
        tours.iter().map(&mut tour).collect()
    };
    let (sans, avec) = ((412, 456), (392, 434));
    assert_eq!(
        jouer("ouginak", 18, &[&["vertebre", "battue"], &["vertebre"], &[], &[]]),
        [sans, (sans.0 + avec.0, sans.1 + avec.1), avec, (0, 0)]
    );
    let avec = (393, 436);
    assert_eq!(jouer("sram", 4, &[&["manigance", "injection_toxique"], &[], &[], &[]]), [avec, avec, avec, (0, 0)]);
    assert_eq!(jouer("sram", 4, &[&["injection_toxique", "manigance"]]), [(369, 412)]);
}

/// Il garde aussi ce que ces bonus comptaient alors : les PM dépensés, les ennemis touchés.
#[test]
fn un_poison_garde_les_pm_et_les_ennemis_de_son_lancer() {
    let (moi, loin, pres) = (Case::new(0, 0), Case::new(0, 6), Case::new(0, 1));
    let cra = regles("cra", 9);
    let poison = |avant: u8, apres: u8| {
        let deck = ["sentinelle", "fleche_harcelante"];
        let mut c = combat(&cra, &deck, build(vec![]), scenario(5, None), moi, &[loin]);
        tour_suivant(&mut c);
        c.lancer("sentinelle", moi, &[]).unwrap();
        c.compter_les_pm(3, avant);
        c.lancer("fleche_harcelante", loin, &[]).unwrap();
        c.compter_les_pm(3, apres);
        sur(&tour_suivant(&mut c), 0)
    };
    assert_eq!(poison(0, 3), poison(0, 0));
    assert!(poison(3, 3) < poison(0, 0));

    let forgelance = regles("forgelance", 20);
    // Un obstacle l'arrête sur ce lancer même, ou ensuite.
    let eclat = |autre: Case, aussitot: bool| {
        let deck = ["terre_du_milieu", "noa"];
        let mut c = combat(&forgelance, &deck, build(vec![]), scenario(5, None), moi, &[pres, autre]);
        c.lancer("terre_du_milieu", moi, &[]).unwrap();
        let butee = [Butee { ennemi: 0, cases: 1, rang: 0 }];
        let mut coups = c.lancer("noa", pres, if aussitot { &butee } else { &[] }).unwrap().coups;
        if !aussitot {
            coups = c.pousser("bottes", &butee).unwrap();
        }
        coups.iter().find(|c| c.origine == Origine::Etat).unwrap().normal
    };
    // Derrière le lanceur : touché par Terre du Milieu, pas par l'éclat.
    let derriere = Case::new(0, -1);
    assert!(eclat(derriere, false) > eclat(Case::new(9, 9), false));
    assert_eq!(eclat(derriere, true), eclat(derriere, false));
}

/// Sur la fiche d'un poison, un critique déclaré change son taux.
#[test]
fn un_critique_declare_se_lit_sur_la_fiche_d_un_poison() {
    let taux = |valeur: u8| {
        let mut rs = regles("cra", 9);
        rs.resources.iter_mut().find(|r| r.id == "tirs_puissants").unwrap().declared_by_player = true;
        let regle = Scenario { etats_declares: vec![("tirs_puissants".into(), valeur)], ..scenario(1, None) };
        let moteur = Engine::new(&rs, build(vec!["fleche_harcelante".into()]), regle).unwrap();
        moteur.state_damage_table("fleche_harcelante")[0].crit_permille
    };
    assert_eq!(taux(1) - taux(0), 150);
}

/// Chaque sort qui pose un état frappant l'ennemi, avec ceux qui donnent un bonus au lanceur :
/// des suites de lancers au hasard font les mêmes dégâts dans la rotation et en combat, que le
/// bonus vienne avant ou après la pose, qu'il soit encore là ou non.
#[test]
fn un_etat_garde_les_bonus_de_son_lancer_des_deux_cotes() {
    let (mut vus, mut hasard, mut ecarts) = (0, 9_601u64, Vec::new());
    let mut tirer = |n: usize| {
        hasard = hasard.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (hasard >> 33) as usize % n
    };
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        let ou = place(&rs);
        let compteur = |id: &str| rs.resources.iter().find(|r| r.id == id).unwrap();
        let donne = |s: &SpellDef, veut: &dyn Fn(&ResourceDef) -> bool| {
            s.effects.iter().any(|e| matches!(e, Effect::Gain { resource, .. } if veut(compteur(resource))))
        };
        let frappe = |r: &ResourceDef| r.scope == Scope::Target && r.while_present.iter().any(|w| !w.lines.is_empty());
        let aide = |r: &ResourceDef| r.scope != Scope::Target && !(r.modifies_damage.is_empty() && r.paliers.is_empty());
        let aident: Vec<&SpellDef> = rs.spells.iter().filter(|s| donne(s, &aide)).collect();
        for poison in rs.spells.iter().filter(|s| donne(s, &frappe)) {
            let autres = aident.iter().filter(|s| s.id != poison.id).take(8).map(|s| s.id.clone());
            let deck: Vec<String> = std::iter::once(poison.id.clone()).chain(autres).collect();
            let chez_lui = |s: &SpellDef| s.range.is_some_and(|(_, au_plus)| au_plus == 0);
            let case = |s: &SpellDef| if chez_lui(s) { ou.lanceur } else { visee(s, ou.lanceur) };
            let visees: HashMap<String, Case> =
                rs.spells.iter().filter(|s| deck.contains(&s.id)).map(|s| (s.id.clone(), case(s))).collect();
            let placement = Placement {
                lanceur: ou.lanceur,
                visee: Case::new(0, 0),
                ennemis: vec![Case::new(0, 0)],
                visees: visees.clone().into_iter().collect(),
                jets: Default::default(),
                arrivees: Default::default(),
                a_portee: Default::default(),
                poussees: Default::default(),
            };
            let regle = |placement| Scenario { reach: ou.portee, ..scenario(4, placement) };
            let Ok(moteur) = Engine::new(&rs, build(deck.clone()), regle(Some(placement))) else {
                continue;
            };
            for _ in 0..4 {
                let mut combat =
                    Combat::new(&rs, build(deck.clone()), regle(None), ou.lanceur, vec![ennemi(Case::new(0, 0))]).unwrap();
                let (mut tours, mut recus) = (Vec::new(), Vec::new());
                for _ in 0..4 {
                    let somme = |coups: &[Coup]| coups.iter().map(|c| c.degats.0).sum::<i64>();
                    recus.push(somme(&combat.debut_de_tour().unwrap()));
                    let mut tour = Vec::new();
                    loop {
                        let partent = |s: &&SpellDef| combat.permis(&s.name.fr, visees[&s.id]).is_ok();
                        let possibles: Vec<(String, String)> =
                            combat.sorts().iter().filter(partent).map(|s| (s.id.clone(), s.name.fr.clone())).collect();
                        if possibles.is_empty() || tirer(8) == 0 {
                            break;
                        }
                        let (id, nom) = &possibles[tirer(possibles.len())];
                        recus.push(somme(&combat.lancer(nom, visees[id], &[]).unwrap().coups));
                        tour.push(nom.clone());
                    }
                    combat.fin_de_tour().unwrap();
                    tours.push(tour);
                }
                let solution = match moteur.replay(&tours) {
                    Ok(solution) => solution,
                    Err(refus) => {
                        ecarts.push(format!("{classe}, {} : {refus}", poison.id));
                        continue;
                    }
                };
                let attendus = solution.turns.iter().flat_map(|t| {
                    std::iter::once(t.opening_damage.0).chain(t.casts.iter().map(|c| c.damage.0))
                });
                let attendus: Vec<i64> = attendus.collect();
                vus += attendus.len();
                if attendus.len() != recus.len() || attendus.iter().zip(&recus).any(|(a, b)| !proches(*a, *b)) {
                    ecarts.push(format!("{classe}, {} : {tours:?}\n  combat   {recus:?}\n  rotation {attendus:?}", poison.id));
                }
            }
        }
    }
    assert!(ecarts.is_empty(), "{} écarts sur {vus} montants :\n{}", ecarts.len(), ecarts.join("\n"));
    assert!(vus > 1000, "{vus} montants seulement");
}

/// La rotation arrondit ce qu'un poison garde de son lancer.
fn proches(a: i64, b: i64) -> bool {
    (a - b).abs() <= SCALE / 20
}

/// Chaque sort seul, sur trois ennemis que sa zone prend ou non : ce que chacun
/// encaisse fait le total de la rotation. Les limites par cible sont levées, la
/// rotation les comptant pour toutes ses cibles à la fois.
#[test]
fn chaque_sort_compte_trois_ennemis_comme_la_rotation() {
    let mut vus = 0;
    let mut a_plusieurs = 0;
    let mut ecarts = Vec::new();
    for (classe, breed) in CLASSES {
        let mut rs = regles(classe, *breed);
        for s in &mut rs.spells {
            s.casts_per_target = None;
        }
        let ou = place(&rs);
        for sort in &rs.spells {
            let deck = vec![sort.id.clone()];
            // Les états qui comptent leurs porteurs, et qui frappent depuis chacun.
            let depuis_chacun: Vec<&str> = sort
                .effects
                .iter()
                .filter_map(|e| if let Effect::Gain { resource, .. } = e { rs.resource(resource) } else { None })
                .filter(|r| r.capped_by_targets && !r.while_present.is_empty())
                .map(|r| r.id.as_str())
                .collect();
            let placement = Placement {
                lanceur: ou.lanceur,
                visee: Case::new(0, 0),
                ennemis: ou.ennemis.to_vec(),
                visees: [(sort.id.clone(), visee(sort, ou.lanceur))].into_iter().collect(),
                jets: Default::default(),
                arrivees: Default::default(),
                a_portee: Default::default(),
                poussees: Default::default(),
            };
            let visees = placement.visees.clone();
            let regle = |placement| Scenario { targets: 3, reach: ou.portee, ..scenario(3, placement) };
            let solution = Engine::new(&rs, build(deck.clone()), regle(Some(placement))).unwrap().solve();
            let ennemis = ou.ennemis.iter().map(|c| ennemi(*c)).collect();
            let mut combat = Combat::new(&rs, build(deck), regle(None), ou.lanceur, ennemis).unwrap();
            for tour in &solution.turns {
                let recu: i64 = combat.debut_de_tour().unwrap().iter().map(|c| c.degats.0).sum();
                if !proches(recu, tour.opening_damage.0) {
                    ecarts.push(format!(
                        "{classe}, {}, ouverture du tour {} : {} contre {}",
                        sort.id,
                        tour.turn,
                        recu as f64 / 1e4,
                        tour.opening_damage.as_f64()
                    ));
                }
                for cast in &tour.casts {
                    vus += 1;
                    let case = if sort.on_self { ou.lanceur } else { visees[&cast.id] };
                    // Un sort que la case refuse part sur un autre : un ennemi déjà
                    // peint ne l'est pas deux fois. De même pour un état dont on compte les
                    // porteurs, le mieux entouré d'abord.
                    let refuse = |c: &Case| combat.permis(&cast.spell, *c) == Err(Refus::Condition);
                    let porte = |c: &Case| {
                        let ennemi = ou.ennemis.iter().position(|e| e == c);
                        let portes = ennemi.map(|e| combat.de_l_ennemi(e)).unwrap_or_default();
                        portes.iter().any(|p| depuis_chacun.contains(&p.id.as_str()))
                    };
                    let mut cases = std::iter::once(case).chain(ou.ennemis);
                    let case = cases.find(|c| !refuse(c) && !porte(c)).unwrap_or(case);
                    match combat.lancer(&cast.spell, case, &[]) {
                        Err(refus) => ecarts.push(format!("{classe}, tour {}, {} : {refus:?}", tour.turn, cast.spell)),
                        Ok(bilan) => {
                            a_plusieurs += u32::from(bilan.touches.len() > 1);
                            let recu: i64 = bilan.coups.iter().map(|c| c.degats.0).sum();
                            if !proches(recu, cast.damage.0) || bilan.pa != cast.ap_left {
                                ecarts.push(format!(
                                    "{classe}, tour {}, {} : {} dégâts et {} PA contre {} et {}, sur {:?}",
                                    tour.turn,
                                    cast.spell,
                                    recu as f64 / 1e4,
                                    bilan.pa,
                                    cast.damage.as_f64(),
                                    cast.ap_left,
                                    bilan.touches
                                ));
                            }
                        }
                    }
                }
                combat.fin_de_tour().unwrap();
            }
        }
    }
    assert!(ecarts.is_empty(), "{} écarts sur {vus} lancers :\n{}", ecarts.len(), ecarts.join("\n"));
    assert!(vus > 2000 && a_plusieurs > 500, "{vus} lancers, {a_plusieurs} sur plusieurs ennemis");
}

fn combat<'r>(rs: &'r Ruleset, deck: &[&str], build_: Build, regle: Scenario, lanceur: Case, ennemis: &[Case]) -> Combat<'r> {
    let build_ = Build { deck: deck.iter().map(|d| d.to_string()).collect(), ..build_ };
    let mut c = Combat::new(rs, build_, regle, lanceur, ennemis.iter().map(|c| ennemi(*c)).collect()).unwrap();
    c.debut_de_tour().unwrap();
    c
}

fn tour_suivant(c: &mut Combat) -> Vec<Coup> {
    c.fin_de_tour().unwrap();
    c.debut_de_tour().unwrap()
}

fn sur(coups: &[Coup], ennemi: usize) -> (i64, i64) {
    coups.iter().find(|c| c.ennemi == ennemi).map_or((0, 0), |c| c.normal)
}

fn porte(c: &Combat, compteur: &str) -> u8 {
    c.du_lanceur().iter().filter(|p| p.id == compteur).map(|p| p.valeur).sum()
}

/// Un tirage, toujours le même.
struct Hasard(u64);

impl Hasard {
    fn tirer(&mut self, parmi: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % parmi
    }
}

/// Les sorts de chaque classe par paquets, contre trois ennemis : des gestes au hasard, et
/// un témoin après chacun. Il voit le combat, un autre au même tour où rien ne s'est
/// lancé, et où viser chaque sort. Le tout avec, puis sans les états qui répondent aux
/// coups.
fn au_hasard<T>(gestes: usize, temoin: impl Fn() -> T + Sync)
where
    T: FnMut(&str, &mut Combat, &mut Combat, &[Vec<Case>]),
{
    let temoin = &temoin;
    std::thread::scope(|s| {
        for ((classe, breed), repond) in CLASSES.iter().flat_map(|c| [(c, true), (c, false)]) {
            s.spawn(move || {
                let mut rs = regles(classe, *breed);
                if !repond {
                    for r in &mut rs.resources {
                        r.while_present.retain(|w| matches!(w.trigger, StateTrigger::TurnStart));
                    }
                }
                let ou = place(&rs);
                let ids: Vec<&str> = rs.spells.iter().map(|s| s.id.as_str()).collect();
                let mut hasard = Hasard(u64::from(*breed));
                for deck in ids.chunks(9) {
                    let ouvrir = || {
                        let riche = Build { base_ap: 20, ..build(vec![]) };
                        combat(&rs, deck, riche, scenario(3, None), ou.lanceur, &ou.ennemis)
                    };
                    let (mut c, mut neuf, mut voir) = (ouvrir(), ouvrir(), temoin());
                    let mut ouvertures = vec![neuf.moment()];
                    let sorts: Vec<SpellDef> = c.sorts().to_vec();
                    let cases: Vec<Vec<Case>> = sorts
                        .iter()
                        .map(|s| {
                            let mieux = visee(s, ou.lanceur);
                            if s.on_self { vec![mieux] } else { vec![mieux, ou.ennemis[1], ou.ennemis[2]] }
                        })
                        .collect();
                    for _ in 0..gestes {
                        let i = hasard.tirer(sorts.len() + 1);
                        if i == sorts.len() {
                            tour_suivant(&mut c);
                            neuf.revenir(&ouvertures[ouvertures.len() - 1]);
                            tour_suivant(&mut neuf);
                            ouvertures.push(neuf.moment());
                        } else {
                            let case = cases[i][hasard.tirer(cases[i].len())];
                            let _ = c.lancer(&sorts[i].name.fr, case, &[]);
                        }
                        let (du_tour, depenses) = (hasard.tirer(6) as u8, hasard.tirer(4) as u8);
                        c.compter_les_pm(du_tour, depenses);
                        neuf.revenir(&ouvertures[ouvertures.len() - 1]);
                        neuf.compter_les_pm(du_tour, depenses);
                        voir(classe, &mut c, &mut neuf, &cases);
                    }
                }
            });
        }
    });
}

/// Chaque sort sur chacune de ses cases.
fn partout(cases: &[Vec<Case>]) -> impl Iterator<Item = (usize, Case)> + '_ {
    cases.iter().enumerate().flat_map(|(i, c)| c.iter().map(move |c| (i, *c)))
}

/// Où un sort de la liste frapperait, et ce qu'il y lirait, chez l'ennemi qu'il pousse aussi.
fn lu(c: &Combat, i: usize, case: Case, pousse: Option<usize>) -> (Atteinte, u64) {
    let atteinte = c.atteinte(i, case);
    let mut h = StateHash.build_hasher();
    c.lus(i, atteinte.lignes.iter().flatten().map(|(e, _)| *e).chain(atteinte.vise).chain(pousse), &mut h);
    (atteinte, h.finish())
}

/// Un état ou un geste qui change les dégâts d'un sort se voit dans ce qu'il lit.
#[test]
fn les_degats_ne_suivent_que_ce_qui_se_lit() {
    let (relus, compares) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let coups = |c: &Combat, i: usize, case: Case| {
        c.estimer(i, case, &[Butee { ennemi: 0, cases: 1, rang: 0 }]).unwrap()
    };
    let pareils = |classe: &str, a: &Combat, b: &Combat, cases: &[Vec<Case>]| {
        for (i, case) in partout(cases) {
            if lu(a, i, case, Some(0)) == lu(b, i, case, Some(0)) {
                assert_eq!(coups(a, i, case), coups(b, i, case), "{classe}, {}", a.sorts()[i].name.fr);
                compares.fetch_add(1, Ordering::Relaxed);
            }
        }
    };
    au_hasard(40, || {
        let mut connus = HashMap::new();
        let (relus, pareils) = (&relus, &pareils);
        move |classe, c, neuf, cases| {
            for (i, case) in partout(cases) {
                let ici = coups(c, i, case);
                match connus.entry((i, case, lu(c, i, case, Some(0)).1, c.aura())) {
                    Entry::Vacant(neuf) => drop(neuf.insert(ici)),
                    Entry::Occupied(deja) => {
                        assert_eq!(*deja.get(), ici, "{classe}, {}", c.sorts()[i].name.fr);
                        relus.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            // Mêmes compteurs que là où rien ne s'est lancé, puis tous sauf un.
            let retour = c.moment();
            let portes: Vec<_> = c.du_lanceur().into_iter().chain(c.de_l_ennemi(0)).collect();
            for p in &portes {
                c.donner(&p.id, p.valeur);
                neuf.donner(&p.id, p.valeur);
            }
            pareils(classe, c, neuf, cases);
            for p in &portes {
                for autre in [0, 1, u8::MAX] {
                    neuf.donner(&p.id, autre);
                    pareils(classe, c, neuf, cases);
                }
                neuf.donner(&p.id, p.valeur);
            }
            c.revenir(&retour);
        }
    });
    let (relus, compares) = (relus.into_inner(), compares.into_inner());
    assert!(relus > 10_000 && compares > 200_000, "{relus} relus, {compares} comparés");
}

/// Ce qu'un sort annonce avant de partir, combien de fois et à quel prix, est ce que le
/// lancer dira.
#[test]
fn ce_qui_reste_a_lancer_est_ce_qui_part() {
    au_hasard(60, || |classe: &str, c: &mut Combat, _: &mut Combat, cases: &[Vec<Case>]| {
        let sorts = c.sorts();
        let couts: Vec<u8> = sorts.iter().map(|s| c.cout(&s.name.fr).unwrap()).collect();
        assert_eq!(c.couts(), couts, "{classe}");
        for (i, case) in partout(cases) {
            let nom = &sorts[i].name.fr;
            let a = c.atteinte(i, case);
            let (reste, permis) = (c.restants(i, a.vise, a.pilote), c.permis(nom, case));
            let tient = match (reste, &permis) {
                (Some((fois, prevu)), Ok(cout) | Err(Refus::Pa { cout, .. })) => fois > 0 && prevu == *cout,
                (_, Err(Refus::CaseOccupee | Refus::SansCible)) => true,
                (None, Err(r)) => !matches!(r, Refus::Pa { .. } | Refus::Regles(_)),
                _ => false,
            };
            assert!(tient, "{classe}, {nom} : {reste:?} contre {permis:?}");
        }
    });
}

/// Un sort qui frappe part autant de fois qu'annoncé, et pas plus que ses limites, sauf
/// quand ses propres lancers changent ce qu'il demande. Les PA ne comptent pas.
#[test]
fn un_sort_part_autant_de_fois_qu_annonce() {
    let mut vus = 0;
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        let ou = place(&rs);
        let differe = |s: &SpellDef| s.effects.iter().any(|e| matches!(e, Effect::Schedule { .. }));
        for s in rs.spells.iter().filter(|s| !s.lines.is_empty() || differe(s)) {
            let riche = Build { base_ap: 200, ..build(vec![]) };
            let mut c = combat(&rs, &[&s.id], riche, scenario(1, None), ou.lanceur, &ou.ennemis);
            let depart = c.moment();
            for (i, mode) in c.sorts().to_vec().iter().enumerate() {
                c.revenir(&depart);
                let case = visee(mode, ou.lanceur);
                let a = c.atteinte(i, case);
                let annonce = c.restants(i, a.vise, a.pilote).map_or(0, |(fois, _)| fois);
                let mut faits = 0;
                let fin = loop {
                    match c.lancer(&mode.name.fr, case, &[]) {
                        Ok(_) => faits += 1,
                        Err(r) => break r,
                    }
                };
                // Sur une case vide, aucune cible ne compte ses lancers.
                let par_cible = mode.casts_per_target.filter(|_| a.vise.is_some() || mode.on_self);
                let limite = par_cible.unwrap_or(u8::MAX).min(mode.casts_per_turn);
                let plus = mode.extra_casts.is_some();
                assert!(faits <= limite || plus, "{classe}, {} : {faits} lancers sur {limite}", mode.name.fr);
                if !matches!(fin, Refus::Condition | Refus::CaseOccupee) {
                    assert_eq!(annonce, faits, "{classe}, {} : {fin:?}", mode.name.fr);
                    vus += 1;
                }
            }
        }
    }
    assert!(vus > 400, "{vus} sorts seulement");
}

/// Depuis une même place, deux cases à la même atteinte se valent, frappes différées
/// comprises.
#[test]
fn deux_cases_a_la_meme_atteinte_se_valent() {
    let mut vus = 0;
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        let ou = place(&rs);
        let differe = |s: &&SpellDef| s.effects.iter().any(|e| matches!(e, Effect::Schedule { .. }));
        for s in rs.spells.iter().filter(differe) {
            let mut c = combat(&rs, &[&s.id], build(vec![]), scenario(4, None), ou.lanceur, &ou.ennemis);
            let depart = c.moment();
            let mut connues: Vec<(Atteinte, Vec<Coup>)> = Vec::new();
            for case in (-5..=5).flat_map(|x| (-5..=5).map(move |y| Case::new(x, y))) {
                c.revenir(&depart);
                let atteinte = c.atteinte(0, case);
                let Ok(bilan) = c.lancer(&s.id, case, &[]) else { continue };
                let ensuite = (0..3).flat_map(|_| tour_suivant(&mut c));
                let coups: Vec<Coup> = bilan.coups.into_iter().chain(ensuite).collect();
                match connues.iter().find(|(a, _)| *a == atteinte) {
                    Some((_, deja)) => assert_eq!(*deja, coups, "{classe}, {}, {case:?}", s.id),
                    None => connues.push((atteinte, coups)),
                }
            }
            vus += usize::from(connues.len() > 1);
        }
    }
    assert!(vus > 5, "{vus} frappes différées");
}

/// Le bonus de la Distillation compte les poisons qui viennent de frapper, pas les ennemis du
/// lancer qu'il augmente ; chaque poison garde celui du lancer qui l'a posé. Un jet de 13 fait
/// (13 + 4 par cran) x 9 + 56.
#[test]
fn la_distillation_compte_les_poisons_qui_ont_frappe() {
    let rs = regles("pandawa", 12);
    let ici = Case::new(0, 0);
    let au_loin = |e: usize| Case::new(15, e as i16);
    let ennemis = [ici, Case::new(1, 0), Case::new(0, 1)];
    // `avant` ennemis empoisonnés au premier tour, `apres` une fois `pause` tours passés.
    let joue = |avant: usize, pause: usize, apres: usize| {
        let sans_bonus = Build { modifiers: vec![], ..build(vec![]) };
        let mut c = combat(&rs, &["distillation"], sans_bonus, scenario(9, None), Case::new(-6, 0), &ennemis);
        for e in avant..3 {
            c.placer(e, au_loin(e));
        }
        c.lancer("distillation", ici, &[]).unwrap();
        let nu = sur(&tour_suivant(&mut c), 0).0;
        for _ in 0..pause {
            tour_suivant(&mut c);
        }
        for e in 0..3 {
            c.placer(e, if e < apres { ennemis[e] } else { au_loin(e) });
        }
        let coup = sur(&c.lancer("distillation", ici, &[]).unwrap().coups, 0).0;
        let poison = sur(&tour_suivant(&mut c), 0).0;
        (nu, coup, poison)
    };
    let avec = |crans: i64| (173, 173 + 36 * crans, 173 + 36 * crans);
    for apres in [1, 3] {
        assert_eq!(joue(1, 0, apres), avec(1), "un poison a frappé, {apres} ennemis touchés");
        assert_eq!(joue(3, 0, apres), avec(3), "trois poisons ont frappé, {apres} ennemis touchés");
    }
    assert_eq!(joue(2, 2, 2), avec(2), "les frappes des tours sautés ne s'ajoutent pas");
    assert_eq!(joue(2, 3, 2), avec(0), "le poison est fini");

    // L'empoisonné quitte le combat : plus rien ne frappe, plus de cran.
    let sans_bonus = Build { modifiers: vec![], ..build(vec![]) };
    let places = [ici, Case::new(0, 5)];
    let mut c = combat(&rs, &["distillation"], sans_bonus, scenario(9, None), Case::new(-6, 0), &places);
    c.lancer("distillation", ici, &[]).unwrap();
    tour_suivant(&mut c);
    c.retirer(0);
    tour_suivant(&mut c);
    c.placer(1, ici);
    assert_eq!(sur(&c.lancer("distillation", ici, &[]).unwrap().coups, 1).0, 173);
}

/// La Bellaura est un cercle autour du lanceur, dont la taille change en cours de
/// tour : elle seule dit qui elle prend, et combien d'ennemis elle compte.
#[test]
fn la_bellaura_se_lit_sur_les_positions() {
    let rs = regles("bellaphone", 21);
    let lanceur = Case::new(0, 0);
    let ennemis = [Case::new(1, 0), Case::new(2, 0), Case::new(3, 0)];
    let deck = ["reminiscence", "brasier", "concorde", "extension_du_territoire", "pyrolyse", "expiration"];
    let nouveau = |lignee: &str| {
        let regle = Scenario { etats_declares: vec![(lignee.to_string(), 1)], ..scenario(3, None) };
        combat(&rs, &deck, build(vec![]), regle, lanceur, &ennemis)
    };
    let reste = |c: &mut Combat, sort: &str, case: Case| {
        let avant = c.pa();
        avant - c.lancer(sort, case, &[]).unwrap().pa
    };
    // Réminiscence rend un PA sur une cible dans la Bellaura.
    assert_eq!(reste(&mut nouveau("bellaura_pourpre"), "reminiscence", ennemis[1]), 2);
    assert_eq!(reste(&mut nouveau("bellaura_pourpre"), "reminiscence", ennemis[2]), 3);

    // Brasier compte le lanceur et les deux ennemis qui y sont, puis la réduit.
    let mut c = nouveau("bellaura_pourpre");
    c.lancer("brasier", ennemis[1], &[]).unwrap();
    assert_eq!(porte(&c, "brasier_puissance"), 3);
    assert_eq!(c.aura(), Some(1));
    assert_eq!(c.lancer("pyrolyse", lanceur, &[]).unwrap().touches, [0]);
    assert_eq!(reste(&mut c, "reminiscence", ennemis[1]), 3);
    tour_suivant(&mut c);
    assert_eq!(c.lancer("pyrolyse", lanceur, &[]).unwrap().touches, [0, 1], "elle reprend sa taille");

    // Personne dedans : le lanceur seul.
    let mut c = nouveau("bellaura_pourpre");
    for e in 0..3 {
        c.placer(e, Case::new(5, e as i16));
    }
    c.lancer("brasier", Case::new(5, 0), &[]).unwrap();
    assert_eq!(porte(&c, "brasier_puissance"), 1);

    // Elle grandit, gagne tout le terrain, ou suit l'ennemi à qui il la donne.
    let mut c = nouveau("bellaura_pourpre");
    c.lancer("expiration", lanceur, &[]).unwrap();
    assert_eq!(c.lancer("pyrolyse", lanceur, &[]).unwrap().touches, [0, 1, 2]);
    let mut c = nouveau("bellaura_pourpre");
    tour_suivant(&mut c);
    c.placer(2, Case::new(9, 9));
    c.lancer("extension_du_territoire", lanceur, &[]).unwrap();
    assert!(c.dans_l_aura(2));
    tour_suivant(&mut c);
    assert!(!c.dans_l_aura(2));
    c.lancer("concorde", Case::new(9, 9), &[]).unwrap();
    assert_eq!((c.dans_l_aura(0), c.dans_l_aura(2)), (false, true));

    // Les 7 % de la Bellaura Ébène ne valent que dedans.
    let frappe = |lignee: &str, e: usize| sur(&nouveau(lignee).lancer("reminiscence", ennemis[e], &[]).unwrap().coups, e);
    assert!(frappe("bellaura_ebene", 1) > frappe("bellaura_ivoire", 1));
    assert_eq!(frappe("bellaura_ebene", 2), frappe("bellaura_ivoire", 2));
}

/// Une ligne qui lit l'aura garde sa zone : elle ne touche que qui y est, ou attend qu'un
/// seul ennemi y soit, où que soit la cible. Au premier tour, un jet de 11 fait
/// (11 x 9 + 56) x 1,2.
#[test]
fn des_lignes_attendent_l_aura() {
    let rs = regles("bellaphone", 21);
    let (dedans, dehors) = (Case::new(2, 0), Case::new(3, 0));
    let nouveau = |ennemis: &[Case]| {
        let deck = ["funerailles", "lance_azur", "feu_noir"];
        combat(&rs, &deck, build(vec![]), scenario(3, None), Case::new(0, 0), ennemis)
    };
    let coup = |sort: &str, ennemis: &[Case]| sur(&nouveau(ennemis).lancer(sort, ennemis[0], &[]).unwrap().coups, 0);

    let (seul, sinon) = ((726, 769), (488, 531));
    assert_eq!(coup("funerailles", &[dedans]), seul);
    assert_eq!(coup("funerailles", &[dedans, Case::new(0, 5)]), seul);
    assert_eq!(coup("funerailles", &[dehors, Case::new(0, 1)]), seul);
    assert_eq!(coup("funerailles", &[dehors]), sinon);
    assert_eq!(coup("funerailles", &[dedans, Case::new(0, 1)]), sinon);

    assert_eq!(coup("lance_azur", &[dedans]), (348 + 153, 380 + 175));
    assert_eq!(coup("lance_azur", &[dehors]), (348, 380));

    // Le vol attend l'aura, le poison non. Chaque cumul garde les bonus du tour qui l'a posé.
    for (case, vol) in [(dedans, (186, 207)), (dehors, (0, 0))] {
        let mut c = nouveau(&[case]);
        assert_eq!(sur(&c.lancer("feu_noir", case, &[]).unwrap().coups, 0), vol);
        assert_eq!(sur(&tour_suivant(&mut c), 0), (186, 207));
        c.lancer("feu_noir", case, &[]).unwrap();
        assert_eq!(sur(&tour_suivant(&mut c), 0), (186 + 155, 207 + 173));
        assert_eq!(sur(&tour_suivant(&mut c), 0), (155, 173));
        assert_eq!(sur(&tour_suivant(&mut c), 0), (0, 0));
    }
}

/// Une invocation frappe celui qui porte l'état qu'elle attend, où que parte le sort, sans
/// qu'il en prenne autre chose, et seulement si le sort frappe quelqu'un.
#[test]
fn une_invocation_va_a_celui_qu_elle_attend() {
    let mut rs = regles("ouginak", 18);
    let morsure = json!({
        "element": "neutral", "normal": [12, 13], "critical": [13, 14], "invocation": 0, "puissance_propre": 300,
        "active_at": { "resource": "proie", "exactly": 1 },
    });
    for s in rs.spells.iter_mut().filter(|s| ["vertebre", "tibia"].contains(&s.id.as_str())) {
        s.lines.push(serde_json::from_value(morsure.clone()).unwrap());
    }
    let (moi, voisin, loin) = (Case::new(0, 0), Case::new(1, 0), Case::new(0, 3));
    let nouveau = || combat(&rs, &["proie", "vertebre", "tibia"], build(vec![]), scenario(3, None), moi, &[voisin, loin]);
    for (sort, case) in [("vertebre", voisin), ("tibia", moi)] {
        let mut c = nouveau();
        let sans_proie = c.denombres().nth(1);
        let i = c.sorts().iter().position(|s| s.id == sort).unwrap();
        assert_eq!(sur(&c.estimer(i, case, &[]).unwrap(), 1), (0, 0), "{sort} : personne n'est la Proie");
        c.lancer("proie", loin, &[]).unwrap();
        assert_ne!(c.denombres().nth(1), sans_proie, "sa place ne vaut plus pareil");
        let bilan = c.lancer(sort, case, &[]).unwrap();
        assert_eq!((bilan.touches, sur(&bilan.coups, 1)), (vec![0], (48, 52)), "{sort}");
        assert_eq!(sur(&tour_suivant(&mut c), 1), (0, 0), "{sort} ne laisse rien sur la Proie");
    }
    let mut c = nouveau();
    c.lancer("proie", loin, &[]).unwrap();
    c.placer(0, Case::new(5, 0));
    let bilan = c.lancer("tibia", moi, &[]).unwrap();
    assert!(bilan.touches.is_empty() && bilan.coups.is_empty(), "un sort dans le vide : {:?}", bilan.coups);
}

/// Un même lancer, trois ennemis : chacun le prend avec ses résistances, et selon
/// qu'il est au contact ou non.
#[test]
fn chaque_ennemi_encaisse_avec_les_siennes() {
    let rs = regles("iop", 8);
    let profil = DamageProfile { percent_melee: 20, ..build(vec![]).profile };
    let regle = scenario(1, None);
    let build_ = Build { profile: profil, deck: vec!["zenith".into()], ..build(vec![]) };
    let au_contact = Case::new(1, 0);
    let ennemis = vec![
        Ennemi { case: au_contact, resistance: Resistance { percent: [50; 5], ..Resistance::NONE }, present: true },
        ennemi(Case::new(2, 0)),
        ennemi(Case::new(3, 0)),
    ];
    let mut c = Combat::new(&rs, build_, regle, Case::new(0, 0), ennemis).unwrap();
    c.debut_de_tour().unwrap();
    c.retirer(2);
    let bilan = c.lancer("zenith", au_contact, &[]).unwrap();
    assert_eq!(bilan.touches, [0, 1], "un ennemi retiré n'est plus touché");
    let zone = rs.spells.iter().find(|s| s.id == "zenith").unwrap().lines[0].area.unwrap();
    assert_eq!(zone.falloff_percent, 10);
    let plein = sur(&bilan.coups, 1).0 as f64 / 0.9;
    let attendu = plein * 1.2 / 2.0;
    let recu = sur(&bilan.coups, 0).0 as f64;
    assert!((recu - attendu).abs() < 4.0, "{recu} au lieu de {attendu}");
}

/// Un état n'est porté que par les ennemis que son sort a touchés.
#[test]
fn seuls_les_ennemis_touches_portent_un_etat() {
    let (mut poses, mut evites) = (0, 0);
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        for sort in rs.spells.iter().filter(|s| !s.on_self) {
            let ennemis = [Case::new(2, 0), Case::new(3, 0), Case::new(9, 9)];
            let mut c = combat(&rs, &[&sort.id], build(vec![]), scenario(3, None), Case::new(0, 0), &ennemis);
            let Ok(bilan) = c.lancer(&sort.id, ennemis[0], &[]) else { continue };
            for e in 0..3 {
                let porte = !c.de_l_ennemi(e).is_empty();
                assert!(!porte || bilan.touches.contains(&e), "{classe}, {}, ennemi {e}", sort.id);
                poses += u32::from(porte);
                evites += u32::from(!porte && c.de_l_ennemi(0).len() > 0);
            }
        }
    }
    assert!(poses > 60 && evites > 60, "{poses} états posés, {evites} évités");
}

/// Une poussée arrêtée par un obstacle est un coup à part, sur celui qu'elle vise.
#[test]
fn une_poussee_qui_bute_donne_son_propre_coup() {
    let mut vus = 0;
    for (classe, breed) in CLASSES {
        let rs = regles(classe, *breed);
        for sort in rs.spells.iter().filter(|s| s.pushes.iter().any(|p| p.caster.is_none())) {
            let ennemis = [Case::new(2, 0), Case::new(3, 0), Case::new(4, 0)];
            let nouveau = || combat(&rs, &[&sort.id], build(vec![]), scenario(1, None), Case::new(0, 0), &ennemis);
            let bute = |ennemi, rang| Butee { ennemi, cases: 2, rang };
            let Ok(sans) = nouveau().lancer(&sort.id, ennemis[0], &[]) else { continue };
            let avec = nouveau().lancer(&sort.id, ennemis[0], &[bute(0, 0), bute(1, 1), bute(2, 2)]).unwrap();
            let de = |e| avec.coups.iter().filter(|c| c.origine == Origine::Poussee && c.ennemi == e).map(|c| c.normal).collect::<Vec<_>>();
            // (200 / 2 + 32) x 2 / 4, puis la moitié, et encore la moitié.
            assert_eq!([de(0), de(1), de(2)], [vec![(66, 66)], vec![(33, 33)], vec![(16, 16)]], "{classe}, {}", sort.id);
            let lancer = |b: &dofus_engine::combat::Bilan| b.coups.iter().filter(|c| c.origine == Origine::Lancer).count();
            assert_eq!(lancer(&sans), lancer(&avec), "{classe}, {}", sort.id);
            vus += 1;
        }
    }
    assert!(vus > 10, "{vus} sorts seulement");
}

/// Les états du jeu se lisent sur les compteurs : ceux du lanceur sur lui, ceux d'un
/// ennemi sur lui seul. Un état qu'aucun compteur ne suit ne se sait pas.
#[test]
fn un_etat_du_jeu_se_lit_sur_qui_le_porte() {
    let sort = |rs: &Ruleset, nom: &str| rs.spells.iter().find(|s| s.name.fr == nom).unwrap().id.clone();
    let ennemis = [Case::new(1, 0), Case::new(2, 0)];

    let pandawa = regles("pandawa", 12);
    let (karcham, jet) = (sort(&pandawa, "Karcham"), sort(&pandawa, "Eau-de-vie"));
    let mut c = combat(&pandawa, &[&karcham, &jet], build(vec![]), scenario(1, None), Case::new(0, 0), &ennemis);
    let (saoul, sobre, porteur) = (498, 3531, 3);
    assert_eq!([saoul, sobre, porteur].map(|e| c.le_lanceur_porte(e)), [Some(false), Some(true), Some(false)]);
    assert_eq!(c.le_lanceur_porte(5380), None);
    c.lancer(&karcham, ennemis[0], &[]).unwrap();
    assert_eq!(c.le_lanceur_porte(porteur), Some(true));
    assert_eq!(c.l_ennemi_porte(0, porteur), None, "un état du lanceur");

    let ouginak = regles("ouginak", 18);
    let proie = 516;
    let (marque, _) = ouginak
        .spells
        .iter()
        .find_map(|s| {
            let mut c = combat(&ouginak, &[&s.id], build(vec![]), scenario(1, None), Case::new(0, 0), &ennemis);
            assert_eq!(c.l_ennemi_porte(0, proie), Some(false));
            c.lancer(&s.id, ennemis[0], &[]).ok()?;
            (c.l_ennemi_porte(0, proie) == Some(true)).then(|| (s.id.clone(), c.l_ennemi_porte(1, proie)))
        })
        .expect("un sort de l'Ouginak marque une Proie");
    let mut c = combat(&ouginak, &[&marque], build(vec![]), scenario(1, None), Case::new(0, 0), &ennemis);
    c.lancer(&marque, ennemis[0], &[]).unwrap();
    assert_eq!([0, 1].map(|e| c.l_ennemi_porte(e, proie)), [Some(true), Some(false)], "{marque}");
}

/// L'ennemi que porte le lanceur échappe à ses sorts, zone comprise ; ce qu'il porte
/// lui-même le frappe encore.
#[test]
fn un_ennemi_porte_echappe_aux_sorts() {
    let rs = regles("pandawa", 12);
    let (moi, devant) = (Case::new(0, 0), Case::new(1, 0));
    let ennemis = [devant, Case::new(2, 0)];
    let mut c = combat(&rs, &["distillation"], build(vec![]), scenario(3, None), moi, &ennemis);
    assert_eq!(c.lancer("distillation", devant, &[]).unwrap().touches, [0, 1]);
    c.placer(0, moi);
    c.porter(Some(0));
    let poisons: Vec<usize> = tour_suivant(&mut c).iter().map(|c| c.ennemi).collect();
    assert_eq!(poisons, [0, 1], "le poison suit celui qui le porte");
    assert_eq!(c.ennemi_sur(moi), None);
    assert_eq!(c.permis("distillation", devant), Ok(4));
    let porte = c.moment();
    c.porter(None);
    let repose = c.moment();
    assert_eq!(c.lancer("distillation", devant, &[]).unwrap().touches, [0, 1], "reposé, il est touché");
    c.revenir(&porte);
    assert_eq!(c.lancer("distillation", devant, &[]).unwrap().touches, [1]);
    c.revenir(&repose);
    assert_eq!(c.lancer("distillation", devant, &[]).unwrap().touches, [0, 1]);
}

/// Un état qui frappe en zone atteint aussi celui qui le porte, même porté.
#[test]
fn un_etat_de_zone_atteint_l_ennemi_porte() {
    let rs = regles("steamer", 15);
    let moi = Case::new(0, 0);
    let ennemis = [Case::new(1, 0), Case::new(2, 0)];
    let mut c = combat(&rs, &["flibuste"], build(vec![]), scenario(3, None), moi, &ennemis);
    c.lancer("flibuste", ennemis[0], &[]).unwrap();
    c.placer(0, moi);
    c.porter(Some(0));
    c.donner("poussee_subie", 1);
    let explose: Vec<usize> = tour_suivant(&mut c).iter().map(|c| c.ennemi).collect();
    assert_eq!(explose, [0]);
}

/// Une poussée qu'aucun sort ne fait : ses dommages, et la réponse d'un état qu'elle
/// consomme, une seule fois.
#[test]
fn une_poussee_sans_sort_consomme_ce_qu_une_poussee_consomme() {
    let rs = regles("steamer", 15);
    let ennemis = [Case::new(2, 0), Case::new(3, 0)];
    let mut c = combat(&rs, &["flibuste"], build(vec![]), scenario(1, None), Case::new(0, 0), &ennemis);
    c.lancer("flibuste", ennemis[0], &[]).unwrap();
    let mut pousser = || {
        let coups = c.pousser("bottes", &[Butee { ennemi: 0, cases: 2, rang: 0 }]).unwrap();
        coups.into_iter().map(|c| (c.source, c.origine, c.ennemi, c.normal)).collect::<Vec<_>>()
    };
    let premiere = pousser();
    // (200 / 2 + 32) x 2 / 4.
    let poussee = ("bottes".to_string(), Origine::Poussee, 0, (66, 66));
    assert_eq!(premiere[0], poussee);
    let reponse: Vec<_> = premiere[1..].iter().map(|(s, o, e, _)| (s.as_str(), *o, *e)).collect();
    assert_eq!(reponse, [("flibuste", Origine::Etat, 0), ("flibuste", Origine::Etat, 1)]);
    assert_eq!(pousser(), [poussee], "l'état est parti avec la première");
    c.fin_de_tour().unwrap();
    assert_eq!(c.pousser("bottes", &[]), Err(Refus::HorsDuTour));
}

/// Un compteur donné à la main vaut comme un gain : pour tous les ennemis, le temps que le
/// compteur tient, ou jusqu'à ce qu'on le change.
#[test]
fn un_compteur_donne_compte_dans_les_degats() {
    let mut rs = regles("iop", 8);
    rs.resources.push(
        serde_json::from_value(json!({
            "id": "pas", "scope": "caster", "max": 12, "default": 0,
            "modifies_damage": [{ "kind": "characteristic", "amount": 8 }],
        }))
        .unwrap(),
    );
    rs.resources.push(
        serde_json::from_value(json!({
            "id": "elan", "scope": "caster", "max": 2, "default": 0,
            "duration": { "turns": 1, "refresh": "per_stack" },
            "modifies_damage": [{ "kind": "characteristic", "amount": 8 }],
        }))
        .unwrap(),
    );
    let ennemis = [Case::new(1, 0), Case::new(2, 0)];
    let sort = "epee_divine";
    let coup_avec = |compteur: &str, puissance: i32, valeur: u8, tours: usize| {
        let mut b = Build { modifiers: vec![], ..build(vec![]) };
        b.profile.power += puissance;
        let mut c = combat(&rs, &[sort], b, scenario(3, None), Case::new(0, 0), &ennemis);
        c.donner(compteur, valeur);
        for _ in 0..tours {
            tour_suivant(&mut c);
        }
        let coups = c.lancer(sort, Case::new(0, 0), &[]).or_else(|_| c.lancer(sort, ennemis[0], &[])).unwrap().coups;
        (sur(&coups, 0), sur(&coups, 1))
    };
    let coup = |puissance, pas, tours| coup_avec("pas", puissance, pas, tours);
    assert_ne!(coup(0, 0, 0), coup(0, 6, 0));
    assert_eq!(coup(48, 0, 0), coup(0, 6, 0));
    assert_eq!(coup(96, 0, 0), coup(0, 200, 0), "plafonné à douze");
    assert_eq!(coup(48, 0, 1), coup(0, 6, 1), "gardé au tour suivant");
    for (tours, puissance) in [16, 16, 0].into_iter().enumerate() {
        assert_eq!(coup(puissance, 0, tours), coup_avec("elan", 0, 2, tours), "{tours} tours plus tard");
    }
}

/// Un compteur de pièges monte avec ceux qui partent, jusqu'à son plafond, et ce qu'il
/// donne compte.
#[test]
fn un_piege_parti_monte_ses_compteurs() {
    let mut rs = regles("iop", 8);
    rs.resources.push(
        serde_json::from_value(json!({
            "id": "partis", "scope": "caster", "max": 5, "default": 0, "gain_per_trap": 2,
            "modifies_damage": [{ "kind": "characteristic", "amount": 8 }],
        }))
        .unwrap(),
    );
    let coup = |puissance: i32, partis: u8| {
        let mut b = Build { modifiers: vec![], ..build(vec![]) };
        b.profile.power += puissance;
        let mut c = combat(&rs, &["epee_divine"], b, scenario(3, None), Case::new(0, 0), &[Case::new(1, 0)]);
        c.compter_les_pieges(partis).unwrap();
        let monte = porte(&c, "partis");
        (monte, sur(&c.lancer("epee_divine", Case::new(0, 0), &[]).unwrap().coups, 0))
    };
    let nu = |puissance: i32| coup(puissance, 0).1;
    assert_eq!([coup(0, 0), coup(0, 1), coup(0, 4)], [(0, nu(0)), (2, nu(16)), (5, nu(40))]);
}

/// Un dégât de piège monte le poison des Toxines d'un palier, une fois par tour, et le
/// renouvelle ; relancé, il repart du premier et peut remonter.
#[test]
fn un_degat_de_piege_monte_les_toxines() {
    let rs = regles("sram", 4);
    let cible = Case::new(1, 0);
    let mut c = combat(&rs, &["toxines"], build(vec![]), scenario(1, None), Case::new(0, 0), &[cible, Case::new(5, 5)]);
    let piege = |c: &mut Combat, e: usize| assert_eq!(c.pieger("piege", None, (10, 10), e).unwrap().len(), 1);
    let porte = |c: &Combat, e: usize| c.de_l_ennemi(e).iter().find(|p| p.id == "toxines").map(|p| (p.valeur, p.tours));
    piege(&mut c, 0);
    assert_eq!(porte(&c, 0), None, "sans poison, rien ne monte");
    c.lancer("toxines", cible, &[]).unwrap();
    assert_eq!(porte(&c, 0), Some((1, Some(1))));
    piege(&mut c, 1);
    assert_eq!(porte(&c, 0), Some((1, Some(1))), "le piège a blessé l'autre");
    // Un palier de plus à chaque tour, six au plus : à parité de tour égale, chaque tic bat
    // le précédent.
    let mut tics = Vec::new();
    for tour in 0..7u8 {
        piege(&mut c, 0);
        piege(&mut c, 0);
        assert_eq!(porte(&c, 0), Some(((tour + 2).min(6), Some(1))), "tour {tour}");
        tics.push(sur(&tour_suivant(&mut c), 0));
    }
    assert!(tics[..6].windows(3).all(|t| t[0] < t[2]) && tics[4] == tics[6], "{tics:?}");
    piege(&mut c, 0);
    c.lancer("toxines", cible, &[]).unwrap();
    assert_eq!(porte(&c, 0), Some((1, Some(1))));
    piege(&mut c, 0);
    assert_eq!(porte(&c, 0), Some((2, Some(1))), "relancé, il remonte dans le même tour");
    // Sans piège, il s'éteint après son second tic.
    let restes: Vec<bool> = (0..3).map(|_| !tour_suivant(&mut c).is_empty()).collect();
    assert_eq!((restes, porte(&c, 0)), (vec![true, true, false], None));
    // Monté par un piège, il prend les bonus du moment.
    let deck = ["toxines", "manigance"];
    let mut c = combat(&rs, &deck, build(vec![]), scenario(1, None), Case::new(0, 0), &[cible]);
    c.lancer("toxines", cible, &[]).unwrap();
    c.lancer("manigance", cible, &[]).unwrap();
    let avant = c.moment();
    assert_eq!(sur(&tour_suivant(&mut c), 0), (142, 164));
    c.revenir(&avant);
    piege(&mut c, 0);
    assert_eq!(sur(&tour_suivant(&mut c), 0), (231, 253));
}

/// Une ligne « selon les PM restants » ou « pour chaque PM utilisé » suit ceux du tour,
/// sans qu'aucun état les lise, et un moment les rend.
#[test]
fn les_pm_du_tour_comptent_dans_les_degats() {
    let cible = Case::new(1, 0);
    let joue = |classe: &str, breed: u32, sort: &str, pm: &[(u8, u8)]| -> Vec<(i64, i64)> {
        let mut rs = regles(classe, breed);
        for r in &mut rs.resources {
            r.modifies_damage.clear();
        }
        let mut c = combat(&rs, &[sort], build(vec![]), scenario(1, None), Case::new(0, 0), &[cible]);
        let depart = c.moment();
        let mut coup = |&(du_tour, depenses): &(u8, u8)| {
            c.revenir(&depart);
            c.compter_les_pm(du_tour, depenses);
            let ici = c.moment();
            c.compter_les_pm(1, 0);
            c.revenir(&ici);
            sur(&c.lancer(sort, cible, &[]).unwrap().coups, 0)
        };
        pm.iter().map(&mut coup).collect()
    };
    let zenith = joue("iop", 8, "zenith", &[(3, 3), (3, 2), (4, 2), (3, 0), (6, 4), (6, 3), (6, 0)]);
    assert_eq!(joue("iop", 8, "zenith", &[(0, 0)])[0], zenith[0], "aucun PM à lire");
    assert!(zenith[..4].windows(2).all(|p| p[0] < p[1]), "{zenith:?}");
    assert_eq!(zenith[1..4], zenith[4..], "la part des PM restants, pas leur nombre");
    let tourbiere = joue("enutrof", 3, "tourbiere", &[(3, 0), (3, 1), (3, 3)]);
    assert!(tourbiere.windows(2).all(|p| p[0] < p[1]), "{tourbiere:?}");
}

/// Un gain fait avant de frapper compte dans les dégâts : ce qu'il demande se lit, et ce
/// que le tour en a déjà donné.
#[test]
fn ce_que_demande_un_gain_se_lit() {
    let sort = "pression";
    let cible = Case::new(1, 0);
    let deux = json!({ "kind": "all", "all": [
        { "kind": "caster_has", "resource": "premier" },
        { "kind": "caster_has", "resource": "second" },
    ] });
    let aucun = json!({ "kind": "none_of", "none_of": ["interdit", "autre"] });
    for (requires, par_tour, retires) in [
        (deux, true, [("premier", 0), ("second", 0), ("elan", 0)]),
        (aucun, false, [("interdit", 1), ("autre", 1), ("elan", 0)]),
    ] {
        let mut rs = regles("iop", 8);
        for id in ["premier", "second", "interdit", "autre", "elan"] {
            let mut r = json!({ "id": id, "scope": "caster", "max": 1, "default": 0 });
            if id == "elan" {
                r["modifies_damage"] = json!([{ "kind": "characteristic", "amount": 100 }]);
                r["gain_once_per_turn"] = par_tour.into();
            }
            rs.resources.push(serde_json::from_value(r).unwrap());
        }
        let mut gain = json!({ "effect": "gain", "resource": "elan", "requires": requires });
        if !par_tour {
            gain["budget"] = "elans".into();
        }
        let def = rs.spells.iter_mut().find(|s| s.id == sort).unwrap();
        def.effects.insert(0, serde_json::from_value(gain).unwrap());
        let regle = Scenario { budgets: vec![("elans".into(), 1)], ..scenario(1, None) };
        let mut c = combat(&rs, &[sort], build(vec![]), regle, Case::new(0, 0), &[cible]);
        c.donner("premier", 1);
        c.donner("second", 1);
        let lire = |c: &Combat| (lu(c, 0, cible, None).1, c.estimer(0, cible, &[]).unwrap());
        let depart = c.moment();
        let avec = lire(&c);
        for (compteur, valeur) in retires {
            c.revenir(&depart);
            if compteur == "elan" {
                c.lancer(sort, cible, &[]).unwrap();
            }
            c.donner(compteur, valeur);
            let sans = lire(&c);
            assert!(sur(&sans.1, 0) < sur(&avec.1, 0), "{compteur}");
            assert_ne!(sans.0, avec.0, "{compteur}");
        }
    }
}
