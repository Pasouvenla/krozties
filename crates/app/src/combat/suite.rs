//! La meilleure suite du tour : ce que les PA et les PM qui restent peuvent encore
//! infliger, depuis la place de chacun.
//!
//! La recherche joue sur le combat lui-même et revient en arrière. À chaque lancer ou
//! marche de plus, plusieurs fils se partagent les débuts à poursuivre, et il en reste
//! les plus prometteurs de chaque nombre de PA ; elle recommence en en gardant davantage
//! tant qu'elle y gagne et que le temps le permet. Ce que trouve une passe ne dépend pas
//! du nombre de fils.

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::Scope as Portee;
use std::time::{Duration, Instant};

use dofus_damage::{Damage, Element};
use dofus_engine::combat::Moment;
use dofus_engine::StateHash;
use dofus_grid::deplacement::{direction, trajet, Arret};
use dofus_grid::tir::ZonePosee;
use dofus_ruleset::{Aim, AreaDef, Scope};

use super::*;
use crate::deplacement::entrave;
use crate::grille::interdit;

/// Combien de débuts rester par nombre de PA, d'une passe à la suivante.
const LARGEURS: [usize; 3] = [48, 192, 768];

/// Combien d'entre eux, d'abord, avec chacun à la même place : des débuts qui ne
/// diffèrent que par l'ordre de leurs sorts ne prennent pas toute la largeur.
const PAR_PLACE: usize = 3;

/// Et combien de même promesse, comme ceux qui ne diffèrent que par la case du lanceur.
const JUMEAUX: usize = 2;

/// Entre combien de fils la recherche se partage, au plus.
const FILS: usize = 8;

/// Aucune passe ne commence si elle doit finir plus tard.
const PATIENCE: Duration = Duration::from_millis(2000);

/// Une suite n'a pas plus de lancers et de marches.
const GESTES: usize = 30;

/// Au-delà de cet éloignement, une zone se cherche sur tout le plateau.
const ZONE_VASTE: i16 = 12;

/// Combien de cases essayer pour poser un piège.
const POSES: usize = 6;

#[derive(Debug, Deserialize)]
pub struct DemandeDeSuite {
    /// Le combat, comme pour [`combat_json`].
    pub requete: Request,
    #[serde(default)]
    pub gestes: Vec<Geste>,
    /// Le seul ennemi dont les dégâts comptent.
    #[serde(default)]
    pub ennemi: Option<usize>,
    /// Sans marcher.
    #[serde(default)]
    pub sur_place: bool,
}

/// Le combat arrêté, pour y revenir.
#[derive(Clone)]
struct Pause {
    moment: Moment,
    scene: Scene,
    effets: Vec<EnCours>,
    pas: u8,
    pas_d_avant: u8,
}

impl Partie<'_> {
    fn pause(&self) -> Pause {
        Pause {
            moment: self.combat.moment(),
            scene: self.scene.clone(),
            effets: self.effets.clone(),
            pas: self.pas,
            pas_d_avant: self.pas_d_avant,
        }
    }

    fn reprendre(&mut self, p: &Pause) {
        self.combat.revenir(&p.moment);
        self.scene.clone_from(&p.scene);
        self.effets.clone_from(&p.effets);
        self.pas = p.pas;
        self.pas_d_avant = p.pas_d_avant;
    }

    /// Deux instants à la même empreinte se jouent pareil.
    fn empreinte(&self) -> u64 {
        let mut h = StateHash.build_hasher();
        self.combat.empreinte(&mut h);
        (&self.scene, &self.effets, self.pas, self.pas_d_avant).hash(&mut h);
        h.finish()
    }
}

fn empreinte(quoi: &impl Hash) -> u64 {
    StateHash.hash_one(quoi)
}

/// Un geste d'une suite.
#[derive(Clone, Copy, Debug)]
enum Pas {
    Marche { vers: Case, pas: usize, degats: Damage },
    Lancer { sort: usize, case: Case, cout: u8, degats: Damage },
}

/// Un geste, et celui d'avant.
struct Lien {
    avant: Option<Arc<Lien>>,
    pas: Pas,
}

/// Un début de suite.
#[derive(Clone)]
struct Debut {
    pause: Box<Pause>,
    dernier: Option<Arc<Lien>>,
    pa: i16,
    /// La clef de sa [`Place`].
    place: u64,
    /// Ce que ses lancers infligent.
    faits: Damage,
    /// Le même, avec ce qui tombe d'ici au tour suivant.
    total: Damage,
    /// Voir [`Recherche::offres`].
    offres: Arc<[Offre]>,
    /// Le total, avec ce que ses PA peuvent encore infliger dans cet état.
    promesse: Damage,
}

/// Ce qu'un geste inflige au mieux dans l'état du moment, combien de fois il peut se
/// jouer, et ce qu'il coûte.
type Offre = (Damage, u8, u8);

impl Debut {
    /// À dégâts égaux, le moins de PA et de pas.
    fn valeur(&self) -> impl Ord {
        (self.total, self.pa, Reverse(self.pause.pas))
    }
}

/// Ce que la recherche lit d'une façon de lancer un sort.
struct Fiche {
    nom: String,
    sur_soi: bool,
    /// Une autre façon du sort se lance sur soi : la case du lanceur lui revient.
    soi_reserve: bool,
    /// Jusqu'où, de la case visée, quelqu'un peut être atteint.
    rayon: i16,
    /// Il jette ce que porte le lanceur, et le frappe.
    jette: bool,
    /// Lancé dans le vide, il laisse quelque chose au lanceur.
    sert_a_vide: bool,
    /// Ses étapes changent les places ou des états.
    bouge: bool,
    /// Ses étapes se jouent sur chaque case pour savoir ce qu'il fait : une poussée qui
    /// bute blesse, un réglage peut ne valoir que près du lanceur.
    a_jouer: bool,
    /// Elles déplacent le lanceur.
    emmene: bool,
    /// Elles posent sur la case visée celui qu'il porte.
    pose: bool,
    /// Il ne fait que poser un piège.
    piege: Option<PiegeLu>,
    /// Il ne part pas sur le centre d'un piège.
    evite_les_pieges: bool,
    /// Il déclenche les glyphes de la case visée, si loin que soient ceux qu'ils prennent.
    declenche_des_glyphes: bool,
}

/// Des cases autour d'une autre, par leur écart.
type Autour = HashSet<(i16, i16), StateHash>;

/// Un piège, tel que la recherche choisit où le poser.
struct PiegeLu {
    /// Où entrer pour qu'il parte.
    declenche: Autour,
    /// Qui chacun de ses coups frappe, et ce qu'il inflige au début de la recherche.
    coups: Vec<(Autour, Damage)>,
    /// Qui chacune de ses poussées éloigne, et de combien de cases.
    poussees: Vec<(Autour, i32)>,
}

/// Une case d'où un sort part, et ce qu'il y atteint.
#[derive(Clone)]
struct Visable {
    case: Case,
    /// Qui ses lignes et ses poussées atteignent.
    atteinte: u64,
    vise: Option<usize>,
    pilote: Option<usize>,
    /// Les ennemis atteints, un bit chacun.
    touches: u64,
    butees: Vec<Butee>,
    /// Où il téléporte le lanceur.
    arrivee: Option<Case>,
    /// Où il fait entrer quelqu'un, quand un sort du deck pose des pièges.
    entrees: Vec<(Qui, Case)>,
    /// Il fait partir un piège.
    declenche: bool,
}

/// Ce que chaque sort permet quand chacun se tient là, lu à la demande.
struct Place {
    cle: u64,
    /// La même, sans les pièges ni les glyphes au sol, s'il y en a.
    nue: Option<Arc<Place>>,
    /// Où entrer pour en faire partir un.
    piegees: HashSet<Case, StateHash>,
    /// Les cases d'où il part, une par résultat ; toutes, quand il déplace quelqu'un.
    visables: Vec<OnceLock<Vec<Visable>>>,
    /// Ses frappes différentes : l'empreinte de chacune, et le rang de sa case.
    frappes: Vec<OnceLock<Vec<(u64, usize)>>>,
}

/// Les places déjà vues, communes à tous les fils.
type Places = Mutex<HashMap<u64, Arc<Place>, StateHash>>;

/// Le meilleur chemin connu vers un état du combat.
struct Vu {
    faits: Damage,
    /// Le lancer de la suite, le début poursuivi et l'essai : à dégâts égaux, le plus
    /// petit gagne, quel que soit le fil qui finit le premier.
    rang: (usize, usize, usize),
    dernier: Option<Arc<Lien>>,
}

type Vus = Mutex<HashMap<u64, Vu, StateHash>>;

/// Des débuts, et la clef de l'état où chacun laisse le combat.
type Trouves = Vec<(u64, Debut)>;

/// Vrai si ce chemin inflige plus que tout autre vers cet état.
fn noter(vus: &Vus, cle: u64, vu: Vu) -> bool {
    match vus.lock().expect("aucun fil ne panique ici").entry(cle) {
        Entry::Vacant(place) => {
            place.insert(vu);
            true
        }
        Entry::Occupied(mut connu) => {
            let mieux = vu.faits > connu.get().faits;
            if mieux || (vu.faits == connu.get().faits && vu.rang < connu.get().rang) {
                connu.insert(vu);
            }
            mieux
        }
    }
}

/// Ce que les fils prennent un à un.
enum Travail {
    /// Marcher depuis le début, ou rester sur place si le chemin est vide.
    Marche(Vec<Case>),
    /// Essayer chaque lancer après ce début.
    Lancers(Debut),
}

struct Niveau {
    rang: usize,
    travaux: Vec<Travail>,
    suivant: AtomicUsize,
    vus: Arc<Vus>,
}

struct Recherche<'a, 'r> {
    partie: Partie<'r>,
    places: &'a Places,
    /// Celles que ce fil a déjà vues, à lire sans attendre les autres.
    vues: HashMap<u64, Arc<Place>, StateHash>,
    ennemi: Option<usize>,
    sur_place: bool,
    sol: Vec<Case>,
    fiches: Vec<Fiche>,
    /// Les états qui changent la visée d'un sort ou ses étapes.
    etats_lus: Vec<u32>,
    /// Des étapes ramènent quelqu'un d'où il vient.
    ramene: bool,
    /// Les cases à essayer d'un sort qui déplace quelqu'un.
    trajets: HashMap<u64, Rc<Vec<Visable>>, StateHash>,
    /// Par où marcher entre deux lancers.
    marches: HashMap<u64, Rc<Vec<Vec<Case>>>, StateHash>,
    /// Où poser chaque piège.
    poses: HashMap<u64, Rc<Vec<Visable>>, StateHash>,
    /// Où entrer autour de chaque piège du deck pour qu'il parte.
    pieges: HashMap<u32, Autour, StateHash>,
    /// Ce qu'inflige une poussée à qui un obstacle retire une case.
    une_case: Damage,
    estimations: HashMap<u64, Damage, StateHash>,
}

/// Le plus loin qu'une zone va de son centre, en cases de côté.
fn etendue(aire: Option<&AreaDef>) -> i16 {
    let Some(a) = aire else { return 0 };
    let taille = i16::from(a.size.unwrap_or(0).max(a.size2));
    match a.shape {
        // Toute la carte, et la ligne qui part du lanceur.
        'a' | 'A' | 'l' => i16::MAX,
        'P' => 0,
        'F' => taille + 1,
        _ => taille,
    }
}

/// Les écarts que couvre une zone posée sur son centre.
fn autour(zone: Option<&AreaDef>) -> Autour {
    let Some(z) = zone else { return Autour::from_iter([(0, 0)]) };
    let (r, centre) = (etendue(zone).min(ZONE_VASTE), Case::new(0, 0));
    let posee = ZonePosee::poser(z.shape, u16::from(z.size.unwrap_or(0)), u16::from(z.size2), centre, centre);
    let carre = (-r..=r).flat_map(|x| (-r..=r).map(move |y| (x, y)));
    carre.filter(|&(x, y)| posee.as_ref().is_ok_and(|p| p.couvre(Case::new(x, y)))).collect()
}

/// Les étapes d'un sort, et celles des pièges qu'il pose.
fn toutes_les_etapes(etapes: &[MoveDef]) -> Vec<&MoveDef> {
    let mut out = Vec::new();
    for e in a_plat(etapes) {
        out.push(e);
        if let MoveKind::Trap { moves, .. } = &e.kind {
            out.extend(toutes_les_etapes(moves));
        }
    }
    out
}

/// La zone et les étapes du piège d'un sort qui ne fait que le poser.
fn seul_piege(def: &SpellDef) -> Option<(Option<&AreaDef>, &[MoveDef])> {
    match &def.moves[..] {
        [MoveDef { kind: MoveKind::Trap { moves, .. }, zone, .. }] if def.lines.is_empty() => {
            Some((zone.as_ref(), moves))
        }
        _ => None,
    }
}

/// `degats` : ce qu'inflige un coup de piège, de cet élément et de ces jets.
fn piege_lu(def: &SpellDef, mut degats: impl FnMut(Option<Element>, (i32, i32)) -> Damage) -> Option<PiegeLu> {
    let (zone, etapes) = seul_piege(def)?;
    let (mut coups, mut poussees) = (Vec::new(), Vec::new());
    for e in toutes_les_etapes(etapes) {
        match e.kind {
            MoveKind::Hit { element, low, high, .. } => {
                coups.push((autour(e.zone.as_ref()), degats(element, (low, high))))
            }
            MoveKind::Push { cells, hurts: true, .. } => poussees.push((autour(e.zone.as_ref()), i32::from(cells))),
            _ => {}
        }
    }
    Some(PiegeLu { declenche: autour(zone), coups, poussees })
}

