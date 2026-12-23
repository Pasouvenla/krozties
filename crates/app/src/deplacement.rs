//! Ce qu'un lancer fait des places : qui bouge, par où, et ce qu'il percute.
//!
//! Un sort choisit les cibles de toutes ses étapes sur les places du moment du
//! lancer, puis les applique une par une, dans l'ordre. Un sous-sort choisit les
//! siennes quand il part.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use dofus_engine::{Case, StateHash};
use dofus_grid::deplacement::{direction, file, trajet, Arret, Pas};
use dofus_grid::tir::{tir, Contraintes, ZonePosee};
use dofus_ruleset::{AdjustDef, AreaDef, CastAt, MaskDef, MoveDef, MoveKind};

use crate::cartes::Plateau;

/// Une pièce du plateau.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Qui {
    Lanceur,
    Ennemi(usize),
}

/// Où se tient une pièce, où elle était avant son dernier déplacement, et où elle a
/// commencé le tour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Piece {
    ici: Case,
    avant: Case,
    debut: Case,
}

impl Piece {
    fn posee(ici: Case) -> Piece {
        Piece { ici, avant: ici, debut: ici }
    }

    fn aller(&mut self, vers: Case) {
        self.avant = self.ici;
        self.ici = vers;
    }
}

/// Les pièces d'un combat, et les états que leurs déplacements se passent.
#[derive(Clone, Debug)]
pub struct Scene {
    lanceur: Piece,
    /// `None` : un ennemi retiré.
    ennemis: Vec<Option<Piece>>,
    /// L'ennemi que porte le lanceur : il partage sa case.
    porte: Option<usize>,
    /// Les tours qui restent à chaque état, sans fin sous zéro.
    etats: HashMap<(Qui, u32), i32, StateHash>,
}

impl Hash for Scene {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let mut etats: Vec<_> = self.etats.iter().collect();
        etats.sort_unstable();
        (self.lanceur, &self.ennemis, self.porte, etats).hash(h);
    }
}

/// Ce que les déplacements lisent hors des places.
pub struct Contexte<'a> {
    pub plateau: &'a Plateau,
    /// Un état du jeu qu'un compteur des règles suit : le porte-t-on ? `None` sinon.
    pub etat: &'a dyn Fn(Qui, u32) -> Option<bool>,
    /// L'aura du lanceur, son centre et son rayon.
    pub aura: Option<(Case, u8)>,
}

/// Le compteur du jeu qui porte la taille de la Bellaura.
const TAILLE_DE_L_AURA: u32 = 33276;

/// L'état de qui porte quelqu'un.
pub(crate) const PORTEUR: u32 = 3;

/// Enraciné : ni poussée ni attirance, ni échange de places.
const ENRACINE: u32 = 6;

/// Pesanteur : ni échange de places, ni retour en arrière.
const PESANTEUR: u32 = 7;

/// Indéplaçable : rien ne le déplace ni ne le porte, pas même une téléportation.
const INDEPLACABLE: u32 = 97;

/// Inébranlable : ni poussée ni attirance.
const INEBRANLABLE: u32 = 157;

/// Vrai pour un état qui retient celui qui le porte.
pub(crate) fn entrave(etat: u32) -> bool {
    [ENRACINE, PESANTEUR, INDEPLACABLE, INEBRANLABLE].contains(&etat)
}

impl Contexte<'_> {
    fn dans_l_aura(&self, case: Case) -> bool {
        self.aura.is_some_and(|(centre, rayon)| centre.distance(case) <= u16::from(rayon))
    }

    fn compteur(&self, nom: u32) -> u8 {
        match self.aura {
            Some((_, rayon)) if nom == TAILLE_DE_L_AURA => rayon,
            _ => 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deplacement {
    pub qui: Qui,
    pub de: Case,
    /// Les cases parcourues, l'arrivée en dernier ; l'arrivée seule pour un saut.
    pub cases: Vec<Case>,
    pub saut: bool,
}

/// Une poussée qu'un obstacle arrête : les cases qu'il retire, et la file percutée,
/// vide contre le décor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Butee {
    pub qui: Qui,
    pub cases: i32,
    pub file: Vec<Qui>,
}

impl Butee {
    /// Les ennemis qu'elle blesse, et leur rang : zéro pour la pièce poussée.
    pub fn blesses(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        std::iter::once(self.qui).chain(self.file.iter().copied()).zip(0u8..).filter_map(|(q, rang)| match q {
            Qui::Ennemi(e) => Some((e, rang)),
            Qui::Lanceur => None,
        })
    }
}

/// Ce qu'un lancer change aux PM, à la Portée ou à la visée du lanceur.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Reglage {
    Pose(AdjustDef),
    /// Retire tout ce que ce sort a posé.
    Retire(u32),
}

/// Ce qu'un lancer a fait des places, dans l'ordre.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Suites {
    pub deplacements: Vec<Deplacement>,
    pub butees: Vec<Butee>,
    pub reglages: Vec<Reglage>,
    /// Une étape tirée au sort, que rien n'a jouée.
    pub au_hasard: bool,
}

