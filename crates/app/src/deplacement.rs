//! Ce qu'un lancer fait des places : qui bouge, par où, et ce qu'il percute.
//!
//! Un sort choisit les cibles de toutes ses étapes sur les places du moment du
//! lancer, puis les applique une par une, dans l'ordre. Un sous-sort choisit les
//! siennes quand il part.
//!
//! Un piège arrête ce qui entre dans sa zone, et part. Tous ceux qui couvrent la même
//! case partent ensemble, dans l'ordre où ils ont été posés, et choisissent leurs
//! cibles avant que le premier n'agisse. Ce qu'un déplacement déclenche passe avant
//! tout ce qui restait à faire.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use dofus_damage::Element;
use dofus_engine::{Case, StateHash};
use dofus_grid::deplacement::{direction, file, trajet, Arret, Pas};
use dofus_grid::tir::{tir, Contraintes, ZonePosee};
use dofus_ruleset::{AdjustDef, AreaDef, CastAt, MaskDef, MoveDef, MoveKind};

use crate::cartes::Plateau;
use crate::reseau::index_horaire;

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

/// Un piège posé.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Piege {
    /// Le sous-sort qu'il joue en partant.
    pub source: u32,
    pub centre: Case,
}

/// Les pièces d'un combat, et les états que leurs déplacements se passent.
#[derive(Clone, Debug)]
pub struct Scene {
    lanceur: Piece,
    /// `None` : un ennemi retiré.
    ennemis: Vec<Option<Piece>>,
    /// L'ennemi que porte le lanceur : il partage sa case.
    porte: Option<usize>,
    /// Dans l'ordre où ils ont été posés.
    pieges: Vec<Piege>,
    /// Les tours qui restent à chaque état, sans fin sous zéro.
    etats: HashMap<(Qui, u32), i32, StateHash>,
}

impl Hash for Scene {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let mut etats: Vec<_> = self.etats.iter().collect();
        etats.sort_unstable();
        (self.lanceur, &self.ennemis, self.porte, &self.pieges, etats).hash(h);
    }
}

/// Ce que les déplacements lisent hors des places.
pub struct Contexte<'a> {
    pub plateau: &'a Plateau,
    /// Un état du jeu qu'un compteur des règles suit : le porte-t-on ? `None` sinon.
    pub etat: &'a dyn Fn(Qui, u32) -> Option<bool>,
    /// L'aura du lanceur, son centre et son rayon.
    pub aura: Option<(Case, u8)>,
    /// Les étapes qui posent un piège : ce qui le fait partir, et ce qu'il fait.
    pub pieges: &'a [MoveDef],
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

impl<'a> Contexte<'a> {
    fn pose(&self, piege: Piege) -> Option<(&'a MoveDef, &'a [MoveDef])> {
        self.pieges.iter().find_map(|pose| match &pose.kind {
            MoveKind::Trap { source, moves } if *source == piege.source => Some((pose, moves.as_slice())),
            _ => None,
        })
    }

    /// Entrer sur cette case fait-il partir ce piège ?
    pub fn couvre(&self, piege: Piege, case: Case) -> bool {
        let Some((pose, _)) = self.pose(piege) else { return false };
        let Some(z) = &pose.zone else { return case == piege.centre };
        let (taille, taille2) = (u16::from(z.size.unwrap_or(0)), u16::from(z.size2));
        ZonePosee::poser(z.shape, taille, taille2, piege.centre, piege.centre).is_ok_and(|z| z.couvre(case))
    }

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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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

/// Le coup d'un piège, avec ce qu'il a gagné de dégâts de base.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoupDePiege {
    /// `None` : le meilleur du lanceur.
    pub element: Option<Element>,
    pub jets: (i32, i32),
    /// Il attend la fin du tour.
    pub poison: bool,
}