fn etendue_des_etapes(etapes: &[MoveDef]) -> i16 {
    let d_une = |e: &MoveDef| match &e.kind {
        // Ce qui se tient devant le lanceur, si loin qu'il vise.
        MoveKind::PushToImpact => i16::MAX,
        MoveKind::Cast { moves, .. } => etendue(e.zone.as_ref()).saturating_add(etendue_des_etapes(moves)),
        _ => etendue(e.zone.as_ref()),
    };
    etapes.iter().map(d_une).max().unwrap_or(0)
}

/// Cette étape peut-elle déplacer le lanceur ?
fn emmene_le_lanceur(e: &MoveDef) -> bool {
    match e.kind {
        MoveKind::CasterBack { .. }
        | MoveKind::CasterForward { .. }
        | MoveKind::Teleport
        | MoveKind::Swap
        | MoveKind::CasterAcrossImpact => true,
        MoveKind::Push { .. }
        | MoveKind::Pull { .. }
        | MoveKind::TargetAcrossImpact
        | MoveKind::PreviousCell
        | MoveKind::TurnStartCell => e.mask.caster || e.mask.caster_in_zone,
        _ => false,
    }
}

/// `pieges` : un sort du deck en pose.
fn fiche(def: &SpellDef, sorts: &[SpellDef], regles: &Ruleset, etats_lus: &[u32], pieges: bool) -> Fiche {
    let mut lignes: Vec<&LineDef> = def.lines.iter().collect();
    let glyphe = |id: &str| regles.resource(id).filter(|r| r.au_sol.is_some());
    for e in &def.effects {
        match e {
            Effect::Schedule { payload, .. } => lignes.extend(payload),
            Effect::Gain { resource, .. } => {
                lignes.extend(glyphe(resource).iter().flat_map(|r| &r.while_present).flat_map(|w| &w.lines));
            }
            _ => {}
        }
    }
    let de_l_arrivee = |l: &LineDef| l.autour == Some(dofus_ruleset::Autour::Arrivee);
    let d_une_ligne = |l: &&LineDef| {
        if l.invocation.is_some() || l.every_target || l.in_aura || !l.repeats_per.is_empty() || de_l_arrivee(l) {
            i16::MAX
        } else {
            etendue(l.area.as_ref()).max(l.rebound_within.map_or(0, i16::from))
        }
    };
    let au_lanceur = |id: &str| regles.resource(id).is_some_and(|r| r.scope == Scope::Caster);
    // Un état que rien ne lit ne change rien.
    let compte = |e: &&MoveDef| match e.kind {
        MoveKind::SetState { state, .. } | MoveKind::ClearState { state } => etats_lus.contains(&state),
        MoveKind::Cast { .. } => false,
        _ => true,
    };
    let etapes: Vec<&MoveDef> = a_plat(&def.moves).into_iter().filter(compte).collect();
    let regle = |e: &MoveDef| matches!(e.kind, MoveKind::Adjust(_) | MoveKind::Dispel { .. });
    let marque_le_lanceur = |e: &MoveDef| {
        (e.mask.caster || e.mask.caster_in_zone)
            && matches!(e.kind, MoveKind::SetState { .. } | MoveKind::ClearState { .. })
    };
    let bouge = !etapes.iter().all(|e| regle(e));
    Fiche {
        nom: def.name.fr.clone(),
        sur_soi: def.on_self,
        soi_reserve: !def.on_self && sorts.iter().any(|s| s.id == def.id && s.on_self),
        rayon: lignes
            .iter()
            .map(d_une_ligne)
            .fold(etendue(def.area.as_ref()), i16::max)
            .max(etendue_des_etapes(&def.moves)),
        jette: frappe_en_jetant(def),
        sert_a_vide: etapes.iter().any(|e| regle(e) || marque_le_lanceur(e))
            || def.effects.iter().any(|e| match e {
                Effect::Damage | Effect::EndTurn => false,
                Effect::Gain { resource, .. }
                | Effect::Consume { resource, .. }
                | Effect::Reset { resource, .. }
                | Effect::Toggle { resource } => au_lanceur(resource),
                _ => true,
            }),
        bouge,
        a_jouer: def.lines.iter().any(de_l_arrivee)
            || (pieges && bouge && seul_piege(def).is_none())
            || etapes.iter().any(|e| {
                regle(e) || matches!(e.kind, MoveKind::Push { hurts: true, .. } | MoveKind::CasterBack { .. })
            }),
        emmene: etapes.iter().any(|e| emmene_le_lanceur(e)),
        pose: etapes.iter().any(|e| matches!(e.kind, MoveKind::Throw)),
        piege: None,
        evite_les_pieges: false,
        declenche_des_glyphes: false,
    }
}

/// Les sorts que ces PA paient, un bit chacun.
fn payables(couts: &[u8], pa: u8) -> u64 {
    couts.iter().enumerate().filter(|(_, c)| **c <= pa).fold(0, |m, (i, _)| m | 1 << i)
}

/// Tout ce que des sorts peuvent frapper d'une place, en ordre.
type Eventail = Vec<u64>;

/// Les éventails qu'aucun autre ne comprend, par leur rang ; de deux pareils, le premier.
fn les_plus_larges(eventails: &[Eventail]) -> Vec<usize> {
    let compris = |a: &[u64], b: &[u64]| {
        let mut b = b.iter();
        a.iter().all(|x| b.by_ref().find(|y| *y >= x) == Some(x))
    };
    let mut rangs: Vec<usize> = (0..eventails.len()).collect();
    rangs.sort_by_key(|&k| (Reverse(eventails[k].len()), k));
    let mut gardes: Vec<usize> = Vec::new();
    for k in rangs {
        if !gardes.iter().any(|&g| compris(&eventails[k], &eventails[g])) {
            gardes.push(k);
        }
    }
    gardes.sort_unstable();
    gardes
}

impl<'a, 'r> Recherche<'a, 'r> {
    fn nouvelle(mut partie: Partie<'r>, places: &'a Places, demande: &DemandeDeSuite) -> Recherche<'a, 'r> {
        partie.combat.sans_fourchettes();
        let sorts = partie.combat.sorts().to_vec();
        let etapes: Vec<&MoveDef> = sorts.iter().flat_map(|s| toutes_les_etapes(&s.moves)).collect();
        let des_masques = etapes.iter().flat_map(|e| e.mask.caster_states.iter().chain(&e.mask.target_states));
        let mut etats_lus: Vec<u32> =
            sorts.iter().flat_map(|s| &s.aim_while).map(|a| a.state).chain(des_masques.map(|&(e, _)| e)).collect();
        etats_lus.extend(etapes.iter().filter_map(|e| match e.kind {
            MoveKind::SetState { state, .. } if entrave(state) => Some(state),
            _ => None,
        }));
        etats_lus.sort_unstable();
        etats_lus.dedup();
        let pieges: HashMap<u32, Autour, StateHash> = etapes
            .iter()
            .filter_map(|e| match e.kind {
                MoveKind::Trap { source, .. } => Some((source, autour(e.zone.as_ref()))),
                _ => None,
            })
            .collect();
        let mut fiches: Vec<Fiche> =
            sorts.iter().map(|s| fiche(s, &sorts, partie.regles, &etats_lus, !pieges.is_empty())).collect();
        for (i, (f, s)) in fiches.iter_mut().zip(&sorts).enumerate() {
            f.evite_les_pieges = partie.visee(s).1.needs_free_trap_cell;
            f.declenche_des_glyphes = partie.combat.declenche_des_glyphes(i);
        }
        // Un ennemi en vaut un autre : ils ont les mêmes résistances.
        let present = (0..partie.combat.ennemis().len()).find(|&e| partie.scene.ennemi(e).is_some());
        let mut une_case = Damage::ZERO;
        if let Some(ennemi) = present.filter(|_| !pieges.is_empty()) {
            let depart = partie.combat.moment();
            let mut essai = |jouer: &mut dyn FnMut(&mut Combat) -> Result<Vec<Coup>, Refus>| -> Damage {
                let coups = jouer(&mut partie.combat).unwrap_or_default();
                partie.combat.revenir(&depart);
                coups.iter().map(|c| c.degats).sum()
            };
            une_case = essai(&mut |c| c.pousser("", &[Butee { ennemi, cases: 1, rang: 0 }]));
            for (f, s) in fiches.iter_mut().zip(&sorts) {
                f.piege = piege_lu(s, |element, jets| essai(&mut |c| c.pieger("", element, jets, ennemi)));
            }
        }
        let ramene = etapes.iter().any(|e| matches!(e.kind, MoveKind::PreviousCell | MoveKind::TurnStartCell));
        Recherche {
            sol: partie.plateau.sol(),
            partie,
            places,
            vues: HashMap::default(),
            ennemi: demande.ennemi,
            sur_place: demande.sur_place,
            fiches,
            etats_lus,
            ramene,
            trajets: HashMap::default(),
            marches: HashMap::default(),
            poses: HashMap::default(),
            pieges,
            une_case,
            estimations: HashMap::default(),
        }
    }

    fn somme(&self, coups: &[Coup]) -> Damage {
        coups.iter().filter(|c| self.ennemi.is_none_or(|e| e == c.ennemi)).map(|c| c.degats).sum()
    }

    // -- les cases -------------------------------------------------------------

    /// La place de chacun en ce moment, et la façon dont les sorts s'y visent.
    fn place(&mut self) -> Arc<Place> {
        let p = &self.partie;
        let mut h = StateHash.build_hasher();
        (p.scene.lanceur(), p.scene.porte(), p.combat.aura(), p.combat.centre_de_l_aura()).hash(&mut h);
        for (e, porte) in p.combat.denombres().enumerate() {
            (p.scene.ennemi(e), porte).hash(&mut h);
        }
        for q in p.en_cours().filter(|q| matches!(q, Adjust::Range(_) | Adjust::Aim { .. })) {
            q.hash(&mut h);
        }
        let tous = (0..p.combat.ennemis().len()).map(Qui::Ennemi).chain([Qui::Lanceur]);
        for (qui, &etat) in tous.flat_map(|q| self.etats_lus.iter().map(move |e| (q, e))) {
            p.tient(qui, etat).hash(&mut h);
        }
        if self.ramene {
            p.scene.hash(&mut h);
        }
        let nue = self.commune(h.finish(), None);
        let pieges = self.partie.scene.pieges();
        let glyphes: Vec<_> = self.partie.combat.glyphes_utiles().collect();
        if pieges.is_empty() && glyphes.is_empty() {
            return nue;
        }
        let dons: Vec<_> = self.partie.combat.dons_des_glyphes().collect();
        self.commune(empreinte(&(nue.cle, pieges, glyphes, dons)), Some(nue))
    }

    /// La place que tous les fils partagent sous cette clef.
    fn commune(&mut self, cle: u64, nue: Option<Arc<Place>>) -> Arc<Place> {
        if let Some(p) = self.vues.get(&cle) {
            return Arc::clone(p);
        }
        let entree = |p: &Piege| {
            let autour = self.pieges.get(&p.source).into_iter().flatten();
            autour.map(|(x, y)| Case::new(p.centre.x + x, p.centre.y + y)).collect::<Vec<_>>()
        };
        let sorts = self.fiches.len();
        let vierge = || {
            let piegees = nue.iter().flat_map(|_| self.partie.scene.pieges().iter().flat_map(entree)).collect();
            let (visables, frappes) = (vec![OnceLock::new(); sorts], vec![OnceLock::new(); sorts]);
            Arc::new(Place { cle, nue: nue.clone(), piegees, visables, frappes })
        };
        let place = {
            let mut places = self.places.lock().expect("aucun fil ne panique ici");
            Arc::clone(places.entry(cle).or_insert_with(vierge))
        };
        self.vues.insert(cle, Arc::clone(&place));
        place
    }

