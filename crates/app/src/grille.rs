//! L'aperçu sur grille : pour chaque sort du deck, où tombe sa zone et qui elle
//! touche.
//!
//! Toute la géométrie est ici, pas dans la page : deux géométries à maintenir
//! divergeraient à la première correction de forme. L'aperçu ne cherche aucune
//! rotation : il répond à « si je lance ce sort d'ici vers là, qui prend quoi ».

use std::collections::BTreeSet;

use crate::cartes::Plateau;
use crate::deplacement::{Butee, Contexte, Qui, Scene};
use crate::solve::{load_ruleset, resolve_build, to_engine_build, Request};
use dofus_engine::{
    Case, Cast, Engine, EnnemiJete, Mode, Placement, PousseeSurLaCarte, Reach, Scenario, JETTE_UN_ENNEMI,
};
use dofus_grid::tir::{visee_permise, Contraintes, Refus};
use dofus_ruleset::snapshot::CastRules;
use dofus_ruleset::{
    Aim, AimDef, AreaDef, Condition, Critere, Effect, Jet, LineDef, MaskDef, MoveDef, MoveKind, Ruleset, Scope, SpellDef,
};

/// La portée et l'axe d'un sort, ce que le jeu montre en bleu quand on le prend
/// en main, `None` si la donnée n'en porte pas ; et ses règles de lancement. Le bonus
/// de Portée du build ne vaut que pour une portée modifiable, et un malus ne la fait pas
/// descendre sous la portée minimale. `effets` : ce qui change cette visée en combat ;
/// une portée fixée l'emporte sur tout le reste, et le dernier effet sur les autres.
pub(crate) fn visee_du_sort(def: &SpellDef, bonus_portee: i32, effets: &[AimDef]) -> (Option<Contraintes>, CastRules) {
    let mut regles = def.cast.unwrap_or(CastRules {
        needs_line_of_sight: true,
        range_boostable: true,
        ..CastRules::default()
    });
    for e in effets {
        regles.in_line = e.in_line.unwrap_or(regles.in_line);
        regles.needs_line_of_sight = e.needs_line_of_sight.unwrap_or(regles.needs_line_of_sight);
        regles.range_boostable = e.range_boostable.unwrap_or(regles.range_boostable);
        regles.needs_free_cell = e.needs_free_cell.unwrap_or(regles.needs_free_cell);
        regles.needs_taken_cell = e.needs_taken_cell.unwrap_or(regles.needs_taken_cell);
    }
    let fixee = |lire: fn(&AimDef) -> Option<u8>| effets.iter().rev().find_map(lire).map(i32::from);
    let contraintes = def.range.map(|(min, max)| {
        let min = i32::from(min) + effets.iter().map(|e| e.min_range).sum::<i32>();
        let min = fixee(|e| e.fixed_min_range).unwrap_or(min).max(0);
        let bonus = if regles.range_boostable { bonus_portee } else { 0 };
        let max = i32::from(max) + effets.iter().map(|e| e.max_range).sum::<i32>() + bonus;
        let max = fixee(|e| e.fixed_max_range).unwrap_or(max).max(min);
        Contraintes {
            portee_min: u16::try_from(min).unwrap_or(u16::MAX),
            portee_max: u16::try_from(max).unwrap_or(u16::MAX),
            en_ligne: regles.in_line,
            en_diagonale: regles.in_diagonal,
        }
    });
    (contraintes, regles)
}

/// Pourquoi une case ne se vise pas.
pub(crate) enum Interdit {
    HorsSol,
    Portee(Refus),
    HorsVue,
    CaseVide,
    CaseOccupee,
}

/// Ce qui interdit de viser cette case. Pour un sort qui exige la ligne de vue, les
/// murs de la carte la coupent, et les ennemis posés aussi. Hors du plateau, un mur
/// ou un trou ne se vise pas.
pub(crate) fn interdit(
    regles: CastRules,
    contraintes: Option<Contraintes>,
    plateau: &Plateau,
    lanceur: Case,
    visee: Case,
    ennemis: &[Case],
) -> Option<Interdit> {
    if !plateau.est_sol(visee) {
        return Some(Interdit::HorsSol);
    }
    if let Some(Err(refus)) = contraintes.map(|c| visee_permise(lanceur, visee, c)) {
        return Some(Interdit::Portee(refus));
    }
    if regles.needs_line_of_sight && !plateau.en_vue(lanceur, visee, ennemis) {
        return Some(Interdit::HorsVue);
    }
    let occupee = visee == lanceur || ennemis.contains(&visee);
    if regles.needs_taken_cell && !occupee {
        return Some(Interdit::CaseVide);
    }
    (regles.needs_free_cell && occupee).then_some(Interdit::CaseOccupee)
}

/// Pourquoi le sort ne part pas sur la case visée, ou `null` ; la page en
/// compose la phrase.
pub(crate) fn refus_de_visee(
    regles: CastRules,
    contraintes: Option<Contraintes>,
    plateau: &Plateau,
    lanceur: Case,
    visee: Case,
    ennemis: &[Case],
) -> serde_json::Value {
    use serde_json::json;
    match interdit(regles, contraintes, plateau, lanceur, visee, ennemis) {
        None => serde_json::Value::Null,
        Some(Interdit::HorsSol) => json!({ "motif": "hors_sol" }),
        Some(Interdit::Portee(Refus::TropPres { distance, minimum })) => {
            json!({ "motif": "trop_pres", "distance": distance, "limite": minimum })
        }
        Some(Interdit::Portee(Refus::TropLoin { distance, maximum })) => {
            json!({ "motif": "trop_loin", "distance": distance, "limite": maximum })
        }
        Some(Interdit::Portee(_)) => json!({ "motif": "hors_axe" }),
        Some(Interdit::HorsVue) => json!({ "motif": "hors_vue" }),
        Some(Interdit::CaseVide) => json!({ "motif": "case_vide" }),
        Some(Interdit::CaseOccupee) => json!({ "motif": "case_occupee" }),
    }
}

/// Ce qu'un sort fait depuis le placement : la case qu'il vise, les cases de
/// sa zone sur le sol, le rang des ennemis qu'elle touche, et les poussées qui butent.
pub struct Visee {
    pub case: Case,
    pub zone: Vec<Case>,
    pub touches: Vec<usize>,
    /// L'ennemi porté que le sort jette sur cette case, par son rang.
    pub jete: Option<usize>,
    butees: Vec<(Vec<(u32, bool)>, Vec<Butee>)>,
}

/// Sous quel nom une façon de lancer un sort range sa visée : le sien, ou l'identifiant du
/// sort qui n'en a qu'une.
fn cle(ruleset: &Ruleset, def: &SpellDef) -> String {
    let sort = ruleset.spells.iter().find(|s| s.id == def.id);
    if sort.is_some_and(|s| !s.modes.is_empty()) { def.name.fr.clone() } else { def.id.clone() }
}

/// La clé d'un sort qui jette un ennemi : la sienne reste à l'objet jeté.
fn cle_du_jet(cle: &str) -> String {
    format!("{cle} (ennemi jeté)")
}

/// La clé de `placement_json` qui dit ce que ce lancer touche, s'il touche quelqu'un.
pub fn vise(placement: &serde_json::Value, lancer: &Cast) -> Option<String> {
    let jette = lancer.notes.iter().any(|n| n == JETTE_UN_ENNEMI);
    let cles = [&lancer.spell, &lancer.id].map(|nom| if jette { cle_du_jet(nom) } else { nom.clone() });
    cles.into_iter().find(|cle| placement["sorts"].get(cle).is_some())
}

/// Ce que les états qu'exige cette façon de lancer changent à sa visée.
fn visee_exigee(ruleset: &Ruleset, def: &SpellDef) -> Vec<AimDef> {
    let clauses = match &def.requires {
        Some(Condition::All { all }) => all.as_slice(),
        seule => seule.as_slice(),
    };
    let exiges: BTreeSet<u32> = clauses
        .iter()
        .filter_map(|c| match c {
            Condition::CasterHas { resource } => ruleset.resource(resource),
            _ => None,
        })
        .flat_map(|r| r.game_states.iter().copied())
        .collect();
    def.aim_while.iter().filter(|a| a.held && exiges.contains(&a.state)).map(|a| a.aim).collect()
}

/// La meilleure visée de chaque sort du deck, mode par mode, quand le joueur a
/// posé son personnage et les ennemis : parmi les cases d'où le sort part
/// (portée, axe, ligne de vue, case libre ou occupée selon ce qu'il exige),
/// celle où sa zone la plus large frappe le plus, chaque ennemi compté à son
/// taux ; sans zone, une case où se tient un ennemi. À valeur égale, celle dont
/// les poussées butent le plus, puis la première dans l'ordre du plateau, pour
/// que deux calculs visent pareil. Un sort qui ne touche personne d'ici n'y est
/// pas. Un sort qui jette en a deux, quand il peut : pour l'ennemi porté, au contact
/// du lanceur, et pour un objet.
pub fn meilleures_visees(
    placement: &crate::solve::PlacementInput,
    ruleset: &dofus_ruleset::Ruleset,
    deck: &[String],
    bonus_portee: i32,
) -> Result<Vec<(SpellDef, Visee)>, String> {
    let pose = placement.en_placement();
    let plateau = Plateau::de(placement.carte, placement.damier)?;
    let sol = plateau.sol();
    let suivis = etats_du_lanceur(ruleset);
    let mut visees = Vec::new();
    let sorts: Vec<SpellDef> =
        ruleset.spells.iter().filter(|s| deck.contains(&s.id)).flat_map(SpellDef::alternatives).collect();
    // Un objet à jeter, si un sort du deck en fait porter un.
    let monte = |compteur: &str| {
        sorts.iter().flat_map(|s| &s.effects).any(|e| matches!(e, Effect::Gain { resource, .. } if resource == compteur))
    };
    let un_objet = |l: &LineDef| {
        l.jette == Some(Jet::Objet)
            && l.active_at.iter().flat_map(|a| a.conditions()).any(|c| c.resources().into_iter().any(&monte))
    };
    let au_contact = |i: &usize| pose.lanceur.distance(pose.ennemis[*i]) == 1;
    for def in &sorts {
        // Porter un Tonneau ou un Bambou ne vise aucun ennemi.
        if def.cibles.is_some() && def.lines.is_empty() {
            continue;
        }
        let aire = la_plus_large(def.lines.iter()).and_then(|l| l.area.as_ref());
        let (contraintes, regles) = visee_du_sort(def, bonus_portee, &visee_exigee(ruleset, def));
        // Le tir sur une case, réduit à ce qu'il frappe : sa zone, et les ennemis
        // touchés avec leur taux.
        let tirer = |v: Case, ennemis: &[Case]| -> Option<(Vec<Case>, Vec<(usize, u32)>)> {
            match aire {
                Some(aire) => {
                    let t = dofus_grid::tir::tir(
                        aire.shape,
                        u16::from(aire.size.unwrap_or(0)),
                        u16::from(aire.size2),
                        pose.lanceur,
                        v,
                        ennemis,
                        Contraintes::libre(0, u16::MAX),
                    )
                    .ok()?;
                    let touches = t
                        .touches
                        .iter()
                        .take(aire.max_targets.map_or(usize::MAX, usize::from).max(1))
                        .map(|x| (x.indice, taux(x.crans, aire.falloff_percent, aire.falloff_steps)))
                        .collect();
                    Some((t.cases, touches))
                }
                None => {
                    let indice = ennemis.iter().position(|&e| e == v);
                    Some((vec![v], indice.map(|i| (i, 100)).into_iter().collect()))
                }
            }
        };
        let viser = |jetes: &[Option<usize>]| -> Option<Visee> {
            let mut meilleure: Option<((u32, i32), Visee)> = None;
            for &jete in jetes {
                // Un ennemi porté ne coupe plus la vue et laisse sa case libre.
                let en_place: Vec<Case> =
                    (0..pose.ennemis.len()).filter(|i| Some(*i) != jete).map(|i| pose.ennemis[i]).collect();
                for &v in &sol {
                    if interdit(regles, contraintes, &plateau, pose.lanceur, v, &en_place).is_some() {
                        continue;
                    }
                    let occupee = en_place.contains(&v);
                    if (def.aim == Some(Aim::EmptyCell) && occupee) || (def.aim == Some(Aim::Enemy) && !occupee) {
                        continue;
                    }
                    let mut ennemis = pose.ennemis.clone();
                    if let Some(i) = jete {
                        ennemis[i] = v;
                    }
                    let (zone, touches) = tirer(v, &ennemis).unwrap_or_default();
                    let valeur: u32 = touches.iter().map(|(_, taux)| taux).sum();
                    if valeur == 0 || meilleure.as_ref().is_some_and(|((m, _), _)| valeur < *m) {
                        continue;
                    }
                    let butees = poussees(def, &suivis, &plateau, pose.lanceur, v, &ennemis);
                    let butent = butees.iter().map(|(_, butees)| poids(butees)).max().unwrap_or(0);
                    if meilleure.as_ref().is_none_or(|(m, _)| (valeur, butent) > *m) {
                        let zone = zone.into_iter().filter(|c| plateau.est_sol(*c)).collect();
                        let touches = touches.into_iter().map(|(i, _)| i).collect();
                        meilleure = Some(((valeur, butent), Visee { case: v, zone, touches, jete, butees }));
                    }
                }
            }
            meilleure.map(|(_, v)| v)
        };
        let mut facons = Vec::new();
        if def.lines.iter().any(|l| l.jette == Some(Jet::Cible)) {
            facons.push((0..pose.ennemis.len()).filter(au_contact).map(Some).collect());
        }
        if facons.is_empty() || def.lines.iter().any(un_objet) {
            facons.push(vec![None]);
        }
        visees.extend(facons.iter().filter_map(|jetes: &Vec<_>| viser(jetes)).map(|v| (def.clone(), v)));
    }
    Ok(visees)
}