/// Un lancer en cours.
struct Lancer<'a> {
    ctx: &'a Contexte<'a>,
    suites: Suites,
    /// Ceux qui viennent d'échanger leurs places.
    echanges: Vec<Qui>,
    /// Les états que ce lancer vient de poser ou de retirer : ses sous-sorts les lisent.
    etats: HashMap<(Qui, u32), bool, StateHash>,
}

impl Lancer<'_> {
    fn tient(&self, scene: &Scene, qui: Qui, etat: u32) -> bool {
        self.etats.get(&(qui, etat)).copied().unwrap_or_else(|| scene.tient(qui, etat, self.ctx))
    }
}

impl Scene {
    pub fn nouvelle(lanceur: Case, ennemis: &[Case]) -> Scene {
        Scene {
            lanceur: Piece::posee(lanceur),
            ennemis: ennemis.iter().map(|&c| Some(Piece::posee(c))).collect(),
            porte: None,
            etats: HashMap::default(),
        }
    }

    pub fn lanceur(&self) -> Case {
        self.lanceur.ici
    }

    /// Où se tient l'ennemi, s'il est encore là.
    pub fn ennemi(&self, e: usize) -> Option<Case> {
        self.ennemis.get(e)?.map(|p| p.ici)
    }

    pub fn porte(&self) -> Option<usize> {
        self.porte
    }