    /// Les pièges au sol n'y changent que les trajets qui passent par eux, et les glyphes,
    /// que les sorts qui en déclenchent.
    fn visables<'p>(&mut self, i: usize, ici: &'p Place) -> &'p [Visable] {
        match &ici.nue {
            Some(_) if self.fiches[i].declenche_des_glyphes => ici.visables[i].get_or_init(|| self.viser(i)),
            Some(nue) if !self.fiches[i].bouge => self.visables(i, nue),
            Some(_) if self.fiches[i].evite_les_pieges => ici.visables[i].get_or_init(|| self.viser(i)),
            Some(nue) => ici.visables[i].get_or_init(|| {
                let mut vues = self.visables(i, nue).to_vec();
                for v in &mut vues {
                    if v.entrees.iter().any(|(_, c)| ici.piegees.contains(c)) {
                        *v = self.visable(i, v.case, None);
                    }
                }
                vues
            }),
            None => ici.visables[i].get_or_init(|| {
                let pieges = std::mem::take(self.partie.scene.pieges_mut());
                let vues = self.viser(i);
                *self.partie.scene.pieges_mut() = pieges;
                vues
            }),
        }
    }

    /// Une case où ce sort peut partir, `jete` étant celui qu'il jette.
    fn visable(&mut self, i: usize, case: Case, jete: Option<usize>) -> Visable {
        let p = &mut self.partie;
        let suites = match self.fiches[i].a_jouer {
            true => p.deplacer(&p.combat.sorts()[i].moves, case).1,
            false => Suites::default(),
        };
        let butees = butees(&suites);
        if let Some(e) = jete {
            p.combat.porter(None);
            p.combat.placer(e, case);
        }
        let a = p.combat.atteinte(i, Vers { visee: case, arrivee: suites.arrivee });
        let ennemis = a.lignes.iter().flatten().map(|&(e, _)| e).chain(a.vise).chain(butees.iter().map(|b| b.ennemi));
        let touches = ennemis.chain(pieges_touchent(&suites)).fold(0, |m, e| m | 1 << (e % 64));
        let atteinte = empreinte(&(&a, &butees, &suites.reglages, &suites.pieges));
        let entrees = suites.deplacements.iter().filter(|_| !self.pieges.is_empty());
        Visable {
            case,
            atteinte,
            vise: a.vise,
            pilote: a.pilote,
            touches,
            butees,
            arrivee: suites.arrivee,
            entrees: entrees.flat_map(|d| d.cases.iter().map(|&c| (d.qui, c))).collect(),
            declenche: !suites.pieges.is_empty(),
        }
    }

    fn viser(&mut self, i: usize) -> Vec<Visable> {
        let (proches, vides) = self.cases(i);
        let jete = self.partie.jete(&self.partie.combat.sorts()[i]);
        let retour = jete.map(|_| self.partie.pause());
        let mut vues: Vec<Visable> = proches.into_iter().map(|c| self.visable(i, c, jete)).collect();
        let (bouge, sert_a_vide) = (self.fiches[i].bouge, self.fiches[i].sert_a_vide);
        if sert_a_vide {
            let vide = vides.into_iter().map(|c| self.visable(i, c, jete)).find(|v| v.touches == 0);
            vues.extend(vide.filter(|v| vues.iter().all(|x| x.case != v.case)));
        } else {
            vues.retain(|v| v.touches != 0 || bouge);
        }
        if !bouge {
            let mut atteintes = HashSet::with_hasher(StateHash);
            vues.retain(|v| atteintes.insert(v.atteinte));
        }
        if let Some(r) = retour {
            self.partie.reprendre(&r);
        }
        vues
    }

    /// Les cases où ce sort peut partir : celles d'où il peut atteindre quelqu'un, la
    /// case d'un ennemi d'abord, puis la plus proche de l'un d'eux ; et toutes, de la plus
    /// proche du lanceur à la plus lointaine, s'il peut servir dans le vide.
    fn cases(&self, i: usize) -> (Vec<Case>, Vec<Case>) {
        let p = &self.partie;
        let f = &self.fiches[i];
        let def = &p.combat.sorts()[i];
        let (contraintes, regles) = p.visee(def);
        let (lanceur, corps) = (p.scene.lanceur(), p.corps());
        let part = |c: Case| {
            (c != lanceur || !f.soi_reserve)
                && !(f.evite_les_pieges && p.scene.pieges().iter().any(|x| x.centre == c))
                && interdit(regles, contraintes, &p.plateau, lanceur, c, &corps).is_none()
                && match def.aim {
                    Some(Aim::EmptyCell) => !corps.contains(&c),
                    Some(Aim::Enemy) => corps.contains(&c),
                    _ => true,
                }
        };
        if f.sur_soi {
            return (Some(lanceur).filter(|&c| part(c)).into_iter().collect(), Vec::new());
        }
        let ecart = |c: Case| corps.iter().map(|e| e.distance(c)).min().unwrap_or(0);
        let a_portee = |c: Case| {
            f.emmene
                || f.piege.is_some()
                || f.declenche_des_glyphes
                || (f.pose && p.scene.porte().is_some())
                || f.rayon > ZONE_VASTE
                || corps.iter().any(|e| (e.x - c.x).abs() <= f.rayon && (e.y - c.y).abs() <= f.rayon)
        };
        let mut proches: Vec<Case> = self.sol.iter().copied().filter(|&c| a_portee(c) && part(c)).collect();
        proches.sort_by_cached_key(|&c| (ecart(c), c));
        let mut toutes = Vec::new();
        if f.sert_a_vide {
            toutes.extend(self.sol.iter().copied().filter(|&c| part(c)));
            toutes.sort_by_key(|&c| (lanceur.distance(c), c));
        }
        (proches, toutes)
    }

    fn frappes<'p>(&mut self, i: usize, ici: &'p Place) -> &'p [(u64, usize)] {
        let fiche = &self.fiches[i];
        if let Some(nue) = ici.nue.as_ref().filter(|_| !fiche.bouge && !fiche.declenche_des_glyphes) {
            return self.frappes(i, nue);
        }
        ici.frappes[i].get_or_init(|| {
            let vues = self.visables(i, ici).iter().enumerate().filter(|(_, v)| v.touches != 0);
            let mut lues: Vec<(u64, usize)> =
                vues.map(|(k, v)| (empreinte(&(i, v.atteinte, self.contacts(v.touches))), k)).collect();
            lues.sort_unstable();
            lues.dedup_by_key(|(e, _)| *e);
            lues
        })
    }

    /// Lesquels de ces ennemis sont au contact du lanceur, et lesquels dans son aura.
    fn contacts(&self, touches: u64) -> Vec<(bool, bool)> {
        let p = &self.partie;
        let lanceur = p.scene.lanceur();
        (0..p.combat.ennemis().len())
            .filter(|e| touches & 1 << (e % 64) != 0)
            .map(|e| (p.scene.ennemi(e).is_some_and(|c| c.distance(lanceur) <= 1), p.combat.dans_l_aura(e)))
            .collect()
    }

    /// Tout ce que ces sorts, un bit chacun, et les objets portés peuvent frapper d'ici, et
    /// ce que des glyphes ont donné : deux places au même éventail se valent.
    fn eventail(&mut self, sorts: u64) -> Eventail {
        let ici = self.place();
        let choisis = (0..self.fiches.len()).filter(|i| sorts & 1 << i != 0);
        let mut tout: Vec<u64> = choisis.flat_map(|i| self.frappes(i, &ici)).map(|&(e, _)| e).collect();
        tout.extend(self.partie.combat.dons_des_glyphes().map(|don| empreinte(&(don, "don"))));
        if self.partie.crocobur {
            tout.extend(self.partie.au_contact().iter().map(empreinte));
        }
        if self.partie.bottes {
            let (_, suites) = self.partie.deplacer(&[poussee_au_contact(2)], self.partie.scene.lanceur());
            tout.extend(butees(&suites).iter().map(empreinte));
            tout.extend(pieges_partis(&suites));
        }
        tout.sort_unstable();
        tout
    }

    /// Pour chaque ennemi, le rang de la case la plus proche de lui à pied : de là, un
    /// autre déplacement peut le mettre à portée.
    fn approches(&self, cases: &[Case]) -> Vec<usize> {
        let p = &self.partie;
        let passe = |c: Case| c == p.scene.lanceur() || p.scene.libre(&p.plateau, c);
        let rangs: HashMap<Case, usize, StateHash> =
            cases.iter().rev().zip((0..cases.len()).rev()).map(|(&c, k)| (c, k)).collect();
        let la_plus_proche = |ennemi: Case| {
            let mut vues = HashSet::with_hasher(StateHash);
            let mut file = VecDeque::from([ennemi]);
            while let Some(ici) = file.pop_front() {
                if let Some(&k) = rangs.get(&ici) {
                    return Some(k);
                }
                let autour = [(1, 0), (0, 1), (-1, 0), (0, -1)].map(|(x, y)| Case::new(ici.x + x, ici.y + y));
                file.extend(autour.into_iter().filter(|&c| passe(c) && vues.insert(c)));
            }
            None
        };
        p.corps().into_iter().filter_map(la_plus_proche).collect()
    }

    /// Un de ces sorts, un bit chacun, emmène-t-il le lanceur ?
    fn emmenent(&self, sorts: u64) -> bool {
        self.fiches.iter().enumerate().any(|(i, f)| f.emmene && sorts & 1 << i != 0)
    }

    /// Les cases à essayer d'un sort qui déplace quelqu'un, `ensuite` étant les sorts
    /// que les PA permettront encore.
    fn trajets(&mut self, i: usize, ici: &Place, scene: u64, ensuite: u64) -> Rc<Vec<Visable>> {
        let emmene = self.fiches[i].emmene;
        // Celui dont l'arrivée se choisit : ce qu'on atteint de là la départage.
        let porte = self.partie.scene.porte().filter(|_| self.fiches[i].pose);
        let choisi = if emmene { Some(Qui::Lanceur) } else { porte.map(Qui::Ennemi) };
        let suivi = emmene && (self.partie.pm_restants() > 0 || self.emmenent(ensuite));
        let cle = empreinte(&(i, ici.cle, scene, choisi.map(|_| ensuite), suivi));
        if let Some(t) = self.trajets.get(&cle) {
            return Rc::clone(t);
        }
        let retour = self.partie.pause();
        // Les cases de même résultat, et l'éventail à l'arrivée de chacune.
        let mut groupes: Vec<(u64, Vec<&Visable>, Vec<Eventail>)> = Vec::new();
        let (mut toutes, mut arrivees) = (Vec::new(), Vec::new());
        for v in self.visables(i, ici) {
            let (mut apres, _) = self.partie.deplacer(&self.partie.combat.sorts()[i].moves, v.case);
            // Un piège posé en plus du reste ne distingue pas sa case.
            apres.pieges_mut().retain(|p| retour.scene.pieges().contains(p));
            let sans_effet = v.touches == 0 && empreinte(&apres) == scene;
            if sans_effet && !self.fiches[i].sert_a_vide {
                continue;
            }
            let mut eventail = Eventail::new();
            if let Some(qui) = choisi {
                toutes.push(v);
                arrivees.push(apres.lanceur());
                self.partie.scene = apres.clone();
                self.partie.suivre_la_scene();
                eventail = self.eventail(ensuite);
                self.partie.reprendre(&retour);
                apres.placer(qui, Case::new(0, 0));
            }
            let resultat = empreinte(&(v.atteinte, &apres));
            match groupes.iter_mut().find(|(r, ..)| *r == resultat) {
                Some((_, cases, eventails)) => {
                    cases.push(v);
                    eventails.push(eventail);
                }
                None => groupes.push((resultat, vec![v], vec![eventail])),
            }
        }
        let retenues = groupes.iter().flat_map(|(_, cases, e)| les_plus_larges(e).into_iter().map(|k| cases[k]));
        let mut trajets: Vec<Visable> = retenues.cloned().collect();
        if suivi {
            for k in self.approches(&arrivees) {
                if trajets.iter().all(|t| t.case != toutes[k].case) {
                    trajets.push(toutes[k].clone());
                }
            }
        }
        let trajets = Rc::new(trajets);
        self.trajets.insert(cle, Rc::clone(&trajets));
        trajets
    }

    /// Les chemins vers les cases d'où les sorts encore à portée de PA atteignent plus que
    /// d'ici.
    fn marches(&mut self) -> Rc<Vec<Vec<Case>>> {
        let pa = u8::try_from(self.partie.combat.pa()).unwrap_or(0);
        let ensuite = payables(&self.partie.combat.couts(), pa);
        let cle = empreinte(&(self.place().cle, self.partie.pm_restants(), ensuite));
        if let Some(m) = self.marches.get(&cle) {
            return Rc::clone(m);
        }
        let retour = self.partie.pause();
        let mut chemins: Vec<Vec<Case>> = self.partie.marche().into_values().collect();
        chemins.sort_by_key(Vec::len);
        chemins.insert(0, Vec::new());
        let mut eventails = Vec::new();
        for chemin in &chemins {
            let (apres, suites) = self.partie.sur_une_copie(|scene, ctx| scene.marcher(chemin, ctx));
            self.partie.scene = apres;
            self.partie.traverser(chemin);
            self.partie.suivre_la_scene();
            let mut eventail = self.eventail(ensuite);
            eventail.extend(pieges_partis(&suites));
            eventail.sort_unstable();
            eventails.push(eventail);
            self.partie.reprendre(&retour);
        }
        let mut utiles = les_plus_larges(&eventails);
        if self.partie.combat.lit_les_pm() {
            // Au même éventail, un pas de plus peut frapper plus fort.
            eventails.reverse();
            utiles.extend(les_plus_larges(&eventails).into_iter().map(|k| chemins.len() - 1 - k));
        }
        utiles.sort_unstable();
        utiles.dedup();
        let marches = Rc::new(utiles.into_iter().filter(|&k| k > 0).map(|k| chemins[k].clone()).collect::<Vec<_>>());
        self.marches.insert(cle, Rc::clone(&marches));
        marches
    }

    /// Où poser ce piège : d'abord là où `ensuite`, les sorts que les PA permettront
    /// encore, ou une marche peuvent le faire partir sur le plus d'ennemis.
    fn poses(&mut self, i: usize, ici: &Place, ensuite: u64) -> Rc<Vec<Visable>> {
        let cle = empreinte(&(i, ici.cle, self.partie.pm_restants(), ensuite));
        if let Some(p) = self.poses.get(&cle) {
            return Rc::clone(p);
        }
        let mut entrees: Vec<(Qui, Case)> = Vec::new();
        for k in (0..self.fiches.len()).filter(|k| ensuite & 1 << k != 0) {
            entrees.extend(self.visables(k, ici).iter().flat_map(|v| &v.entrees));
        }
        if !self.sur_place {
            for (vers, chemin) in self.partie.marche() {
                entrees.push((Qui::Lanceur, vers));
                if ici.piegees.contains(&vers) {
                    let (_, suites) = self.partie.sur_une_copie(|scene, ctx| scene.marcher(&chemin, ctx));
                    entrees.extend(suites.deplacements.iter().flat_map(|d| d.cases.iter().map(|&c| (d.qui, c))));
                }
            }
        }
        entrees.sort_unstable();
        entrees.dedup();
        let vues = self.visables(i, ici);
        let (scene, plateau) = (&self.partie.scene, &self.partie.plateau);
        let ennemis: Vec<(usize, Case)> =
            (0..self.partie.combat.ennemis().len()).filter_map(|e| Some((e, scene.ennemi(e)?))).collect();
        let Some(piege) = &self.fiches[i].piege else { return Rc::default() };
        let ecart = |c: Case, de: Case| (c.x - de.x, c.y - de.y);
        // Ce que le piège posé là inflige si `qui` y entre.
        let vaut = |centre: Case, (qui, entree): (Qui, Case)| -> Damage {
            let place = |q: Qui, c: Case| if q == qui { entree } else { c };
            let places = || ennemis.iter().map(|&(e, c)| (e, place(Qui::Ennemi(e), c)));
            let dedans = |zone: &Autour| {
                let siens =
                    places().filter(|(e, c)| self.ennemi.is_none_or(|x| x == *e) && zone.contains(&ecart(*c, centre)));
                siens.map(|(_, c)| c).collect::<Vec<_>>()
            };
            let libre = |c: Case| {
                plateau.est_sol(c) && c != place(Qui::Lanceur, scene.lanceur()) && places().all(|(_, x)| x != c)
            };
            let bute = |c: Case, distance: i32| {
                let t = direction(centre, c).map(|pas| trajet(c, pas, distance, libre, |_| false));
                let retirees = t.filter(|t| t.arret == Arret::Barre).map_or(0, |t| t.restantes);
                (0..retirees).map(|_| self.une_case).sum::<Damage>()
            };
            let coups = piege.coups.iter().flat_map(|(zone, degats)| dedans(zone).into_iter().map(|_| *degats));
            let poussees =
                piege.poussees.iter().flat_map(|&(ref zone, d)| dedans(zone).into_iter().map(move |c| (c, d)));
            coups.chain(poussees.map(|(c, d)| bute(c, d))).sum()
        };
        let mut notes: Vec<(Reverse<(Damage, usize)>, usize)> = Vec::new();
        for (k, v) in vues.iter().enumerate() {
            let la = entrees.iter().filter(|(_, c)| piege.declenche.contains(&ecart(*c, v.case)));
            let valeurs: Vec<Damage> = la.map(|&e| vaut(v.case, e)).filter(|&x| x != Damage::ZERO).collect();
            if let Some(&mieux) = valeurs.iter().max() {
                notes.push((Reverse((mieux, valeurs.len())), k));
            }
        }
        notes.sort_unstable();
        let poses = Rc::new(notes.into_iter().take(POSES).map(|(_, k)| vues[k].clone()).collect::<Vec<_>>());
        self.poses.insert(cle, Rc::clone(&poses));
        poses
    }

    /// Combien de fois ce lancer peut encore partir, et ce qu'il coûte.
    fn restants(&self, i: usize, v: &Visable) -> Option<(u8, u8)> {
        let p = &self.partie;
        p.combat.restants(i, v.vise, v.pilote).filter(|_| p.condition(&p.combat.sorts()[i]))
    }

    /// Les lancers qui se distinguent depuis cette place, dans les PA et les limites du
    /// moment.
    fn possibles(&mut self) -> Vec<(usize, Case)> {
        let ici = self.place();
        let pa = u8::try_from(self.partie.combat.pa()).unwrap_or(0);
        let couts = self.partie.combat.couts();
        let scene = empreinte(&self.partie.scene);
        let part = |r: &Self, i: usize, v: &Visable| r.restants(i, v).is_some_and(|(_, cout)| cout <= pa);
        let mut out = Vec::new();
        for (i, &cout) in couts.iter().enumerate() {
            let vues = self.visables(i, &ici).iter().filter(|v| part(self, i, v));
            if !self.fiches[i].bouge {
                out.extend(vues.map(|v| (i, v.case)));
            } else if vues.count() > 0 {
                let ensuite = payables(&couts, pa.saturating_sub(cout));
                let trajets = match self.fiches[i].piege {
                    Some(_) => self.poses(i, &ici, ensuite),
                    None => self.trajets(i, &ici, scene, ensuite),
                };
                out.extend(trajets.iter().filter(|v| part(self, i, v)).map(|v| (i, v.case)));
            }
        }
        out
    }

    // -- la recherche ----------------------------------------------------------

    /// Ce que ce fil prend de ce niveau : chaque début trouvé, et la clef de son état.
    fn travailler(&mut self, ici: &Pause, niveau: &Niveau) -> Trouves {
        let mut out = Vec::new();
        loop {
            let k = niveau.suivant.fetch_add(1, Ordering::Relaxed);
            match niveau.travaux.get(k) {
                None => return out,
                Some(Travail::Marche(chemin)) => {
                    self.partie.reprendre(ici);
                    let vu = self.marcher(chemin, None, (niveau.rang, k, 0));
                    out.extend(self.debut(vu, None, &niveau.vus));
                }
                Some(Travail::Lancers(d)) => {
                    self.partie.reprendre(&d.pause);
                    let lancers = self.possibles();
                    // Deux marches de suite n'en font qu'une.
                    let marches = match d.dernier.as_deref() {
                        Some(Lien { pas: Pas::Lancer { .. }, .. }) if !self.sur_place => self.marches(),
                        _ => Rc::default(),
                    };
                    for (j, chemin) in marches.iter().enumerate() {
                        let vu = self.marcher(chemin, Some(d), (niveau.rang, k, lancers.len() + j));
                        out.extend(self.debut(vu, Some(d), &niveau.vus));
                        self.partie.reprendre(&d.pause);
                    }
                    for (j, lancer) in lancers.into_iter().enumerate() {
                        out.extend(self.poursuivre(d, lancer, (niveau.rang, k, j), &niveau.vus));
                        self.partie.reprendre(&d.pause);
                    }
                }
            }
        }
    }

    /// Marche à la suite de ce début, ou du départ.
    fn marcher(&mut self, chemin: &[Case], avant: Option<&Debut>, rang: (usize, usize, usize)) -> Vu {
        let fait = self.partie.marcher(chemin).unwrap_or_default();
        let degats = self.somme(&fait.coups);
        let (faits, dernier) = avant.map_or((Damage::ZERO, None), |d| (d.faits, d.dernier.clone()));
        let dernier = match chemin.last() {
            Some(&vers) => {
                Some(Arc::new(Lien { avant: dernier, pas: Pas::Marche { vers, pas: chemin.len(), degats } }))
            }
            None => dernier,
        };
        Vu { faits: faits + degats, rang, dernier }
    }

    /// Le combat du moment, comme début de suite ; `None` si un autre chemin a déjà mené
    /// là en infligeant autant. Ne revient pas en arrière.
    fn debut(&mut self, vu: Vu, avant: Option<&Debut>, vus: &Vus) -> Option<(u64, Debut)> {
        let mut cle = self.partie.empreinte();
        if let Some(d) = avant.filter(|_| self.partie.scene.porte().is_some()) {
            // Ses offres viennent de ce début : voir `offres`.
            cle = empreinte(&(cle, &d.offres));
        }
        let (faits, dernier) = (vu.faits, vu.dernier.clone());
        if !noter(vus, cle, vu) {
            return None;
        }
        let pause = Box::new(self.partie.pause());
        let pa = self.partie.combat.pa();
        let ici = self.place();
        let offres = self.offres(&ici, avant);
        // Ce qui tombe à la fin du tour, puis à l'ouverture du suivant, si plus rien ne
        // se lance.
        let (fin, ouverture) = self.partie.finir().unwrap_or_default();
        let total = faits + self.somme(&fin.coups) + self.somme(&ouverture.coups);
        let promesse = total + encore(pa, &offres);
        Some((cle, Debut { pause, dernier, pa, place: ici.cle, faits, total, offres, promesse }))
    }

    /// Ce lancer à la suite de ce début, s'il part.
    fn poursuivre(
        &mut self,
        d: &Debut,
        (sort, case): (usize, Case),
        rang: (usize, usize, usize),
        vus: &Vus,
    ) -> Option<(u64, Debut)> {
        let (cout, fait) = self.partie.lancer(&self.fiches[sort].nom, case).ok()?;
        let degats = self.somme(&fait.coups);
        let lien = Lien { avant: d.dernier.clone(), pas: Pas::Lancer { sort, case, cout, degats } };
        self.debut(Vu { faits: d.faits + degats, rang, dernier: Some(Arc::new(lien)) }, Some(d), vus)
    }

    /// Ce que chaque sort offre dans l'état du moment, ce que font les pièges au sol mis à
    /// part : voir `declenchements`. Qui porte ne peut que jeter : les autres sorts gardent
    /// ce qu'ils offraient avant.
    fn offres(&mut self, ici: &Place, avant: Option<&Debut>) -> Arc<[Offre]> {
        let pa = u8::try_from(self.partie.combat.pa()).unwrap_or(0);
        let porte = self.partie.scene.porte().is_some();
        let sorts = 0..self.fiches.len();
        let offre = |i: usize| {
            let mut mieux = (Damage::ZERO, 0, 0);
            if porte && !self.fiches[i].jette {
                return avant.map_or(mieux, |d| d.offres[i]);
            }
            let cases = self.visables(i, ici);
            for v in self.frappes(i, ici).iter().map(|&(_, k)| &cases[k]) {
                let Some((fois, cout)) = self.restants(i, v) else { continue };
                if cout <= pa {
                    let d = self.estimer(i, v, ici);
                    if d > mieux.0 {
                        mieux = (d, fois, cout);
                    }
                }
            }
            mieux
        };
        let mut offres: Vec<Offre> = sorts.map(offre).collect();
        if !ici.piegees.is_empty() {
            self.declenchements(ici, pa, &mut offres);
        }
        offres.into()
    }

    /// Ce que valent les gestes qui font partir les pièges au sol : le mieux de chaque
    /// groupe de pièges, une seule fois, à la place d'un lancer ordinaire du même sort.
    fn declenchements(&mut self, ici: &Place, pa: u8, offres: &mut Vec<Offre>) {
        let retour = self.partie.pause();
        let partis = |p: &Partie| {
            let reste = |x: &Piege| p.scene.pieges().contains(x);
            let poses = retour.scene.pieges().iter().zip(0..64);
            poses.filter(|(x, _)| !reste(x)).fold(0u64, |m, (_, k)| m | 1 << k)
        };
        // Ce qu'infligent les pièges, le coût et l'offre du geste, son sort et les pièges
        // partis.
        let mut gestes: Vec<(Damage, Reverse<u8>, Damage, Option<usize>, u64)> = Vec::new();
        for i in 0..self.fiches.len() {
            let mut essayes = HashSet::with_hasher(StateHash);
            for v in self.visables(i, ici).iter().filter(|v| v.declenche) {
                let Some((_, cout)) = self.restants(i, v).filter(|&(_, cout)| cout <= pa) else { continue };
                if !essayes.insert(v.atteinte) {
                    continue;
                }
                if let Ok((_, fait)) = self.partie.lancer(&self.fiches[i].nom, v.case) {
                    let (propre, des_pieges) = fait.coups.split_at(fait.du_sort);
                    let des_pieges = self.somme(des_pieges);
                    let tout = self.somme(propre) + des_pieges;
                    gestes.push((des_pieges, Reverse(cout), tout, Some(i), partis(&self.partie)));
                }
                self.partie.reprendre(&retour);
            }
        }
        if !self.sur_place {
            let marche = self.partie.marche().into_iter();
            for (_, chemin) in marche.filter(|(vers, _)| ici.piegees.contains(vers)) {
                let fait = self.partie.marcher(&chemin).unwrap_or_default();
                let degats = self.somme(&fait.coups);
                gestes.push((degats, Reverse(0), degats, None, partis(&self.partie)));
                self.partie.reprendre(&retour);
            }
        }
        gestes.sort_by_key(|g| Reverse(*g));
        let mut pris = 0;
        for (des_pieges, Reverse(cout), tout, sort, partis) in gestes {
            if des_pieges != Damage::ZERO && partis & pris == 0 {
                pris |= partis;
                if let Some(i) = sort {
                    offres[i].1 = offres[i].1.saturating_sub(1);
                }
                offres.push((tout, 1, cout));
            }
        }
    }

    fn estimer(&mut self, i: usize, v: &Visable, ici: &Place) -> Damage {
        let mut h = StateHash.build_hasher();
        (i, v.atteinte, ici.cle).hash(&mut h);
        self.partie.combat.lus(i, (0..64).filter(|e| v.touches & 1 << e != 0), &mut h);
        let cle = h.finish();
        if let Some(&d) = self.estimations.get(&cle) {
            return d;
        }
        let jete = self.partie.jete(&self.partie.combat.sorts()[i]);
        let retour = jete.map(|_| self.partie.pause());
        if let Some(e) = jete {
            self.partie.combat.porter(None);
            self.partie.combat.placer(e, v.case);
        }
        let vers = Vers { visee: v.case, arrivee: v.arrivee };
        let coups = self.partie.combat.estimer(i, vers, &v.butees).unwrap_or_default();
        if let Some(r) = retour {
            self.partie.reprendre(&r);
        }
        let d = self.somme(&coups);
        self.estimations.insert(cle, d);
        d
    }
}