/// Une case hors de tout plateau. Personne ne bougeant, un sort qui ne touche
/// personne d'ici y vise : sa zone n'y frappe personne, et un sort qui exige un
/// ennemi pour cible ne part pas. Sans elle, il viserait la case du placement,
/// sans égard pour sa portée.
const NULLE_PART: Case = Case::new(-9000, -9000);

/// Le placement tel que le moteur le lit : la case que vise chaque sort du deck, mode par
/// mode, l'ennemi qu'il jette, et les poussées qui butent depuis là.
pub fn placer(
    placement: &crate::solve::PlacementInput,
    ruleset: &dofus_ruleset::Ruleset,
    deck: &[String],
    bonus_portee: i32,
) -> Result<Placement, String> {
    let mut pose = placement.en_placement();
    for def in ruleset.spells.iter().filter(|s| deck.contains(&s.id)).flat_map(SpellDef::alternatives) {
        pose.visees.insert(cle(ruleset, &def), NULLE_PART);
        pose.visees.insert(def.id, NULLE_PART);
    }
    for (def, v) in meilleures_visees(placement, ruleset, deck, bonus_portee)? {
        let nom = cle(ruleset, &def);
        let poussees: Vec<PousseeSurLaCarte> = v
            .butees
            .iter()
            .flat_map(|(etats, butees)| {
                let criteres: Vec<Critere> =
                    etats.iter().map(|&(etat, present)| Critere::Etat { etat, present }).collect();
                let lanceur = (!criteres.is_empty()).then_some(Critere::Et(criteres));
                butees.iter().flat_map(move |b| {
                    let lanceur = lanceur.clone();
                    b.blesses().map(move |(_, rang)| PousseeSurLaCarte { lanceur: lanceur.clone(), cases: b.cases, rang })
                })
            })
            .collect();
        if let Some(ennemi) = v.jete {
            pose.jets.insert(nom, EnnemiJete { ennemi, case: v.case, poussees });
            continue;
        }
        if !poussees.is_empty() {
            pose.poussees.insert(nom.clone(), poussees);
        }
        pose.visees.insert(nom, v.case);
        pose.visees.insert(def.id, v.case);
    }
    Ok(pose)
}

/// Les cases que ce sort prend, lancé sur `visee` : sa zone la plus large, celle de ses
/// dégâts ou, à défaut, de ses déplacements ; la seule case visée sans zone.
pub(crate) fn zone_du_sort(ruleset: &Ruleset, def: &SpellDef, lanceur: Case, visee: Case) -> Vec<Case> {
    let deplace = |e: &&MoveDef| !matches!(e.kind, MoveKind::Adjust(_) | MoveKind::Dispel { .. });
    let des_deplacements = || {
        let zones = a_plat(&def.moves).into_iter().filter(deplace).filter_map(|e| e.zone.as_ref());
        zones.max_by_key(|z| z.max_targets.unwrap_or(0))
    };
    let aire = ligne_dessinee(ruleset, def).and_then(|l| l.area.as_ref()).or_else(des_deplacements);
    aire.and_then(|a| {
        let taille = u16::from(a.size.unwrap_or(0));
        dofus_grid::tir::tir(a.shape, taille, u16::from(a.size2), lanceur, visee, &[], Contraintes::libre(0, u16::MAX)).ok()
    })
    .map_or_else(|| vec![visee], |t| t.cases)
}

/// Les états du jeu que les règles suivent sur le lanceur.
fn etats_du_lanceur(ruleset: &Ruleset) -> BTreeSet<u32> {
    ruleset
        .resources
        .iter()
        .filter(|r| r.scope == Scope::Caster)
        .flat_map(|r| r.game_states.iter().chain(&r.game_states_when_zero))
        .chain(ruleset.hand.iter().flat_map(|m| &m.game_states))
        .copied()
        .collect()
}

/// Toutes les étapes d'un sort, sous-sorts compris.
pub(crate) fn a_plat(etapes: &[MoveDef]) -> Vec<&MoveDef> {
    etapes
        .iter()
        .flat_map(|e| match &e.kind {
            MoveKind::Cast { moves, .. } => std::iter::once(e).chain(a_plat(moves)).collect(),
            _ => vec![e],
        })
        .collect()
}

/// Un obstacle peut-il faire payer un déplacement de ce sort ?
pub fn pousse(def: &SpellDef) -> bool {
    a_plat(&def.moves)
        .iter()
        .any(|e| matches!(e.kind, MoveKind::Push { hurts: true, .. } | MoveKind::CasterBack { .. }))
}

/// Les poussées qui butent quand un sort part sur `visee`, pour chaque combinaison
/// des états du lanceur que ses étapes lisent et que les règles suivent ; une seule,
/// sans état, quand ils n'y changent rien. Entre deux lancers, chacun revient à sa
/// case : personne ne bouge.
fn poussees(
    def: &SpellDef,
    suivis: &BTreeSet<u32>,
    plateau: &Plateau,
    lanceur: Case,
    visee: Case,
    ennemis: &[Case],
) -> Vec<(Vec<(u32, bool)>, Vec<Butee>)> {
    if !pousse(def) {
        return Vec::new();
    }
    let lus: BTreeSet<u32> = a_plat(&def.moves)
        .iter()
        .flat_map(|e| e.mask.caster_states.iter().map(|&(etat, _)| etat))
        .filter(|e| suivis.contains(e))
        .collect();
    let mut toutes: Vec<(Vec<(u32, bool)>, Vec<Butee>)> = (0..1u32 << lus.len())
        .map(|bits| {
            let etats: Vec<(u32, bool)> = lus.iter().enumerate().map(|(i, &e)| (e, bits & (1 << i) != 0)).collect();
            let etat = |qui: Qui, etat: u32| {
                etats.iter().find(|&&(e, _)| qui == Qui::Lanceur && e == etat).map(|&(_, porte)| porte)
            };
            let ctx = Contexte { plateau, etat: &etat, aura: None, pieges: &[] };
            let butees = Scene::nouvelle(lanceur, ennemis).jouer(&def.moves, visee, &ctx).butees;
            (etats, butees)
        })
        .collect();
    if toutes.iter().all(|(_, b)| *b == toutes[0].1) {
        toutes.truncate(1);
        toutes[0].0.clear();
    }
    toutes
}

/// Ce que des poussées qui butent valent les unes face aux autres : les cases que
/// l'obstacle retire à chaque ennemi, de moitié en moitié le long de la file.
fn poids(butees: &[Butee]) -> i32 {
    butees.iter().flat_map(|b| b.blesses().map(|(_, rang)| (b.cases << 8) >> rang.min(8))).sum()
}

/// Un ennemi au contact du lanceur bute-t-il, repoussé de `cases` depuis lui :
/// les poussées des Bottes du Cul Botté.
pub fn bute_au_contact(placement: &crate::solve::PlacementInput, cases: u8) -> Result<bool, String> {
    let pose = placement.en_placement();
    let plateau = Plateau::de(placement.carte, placement.damier)?;
    let ctx = Contexte { plateau: &plateau, etat: &|_, _| None, aura: None, pieges: &[] };
    let suites = Scene::nouvelle(pose.lanceur, &pose.ennemis).jouer(&[poussee_au_contact(cases)], pose.lanceur, &ctx);
    Ok(!suites.butees.is_empty())
}

/// La poussée des ennemis au contact du lanceur, visée sur lui.
pub(crate) fn poussee_au_contact(cases: u8) -> MoveDef {
    MoveDef {
        kind: MoveKind::Push { cells: cases, along: false, hurts: true },
        mask: MaskDef { enemies: true, ..MaskDef::default() },
        zone: Some(AreaDef {
            shape: 'C',
            size: Some(1),
            size2: 0,
            max_targets: None,
            falloff_percent: 0,
            falloff_steps: 0,
        }),
        chance: None,
    }
}

/// Le placement tel que la Rotation le montre : pour chaque sort qui touche
/// quelqu'un, sa case visée, sa zone et les ennemis touchés ; puis les ennemis
/// qu'aucune zone n'atteint et qu'aucune poussée ne percute.
pub fn placement_json(
    placement: &crate::solve::PlacementInput,
    ruleset: &dofus_ruleset::Ruleset,
    deck: &[String],
    bonus_portee: i32,
) -> Result<serde_json::Value, String> {
    let visees = meilleures_visees(placement, ruleset, deck, bonus_portee)?;
    let mut atteints: BTreeSet<usize> = visees.iter().flat_map(|(_, v)| v.touches.iter().copied()).collect();
    // Le rang d'un ennemi ; rien pour le lanceur.
    let rang = |qui: Qui| match qui {
        Qui::Ennemi(e) => Some(e),
        Qui::Lanceur => None,
    };
    let sorts: serde_json::Map<String, serde_json::Value> = visees
        .iter()
        .map(|(def, v)| {
            // Une ligne par poussé et par file : deux poussées du même sort qui ne
            // diffèrent que par l'état du lanceur ne se répètent pas.
            let mut vus = BTreeSet::new();
            let butees: Vec<serde_json::Value> = v
                .butees
                .iter()
                .flat_map(|(_, butees)| butees)
                .filter(|b| vus.insert((b.qui, b.file.clone())))
                .map(|b| {
                    atteints.extend(b.blesses().map(|(e, _)| e));
                    serde_json::json!({
                        "pousse": rang(b.qui),
                        "percute": b.file.iter().map(|&q| rang(q)).collect::<Vec<_>>(),
                        "cases": b.cases,
                    })
                })
                .collect();
            (
                if v.jete.is_some() { cle_du_jet(&cle(ruleset, def)) } else { cle(ruleset, def) },
                serde_json::json!({
                    "visee": [v.case.x, v.case.y],
                    "zone": v.zone.iter().map(|c| [c.x, c.y]).collect::<Vec<_>>(),
                    "touches": v.touches,
                    "jete": v.jete,
                    "porte": def.aim == Some(Aim::Enemy) && a_plat(&def.moves).iter().any(|e| e.kind == MoveKind::Carry),
                    "butees": butees,
                }),
            )
        })
        .collect();
    Ok(serde_json::json!({
        "sorts": sorts,
        "hors_de_portee": (0..placement.ennemis.len()).filter(|i| !atteints.contains(i)).collect::<Vec<_>>(),
    }))
}

/// La ligne dont la zone est la plus large : c'est elle qui décide du dessin. À
/// zone égale, une ligne au pire élément laisse sa couleur à une autre. Un sort qui jette
/// se dessine par ce qu'il jette, plutôt que par la Potion Magique d'un Tonneau.
fn la_plus_large<'a>(
    lignes: impl Iterator<Item = &'a dofus_ruleset::LineDef>,
) -> Option<&'a dofus_ruleset::LineDef> {
    lignes.filter(|l| l.area.is_some()).max_by_key(|l| {
        let cases = l.area.as_ref().and_then(|a| a.max_targets).unwrap_or(0);
        (l.jette.is_some(), cases, !l.worst_element)
    })
}

/// La ligne dont KrozZone dessine la zone : la plus large de celles que le sort
/// frappe au lancer ; à défaut, de l'état qu'il pose (un poison, un glyphe) ; à
/// défaut, de sa frappe différée. `None` pour un sort sans zone de dégâts, que la
/// page ne propose pas.
pub fn ligne_dessinee<'a>(
    ruleset: &'a dofus_ruleset::Ruleset,
    sort: &'a SpellDef,
) -> Option<&'a dofus_ruleset::LineDef> {
    use dofus_ruleset::Effect;
    let etats = || {
        sort.effects
            .iter()
            .filter_map(|e| match e {
                Effect::Gain { resource, .. } => ruleset.resources.iter().find(|r| &r.id == resource),
                _ => None,
            })
            .flat_map(|r| r.while_present.iter().flat_map(|w| w.lines.iter()))
    };
    let differees = || {
        sort.effects.iter().flat_map(|e| match e {
            Effect::Schedule { payload, .. } => payload.iter(),
            _ => [].iter(),
        })
    };
    la_plus_large(sort.lines.iter())
        .or_else(|| la_plus_large(etats()))
        .or_else(|| la_plus_large(differees()))
}

/// L'élément d'une ligne, pour la couleur de sa zone et de ses étiquettes : au
/// meilleur ou au pire élément, celui du build. Aucun sur un personnage dont rien
/// ne départage les éléments.
fn element_dessine(ligne: &dofus_ruleset::LineDef, profil: &dofus_damage::DamageProfile) -> Option<String> {
    let selon_le_build = ligne.best_element || ligne.worst_element;
    let egaux = profil.elements.iter().all(|e| *e == profil.elements[0]);
    (!(selon_le_build && egaux)).then(|| format!("{:?}", dofus_engine::element_de_la_ligne(ligne, profil)))
}

/// Au-delà, un plafond de cibles n'est plus un plafond mais un « sans limite »
/// écrit en chiffres.
const PLAFOND_LISIBLE: u16 = 20;

/// Le taux d'une cible qui subit `crans` crans de perte. Recopie la règle du
/// moteur, dont `taux_par_cible` est privé : un test compare les deux chemins sur
/// toutes les zones du parc.
fn taux(crans: u16, percent: u8, steps: u8) -> u32 {
    if percent == 0 || steps == 0 {
        return 100;
    }
    let crans = u32::from(crans).min(u32::from(steps));
    100u32.saturating_sub(crans * u32::from(percent))
}

/// Le tir qui sert à chiffrer une zone : d'où, vers où, et sur qui.
struct Tir<'a> {
    lanceur: Case,
    visee: Case,
    ennemis: &'a [Case],
}