/// Ce que fait un piège, ses déplacements mis à part.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Eclat {
    /// Il part : il n'est plus au sol.
    Part,
    /// Il frappe un ennemi. L'écart entre `case` et `lanceur`, leurs places à cet
    /// instant, dit si le coup est de mêlée.
    Frappe { ennemi: usize, coup: CoupDePiege, case: Case, lanceur: Case },
    /// Sa poussée bute.
    Bute(Butee),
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
    /// Les poussées du sort qui butent, celles de ses pièges à part.
    pub butees: Vec<Butee>,
    /// Ce qu'ont fait les pièges partis, et combien de déplacements l'ont précédé.
    pub pieges: Vec<(Piege, usize, Eclat)>,
    pub reglages: Vec<Reglage>,
    /// Une étape tirée au sort, que rien n'a jouée.
    pub au_hasard: bool,
    /// Où le sort a d'abord téléporté le lanceur.
    pub arrivee: Option<Case>,
}

/// Un lancer en cours.
struct Lancer<'a> {
    ctx: &'a Contexte<'a>,
    suites: Suites,
    /// Ceux qui viennent d'échanger leurs places.
    echanges: Vec<Qui>,
    /// Les états que ce lancer vient de poser ou de retirer : ses sous-sorts les lisent.
    etats: HashMap<(Qui, u32), bool, StateHash>,
    /// Le piège qui joue, et les dégâts de base qu'il s'est ajoutés.
    piege: Option<(Piege, i32)>,
}