/// Les ennemis que blessent les pièges partis.
fn pieges_touchent(suites: &Suites) -> impl Iterator<Item = usize> + '_ {
    suites.pieges.iter().flat_map(|(_, _, eclat)| match eclat {
        Eclat::Part => Vec::new(),
        Eclat::Frappe { ennemi, .. } => vec![*ennemi],
        Eclat::Bute(b) => b.blesses().map(|(e, _)| e).collect(),
    })
}

/// Ce que font les pièges partis, pour un [`Eventail`].
fn pieges_partis(suites: &Suites) -> Option<u64> {
    (!suites.pieges.is_empty()).then(|| empreinte(&suites.pieges))
}

/// Les fils de la recherche, chacun avec sa propre partie.
struct Equipe {
    fils: Vec<(Sender<Arc<Niveau>>, Receiver<Trouves>)>,
}

impl Equipe {
    fn ouvrir<'s>(
        portee: &'s Portee<'s, '_>,
        fils: usize,
        table: &'s Table,
        places: &'s Places,
        demande: &'s DemandeDeSuite,
        ici: &'s Pause,
    ) -> Equipe {
        let un_fil = |_| {
            let (envoi, a_faire) = channel::<Arc<Niveau>>();
            let (rendu, rendus) = channel();
            portee.spawn(move || {
                let (partie, _) = table.ouvrir().expect("la même partie s'est déjà ouverte");
                let mut recherche = Recherche::nouvelle(partie, places, demande);
                for niveau in a_faire {
                    if rendu.send(recherche.travailler(ici, &niveau)).is_err() {
                        break;
                    }
                }
            });
            (envoi, rendus)
        };
        Equipe { fils: (0..fils).map(un_fil).collect() }
    }

    /// Les débuts où mènent ces travaux, dans leur ordre.
    fn faire(&self, rang: usize, travaux: Vec<Travail>, vus: &Arc<Vus>) -> Vec<Debut> {
        let niveau = Arc::new(Niveau { rang, travaux, suivant: AtomicUsize::new(0), vus: Arc::clone(vus) });
        for (envoi, _) in &self.fils {
            envoi.send(Arc::clone(&niveau)).expect("le fil attend");
        }
        let trouves: Vec<_> = self.fils.iter().flat_map(|(_, r)| r.recv().expect("le fil répond")).collect();
        let vus = vus.lock().expect("aucun fil ne panique ici");
        let mut trouves: Vec<_> = trouves
            .into_iter()
            .map(|(cle, d)| (&vus[&cle], d))
            .filter(|(vu, d)| vu.faits == d.faits)
            .map(|(vu, mut d)| {
                d.dernier.clone_from(&vu.dernier);
                (vu.rang, d)
            })
            .collect();
        trouves.sort_unstable_by_key(|(rang, _)| *rang);
        trouves.into_iter().map(|(_, d)| d).collect()
    }

    /// Une passe, depuis ces débuts : à chaque geste de plus, les `largeur` meilleurs de
    /// chaque nombre de PA restants. Rend le meilleur, et vrai si aucun n'a été écarté.
    fn passe(&self, debuts: &[Debut], largeur: usize) -> (Debut, bool) {
        let vus = Arc::default();
        let mut meilleur = le_meilleur(debuts).clone();
        let (mut niveau, mut entiere) = retenir(debuts.to_vec(), largeur);
        for rang in 1..GESTES {
            let suivants = self.faire(rang, niveau.into_iter().map(Travail::Lancers).collect(), &vus);
            if suivants.is_empty() {
                break;
            }
            let mieux = le_meilleur(&suivants);
            if mieux.valeur() > meilleur.valeur() {
                meilleur = mieux.clone();
            }
            let (gardes, tous) = retenir(suivants, largeur);
            niveau = gardes;
            entiere &= tous;
        }
        (meilleur, entiere)
    }
}