/// Ce que chaque ennemi de la zone d'une ligne prend, sa fourchette ramenée à son
/// éloignement. Vide quand la ligne n'a pas de zone ou que la grille ne sait pas la
/// dessiner.
fn touches_de(
    ligne: Option<&dofus_ruleset::LineDef>,
    tir: &Tir,
    normal: (i64, i64),
    critique: Option<(i64, i64)>,
) -> Vec<serde_json::Value> {
    let Some(aire) = ligne.and_then(|l| l.area.as_ref()) else {
        return Vec::new();
    };
    let Ok(t) = dofus_grid::tir::tir(
        aire.shape,
        u16::from(aire.size.unwrap_or(0)),
        u16::from(aire.size2),
        tir.lanceur,
        tir.visee,
        tir.ennemis,
        Contraintes::libre(0, u16::MAX),
    ) else {
        return Vec::new();
    };
    let plafond = aire.max_targets.map_or(usize::MAX, usize::from).max(1);
    t.touches
        .iter()
        .take(plafond)
        .map(|x| {
            let taux = taux(x.crans, aire.falloff_percent, aire.falloff_steps);
            let echelle =
                |(a, b): (i64, i64)| [a * i64::from(taux) / 100, b * i64::from(taux) / 100];
            serde_json::json!({
                "indice": x.indice,
                "case": [x.case.x, x.case.y],
                "eloignement": x.eloignement,
                "taux": taux,
                "normal": echelle(normal),
                "critique": critique.map(echelle),
            })
        })
        .collect()
}

/// Ce que les états que ce sort pose infligent à chaque coup, ennemi par
/// ennemi : un poison, un glyphe, une Sentence. Le sort qui les pose n'a souvent
/// aucune ligne à lui. Une entrée par état, ses détentes réunies : elles portent
/// les mêmes lignes, seul leur moment change (un glyphe du Féca frappe au début
/// du tour et quand la Transhumance le déclenche). La zone est celle des lignes
/// de l'état.
fn coups_d_etat(
    ruleset: &dofus_ruleset::Ruleset,
    moteur: &Engine,
    profil: &dofus_damage::DamageProfile,
    sort: &str,
    tir: &Tir,
) -> Vec<serde_json::Value> {
    let mut etats: Vec<(String, Vec<dofus_engine::StateDamageRow>)> = Vec::new();
    for coup in moteur.state_damage_table(sort) {
        match etats.iter_mut().find(|(e, _)| *e == coup.state) {
            Some((_, coups)) => coups.push(coup),
            None => etats.push((coup.state.clone(), vec![coup])),
        }
    }
    etats
        .into_iter()
        .filter_map(|(etat, coups)| {
            let def = ruleset.resources.iter().find(|r| r.id == etat)?;
            let premier = &coups[0];
            // Un coup que rien ne compte sans un réglage de la rotation (les
            // Piliers de la Terre restés intacts) n'a pas de montant à montrer.
            if premier.normal == (0, 0) && premier.critical.is_none_or(|c| c == (0, 0)) {
                return None;
            }
            let ligne = la_plus_large(def.while_present.get(premier.effect)?.lines.iter());
            let declencheurs: Vec<serde_json::Value> = coups
                .iter()
                .filter_map(|c| def.while_present.get(c.effect))
                .map(|w| declencheur(ruleset, def, w))
                .collect();
            Some(serde_json::json!({
                "etat": etat,
                "element": ligne.and_then(|l| element_dessine(l, profil)),
                "critique": premier.crit_permille / 10,
                "declencheurs": declencheurs,
                "touches": touches_de(ligne, tir, premier.normal, premier.critical),
            }))
        })
        .collect()
}

/// Les frappes que ce sort remet à plus tard, dans la même forme que
/// [`coups_d_etat`] : leur moment, et ce que chaque ennemi de leur zone y prend.
fn coups_differes(
    ruleset: &dofus_ruleset::Ruleset,
    moteur: &Engine,
    profil: &dofus_damage::DamageProfile,
    sort: &SpellDef,
    tir: &Tir,
) -> Vec<serde_json::Value> {
    let differees = sort.effects.iter().filter_map(|e| match e {
        dofus_ruleset::Effect::Schedule { payload, requires, .. } if !payload.is_empty() => {
            Some((payload, requires))
        }
        _ => None,
    });
    moteur
        .scheduled_damage_table(&sort.id)
        .into_iter()
        .zip(differees)
        .map(|(coup, (payload, requires))| {
            let ligne = la_plus_large(payload.iter());
            let (si, sous_condition) = condition_dite(ruleset, requires.as_ref());
            serde_json::json!({
                "etat": null,
                "element": ligne.and_then(|l| element_dessine(l, profil)),
                "critique": coup.crit_permille / 10,
                "declencheurs": [{
                    "quand": "differe",
                    "tours": coup.delay,
                    "si": si,
                    "sous_condition": sous_condition,
                }],
                "touches": touches_de(ligne, tir, coup.normal, coup.critical),
            })
        })
        .collect()
}

/// La condition d'un coup : le libellé du réglage quand c'en est un que le joueur
/// déclare dans la rotation, que la page cite, et sinon si une condition existe.
fn condition_dite(
    ruleset: &dofus_ruleset::Ruleset,
    condition: Option<&dofus_ruleset::Condition>,
) -> (Option<String>, bool) {
    use dofus_ruleset::Condition;
    match condition {
        None => (None, false),
        Some(Condition::CasterHas { resource } | Condition::TargetHas { resource }) => {
            let declare = ruleset
                .resources
                .iter()
                .find(|r| &r.id == resource)
                .filter(|r| r.declared_by_player)
                .and_then(|r| r.player_label.clone());
            let sous = declare.is_none();
            (declare, sous)
        }
        Some(_) => (None, true),
    }
}

/// Quand une détente part, en données : la page en fait sa phrase.
fn declencheur(
    ruleset: &dofus_ruleset::Ruleset,
    etat: &dofus_ruleset::ResourceDef,
    effet: &dofus_ruleset::StateEffect,
) -> serde_json::Value {
    use dofus_ruleset::{Scope, StateTrigger as D};
    let porteur = |s: Scope| if s == Scope::Caster { "lanceur" } else { "cible" };
    let (si, sous_condition) = condition_dite(ruleset, effet.requires.as_ref());
    let mut d = match &effet.trigger {
        // Un état de d tours frappe d fois : le dernier coup part au moment
        // où il s'en va.
        D::TurnStart => serde_json::json!({
            "quand": "debut_de_tour",
            "coups": etat.duration.as_ref().map(|d| u16::from(d.turns) + 1),
            "porteur": porteur(etat.scope),
        }),
        D::SpellTagged { tag, .. } => serde_json::json!({
            "quand": "sort",
            "sorts": ruleset
                .spells
                .iter()
                .filter(|s| s.tags.contains(tag))
                .map(|s| s.name.fr.as_str())
                .collect::<Vec<_>>(),
        }),
        D::PushDamage { .. } => serde_json::json!({
            "quand": "poussee",
            "porteur": porteur(etat.scope),
        }),
        D::TrapDamage { .. } => serde_json::json!({ "quand": "piege", "porteur": porteur(etat.scope) }),
        D::ResourceConsumed { resource } => {
            let perdu = ruleset.resources.iter().find(|r| &r.id == resource);
            serde_json::json!({
                "quand": "perte",
                "etat": perdu.and_then(|r| r.name.as_ref()).map(|n| n.fr.as_str()),
                "porteur": porteur(perdu.map_or(Scope::Target, |r| r.scope)),
            })
        }
    };
    d["une_fois_par_tour"] = serde_json::json!(effet.once_per_turn);
    d["si"] = serde_json::json!(si);
    d["sous_condition"] = serde_json::json!(sous_condition);
    d
}

/// L'aperçu de toutes les zones du deck, pour le placement de la requête.
pub fn zones_json(request: &Request) -> Result<String, String> {
    zones_avec_bonus(request, 0)
}