    /// Ceux qui occupent une case à eux : ni l'ennemi porté, ni les retirés.
    fn debout(&self) -> impl Iterator<Item = (Qui, Case)> + '_ {
        let ennemis = self.ennemis.iter().enumerate().filter(|&(e, _)| self.porte != Some(e));
        std::iter::once((Qui::Lanceur, self.lanceur.ici))
            .chain(ennemis.filter_map(|(e, p)| p.map(|p| (Qui::Ennemi(e), p.ici))))
    }

    pub fn occupant(&self, case: Case) -> Option<Qui> {
        self.debout().find(|&(_, c)| c == case).map(|(q, _)| q)
    }

    pub fn libre(&self, plateau: &Plateau, case: Case) -> bool {
        plateau.est_sol(case) && self.occupant(case).is_none()
    }

    fn piece(&self, qui: Qui) -> Option<Piece> {
        match qui {
            Qui::Lanceur => Some(self.lanceur),
            Qui::Ennemi(e) => self.ennemis.get(e).copied().flatten(),
        }
    }

    /// Pose une pièce ; le lanceur emmène l'ennemi qu'il porte.
    fn aller(&mut self, qui: Qui, vers: Case) {
        match qui {
            Qui::Lanceur => {
                self.lanceur.aller(vers);
                if let Some(e) = self.porte {
                    self.aller(Qui::Ennemi(e), vers);
                }
            }
            Qui::Ennemi(e) => {
                if let Some(Some(p)) = self.ennemis.get_mut(e) {
                    p.aller(vers);
                }
            }
        }
    }

    /// Fait marcher le lanceur : chaque case compte pour un déplacement.
    pub fn marcher(&mut self, chemin: &[Case]) {
        for &c in chemin {
            self.aller(Qui::Lanceur, c);
        }
    }

    /// Pose une pièce à la main, comme si elle avait toujours été là.
    pub fn placer(&mut self, qui: Qui, case: Case) {
        match qui {
            Qui::Lanceur => {
                self.lanceur = Piece::posee(case);
                if let Some(Some(p)) = self.porte.and_then(|e| self.ennemis.get_mut(e)) {
                    *p = Piece::posee(case);
                }
            }
            Qui::Ennemi(e) => {
                if let Some(p) = self.ennemis.get_mut(e) {
                    *p = Some(Piece::posee(case));
                }
                self.porte = self.porte.filter(|&x| x != e);
            }
        }
    }

    pub fn retirer(&mut self, e: usize) {
        if let Some(p) = self.ennemis.get_mut(e) {
            *p = None;
        }
        self.porte = self.porte.filter(|&x| x != e);
    }

    /// Le tour suivant commence : chacun y prend sa place de départ, et les états
    /// perdent un tour.
    pub fn nouveau_tour(&mut self) {
        for p in std::iter::once(&mut self.lanceur).chain(self.ennemis.iter_mut().flatten()) {
            p.debut = p.ici;
        }
        self.etats.retain(|_, tours| {
            if *tours > 0 {
                *tours -= 1;
            }
            *tours != 0
        });
    }

    /// Joue les étapes d'un sort lancé sur `visee`.
    pub fn jouer(&mut self, etapes: &[MoveDef], visee: Case, ctx: &Contexte) -> Suites {
        let mut lancer = Lancer { ctx, suites: Suites::default(), echanges: Vec::new(), etats: HashMap::default() };
        self.etapes(etapes, visee, &mut lancer);
        self.etats.retain(|_, tours| *tours != 0);
        lancer.suites
    }

    fn etapes(&mut self, etapes: &[MoveDef], visee: Case, l: &mut Lancer) {
        // Un masque qui lit ce que le sort vient d'échanger attend son étape.
        let attend = |e: &MoveDef| e.mask.swapped;
        let choisies: Vec<Vec<Qui>> =
            etapes.iter().map(|e| if attend(e) { Vec::new() } else { self.cibles(e, visee, l) }).collect();
        for (e, choisies) in etapes.iter().zip(choisies) {
            let cibles = if attend(e) { self.cibles(e, visee, l) } else { choisies };
            if cibles.is_empty() {
                continue;
            }
            if e.chance.is_some() {
                l.suites.au_hasard = true;
                continue;
            }
            for qui in cibles {
                self.etape(e, qui, visee, l);
            }
        }
    }

    /// Ceux que l'étape touche, du plus proche de la case visée au plus éloigné, et
    /// dans l'autre sens pour une poussée : le premier poussé libère la place.
    fn cibles(&self, e: &MoveDef, visee: Case, l: &Lancer) -> Vec<Qui> {
        let m = &e.mask;
        if !m.caster_states.iter().all(|&(etat, la)| l.tient(self, Qui::Lanceur, etat) == la)
            || m.counter.is_some_and(|c| !(c.min..=c.max).contains(&l.ctx.compteur(c.counter)))
        {
            return Vec::new();
        }
        let lanceur = self.lanceur.ici;
        let mut pris: Vec<(u16, Qui)> = match e.kind {
            // Ce qui déplace le lanceur lui-même n'attend personne sur la case visée.
            MoveKind::Teleport => vec![(0, Qui::Lanceur)],
            MoveKind::Throw => self.porte.map(|e| (0, Qui::Ennemi(e))).into_iter().collect(),
            MoveKind::PushToImpact => direction(lanceur, visee)
                .and_then(|(dx, dy)| self.occupant(Case::new(lanceur.x + dx, lanceur.y + dy)))
                .map(|q| (0, q))
                .into_iter()
                .collect(),
            _ => self.dans_la_zone(m, e.zone.as_ref(), visee),
        };
        pris.retain(|&(_, q)| self.convient(m, q, l));
        if matches!(e.kind, MoveKind::Push { .. }) {
            pris.sort_by_key(|&(d, q)| (Reverse(d), q));
        } else {
            pris.sort_unstable();
        }
        pris.into_iter().map(|(_, q)| q).collect()
    }

    fn dans_la_zone(&self, m: &MaskDef, zone: Option<&AreaDef>, visee: Case) -> Vec<(u16, Qui)> {
        let mut pris: Vec<(u16, Qui)> = match zone {
            Some(z) => {
                let partout = matches!(z.shape, 'a' | 'A');
                let (taille, taille2) = (u16::from(z.size.unwrap_or(0)), u16::from(z.size2));
                let posee = ZonePosee::poser(z.shape, taille, taille2, self.lanceur.ici, visee).ok();
                let dedans = |c: Case| partout || posee.is_some_and(|p| p.couvre(c));
                self.debout().filter(|&(_, c)| dedans(c)).map(|(q, c)| (visee.distance(c), q)).collect()
            }
            None => self.occupant(visee).map(|q| (0, q)).into_iter().collect(),
        };
        if !m.caster_in_zone {
            pris.retain(|&(_, q)| q != Qui::Lanceur);
        }
        if m.caster && !pris.iter().any(|&(_, q)| q == Qui::Lanceur) {
            pris.push((visee.distance(self.lanceur.ici), Qui::Lanceur));
        }
        if let (true, Some(e)) = (m.carried, self.porte) {
            pris.push((0, Qui::Ennemi(e)));
        }
        pris
    }

    /// Le camp et les états que le masque exige de la cible.
    fn convient(&self, m: &MaskDef, qui: Qui, l: &Lancer) -> bool {
        let camp = match qui {
            Qui::Lanceur => m.caster || m.caster_in_zone,
            Qui::Ennemi(_) => m.enemies,
        };
        let Some(piece) = self.piece(qui) else { return false };
        camp && m.target_states.iter().all(|&(etat, la)| l.tient(self, qui, etat) == la)
            && m.in_aura.is_none_or(|dedans| l.ctx.dans_l_aura(piece.ici) == dedans)
            && m.holds_aura.is_none_or(|la| l.ctx.aura.is_some_and(|(centre, _)| centre == piece.ici) == la)
            && (!m.swapped || l.echanges.contains(&qui))
    }

    /// `qui` porte-t-il cet état ? Les règles le disent quand un compteur le suit,
    /// sinon ce que les étapes ont posé.
    pub(crate) fn tient(&self, qui: Qui, etat: u32, ctx: &Contexte) -> bool {
        if (qui, etat) == (Qui::Lanceur, PORTEUR) {
            return self.porte.is_some();
        }
        (ctx.etat)(qui, etat).unwrap_or_else(|| self.etats.contains_key(&(qui, etat)))
    }

    /// Les entraves de cette pièce, et les tours qui restent à chacune, celui-ci compris.
    pub(crate) fn entraves(&self, qui: Qui) -> Vec<(u32, i32)> {
        let a_elle = self.etats.iter().filter(|&(&(q, etat), _)| q == qui && entrave(etat));
        let mut out: Vec<(u32, i32)> = a_elle.map(|(&(_, etat), &tours)| (etat, tours)).collect();
        out.sort_unstable();
        out
    }

    fn retenu(&self, qui: Qui, par: &[u32], l: &Lancer) -> bool {
        par.iter().any(|&etat| l.tient(self, qui, etat))
    }

    fn etape(&mut self, e: &MoveDef, qui: Qui, visee: Case, l: &mut Lancer) {
        let Some(piece) = self.piece(qui) else { return };
        let (lanceur, ici) = (self.lanceur.ici, piece.ici);
        // Loin de la case visée ; sur elle, loin du lanceur ; et dans le sens du tir
        // quand l'effet le demande.
        let loin = |along: bool| match (along, ici == visee) {
            (true, _) => direction(lanceur, visee),
            (false, true) => direction(lanceur, ici),
            (false, false) => direction(visee, ici),
        };
        let retour = |pas: Option<Pas>| pas.map(|(x, y)| (-x, -y));
        match &e.kind {
            MoveKind::Push { cells, along, hurts } => self.glisser(qui, loin(*along), i32::from(*cells), *hurts, l),
            MoveKind::Pull { cells, along } => {
                self.glisser(qui, retour(loin(*along)), i32::from(*cells), false, l);
            }
            MoveKind::PushToImpact => {
                let distance = (visee.x - ici.x).abs().max((visee.y - ici.y).abs());
                self.glisser(qui, direction(ici, visee), i32::from(distance), false, l);
            }
            MoveKind::CasterBack { cells } => {
                self.glisser(Qui::Lanceur, direction(ici, lanceur), i32::from(*cells), true, l);
            }
            MoveKind::CasterForward { cells } => {
                self.glisser(Qui::Lanceur, direction(lanceur, ici), i32::from(*cells), false, l);
            }
            MoveKind::Teleport => {
                let vers = self.arrivee_libre(e.zone.as_ref(), visee, l.ctx.plateau);
                if let Some(vers) = vers.filter(|_| !self.retenu(Qui::Lanceur, &[INDEPLACABLE], l)) {
                    self.sauter(Qui::Lanceur, vers, l);
                }
            }
            MoveKind::Swap => self.changer(Qui::Lanceur, ici, l),
            MoveKind::CasterAcrossImpact => self.changer(Qui::Lanceur, oppose(lanceur, visee), l),
            MoveKind::TargetAcrossCaster => self.changer(qui, oppose(ici, lanceur), l),
            MoveKind::TargetAcrossImpact => self.changer(qui, oppose(ici, visee), l),
            MoveKind::PreviousCell => self.changer(qui, piece.avant, l),
            MoveKind::TurnStartCell => self.changer(qui, piece.debut, l),
            MoveKind::Carry => {
                if let (Qui::Ennemi(x), None, false) = (qui, self.porte, self.retenu(qui, &[INDEPLACABLE], l)) {
                    self.sauter(qui, lanceur, l);
                    self.porte = Some(x);
                }
            }
            MoveKind::Throw => {
                if self.libre(l.ctx.plateau, visee) {
                    self.porte = None;
                    self.sauter(qui, visee, l);
                }
            }
            MoveKind::SetState { state, turns } => {
                self.etats.insert((qui, *state), *turns);
                l.etats.insert((qui, *state), true);
            }
            MoveKind::ClearState { state } => {
                self.etats.remove(&(qui, *state));
                l.etats.insert((qui, *state), false);
            }
            MoveKind::Adjust(a) => l.suites.reglages.push(Reglage::Pose(a.clone())),
            MoveKind::Dispel { spell } => l.suites.reglages.push(Reglage::Retire(*spell)),
            MoveKind::Cast { at, moves } => {
                let case = match at {
                    CastAt::Target => ici,
                    CastAt::Impact => visee,
                    CastAt::Caster => lanceur,
                };
                self.etapes(moves, case, l);
            }
        }
    }

    /// Fait glisser une pièce jusqu'au bout ou jusqu'à un obstacle. Celle qu'un état
    /// retient ne bouge pas, et ne se blesse pas non plus.
    fn glisser(&mut self, qui: Qui, pas: Option<Pas>, distance: i32, blesse: bool, l: &mut Lancer) {
        let (Some(pas), Some(Piece { ici, .. })) = (pas, self.piece(qui)) else { return };
        if self.retenu(qui, &[ENRACINE, INDEPLACABLE, INEBRANLABLE], l) {
            return;
        }
        let t = trajet(ici, pas, distance, |c| self.libre(l.ctx.plateau, c), |_| false);
        let arrivee = t.arrivee(ici);
        if arrivee != ici {
            self.aller(qui, arrivee);
            l.suites.deplacements.push(Deplacement { qui, de: ici, cases: t.cases, saut: false });
        }
        if blesse && t.arret == Arret::Barre {
            let file = file(arrivee, pas, t.restantes, |c| self.occupant(c));
            l.suites.butees.push(Butee { qui, cases: t.restantes, file });
        }
    }

    fn sauter(&mut self, qui: Qui, vers: Case, l: &mut Lancer) {
        let Some(Piece { ici, .. }) = self.piece(qui) else { return };
        if ici != vers {
            self.aller(qui, vers);
            l.suites.deplacements.push(Deplacement { qui, de: ici, cases: vec![vers], saut: true });
        }
    }

    /// Envoie une pièce sur une case ; si quelqu'un l'occupe, ils échangent leurs
    /// places. Rien hors du sol, ni quand l'un d'eux porte, est porté ou ne peut pas
    /// changer de place.
    fn changer(&mut self, qui: Qui, vers: Case, l: &mut Lancer) {
        let Some(Piece { ici, .. }) = self.piece(qui) else { return };
        let autre = self.occupant(vers);
        let lie = |q: Qui| {
            self.porte.is_some_and(|e| q == Qui::Lanceur || q == Qui::Ennemi(e))
                || self.retenu(q, &[ENRACINE, PESANTEUR, INDEPLACABLE], l)
        };
        if vers == ici || !l.ctx.plateau.est_sol(vers) || lie(qui) || autre.is_some_and(lie) {
            return;
        }
        self.sauter(qui, vers, l);
        if let Some(autre) = autre {
            self.sauter(autre, ici, l);
            l.echanges.extend([qui, autre]);
        }
    }

    /// Où une téléportation dépose le lanceur : la case visée, ou la case libre de
    /// la zone la plus proche d'elle.
    fn arrivee_libre(&self, zone: Option<&AreaDef>, visee: Case, plateau: &Plateau) -> Option<Case> {
        let cases = match zone.filter(|z| z.shape != 'P') {
            None => vec![visee],
            Some(z) => {
                let (taille, taille2) = (u16::from(z.size.unwrap_or(0)), u16::from(z.size2));
                tir(z.shape, taille, taille2, self.lanceur.ici, visee, &[], Contraintes::libre(0, u16::MAX)).ok()?.cases
            }
        };
        cases.into_iter().filter(|&c| self.libre(plateau, c)).min_by_key(|&c| (visee.distance(c), c))
    }
}