/// Les `largeur` débuts les plus prometteurs de chaque nombre de PA restants, et vrai
/// si aucun n'est écarté.
fn retenir(debuts: Vec<Debut>, largeur: usize) -> (Vec<Debut>, bool) {
    let mut par_pa: BTreeMap<i16, Vec<Debut>> = BTreeMap::new();
    for d in debuts {
        par_pa.entry(d.pa).or_default().push(d);
    }
    let (mut out, mut tous) = (Vec::new(), true);
    for (_, mut debuts) in par_pa.into_iter().rev() {
        debuts.sort_by_key(|d| Reverse(d.promesse));
        if debuts.len() > largeur {
            tous = false;
            let mut a_cette_place: HashMap<u64, usize, StateHash> = HashMap::default();
            let mut jumeaux: HashMap<Damage, usize, StateHash> = HashMap::default();
            let (gardes, autres): (Vec<_>, Vec<_>) = debuts.into_iter().partition(|d| {
                let j = jumeaux.entry(d.promesse).or_default();
                *j += 1;
                let n = a_cette_place.entry(d.place).or_default();
                *n += usize::from(*j <= JUMEAUX);
                *j <= JUMEAUX && *n <= PAR_PLACE
            });
            debuts = gardes.into_iter().chain(autres).take(largeur).collect();
        }
        out.extend(debuts);
    }
    (out, tous)
}

/// Ce que ces PA infligeraient si aucun lancer ne changeait plus rien.
fn encore(pa: i16, offres: &[Offre]) -> Damage {
    let pa = usize::try_from(pa).unwrap_or(0);
    let mut sac = vec![Damage::ZERO; pa + 1];
    for &(degats, fois, cout) in offres.iter().filter(|o| o.0 != Damage::ZERO) {
        let cout = usize::from(cout);
        for _ in 0..fois {
            for p in (cout..=pa).rev() {
                sac[p] = sac[p].max(sac[p - cout] + degats);
            }
        }
    }
    sac[pa]
}

/// De deux pareils, le premier.
fn le_meilleur(debuts: &[Debut]) -> &Debut {
    debuts.iter().rev().max_by_key(|d| d.valeur()).expect("un début au moins")
}

/// Ce que le lanceur a de mieux à jouer après ces gestes.
pub fn suite_json(demande: &DemandeDeSuite) -> Result<String, String> {
    let fils = std::thread::available_parallelism().map_or(1, |n| n.get().min(FILS));
    Ok(suite(demande, &LARGEURS, PATIENCE, fils)?.to_string())
}

fn suite(demande: &DemandeDeSuite, largeurs: &[usize], patience: Duration, fils: usize) -> Result<Value, String> {
    let ouverture = Instant::now();
    let table = Table::dresser(&demande.requete)?;
    let (mut partie, _) = table.ouvrir()?;
    for g in &demande.gestes {
        partie.jouer(g).map_err(|r| r.to_string())?;
    }
    let ici = partie.pause();
    let mut marches: Vec<Vec<Case>> = vec![Vec::new()];
    if !demande.sur_place {
        marches.extend(partie.marche().into_values());
    }
    let places = Places::default();
    let (rien, meilleur) = std::thread::scope(|portee| {
        let equipe = Equipe::ouvrir(portee, fils, &table, &places, demande, &ici);
        let vus = Arc::default();
        let departs = equipe.faire(0, marches.into_iter().map(Travail::Marche).collect(), &vus);
        let rien = departs[0].clone();
        let mut debuts = equipe.faire(1, departs.iter().cloned().map(Travail::Lancers).collect(), &vus);
        debuts.splice(0..0, departs);
        let mut meilleur = le_meilleur(&debuts).clone();
        for (k, &largeur) in largeurs.iter().enumerate() {
            let debut = Instant::now();
            let (trouve, entiere) = equipe.passe(&debuts, largeur);
            let mieux = trouve.valeur() > meilleur.valeur();
            if mieux {
                meilleur = trouve;
            }
            // La passe suivante prend environ quatre fois le temps de celle-ci.
            if entiere || (k > 0 && !mieux) || ouverture.elapsed() + 4 * debut.elapsed() > patience {
                break;
            }
        }
        (rien, meilleur)
    });
    partie.reprendre(&meilleur.pause);
    let mut gestes = Vec::new();
    let mut lien = meilleur.dernier.as_deref();
    while let Some(Lien { avant, pas }) = lien {
        gestes.push(match *pas {
            Pas::Marche { vers, pas, degats } => {
                json!({ "geste": "marcher", "case": paire(vers), "cout": pas, "degats": degats.as_f64() })
            }
            Pas::Lancer { sort, case, cout, degats } => {
                let def = &partie.combat.sorts()[sort];
                json!({
                    "geste": "lancer",
                    "sort": def.id,
                    "nom": def.name.fr,
                    "facon": def.name.fr,
                    "case": paire(case),
                    "cout": cout,
                    "degats": degats.as_f64(),
                })
            }
        });
        lien = avant.as_deref();
    }
    gestes.reverse();
    // Ce qui serait tombé sans rien jouer n'est pas à cette suite.
    let ensuite = meilleur.total.as_f64() - meilleur.faits.as_f64() - rien.total.as_f64();
    Ok(json!({
        "gestes": gestes,
        "degats": meilleur.faits.as_f64(),
        "ensuite": ensuite,
        "pa": meilleur.pa,
        "pm": partie.pm_restants(),
    }))
}

#[cfg(test)]
mod tests {
    use dofus_ruleset::{CastAt, MaskDef, StateEffect, StateTrigger};

    use super::super::tests::{demande, fin, sans_refus, BOTTES, CROCOBUR, MENALT, SYLVESTRE};
    use super::*;

    /// Des sorts du Sacrieur qui retiennent, et d'autres qui s'en trouvent empêchés.
    const ENTRAVES: [&str; 6] =
        ["pilori", "couronne_d_epines", "hostilite", "condensation", "transposition", "fulgurance"];

    fn lue(demande: &Value) -> DemandeDeSuite {
        serde_json::from_value(demande.clone()).unwrap()
    }

    /// Une seule passe : ce qu'elle trouve ne dépend pas du temps qu'elle prend.
    fn suite_de(demande: &Value, largeur: usize) -> Value {
        suite(&lue(demande), &[largeur], Duration::ZERO, 1).unwrap()
    }

    fn somme(fait: &Value) -> f64 {
        fait["coups"].as_array().unwrap().iter().map(|c| c["degats"].as_f64().unwrap()).sum()
    }

    /// Ce qui tombe de la fin d'un tour au début du suivant.
    fn tombe(fin: &Value) -> f64 {
        somme(fin) + somme(&fin["debut"])
    }