impl<'a> Lancer<'a> {
    fn nouveau(ctx: &'a Contexte<'a>) -> Lancer<'a> {
        Lancer { ctx, suites: Suites::default(), echanges: Vec::new(), etats: HashMap::default(), piege: None }
    }

    fn eclater(&mut self, piege: Piege, eclat: Eclat) {
        self.suites.pieges.push((piege, self.suites.deplacements.len(), eclat));
    }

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
            pieges: Vec::new(),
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

    /// Les pièges posés, dans l'ordre.
    pub fn pieges(&self) -> &[Piege] {
        &self.pieges
    }

    /// Les mêmes, à mettre de côté ou à remettre.
    pub(crate) fn pieges_mut(&mut self) -> &mut Vec<Piege> {
        &mut self.pieges
    }

    /// Entrer sur cette case ferait-il partir un piège ?
    pub fn piegee(&self, case: Case, ctx: &Contexte) -> bool {
        self.pieges.iter().any(|&p| ctx.couvre(p, case))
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

    /// Fait marcher le lanceur jusqu'au bout, ou jusqu'à un piège : chaque case compte
    /// pour un déplacement.
    pub fn marcher(&mut self, chemin: &[Case], ctx: &Contexte) -> Suites {
        let mut l = Lancer::nouveau(ctx);
        let de = self.lanceur.ici;
        let pas = chemin.iter().position(|&c| self.piegee(c, ctx)).map_or(chemin.len(), |i| i + 1);
        for &c in &chemin[..pas] {
            self.aller(Qui::Lanceur, c);
        }
        if let Some(&arrivee) = chemin[..pas].last() {
            let cases = chemin[..pas].to_vec();
            l.suites.deplacements.push(Deplacement { qui: Qui::Lanceur, de, cases, saut: false });
            self.declencher(&[arrivee], &mut l);
        }
        self.conclure(l)
    }

    fn conclure(&mut self, l: Lancer) -> Suites {
        self.etats.retain(|_, tours| *tours != 0);
        l.suites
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
        let mut lancer = Lancer::nouveau(ctx);
        self.etapes(etapes, visee, &mut lancer);
        self.conclure(lancer)
    }

    fn etapes(&mut self, etapes: &[MoveDef], visee: Case, l: &mut Lancer) {
        let choisies = self.choisir(etapes, visee, l);
        self.appliquer(etapes, choisies, visee, l);
    }

    /// Les cibles de chaque étape. Un masque qui lit ce que le sort vient d'échanger
    /// attend la sienne.
    fn choisir(&self, etapes: &[MoveDef], visee: Case, l: &Lancer) -> Vec<Vec<(Qui, Case)>> {
        etapes.iter().map(|e| if e.mask.swapped { Vec::new() } else { self.cibles(e, visee, l) }).collect()
    }

    fn appliquer(&mut self, etapes: &[MoveDef], choisies: Vec<Vec<(Qui, Case)>>, visee: Case, l: &mut Lancer) {
        for (e, choisies) in etapes.iter().zip(choisies) {
            let cibles = if e.mask.swapped { self.cibles(e, visee, l) } else { choisies };
            if cibles.is_empty() {
                continue;
            }
            if e.chance.is_some() {
                l.suites.au_hasard = true;
                continue;
            }
            for (qui, choisi) in cibles {
                self.etape(e, qui, choisi, visee, l);
            }
        }
    }

    /// Fait partir les pièges que ces cases, où l'on vient d'entrer, déclenchent.
    fn declencher(&mut self, cases: &[Case], l: &mut Lancer) {
        let ctx = l.ctx;
        let mut partis: Vec<(Piege, &[MoveDef])> = Vec::new();
        for &case in cases {
            self.pieges.retain(|&p| {
                let part = ctx.couvre(p, case);
                if let Some((_, etapes)) = ctx.pose(p).filter(|_| part) {
                    partis.push((p, etapes));
                }
                !part
            });
        }
        let choisies: Vec<_> = partis.iter().map(|(p, etapes)| self.choisir(etapes, p.centre, l)).collect();
        for &(p, _) in &partis {
            l.eclater(p, Eclat::Part);
        }
        for ((p, etapes), choisies) in partis.into_iter().zip(choisies) {
            let avant = (l.piege.replace((p, 0)), std::mem::take(&mut l.echanges));
            self.appliquer(etapes, choisies, p.centre, l);
            (l.piege, l.echanges) = avant;
        }
    }

    /// Ceux que l'étape touche, et où ils se tiennent : du plus proche de la case visée
    /// au plus éloigné, puis dans le sens horaire. Une poussée les prend à l'envers : le
    /// premier poussé libère la place.
    fn cibles(&self, e: &MoveDef, visee: Case, l: &Lancer) -> Vec<(Qui, Case)> {
        let m = &e.mask;
        if !m.caster_states.iter().all(|&(etat, la)| l.tient(self, Qui::Lanceur, etat) == la)
            || m.counter.is_some_and(|c| !(c.min..=c.max).contains(&l.ctx.compteur(c.counter)))
        {
            return Vec::new();
        }
        let lanceur = self.lanceur.ici;
        let mut pris: Vec<(u16, Qui)> = match e.kind {
            // Ce qui déplace le lanceur lui-même n'attend personne sur la case visée.
            MoveKind::Teleport | MoveKind::Trap { .. } => vec![(0, Qui::Lanceur)],
            MoveKind::Throw => self.porte.map(|e| (0, Qui::Ennemi(e))).into_iter().collect(),
            MoveKind::PushToImpact => direction(lanceur, visee)
                .and_then(|(dx, dy)| self.occupant(Case::new(lanceur.x + dx, lanceur.y + dy)))
                .map(|q| (0, q))
                .into_iter()
                .collect(),
            _ => self.dans_la_zone(m, e.zone.as_ref(), visee),
        };
        pris.retain(|&(_, q)| self.convient(m, q, l));
        let mut places: Vec<(u16, i32, Qui, Case)> = pris
            .into_iter()
            .filter_map(|(d, q)| {
                let c = self.piece(q)?.ici;
                Some((d, index_horaire(c.x - visee.x, c.y - visee.y), q, c))
            })
            .collect();
        places.sort_unstable();
        if matches!(e.kind, MoveKind::Push { .. }) {
            places.reverse();
        }
        places.into_iter().map(|(_, _, q, c)| (q, c)).collect()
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

    /// `choisi` : où se tenait `qui` quand l'étape l'a pris pour cible.
    fn etape(&mut self, e: &MoveDef, qui: Qui, choisi: Case, visee: Case, l: &mut Lancer) {
        let Some(piece) = self.piece(qui) else { return };
        let (lanceur, ici) = (self.lanceur.ici, piece.ici);
        // Loin de la case visée ; sur elle, loin du lanceur ; et dans le sens du tir
        // quand l'effet le demande. Un piège a pris sa direction en partant, et ne déplace
        // pas qui était sur sa case.
        let depuis = if l.piege.is_some() { choisi } else { ici };
        let loin = |along: bool| match (along, depuis == visee) {
            (true, _) => direction(lanceur, visee),
            (false, true) => direction(lanceur, depuis).filter(|_| l.piege.is_none()),
            (false, false) => direction(visee, depuis),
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
                    self.declencher(&[vers], l);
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
                    self.declencher(&[visee], l);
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
            MoveKind::Trap { source, .. } => self.pieges.push(Piege { source: *source, centre: visee }),
            MoveKind::Hit { element, low, high, turn_end } => {
                if let (Qui::Ennemi(ennemi), Some((piege, en_plus))) = (qui, l.piege) {
                    let jets = (low + en_plus, high + en_plus);
                    let coup = CoupDePiege { element: *element, jets, poison: *turn_end };
                    l.eclater(piege, Eclat::Frappe { ennemi, coup, case: ici, lanceur });
                }
            }
            MoveKind::Boost { amount } => {
                if let Some((_, en_plus)) = &mut l.piege {
                    *en_plus += amount;
                }
            }
        }
    }

    /// Fait glisser une pièce jusqu'au bout, jusqu'à un obstacle ou jusqu'à un piège.
    /// Celle qu'un état retient ne bouge pas, et ne se blesse pas non plus.
    fn glisser(&mut self, qui: Qui, pas: Option<Pas>, distance: i32, blesse: bool, l: &mut Lancer) {
        let (Some(pas), Some(Piece { ici, .. })) = (pas, self.piece(qui)) else { return };
        if self.retenu(qui, &[ENRACINE, INDEPLACABLE, INEBRANLABLE], l) {
            return;
        }
        let t = trajet(ici, pas, distance, |c| self.libre(l.ctx.plateau, c), |c| self.piegee(c, l.ctx));
        let arrivee = t.arrivee(ici);
        if arrivee != ici {
            self.aller(qui, arrivee);
            l.suites.deplacements.push(Deplacement { qui, de: ici, cases: t.cases, saut: false });
        }
        if blesse && t.arret == Arret::Barre {
            let file = file(arrivee, pas, t.restantes, |c| self.occupant(c));
            let butee = Butee { qui, cases: t.restantes, file };
            match l.piege {
                Some((piege, _)) => l.eclater(piege, Eclat::Bute(butee)),
                None => l.suites.butees.push(butee),
            }
        }
        if arrivee != ici {
            self.declencher(&[arrivee], l);
        }
    }

    fn sauter(&mut self, qui: Qui, vers: Case, l: &mut Lancer) {
        let Some(Piece { ici, .. }) = self.piece(qui) else { return };
        if ici != vers {
            self.aller(qui, vers);
            l.suites.deplacements.push(Deplacement { qui, de: ici, cases: vec![vers], saut: true });
            if qui == Qui::Lanceur {
                l.suites.arrivee.get_or_insert(vers);
            }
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
        // Le lanceur déclenche sa case en dernier.
        match autre {
            Some(Qui::Lanceur) => self.declencher(&[vers, ici], l),
            Some(_) => self.declencher(&[ici, vers], l),
            None => self.declencher(&[vers], l),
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
    use crate::grille::a_plat;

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
        let ctx = Contexte { plateau: &plateau, etat: &|_, _| None, aura, pieges: &[] };
        scene.jouer(&etapes(classe, nom), visee, &ctx)
    }

    fn marcher(scene: &mut Scene, pieges: &[MoveDef], chemin: &[Case]) -> Suites {
        let plateau = Plateau::de(None, None).unwrap();
        scene.marcher(chemin, &Contexte { plateau: &plateau, etat: &|_, _| None, aura: None, pieges })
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
        let ctx = Contexte { plateau: &plateau, etat: &|_, _| None, aura: None, pieges: &[] };
        let revenir = |kind| {
            let mask = MaskDef { caster: true, enemies: true, ..MaskDef::default() };
            [MoveDef { kind, mask, zone: None, chance: None }]
        };
        s.marcher(&[c(0, 1), c(0, 2)], &ctx);
        s.jouer(&revenir(MoveKind::PreviousCell), c(6, 6), &ctx);
        assert_eq!(s.lanceur(), c(0, 1));

        s.nouveau_tour();
        jouer(&mut s, 8, "Intimidation", c(2, 0));
        s.marcher(&[c(1, 1), c(2, 1)], &ctx);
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
        marcher(&mut s, &[], &[c(1, 0), c(2, 0)]);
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

    /// Vingt classes, chaque sort, cent placements, des pièges autour : personne ne finit
    /// sur la case d'un autre ni hors du sol, chaque pas d'une glissade touche le précédent,
    /// et seuls les pièges partis ont quitté le sol.
    #[test]
    fn aucun_sort_ne_superpose_deux_pieces() {
        let plateau = Plateau::de(None, None).unwrap();
        let sol = plateau.sol();
        let poseurs = |classe: u32| crate::solve::load_ruleset(classe).unwrap().spells;
        let poses: Vec<MoveDef> = [4, 9, 13]
            .into_iter()
            .flat_map(|classe| poseurs(classe).into_iter().flat_map(|s| s.moves))
            .filter(|e| matches!(e.kind, MoveKind::Trap { .. }))
            .collect();
        let mut enchaines = 0;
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
                    let ctx = Contexte { plateau: &plateau, etat: &|_, _| None, aura, pieges: &poses };
                    for _ in 0..tirer(5) {
                        let MoveKind::Trap { source, .. } = poses[tirer(poses.len())].kind else { unreachable!() };
                        s.pieges_mut().push(Piege { source, centre: pres[tirer(pres.len())] });
                    }
                    for _ in 0..3 {
                        let au_sol = s.pieges().len();
                        let suites = s.jouer(&sort.moves, pres[tirer(pres.len())], &ctx);
                        let partis = partis(&suites).len();
                        let poses_la = a_plat(&sort.moves).iter().any(|e| matches!(e.kind, MoveKind::Trap { .. }));
                        assert!(poses_la || s.pieges().len() + partis == au_sol, "{}", sort.name.fr);
                        enchaines += usize::from(partis > 1);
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
        assert!(joues > 50_000 && enchaines > 500, "{joues} lancers, {enchaines} chaînes");
    }

    /// Une scène où ces pièges du Sram sont au sol, dans l'ordre, et de quoi les lire.
    fn avec_pieges(lanceur: Case, ennemis: &[Case], pieges: &[(&str, Case)]) -> (Scene, Vec<MoveDef>) {
        let mut s = Scene::nouvelle(lanceur, ennemis);
        let poses: Vec<MoveDef> = pieges.iter().flat_map(|(nom, _)| etapes(4, nom)).collect();
        for (pose, &(_, case)) in poses.iter().zip(pieges) {
            let suites = jouer_sur(&mut s, &poses, std::slice::from_ref(pose), case);
            assert_eq!(suites, Suites::default(), "poser ne fait rien partir");
        }
        (s, poses)
    }

    fn jouer_sur(scene: &mut Scene, pieges: &[MoveDef], etapes: &[MoveDef], visee: Case) -> Suites {
        let plateau = Plateau::de(None, None).unwrap();
        scene.jouer(etapes, visee, &Contexte { plateau: &plateau, etat: &|_, _| None, aura: None, pieges })
    }

    /// Les pièges partis, par leur case, dans l'ordre.
    fn partis(suites: &Suites) -> Vec<Case> {
        suites.pieges.iter().filter(|(_, _, e)| *e == Eclat::Part).map(|(p, _, _)| p.centre).collect()
    }

    /// Qui les pièges frappent, d'où, et avec quels dégâts de base.
    fn frappes(suites: &Suites) -> Vec<(Case, usize, (i32, i32))> {
        let une = |(p, _, e): &(Piege, usize, Eclat)| match e {
            Eclat::Frappe { ennemi, coup, .. } => Some((p.centre, *ennemi, coup.jets)),
            _ => None,
        };
        suites.pieges.iter().filter_map(une).collect()
    }

    /// Un piège reste au sol tant que personne n'entre dans sa zone : ni celui qui s'y
    /// tenait quand il a été posé, ni celui qu'on y place à la main.
    #[test]
    fn un_piege_attend_qu_on_entre() {
        let (mut s, poses) = avec_pieges(c(0, 0), &[c(3, 1), c(6, 6)], &[("Piège Sournois", c(3, 0))]);
        s.placer(Qui::Ennemi(1), c(4, 0));
        s.nouveau_tour();
        assert_eq!(s.pieges(), [Piege { source: 12929, centre: c(3, 0) }]);
        // Il passe d'une case de la zone à une autre : il part, et ne part qu'une fois.
        let suites = jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(4, 0));
        assert_eq!((partis(&suites), s.pieges()), (vec![], &[Piege { source: 12929, centre: c(3, 0) }][..]));
        s.placer(Qui::Ennemi(1), c(4, 0));
        let suites = jouer_sur(&mut s, &poses, &etapes(8, "Friction"), c(4, 0));
        assert_eq!(partis(&suites), vec![c(3, 0)]);
        assert_eq!(s.pieges(), []);
        assert!(jouer_sur(&mut s, &poses, &etapes(8, "Friction"), c(3, 1)).pieges.is_empty());
    }

    /// Un piège arrête une poussée à la première case de sa zone, sans dommages de
    /// poussée, et frappe de là.
    #[test]
    fn un_piege_arrete_une_poussee() {
        let pieges = [("Piège de Dérive", c(4, 1)), ("Piège Fangeux", c(7, 0))];
        let (mut s, poses) = avec_pieges(c(0, 0), &[c(2, 0), c(6, 0)], &pieges);
        let intimidation = etapes(8, "Intimidation");
        // La croix diagonale de la Dérive couvre (3, 0) et (5, 0), pas (4, 0). Elle frappe,
        // puis repousse de deux cases en diagonale, où chaque pas en vaut deux.
        let suites = jouer_sur(&mut s, &poses, &intimidation, c(2, 0));
        assert_eq!(suites.deplacements[0].cases, vec![c(3, 0)]);
        assert_eq!((partis(&suites), frappes(&suites)), (vec![c(4, 1)], vec![(c(4, 1), 0, (17, 19))]));
        assert_eq!((s.ennemi(0), suites.butees), (Some(c(2, -1)), vec![]));
        // L'autre entre sur le Fangeux, contre le bord : arrêté là, il ne percute rien.
        let suites = jouer_sur(&mut s, &poses, &intimidation, c(6, 0));
        assert_eq!((frappes(&suites), suites.butees), (vec![(c(7, 0), 1, (33, 37))], vec![]));
    }

    /// Tous ceux qui couvrent la même case partent ensemble, dans l'ordre où ils ont été
    /// posés, et frappent ceux qui se tenaient dans leur zone à ce moment.
    #[test]
    fn les_pieges_partent_ensemble_dans_l_ordre_de_pose() {
        let (sournois, repulsif) = (("Piège Sournois", c(4, 0)), ("Piège Répulsif", c(3, 0)));
        for pieges in [[sournois, repulsif], [repulsif, sournois]] {
            let (mut s, poses) = avec_pieges(c(0, 0), &[c(2, 0), c(4, 1)], &pieges);
            let suites = jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(2, 0));
            assert_eq!(partis(&suites), vec![pieges[0].1, pieges[1].1]);
            // Le Sournois frappe les deux ennemis de sa croix, le Répulsif celui qui est sur
            // sa case : personne n'échappe au second parce que le premier l'a déplacé.
            let mut coups = frappes(&suites);
            coups.sort_unstable();
            assert_eq!(
                coups,
                vec![(c(3, 0), 0, (14, 17)), (c(4, 0), 0, (17, 19)), (c(4, 0), 1, (17, 19))],
                "{pieges:?}"
            );
        }
    }

    /// Un piège pousse depuis son centre ; qui se tient dessus ne bouge pas. Ses poussées
    /// butent à son compte.
    #[test]
    fn un_piege_pousse_depuis_son_centre() {
        let (mut s, poses) = avec_pieges(c(0, 5), &[c(6, 0), c(4, 0)], &[("Piège Répulsif", c(3, 0))]);
        s.placer(Qui::Lanceur, c(3, 0));
        // L'échange amène l'ennemi sur le centre, et le lanceur derrière le voisin.
        let suites = jouer_sur(&mut s, &poses, &etapes(11, "Transposition"), c(6, 0));
        assert_eq!(places(&s), (c(6, 0), vec![c(3, 0), c(5, 0)]));
        assert_eq!(frappes(&suites), vec![(c(3, 0), 0, (14, 17)), (c(3, 0), 1, (14, 17))]);
        let butee = Butee { qui: Qui::Ennemi(1), cases: 1, file: vec![Qui::Lanceur] };
        assert!(suites.butees.is_empty() && suites.pieges.iter().any(|(_, _, e)| *e == Eclat::Bute(butee.clone())));

        // La zone du Piège Magnétique compte son centre : celui qui s'y tient y reste.
        let poses = etapes(13, "Piège Magnétique");
        let mut s = Scene::nouvelle(c(0, 0), &[c(2, 0), c(3, 3)]);
        jouer_sur(&mut s, &poses, &poses, c(3, 0));
        jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(2, 0));
        assert_eq!(places(&s), (c(2, 0), vec![c(3, 0), c(3, 1)]));
    }

    /// Dans un échange, le lanceur déclenche sa case en dernier, qui que le sort envoie.
    #[test]
    fn le_lanceur_declenche_en_dernier() {
        let zone = AreaDef { shape: 'a', size: None, ..etapes(4, "Piège Sournois")[0].zone.clone().unwrap() };
        let mask = MaskDef { enemies: true, ..MaskDef::default() };
        let envoi = vec![MoveDef { kind: MoveKind::TargetAcrossImpact, mask, zone: Some(zone), chance: None }];
        for (sort, visee) in [(envoi, c(2, 0)), (etapes(11, "Transposition"), c(4, 0))] {
            let pieges = [("Piège Fangeux", c(0, 0)), ("Piège Fangeux", c(4, 0))];
            let (mut s, poses) = avec_pieges(c(0, 5), &[c(4, 5)], &pieges);
            s.placer(Qui::Lanceur, c(0, 0));
            s.placer(Qui::Ennemi(0), c(4, 0));
            let suites = jouer_sur(&mut s, &poses, &sort, visee);
            assert_eq!((places(&s), partis(&suites)), ((c(4, 0), vec![c(0, 0)]), vec![c(0, 0), c(4, 0)]));
        }
    }

    /// Chacun part dans la direction prise quand le piège est parti, d'où qu'un autre
    /// l'ait envoyé depuis : deux impulsions s'additionnent.
    #[test]
    fn la_direction_se_prend_au_depart_du_piege() {
        let (sournois, repulsif) = (("Piège Sournois", c(4, 0)), ("Piège Répulsif", c(2, 0)));
        for pieges in [[sournois, repulsif], [repulsif, sournois]] {
            let (mut s, poses) = avec_pieges(c(3, -4), &[c(3, -3)], &pieges);
            jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(3, -3));
            assert_eq!(s.ennemi(0), Some(c(6, 0)), "{pieges:?}");
        }
    }

    /// Une marche s'arrête à la première case piégée. Le piège déplace le lanceur, sans le
    /// frapper.
    #[test]
    fn une_marche_s_arrete_au_piege() {
        let (mut s, poses) = avec_pieges(c(0, 0), &[c(3, 0)], &[("Piège Répulsif", c(2, 0))]);
        let suites = marcher(&mut s, &poses, &[c(1, 0), c(1, 1), c(1, 2)]);
        let deplacements: Vec<_> = suites.deplacements.iter().map(|d| (d.qui, d.de, d.cases.clone())).collect();
        assert_eq!(
            deplacements,
            vec![
                (Qui::Lanceur, c(0, 0), vec![c(1, 0)]),
                (Qui::Lanceur, c(1, 0), vec![c(0, 0), c(-1, 0)]),
                (Qui::Ennemi(0), c(3, 0), vec![c(4, 0), c(5, 0)]),
            ]
        );
        assert_eq!(frappes(&suites), vec![(c(2, 0), 0, (14, 17))]);
        // Ce que fait le piège vient après l'entrée dans sa zone.
        assert!(suites.pieges.iter().all(|(_, avant, _)| *avant > 0));
    }

    /// Une téléportation et un jet déclenchent la case d'arrivée ; porter, non.
    #[test]
    fn arriver_d_un_saut_declenche() {
        let (mut s, poses) = avec_pieges(c(0, 0), &[c(4, 0)], &[("Piège Fangeux", c(3, 0))]);
        let bond = jouer_sur(&mut s, &poses, &etapes(8, "Bond"), c(3, 0));
        assert_eq!((partis(&bond), frappes(&bond)), (vec![c(3, 0)], vec![]));

        let pieges = [("Piège Fangeux", c(0, 0)), ("Piège Fangeux", c(2, 0))];
        let (mut s, poses) = avec_pieges(c(3, 3), &[c(1, 0)], &pieges);
        s.placer(Qui::Lanceur, c(0, 0));
        assert!(jouer_sur(&mut s, &poses, &etapes(12, "Karcham"), c(1, 0)).pieges.is_empty());
        let jet = jouer_sur(&mut s, &poses, &etapes(12, "Chamrak"), c(2, 0));
        assert_eq!(frappes(&jet), vec![(c(2, 0), 0, (33, 37))]);
    }

    /// Le Piège Funeste gagne 20 dégâts de base par ennemi à une ou deux cases de lui ; le
    /// poison de l'Insidieux attend la fin du tour.
    #[test]
    fn un_piege_compte_ses_voisins_ou_empoisonne() {
        for (voisins, base) in [(&[][..], 28), (&[c(3, 1)], 48), (&[c(3, 1), c(4, 1)], 68), (&[c(3, 3)], 28)] {
            let (mut s, poses) = avec_pieges(c(0, 0), &[&[c(2, 0)], voisins].concat(), &[("Piège Funeste", c(3, 0))]);
            let suites = jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(2, 0));
            assert_eq!(frappes(&suites), vec![(c(3, 0), 0, (base, base + 4))], "{voisins:?}");
        }
        let (mut s, poses) = avec_pieges(c(0, 0), &[c(2, 0)], &[("Piège Insidieux", c(4, 1))]);
        let suites = jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(2, 0));
        let poisons = suites.pieges.iter().filter_map(|(_, _, e)| match e {
            Eclat::Frappe { coup, .. } => Some(coup.poison),
            _ => None,
        });
        assert_eq!(poisons.collect::<Vec<_>>(), vec![true, false]);
    }

    /// La Fosse Commune pose Pesanteur, un tour, à tous ceux de sa zone : plus personne
    /// n'échange sa place.
    #[test]
    fn un_piege_pose_un_etat() {
        let (mut s, poses) = avec_pieges(c(0, 0), &[c(2, 0), c(5, 1), c(6, 6)], &[("Fosse Commune", c(3, 0))]);
        jouer_sur(&mut s, &poses, &etapes(8, "Intimidation"), c(2, 0));
        let tenus = [Qui::Ennemi(0), Qui::Ennemi(1), Qui::Ennemi(2), Qui::Lanceur].map(|q| s.entraves(q));
        assert_eq!(tenus, [vec![(PESANTEUR, 1)], vec![], vec![], vec![]]);
        jouer(&mut s, 11, "Transposition", c(3, 0));
        assert_eq!(s.ennemi(0), Some(c(3, 0)));
        s.nouveau_tour();
        jouer(&mut s, 11, "Transposition", c(3, 0));
        assert_eq!(s.ennemi(0), Some(c(0, 0)));
    }

    /// Un piège ne prend pas pour siens les échanges du sort qui l'a fait partir, et ce sort
    /// garde les siens.
    #[test]
    fn chacun_lit_ses_echanges() {
        let partout = AreaDef { shape: 'a', size: None, ..etapes(4, "Piège Sournois")[0].zone.clone().unwrap() };
        let marquer = |state| MoveDef {
            kind: MoveKind::SetState { state, turns: 2 },
            mask: MaskDef { enemies: true, swapped: true, ..MaskDef::default() },
            zone: Some(partout.clone()),
            chance: None,
        };
        let piege = MoveDef {
            kind: MoveKind::Trap { source: 1, moves: vec![marquer(244)] },
            mask: MaskDef::default(),
            zone: None,
            chance: None,
        };
        let mut s = Scene::nouvelle(c(0, 0), &[c(3, 0)]);
        s.pieges_mut().push(Piege { source: 1, centre: c(0, 0) });
        let sort = [etapes(11, "Transposition"), vec![marquer(251)]].concat();
        let suites = jouer_sur(&mut s, &[piege], &sort, c(3, 0));
        assert_eq!((places(&s), partis(&suites)), ((c(3, 0), vec![c(0, 0)]), vec![c(0, 0)]));
        let porte = |etat| s.etats.contains_key(&(Qui::Ennemi(0), etat));
        assert_eq!((porte(244), porte(251)), (false, true));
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