/// La case symétrique d'une autre.
fn oppose(case: Case, centre: Case) -> Case {
    Case::new(2 * centre.x - case.x, 2 * centre.y - case.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn c(x: i16, y: i16) -> Case {
        Case::new(x, y)
    }

    /// Les étapes d'un sort, par la classe et le nom.
    fn etapes(classe: u32, nom: &str) -> Vec<MoveDef> {
        let regles = crate::solve::load_ruleset(classe).unwrap();
        let sort = regles.spells.iter().find(|s| s.name.fr == nom).unwrap_or_else(|| panic!("pas de sort {nom}"));
        assert!(!sort.moves.is_empty(), "{nom} ne déplace rien");
        sort.moves.clone()
    }

    /// Joue un sort sur le damier de quinze cases, qui va de -7 à 7.
    fn jouer(scene: &mut Scene, classe: u32, nom: &str, visee: Case) -> Suites {
        dans_l_aura(scene, classe, nom, visee, None)
    }

    fn dans_l_aura(scene: &mut Scene, classe: u32, nom: &str, visee: Case, aura: Option<(Case, u8)>) -> Suites {
        let plateau = Plateau::de(None, None).unwrap();
        scene.jouer(&etapes(classe, nom), visee, &Contexte { plateau: &plateau, etat: &|_, _| None, aura })
    }

    /// Où sont le lanceur et les ennemis.
    fn places(s: &Scene) -> (Case, Vec<Case>) {
        (s.lanceur(), (0..s.ennemis.len()).filter_map(|e| s.ennemi(e)).collect())
    }

    /// Une poussée éloigne de la case visée, et du lanceur celui qui s'y tient. Une
    /// attirance rapproche, et bute sans dommage.
    #[test]
    fn une_poussee_eloigne_de_la_case_visee() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0)]);
        let intimidation = jouer(&mut s, 8, "Intimidation", c(2, 0));
        assert_eq!(places(&s), (c(0, 0), vec![c(5, 0)]));
        assert_eq!(
            intimidation.deplacements,
            vec![Deplacement { qui: Qui::Ennemi(0), de: c(2, 0), cases: vec![c(3, 0), c(4, 0), c(5, 0)], saut: false }]
        );
        assert_eq!(intimidation.butees, vec![]);

        // Souffle pousse autour de sa case, pas celui qui est dessus.
        let mut s = Scene::nouvelle(c(0, 0), &[c(3, 0), c(3, 1), c(4, 0), c(2, 0)]);
        jouer(&mut s, 8, "Souffle", c(3, 0));
        assert_eq!(places(&s), (c(0, 0), vec![c(3, 0), c(3, 2), c(5, 0), c(1, 0)]));

        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0)]);
        let friction = jouer(&mut s, 8, "Friction", c(2, 0));
        assert_eq!(places(&s).1, vec![c(1, 0)]);
        assert_eq!(friction.butees, vec![], "une attirance ne blesse pas");
    }

    /// Un état peut empêcher de glisser, d'échanger sa place, de se téléporter ou d'être
    /// porté. Qui ne glisse pas ne percute rien.
    #[test]
    fn un_etat_retient_celui_qui_le_porte() {
        let (lui, moi) = (Qui::Ennemi(0), Qui::Lanceur);
        let bouge = |qui: Qui, etat: u32, classe: u32, sort: &str, ennemi: Case, visee: Case| {
            let mut s = Scene::nouvelle(c(4, 0), &[ennemi]);
            s.etats.insert((qui, etat), 1);
            let avant = places(&s);
            let suites = jouer(&mut s, classe, sort, visee);
            assert_eq!(suites.deplacements.is_empty(), places(&s) == avant, "{sort}, {etat}");
            assert!(suites.butees.is_empty() || !suites.deplacements.is_empty(), "{sort}, {etat}");
            places(&s) != avant
        };
        let cas = [
            (ENRACINE, (false, false, true, true)),
            (PESANTEUR, (true, false, true, true)),
            (INDEPLACABLE, (false, false, false, false)),
            (INEBRANLABLE, (false, true, true, true)),
            (PORTEUR + 1, (true, true, true, true)),
        ];
        for (etat, (glisse, echange, saute, porte)) in cas {
            assert_eq!(entrave(etat), !(glisse && echange && saute && porte), "{etat}");
            // Poussé contre le bord, attiré, et le lanceur qui recule, puis avance.
            for (qui, classe, sort, case) in [
                (lui, 8, "Intimidation", c(6, 0)),
                (lui, 8, "Friction", c(7, 0)),
                (moi, 1, "Escapade", c(2, 0)),
                (moi, 8, "Déferlement", c(1, 0)),
            ] {
                assert_eq!(bouge(qui, etat, classe, sort, case, case), glisse, "{sort}, {etat}");
            }
            // Les deux doivent pouvoir changer de place.
            for qui in [lui, moi] {
                assert_eq!(bouge(qui, etat, 11, "Transposition", c(6, 0), c(6, 0)), echange, "{qui:?}, {etat}");
            }
            assert_eq!(bouge(moi, etat, 11, "Projection", c(5, 0), c(5, 0)), echange, "{etat}");
            assert_eq!(bouge(moi, etat, 8, "Bond", c(7, 7), c(6, 2)), saute, "{etat}");
            assert_eq!(bouge(lui, etat, 12, "Karcham", c(5, 0), c(5, 0)), porte, "{etat}");
        }
    }

    /// Le décor, le lanceur et les autres ennemis barrent le passage ; la file
    /// percutée s'arrête au premier vide.
    #[test]
    fn une_poussee_barree_dit_qui_elle_percute() {
        let bute = |lanceur, ennemis: &[Case]| {
            jouer(&mut Scene::nouvelle(lanceur, ennemis), 8, "Intimidation", ennemis[0]).butees
        };
        assert_eq!(bute(c(4, 0), &[c(6, 0)]), vec![Butee { qui: Qui::Ennemi(0), cases: 2, file: vec![] }]);
        let file = bute(c(0, 0), &[c(1, 0), c(3, 0), c(4, 0), c(6, 0)]);
        assert_eq!(
            file,
            vec![Butee { qui: Qui::Ennemi(0), cases: 2, file: vec![Qui::Ennemi(1), Qui::Ennemi(2)] }]
        );
        assert_eq!(file[0].blesses().collect::<Vec<_>>(), vec![(0, 0), (1, 1), (2, 2)]);
    }

    /// Le lanceur recule ou avance par rapport à sa cible, et bute comme un autre
    /// en reculant : il ne figure pas parmi les blessés.
    #[test]
    fn le_lanceur_avance_et_recule() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(4, 0)]);
        jouer(&mut s, 11, "Ravage", c(4, 0));
        assert_eq!(places(&s), (c(3, 0), vec![c(4, 0)]));

        let mut s = Scene::nouvelle(c(0, 0), &[c(1, 0)]);
        jouer(&mut s, 20, "Octave", c(1, 0));
        assert_eq!(places(&s), (c(-2, 0), vec![c(1, 0)]));

        let mut s = Scene::nouvelle(c(-5, 0), &[c(-4, 0), c(-6, 0)]);
        let recul = jouer(&mut s, 20, "Octave", c(-4, 0));
        assert_eq!(recul.butees, vec![Butee { qui: Qui::Lanceur, cases: 2, file: vec![Qui::Ennemi(1)] }]);
        assert_eq!(recul.butees[0].blesses().collect::<Vec<_>>(), vec![(1, 1)]);
        assert!(jouer(&mut s, 20, "Octave", c(0, 3)).deplacements.is_empty(), "sans cible, rien");
    }

    /// Toutes les cibles se choisissent avant le premier déplacement : Coussinets
    /// pousse encore l'ennemi dont le lanceur vient de s'éloigner.
    #[test]
    fn les_cibles_se_choisissent_avant_de_bouger() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(1, 0)]);
        jouer(&mut s, 6, "Coussinets", c(1, 0));
        assert_eq!(places(&s), (c(-2, 0), vec![c(3, 0)]));
        // L'ennemi poussé puis suivi : l'avance lit sa nouvelle place.
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0)]);
        jouer(&mut s, 6, "Griffe de Ceangal", c(2, 0));
        assert_eq!(places(&s), (c(3, 0), vec![c(5, 0)]));
    }

    /// Un sort qui marque ses cibles puis les pousse ne pousse que celles-là, et la
    /// marque ne lui survit pas.
    #[test]
    fn une_marque_choisit_les_cibles_de_la_suite() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0), c(0, 2)]);
        jouer(&mut s, 20, "Lance-cyclone", c(3, 0));
        assert_eq!(places(&s).1, vec![c(5, 0), c(0, 2)], "le sous-sort part de la case du lanceur");
        assert!(s.etats.is_empty(), "{:?}", s.etats);
    }

    /// Une symétrie sur une case occupée échange les places, et le Xélor marque les
    /// deux d'un Téléfrag pour deux tours. Hors du sol, rien ne bouge.
    #[test]
    fn une_symetrie_echange_les_places() {
        let telefrags = |s: &Scene| [0, 1].map(|e| s.etats.contains_key(&(Qui::Ennemi(e), 251)));
        let mut s = Scene::nouvelle(c(0, 0), &[c(1, 0), c(-1, 0)]);
        let saut = jouer(&mut s, 5, "Perturbation", c(1, 0));
        assert_eq!(places(&s), (c(0, 0), vec![c(-1, 0), c(1, 0)]));
        assert_eq!(saut.deplacements.len(), 2);
        assert_eq!(telefrags(&s), [true, true]);
        s.nouveau_tour();
        assert_eq!(telefrags(&s), [true, true]);
        s.nouveau_tour();
        assert_eq!(telefrags(&s), [false, false]);

        let mut s = Scene::nouvelle(c(0, 0), &[c(1, 0), c(5, 5)]);
        jouer(&mut s, 5, "Perturbation", c(1, 0));
        assert_eq!(s.ennemi(0), Some(c(-1, 0)));
        assert_eq!(telefrags(&s), [false, false], "une case libre n'échange rien");

        let mut s = Scene::nouvelle(c(-7, 0), &[c(-6, 0)]);
        assert!(jouer(&mut s, 5, "Perturbation", c(-6, 0)).deplacements.is_empty(), "hors du damier");

        let mut s = Scene::nouvelle(c(0, 0), &[c(1, 0), c(2, 0)]);
        jouer(&mut s, 11, "Projection", c(1, 0));
        assert_eq!(places(&s), (c(2, 0), vec![c(1, 0), c(0, 0)]), "le lanceur prend la place, et cède la sienne");
    }

    /// La position précédente est celle d'avant le dernier déplacement ; chaque pas
    /// du lanceur en est un.
    #[test]
    fn la_position_precedente_suit_chaque_deplacement() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0)]);
        assert!(jouer(&mut s, 5, "Souvenir", c(2, 0)).deplacements.is_empty(), "il n'a pas bougé");
        jouer(&mut s, 8, "Intimidation", c(2, 0));
        jouer(&mut s, 5, "Souvenir", c(5, 0));
        assert_eq!(places(&s).1, vec![c(2, 0)], "la poussée entière est un seul déplacement");

        let plateau = Plateau::de(None, None).unwrap();
        let ctx = Contexte { plateau: &plateau, etat: &|_, _| None, aura: None };
        let revenir = |kind| {
            let mask = MaskDef { caster: true, enemies: true, ..MaskDef::default() };
            [MoveDef { kind, mask, zone: None, chance: None }]
        };
        s.marcher(&[c(0, 1), c(0, 2)]);
        s.jouer(&revenir(MoveKind::PreviousCell), c(6, 6), &ctx);
        assert_eq!(s.lanceur(), c(0, 1));

        s.nouveau_tour();
        jouer(&mut s, 8, "Intimidation", c(2, 0));
        s.marcher(&[c(1, 1), c(2, 1)]);
        s.jouer(&revenir(MoveKind::TurnStartCell), c(5, 0), &ctx);
        assert_eq!(places(&s), (c(0, 1), vec![c(2, 0)]));
    }

    /// L'ennemi porté suit le lanceur, ne barre rien, et se jette sur une case libre.
    #[test]
    fn un_ennemi_porte_suit_le_lanceur() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(1, 0), c(4, 0)]);
        jouer(&mut s, 12, "Karcham", c(1, 0));
        assert_eq!((s.porte(), s.ennemi(0)), (Some(0), Some(c(0, 0))));
        assert_eq!(s.occupant(c(0, 0)), Some(Qui::Lanceur));
        s.marcher(&[c(1, 0), c(2, 0)]);
        assert_eq!(s.ennemi(0), Some(c(2, 0)));
        jouer(&mut s, 12, "Eau-de-vie", c(4, 0));
        assert_eq!(s.porte(), Some(0), "la case est prise");
        let jet = jouer(&mut s, 12, "Propulsion", c(4, 1));
        assert_eq!((s.porte(), s.ennemi(0)), (None, Some(c(4, 1))));
        assert_eq!(s.ennemi(1), Some(c(4, -1)), "ce qui entoure l'arrivée est poussé");
        assert_eq!(jet.deplacements.len(), 2);
    }

    /// Une téléportation n'atteint qu'une case libre ; avec une zone, la case libre la
    /// plus proche de celle qu'elle vise.
    #[test]
    fn une_teleportation_veut_une_case_libre() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(3, 0)]);
        jouer(&mut s, 8, "Bond", c(3, 0));
        assert_eq!(s.lanceur(), c(0, 0));
        jouer(&mut s, 8, "Bond", c(3, 1));
        assert_eq!(s.lanceur(), c(3, 1));
        let mut s = Scene::nouvelle(c(0, 0), &[c(4, 0), c(3, 0)]);
        jouer(&mut s, 11, "Fulgurance", c(4, 0));
        assert_eq!(s.lanceur(), c(2, 0));
    }

    /// La Bellaura choisit ses cibles, et sa taille le cercle qu'elle repousse.
    #[test]
    fn la_bellaura_choisit_ses_cibles() {
        let depart = || Scene::nouvelle(c(0, 0), &[c(1, 0), c(3, 0)]);
        let pousses = |nom: &str, rayon| {
            let mut s = depart();
            // L'aura ne suit que son porteur : le lanceur.
            dans_l_aura(&mut s, 21, nom, c(0, 0), Some((c(0, 0), rayon)));
            places(&s).1
        };
        assert_eq!(pousses("Jusant", 2), vec![c(2, 0), c(3, 0)]);
        assert_eq!(pousses("Jusant", 3), vec![c(2, 0), c(4, 0)]);
        assert_eq!(pousses("Ziggourat", 1), vec![c(2, 0), c(3, 0)]);
        assert_eq!(pousses("Ziggourat", 3), vec![c(1, 0), c(4, 0)]);
        let mut s = depart();
        assert!(jouer(&mut s, 21, "Jusant", c(0, 0)).deplacements.is_empty(), "sans aura");
    }

    /// Une étape tirée au sort se signale, sans être jouée.
    #[test]
    fn le_hasard_ne_se_joue_pas() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0)]);
        let destin = jouer(&mut s, 6, "Destin d'Ecaflip", c(2, 0));
        assert!(destin.au_hasard && destin.deplacements.is_empty());
        assert!(!jouer(&mut s, 6, "Griffe de Ceangal", c(2, 0)).au_hasard);
    }

    /// Vingt classes, chaque sort, cent placements : personne ne finit sur la case d'un
    /// autre ni hors du sol, et chaque pas d'une glissade touche le précédent.
    #[test]
    fn aucun_sort_ne_superpose_deux_pieces() {
        let plateau = Plateau::de(None, None).unwrap();
        let sol = plateau.sol();
        let mut graine = 7u32;
        let mut tirer = |n: usize| {
            graine = graine.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (graine >> 8) as usize % n
        };
        let mut joues = 0;
        for classe in (1..=18).chain([20, 21]) {
            let regles = crate::solve::load_ruleset(classe).unwrap();
            for sort in regles.spells.iter().filter(|s| !s.moves.is_empty()) {
                for _ in 0..100 {
                    // Serrés : dans le carré de cinq cases autour du lanceur.
                    let lanceur = sol[tirer(sol.len())];
                    let pres: Vec<Case> =
                        sol.iter().copied().filter(|c| (c.x - lanceur.x).abs().max((c.y - lanceur.y).abs()) <= 2).collect();
                    let mut ennemis: Vec<Case> = Vec::new();
                    while ennemis.len() < 5 {
                        let case = pres[tirer(pres.len())];
                        if case != lanceur && !ennemis.contains(&case) {
                            ennemis.push(case);
                        }
                    }
                    let mut s = Scene::nouvelle(lanceur, &ennemis);
                    let aura = Some((lanceur, 1 + u8::try_from(tirer(3)).unwrap()));
                    let ctx = Contexte { plateau: &plateau, etat: &|_, _| None, aura };
                    for _ in 0..3 {
                        let suites = s.jouer(&sort.moves, pres[tirer(pres.len())], &ctx);
                        let debout: Vec<Case> = s.debout().map(|(_, c)| c).collect();
                        let ou = || format!("classe {classe}, {}, lanceur {lanceur:?}, ennemis {ennemis:?}", sort.name.fr);
                        assert!(debout.iter().all(|&c| plateau.est_sol(c)), "{}", ou());
                        assert!(debout.iter().enumerate().all(|(i, c)| !debout[..i].contains(c)), "{}", ou());
                        for d in suites.deplacements.iter().filter(|d| !d.saut) {
                            let mut avant = d.de;
                            for &c in &d.cases {
                                assert_eq!((c.x - avant.x).abs().max((c.y - avant.y).abs()), 1, "{}", ou());
                                avant = c;
                            }
                        }
                        joues += 1;
                    }
                }
            }
        }
        assert!(joues > 50_000, "{joues} lancers");
    }

    /// Un ennemi retiré ne barre plus rien, et un ennemi posé à la main n'a pas de
    /// position précédente.
    #[test]
    fn retirer_et_poser_a_la_main() {
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0), c(3, 0)]);
        s.retirer(1);
        assert_eq!((s.ennemi(1), s.occupant(c(3, 0))), (None, None));
        jouer(&mut s, 8, "Intimidation", c(2, 0));
        s.placer(Qui::Ennemi(0), c(2, 2));
        assert!(jouer(&mut s, 5, "Souvenir", c(2, 2)).deplacements.is_empty());
        s.placer(Qui::Ennemi(1), c(3, 0));
        assert_eq!(s.occupant(c(3, 0)), Some(Qui::Ennemi(1)));
    }
}