/// [`zones_json`], avec `bonus` pour cent de dommages finaux en plus sur
/// chaque lancer : celui des portails de l'Éliotrope, que KrozPortal applique
/// au sort qui ressort du portail de sortie.
pub fn zones_avec_bonus(request: &Request, bonus: u32) -> Result<String, String> {
    let Some(placement) = request.placement.as_ref() else {
        return Err("aucun placement dans la requête".into());
    };
    let build = request.build.normalise();
    let mut ruleset = load_ruleset(build.class)?;
    let resolved = resolve_build(&build)?;
    crate::objets_de_classe::sur_les_regles(&mut ruleset, &resolved);
    // ⚠️ LE MÊME CHEMIN QUE LE SOLVEUR, pour que l'aperçu et le total ne
    // puissent pas compter des ennemis différents. Le plafond de dix vit dans
    // `en_placement`, une seule fois.
    let pose = placement.en_placement();
    let (lanceur, visee, ennemis) = (pose.lanceur, pose.visee, pose.ennemis);
    let plateau = Plateau::de(placement.carte, placement.damier)?;

    // Un moteur mono-cible, uniquement pour lire les fourchettes du sort telles
    // qu'elles sortent du pipeline complet. Les mêmes chiffres que l'infobulle,
    // par construction : c'est le même appel.
    let mut build_moteur = to_engine_build(request, &resolved);
    let profil = build_moteur.profile;
    if bonus > 0 {
        build_moteur.modifiers.push(dofus_engine::BuildModifier {
            id: "portail".into(),
            percent: 100 + bonus,
            when: dofus_engine::When::Always,
        });
    }
    let moteur = Engine::new(
        &ruleset,
        build_moteur,
        Scenario {
            poussees_bloquees: false,
            horizon: 1,
            pm_depenses: 0,
            etalement: 0,
            placement: None,
            // La lignée choisie, allumée tout le combat comme dans la rotation :
            // sa Bellaura lève chaque coup du sort.
            etats_declares: crate::solve::compteur_de_lignee(request, &ruleset).into_iter().collect(),
            targets: 1,
            starting_turn_is_odd: true,
            resistance: dofus_damage::Resistance::NONE,
            prune_spells: false,
            budgets: Vec::new(),
            dominance: true,
            mode: Mode::Expected,
            reach: Reach::Ranged,
        },
    )
    .map_err(|e| e.to_string())?;

    // Le bonus de Portée du build, objets, panoplies et forgemagie. Zéro pour
    // le niveau 200 sans équipement.
    let bonus_portee = resolved.totals.get("range").copied().unwrap_or(0);

    let mut sorts = Vec::new();
    for id in &request.deck {
        let Some(def) = ruleset.spells.iter().find(|s| &s.id == id) else {
            continue;
        };
        // La fourchette du palier de base : celle d'un lancer sec, sans charge
        // accumulée. C'est le seul palier qui ne dépende pas d'un état, donc le
        // seul qu'un aperçu statique puisse afficher sans mentir.
        let table = moteur.damage_table(id);
        let base = table
            .iter()
            .find(|r| r.charges == 0)
            .or_else(|| table.first());
        // Un sort à charges le dit sous ses dégâts, « sans charge accumulée » ;
        // sur les autres, la mention ne dirait rien.
        let a_des_charges = table.iter().any(|r| r.charges > 0);
        let unite = base.and_then(|r| crate::solve::unite_des_charges(&ruleset, r));
        // Le taux de critique de ce sort sur ce build, règle du moteur
        // comprise : à 78 de critique ou plus, tout coup qui peut critiquer
        // critique. La lignée y ajoute le sien (la Bellaura Turquoise).
        let critique = match def.crit.base_rate.known() {
            Some(b) if def.crit.can_crit => {
                moteur
                    .taux_au_depart(dofus_engine::taux_critique(
                        i32::from(*b),
                        resolved.crit_bonus_percent,
                    ))
                    .permille()
                    / 10
            }
            _ => 0,
        };

        // La ligne dont la zone est la plus large décide du dessin : les autres
        // lignes du sort frappent dans une zone incluse.
        let ligne = ligne_dessinee(&ruleset, def);
        let aire = ligne.and_then(|l| l.area.as_ref());
        // Les cases d'où le sort part, vues de la case du lanceur, et ce qui
        // l'empêche de partir sur la case visée. À portée mais hors de vue,
        // une case est « masquée » : le jeu la montre d'un bleu plus pâle.
        let (contraintes, regles) = visee_du_sort(def, bonus_portee, &[]);
        let vue = regles.needs_line_of_sight;
        let (lancables, masquees): (Vec<Case>, Vec<Case>) = contraintes
            .map(|c| {
                plateau
                    .sol()
                    .into_iter()
                    .filter(|&v| visee_permise(lanceur, v, c).is_ok())
                    .partition(|&v| !vue || plateau.en_vue(lanceur, v, &ennemis))
            })
            .unwrap_or_default();
        let portee = serde_json::json!({
            "bornes": contraintes.map(|c| [c.portee_min, c.portee_max]),
            "bonus": if regles.range_boostable { bonus_portee } else { 0 },
            "cases": lancables.iter().map(|c| [c.x, c.y]).collect::<Vec<_>>(),
            "masquees": masquees.iter().map(|c| [c.x, c.y]).collect::<Vec<_>>(),
            "ligne_de_vue": vue,
            "visee": refus_de_visee(regles, contraintes, &plateau, lanceur, visee, &ennemis),
        });
        let Some(aire) = aire else {
            sorts.push(serde_json::json!({
                "sort": id, "nom": def.name.fr, "forme": "P", "cases": [],
                "refus": "sans zone déclarée", "portee": portee,
            }));
            continue;
        };
        // La zone qu'on obtiendrait en visant chacune de ces cases : la page
        // la dessine au survol, AVANT le clic, comme le jeu. Calculée ici et
        // non dans la page, pour que la géométrie reste en un seul endroit.
        let survol: serde_json::Map<String, serde_json::Value> = lancables
            .iter()
            .filter_map(|&v| {
                let t = dofus_grid::tir::tir(
                    aire.shape,
                    u16::from(aire.size.unwrap_or(0)),
                    u16::from(aire.size2),
                    lanceur,
                    v,
                    &[],
                    Contraintes::libre(0, u16::MAX),
                )
                .ok()?;
                let cases: Vec<[i16; 2]> =
                    t.cases.iter().filter(|c| plateau.est_sol(**c)).map(|c| [c.x, c.y]).collect();
                Some((format!("{},{}", v.x, v.y), serde_json::json!(cases)))
            })
            .collect();
        let tir = dofus_grid::tir::tir(
            aire.shape,
            u16::from(aire.size.unwrap_or(0)),
            u16::from(aire.size2),
            lanceur,
            visee,
            &ennemis,
            Contraintes::libre(0, u16::MAX),
        );
        let (cases, touches, refus) = match tir {
            Ok(t) => {
                let plafond = aire.max_targets.map_or(usize::MAX, usize::from).max(1);
                let touches: Vec<serde_json::Value> = t
                    .touches
                    .iter()
                    .take(plafond)
                    .map(|x| {
                        let taux = taux(x.crans, aire.falloff_percent, aire.falloff_steps);
                        serde_json::json!({
                            // Le rang de l'ennemi dans la liste posée, que la
                            // page dessine sur le damier et reprend dans son
                            // tableau.
                            "indice": x.indice,
                            "case": [x.case.x, x.case.y],
                            "eloignement": x.eloignement,
                            "taux": taux,
                            "normal": base.map(|r| {
                                [r.normal.0 * i64::from(taux) / 100,
                                  r.normal.1 * i64::from(taux) / 100]
                            }),
                            "critique": base.and_then(|r| r.critical).map(|c| {
                                [c.0 * i64::from(taux) / 100, c.1 * i64::from(taux) / 100]
                            }),
                        })
                    })
                    .collect();
                // Les cases sont écrêtées au plateau : un cercle de
                // rayon 63, la façon dont le jeu écrit « partout »,
                // ferait huit mille paires de coordonnées. Le nombre
                // annoncé reste celui de la zone entière.
                let proches: Vec<[i16; 2]> = t
                    .cases
                    .iter()
                    .filter(|c| plateau.est_sol(**c))
                    .map(|c| [c.x, c.y])
                    .collect();
                (proches, touches, None)
            }
            // Une forme non dessinée se dit. Le silence ferait croire que le
            // sort ne touche personne, ce qui est faux : il touche, on ne sait
            // simplement pas où.
            Err(e) => (Vec::new(), Vec::new(), Some(format!("{e:?}"))),
        };
        let element = ligne.and_then(|l| element_dessine(l, &profil));
        let depuis = Tir { lanceur, visee, ennemis: &ennemis };
        let mut etats = coups_d_etat(&ruleset, &moteur, &profil, id, &depuis);
        etats.extend(coups_differes(&ruleset, &moteur, &profil, def, &depuis));
        sorts.push(serde_json::json!({
            "sort": id,
            "nom": def.name.fr,
            "element": element,
            "forme": aire.shape.to_string(),
            "taille": aire.size,
            // Un plafond de plusieurs milliers est la façon dont le jeu écrit
            // « sans limite » ; l'afficher tel quel ferait « frappe au plus
            // 8 065 cibles », une phrase que personne ne peut lire.
            "plafond": aire.max_targets.filter(|n| *n <= PLAFOND_LISIBLE),
            "degressive": aire.falloff_percent > 0 && aire.falloff_steps > 0,
            "charges": a_des_charges,
            "unite": unite,
            "cases": cases,
            "touches": touches,
            // Le taux de critique du sort sur ce build, en pour cent.
            "critique": critique,
            "refus": refus,
            "portee": portee,
            "survol": survol,
            // Les coups des états que le sort pose, poison ou glyphe, à côté
            // de ceux du lancer.
            "etats": etats,
        }));
    }
    // Le critique du build pris par le calcul, Dofus écartés compris : la page
    // dit la règle du critique sûr quand il l'atteint.
    Ok(serde_json::json!({
        "sorts": sorts,
        "critique_du_build": resolved.crit_bonus_percent,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requete(deck: &[&str], ennemis: Vec<(i16, i16)>) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": 8,
            "level": 200,
            "invested": { "strength": 400 },
            "deck": deck,
            "horizon": 1,
            "placement": {
                "lanceur": [-6, 0],
                "visee": [0, 0],
                "ennemis": ennemis,
            },
        }))
        .expect("la requête de test doit se lire")
    }

    fn apercu(r: &Request) -> serde_json::Value {
        serde_json::from_str(&zones_json(r).expect("l'aperçu doit se calculer"))
            .expect("l'aperçu doit être du JSON")
    }

    /// Ce que des effets changent à une visée : leurs portées s'ajoutent, une portée
    /// fixée l'emporte, et le dernier a raison des autres.
    #[test]
    fn une_visee_suit_ses_effets() {
        let nue = AimDef::default();
        let mut def = load_ruleset(8).unwrap().spells.swap_remove(0);
        def.range = Some((2, 6));
        def.cast = Some(CastRules { in_line: true, range_boostable: true, needs_taken_cell: true, ..CastRules::default() });
        let portee = |bonus: i32, effets: &[AimDef]| {
            let c = visee_du_sort(&def, bonus, effets).0.unwrap();
            (c.portee_min, c.portee_max)
        };
        let fixe = AimDef { range_boostable: Some(false), ..nue };
        let (deux, trois) = (AimDef { fixed_max_range: Some(2), ..nue }, AimDef { fixed_max_range: Some(3), ..nue });
        for (bonus, effets, attendue) in [
            (3, vec![], (2, 9)),
            (-3, vec![], (2, 3)),
            (-9, vec![], (2, 2)),
            (3, vec![fixe], (2, 6)),
            (3, vec![fixe, AimDef { range_boostable: Some(true), ..nue }], (2, 9)),
            (0, vec![AimDef { max_range: -3, ..nue }, AimDef { max_range: 1, min_range: -1, ..nue }], (1, 4)),
            (0, vec![AimDef { min_range: -5, ..nue }], (0, 6)),
            (3, vec![deux, trois], (2, 3)),
            (3, vec![trois, deux, AimDef { max_range: 5, ..nue }], (2, 2)),
            (0, vec![AimDef { fixed_min_range: Some(4), ..nue }, deux], (4, 4)),
        ] {
            assert_eq!(portee(bonus, &effets), attendue, "{bonus} {effets:?}");
        }
        let (droite, regles) = visee_du_sort(&def, 0, &[]);
        assert!(droite.unwrap().en_ligne && regles.needs_taken_cell && !regles.needs_free_cell);
        let libre = AimDef {
            in_line: Some(false),
            needs_line_of_sight: Some(true),
            needs_free_cell: Some(true),
            needs_taken_cell: Some(false),
            ..nue
        };
        let (partout, regles) = visee_du_sort(&def, 0, &[libre]);
        assert!(!partout.unwrap().en_ligne && regles.needs_line_of_sight);
        assert!(regles.needs_free_cell && !regles.needs_taken_cell);
    }

    /// Chaque sort vise sa meilleure case : la case visée du placement est vide,
    /// mais l'Épée Céleste part d'elle-même sur le groupe d'ennemis, et frappe
    /// autant que si le joueur l'y visait. Hors de portée de tout, elle ne
    /// frappe personne.
    #[test]
    fn chaque_sort_vise_sa_meilleure_case() {
        let rotation = |visee: (i16, i16), ennemis: Vec<(i16, i16)>| -> serde_json::Value {
            let mut r = requete(&["epee_celeste"], ennemis);
            r.placement.as_mut().unwrap().visee = visee;
            let v: serde_json::Value = serde_json::from_str(&crate::solve::solve_json(&r).unwrap()).unwrap();
            v["rotation"].clone()
        };
        let groupe = vec![(-4, 0), (-4, 1), (-3, 0)];
        let a_vide = rotation((0, 0), groupe.clone());
        assert!(a_vide["total"].as_f64().unwrap() > 0.0, "{a_vide}");
        assert_eq!(a_vide["total"], rotation((-4, 0), groupe)["total"]);
        // Ce que la page en montre : le groupe touché, personne hors de portée.
        let epee = &a_vide["placement"]["sorts"]["epee_celeste"];
        assert_eq!(epee["touches"], serde_json::json!([0, 1, 2]), "{epee}");
        assert!(epee["zone"].as_array().unwrap().len() > 1, "{epee}");
        assert_eq!(a_vide["placement"]["hors_de_portee"], serde_json::json!([]));
        let loin = rotation((0, 0), vec![(30, 0), (30, 1)]);
        assert_eq!(loin["total"].as_f64().unwrap(), 0.0);
        assert_eq!(loin["placement"]["sorts"], serde_json::json!({}));
        assert_eq!(loin["placement"]["hors_de_portee"], serde_json::json!([0, 1]));
    }

    /// Hors de portée, un sort ne touche personne, même quand un ennemi se tient
    /// sur la case visée du placement : personne ne bouge, et la Pression (1 à 4
    /// cases) ne part pas de six cases. À trois, elle frappe.
    #[test]
    fn hors_de_portee_un_sort_ne_touche_personne() {
        let total = |lanceur: (i16, i16)| -> f64 {
            let mut r = requete(&["pression"], vec![(0, 0)]);
            r.placement.as_mut().unwrap().lanceur = lanceur;
            let v: serde_json::Value = serde_json::from_str(&crate::solve::solve_json(&r).unwrap()).unwrap();
            v["rotation"]["total"].as_f64().unwrap()
        };
        assert_eq!(total((-6, 0)), 0.0);
        assert!(total((-3, 0)) > 0.0);
    }

    /// Un tour de Flèche de Recul (une case, deux de poussée, portée 1 à 8)
    /// depuis (0, 0), sur le damier de quinze cases, qui va de -7 à 7.
    fn recul(ennemis: Vec<(i16, i16)>) -> serde_json::Value {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 9,
            "level": 200,
            "invested": { "agility": 400 },
            "deck": ["fleche_de_recul"],
            "horizon": 1,
            "placement": { "lanceur": [0, 0], "visee": [0, 0], "ennemis": ennemis },
        }))
        .expect("la requête de test doit se lire");
        let v: serde_json::Value = serde_json::from_str(&crate::solve::solve_json(&r).unwrap()).unwrap();
        v["rotation"].clone()
    }

    /// Les dommages de chaque lancer d'une rotation.
    fn par_lancer(rotation: &serde_json::Value) -> Vec<f64> {
        rotation["turns"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|t| t["casts"].as_array().unwrap().iter().map(|c| c["damage"].as_f64().unwrap()))
            .collect()
    }

    /// Au milieu du damier, rien n'arrête la Flèche de Recul. À une case du
    /// bord, l'ennemi bute et la case qui reste fait ses dommages de poussée ;
    /// contre d'autres ennemis, il bute de toute sa poussée, le premier percuté en
    /// prend la moitié, et celui qui le suit le quart.
    #[test]
    fn une_poussee_bute_sur_le_bord_ou_sur_une_file() {
        let poussee = |cases, rang| f64::from(dofus_damage::degats_de_poussee(200, 0, 0, cases, rang));
        let libre = recul(vec![(3, 0)]);
        let sec = par_lancer(&libre);
        assert!(!sec.is_empty() && sec[0] > 0.0, "{libre}");
        assert_eq!(libre["placement"]["sorts"]["fleche_de_recul"]["butees"], serde_json::json!([]));

        let bord = recul(vec![(6, 0)]);
        assert_eq!(
            bord["placement"]["sorts"]["fleche_de_recul"]["butees"],
            serde_json::json!([{ "pousse": 0, "percute": [], "cases": 1 }])
        );
        assert_eq!(par_lancer(&bord), sec.iter().map(|d| d + poussee(1, 0)).collect::<Vec<_>>());

        // Le quatrième est au-delà des deux cases de la poussée.
        let file = recul(vec![(3, 0), (4, 0), (5, 0), (6, 0)]);
        assert_eq!(
            file["placement"]["sorts"]["fleche_de_recul"]["butees"],
            serde_json::json!([{ "pousse": 0, "percute": [1, 2], "cases": 2 }])
        );
        assert_eq!(file["placement"]["hors_de_portee"], serde_json::json!([3]));
        assert_eq!(
            par_lancer(&file),
            sec.iter().map(|d| d + poussee(2, 0) + poussee(2, 1) + poussee(2, 2)).collect::<Vec<_>>()
        );
    }

    /// Une arme qui repousse bute sur la carte comme un sort : la Flamberge du Dark Vlad,
    /// deux cases, avec les Dommages Poussée qu'elle donne.
    #[test]
    fn la_poussee_d_une_arme_bute_sur_la_carte() {
        let mut items = vec![0u32; 17];
        items[8] = 30861;
        let requete = |ennemis: Vec<(i16, i16)>| -> Request {
            serde_json::from_value(serde_json::json!({
                "class": 8, "level": 200, "items": items, "invested": { "intelligence": 400 },
                "deck": ["arme"], "horizon": 1,
                "placement": { "lanceur": [0, 0], "visee": [0, 0], "ennemis": ennemis },
            }))
            .expect("la requête de test doit se lire")
        };
        let coup = |ennemis: Vec<(i16, i16)>| {
            let r = requete(ennemis);
            let v: serde_json::Value = serde_json::from_str(&crate::solve::solve_json(&r).unwrap()).unwrap();
            (par_lancer(&v["rotation"]), v["rotation"]["placement"]["sorts"]["arme"]["butees"].clone())
        };
        let (libre, butees) = coup(vec![(1, 0)]);
        assert_eq!((libre.len(), butees), (1, serde_json::json!([])));
        let (barree, butees) = coup(vec![(1, 0), (3, 0)]);
        assert_eq!(butees, serde_json::json!([{ "pousse": 0, "percute": [1], "cases": 1 }]));
        let dommages = crate::solve::resolve_build(&requete(vec![]).build).unwrap().profile.push_damage;
        assert!(dommages > 0);
        let poussee = |rang| f64::from(dofus_damage::degats_de_poussee(200, dommages, 0, 1, rang));
        assert_eq!(barree, [libre[0] + poussee(0) + poussee(1)]);
    }

    /// L'Éternel Cauchemar naît des dommages de poussée, pas de la poussée : au milieu
    /// du damier, la seconde Flèche de Recul frappe comme la première ; au bord, elle a
    /// 100 Puissance de plus.
    #[test]
    fn une_poussee_qui_ne_bute_pas_n_arme_pas_le_cauchemar() {
        let lancers = |cauchemar: bool, puissance: i32, ennemi: (i16, i16)| {
            let mut items = vec![0u32; 17];
            items[11] = if cauchemar { 26066 } else { 0 };
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 9, "level": 200, "items": items,
                "invested": { "agility": 400, "power": puissance }, "deck": ["fleche_de_recul"], "horizon": 1,
                "placement": { "lanceur": [0, 0], "visee": [0, 0], "ennemis": [ennemi] },
            }))
            .expect("la requête de test doit se lire");
            let v: serde_json::Value = serde_json::from_str(&crate::solve::solve_json(&r).unwrap()).unwrap();
            par_lancer(&v["rotation"])
        };
        let (milieu, bord) = ((3, 0), (6, 0));
        let nus = lancers(false, 0, milieu);
        assert_eq!(nus.len(), 2);
        assert_eq!(lancers(true, 0, milieu), nus);
        let (sans, armes) = (lancers(false, 0, bord), lancers(false, 100, bord));
        assert!(armes[1] > sans[1]);
        assert_eq!(lancers(true, 0, bord), [sans[0], armes[1]]);
        // À une case du bord, la Flèche de Barrage pousse d'une case sans buter, la
        // Flèche de Recul bute.
        let recul_apres = |premier: &str, cauchemar: bool| {
            let mut items = vec![0u32; 17];
            items[11] = if cauchemar { 26066 } else { 0 };
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 9, "level": 200, "items": items, "invested": { "agility": 400 },
                "deck": ["fleche_de_barrage", "fleche_de_recul"], "horizon": 1,
                "placement": { "lanceur": [0, 0], "visee": [0, 0], "ennemis": [bord] },
            }))
            .unwrap();
            let tour = vec![premier.to_string(), "fleche_de_recul".to_string()];
            crate::solve::rejouer(&r, &[tour]).unwrap().turns[0].casts[1].damage
        };
        assert_eq!(recul_apres("fleche_de_barrage", true), recul_apres("fleche_de_barrage", false));
        assert!(recul_apres("fleche_de_recul", true) > recul_apres("fleche_de_recul", false));
    }

    /// Deux ennemis que la Flèche de Recul touche autant : elle vise celui
    /// qu'elle écrase contre le bord, et non le premier du plateau, que ses deux
    /// cases de poussée n'amènent contre rien.
    #[test]
    fn a_touches_egales_la_poussee_qui_bute_decide_de_la_visee() {
        let rotation = recul(vec![(3, 2), (6, 0)]);
        let recul = &rotation["placement"]["sorts"]["fleche_de_recul"];
        assert_eq!(recul["visee"], serde_json::json!([6, 0]), "{recul}");
        assert_eq!(recul["butees"], serde_json::json!([{ "pousse": 1, "percute": [], "cases": 1 }]));
    }

    /// La Violence du Iop repousse de quatre cases tout ce qui se tient à deux
    /// cases d'elle. Le plus éloigné part le premier : l'ennemi collé derrière
    /// lui suit sans buter. Au bord du damier, le plus éloigné bute sur le bord,
    /// et l'autre sur lui.
    #[test]
    fn le_plus_eloigne_part_le_premier() {
        let ruleset = crate::solve::load_ruleset(8).unwrap();
        let violence = ruleset.spells.iter().find(|s| s.id == "violence").unwrap();
        let plateau = Plateau::de(None, None).unwrap();
        let butees = |ici: Case, ennemis: &[Case]| {
            let mut toutes = poussees(violence, &etats_du_lanceur(&ruleset), &plateau, ici, ici, ennemis);
            assert_eq!(toutes.len(), 1, "aucun état n'y change rien");
            toutes.remove(0).1
        };
        assert_eq!(butees(Case::new(0, 0), &[Case::new(1, 0), Case::new(2, 0)]), vec![]);
        assert_eq!(
            butees(Case::new(5, 0), &[Case::new(6, 0), Case::new(7, 0)]),
            vec![
                Butee { qui: Qui::Ennemi(1), cases: 4, file: vec![] },
                Butee { qui: Qui::Ennemi(0), cases: 4, file: vec![Qui::Ennemi(1)] },
            ]
        );
    }

    /// Un tour du Pandawa posé en `moi`, douze PA, 400 dans chaque caractéristique.
    fn pandawa(moi: (i16, i16), ennemis: &[(i16, i16)], deck: &[&str]) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": 12, "level": 200, "horizon": 1, "deck": deck,
            "invested": { "strength": 400, "intelligence": 400, "chance": 400, "agility": 400 },
            "ajout": { "stat": "pa", "montant": 5 },
            "placement": { "lanceur": moi, "visee": ennemis[0], "ennemis": ennemis },
        }))
        .expect("la requête de test doit se lire")
    }

    fn rotation(r: &Request) -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_str(&crate::solve::solve_json(r).unwrap()).unwrap();
        v["rotation"].clone()
    }

    /// Les lancers rejoués dans cet ordre, et les dégâts de chacun.
    fn rejoues(r: &Request, tour: &[&str]) -> Vec<f64> {
        let tour = tour.iter().map(|s| s.to_string()).collect();
        let joues = crate::solve::rejouer(r, &[tour]).unwrap_or_else(|e| panic!("{e}"));
        joues.turns[0].casts.iter().map(|c| c.damage.as_f64()).collect()
    }

    /// Le Pandawa porte l'ennemi à son contact et le jette au milieu des autres : la case où
    /// il se tenait est libre, il ne cache plus rien, et il prend le coup à plein. La page
    /// sait qui part, d'où et vers où.
    #[test]
    fn un_ennemi_porte_se_jette_au_milieu_des_autres() {
        for jet in ["propulsion", "pandikulation", "eau_de_vie"] {
            let seul = rejoues(&pandawa((0, 0), &[(1, 0)], &["karcham", jet]), &["karcham", jet])[1];
            assert!(seul > 0.0, "{jet}");
            // Le second se tient derrière le premier : il est visible dès qu'on porte.
            let r = rotation(&pandawa((0, 0), &[(1, 0), (2, 0)], &["karcham", jet]));
            let coup = par_lancer(&r)[1];
            assert!((coup / seul - 1.9).abs() < 0.01, "{jet} : {coup} contre {seul}");
            let trois = par_lancer(&rotation(&pandawa((0, 0), &[(1, 0), (3, 1), (4, 0)], &["karcham", jet])));
            assert!((trois[1] / seul - 2.8).abs() < 0.01, "{jet} : {trois:?}");

            let sorts = r["placement"]["sorts"].as_object().unwrap();
            let cle = format!("{jet} (ennemi jeté)");
            assert!(sorts.len() == 2 && sorts.contains_key(&cle), "aucun objet à jeter : {sorts:?}");
            assert_eq!((&sorts[&cle]["jete"], &sorts[&cle]["porte"]), (&serde_json::json!(0), &serde_json::json!(false)));
            assert_eq!(sorts[&cle]["touches"], serde_json::json!([0, 1]));
            assert_eq!((&sorts["karcham"]["jete"], &sorts["karcham"]["porte"]), (&serde_json::Value::Null, &serde_json::json!(true)));
            assert_eq!(sorts["karcham"]["visee"], serde_json::json!([1, 0]));
            let vises: Vec<&serde_json::Value> =
                r["turns"][0]["casts"].as_array().unwrap().iter().map(|c| &c["vise"]).collect();
            assert_eq!(vises, [&serde_json::json!("karcham"), &serde_json::json!(cle)]);
        }
        // Brancard frappe tout le couloir jusqu'à la case où l'ennemi tombe, lui compris.
        let couloir = |ennemis: &[(i16, i16)]| rotation(&pandawa((0, 0), ennemis, &["karcham", "brancard"]));
        let (un, deux) = (couloir(&[(1, 0)]), couloir(&[(1, 0), (3, 0)]));
        assert_eq!(par_lancer(&deux)[1], 2.0 * par_lancer(&un)[1]);
        assert_eq!(deux["placement"]["sorts"]["brancard (ennemi jeté)"]["touches"], serde_json::json!([0, 1]));
        // Personne au contact : rien à porter, donc rien à jeter.
        let loin = rotation(&pandawa((0, 0), &[(3, 0), (4, 0)], &["karcham", "propulsion"]));
        assert_eq!(par_lancer(&loin), Vec::<f64>::new());
        assert_eq!(loin["placement"]["sorts"], serde_json::json!({}));
    }

    /// Un Bambou ou un Tonneau se jette sur une case libre, à portée, sans ennemi au contact ;
    /// les poser et les porter ne vise personne.
    #[test]
    fn un_objet_se_jette_a_cote_des_ennemis() {
        let porter = "Karcham (le Bambou)";
        let deck = ["bambou", "karcham", "eau_de_vie"];
        let plein = rejoues(&pandawa((0, 0), &[(1, 0)], &deck), &["Karcham (un ennemi)", "eau_de_vie"])[1];
        let r = pandawa((0, 0), &[(3, 0), (4, 1)], &deck);
        let coup = rejoues(&r, &["bambou", porter, "eau_de_vie"])[2];
        assert!((coup / plein - 1.8).abs() < 0.01, "{coup} contre {plein}");
        let r = rotation(&r);
        assert_eq!(par_lancer(&r).last(), Some(&coup));
        let vises: Vec<Option<&str>> = r["turns"][0]["casts"].as_array().unwrap().iter().map(|c| c["vise"].as_str()).collect();
        assert_eq!(vises, [None, None, Some("eau_de_vie")]);
        let sorts = &r["placement"]["sorts"];
        for absente in ["bambou", porter, "karcham", "Karcham (un ennemi)", "eau_de_vie (ennemi jeté)"] {
            assert!(sorts.get(absente).is_none(), "{absente} : {sorts}");
        }
        assert_eq!((&sorts["eau_de_vie"]["jete"], &sorts["eau_de_vie"]["touches"]), (&serde_json::Value::Null, &serde_json::json!([0, 1])));
        assert!(![[3, 0], [4, 1]].contains(&[0, 1].map(|i| sorts["eau_de_vie"]["visee"][i].as_i64().unwrap())));

        // Avec quelqu'un au contact, chacun a sa case, et chaque lancer dit la sienne.
        let r = pandawa((0, 0), &[(1, 0), (2, 0)], &["ebriete", "chamrak", "propulsion"]);
        let placement = &rotation(&r)["placement"]["sorts"];
        let cles: Vec<&String> = placement.as_object().unwrap().keys().collect();
        assert_eq!(cles, ["Chamrak (jeter le Tonneau)", "Chamrak (un ennemi)", "propulsion", "propulsion (ennemi jeté)"]);
        let ennemi = rejoues(&r, &["Chamrak (un ennemi)", "propulsion"])[1];
        let objet = rejoues(&r, &["ebriete", "Chamrak (le Tonneau de l'Ébriété)", "propulsion"])[2];
        assert!(ennemi > 0.0 && objet > 0.0 && ennemi != objet);
    }

    /// Le Tonneau jeté part aussi loin qu'un ennemi porté : six cases pour Karcham, quatre pour
    /// Chamrak, puis deux cases d'éclat.
    #[test]
    fn un_tonneau_se_jette_a_la_portee_du_porteur() {
        for (sort, nom, portee) in [("karcham", "Karcham", 6), ("chamrak", "Chamrak", 4)] {
            let tour = ["ebriete", &format!("{nom} (le Tonneau de l'Ébriété)"), &format!("{nom} (jeter le Tonneau)")];
            let a = |distance: i16| rejoues(&pandawa((-4, 0), &[(distance - 4, 0)], &["ebriete", sort]), &tour)[2];
            assert!(a(portee + 2) > 0.0, "{nom}");
            assert_eq!(a(portee + 3), 0.0, "{nom}");
        }
    }

    /// Chaque façon de lancer a sa case : le Javelot-foudre plante la Lance sur une case libre
    /// et rebondit sur un monstre.
    #[test]
    fn chaque_facon_de_lancer_vise_sa_case() {
        for ennemis in [&[(3, 0)][..], &[(3, 0), (4, 0)], &[(2, 0), (4, 0), (5, 1)]] {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 20, "level": 200, "invested": { "chance": 400 }, "deck": ["javelot_foudre"], "horizon": 1,
                "placement": { "lanceur": [0, 0], "visee": [0, 0], "ennemis": ennemis },
            }))
            .unwrap();
            let sorts = &rotation(&r)["placement"]["sorts"];
            let occupee = |facon: &str| {
                let v = case(&sorts[format!("Javelot-foudre ({facon})")]["visee"]);
                ennemis.iter().any(|&(x, y)| Case::new(x, y) == v)
            };
            assert_eq!((occupee("planter la Lance"), occupee("sur un monstre")), (false, true), "{ennemis:?} : {sorts}");
        }
    }

    /// Une poussée qui bute autour d'un ennemi jeté arme l'Éternel Cauchemar comme une autre.
    #[test]
    fn un_jet_qui_fait_buter_arme_le_cauchemar() {
        let tour = ["karcham", "propulsion", "karcham", "eau_de_vie"];
        let dernier = |ennemis: &[(i16, i16)], cauchemar: bool| {
            let mut r = pandawa((3, 0), ennemis, &["karcham", "propulsion", "eau_de_vie"]);
            r.build.items = vec![0; 17];
            r.build.items[11] = if cauchemar { 26066 } else { 0 };
            rejoues(&r, &tour)[3]
        };
        let (au_bord, au_large) = ([(2, 0), (3, 1), (7, 0)], [(2, 0), (3, 1)]);
        assert!(dernier(&au_bord, true) > dernier(&au_bord, false));
        assert_eq!(dernier(&au_large, true), dernier(&au_large, false));
    }

    /// Propulsion repousse d'une case ce qui entoure l'impact, qu'on jette un ennemi ou un
    /// objet : contre le bord, l'ennemi bute.
    #[test]
    fn un_jet_repousse_autour_de_l_impact() {
        let poussee = f64::from(dofus_damage::degats_de_poussee(200, 0, 0, 1, 0));
        let deck = ["bambou", "karcham", "propulsion"];
        let r = pandawa((3, 0), &[(2, 0), (7, 0)], &deck);
        let seul = rejoues(&pandawa((3, 0), &[(2, 0)], &deck), &["Karcham (un ennemi)", "propulsion"])[1];
        let ennemi = rejoues(&r, &["Karcham (un ennemi)", "propulsion"])[1];
        assert!((ennemi - seul * 1.9 - poussee).abs() < 1.0, "{ennemi} contre {seul}");
        let objet = rejoues(&r, &["bambou", "Karcham (le Bambou)", "propulsion"])[2];
        assert!((objet - seul * 0.9 - poussee).abs() < 1.0, "{objet} contre {seul}");
        let sorts = &rotation(&r)["placement"]["sorts"];
        let bute = serde_json::json!([{ "pousse": 1, "percute": [], "cases": 1 }]);
        assert_eq!((&sorts["propulsion"]["butees"], &sorts["propulsion (ennemi jeté)"]["butees"]), (&bute, &bute));
    }

    /// Le Pandawa sobre pousse plus loin : contre le bord, chaque état donne ses
    /// propres cases, et le moteur ne compte que celles de l'état du moment.
    #[test]
    fn une_poussee_se_lit_dans_l_etat_du_lanceur() {
        let ruleset = crate::solve::load_ruleset(12).unwrap();
        let suivis = etats_du_lanceur(&ruleset);
        let plateau = Plateau::de(None, None).unwrap();
        let vague = ruleset.spells.iter().find(|s| s.name.fr == "Vague à Lame").unwrap();
        let (moi, lui) = (Case::new(5, 0), Case::new(7, 0));
        let toutes = poussees(vague, &suivis, &plateau, moi, lui, &[lui]);
        assert_eq!(toutes.len(), 2, "sobre ou non : {toutes:?}");
        let cases = |sobre: bool| -> i32 {
            toutes.iter().filter(|(e, _)| e.contains(&(3531, sobre))).flat_map(|(_, b)| b).map(|b| b.cases).sum()
        };
        assert!(cases(true) > cases(false), "{toutes:?}");
    }

    /// Le tableau `[x, y]` du JSON, en case.
    fn case(v: &serde_json::Value) -> Case {
        Case::new(
            i16::try_from(v[0].as_i64().unwrap()).unwrap(),
            i16::try_from(v[1].as_i64().unwrap()).unwrap(),
        )
    }

    /// La zone se dessine avant qu'on pose un ennemi : la réponse porte la zone, la
    /// portée et le survol, et personne n'est touché.
    #[test]
    fn la_zone_et_la_portee_se_dessinent_sans_ennemi() {
        let vu = apercu(&requete(&["epee_de_iop"], vec![]));
        let s = &vu["sorts"][0];
        assert!(!s["cases"].as_array().unwrap().is_empty(), "{s}");
        assert!(s["touches"].as_array().unwrap().is_empty(), "{s}");
        let bornes = &s["portee"]["bornes"];
        let (min, max) = (bornes[0].as_u64().unwrap(), bornes[1].as_u64().unwrap());
        let lanceur = Case::new(-6, 0);
        let cases: Vec<Case> = s["portee"]["cases"].as_array().unwrap().iter().map(case).collect();
        assert!(!cases.is_empty());
        for c in &cases {
            let d = u64::from(lanceur.distance(*c));
            assert!((min..=max).contains(&d), "{c:?} à {d} cases hors de {min}..{max}");
        }
        // Toute case du damier à bonne distance y est : la portée n'en oublie pas.
        let attendues = (-6..=6i16)
            .flat_map(|y| (-6..=6i16).map(move |x| Case::new(x, y)))
            .filter(|c| (min..=max).contains(&u64::from(lanceur.distance(*c))))
            .count();
        let axe = &s["portee"];
        if axe["bornes"].is_array() && cases.len() != attendues {
            // Un sort en ligne ou en diagonale en garde moins, jamais plus.
            assert!(cases.len() < attendues);
        }
    }

    /// Le survol d'une case montre exactement la zone qu'on obtient en la
    /// visant : c'est le même calcul, et le clic ne doit rien changer au
    /// dessin qu'on vient de voir.
    #[test]
    fn le_survol_montre_la_zone_du_clic() {
        let vu = apercu(&requete(&["epee_de_iop"], vec![]));
        let survol = vu["sorts"][0]["survol"].as_object().unwrap().clone();
        assert!(!survol.is_empty());
        for cle in ["-3,0", "-2,1", "-6,3"] {
            let Some(vue) = survol.get(cle) else { continue };
            let (x, y) = cle.split_once(',').unwrap();
            let mut r = requete(&["epee_de_iop"], vec![]);
            r.placement.as_mut().unwrap().visee = (x.parse().unwrap(), y.parse().unwrap());
            let clic = apercu(&r);
            let mut attendu: Vec<Case> = clic["sorts"][0]["cases"]
                .as_array()
                .unwrap()
                .iter()
                .map(case)
                .filter(|c| Plateau::de(None, None).unwrap().est_sol(*c))
                .collect();
            let mut montre: Vec<Case> = vue.as_array().unwrap().iter().map(case).collect();
            attendu.sort_by_key(|c| (c.x, c.y));
            montre.sort_by_key(|c| (c.x, c.y));
            assert_eq!(montre, attendu, "survol de {cle}");
        }
    }

    /// Une visée hors de portée se dit, chiffres compris ; le bonus de Portée
    /// du build l'allonge. L'Épée de Iop part de 0 à 8 cases, en ligne.
    #[test]
    fn la_visee_hors_de_portee_se_dit_et_la_portee_du_build_compte() {
        let visant = |visee: (i16, i16), portee_du_build: i32| {
            let mut r = requete(&["epee_de_iop"], vec![(0, 0)]);
            r.placement.as_mut().unwrap().visee = visee;
            if portee_du_build != 0 {
                r.build.invested.insert("range".into(), portee_du_build);
            }
            apercu(&r)["sorts"][0].clone()
        };
        let s = visant((3, 0), 0);
        assert_eq!(s["portee"]["bornes"], serde_json::json!([0, 8]), "{s}");
        assert_eq!(s["portee"]["visee"]["motif"], "trop_loin", "{s}");
        assert_eq!(s["portee"]["visee"]["distance"], 9);
        assert_eq!(s["portee"]["visee"]["limite"], 8);
        // Hors de la ligne, à portée pourtant.
        let s = visant((-4, 2), 0);
        assert_eq!(s["portee"]["visee"]["motif"], "hors_axe", "{s}");

        // Sa portée ne se modifie pas : le bonus du build n'y change rien.
        let s = visant((3, 0), 6);
        assert_eq!(s["portee"]["bonus"], 0, "{s}");
        assert_eq!(s["portee"]["bornes"], serde_json::json!([0, 8]));
    }

    /// Le critique se lit sur la carte comme dans la rotation : à 78 de
    /// critique au build, le sort critique à coup sûr et sa fourchette
    /// critique arrive avec la normale.
    #[test]
    fn la_zone_donne_le_critique_et_son_taux() {
        let critique_au_build = |crit: i32| {
            let mut r = requete(&["epee_de_iop"], vec![(0, 0)]);
            r.build.invested.insert("critical_rate".into(), crit);
            apercu(&r)["sorts"][0].clone()
        };
        let sur = critique_au_build(80);
        assert_eq!(sur["critique"], 100, "{sur}");
        let t = &sur["touches"][0];
        let (n, c) = (&t["normal"], &t["critique"]);
        assert!(c[0].as_i64().unwrap() > n[0].as_i64().unwrap(), "{t}");
        assert!(c[1].as_i64().unwrap() > n[1].as_i64().unwrap(), "{t}");
        // Sous le seuil, le taux du sort plus celui du build, et pas cent.
        let bas = critique_au_build(10);
        let taux = bas["critique"].as_i64().unwrap();
        assert!(taux > 10 && taux < 100, "{bas}");
    }

    /// La réponse porte le critique du build pris par le calcul : KrozZone y
    /// lit si la règle du critique sûr s'applique, pour la dire.
    #[test]
    fn la_zone_dit_le_critique_du_build() {
        for crit in [10, 80] {
            let mut r = requete(&["epee_de_iop"], vec![(0, 0)]);
            r.build.invested.insert("critical_rate".into(), crit);
            assert_eq!(apercu(&r)["critique_du_build"], crit);
        }
    }

    /// La lignée du Bellaphone compte dans la zone comme dans la rotation : la
    /// Bellaura Pourpre vaut 80 de Puissance au build, l'Ébène 7 % de dommages
    /// subis, la Turquoise dix points de critique. L'Ocre ne change pas un coup,
    /// et une lignée que la classe ne connaît pas n'y fait rien.
    #[test]
    fn la_lignee_compte_dans_la_zone() {
        let zone = |classe: u8, lignee: Option<u8>, puissance: i32| -> serde_json::Value {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": classe,
                "level": 200,
                "invested": { "chance": 400 },
                "fmGlobal": { "pu": puissance },
                "deck": [if classe == 21 { "plongeon" } else { "epee_de_iop" }],
                "lignee": lignee,
                "placement": { "lanceur": [-2, 0], "visee": [0, 0], "ennemis": [[0, 0]] },
            }))
            .expect("la requête de test doit se lire");
            apercu(&r)["sorts"][0].clone()
        };
        let coup = |z: &serde_json::Value| -> Vec<i64> {
            z["touches"][0]["normal"].as_array().expect("un coup").iter().map(|v| v.as_i64().unwrap()).collect()
        };
        let sans = zone(21, None, 0);
        assert!(coup(&sans)[0] > 0, "{sans}");
        assert_eq!(coup(&zone(21, Some(14), 0)), coup(&zone(21, None, 80)));
        assert_ne!(coup(&zone(21, Some(14), 0)), coup(&sans));
        let ebene = coup(&zone(21, Some(11), 0));
        for (a, b) in coup(&sans).into_iter().zip(ebene) {
            assert!(b > a && b <= a * 107 / 100 + 1, "{a} sous l'Ébène : {b}");
        }
        let turquoise = zone(21, Some(15), 0);
        let taux = sans["critique"].as_i64().unwrap();
        assert!(taux > 0 && taux < 90, "{sans}");
        assert_eq!(turquoise["critique"].as_i64().unwrap(), taux + 10, "{turquoise}");
        assert_eq!(coup(&turquoise), coup(&sans));
        assert_eq!(zone(21, Some(16), 0), sans);
        assert_eq!(zone(8, Some(14), 0), zone(8, None, 0));
    }

    /// Des dégâts en pourcentage de vie se montrent comme les autres, un seul
    /// montant au lieu d'une fourchette : 10 % des 1 050 points de vie de la
    /// Transfusion, un quart de ceux de la Mascarade.
    #[test]
    fn les_degats_en_pourcentage_de_vie_se_montrent() {
        for (classe, sort, attendu) in [(11, "transfusion", 105), (14, "mascarade", 262)] {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": classe, "level": 200, "deck": [sort],
                "placement": { "lanceur": [-1, 0], "visee": [0, 0], "ennemis": [[0, 0]] },
            }))
            .expect("la requête de test doit se lire");
            let z = apercu(&r)["sorts"][0].clone();
            assert_eq!(z["touches"][0]["normal"], serde_json::json!([attendu, attendu]), "{sort} : {z}");
        }
    }

    /// Chœur Cristallin montre son coup sans Pilier, celui que donne le Bellaphone
    /// seul dans sa Bellaura. Les Piliers de la Terre montrent leur frappe du
    /// lancer, sans l'explosion, que seul un réglage de la rotation compte.
    #[test]
    fn choeur_cristallin_et_les_piliers_dans_krozzone() {
        let zone = |sort: &str| -> serde_json::Value {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "deck": [sort], "lignee": 16,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "placement": { "lanceur": [0, 0], "visee": [0, 0], "ennemis": [[0, 0]] },
            }))
            .expect("la requête de test doit se lire");
            apercu(&r)["sorts"][0].clone()
        };
        let choeur = zone("choeur_cristallin");
        assert_eq!(choeur["touches"][0]["normal"], serde_json::json!([140, 156]), "{choeur}");
        assert_eq!(choeur["touches"][0]["critique"], serde_json::json!([164, 184]), "{choeur}");
        assert_eq!((&choeur["charges"], &choeur["unite"]), (&serde_json::json!(true), &serde_json::json!("Pilier")));
        let piliers = zone("piliers_de_la_terre");
        assert_eq!(piliers["touches"][0]["normal"], serde_json::json!([172, 188]), "{piliers}");
        assert_eq!(piliers["etats"], serde_json::json!([]), "{piliers}");
    }

    /// Sur un sort dont la portée se modifie, le bonus du build l'allonge et
    /// les cases bleues suivent.
    #[test]
    fn la_portee_du_build_allonge_un_sort_modifiable() {
        let rs = load_ruleset(8).unwrap();
        let def = rs
            .spells
            .iter()
            .find(|s| {
                s.lines.iter().any(|l| l.area.is_some())
                    && s.cast.is_some_and(|c| c.range_boostable && !c.in_line && !c.in_diagonal)
                    && s.range.is_some_and(|(min, max)| min <= 1 && max <= 6)
            })
            .expect("un sort de Iop à zone et à portée modifiable");
        let (min, max) = def.range.unwrap();
        let portee = |bonus: i32| {
            let mut r = requete(&[def.id.as_str()], vec![]);
            if bonus != 0 {
                r.build.invested.insert("range".into(), bonus);
            }
            apercu(&r)["sorts"][0]["portee"].clone()
        };
        let nu = portee(0);
        let long = portee(2);
        assert_eq!(nu["bornes"], serde_json::json!([min, max]), "{}", def.id);
        assert_eq!(long["bornes"], serde_json::json!([min, max + 2]), "{}", def.id);
        assert_eq!(long["bonus"], 2);
        assert!(
            long["cases"].as_array().unwrap().len() > nu["cases"].as_array().unwrap().len(),
            "{}",
            def.id
        );
    }

    /// Le test qui justifie la recopie de `taux` : le rapport des deux totaux du
    /// moteur, avec les ennemis posés et avec un seul sur l'impact, vaut la somme des
    /// taux que l'aperçu annonce. Les deux chemins ne partagent aucune ligne de code.
    #[test]
    fn les_taux_de_l_apercu_sont_ceux_que_le_moteur_applique() {
        // L'Épée de Iop : croix de rayon 3. Trois ennemis dedans, à zéro, une
        // et trois cases, plus un quatrième en diagonale que la croix rate.
        let r = requete(&["epee_de_iop"], vec![(0, 0), (0, 1), (0, 3), (1, 1)]);
        let vu = apercu(&r);
        let touches = vu["sorts"][0]["touches"].as_array().unwrap();
        assert_eq!(
            touches.len(),
            3,
            "la diagonale n'est pas sur la croix : {touches:?}"
        );
        let somme: u64 = touches.iter().map(|t| t["taux"].as_u64().unwrap()).sum();
        assert_eq!(somme, 100 + 90 + 70, "les taux annoncés");

        let solde = |req: &Request| {
            crate::solve::run(req)
                .expect("le solveur doit tourner")
                .solution
                .total
                .as_f64()
        };
        let seul = requete(&["epee_de_iop"], vec![(0, 0)]);
        let attendu = solde(&seul) * somme as f64 / 100.0;
        let mesure = solde(&r);
        assert!(
            (mesure - attendu).abs() < 2.0,
            "le moteur doit appliquer exactement les taux annoncés : il rend \
             {mesure:.1} là où l'aperçu promet {attendu:.1}"
        );
    }

    /// Une zone percée ou un anneau frappe à plein son premier rang : un ennemi posé
    /// là prend, dans l'aperçu comme dans la rotation, ce que le sort inflige sans
    /// placement.
    #[test]
    fn le_premier_rang_d_une_zone_percee_ne_perd_rien() {
        let mut vus = Vec::new();
        for classe in (1..=18u32).chain([20, 21]) {
            let regles = load_ruleset(classe).unwrap();
            for sort in &regles.spells {
                let Some(aire) = sort.lines.first().and_then(|l| l.area.as_ref()) else {
                    continue;
                };
                let percee = aire.falloff_percent > 0
                    && match aire.shape {
                        'O' => aire.size.unwrap_or(0) > 1,
                        'C' | 'Q' | '+' | 'X' => aire.size2 > 0,
                        _ => false,
                    };
                if !percee || sort.lines.iter().any(|l| l.area.as_ref() != Some(aire)) || !sort.modes.is_empty() {
                    continue;
                }
                let premier = dofus_grid::cases_de_zone(
                    aire.shape,
                    u16::from(aire.size.unwrap_or(0)),
                    u16::from(aire.size2),
                    Case::new(0, 0),
                    (1, 0),
                )
                .unwrap()
                .into_iter()
                .min_by_key(|c| (c.distance(Case::new(0, 0)), c.x, c.y))
                .unwrap();
                let mut r = requete(&[&sort.id], vec![(premier.x, premier.y)]);
                r.build.class = classe;
                // À portée de l'impact, la rotation visant d'elle-même, et hors du
                // chemin d'un ennemi poussé.
                let (mini, maxi) = sort.range.unwrap_or((1, 6));
                r.placement.as_mut().unwrap().lanceur = (0, -i16::from(maxi.min(4).max(mini)));
                let touches = apercu(&r)["sorts"][0]["touches"].clone();
                assert_eq!(touches[0]["taux"], 100, "{classe} {} : {touches}", sort.id);
                let total = |r: &Request| crate::solve::run(r).unwrap().solution.total.as_f64();
                let pose = total(&r);
                r.placement = None;
                let plein = total(&r);
                if pose == 0.0 || plein == 0.0 {
                    continue;
                }
                assert!((pose - plein).abs() < 2.0, "{classe} {} : {pose:.1} au lieu de {plein:.1}", sort.id);
                vus.push(sort.id.clone());
            }
        }
        assert!(vus.len() >= 14, "contrôle trop maigre : {vus:?}");
    }

    /// La fourche : sept cases pour le Trident de la Mer.
    #[test]
    fn la_fourche_du_trident_se_dessine() {
        let mut r = requete(&["epee_de_iop"], vec![(0, 0)]);
        r.build.class = 20; // Forgelance
        r.deck = vec!["trident_de_la_mer".into()];
        let vu = apercu(&r);
        let sort = &vu["sorts"][0];
        assert!(sort["refus"].is_null(), "{sort}");
        assert_eq!(sort["cases"].as_array().unwrap().len(), 7, "{sort}");
    }

    /// Aucune zone du parc ne va au-delà de son plafond de crans : ses cases les
    /// plus lointaines perdent encore à chaque rang. La mesure se fait sur les cases
    /// dessinées, une taille ne disant pas combien de crans une forme compte.
    #[test]
    fn aucune_zone_ne_depasse_son_plafond_de_crans() {
        let mut degressives = 0;
        let mut non_dessinees = 0;
        let mut mordues: Vec<(String, char, u16, u8)> = Vec::new();
        for classe in 1..=21u32 {
            let Ok(snap) = crate::solve::snapshot_for(classe) else {
                continue;
            };
            for spell in &snap.spells {
                for niveau in &spell.levels {
                    let lignes = niveau
                        .normal_lines
                        .iter()
                        .chain(niveau.critical_lines.iter())
                        .chain(niveau.placed_lines.iter())
                        .chain(niveau.placed_critical_lines.iter());
                    for ligne in lignes {
                        let Some(z) = ligne.zone else { continue };
                        if z.falloff_steps == 0 || z.falloff_percent == 0 {
                            continue;
                        }
                        degressives += 1;
                        let Some(cases) = dofus_grid::cases_de_zone(
                            z.shape,
                            u16::from(z.size.unwrap_or(0)),
                            u16::from(z.size2),
                            Case::new(0, 0),
                            (1, 0),
                        ) else {
                            non_dessinees += 1;
                            continue;
                        };
                        let loin = cases
                            .iter()
                            .map(|c| {
                                dofus_grid::crans_de_perte(
                                    z.shape,
                                    u16::from(z.size.unwrap_or(0)),
                                    u16::from(z.size2),
                                    Case::new(0, 0),
                                    (1, 0),
                                    *c,
                                )
                            })
                            .max()
                            .unwrap_or(0);
                        if loin > u16::from(z.falloff_steps) {
                            let e = (spell.name.fr.clone(), z.shape, loin, z.falloff_steps);
                            if !mordues.contains(&e) {
                                mordues.push(e);
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(
            mordues,
            Vec::new(),
            "une zone dépasse maintenant son plafond de crans : à regarder"
        );
        assert!(
            degressives >= 500 && non_dessinees < degressives / 10,
            "contrôle trop maigre : {degressives} zones dégressives, dont \
             {non_dessinees} non dessinées"
        );

        // Le plafond du jeu tient quand même : au-delà, plus rien ne se perd.
        assert_eq!((taux(4, 10, 4), taux(6, 10, 4)), (60, 60));
    }

    /// Le plafond d'ennemis tient aussi hors de la page : il vit dans
    /// `en_placement`, que l'aperçu et le solveur traversent tous les deux. Le test
    /// se lit sur `MAX_ENNEMIS`, quelle que soit sa valeur. La coupe garde les
    /// premiers posés : le plafond entier hors de la zone, puis trois ennemis dedans,
    /// et le sort ne touche personne.
    #[test]
    fn le_plafond_d_ennemis_ne_depend_pas_de_la_page() {
        let plafond = usize::from(crate::solve::MAX_ENNEMIS);
        // Les cases à deux coordonnées non nulles ne sont sur aucune branche
        // d'une croix centrée en zéro : de quoi remplir le plafond sans qu'un
        // seul de ces ennemis soit touché.
        let hors_zone: Vec<(i16, i16)> = (1..=8)
            .flat_map(|x| (1..=8).map(move |y| (x as i16, y as i16)))
            .take(plafond)
            .collect();
        assert_eq!(hors_zone.len(), plafond, "il faut de quoi remplir le plafond");

        let dans_la_zone = [(0, 1), (0, 2), (0, 3)];
        let trop: Vec<(i16, i16)> = hors_zone
            .iter()
            .copied()
            .chain(dans_la_zone)
            .collect();
        let vu = apercu(&requete(&["epee_de_iop"], trop));
        let touches = vu["sorts"][0]["touches"].as_array().unwrap();
        assert!(
            touches.is_empty(),
            "les trois ennemis de la zone sont posés APRÈS le plafond, ils doivent \
             tomber : {touches:?}"
        );

        // Et le plafond ne mord pas en deçà : les trois mêmes, posés alors
        // qu'il reste de la place, sont bien tous les trois touchés.
        let assez: Vec<(i16, i16)> = hors_zone
            .iter()
            .copied()
            .take(plafond - dans_la_zone.len())
            .chain(dans_la_zone)
            .collect();
        let vu = apercu(&requete(&["epee_de_iop"], assez));
        assert_eq!(
            vu["sorts"][0]["touches"].as_array().unwrap().len(),
            dans_la_zone.len(),
            "sous le plafond, aucun ennemi ne doit disparaître"
        );
    }

    /// Le rayon de rendu écrête les cases sans toucher au reste : un cercle de rayon
    /// 63 renvoyé entier ferait huit mille paires de coordonnées.
    #[test]
    fn une_zone_immense_ne_deverse_pas_ses_milliers_de_cases() {
        let r = requete(&["epee_de_iop"], vec![(0, 0)]);
        let vu = apercu(&r);
        let cases = vu["sorts"][0]["cases"].as_array().unwrap();
        let damier = Plateau::de(None, None).unwrap();
        for c in cases {
            let (x, y) = (c[0].as_i64().unwrap() as i16, c[1].as_i64().unwrap() as i16);
            assert!(damier.est_sol(Case::new(x, y)), "case {x},{y} hors du damier");
        }
        // Et la croix de rayon 3 tient entièrement dedans : l'écrêtage ne doit
        // pas mordre sur ce que la page affiche vraiment.
        assert_eq!(cases.len(), 13);
    }

    /// Une requête posée sur une carte de boss, pour une classe et un sort.
    fn sur_carte(
        class: u32,
        sort: &str,
        lanceur: (i16, i16),
        visee: (i16, i16),
        ennemis: Vec<(i16, i16)>,
        carte: Option<u16>,
    ) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": class, "level": 200, "deck": [sort], "horizon": 1,
            "placement": { "lanceur": lanceur, "visee": visee, "ennemis": ennemis, "carte": carte },
        }))
        .expect("la requête de test doit se lire")
    }

    fn cases_de(v: &serde_json::Value) -> Vec<Case> {
        v.as_array().expect("une liste de cases").iter().map(case).collect()
    }

    /// Sur une carte, on ne vise que le sol en vue. Klime : sa ligne 10 porte un mur
    /// en colonne 17, soit (1, -6), entre (-2, -6) et (3, -6). La Flèche Explosive,
    /// qui exige la vue, n'y part pas ; toute case qu'elle montre est du sol, en vue
    /// si elle est bleue, hors de vue si elle est masquée.
    #[test]
    fn sur_une_carte_le_mur_masque_la_visee() {
        let klime = Plateau::de(Some(62), None).unwrap();
        assert!(klime.murs().contains(&Case::new(1, -6)));
        let (lanceur, visee) = ((-2, -6), (3, -6));
        let vu = apercu(&sur_carte(9, "fleche_explosive", lanceur, visee, vec![visee], Some(62)));
        let s = &vu["sorts"][0];
        assert_eq!(s["portee"]["visee"]["motif"], "hors_vue", "{}", s["portee"]);
        let (bleues, masquees) = (cases_de(&s["portee"]["cases"]), cases_de(&s["portee"]["masquees"]));
        assert!(masquees.contains(&Case::new(3, -6)) && !bleues.contains(&Case::new(3, -6)));
        let depuis = Case::new(lanceur.0, lanceur.1);
        assert!(bleues.iter().all(|c| klime.est_sol(*c) && klime.en_vue(depuis, *c, &[])));
        assert!(masquees.iter().all(|c| klime.est_sol(*c) && !klime.en_vue(depuis, *c, &[])));
        assert!(cases_de(&s["cases"]).iter().all(|c| klime.est_sol(*c)));
        // Sur le damier vide, la même visée part : c'est bien le mur.
        let vide = apercu(&sur_carte(9, "fleche_explosive", lanceur, visee, vec![visee], None));
        assert!(vide["sorts"][0]["portee"]["visee"].is_null(), "{}", vide["sorts"][0]["portee"]);
    }

    /// Un corps coupe la vue, sur le damier vide aussi : l'ennemi posé entre
    /// le lanceur et la visée la masque, et la case derrière lui avec. Retiré,
    /// la visée part, et seules restent masquées les cases que l'ennemi de la
    /// visée cache à son tour.
    #[test]
    fn un_ennemi_entre_deux_masque_la_visee() {
        let (lanceur, visee) = ((-6, 0), (0, 0));
        let vu = apercu(&sur_carte(8, "epee_de_iop", lanceur, visee, vec![(-3, 0), visee], None));
        let portee = &vu["sorts"][0]["portee"];
        assert_eq!(portee["visee"]["motif"], "hors_vue", "{portee}");
        assert!(cases_de(&portee["masquees"]).contains(&Case::new(0, 0)));
        assert!(cases_de(&portee["cases"]).contains(&Case::new(-3, 0)), "on vise l'ennemi lui-même");
        let libre = apercu(&sur_carte(8, "epee_de_iop", lanceur, visee, vec![visee], None));
        assert!(libre["sorts"][0]["portee"]["visee"].is_null(), "{}", libre["sorts"][0]["portee"]);
        let derriere = cases_de(&libre["sorts"][0]["portee"]["masquees"]);
        assert!(!derriere.is_empty());
        assert!(derriere
            .iter()
            .all(|c| dofus_grid::vue::traversees(Case::new(-6, 0), *c).contains(&Case::new(0, 0))));
    }

    /// Le Sablier du Xélor n'exige pas la vue, la donnée le dit : il part
    /// par-dessus le mur de Klime, et rien n'est masqué.
    #[test]
    fn un_sort_sans_ligne_de_vue_passe_le_mur() {
        let (lanceur, visee) = ((-2, -6), (3, -6));
        let vu = apercu(&sur_carte(5, "sablier", lanceur, visee, vec![visee], Some(62)));
        let portee = &vu["sorts"][0]["portee"];
        assert_eq!(portee["ligne_de_vue"], false);
        assert!(portee["visee"].is_null(), "{portee}");
        assert!(cases_de(&portee["masquees"]).is_empty());
        assert!(cases_de(&portee["cases"]).contains(&Case::new(3, -6)));
    }

    /// Un mur ou un trou ne se vise pas : la réponse le dit.
    #[test]
    fn un_mur_ne_se_vise_pas() {
        let vu = apercu(&sur_carte(9, "fleche_explosive", (-2, -6), (1, -6), vec![], Some(62)));
        assert_eq!(vu["sorts"][0]["portee"]["visee"]["motif"], "hors_sol");
    }

    /// Un sort qui frappe par l'état qu'il pose se dessine aussi, par la zone de ce
    /// poison ou de ce glyphe : Terre Brûlée du Féca pose un glyphe carré de 25
    /// cases, les Miasmes du Sadida un poison en cercle de 2 sans la case du
    /// lanceur, soit 12, l'Arsenic du Sram un poison sur une case.
    #[test]
    fn un_sort_qui_frappe_par_son_etat_se_dessine() {
        for (classe, sort, forme, cases) in
            [(1, "terre_brulee", "G", 25), (10, "miasmes", "C", 12), (4, "arsenic", "P", 1)]
        {
            let vu = apercu(&sur_carte(classe, sort, (-3, 0), (0, 0), vec![(0, 0)], None));
            let s = &vu["sorts"][0];
            assert!(s["refus"].is_null(), "{sort} : {}", s["refus"]);
            assert_eq!(s["forme"], forme, "{sort}");
            assert_eq!(s["cases"].as_array().unwrap().len(), cases, "{sort}");
        }
    }

    /// Un poison se chiffre ennemi par ennemi. Le Vent Empoisonné du Sadida dure
    /// deux tours, donc frappe deux fois, au début des tours de la cible.
    #[test]
    fn un_poison_se_chiffre_ennemi_par_ennemi() {
        let vu = apercu(&sur_carte(10, "vent_empoisonne", (-3, 0), (0, 0), vec![(0, 0)], None));
        let etat = &vu["sorts"][0]["etats"][0];
        assert_eq!(etat["etat"], "vent_empoisonne", "{vu}");
        let d = &etat["declencheurs"][0];
        assert_eq!(
            (d["quand"].as_str(), d["coups"].as_u64(), d["porteur"].as_str()),
            (Some("debut_de_tour"), Some(2), Some("cible")),
            "{d}"
        );
        let coup = &etat["touches"][0];
        let (a, b) = (coup["normal"][0].as_i64().unwrap(), coup["normal"][1].as_i64().unwrap());
        assert!(a > 0 && b >= a, "{coup}");
        assert_eq!(coup["taux"], 100, "{coup}");
    }

    /// Les détentes d'un même état se réunissent, et chacune dit quand elle
    /// part : le glyphe au début des tours ET à la Transhumance, l'Aiguille au
    /// début du tour ET quand la cible perd son Téléfrag.
    #[test]
    fn chaque_detente_dit_quand_elle_part() {
        let vu = apercu(&sur_carte(1, "terre_brulee", (-3, 0), (0, 0), vec![(0, 0)], None));
        let d = &vu["sorts"][0]["etats"][0]["declencheurs"];
        assert_eq!(d.as_array().map(Vec::len), Some(2), "{d}");
        assert_eq!((&d[0]["quand"], &d[0]["coups"]), (&serde_json::json!("debut_de_tour"), &serde_json::json!(2)));
        assert_eq!(d[1]["quand"], "sort", "{d}");
        assert_eq!(d[1]["sorts"], serde_json::json!(["Transhumance"]), "{d}");
        assert_eq!(d[1]["une_fois_par_tour"], true, "{d}");
        let vu = apercu(&sur_carte(5, "aiguille", (-3, 0), (0, 0), vec![(0, 0)], None));
        let d = &vu["sorts"][0]["etats"][0]["declencheurs"];
        assert_eq!((&d[1]["quand"], &d[1]["etat"]), (&serde_json::json!("perte"), &serde_json::json!("Téléfrag")), "{d}");
    }

    /// Aucun sort qui frappe par un état ne reste sans chiffre : sur
    /// toutes les classes, chaque état qui frappe se chiffre sur les ennemis
    /// posés dans sa zone, et chacune de ses détentes se dit.
    #[test]
    fn tout_etat_qui_frappe_se_chiffre() {
        let mut vus = 0;
        for (classe, _, _) in crate::solve::CLASSES {
            let rs = load_ruleset(*classe).expect("les règles de la classe");
            // Un coup compté par un réglage de la rotation, à zéro par défaut (les
            // Piliers de la Terre restés intacts), n'a rien à montrer ici.
            let regle = |id: &String| {
                rs.resource(id).is_some_and(|r| r.declared_by_player && r.default == 0)
            };
            let frappe = |id: &str| {
                rs.resource(id).is_some_and(|r| {
                    r.while_present
                        .iter()
                        .any(|w| w.lines.iter().any(|l| !l.repeats_per.iter().any(regle)))
                })
            };
            for sort in rs.spells.iter().filter(|s| {
                s.effects.iter().any(|e| {
                    matches!(e, dofus_ruleset::Effect::Gain { resource, .. } if frappe(resource))
                })
            }) {
                let autour = vec![(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
                let vu = apercu(&sur_carte(*classe, &sort.id, (-3, 0), (0, 0), autour, None));
                let etats = vu["sorts"][0]["etats"].as_array().cloned().unwrap_or_default();
                assert!(!etats.is_empty(), "{} : aucun état chiffré, {vu}", sort.id);
                for e in &etats {
                    let touches = e["touches"].as_array().unwrap();
                    assert!(
                        !touches.is_empty()
                            && touches.iter().all(|t| t["normal"][0].as_i64().unwrap_or(0) > 0),
                        "{} : {e}",
                        sort.id
                    );
                    for d in e["declencheurs"].as_array().unwrap() {
                        let dit = match d["quand"].as_str() {
                            Some("sort") => !d["sorts"].as_array().unwrap().is_empty(),
                            Some("perte") => d["etat"].is_string(),
                            Some("debut_de_tour" | "poussee" | "piege") => true,
                            _ => false,
                        };
                        assert!(dit, "{} : {d}", sort.id);
                    }
                    vus += 1;
                }
            }
        }
        assert!(vus >= 32, "{vus} états chiffrés seulement");
    }

    /// Un sort qui frappe est proposé dans KrozZone et KrozPortal, quel que soit
    /// son élément, écrit ou choisi selon le build, et l'aperçu sait le dessiner.
    /// Les pièges et les invocations ont leurs propres écrans.
    #[test]
    fn tout_sort_qui_frappe_est_propose() {
        let catalogue: serde_json::Value =
            serde_json::from_str(&crate::solve::classes_json().unwrap()).unwrap();
        let mut au_choix = 0;
        for classe in catalogue["classes"].as_array().unwrap() {
            let id = classe["id"].as_u64().unwrap() as u32;
            let rs = load_ruleset(id).expect("les règles de la classe");
            for sort in classe["spells"].as_array().unwrap() {
                let Some(def) = rs.spells.iter().find(|s| sort["id"] == s.id.as_str()) else {
                    continue; // un sort commun, qui invoque
                };
                let lignes: Vec<&dofus_ruleset::LineDef> = def
                    .lines
                    .iter()
                    .chain(def.effects.iter().flat_map(|e| match e {
                        dofus_ruleset::Effect::Schedule { payload, .. } => payload.iter().collect(),
                        dofus_ruleset::Effect::Gain { resource, .. } => rs
                            .resources
                            .iter()
                            .filter(|r| &r.id == resource)
                            .flat_map(|r| r.while_present.iter().flat_map(|w| w.lines.iter()))
                            .collect(),
                        _ => Vec::new(),
                    }))
                    .collect();
                assert_eq!(sort["zone"], !lignes.is_empty(), "{id} : {}", def.id);
                if lignes.is_empty() {
                    continue;
                }
                let vu = apercu(&sur_carte(id, &def.id, (-3, 0), (0, 0), vec![(0, 0)], None));
                assert!(vu["sorts"][0]["refus"].is_null(), "{id} : {}, {}", def.id, vu["sorts"][0]["refus"]);
                au_choix += usize::from(lignes.iter().all(|l| l.element.is_none()));
            }
        }
        assert!(au_choix >= 28, "{au_choix} sorts au meilleur élément seulement");
    }

    /// Une zone au meilleur élément prend la couleur de celui du build, et aucune
    /// sur un personnage que rien n'oriente. Supernova frappe au meilleur puis au
    /// pire élément : c'est le meilleur qui la colore.
    #[test]
    fn le_meilleur_element_du_build_colore_la_zone() {
        let element = |classe: u32, sort: &str, investi: Option<&str>| {
            let mut r = sur_carte(classe, sort, (-3, 0), (0, 0), vec![(0, 0)], None);
            r.build.invested.clear();
            if let Some(carac) = investi {
                r.build.invested.insert(carac.into(), 300);
            }
            apercu(&r)["sorts"][0]["element"].clone()
        };
        assert_eq!(element(21, "choeur_cristallin", Some("intelligence")), "Fire");
        assert_eq!(element(21, "choeur_cristallin", Some("chance")), "Water");
        assert_eq!(element(21, "choeur_cristallin", None), serde_json::Value::Null);
        assert_eq!(element(17, "supernova", Some("agility")), "Air");
        // Un élément écrit ne dépend pas du build.
        assert_eq!(element(21, "plongeon", None), "Water");
    }

    /// L'Éclipse du Forgelance ne frappe qu'au tour suivant, par le Disque de
    /// Sigel, en cercle de trois ; le Sablier du Xélor frappe au lancer, puis deux
    /// tours plus tard.
    #[test]
    fn une_frappe_differee_dit_son_moment_et_ses_degats() {
        let vu = apercu(&sur_carte(20, "eclipse", (-3, 0), (0, 0), vec![(0, 0), (2, 0)], None));
        let sort = &vu["sorts"][0];
        assert_eq!((&sort["forme"], &sort["taille"]), (&serde_json::json!("C"), &serde_json::json!(3)), "{sort}");
        let coup = &sort["etats"][0];
        assert_eq!((&coup["declencheurs"][0]["quand"], &coup["declencheurs"][0]["tours"]), (&serde_json::json!("differe"), &serde_json::json!(1)), "{coup}");
        let plein = coup["touches"][0]["normal"][0].as_i64().unwrap();
        assert!(plein >= 67, "{coup}");
        assert_eq!(coup["touches"][1]["normal"][0].as_i64().unwrap(), plein * 80 / 100, "{coup}");
        let vu = apercu(&sur_carte(5, "sablier", (-3, 0), (0, 0), vec![(0, 0)], None));
        let sort = &vu["sorts"][0];
        assert!(sort["touches"][0]["normal"].is_array(), "{sort}");
        assert_eq!(sort["etats"][0]["declencheurs"][0]["tours"], 2, "{sort}");
    }

    /// Le Glas monte par charges, l'Épée de Iop non : seul le premier dit
    /// « sans charge accumulée » sous ses dégâts.
    #[test]
    fn seul_un_sort_a_charges_le_dit() {
        let iop = apercu(&requete(&["epee_de_iop"], vec![(0, 0)]));
        assert_eq!(iop["sorts"][0]["charges"], false, "{iop}");
        let mut r = requete(&["glas"], vec![(0, 0)]);
        r.build.class = 5; // Xélor
        let glas = apercu(&r);
        assert_eq!(glas["sorts"][0]["charges"], true, "{glas}");
    }
}