    fn pareils(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    /// Chaque classe à part, sur des barres de `taille` sorts pris tous les `pas`.
    fn par_classe(taille: usize, pas: usize, essai: impl Fn(u32, &[&str]) + Sync) {
        let essai = &essai;
        std::thread::scope(|s| {
            for (classe, _, _) in crate::solve::CLASSES {
                s.spawn(move || {
                    let regles = crate::solve::load_ruleset(*classe).unwrap();
                    let sorts: Vec<&str> = regles.spells.iter().map(|s| s.id.as_str()).collect();
                    sorts.chunks(pas).for_each(|deck| essai(*classe, &deck[..taille.min(deck.len())]));
                });
            }
        });
    }

    /// Rejouée geste par geste, une suite coûte et inflige ce qu'elle annonce, et laisse
    /// tomber ensuite ce qu'elle annonce aussi.
    #[test]
    fn une_suite_se_joue_telle_qu_elle_s_annonce() {
        par_classe(12, 24, |classe, deck| {
            let d = demande(classe, &[CROCOBUR], deck, (0, 0), &[(1, 0), (3, 1), (-2, 3)]);
            let s = suite_de(&d, 2);
            let gestes = s["gestes"].as_array().unwrap();
            let r = sans_refus(d.clone(), gestes);
            assert_eq!((&s["pa"], &s["pm"]), (&r["pa"]["reste"], &r["pm"]["reste"]), "{classe}");
            let r = sans_refus(d.clone(), &[gestes, &[fin()][..]].concat());
            let faits = r["gestes"].as_array().unwrap();
            let mut total = 0.0;
            for (g, f) in gestes.iter().zip(faits) {
                assert_eq!(g["cout"], f["cout"], "{classe} : {g}");
                assert!(pareils(g["degats"].as_f64().unwrap_or(0.0), somme(f)), "{classe} : {g}");
                total += somme(f);
            }
            assert!(total > 0.0 || deck.len() < 24, "{classe}");
            assert!(pareils(s["degats"].as_f64().unwrap(), total), "{classe} : {s}");
            let sans_rien = sans_refus(d, &[fin()]);
            let en_plus = tombe(&faits[gestes.len()]) - tombe(&sans_rien["gestes"][0]);
            assert!(pareils(s["ensuite"].as_f64().unwrap(), en_plus), "{classe} : {} et {en_plus}", s["ensuite"]);
        });
    }

    /// Fait voir des tours pris au hasard, marches comprises, avant chaque geste et quand
    /// plus rien ne part.
    fn au_hasard(demande: &Value, tours: usize, voir: impl Fn(&mut Recherche)) {
        let d = lue(demande);
        sur_cette_table(&Table::dresser(&d.requete).unwrap(), &d, tours, voir);
    }

    fn sur_cette_table(table: &Table, d: &DemandeDeSuite, tours: usize, voir: impl Fn(&mut Recherche)) {
        let places = Places::default();
        let mut r = Recherche::nouvelle(table.ouvrir().unwrap().0, &places, d);
        for g in &d.gestes {
            r.partie.jouer(g).unwrap();
        }
        let depart = r.partie.pause();
        let mut graine = 1usize;
        let mut tirer = |parmi: usize| {
            graine = graine.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (graine >> 33).checked_rem(parmi)
        };
        for _ in 0..tours {
            r.partie.reprendre(&depart);
            loop {
                voir(&mut r);
                let chemins: Vec<Vec<Case>> = r.partie.marche().into_values().collect();
                if let Some(k) = tirer(3).filter(|&x| x == 0).and_then(|_| tirer(chemins.len())) {
                    r.partie.marcher(&chemins[k]).unwrap();
                    continue;
                }
                let possibles = r.possibles();
                let Some(k) = tirer(possibles.len()) else { break };
                let (sort, case) = possibles[k];
                r.partie.lancer(&r.fiches[sort].nom, case).unwrap();
            }
        }
    }

    /// Ce que la recherche retient d'un état et relit dans un autre, elle l'y
    /// retrouverait en le recalculant.
    #[test]
    fn ce_qui_se_relit_se_recalcule_pareil() {
        let lire = |r: &mut Recherche| {
            let ici = r.place();
            (r.possibles(), r.marches().to_vec(), r.offres(&ici, None))
        };
        let relire = |r: &mut Recherche| {
            let relu = lire(r);
            let communes = std::mem::take(&mut *r.places.lock().unwrap());
            let siennes = std::mem::take(&mut r.vues);
            let (trajets, marches) = (std::mem::take(&mut r.trajets), std::mem::take(&mut r.marches));
            let (poses, estimations) = (std::mem::take(&mut r.poses), std::mem::take(&mut r.estimations));
            assert_eq!(relu, lire(r));
            *r.places.lock().unwrap() = communes;
            (r.vues, r.trajets, r.marches, r.poses, r.estimations) = (siennes, trajets, marches, poses, estimations);
        };
        par_classe(24, 24, |classe, deck| {
            let objets = if classe % 3 == 0 { [MENALT, SYLVESTRE] } else { [BOTTES, CROCOBUR] };
            au_hasard(&demande(classe, &objets, deck, (0, 0), &[(3, 0), (-2, 2), (4, 4)]), 3, relire);
        });
        // Des états qui retiennent, chez l'un ou chez l'autre.
        au_hasard(&demande(11, &[], &ENTRAVES, (0, 0), &[(3, 0), (-2, 2), (4, 4)]), 20, relire);
        // Des glyphes, déclenchés ou traversés : la Mise en Garde attend le second tour.
        let au_sol = ["paturage", "terre_brulee", "transhumance", "mise_en_garde"];
        let mut d = demande(1, &[], &au_sol, (0, 0), &[(3, 0), (-2, 2), (4, 4)]);
        d["gestes"] = json!([fin()]);
        au_hasard(&d, 20, relire);
        // Un coup qui frappe chaque ennemi portant un état.
        let peints = ["peinture_de_guerre", "pinceau_tribal"];
        au_hasard(&demande(7, &[], &peints, (0, 0), &[(3, 0), (-2, 2), (4, 4)]), 10, relire);
        // Un sort qui repousse après avoir ramené son lanceur d'où il vient.
        let d = lue(&demande(8, &[], &["intimidation"], (0, 0), &[(3, 0), (4, 0), (1, 2)]));
        let mut table = Table::dresser(&d.requete).unwrap();
        for s in table.regles.spells.iter_mut().filter(|s| s.id == "intimidation") {
            let mask = MaskDef { caster: true, ..MaskDef::default() };
            s.moves.insert(0, MoveDef { kind: MoveKind::PreviousCell, mask, zone: None, chance: None });
        }
        sur_cette_table(&table, &d, 30, relire);
    }

    /// Un bond choisit aussi d'où marcher ensuite, s'il reste des PM.
    #[test]
    fn un_bond_se_choisit_avec_les_pm_qui_restent() {
        let mut d = demande(8, &[], &["bond"], (0, 0), &[(7, 7), (-7, -7)]);
        d["requete"]["ajout"] = Value::Null;
        let d = lue(&d);
        let table = Table::dresser(&d.requete).unwrap();
        let places = Places::default();
        let mut r = Recherche::nouvelle(table.ouvrir().unwrap().0, &places, &d);
        let depart = r.partie.pause();
        let [direct, detour] = [&[(1, 0)][..], &[(0, 1), (0, 0), (1, 0)]].map(|chemin| {
            r.partie.reprendre(&depart);
            r.partie.marcher(&chemin.iter().map(|&(x, y)| Case::new(x, y)).collect::<Vec<_>>()).unwrap();
            r.possibles().len()
        });
        assert!(direct > detour, "{direct} et {detour}");
    }

    /// Une marche compte le glyphe qu'elle traverse, même si elle finit ailleurs, tant que le
    /// lanceur n'a pas ce qu'il donne.
    #[test]
    fn une_marche_peut_traverser_un_glyphe() {
        let d = lue(&demande(1, &[], &["paturage", "houlette"], (0, 0), &[(2, 2)]));
        let table = Table::dresser(&d.requete).unwrap();
        let places = Places::default();
        let mut r = Recherche::nouvelle(table.ouvrir().unwrap().0, &places, &d);
        // La Houlette part dans l'axe, de (0, 2) comme de (2, 0) : le glyphe couvre le
        // chemin du second.
        r.partie.lancer("Pâturage", Case::new(1, -1)).unwrap();
        let traverse = |r: &mut Recherche| r.marches().iter().any(|m| m.last() == Some(&Case::new(2, 0)));
        assert!(traverse(&mut r));
        r.partie.combat.donner("aura_paturage", 1);
        r.partie.combat.donner("armure_venteuse", 1);
        assert!(!traverse(&mut r));
    }

    /// Un début annonce ce que donne sa suite, rejouée depuis le départ.
    #[test]
    fn un_debut_vaut_ce_que_donne_sa_suite() {
        par_classe(8, 24, |classe, deck| {
            let d = lue(&demande(classe, &[], deck, (0, 0), &[(1, 0), (3, 1)]));
            let table = Table::dresser(&d.requete).unwrap();
            let places = Places::default();
            let mut r = Recherche::nouvelle(table.ouvrir().unwrap().0, &places, &d);
            let depart = r.partie.pause();
            let rejouer = |r: &mut Recherche, debut: &Debut| {
                let mut pas = Vec::new();
                let mut lien = debut.dernier.as_deref();
                while let Some(l) = lien {
                    pas.push(l.pas);
                    lien = l.avant.as_deref();
                }
                r.partie.reprendre(&depart);
                let (mut faits, mut offres) = (Damage::ZERO, Vec::new());
                for k in (0..=pas.len()).rev() {
                    let ici = r.place();
                    // Qui porte garde ce qu'offraient les sorts qui ne jettent pas.
                    let porte = r.partie.scene.porte().is_some();
                    let neuves = r.offres(&ici, None);
                    let garde = |i: usize| porte && r.fiches.get(i).is_some_and(|f| !f.jette);
                    offres = (0..neuves.len()).map(|i| if garde(i) { offres[i] } else { neuves[i] }).collect();
                    match k.checked_sub(1).map(|k| pas[k]) {
                        Some(Pas::Marche { vers, .. }) => {
                            let chemin = r.partie.marche()[&vers].clone();
                            let fait = r.partie.marcher(&chemin).unwrap();
                            faits += r.somme(&fait.coups);
                        }
                        Some(Pas::Lancer { sort, case, .. }) => {
                            let (_, fait) = r.partie.lancer(&r.fiches[sort].nom, case).unwrap();
                            faits += r.somme(&fait.coups);
                        }
                        None => {}
                    }
                }
                (faits, r.partie.combat.pa(), offres)
            };
            std::thread::scope(|portee| {
                let equipe = Equipe::ouvrir(portee, 1, &table, &places, &d, &depart);
                let vus = Arc::default();
                let mut niveau = equipe.faire(0, vec![Travail::Marche(Vec::new())], &vus);
                for rang in 1..5 {
                    let retenus = retenir(niveau, 3).0;
                    niveau = equipe.faire(rang, retenus.into_iter().map(Travail::Lancers).collect(), &vus);
                    for debut in &niveau {
                        let annonce = (debut.faits, debut.pa, debut.offres.to_vec());
                        assert_eq!(rejouer(&mut r, debut), annonce, "{classe}");
                        assert_eq!(debut.promesse, debut.total + encore(debut.pa, &debut.offres), "{classe}");
                    }
                }
            });
        });
    }

    /// Qui porte garde les offres d'avant : le même état, atteint avec d'autres offres,
    /// reste un autre début. Sans rien porter, c'est le même.
    #[test]
    fn un_porteur_se_distingue_par_ses_offres() {
        let d = lue(&demande(12, &[], &["karcham", "paume_explosive"], (0, 0), &[(1, 0)]));
        let table = Table::dresser(&d.requete).unwrap();
        let places = Places::default();
        let mut r = Recherche::nouvelle(table.ouvrir().unwrap().0, &places, &d);
        let vu = || Vu { faits: Damage::ZERO, rang: (0, 0, 0), dernier: None };
        let (_, avant) = r.debut(vu(), None, &Vus::default()).unwrap();
        let sans_offre = Debut { offres: avant.offres.iter().map(|_| (Damage::ZERO, 0, 0)).collect(), ..avant.clone() };
        for porte in [false, true] {
            r.partie.reprendre(&avant.pause);
            if porte {
                r.partie.lancer("Karcham", Case::new(1, 0)).unwrap();
            }
            let ici = r.partie.pause();
            let vus = Vus::default();
            assert!(r.debut(vu(), Some(&avant), &vus).is_some());
            r.partie.reprendre(&ici);
            assert_eq!(r.debut(vu(), Some(&sans_offre), &vus).is_some(), porte);
        }
    }

    /// À dégâts égaux, un début qui a coûté moins de PA, ou moins de pas, vaut mieux.
    #[test]
    fn a_degats_egaux_le_moins_cher_vaut_mieux() {
        let d = lue(&demande(8, &[], &["pression"], (0, 0), &[(1, 0)]));
        let table = Table::dresser(&d.requete).unwrap();
        let places = Places::default();
        let mut r = Recherche::nouvelle(table.ouvrir().unwrap().0, &places, &d);
        let vu = Vu { faits: Damage::ZERO, rang: (0, 0, 0), dernier: None };
        let (_, debut) = r.debut(vu, None, &Vus::default()).unwrap();
        let mut plus_cher = debut.clone();
        plus_cher.pa -= 1;
        let mut plus_loin = debut.clone();
        plus_loin.pause.pas += 1;
        assert!(debut.valeur() > plus_loin.valeur() && plus_loin.valeur() > plus_cher.valeur());
    }

    /// Les PA qui restent se partagent au mieux entre les sorts, chacun dans sa limite.
    #[test]
    fn une_promesse_tient_dans_les_pa_et_les_limites() {
        let [dix, neuf] = [10, 9].map(Damage::from_int);
        assert_eq!(encore(6, &[(dix, 2, 2)]), Damage::from_int(20));
        assert_eq!(encore(5, &[(dix, 1, 3), (neuf, 2, 2)]), Damage::from_int(19));
        assert_eq!(encore(1, &[(dix, 1, 3), (neuf, 2, 2)]), Damage::ZERO);
    }

    /// Une offre vaut ce que le sort inflige au mieux en un lancer, avec ses poussées, les
    /// états qui lui répondent et les frappes qu'il fait partir. Ce que les pièges partis
    /// ajoutent s'offre à part.
    #[test]
    fn une_offre_vaut_le_meilleur_lancer() {
        let offertes = |r: &mut Recherche| {
            let ici = r.place();
            let offres = r.offres(&ici, None);
            let retour = r.partie.pause();
            let mut mieux = vec![Damage::ZERO; r.fiches.len()];
            let mut avec_pieges = Damage::ZERO;
            for (sort, case) in r.possibles() {
                let jete = r.partie.jete(&r.partie.combat.sorts()[sort]);
                let touches = r.visable(sort, case, jete).touches;
                r.partie.reprendre(&retour);
                let (_, fait) = r.partie.lancer(&r.fiches[sort].nom, case).unwrap();
                let mut siens = fait.coups.iter().filter(|c| c.origine == Origine::Lancer);
                assert!(siens.all(|c| touches & 1 << c.ennemi != 0), "{} en {case:?}", r.fiches[sort].nom);
                mieux[sort] = mieux[sort].max(r.somme(&fait.coups[..fait.du_sort]));
                avec_pieges = avec_pieges.max(r.somme(&fait.coups[fait.du_sort..]));
                r.partie.reprendre(&retour);
            }
            for ((offre, mieux), f) in offres.iter().zip(&mieux).zip(&r.fiches) {
                assert_eq!(offre.0, *mieux, "{}", f.nom);
            }
            let en_plus = offres[r.fiches.len()..].iter().map(|o| o.0).max().unwrap_or_default();
            assert!(en_plus >= avec_pieges, "{en_plus:?} et {avec_pieges:?}");
        };
        par_classe(24, 24, |classe, deck| {
            au_hasard(&demande(classe, &[], deck, (6, 0), &[(7, 0), (4, 1), (5, 2)]), 6, offertes);
        });
        // Un même sort, deux voisins, et devant chacun un autre piège.
        let deck = ["piege_fangeux", "piege_sournois", "peur"];
        au_hasard(&demande(4, &[], &deck, (0, 0), &[(1, 0), (0, 1)]), 60, offertes);
        // Le Pendule, qui part au deuxième tour, prend ceux que le lanceur trouve en arrivant.
        let d = lue(&demande(5, &[], &["pendule"], (0, 0), &[(2, 0), (0, 2), (0, 5)]));
        let table = Table::dresser(&d.requete).unwrap();
        let mut partie = table.ouvrir().unwrap().0;
        partie.finir().unwrap();
        offertes(&mut Recherche::nouvelle(partie, &Places::default(), &d));
    }

    /// Ce que trouve la recherche ne dépend pas du nombre de fils.
    #[test]
    fn autant_de_fils_qu_on_veut() {
        par_classe(8, 100, |classe, deck| {
            let d = lue(&demande(classe, &[], deck, (0, 0), &[(4, -1), (3, 3), (-3, 2), (6, 1)]));
            let avec = |fils| suite(&d, &[4], Duration::ZERO, fils).unwrap();
            assert_eq!(avec(1), avec(4), "{classe}");
        });
    }

    /// Une suite part de ce que les gestes ont laissé.
    #[test]
    fn une_suite_reprend_ou_les_gestes_s_arretent() {
        let mut d = demande(8, &[], &["pression", "conquete"], (0, 0), &[(1, 0)]);
        let entiere = suite_de(&d, 100);
        let gestes = entiere["gestes"].as_array().unwrap().clone();
        assert!(gestes.len() > 1, "{gestes:?}");
        d["gestes"] = json!(gestes[..1]);
        let reste = suite_de(&d, 100);
        assert_eq!(reste["gestes"], json!(gestes[1..]));
        assert_eq!((&reste["pa"], &reste["pm"]), (&entiere["pa"], &entiere["pm"]));
        assert!(pareils(total(&reste) + gestes[0]["degats"].as_f64().unwrap(), total(&entiere)));
        // Tout est joué : plus rien ne vaut la peine, avant le tour suivant.
        d["gestes"] = json!(gestes);
        let finie = suite_de(&d, 100);
        assert_eq!((&finie["gestes"], total(&finie)), (&json!([]), 0.0));
        d["gestes"].as_array_mut().unwrap().push(fin());
        assert!(total(&suite_de(&d, 100)) > 0.0);
        // Un geste refusé n'a pas de suite.
        d["gestes"] = json!([{ "geste": "marcher", "case": [1, 0] }]);
        assert!(suite_json(&lue(&d)).unwrap_err().contains("hors_de_marche"));
    }

    /// À dégâts égaux, ni lancer ni pas de trop.
    #[test]
    fn rien_de_trop() {
        let s = suite_de(&demande(8, &[], &["pression", "vertu"], (0, 0), &[(1, 0)]), 100);
        let gestes = s["gestes"].as_array().unwrap();
        assert!(!gestes.is_empty() && gestes.iter().all(|g| g["sort"] == "pression"), "{gestes:?}");
        let hors_de_portee = demande(8, &[], &["pression"], (-7, -7), &[(7, 7)]);
        assert_eq!(suite_de(&hors_de_portee, 100)["gestes"], json!([]));
    }

    /// Une passe suit s'il en reste le temps et si la précédente y a gagné, et le meilleur
    /// de toutes reste.
    #[test]
    fn les_passes_se_suivent_tant_qu_on_y_gagne() {
        let regles = crate::solve::load_ruleset(16).unwrap();
        let deck: Vec<&str> = regles.spells.iter().map(|s| s.id.as_str()).take(12).collect();
        let d = lue(&demande(16, &[], &deck, (0, 0), &[(4, -1), (3, 3)]));
        let avec = |largeurs: &[usize], patience| suite(&d, largeurs, Duration::from_secs(patience), 1).unwrap();
        let (etroite, large) = (avec(&[1], 0), avec(&[16], 0));
        assert!(total(&etroite) < total(&large));
        assert_eq!(avec(&[1, 16], 0), etroite);
        assert_eq!(avec(&[1, 16], 600), large);
        assert_eq!(avec(&[16, 1], 600), large);
        assert_eq!(avec(&[1, 1, 16], 600), etroite);
    }

    fn permis(partie: &Partie, def: &SpellDef, case: Case) -> bool {
        partie.facons(&def.id, case).iter().any(|f| f.name.fr == def.name.fr)
            && partie.refus(def, case, &partie.corps()).is_none()
    }

    /// Ce qu'un sort fait sur une case, l'une des cases essayées le fait aussi : les coups,
    /// ceux qui tombent d'ici au tour suivant, les places des autres, les réglages, et qui se
    /// tient dans chaque glyphe.
    #[test]
    fn les_lancers_essayes_valent_tous_les_autres() {
        let essai = |classe: u32, deck: &[&str], ennemis: &[(i16, i16)], tours: usize| {
            let d = demande(classe, &[], deck, (0, 0), ennemis);
            let regles = crate::solve::load_ruleset(classe).unwrap();
            let etiquetes: Vec<&SpellDef> =
                regles.spells.iter().filter(|s| deck.contains(&s.id.as_str()) && !s.tags.is_empty()).collect();
            let repond = |w: &StateEffect| {
                matches!(&w.trigger, StateTrigger::SpellTagged { tag, .. } if etiquetes.iter().any(|s| s.tags.contains(tag)))
            };
            let glyphe = |id: &&str| {
                regles.resource(id).is_some_and(|r| r.au_sol.is_some() && r.while_present.iter().any(repond))
            };
            let pose = |s: &&SpellDef| s.effects.iter().flat_map(Effect::resources).any(|id| glyphe(&id));
            let declenchables: Vec<String> = regles.spells.iter().filter(pose).map(|s| s.id.clone()).collect();
            au_hasard(&d, tours, |r| {
                let retour = r.partie.pause();
                let essayes = r.possibles();
                for &(i, c) in &essayes {
                    let def = &r.partie.combat.sorts()[i];
                    assert!(permis(&r.partie, def, c), "{classe}, {} en {c:?}", def.name.fr);
                }
                let effet = |r: &mut Recherche, i: usize, case: Option<Case>| {
                    let fait = case.map(|c| r.partie.lancer(&r.fiches[i].nom, c).unwrap().1);
                    let par_ennemi = |faits: &[&Fait]| {
                        let mut coups = [Damage::ZERO; 3];
                        faits.iter().flat_map(|f| &f.coups).for_each(|c| coups[c.ennemi] += c.degats);
                        coups
                    };
                    let coups = par_ennemi(&fait.iter().collect::<Vec<_>>());
                    // L'arrivée de celui qui va où l'on vise se choisit.
                    r.partie.scene.pieges_mut().retain(|p| retour.scene.pieges().contains(p));
                    let porte = retour.scene.porte().filter(|_| r.fiches[i].pose).map(Qui::Ennemi);
                    if let Some(qui) = porte.or(r.fiches[i].emmene.then_some(Qui::Lanceur)) {
                        r.partie.scene.placer(qui, Case::new(0, 0));
                        r.partie.suivre_la_scene();
                    }
                    let ici = r.place();
                    let nue = ici.nue.as_ref().map_or(ici.cle, |n| n.cle);
                    let (corps, lanceur) = (r.partie.corps(), r.partie.scene.lanceur());
                    let dedans = |g: Reste| {
                        // Sa place n'y compte pour le lanceur que si un sort le déclenche de là.
                        let places = corps.iter().chain(Some(&lanceur).filter(|_| declenchables.contains(&g.source)));
                        (g.source, places.map(|c| g.zone.contains(c)).collect::<Vec<_>>())
                    };
                    let au_sol = r.partie.combat.restes().into_iter().map(dedans);
                    let au_sol: Vec<_> = au_sol.filter(|(_, dedans)| dedans[..corps.len()].contains(&true)).collect();
                    let dons: Vec<usize> = r.partie.combat.dons_des_glyphes().collect();
                    let reste = empreinte(&(nue, r.partie.scene.pieges(), au_sol, dons, &r.partie.effets));
                    let (fin, ouverture) = r.partie.finir().unwrap();
                    r.partie.reprendre(&retour);
                    (i, coups, par_ennemi(&[&fin, &ouverture]), reste)
                };
                let faits: HashSet<_> = essayes.iter().map(|&(i, c)| effet(r, i, Some(c))).collect();
                // Un piège ne s'essaie que là où il peut servir : voir `poses`.
                for i in 0..r.fiches.len() {
                    if r.fiches[i].piege.is_some() {
                        continue;
                    }
                    let def = r.partie.combat.sorts()[i].clone();
                    let rien = effet(r, i, None);
                    // Sans effet là, il suffit de l'avoir lancé quelque part s'il en a un
                    // dans le vide.
                    let ailleurs = !r.fiches[i].sert_a_vide || essayes.iter().any(|e| e.0 == i);
                    let permises: Vec<Case> = r.sol.iter().copied().filter(|&c| permis(&r.partie, &def, c)).collect();
                    for case in permises {
                        let fait = effet(r, i, Some(case));
                        let connu = faits.contains(&fait) || (fait == rien && ailleurs);
                        assert!(connu, "{classe}, {} en {case:?}", def.name.fr);
                    }
                }
            });
        };
        essai(11, &ENTRAVES, &[(1, 0), (4, 1), (2, 3)], 20);
        par_classe(24, 24, |classe, deck| {
            essai(classe, deck, &[(1, 0), (4, 1), (2, 3)], 4);
            essai(classe, deck, &[(1, 0), (-6, 7), (7, -7)], 3);
        });
    }

    /// Aucune zone d'un sort ne couvre une case plus loin que son étendue.
    #[test]
    fn une_zone_ne_depasse_pas_son_etendue() {
        let mut zones: Vec<AreaDef> = Vec::new();
        for (classe, _, _) in crate::solve::CLASSES {
            for s in crate::solve::load_ruleset(*classe).unwrap().spells.iter().flat_map(SpellDef::alternatives) {
                let etapes = a_plat(&s.moves).into_iter().filter_map(|e| e.zone);
                zones.extend(s.lines.iter().filter_map(|l| l.area).chain(etapes));
            }
        }
        // La ligne qui part du lanceur est aussi longue que le tir, quelle que soit sa taille.
        let sans_taille2 = |z: &AreaDef| AreaDef { size2: 0, ..*z };
        zones.extend(zones.iter().filter(|z| z.shape == 'l').map(sans_taille2).collect::<Vec<_>>());
        let cle = |z: &AreaDef| (z.shape, z.size, z.size2);
        zones.sort_by_key(cle);
        zones.dedup_by_key(|z| cle(z));
        let autour = |r: i16| (-r..=r).flat_map(move |x| (-r..=r).map(move |y| Case::new(x, y)));
        for z in &zones {
            let (taille, taille2) = (u16::from(z.size.unwrap_or(0)), u16::from(z.size2));
            for visee in autour(3) {
                let Ok(posee) = ZonePosee::poser(z.shape, taille, taille2, Case::new(0, 0), visee) else { continue };
                for c in autour(12).filter(|c| posee.couvre(*c)) {
                    let loin = (c.x - visee.x).abs().max((c.y - visee.y).abs());
                    assert!(loin <= etendue(Some(z)), "{:?} vers {visee:?} : {c:?}", cle(z));
                }
            }
        }
        assert!(zones.len() > 40, "{}", zones.len());
    }

    /// Une ligne qui atteint quelqu'un où qu'il soit s'essaie sur toutes les cases.
    #[test]
    fn ce_qui_atteint_partout_s_essaie_partout() {
        let regles = crate::solve::load_ruleset(8).unwrap();
        let sort = regles.spells.iter().find(|s| s.id == "pression").unwrap();
        let rayon = |change: fn(&mut SpellDef)| {
            let mut s = sort.clone();
            change(&mut s);
            fiche(&s, &[], &regles, &[], false).rayon
        };
        assert_eq!(rayon(|_| ()), 0);
        let partout: [fn(&mut SpellDef); 5] = [
            |s| s.lines[0].autour = Some(dofus_ruleset::Autour::Arrivee),
            |s| s.lines[0].every_target = true,
            |s| s.lines[0].in_aura = true,
            |s| s.lines[0].repeats_per = vec!["feu".into()],
            |s| s.lines[0].invocation = Some(1),
        ];
        assert!(partout.into_iter().all(|change| rayon(change) == i16::MAX));
        // Un rebond, et le sous-sort parti de ceux qu'une zone atteint.
        assert_eq!(rayon(|s| s.lines[0].rebound_within = Some(2)), 2);
        let dans_un_sous_sort = |s: &mut SpellDef| {
            let au_contact = poussee_au_contact(1);
            let kind = MoveKind::Cast { at: CastAt::Target, moves: vec![au_contact.clone()] };
            s.moves = vec![MoveDef { kind, ..au_contact }];
        };
        assert_eq!(rayon(dans_un_sous_sort), 2);
    }

    /// Le mieux que donnent tous les lancers permis, sur toutes les cases, et toutes les
    /// marches d'avant chacun, celles qu'un piège a coupées comprises.
    fn exhaustif(demande: &Value) -> f64 {
        let d = lue(demande);
        let table = Table::dresser(&d.requete).unwrap();
        let (mut p, _) = table.ouvrir().unwrap();
        for g in &d.gestes {
            p.jouer(g).unwrap();
        }
        p.combat.sans_fourchettes();
        let mut reste = vec![(p.pause(), Damage::ZERO, !d.sur_place)];
        let somme = |coups: &[Coup]| -> Damage {
            coups.iter().filter(|c| d.ennemi.is_none_or(|e| e == c.ennemi)).map(|c| c.degats).sum()
        };
        let tombe = |p: &mut Partie| {
            let (fin, ouverture) = p.finir().unwrap();
            somme(&fin.coups) + somme(&ouverture.coups)
        };
        let rien = tombe(&mut p);
        let sorts = p.combat.sorts().to_vec();
        let mut vus: HashMap<(u64, bool), Damage> = HashMap::new();
        let mut mieux = rien;
        while let Some((pause, faits, marche)) = reste.pop() {
            p.reprendre(&pause);
            let mut voir = |p: &Partie, faits: Damage, marche: bool| {
                // Sans piège, deux marches de suite n'en valent qu'une.
                let cle = (p.empreinte(), marche && !p.pieges.is_empty());
                if vus.get(&cle).is_none_or(|&v| v < faits) {
                    vus.insert(cle, faits);
                    reste.push((p.pause(), faits, marche));
                }
            };
            for chemin in p.marche().into_values().filter(|_| marche) {
                p.reprendre(&pause);
                let fait = p.marcher(&chemin).unwrap();
                voir(&p, faits + somme(&fait.coups), !fait.pieges.is_empty());
            }
            for (def, case) in sorts.iter().flat_map(|s| table.plateau.sol().into_iter().map(move |c| (s, c))) {
                p.reprendre(&pause);
                if permis(&p, def, case) {
                    let (_, fait) = p.lancer(&def.name.fr, case).unwrap();
                    voir(&p, faits + somme(&fait.coups), !d.sur_place);
                }
            }
            p.reprendre(&pause);
            mieux = mieux.max(faits + tombe(&mut p));
        }
        mieux.as_f64() - rien.as_f64()
    }

    fn total(suite: &Value) -> f64 {
        suite["degats"].as_f64().unwrap() + suite["ensuite"].as_f64().unwrap()
    }

    fn au_mieux(demande: &Value) -> f64 {
        let (s, mieux) = (suite_de(demande, 100_000), exhaustif(demande));
        let deck = &demande["requete"]["deck"];
        let faits = demande["gestes"].as_array().into_iter().chain(s["gestes"].as_array());
        sans_refus(demande.clone(), &faits.flatten().cloned().collect::<Vec<_>>());
        assert!(pareils(total(&s), mieux), "{deck} : {} pour {mieux}\n{}", total(&s), s["gestes"]);
        mieux
    }

    /// Un piège a trop de cases où se poser pour les essayer toutes sur un grand damier.
    fn sans_piege(classe: u32, deck: &[&str]) -> bool {
        let regles = crate::solve::load_ruleset(classe).unwrap();
        let sorts = regles.spells.iter().filter(|s| deck.contains(&s.id.as_str()));
        sorts.flat_map(|s| toutes_les_etapes(&s.moves)).all(|e| !matches!(e.kind, MoveKind::Trap { .. }))
    }

    /// Sur une petite barre, la suite vaut le mieux de tout ce qui peut se jouer.
    #[test]
    fn une_petite_barre_se_joue_au_mieux() {
        par_classe(2, 8, |classe, deck| {
            if !sans_piege(classe, deck) {
                return;
            }
            let mut d = demande(classe, &[], deck, (0, 0), &[(2, 0), (3, 1)]);
            d["sur_place"] = json!(true);
            au_mieux(&d);
        });
    }

    /// Un sort dont l'effet attend un coup passe devant ce coup.
    #[test]
    fn ce_qui_attend_un_coup_se_joue_au_mieux() {
        for (classe, deck, ennemis) in [
            (9, ["tir_percant", "fleche_du_jugement"].as_slice(), [(4, 0), (5, 2)]),
            (18, &["aboiement", "arcanin", "carcasse"], [(1, 0), (6, 6)]),
            (17, &["sublimation", "onde_sismique"], [(2, 0), (6, 6)]),
        ] {
            let mut d = demande(classe, &[], deck, (0, 0), &ennemis);
            d["sur_place"] = json!(true);
            au_mieux(&d);
            let suite = suite_de(&d, 100_000);
            let lances: Vec<&str> = suite["gestes"].as_array().unwrap().iter().filter_map(|g| g["sort"].as_str()).collect();
            let rang = |sort| lances.iter().position(|l| *l == sort);
            assert!(rang(deck[0]) < rang(deck[deck.len() - 1]) && rang(deck[0]).is_some(), "{lances:?}");
        }
    }

    /// L'état d'un ennemi se change entre deux coups du même élément, pour les combiner.
    #[test]
    fn un_etat_change_entre_deux_coups_se_joue_au_mieux() {
        for sort in ["cycle_elementaire", "courant_quadramental", "supernova"] {
            let mut d = demande(17, &[], &[sort, "onde_sismique"], (0, 0), &[(2, 0), (6, 6)]);
            d["sur_place"] = json!(true);
            au_mieux(&d);
            let suite = suite_de(&d, 100_000);
            let lances: Vec<&str> = suite["gestes"].as_array().unwrap().iter().filter_map(|g| g["sort"].as_str()).collect();
            assert!(lances.contains(&sort), "{lances:?}");
        }
    }

    /// Une marche se choisit parmi toutes, avec l'ennemi qu'on demande.
    #[test]
    fn une_marche_se_choisit_au_mieux() {
        par_classe(1, 7, |classe, deck| {
            if !sans_piege(classe, deck) {
                return;
            }
            let mut d = demande(classe, &[], deck, (0, 0), &[(4, 0), (5, 2)]);
            d["requete"]["ajout"] = Value::Null;
            d["ennemi"] = if deck[0].len() % 2 == 0 { json!(1) } else { Value::Null };
            au_mieux(&d);
        });
    }

    /// Les barres dont le mieux passe par une case où rien ne tombe encore.
    #[test]
    fn les_cases_sans_coup_se_choisissent_bien() {
        let loin = [(3, 0), (6, 3)];
        let contact = [(1, 0), (2, 2)];
        let file = [(2, 0), (3, 0), (4, 0)];
        // Sur place, avec 12 PA.
        for (classe, deck, lanceur, ennemis) in [
            (3, &["clef_du_tresor", "remblai"][..], (-3, -2), &loin[..]),
            (2, &["serres_du_vautour"], (-3, -2), &loin),
            (6, &["bond_du_felin", "jass"], (0, 0), &file),
            (21, &["pyrolyse", "discorde"], (0, 0), &file),
            (12, &["paume_explosive", "karcham"], (0, 0), &contact),
            (12, &["propulsion", "karcham"], (0, 0), &contact),
            (4, &["arnaque", "peur"], (0, 0), &contact),
        ] {
            let mut d = demande(classe, &[], deck, lanceur, ennemis);
            d["sur_place"] = json!(true);
            au_mieux(&d);
        }
        // En marchant, avec 7 PA.
        for (classe, deck, lanceur, ennemis) in [
            (8, &["agitation", "ferveur"][..], (-3, -2), &loin[..]),
            (2, &["tourbillon", "martinet"], (-3, -2), &[(5, 2), (6, 3)]),
            (4, &["fourberie", "perquisition"], (0, 0), &file),
            (20, &["octave", "pluie_d_airain"], (0, 0), &file),
        ] {
            let mut d = demande(classe, &[], deck, lanceur, ennemis);
            d["requete"]["ajout"] = Value::Null;
            au_mieux(&d);
        }
    }

    /// Où poser un piège, et par où le faire partir : un sort, une marche, un autre piège, et
    /// ceux qui sont déjà au sol. On ne marche que sur le petit damier.
    #[test]
    fn les_pieges_se_posent_au_mieux() {
        let contact = [(1, 0), (2, 1)];
        let file = [(2, 0), (3, 1)];
        let epars = [(2, -1), (-1, 3), (3, 3)];
        let essai = |classe: u32, deck: &[&str], ennemis: &[(i16, i16)], poses: &[Value], damier: u8| {
            let mut d = demande(classe, &[], deck, (0, 0), ennemis);
            d["requete"]["ajout"] = Value::Null;
            d["requete"]["placement"]["damier"] = json!(damier);
            d["gestes"] = json!([poses, &[fin()][..]].concat());
            d["sur_place"] = json!(damier > 7);
            assert!(au_mieux(&d) > 0.0, "{deck:?} n'inflige rien");
        };
        let lancer = |sort: &str, x: i16, y: i16| json!({ "geste": "lancer", "sort": sort, "case": [x, y] });
        std::thread::scope(|s| {
            // Deux poussées qui se répondent, un voisin qui compte, un piège qui attire.
            s.spawn(|| essai(4, &["piege_de_derive", "guet_apens"], &file, &[], 9));
            s.spawn(|| essai(4, &["piege_de_derive", "guet_apens"], &epars, &[], 9));
            s.spawn(|| essai(4, &["piege_funeste", "peur"], &contact, &[], 9));
            s.spawn(|| essai(9, &["vendetta", "fleche_de_recul"], &file, &[], 9));
            // Une marche qui en fait partir un, puis un second par ce qu'il déplace.
            s.spawn(|| essai(4, &["piege_scelerat"], &epars, &[], 7));
            s.spawn(|| essai(4, &["calamite"], &contact, &[], 7));
            // Des pièges posés au tour d'avant.
            let au_sol = [lancer("piege_repulsif", 4, 0), lancer("piege_repulsif", 1, 2)];
            s.spawn(move || essai(4, &["peur", "piege_repulsif"], &contact, &au_sol, 9));
        });
    }

    /// Un sort qui ne frappe pas se vise là où il fait partir le meilleur des pièges au sol.
    #[test]
    fn un_piege_au_sol_se_declenche() {
        let mut d = demande(4, &[], &["piege_fangeux", "piege_sournois", "peur"], (0, 0), &[(1, 0), (0, 1)]);
        d["requete"]["ajout"] = Value::Null;
        d["sur_place"] = json!(true);
        // Des 7 PA, il n'en reste que pour une Peur, vers l'un ou vers l'autre.
        let pose = |sort: &str, x: i16, y: i16| json!({ "geste": "lancer", "sort": sort, "case": [x, y] });
        d["gestes"] = json!([pose("piege_fangeux", 3, 0), pose("piege_sournois", 0, 3)]);
        assert!(au_mieux(&d) > 0.0);
    }

    /// Un glyphe se pose, se déclenche ou se traverse au mieux, et ce qu'un sort sans ligne
    /// pose en zone aussi. On ne marche que sur le petit damier.
    #[test]
    fn les_glyphes_se_jouent_au_mieux() {
        let contact = [(1, 0), (2, 1)];
        let file = [(2, 0), (3, 1)];
        let lancer = |sort: &str, x: i16, y: i16| json!({ "geste": "lancer", "sort": sort, "case": [x, y] });
        let marcher = |x: i16, y: i16| json!({ "geste": "marcher", "case": [x, y] });
        let essai = |classe: u32, deck: &[&str], ennemis: &[(i16, i16)], poses: &[Value], damier: u8| {
            let mut d = demande(classe, &[], deck, (0, 0), ennemis);
            d["requete"]["ajout"] = Value::Null;
            d["requete"]["placement"]["damier"] = json!(damier);
            d["gestes"] = json!(if poses.is_empty() { vec![fin()] } else { poses.to_vec() });
            d["sur_place"] = json!(damier > 7);
            assert!(au_mieux(&d) > 0.0, "{deck:?} n'inflige rien");
        };
        std::thread::scope(|s| {
            s.spawn(|| essai(1, &["terre_brulee", "transhumance"], &file, &[], 9));
            s.spawn(|| essai(1, &["vigie", "transhumance"], &file, &[], 9));
            s.spawn(|| essai(1, &["paturage", "mise_en_garde"], &contact, &[], 9));
            s.spawn(|| essai(1, &["terre_battue", "mise_en_garde"], &file, &[], 7));
            // Un glyphe posé au tour d'avant, qu'il faut rejoindre.
            let au_sol = [lancer("terre_brulee", 3, 1), fin()];
            s.spawn(move || essai(1, &["terre_brulee", "mise_en_garde"], &file, &au_sol, 7));
            // Deux glyphes sans case commune, et plus un pas à faire : le premier frappe moins
            // fort.
            let pas = [marcher(1, 1), marcher(1, 0)];
            let au_sol = [&[lancer("vallee", 0, 0), fin(), lancer("terre_brulee", 5, 0)][..], &pas].concat();
            s.spawn(move || essai(1, &["vallee", "terre_brulee", "transhumance"], &[(3, 0)], &au_sol, 11));
            s.spawn(|| essai(10, &["miasmes"], &contact, &[], 7));
            s.spawn(|| essai(8, &["bond", "pression"], &file, &[], 7));
        });
    }

    /// Une bombe se colle à quelqu'un : à une case de trop, elle ne sert à rien.
    #[test]
    fn une_bombe_ne_se_colle_pas_a_une_case_vide() {
        let mieux = |x: i16| {
            let mut d = demande(13, &[], &["bombe_collante", "detonateur"], (0, 0), &[(x, 0)]);
            d["sur_place"] = json!(true);
            au_mieux(&d)
        };
        assert!(mieux(6) > 0.0);
        assert_eq!(mieux(7), 0.0);
    }

    /// Un piège qui reste au sol ne vaut rien, et celui qui ne blesse personne ne se pose pas.
    #[test]
    fn un_piege_sans_suite_ne_se_pose_pas() {
        for deck in [&["piege_mortel"][..], &["piege_d_immobilisation", "peur"]] {
            let mut d = demande(4, &[], deck, (0, 0), &[(1, 0), (4, 4)]);
            d["sur_place"] = json!(true);
            let s = suite_de(&d, 100);
            let poses = s["gestes"].as_array().unwrap().iter().filter(|g| g["sort"] == deck[0]);
            assert_eq!(poses.count(), 0, "{s}");
        }
    }

    /// Ce qui suit les pas du lanceur, et ce que les objets portés font à ce qui est au
    /// contact.
    #[test]
    fn les_pas_et_les_objets_comptent() {
        for (classe, objets, deck) in [
            (8, &[][..], &["zenith"][..]),
            (3, &[], &["tourbiere"]),
            (9, &[MENALT], &["fleche_de_recul"]),
            (8, &[SYLVESTRE], &["pression"]),
            (8, &[BOTTES], &["bond", "pression"]),
            (8, &[CROCOBUR], &["bond"]),
        ] {
            let mut d = demande(classe, objets, deck, (0, 0), &[(3, 1), (4, 1), (0, 4)]);
            d["requete"]["ajout"] = Value::Null;
            au_mieux(&d);
        }
        // Où poser l'ennemi porté pour que l'objet le frappe encore, sans marcher.
        for deck in [["paume_explosive", "karcham"], ["souffle_alcoolise", "chamrak"]] {
            let mut d = demande(12, &[CROCOBUR], &deck, (0, 0), &[(1, 0), (2, 2)]);
            d["sur_place"] = json!(true);
            au_mieux(&d);
        }
        // Un ennemi, puis venir frapper plus fort l'autre : au contact, ou dans l'aura.
        let mut au_contact = demande(9, &[], &["fleche_boomerang"], (0, 0), &[(0, -1), (0, 4)]);
        au_contact["requete"]["ajout"] = json!({ "stat": "melee", "montant": 50 });
        let mut dans_l_aura = demande(21, &[], &["zephyr"], (0, 0), &[(0, -2), (0, 5)]);
        dans_l_aura["requete"]["lignee"] = json!(11);
        for d in [au_contact, dans_l_aura] {
            au_mieux(&d);
            let s = suite_de(&d, 100);
            let marche = s["gestes"].as_array().unwrap().iter().position(|g| g["geste"] == "marcher");
            assert!(marche.is_some_and(|k| k > 0), "{}", s["gestes"]);
        }
        // Tirer de loin, puis venir au contact.
        for objet in [BOTTES, CROCOBUR] {
            let d = demande(9, &[objet], &["fleche_punitive"], (0, 0), &[(4, 0), (5, 0)]);
            au_mieux(&d);
            assert_eq!(suite_de(&d, 100)["gestes"].as_array().unwrap().last().unwrap()["geste"], "marcher");
        }
    }
}
