//! Un combat joué sur un plateau, geste par geste.
//!
//! Rien ne se garde d'un appel à l'autre : la page envoie ses gestes depuis le début,
//! rejoués à chaque fois. En annuler un, c'est ne plus l'envoyer.

use std::collections::{BTreeMap, VecDeque};

use dofus_engine::combat::{Butee, Combat, Coup, Ennemi, Origine, Porte, Refus, Reste, Vers};
use dofus_engine::{Build, Case, Depart, Scenario};
use dofus_grid::tir::Contraintes;
use dofus_ruleset::snapshot::CastRules;
use dofus_ruleset::{Adjust, AimDef, BaseBonus, Effect, LineDef, MoveDef, MoveKind, ResourceDef, Ruleset, SpellDef};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cartes::Plateau;
use crate::deplacement::{self, Contexte, Deplacement, Eclat, Piege, Qui, Reglage, Scene, Suites, PORTEUR};
use crate::grille::{a_plat, poussee_au_contact, refus_de_visee, visee_du_sort, zone_du_sort};
use crate::solve::{preparer, to_engine_build, Request};

mod suite;

pub use suite::{suite_json, DemandeDeSuite};

/// Un combat ne dure pas plus longtemps.
const DERNIER_TOUR: u8 = 99;

/// L'état « Souffrance 6+ » du Sacrieur : à la moitié de sa vie, ou moins.
const SOUFFRANCE_6: u32 = 5380;

#[derive(Debug, Deserialize)]
pub struct DemandeDeCombat {
    /// La requête de la Rotation ; son placement pose les pièces du départ.
    pub requete: Request,
    #[serde(default)]
    pub gestes: Vec<Geste>,
    /// Le sort pris en main : ses cases, et ce qu'il ferait sur chacune.
    #[serde(default)]
    pub en_main: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "geste", rename_all = "snake_case")]
pub enum Geste {
    /// Lance un sort sur une case. `facon` : le nom d'une de ses façons d'être lancé,
    /// quand la case n'en désigne pas une seule.
    Lancer {
        sort: String,
        case: (i16, i16),
        #[serde(default)]
        facon: Option<String>,
    },
    Marcher { case: (i16, i16) },
    FinDeTour,
    /// Pose à la main un ennemi, ou le lanceur.
    Placer {
        #[serde(default)]
        ennemi: Option<usize>,
        case: (i16, i16),
    },
    Retirer { ennemi: usize },
}

/// Un piège parti : le sort qui l'a posé, sa case, et combien de déplacements du geste
/// l'ont précédé.
struct Parti {
    sort: String,
    case: Case,
    apres: usize,
}

/// Ce qu'un geste a fait.
#[derive(Default)]
struct Fait {
    coups: Vec<Coup>,
    /// Combien d'entre eux viennent du sort lancé ; ceux des pièges partis suivent.
    du_sort: usize,
    deplacements: Vec<Deplacement>,
    pieges: Vec<Parti>,
    /// Une étape tirée au sort n'a pas été jouée.
    au_hasard: bool,
}

fn case_de((x, y): (i16, i16)) -> Case {
    Case::new(x, y)
}

fn paire(c: Case) -> [i16; 2] {
    [c.x, c.y]
}

/// Un refus du moteur, tel que la page le lit.
fn motif(r: &Refus) -> Value {
    match r {
        Refus::SortInconnu => json!({ "motif": "sort_inconnu" }),
        Refus::HorsDuTour => json!({ "motif": "hors_du_tour" }),
        Refus::Pa { cout, reste } => json!({ "motif": "pa", "cout": cout, "reste": reste }),
        Refus::ParTour(n) => json!({ "motif": "par_tour", "limite": n }),
        Refus::ParCible(n) => json!({ "motif": "par_cible", "limite": n }),
        Refus::Relance(n) => json!({ "motif": "relance", "tours": n }),
        Refus::EnAttente => json!({ "motif": "en_attente" }),
        Refus::Condition => json!({ "motif": "condition" }),
        Refus::CaseOccupee => json!({ "motif": "case_occupee" }),
        Refus::SansCible => json!({ "motif": "case_vide" }),
        Refus::Regles(texte) => json!({ "motif": "regles", "texte": texte }),
    }
}

/// Ce qu'un sort a changé aux PM, à la Portée ou à la visée du lanceur.
#[derive(Clone, Debug, Hash)]
struct EnCours {
    /// Le sort lancé, et celui qui porte l'effet.
    sort: String,
    source: u32,
    quoi: Adjust,
    /// Du premier au dernier tour, compris ; sans dernier, jusqu'à ce qu'un sort le retire.
    debut: u8,
    fin: Option<u8>,
}

/// La partie en cours : le moteur compte les dégâts, la scène tient les places.
struct Partie<'r> {
    regles: &'r Ruleset,
    plateau: Plateau,
    combat: Combat<'r>,
    scene: Scene,
    effets: Vec<EnCours>,
    souffrance: bool,
    /// La Portée et les PM du personnage, sans ce que les sorts et les états y changent.
    bonus_portee: i32,
    pm: u8,
    /// Les PM que le lanceur a dépensés ce tour, et au tour d'avant.
    pas: u8,
    pas_d_avant: u8,
    /// Les objets portés qui jouent sur ce qui est au contact.
    bottes: bool,
    crocobur: bool,
    /// Le compteur qui dit que le lanceur porte quelqu'un.
    porteur: Option<&'r str>,
    /// Les étapes du deck qui posent un piège, et le sort de chacune.
    pieges: Vec<MoveDef>,
    poseurs: Vec<&'r SpellDef>,
}

impl<'r> Partie<'r> {
    fn nouvelle(
        regles: &'r Ruleset,
        build: Build,
        scenario: Scenario,
        plateau: Plateau,
        lanceur: Case,
        cases: &[Case],
    ) -> Result<Partie<'r>, Value> {
        let illisible = |e: String| json!({ "motif": "regles", "texte": e });
        let pm = build.base_mp;
        let resistance = scenario.resistance;
        let vie = scenario.etats_declares.iter().find(|(id, _)| id == "vie_restante").map_or(100, |&(_, v)| v);
        let ennemis = cases.iter().map(|&case| Ennemi { case, resistance, present: true }).collect();
        let pose = |e: &&MoveDef| matches!(e.kind, MoveKind::Trap { .. });
        let (pieges, poseurs) = regles
            .spells
            .iter()
            .filter(|s| build.deck.contains(&s.id))
            .flat_map(|s| a_plat(&s.moves).into_iter().filter(pose).map(move |e| (e.clone(), s)))
            .unzip();
        Ok(Partie {
            regles,
            plateau,
            combat: Combat::new(regles, build, scenario, lanceur, ennemis).map_err(|e| illisible(e.to_string()))?,
            scene: Scene::nouvelle(lanceur, cases),
            effets: Vec::new(),
            souffrance: vie <= 50,
            bonus_portee: 0,
            pm,
            pas: 0,
            pas_d_avant: 0,
            bottes: false,
            crocobur: false,
            porteur: regles.resources.iter().find(|r| r.game_states.contains(&PORTEUR)).map(|r| r.id.as_str()),
            pieges,
            poseurs,
        })
    }

    // -- où chacun se tient ----------------------------------------------------

    /// Les cases des ennemis qu'un sort peut viser : ni retirés, ni portés.
    fn corps(&self) -> Vec<Case> {
        let porte = self.scene.porte();
        (0..self.combat.ennemis().len()).filter(|&e| porte != Some(e)).filter_map(|e| self.scene.ennemi(e)).collect()
    }

    /// Les ennemis à une case du lanceur.
    fn au_contact(&self) -> Vec<usize> {
        let porte = self.scene.porte();
        (0..self.combat.ennemis().len())
            .filter(|&e| porte != Some(e))
            .filter(|&e| self.scene.ennemi(e).is_some_and(|c| c.distance(self.scene.lanceur()) == 1))
            .collect()
    }

    /// Met le moteur aux places de la scène, et les compteurs qui les lisent.
    fn suivre_la_scene(&mut self) {
        self.combat.placer_le_lanceur(self.scene.lanceur());
        for e in 0..self.combat.ennemis().len() {
            if let Some(c) = self.scene.ennemi(e) {
                self.combat.placer(e, c);
            }
        }
        self.combat.porter(self.scene.porte());
        if let Some(porteur) = self.porteur {
            self.combat.donner(porteur, u8::from(self.scene.porte().is_some()));
        }
        let contacts = u8::try_from(self.au_contact().len()).unwrap_or(u8::MAX);
        self.combat.donner("ennemis_au_contact", contacts);
        self.combat.compter_les_pm(self.pm_du_tour(), self.pas);
        let pas = self.pas.saturating_add(self.pas_d_avant);
        for compteur in ["garde_champetre", "objet_menalt"] {
            self.combat.donner(compteur, pas);
        }
    }

    /// Un état que les règles suivent, `None` quand seule la scène peut le tenir.
    fn etat(&self, qui: Qui, etat: u32) -> Option<bool> {
        match qui {
            Qui::Lanceur if etat == SOUFFRANCE_6 => Some(self.souffrance),
            Qui::Lanceur => self.combat.le_lanceur_porte(etat),
            Qui::Ennemi(e) => self.combat.l_ennemi_porte(e, etat),
        }
    }

    /// Porte-t-il cet état du jeu ?
    fn tient(&self, qui: Qui, etat: u32) -> bool {
        let suivi = |qui: Qui, etat: u32| self.etat(qui, etat);
        self.scene.tient(qui, etat, &Contexte { plateau: &self.plateau, etat: &suivi, aura: None, pieges: &[] })
    }

    /// Joue sur une copie de la scène.
    fn sur_une_copie(&self, jouer: impl FnOnce(&mut Scene, &Contexte) -> Suites) -> (Scene, Suites) {
        let etat = |qui: Qui, etat: u32| self.etat(qui, etat);
        let aura = self.combat.aura().map(|rayon| (self.combat.centre_de_l_aura(), rayon));
        let mut apres = self.scene.clone();
        let suites = jouer(&mut apres, &Contexte { plateau: &self.plateau, etat: &etat, aura, pieges: &self.pieges });
        (apres, suites)
    }

    /// Joue des étapes sur une copie de la scène.
    fn deplacer(&self, etapes: &[MoveDef], visee: Case) -> (Scene, Suites) {
        self.sur_une_copie(|scene, ctx| scene.jouer(etapes, visee, ctx))
    }

    /// Prend les places où un geste laisse chacun, puis joue les pièges qu'il a fait
    /// partir, dans l'ordre.
    fn suivre(&mut self, apres: Scene, suites: Suites, fait: &mut Fait) -> Result<(), Refus> {
        self.scene = apres;
        fait.deplacements = suites.deplacements;
        fait.au_hasard = suites.au_hasard;
        let mut partis = 0;
        for (piege, avant, eclat) in suites.pieges {
            let Some(sort) = self.poseur(piege) else { continue };
            match eclat {
                Eclat::Part => {
                    partis += 1;
                    fait.pieges.push(Parti { sort: sort.id.clone(), case: piege.centre, apres: avant });
                }
                Eclat::Frappe { ennemi, coup, case, lanceur } => {
                    if !coup.poison {
                        self.combat.placer_le_lanceur(lanceur);
                        self.combat.placer(ennemi, case);
                        fait.coups.extend(self.combat.pieger(&sort.id, coup.element, coup.jets, ennemi)?);
                    }
                    for e in &sort.trap_effects {
                        if let Effect::Gain { resource, amount, .. } = e {
                            self.combat.poser(ennemi, resource, *amount);
                        }
                    }
                }
                Eclat::Bute(butee) => fait.coups.extend(self.percuter(&sort.id, &blesses(&butee).collect::<Vec<_>>())?),
            }
        }
        self.combat.compter_les_pieges(partis)?;
        self.suivre_la_scene();
        Ok(())
    }

    /// Le sort qui a posé ce piège.
    fn poseur(&self, piege: Piege) -> Option<&'r SpellDef> {
        let est_lui = |e: &MoveDef| matches!(e.kind, MoveKind::Trap { source, .. } if source == piege.source);
        self.pieges.iter().position(est_lui).map(|i| self.poseurs[i])
    }

    /// Les dommages de poussées qu'aucun lancer ne fait et que des obstacles arrêtent, et
    /// ce que les Dofus portés en tirent.
    fn percuter(&mut self, source: &str, butees: &[Butee]) -> Result<Vec<Coup>, Refus> {
        let coups = self.combat.pousser(source, butees)?;
        if !butees.is_empty() {
            self.combat.donner("eternel_cauchemar", 1);
            // Déclarée, l'entrave ne laisse à l'Œil que la poussée à attendre.
            if self.regles.resource("bouclier_bontarien").is_none() {
                self.combat.donner("oeil_du_cauchemar", 1);
            }
        }
        Ok(coups)
    }

    // -- PM, Portée et visée ---------------------------------------------------

    /// Garde ce qu'un sort vient de changer, et retire ce qu'il dissipe.
    fn regler(&mut self, sort: &str, reglages: Vec<Reglage>) {
        let tour = self.combat.tour();
        for r in reglages {
            let a = match r {
                Reglage::Retire(source) => {
                    self.effets.retain(|e| e.source != source);
                    continue;
                }
                Reglage::Pose(a) => a,
            };
            let debut = tour.saturating_add(a.delay);
            let pareil = |e: &EnCours| e.source == a.source && e.quoi == a.what;
            // Au-delà de ce qui se cumule, le plus ancien laisse sa place.
            if a.stack > 0 && self.effets.iter().filter(|e| pareil(e)).count() >= usize::from(a.stack) {
                if let Some(ancien) = self.effets.iter().position(pareil) {
                    self.effets.remove(ancien);
                }
            }
            let fin = u8::try_from(a.turns).ok().map(|n| debut.saturating_add(n.saturating_sub(1)));
            self.effets.push(EnCours { sort: sort.to_string(), source: a.source, quoi: a.what, debut, fin });
        }
    }

    /// Ce qui vaut pour le tour en cours, dans l'ordre où des sorts l'ont posé.
    fn en_cours(&self) -> impl Iterator<Item = &Adjust> {
        let tour = self.combat.tour();
        self.effets.iter().filter(move |e| e.debut <= tour && e.fin.is_none_or(|f| tour <= f)).map(|e| &e.quoi)
    }

    /// Les PM du tour, ceux qu'il a déjà dépensés compris.
    fn pm_du_tour(&self) -> u8 {
        let par_les_sorts = self.en_cours().map(|q| if let Adjust::Mp(n) = q { *n } else { 0 });
        let total = i32::from(self.pm) + self.combat.pm_des_etats() + par_les_sorts.sum::<i32>();
        u8::try_from(total.max(0)).unwrap_or(u8::MAX)
    }

    fn pm_restants(&self) -> u8 {
        self.pm_du_tour().saturating_sub(self.pas)
    }

    /// Comment ce sort se vise en ce moment : sa portée, et ses règles de lancement.
    fn visee(&self, def: &SpellDef) -> (Option<Contraintes>, CastRules) {
        let par_les_etats = def.aim_while.iter().filter(|a| self.tient(Qui::Lanceur, a.state) == a.held);
        let concerne = |sorts: &[u32]| sorts.iter().any(|&s| s == 0 || Some(s) == def.dofusdb_id);
        let par_les_sorts = self.en_cours().filter_map(|q| match q {
            Adjust::Aim { spells, aim } if concerne(spells) => Some(*aim),
            _ => None,
        });
        let effets: Vec<AimDef> = par_les_etats.map(|a| a.aim).chain(par_les_sorts).collect();
        let portee: i32 = self.en_cours().map(|q| if let Adjust::Range(n) = q { *n } else { 0 }).sum();
        visee_du_sort(def, self.bonus_portee + portee, &effets)
    }

    /// De quoi lire les pièges au sol.
    fn au_sol(&self) -> Contexte<'_> {
        Contexte { plateau: &self.plateau, etat: &|_, _| None, aura: None, pieges: &self.pieges }
    }

    /// Où le lanceur peut marcher avec les PM qui lui restent, et par où. Un piège
    /// l'arrête : on y entre, on ne le traverse pas.
    fn marche(&self) -> BTreeMap<Case, Vec<Case>> {
        let depart = self.scene.lanceur();
        let reste = usize::from(self.pm_restants());
        let mut chemins: BTreeMap<Case, Vec<Case>> = BTreeMap::new();
        let mut file = VecDeque::from([(depart, Vec::new())]);
        let au_sol = self.au_sol();
        while let Some((ici, chemin)) = file.pop_front() {
            if chemin.len() == reste || (ici != depart && self.scene.piegee(ici, &au_sol)) {
                continue;
            }
            for (dx, dy) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                let c = Case::new(ici.x + dx, ici.y + dy);
                if c == depart || chemins.contains_key(&c) || !self.scene.libre(&self.plateau, c) {
                    continue;
                }
                let mut suite = chemin.clone();
                suite.push(c);
                chemins.insert(c, suite.clone());
                file.push_back((c, suite));
            }
        }
        chemins
    }

    fn marcher(&mut self, chemin: &[Case]) -> Result<Fait, Refus> {
        let (apres, suites) = self.sur_une_copie(|scene, ctx| scene.marcher(chemin, ctx));
        self.traverser(chemin);
        let mut fait = Fait::default();
        self.suivre(apres, suites, &mut fait)?;
        Ok(fait)
    }

    /// Compte ces pas ; un glyphe donne à qui le traverse.
    fn traverser(&mut self, chemin: &[Case]) {
        self.pas += u8::try_from(chemin.len()).unwrap_or(u8::MAX);
        for &case in chemin {
            self.combat.placer_le_lanceur(case);
        }
    }

    // -- lancer ----------------------------------------------------------------

    /// Les façons de lancer ce sort que cette case désigne : sur soi quand il en a
    /// une, les autres ailleurs.
    fn facons(&self, sort: &str, visee: Case) -> Vec<&SpellDef> {
        let sur_soi = self.combat.sorts().iter().any(|s| s.id == sort && s.on_self);
        let ici = visee == self.scene.lanceur();
        self.combat.sorts().iter().filter(|s| s.id == sort && (!sur_soi || s.on_self == ici)).collect()
    }

    /// Pourquoi ce sort ne part pas sur cette case. `corps` : voir [`Partie::corps`].
    fn refus(&self, def: &SpellDef, visee: Case, corps: &[Case]) -> Option<Value> {
        let (contraintes, regles) = self.visee(def);
        let v = refus_de_visee(regles, contraintes, &self.plateau, self.scene.lanceur(), visee, corps);
        if !v.is_null() {
            return Some(v);
        }
        if regles.needs_free_trap_cell && self.scene.pieges().iter().any(|p| p.centre == visee) {
            return Some(json!({ "motif": "case_piegee" }));
        }
        self.retient(def, visee).map(|r| motif(&r))
    }

    /// Ce qui retient ce sort sur cette case, où qu'elle soit.
    fn retient(&self, def: &SpellDef, visee: Case) -> Option<Refus> {
        self.combat.permis(&def.name.fr, visee).err().or_else(|| (!self.condition(def)).then_some(Refus::Condition))
    }

    /// La condition du sort tient-elle, avec les états que seule la scène suit ?
    fn condition(&self, def: &SpellDef) -> bool {
        def.cast_criterion.as_ref().is_none_or(|c| c.tient(&|etat| self.tient(Qui::Lanceur, etat)))
    }

    /// Les noms des façons de lancer ce sort qui partent sur cette case, ou pourquoi
    /// aucune ne part.
    fn permises(&self, sort: &str, visee: Case, corps: &[Case]) -> Result<Vec<String>, Value> {
        let mut noms = Vec::new();
        let mut premier = None;
        for def in self.facons(sort, visee) {
            match self.refus(def, visee, corps) {
                None => noms.push(def.name.fr.clone()),
                Some(r) => {
                    premier.get_or_insert(r);
                }
            }
        }
        if noms.is_empty() {
            Err(premier.unwrap_or_else(|| motif(&Refus::SortInconnu)))
        } else {
            Ok(noms)
        }
    }

    /// Lance le sort de ce nom. Les dégâts se comptent sur les places d'avant ses
    /// déplacements, sauf ceux de l'ennemi qu'il jette : il est déjà sur la case visée.
    fn lancer(&mut self, nom: &str, visee: Case) -> Result<(u8, Fait), Value> {
        let Some(def) = self.combat.sorts().iter().find(|s| s.name.fr == nom) else {
            return Err(motif(&Refus::SortInconnu));
        };
        let sort = def.id.clone();
        let (apres, mut suites) = self.deplacer(&def.moves, visee);
        let jette = self.jete(def);
        if let Some(e) = jette {
            self.combat.porter(None);
            self.combat.placer(e, visee);
        }
        let vers = Vers { visee, arrivee: suites.arrivee };
        let mut bilan = match self.combat.lancer(nom, vers, &butees(&suites)) {
            Ok(b) => b,
            Err(r) => {
                self.suivre_la_scene();
                return Err(motif(&r));
            }
        };
        // Les coups du sort, puis ce qu'ils entraînent.
        bilan.coups.sort_by_key(|c| c.origine != Origine::Lancer);
        self.regler(&sort, std::mem::take(&mut suites.reglages));
        let mut fait = Fait { du_sort: bilan.coups.len(), coups: bilan.coups, ..Default::default() };
        self.suivre(apres, suites, &mut fait).map_err(|r| motif(&r))?;
        Ok((bilan.cout, fait))
    }

    /// L'ennemi porté, si ce sort le jette en frappant.
    fn jete(&self, def: &SpellDef) -> Option<usize> {
        self.scene.porte().filter(|_| frappe_en_jetant(def))
    }

    // -- le tour ---------------------------------------------------------------

    fn ouvrir(&mut self) -> Result<Fait, Refus> {
        let mut fait = Fait { coups: self.combat.debut_de_tour()?, ..Default::default() };
        let tour = self.combat.tour();
        self.effets.retain(|e| e.fin.is_none_or(|f| tour <= f));
        self.pas = 0;
        self.suivre_la_scene();
        self.botter(&mut fait)?;
        Ok(fait)
    }

    /// La fin de ce tour, puis le début du suivant.
    fn finir(&mut self) -> Result<(Fait, Fait), Refus> {
        let mut fin = Fait::default();
        if self.crocobur {
            let contacts: Vec<(usize, u32)> = self.au_contact().into_iter().map(|e| (e, 100)).collect();
            let ligne: LineDef = serde_json::from_value(crate::effets_d_objets::vol_du_crocobur())
                .map_err(|e| Refus::Regles(e.to_string()))?;
            fin.coups = self.combat.frapper_hors_sort("objet_crocobur", &[ligne], None, &contacts)?;
        }
        self.botter(&mut fin)?;
        self.combat.fin_de_tour()?;
        self.scene.nouveau_tour();
        self.pas_d_avant = self.pas;
        Ok((fin, self.ouvrir()?))
    }

    /// Les Bottes du Cul Botté repoussent de deux cases les ennemis au contact.
    fn botter(&mut self, fait: &mut Fait) -> Result<(), Refus> {
        if !self.bottes {
            return Ok(());
        }
        let (apres, suites) = self.deplacer(&[poussee_au_contact(2)], self.scene.lanceur());
        fait.coups.extend(self.percuter("objet_cul_botte", &butees(&suites))?);
        self.suivre(apres, suites, fait)
    }

    /// Joue un geste, ou dit pourquoi il ne se fait pas.
    fn jouer(&mut self, geste: &Geste) -> Result<Value, Value> {
        let tour = self.combat.tour();
        match geste {
            Geste::Lancer { sort, case, facon } => {
                let visee = case_de(*case);
                let noms = self.permises(sort, visee, &self.corps())?;
                let nom = match facon {
                    Some(f) => noms.into_iter().find(|n| n == f).ok_or_else(|| motif(&Refus::Condition))?,
                    None => noms.into_iter().next().unwrap_or_default(),
                };
                let (cout, fait) = self.lancer(&nom, visee)?;
                let mut j = fait_json(&fait);
                j["geste"] = json!("lancer");
                j["tour"] = json!(tour);
                j["sort"] = json!(sort);
                j["nom"] = json!(nom);
                j["case"] = json!(paire(visee));
                j["cout"] = json!(cout);
                Ok(j)
            }
            Geste::Marcher { case } => {
                let vers = case_de(*case);
                let Some(chemin) = self.marche().remove(&vers) else {
                    return Err(json!({ "motif": "hors_de_marche", "reste": self.pm_restants() }));
                };
                let fait = self.marcher(&chemin).map_err(|r| motif(&r))?;
                let mut j = fait_json(&fait);
                j["geste"] = json!("marcher");
                j["tour"] = json!(tour);
                j["cout"] = json!(chemin.len());
                Ok(j)
            }
            Geste::FinDeTour => {
                if tour >= DERNIER_TOUR {
                    return Err(json!({ "motif": "dernier_tour", "limite": DERNIER_TOUR }));
                }
                let (fin, debut) = self.finir().map_err(|r| motif(&r))?;
                let mut j = fait_json(&fin);
                j["geste"] = json!("fin_de_tour");
                j["tour"] = json!(tour);
                j["debut"] = fait_json(&debut);
                Ok(j)
            }
            Geste::Placer { ennemi, case } => {
                let vers = case_de(*case);
                let qui = ennemi.map_or(Qui::Lanceur, Qui::Ennemi);
                let ici = match qui {
                    Qui::Lanceur => Some(self.scene.lanceur()),
                    Qui::Ennemi(e) => Some(self.scene.ennemi(e).ok_or_else(|| json!({ "motif": "ennemi_inconnu" }))?),
                };
                if !self.plateau.est_sol(vers) {
                    return Err(json!({ "motif": "hors_sol" }));
                }
                if ici != Some(vers) && !self.scene.libre(&self.plateau, vers) {
                    return Err(json!({ "motif": "case_occupee" }));
                }
                self.scene.placer(qui, vers);
                self.suivre_la_scene();
                Ok(json!({ "geste": "placer", "tour": tour, "ennemi": ennemi, "case": paire(vers) }))
            }
            Geste::Retirer { ennemi } => {
                if self.scene.ennemi(*ennemi).is_none() {
                    return Err(json!({ "motif": "ennemi_inconnu" }));
                }
                self.scene.retirer(*ennemi);
                self.combat.retirer(*ennemi);
                self.suivre_la_scene();
                Ok(json!({ "geste": "retirer", "tour": tour, "ennemi": ennemi }))
            }
        }
    }

    // -- ce que la page montre -------------------------------------------------

    /// Pourquoi un sort est grisé dans la barre : ce qui le retient partout, jamais la
    /// place de chacun.
    fn grise(&self, sort: &str, vide: Option<Case>) -> Option<Value> {
        let mut retenu: Option<(u8, Refus)> = None;
        let essais: Vec<Case> = self.corps().into_iter().chain([self.scene.lanceur()]).chain(vide).collect();
        for def in self.combat.sorts().iter().filter(|s| s.id == sort) {
            for &c in &essais {
                let refus = self.retient(def, c)?;
                let rang = match refus {
                    Refus::Relance(_) => 0,
                    Refus::ParTour(_) => 1,
                    Refus::Pa { .. } => 2,
                    Refus::EnAttente => 3,
                    Refus::ParCible(_) => 4,
                    _ => 5,
                };
                if retenu.as_ref().is_none_or(|(r, _)| rang < *r) {
                    retenu = Some((rang, refus));
                }
            }
        }
        retenu.map(|(_, r)| motif(&r))
    }

    /// Les combinaisons des Mains que le lanceur a jouées, tant qu'elles comptent.
    fn mains_json(&self, qui: Qui) -> Vec<Value> {
        let Some(main) = self.regles.hand.as_ref().filter(|_| qui == Qui::Lanceur) else { return Vec::new() };
        let d_une = |(id, tours): (String, u8)| {
            let nom = &main.combination(&id)?.name.fr;
            Some(json!({ "id": id, "nom": nom, "valeur": null, "tours": tours, "dofusdb_id": null, "icone_objet": null }))
        };
        self.combat.mains_jouees().into_iter().filter_map(d_une).collect()
    }

    /// Les états de la scène qui retiennent cette pièce.
    fn entraves_json(&self, qui: Qui) -> Vec<Value> {
        let d_une = |(etat, tours): (u32, i32)| {
            json!({
                "id": format!("etat_{etat}"),
                "nom": crate::effets_secondaires::etat(etat).map(|(nom, _)| nom),
                "valeur": null,
                "tours": (tours > 0).then_some(tours - 1),
                "dofusdb_id": null,
                "icone_objet": null,
            })
        };
        self.scene.entraves(qui).into_iter().map(d_une).collect()
    }

    /// Ce que des sorts ont changé aux PM, à la Portée et à la visée, un par lancer
    /// encore en cours ou qui attend son tour.
    fn effets_json(&self) -> Vec<Value> {
        let tour = self.combat.tour();
        let mut lus: Vec<(&EnCours, i32, i32, bool)> = Vec::new();
        for e in &self.effets {
            let i = lus.iter().position(|(x, ..)| (&x.sort, x.debut, x.fin) == (&e.sort, e.debut, e.fin));
            let i = i.unwrap_or_else(|| {
                lus.push((e, 0, 0, false));
                lus.len() - 1
            });
            match &e.quoi {
                Adjust::Mp(n) => lus[i].1 += n,
                Adjust::Range(n) => lus[i].2 += n,
                Adjust::Aim { .. } => lus[i].3 = true,
            }
        }
        lus.into_iter()
            .map(|(e, pm, portee, visee)| {
                let sort = self.regles.spells.iter().find(|s| s.id == e.sort);
                json!({
                    "sort": e.sort,
                    "nom": sort.map(|s| &s.name.fr),
                    "dofusdb_id": sort.and_then(|s| s.dofusdb_id),
                    "pm": pm,
                    "portee": portee,
                    "visee": visee,
                    "attente": e.debut.saturating_sub(tour),
                    "tours": e.fin.map(|f| f.saturating_sub(tour)),
                })
            })
            .collect()
    }

    /// Les pièges au sol, dans l'ordre où ils ont été posés, et les cases où marcher les
    /// fait partir.
    fn pieges_json(&self) -> Vec<Value> {
        let (au_sol, sol) = (self.au_sol(), self.plateau.sol());
        let un = |&p: &Piege| {
            let sort = self.poseur(p);
            json!({
                "sort": sort.map(|s| &s.id),
                "nom": sort.map(|s| &s.name.fr),
                "dofusdb_id": sort.and_then(|s| s.dofusdb_id),
                "case": paire(p.centre),
                "zone": sol.iter().filter(|&&c| au_sol.couvre(p, c)).map(|&c| paire(c)).collect::<Vec<_>>(),
            })
        };
        self.scene.pieges().iter().map(un).collect()
    }

    /// Les glyphes au sol, et les frappes différées qu'y laissent des sorts.
    fn sol_json(&self) -> Vec<Value> {
        let un = |r: Reste| {
            let sort = self.regles.spells.iter().find(|s| s.id == r.source);
            json!({
                "sort": r.source,
                "nom": sort.map(|s| &s.name.fr),
                "dofusdb_id": sort.and_then(|s| s.dofusdb_id),
                "case": paire(r.case),
                "zone": r.zone.iter().filter(|&&c| self.plateau.est_sol(c)).map(|&c| paire(c)).collect::<Vec<_>>(),
                "differe": r.differe,
                "tours": r.tours,
            })
        };
        self.combat.restes().into_iter().map(un).collect()
    }

    /// Les cases du sort pris en main, et ce qu'il ferait sur chacune.
    fn en_main(&mut self, sort: &str) -> Value {
        let (mut a_portee, mut masquees) = (Vec::new(), Vec::new());
        let (mut vises, mut refuses) = (serde_json::Map::new(), serde_json::Map::new());
        let corps = self.corps();
        for case in self.plateau.sol() {
            let cle = format!("{},{}", case.x, case.y);
            match self.permises(sort, case, &corps) {
                Ok(noms) => {
                    a_portee.push(paire(case));
                    vises.insert(cle, self.essayer(&noms, case));
                }
                Err(r) => match r["motif"].as_str() {
                    Some("hors_vue") => masquees.push(paire(case)),
                    Some("trop_pres" | "trop_loin" | "hors_axe" | "hors_sol") => {}
                    _ => {
                        a_portee.push(paire(case));
                        refuses.insert(cle, r);
                    }
                },
            }
        }
        json!({ "sort": sort, "a_portee": a_portee, "masquees": masquees, "vises": vises, "refuses": refuses })
    }

    /// Ce que le premier de ces noms ferait sur cette case, sans rien garder.
    fn essayer(&mut self, noms: &[String], visee: Case) -> Value {
        let zone: Vec<[i16; 2]> = self
            .combat
            .sorts()
            .iter()
            .find(|s| s.name.fr == noms[0])
            .map(|s| {
                let arrivee = self.deplacer(&s.moves, visee).1.arrivee;
                zone_du_sort(self.regles, s, Depart { lanceur: self.scene.lanceur(), visee, arrivee })
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|&c| self.plateau.est_sol(c))
            .map(paire)
            .collect();
        let (moment, scene, effets) = (self.combat.moment(), self.scene.clone(), self.effets.clone());
        let fait = self.lancer(&noms[0], visee);
        self.combat.revenir(&moment);
        self.scene = scene;
        self.effets = effets;
        let mut j = match fait {
            Ok((_, fait)) => {
                let mut par_ennemi: BTreeMap<usize, (f64, (i64, i64))> = BTreeMap::new();
                for c in &fait.coups {
                    let t = par_ennemi.entry(c.ennemi).or_default();
                    t.0 += c.degats.as_f64();
                    t.1 = (t.1 .0 + c.normal.0, t.1 .1 + c.normal.1);
                }
                json!({
                    "degats": par_ennemi
                        .into_iter()
                        .map(|(e, (d, (a, b)))| json!({ "ennemi": e, "degats": d, "normal": [a, b] }))
                        .collect::<Vec<_>>(),
                    "deplacements": fait.deplacements.iter().map(deplacement_json).collect::<Vec<_>>(),
                    "pieges": fait.pieges.iter().map(parti_json).collect::<Vec<_>>(),
                })
            }
            Err(r) => json!({ "refus": r }),
        };
        j["zone"] = json!(zone);
        if noms.len() > 1 {
            j["facons"] = json!(noms);
        }
        j
    }
}

fn frappe_en_jetant(def: &SpellDef) -> bool {
    !def.lines.is_empty() && def.moves.iter().any(|m| m.kind == MoveKind::Throw)
}

/// Les ennemis qu'une poussée blesse.
fn blesses(b: &deplacement::Butee) -> impl Iterator<Item = Butee> + '_ {
    b.blesses().map(|(ennemi, rang)| Butee { ennemi, cases: b.cases, rang })
}

/// Ceux que blessent les poussées d'un sort.
fn butees(suites: &Suites) -> Vec<Butee> {
    suites.butees.iter().flat_map(blesses).collect()
}

fn coup_json(c: &Coup) -> Value {
    json!({
        "ennemi": c.ennemi,
        "source": c.source,
        "origine": match c.origine {
            Origine::Lancer => "lancer",
            Origine::Poussee => "poussee",
            Origine::Etat => "etat",
            Origine::Differe => "differe",
            Origine::Piege => "piege",
        },
        "degats": c.degats.as_f64(),
        "normal": [c.normal.0, c.normal.1],
        "critique": c.critique.map(|(a, b)| [a, b]),
    })
}

fn deplacement_json(d: &Deplacement) -> Value {
    json!({
        "ennemi": match d.qui {
            Qui::Lanceur => None,
            Qui::Ennemi(e) => Some(e),
        },
        "de": paire(d.de),
        "cases": d.cases.iter().map(|&c| paire(c)).collect::<Vec<_>>(),
        "saut": d.saut,
    })
}

fn parti_json(p: &Parti) -> Value {
    json!({ "sort": p.sort, "case": paire(p.case), "apres": p.apres })
}

fn fait_json(f: &Fait) -> Value {
    json!({
        "coups": f.coups.iter().map(coup_json).collect::<Vec<_>>(),
        "deplacements": f.deplacements.iter().map(deplacement_json).collect::<Vec<_>>(),
        "pieges": f.pieges.iter().map(parti_json).collect::<Vec<_>>(),
        "au_hasard": f.au_hasard,
    })
}

/// Un compteur tel que le joueur le connaît.
struct Etiquette<'a> {
    nom: String,
    /// Le sort dont il prend l'icône, ou l'objet.
    sort: Option<&'a SpellDef>,
    objet: Option<u32>,
    /// Sa valeur est un nombre de cumuls.
    cumuls: bool,
}

/// Les compteurs que les Dofus portés ajoutent aux règles, et l'objet de chacun.
const DES_DOFUS: &[(&str, &str, u32)] = &[
    ("garde_champetre", "Garde Champêtre", 29136),
    ("eternel_cauchemar", "Éternel Cauchemar", 26066),
    ("oeil_du_cauchemar", "Œil du Cauchemar", 26066),
];

/// Ce que plusieurs sorts donnent : les Combinaisons Élémentaires, et les cartes tirées au
/// hasard.
const DE_PLUSIEURS_SORTS: &[(&str, &str)] = &[
    ("comb_eruption", "Éruption"),
    ("comb_enlisement", "Enlisement"),
    ("comb_carbonisation", "Carbonisation"),
    ("comb_ebullition", "Ébullition"),
    ("comb_cristallisation", "Cristallisation"),
    ("comb_assechement", "Assèchement"),
    ("eruption", "Éruption"),
    ("cartes_aleatoires", "Cartes au hasard"),
];

/// Ce qui ne sert qu'au calcul : le code d'une rune, que ses états nomment, et le
/// nombre de bombes supposées à portée.
const INTERNES: &[&str] = &["rune", "derniere_rune", "bombes_en_portee"];

/// Une ligne de ce sort lit-elle ce compteur ?
fn lit(sort: &SpellDef, compteur: &str) -> bool {
    sort.lines.iter().any(|l| {
        l.repeats_per.iter().any(|r| r == compteur)
            || l.base_bonus.iter().any(|b| match b {
                BaseBonus::Steps { resource, .. }
                | BaseBonus::PerResource { resource, .. }
                | BaseBonus::PerResourceGated { resource, .. }
                | BaseBonus::PerTargetWhile { resource, .. }
                | BaseBonus::WhileResource { resource, .. } => resource == compteur,
                _ => false,
            })
    })
}

/// Ce compteur, puis ceux dont il a pris la valeur aux tours précédents.
fn lignee<'a>(r: &'a ResourceDef, regles: &'a Ruleset) -> impl Iterator<Item = &'a str> {
    let avant = |id: &&str| {
        let precedent = regles.resources.iter().find(|x| x.shifts_into.as_deref() == Some(*id));
        precedent.map(|x| x.id.as_str())
    };
    std::iter::successors(Some(r.id.as_str()), avant).take(regles.resources.len())
}

/// Le seul élément d'une suite, s'il est seul.
fn seul<T>(mut suite: impl Iterator<Item = T>) -> Option<T> {
    suite.next().filter(|_| suite.next().is_none())
}

/// Ce que ce compteur, à cette valeur, montre au joueur : son nom, celui de l'état du
/// jeu qu'il suit, ou celui du sort qui le donne ou qu'il renforce. `None` pour ce qui ne
/// sert qu'au calcul ou n'agit sur rien. `deck` : les sorts lancés dans ce combat.
fn etiquette<'a>(r: &ResourceDef, valeur: u8, regles: &'a Ruleset, deck: &[&'a SpellDef]) -> Option<Etiquette<'a>> {
    if INTERNES.contains(&r.id.as_str()) || (r.default > 0 && valeur == r.default) {
        return None;
    }
    let points = |i: usize| [&r.pa_par_valeur, &r.pm_par_valeur].iter().any(|p| p.get(i).is_some_and(|&n| n != 0));
    let au_rang = |i: usize| r.paliers.get(i).is_some_and(|p| !p.is_empty()) || points(i);
    let porte = |nom: &str, objet, cumuls| Some(Etiquette { nom: nom.to_string(), sort: None, objet: Some(objet), cumuls });
    if let Some((_, nom, objet)) = DES_DOFUS.iter().find(|(id, _, _)| *id == r.id) {
        return porte(nom, *objet, r.max > 1);
    }
    if let Some((nom, objet)) = crate::effets_d_objets::objet_du_compteur(&r.id) {
        let rang = r.gain_per_turn.is_some();
        let agit = if rang { au_rang(usize::from(valeur).saturating_sub(1)) } else { !r.modifies_damage.is_empty() };
        return porte(nom, objet, !rang).filter(|_| agit);
    }

    let sorts = &regles.spells;
    let du_sort = |s: &'a SpellDef| Etiquette { nom: s.name.fr.clone(), sort: Some(s), objet: None, cumuls: true };
    let par_son_id = |id: &str| sorts.iter().find(|s| s.id == id);
    if let Some(s) = r.id.strip_prefix("invocation_").and_then(par_son_id) {
        return Some(du_sort(s));
    }
    let rang = usize::from(valeur).saturating_sub(1);
    let palier = ["I", "II", "III"].get(rang).copied().unwrap_or_default();
    if let Some(s) = r.id.strip_prefix("tourelle_").and_then(par_son_id) {
        return Some(Etiquette { nom: format!("{}, Évolution {palier}", s.name.fr), cumuls: false, ..du_sort(s) });
    }
    // Ce que donne l'attaque d'une invocation, ou une tourelle au palier où elle a joué.
    if let Some(s) = r.id.strip_prefix("don_").and_then(par_son_id) {
        let nom = r.name.as_ref().map_or_else(|| format!("{} {palier}", s.name.fr), |n| n.fr.clone());
        return Some(Etiquette { nom, cumuls: false, ..du_sort(s) }).filter(|_| r.name.is_some() || au_rang(rang));
    }
    // Les pièges partis qui renforcent un sort.
    if let Some(s) = r.id.strip_prefix("pieges_").and_then(par_son_id) {
        return Some(du_sort(s)).filter(|_| deck.iter().any(|d| d.id == s.id));
    }

    // Ce qu'un autre compteur a pris à un tour précédent garde son nom.
    let lignee: Vec<&str> = lignee(r, regles).collect();
    let gagne = |e: &Effect| {
        let sien = |id: &str| lignee.contains(&id);
        matches!(e, Effect::Gain { resource, .. } | Effect::Toggle { resource } | Effect::ScheduleGain { resource, .. } if sien(resource))
    };
    let donne = |s: &SpellDef| {
        let effets = || s.effects.iter().chain(&s.trap_effects).chain(s.modes.iter().flat_map(|m| &m.effects));
        // Un état qu'il pose le donne au premier coup, ou à chacun.
        let poses = effets().flat_map(Effect::resources).filter_map(|id| regles.resource(id));
        effets().any(gagne) || poses.flat_map(|p| &p.when_hit).flat_map(|w| &w.effects).any(gagne)
    };
    let lu = |s: &SpellDef| s.alternatives().iter().any(|a| lit(a, &r.id));
    // Ce que la fin d'un autre compteur pose, aucun sort ne le donne.
    let de_sa_source = || sorts.iter().find(|s| s.dofusdb_id.is_some() && s.dofusdb_id == r.dofusdb_source);
    let sien = par_son_id(&r.id).or_else(|| seul(sorts.iter().filter(|s| donne(s)))).or_else(de_sa_source);
    let du_deck = seul(deck.iter().copied().filter(|s| donne(s)));

    let connu = r.name.as_ref().map(|n| n.fr.clone()).or_else(|| {
        DE_PLUSIEURS_SORTS.iter().find(|(id, _)| *id == r.id).map(|(_, nom)| nom.to_string())
    });
    let nomme = |nom: String| Some(Etiquette { nom, sort: sien.or(du_deck), objet: None, cumuls: true });
    if let Some(nom) = connu {
        return nomme(nom);
    }
    let mut etats = r.game_states.iter().filter_map(|&e| crate::effets_secondaires::etat(e)).peekable();
    if etats.peek().is_some() {
        return etats.find(|(_, interne)| !interne).and_then(|(nom, _)| nomme(nom));
    }
    let agit = !r.modifies_damage.is_empty()
        || !r.paliers.is_empty()
        || !r.while_present.is_empty()
        || r.grants_ap.is_some_and(|n| n > 0)
        || r.pa_par_valeur.iter().any(|&n| n != 0)
        || deck.iter().any(|s| lu(s));
    // Donné par plusieurs sorts et lu par un seul, il renforce celui-là.
    let renforce = seul(sorts.iter().filter(|s| lu(s)));
    let sort = sien.or_else(|| match renforce {
        Some(s) => Some(s).filter(|s| deck.iter().any(|d| d.id == s.id) && sorts.iter().any(donne)),
        None => du_deck,
    });
    // Un palier n'est pas un nombre de cumuls.
    sort.filter(|_| agit).map(|s| Etiquette { cumuls: r.paliers.is_empty(), ..du_sort(s) })
}

/// Ce que la requête fixe avant le premier geste.
struct Table {
    regles: Ruleset,
    build: Build,
    scenario: Scenario,
    resolved: dofus_build::Resolved,
    plateau: Plateau,
    places: dofus_engine::Placement,
    bottes: bool,
    crocobur: bool,
}

impl Table {
    fn dresser(requete: &Request) -> Result<Table, String> {
        let mut requete = requete.telle_que_jouee()?.into_owned();
        let pose = requete.placement.take().ok_or("un combat demande un placement")?;
        let plateau = Plateau::de(pose.carte, pose.damier)?;
        let places = pose.en_placement();
        let mut cases = vec![places.lanceur];
        cases.extend(&places.ennemis);
        if let Some(c) = cases.iter().enumerate().find(|(i, c)| !plateau.est_sol(**c) || cases[..*i].contains(c)) {
            return Err(format!("aucune pièce ne tient en ({}, {})", c.1.x, c.1.y));
        }
        requete.geste_par_geste = true;
        requete.position = None;
        requete.poussees_bloquees = true;
        requete.pm_depenses = None;
        requete.targets = Some(u8::try_from(places.ennemis.len()).unwrap_or(u8::MAX).max(1));
        let (personnage, resolved, mut regles, mut scenario, _) = preparer(&requete)?;
        scenario.prune_spells = false;
        // Karcham et Chamrak n'ont ici qu'une façon de partir, qui porte puis jette : la case
        // visée décide, et ni Tonneau ni Bambou ne tient de place sur le plateau.
        for s in regles.spells.iter_mut().filter(|s| s.moves.iter().any(|m| m.kind == MoveKind::Carry)) {
            s.requires = None;
            s.aim = None;
            s.modes.clear();
        }
        let mut build = to_engine_build(&requete, &resolved);
        build.name = format!("classe {}", personnage.class);
        let garde = |nom: &str| !requete.bonus_ecartes.iter().any(|b| b == nom);
        let porte = |objet: u32, nom: &str| personnage.items.contains(&objet) && garde(nom);
        Ok(Table {
            bottes: porte(20364, "Bottes du Cul Botté"),
            crocobur: porte(20353, "Crocobur"),
            regles,
            build,
            scenario,
            resolved,
            plateau,
            places,
        })
    }

    /// Le combat, son premier tour ouvert.
    fn ouvrir(&self) -> Result<(Partie<'_>, Fait), String> {
        let en_texte = |v: Value| v.to_string();
        let mut partie = Partie::nouvelle(
            &self.regles,
            self.build.clone(),
            self.scenario.clone(),
            self.plateau,
            self.places.lanceur,
            &self.places.ennemis,
        )
        .map_err(en_texte)?;
        partie.bonus_portee = self.resolved.totals.get("range").copied().unwrap_or(0);
        partie.bottes = self.bottes;
        partie.crocobur = self.crocobur;
        let ouverture = partie.ouvrir().map_err(|r| en_texte(motif(&r)))?;
        Ok((partie, ouverture))
    }
}

/// Le combat après ces gestes.
pub fn combat_json(demande: &DemandeDeCombat) -> Result<String, String> {
    let table = Table::dresser(&demande.requete)?;
    let Table { regles: ruleset, build: engine_build, resolved, places, .. } = &table;
    let deck: Vec<&SpellDef> =
        engine_build.deck.iter().filter_map(|id| ruleset.spells.iter().find(|s| &s.id == id)).collect();
    let (mut partie, ouverture) = table.ouvrir()?;
    let mut faits = Vec::new();
    let mut refus = Value::Null;
    for geste in &demande.gestes {
        match partie.jouer(geste) {
            Ok(j) => faits.push(j),
            Err(r) => {
                refus = r;
                break;
            }
        }
    }
    let ouverture = fait_json(&ouverture);

    // Ce que chaque ennemi a pris depuis le début, et tout ce qui l'a frappé.
    let mut pris = vec![0.0; places.ennemis.len()];
    let mut sources: BTreeMap<String, Value> = BTreeMap::new();
    let icone_objet = |id: &str| {
        if id == crate::armes::ID {
            crate::armes::icone(resolved)
        } else if let Some((_, objet)) = crate::effets_d_objets::source(id) {
            crate::sorts_d_objets::icone_de_l_objet(objet)
        } else {
            crate::sorts_d_objets::icone(resolved, id)
        }
    };
    let coups = |f: &Value| f["coups"].as_array().cloned().unwrap_or_default();
    for c in std::iter::once(&ouverture)
        .chain(faits.iter().flat_map(|f| std::iter::once(f).chain(f.get("debut"))))
        .flat_map(coups)
    {
        if let Some(e) = c["ennemi"].as_u64().and_then(|e| pris.get_mut(e as usize)) {
            *e += c["degats"].as_f64().unwrap_or(0.0);
        }
        let id = c["source"].as_str().unwrap_or_default();
        sources.entry(id.to_string()).or_insert_with(|| {
            let sort = ruleset.spells.iter().find(|s| s.id == id);
            let nom = sort
                .map(|s| s.name.fr.as_str())
                .or_else(|| crate::effets_d_objets::source(id).map(|(nom, _)| nom))
                .unwrap_or(id);
            json!({ "nom": nom, "dofusdb_id": sort.and_then(|s| s.dofusdb_id), "icone_objet": icone_objet(id) })
        });
    }

    let en_main = demande.en_main.as_deref().map(|sort| partie.en_main(sort));
    // Un sort qui tient plusieurs compteurs ne s'affiche qu'une fois, et ceux qui passent
    // de l'un à l'autre s'additionnent.
    let etats = |qui: Qui| -> Vec<Value> {
        let portes = match qui {
            Qui::Lanceur => partie.combat.du_lanceur(),
            Qui::Ennemi(e) => partie.combat.de_l_ennemi(e),
        };
        let mut vus: Vec<(&ResourceDef, Porte, Etiquette)> = Vec::new();
        for p in portes {
            let Some(r) = ruleset.resource(&p.id) else { continue };
            let Some(e) = etiquette(r, p.valeur, ruleset, &deck) else { continue };
            // Le palier d'une tourelle et ce qu'elle donne se lisent chacun pour soi.
            let du_sort = e.sort.filter(|_| !r.id.starts_with("don_"));
            let meme = |vu: &Etiquette| vu.nom == e.nom || vu.sort.is_some_and(|s| du_sort.is_some_and(|t| s.id == t.id));
            match vus.iter_mut().find(|(autre, _, vu)| autre.id != r.id && meme(vu)) {
                Some((vu, porte, _)) if lignee(r, ruleset).any(|id| id == vu.id) => porte.valeur += p.valeur,
                Some(_) => {}
                None => vus.push((r, p, e)),
            }
        }
        vus.into_iter()
            .map(|(_, p, e)| {
                json!({
                    "id": p.id,
                    "nom": e.nom,
                    "valeur": e.cumuls.then_some(p.valeur),
                    "tours": p.tours,
                    "dofusdb_id": e.sort.and_then(|s| s.dofusdb_id),
                    "icone_objet": e.objet.and_then(crate::sorts_d_objets::icone_de_l_objet),
                })
            })
            .chain(partie.mains_json(qui))
            .chain(partie.entraves_json(qui))
            .collect()
    };
    let vide = partie.plateau.sol().into_iter().find(|&c| partie.scene.occupant(c).is_none());
    let sorts: Vec<Value> = deck
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "nom": s.name.fr,
                "dofusdb_id": s.dofusdb_id,
                "icone_objet": icone_objet(&s.id),
                "cout": partie.combat.cout(&s.id).unwrap_or(s.ap_cost.base),
                "portee": partie.visee(s).0.map(|c| [c.portee_min, c.portee_max]),
                "refus": partie.grise(&s.id, vide),
            })
        })
        .collect();
    let marche: Vec<Value> = partie
        .marche()
        .into_iter()
        .map(|(c, chemin)| json!({ "case": paire(c), "chemin": chemin.into_iter().map(paire).collect::<Vec<_>>() }))
        .collect();
    let ennemis: Vec<Value> = (0..places.ennemis.len())
        .map(|e| {
            json!({
                "case": partie.scene.ennemi(e).map(paire),
                "porte": partie.scene.porte() == Some(e),
                "degats": pris[e],
                "etats": etats(Qui::Ennemi(e)),
            })
        })
        .collect();
    Ok(json!({
        "tour": partie.combat.tour(),
        "pa": { "reste": partie.combat.pa(), "tour": engine_build.base_ap },
        "pm": { "reste": partie.pm_restants(), "tour": partie.pm_du_tour() },
        "vie": resolved.profile.life,
        "lanceur": {
            "case": paire(partie.scene.lanceur()),
            "etats": etats(Qui::Lanceur),
            "effets": partie.effets_json(),
        },
        "ennemis": ennemis,
        "pieges": partie.pieges_json(),
        "sol": partie.sol_json(),
        "sorts": sorts,
        "marche": marche,
        "en_main": en_main,
        "ouverture": ouverture,
        "gestes": faits,
        "refus": refus,
        "sources": sources,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const BOTTES: u32 = 20364;
    pub(super) const CROCOBUR: u32 = 20353;
    pub(super) const SYLVESTRE: u32 = 29136;
    const CAUCHEMAR: u32 = 26066;
    const THANATENA: u32 = 32117;
    pub(super) const MENALT: u32 = 32116;

    /// Un personnage de niveau 200, ses pièces sur le damier vide, de -7 à 7.
    pub(super) fn demande(
        classe: u32,
        objets: &[u32],
        deck: &[&str],
        lanceur: (i16, i16),
        ennemis: &[(i16, i16)],
    ) -> Value {
        let mut portes = vec![0u32; 17];
        portes[11..11 + objets.len()].copy_from_slice(objets);
        json!({
            "requete": {
                "class": classe, "level": 200, "items": portes, "invested": { "agility": 200, "strength": 200 },
                "ajout": { "stat": "pa", "montant": 5 }, "deck": deck, "horizon": 3,
                "placement": { "lanceur": lanceur, "visee": lanceur, "ennemis": ennemis },
            },
        })
    }

    fn joue(mut demande: Value, gestes: &[Value]) -> Value {
        demande["gestes"] = json!(gestes);
        let demande: DemandeDeCombat = serde_json::from_value(demande).unwrap();
        serde_json::from_str(&combat_json(&demande).unwrap()).unwrap()
    }

    /// Joue des gestes dont aucun n'est refusé.
    pub(super) fn sans_refus(demande: Value, gestes: &[Value]) -> Value {
        let r = joue(demande, gestes);
        assert_eq!(r["refus"], Value::Null, "après {} gestes", r["gestes"].as_array().unwrap().len());
        r
    }

    fn lancer(sort: &str, x: i16, y: i16) -> Value {
        json!({ "geste": "lancer", "sort": sort, "case": [x, y] })
    }

    fn marcher(x: i16, y: i16) -> Value {
        json!({ "geste": "marcher", "case": [x, y] })
    }

    pub(super) fn fin() -> Value {
        json!({ "geste": "fin_de_tour" })
    }

    /// Le plus petit jet de chaque coup reçu par un ennemi, avec sa source et son
    /// origine.
    fn coups(fait: &Value, ennemi: usize) -> Vec<(&str, &str, i64)> {
        let coups = fait["coups"].as_array().unwrap().iter().filter(|c| c["ennemi"] == ennemi);
        coups
            .map(|c| (c["source"].as_str().unwrap(), c["origine"].as_str().unwrap(), c["normal"][0].as_i64().unwrap()))
            .collect()
    }

    fn places(r: &Value) -> Vec<&Value> {
        std::iter::once(&r["lanceur"]["case"]).chain(r["ennemis"].as_array().unwrap().iter().map(|e| &e["case"])).collect()
    }

    fn noms(porteur: &Value) -> Vec<String> {
        porteur["etats"].as_array().unwrap().iter().map(|e| e["nom"].as_str().unwrap().to_string()).collect()
    }

    fn dans_la_barre<'a>(r: &'a Value, sort: &str) -> &'a Value {
        r["sorts"].as_array().unwrap().iter().find(|s| s["id"] == sort).unwrap()
    }

    fn refus_dans_la_barre<'a>(r: &'a Value, sort: &str) -> &'a Value {
        &dans_la_barre(r, sort)["refus"]
    }

    fn portee<'a>(r: &'a Value, sort: &str) -> &'a Value {
        &dans_la_barre(r, sort)["portee"]
    }

    /// Le bonus que donne un sort à sa récupération vaut le tour où il revient, pas les suivants.
    #[test]
    fn en_combat_un_bonus_de_recuperation_ne_vaut_qu_un_tour() {
        for (sort, attente, nom) in [("epee_du_destin", 2, "Épée du Destin"), ("colere_de_iop", 3, "Colère de Iop")] {
            let d = || demande(8, &[], &[sort], (0, 0), &[(1, 0)]);
            // Le premier lancer, puis un autre tant de tours plus tard.
            let gestes = |tours: usize| [&[lancer(sort, 1, 0)][..], &vec![fin(); tours]].concat();
            let frappe = |tours: usize| {
                let r = sans_refus(d(), &[gestes(tours), vec![lancer(sort, 1, 0)]].concat());
                (coups(&r["gestes"][0], 0)[0].2, coups(&r["gestes"][tours + 1], 0)[0].2)
            };
            let (base, plein) = frappe(attente);
            assert!(plein > base, "{nom} : {base} puis {plein}");
            assert_eq!(frappe(attente + 1), (base, base), "{nom}");
            for (tours, visible) in [(attente - 1, false), (attente, true), (attente + 1, false)] {
                let r = sans_refus(d(), &gestes(tours));
                assert_eq!(noms(&r["lanceur"]).contains(&nom.to_string()), visible, "{nom}, {tours} tours plus tard");
            }
        }
    }

    /// Un combat rejoué d'un geste de moins redonne exactement l'état d'avant, et un
    /// geste refusé ne change rien.
    #[test]
    fn annuler_un_geste_c_est_ne_plus_l_envoyer() {
        let d = || demande(8, &[], &["bond", "epee_divine", "pression"], (0, 0), &[(3, 0), (5, 0)]);
        let gestes = [marcher(1, 0), lancer("bond", 2, 0), lancer("epee_divine", 2, 0), fin(), lancer("pression", 3, 0)];
        for n in 0..gestes.len() {
            let avant = sans_refus(d(), &gestes[..n]);
            let mut refuses = gestes[..n].to_vec();
            refuses.extend([lancer("pression", -7, -7), gestes[n].clone()]);
            let mut apres = joue(d(), &refuses);
            assert_eq!(apres["refus"]["motif"], "trop_loin");
            apres["refus"] = Value::Null;
            assert_eq!(apres, avant, "{n} gestes");
        }
        let r = sans_refus(d(), &gestes);
        assert_eq!((&r["tour"], &r["pa"]["reste"], &r["pm"]["reste"]), (&json!(2), &json!(9), &json!(3)));
        assert_eq!(places(&r), [&json!([2, 0]), &json!([3, 0]), &json!([5, 0])]);
        let total = |e: usize| -> f64 {
            let faits = r["gestes"].as_array().unwrap().iter().flat_map(|g| g["coups"].as_array().into_iter().flatten());
            faits.filter(|c| c["ennemi"] == e).map(|c| c["degats"].as_f64().unwrap()).sum()
        };
        for e in 0..2 {
            assert!((r["ennemis"][e]["degats"].as_f64().unwrap() - total(e)).abs() < 0.001);
        }
        assert!(total(0) > total(1) && total(1) > 0.0);
    }

    /// Le lanceur contourne ce qui lui barre la route, au prix d'un PM par case, et
    /// retrouve ses PM au tour suivant.
    #[test]
    fn marcher_coute_un_pm_par_case() {
        let d = || demande(8, &[], &["pression"], (0, 0), &[(1, 0)]);
        let r = sans_refus(d(), &[]);
        assert_eq!(r["pm"], json!({ "reste": 3, "tour": 3 }));
        let atteintes: Vec<&Value> = r["marche"].as_array().unwrap().iter().map(|m| &m["case"]).collect();
        assert!(!atteintes.contains(&&json!([1, 0])), "la case d'un ennemi");
        assert!(!atteintes.contains(&&json!([2, 0])), "deux cases tout droit, quatre pas en contournant");
        assert!(atteintes.contains(&&json!([1, 2])));
        for m in r["marche"].as_array().unwrap() {
            let mut ici = [0, 0];
            for c in m["chemin"].as_array().unwrap() {
                let c = [c[0].as_i64().unwrap(), c[1].as_i64().unwrap()];
                assert_eq!((c[0] - ici[0]).abs() + (c[1] - ici[1]).abs(), 1, "{m}");
                ici = c;
            }
            assert_eq!(json!(ici), m["case"]);
        }
        let r = sans_refus(d(), &[marcher(0, 1), marcher(1, 1)]);
        assert_eq!((&r["pm"]["reste"], &r["gestes"][1]["cout"]), (&json!(1), &json!(1)));
        assert_eq!(joue(d(), &[marcher(0, 2), marcher(2, 2)])["refus"], json!({ "motif": "hors_de_marche", "reste": 1 }));
        assert_eq!(sans_refus(d(), &[marcher(0, 3), fin()])["pm"]["reste"], 3);
    }

    /// Une poussée déplace l'ennemi, et ce qu'il percute l'arrête : les dommages de
    /// poussée vont aux deux.
    #[test]
    fn une_poussee_deplace_et_percute() {
        let recul = |ennemis: &[(i16, i16)]| {
            sans_refus(demande(9, &[], &["fleche_de_recul"], (0, 0), ennemis), &[lancer("fleche_de_recul", 3, 0)])
        };
        let libre = recul(&[(3, 0), (6, 0)]);
        assert_eq!(places(&libre)[1..], [&json!([5, 0]), &json!([6, 0])]);
        assert_eq!(coups(&libre["gestes"][0], 0).len(), 1);
        let barree = recul(&[(3, 0), (5, 0)]);
        assert_eq!(places(&barree)[1..], [&json!([4, 0]), &json!([5, 0])]);
        // Une case de reste : (200 / 2 + 32) / 4, puis la moitié.
        assert_eq!(coups(&barree["gestes"][0], 0)[1], ("fleche_de_recul", "poussee", 33));
        assert_eq!(coups(&barree["gestes"][0], 1), [("fleche_de_recul", "poussee", 16)]);
        assert_eq!(barree["gestes"][0]["deplacements"][0]["cases"], json!([[4, 0]]));
    }

    /// Les dommages de poussée font partir la décharge de la Flèche Tyrannique, et le
    /// poison tombe ; une poussée sans obstacle le laisse.
    #[test]
    fn une_poussee_qui_bute_decharge_la_fleche_tyrannique() {
        let joue = |obstacle: i16| {
            let d = demande(9, &[], &["fleche_tyrannique", "fleche_de_recul"], (0, 0), &[(3, 0), (obstacle, 0)]);
            sans_refus(d, &[lancer("fleche_tyrannique", 3, 0), lancer("fleche_de_recul", 3, 0), fin()])
        };
        let barree = joue(4);
        let decharge = |r: &Value| coups(&r["gestes"][1], 0).iter().any(|c| (c.0, c.1) == ("fleche_tyrannique", "etat"));
        assert!(decharge(&barree));
        assert_eq!(coups(&barree["gestes"][2]["debut"], 0), []);
        let libre = joue(7);
        assert!(!decharge(&libre));
        assert_eq!(coups(&libre["gestes"][2]["debut"], 0).len(), 1);
    }

    /// Qui reçoit quoi d'un geste : le rang de l'ennemi et son plus petit jet.
    fn recus(fait: &Value) -> Vec<(u64, i64)> {
        let coups = fait["coups"].as_array().unwrap().iter();
        coups.map(|c| (c["ennemi"].as_u64().unwrap(), c["normal"][0].as_i64().unwrap())).collect()
    }

    /// Un éclat part de chaque ennemi marqué, une fois, et n'atteint que les autres.
    #[test]
    fn un_eclat_frappe_autour_de_celui_qui_le_porte() {
        let ennemis = [(3, 0), (4, 0), (3, 2), (7, 0)];
        for (classe, sort, coup, eclat) in [(9, "fleche_detonante", 14, [14, 12]), (8, "sentence", 13, [26, 23])] {
            let r = sans_refus(demande(classe, &[], &[sort], (0, 0), &ennemis), &[lancer(sort, 3, 0), fin(), fin()]);
            assert_eq!(recus(&r["gestes"][0]), [(0, coup)], "{sort}");
            assert_eq!(recus(&r["gestes"][1]["debut"]), [(1, eclat[0]), (2, eclat[1])], "{sort}");
            assert_eq!(recus(&r["gestes"][2]["debut"]), [], "{sort}");
        }
        // Deux marques sur le même : un seul éclat. Sur deux ennemis : un chacun.
        let r = |ennemis: &[(i16, i16)], cases: [(i16, i16); 2]| {
            let tirs = cases.map(|(x, y)| lancer("fleche_detonante", x, y));
            let r = sans_refus(demande(9, &[], &["fleche_detonante"], (0, 0), ennemis), &[tirs.as_slice(), &[fin()]].concat());
            recus(&r["gestes"][2]["debut"])
        };
        assert_eq!(r(&ennemis, [(3, 0), (3, 0)]), [(1, 14), (2, 12)]);
        assert_eq!(r(&[(3, 0), (3, 1), (3, 2)], [(3, 0), (3, 1)]), [(1, 14), (2, 12), (0, 14), (2, 14)]);
        // La Cryothérapie prend aussi son porteur, à la place où il se trouve.
        let r = sans_refus(demande(7, &[], &["cryotherapie"], (0, 0), &ennemis), &[lancer("cryotherapie", 3, 0), fin()]);
        assert_eq!(recus(&r["gestes"][1]["debut"]), [(0, 14), (1, 12), (2, 11)]);
    }

    /// Des dommages de poussée font partir l'éclat de la Flèche Détonante, et il ne repart
    /// pas à la fin du tour.
    #[test]
    fn une_poussee_qui_bute_fait_eclater_la_detonante() {
        let joue = |obstacle: i16| {
            let ennemis = [(3, 0), (obstacle, 0), (3, 2)];
            let d = demande(9, &[], &["fleche_detonante", "fleche_de_recul"], (0, 0), &ennemis);
            sans_refus(d, &[lancer("fleche_detonante", 3, 0), lancer("fleche_de_recul", 3, 0), fin()])
        };
        let eclats = |fait: &Value| -> Vec<u64> {
            let coups = fait["coups"].as_array().unwrap().iter();
            coups.filter(|c| c["source"] == "fleche_detonante").map(|c| c["ennemi"].as_u64().unwrap()).collect()
        };
        let barree = joue(4);
        assert_eq!((eclats(&barree["gestes"][1]), eclats(&barree["gestes"][2]["debut"])), (vec![1, 2], vec![]));
        // Repoussée de deux cases, elle éclate là où elle se tient, loin des autres.
        let libre = joue(-3);
        assert_eq!((eclats(&libre["gestes"][1]), eclats(&libre["gestes"][2]["debut"])), (vec![], vec![]));
        assert_eq!(places(&libre)[1], &json!([5, 0]));
    }

    /// L'Épidémie passe à toute la zone sans perte ; un second lancer n'y prend que ceux
    /// qu'elle n'a pas déjà pris ce tour.
    #[test]
    fn l_epidemie_ne_reprend_personne() {
        let ennemis = [(1, 0), (0, 1), (2, 0), (0, 3), (5, 5)];
        let d = || demande(4, &[], &["epidemie"], (0, 0), &ennemis);
        let r = sans_refus(d(), &[lancer("epidemie", 1, 0), lancer("epidemie", 0, 1), fin(), lancer("epidemie", 0, 1)]);
        let touches = |k: usize| recus(&r["gestes"][k]).into_iter().map(|(e, _)| e).collect::<Vec<_>>();
        assert_eq!((touches(0), touches(1), touches(3)), (vec![0, 2, 1], vec![3], vec![1, 0, 3]));
        let premier = recus(&r["gestes"][0]);
        assert!(premier.iter().all(|c| c.1 == premier[0].1), "{premier:?}");
        // Le Sram peut se viser lui-même.
        let r = sans_refus(d(), &[lancer("epidemie", 0, 0)]);
        assert_eq!(recus(&r["gestes"][0]).into_iter().map(|(e, _)| e).collect::<Vec<_>>(), [0, 1, 2]);
    }

    /// Le Pendule frappe sa cible, une fois, puis les autres autour de son arrivée ; seule sa
    /// cible devient Téléfrag. La Réfraction le lui prend et le donne aux autres.
    #[test]
    fn le_pendule_et_la_refraction_trient_leurs_ennemis() {
        let joue = |lanceur, ennemis: &[(i16, i16)], sorts: &[&str]| {
            let gestes: Vec<Value> = std::iter::once(fin()).chain(sorts.iter().map(|s| lancer(s, 0, 0))).collect();
            sans_refus(demande(5, &[], &["pendule", "refraction"], lanceur, ennemis), &gestes)
        };
        let telefrag = |r: &Value| -> Vec<bool> {
            r["ennemis"].as_array().unwrap().iter().map(|e| noms(e).contains(&"Téléfrag".to_string())).collect()
        };
        // Celui de la case d'arrivée part à celle du lanceur, puis revient.
        let ennemis = [(0, 0), (2, 1), (4, 0), (2, 0)];
        let r = joue((-2, 0), &ennemis, &["pendule"]);
        let coups = recus(&r["gestes"][1]);
        assert_eq!(coups.iter().map(|c| c.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!((coups[0].1, coups[2].1), (coups[1].1, coups[1].1 * 9 / 10));
        assert_eq!(places(&r), [&json!([-2, 0]), &json!([0, 0]), &json!([2, 1]), &json!([4, 0]), &json!([2, 0])]);
        assert_eq!(telefrag(&r), [true, false, false, false]);
        assert_eq!(recus(&joue((-1, 0), &[(0, 0), (2, 0)], &["pendule"])["gestes"][1]).len(), 2);

        let r = joue((-2, 0), &[(0, 0), (1, 0), (0, 2), (6, 0)], &["pendule", "refraction"]);
        assert_eq!(recus(&r["gestes"][2]), [(0, 16), (1, 14), (2, 12)]);
        assert_eq!(telefrag(&r), [false, true, true, false]);

        // Un voisin déjà Téléfrag le garde, et son Aiguille ne part pas.
        let d = demande(5, &[], &["aiguille", "pendule", "refraction"], (-2, 0), &[(0, 0), (0, 2)]);
        let gestes = [fin(), lancer("aiguille", 0, 2), lancer("pendule", 0, 2), lancer("pendule", 0, 0), lancer("refraction", 0, 0)];
        let r = sans_refus(d, &gestes);
        assert_eq!(recus(&r["gestes"][4]).into_iter().map(|c| c.0).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(telefrag(&r), [false, true]);
    }

    /// Un cran de Glas pour le Téléfrag de celui que le sort frappe, pas pour celui d'un autre.
    #[test]
    fn le_glas_compte_le_telefrag_de_la_cible() {
        for (cible, part) in [((0, 0), true), ((-2, 3), false)] {
            let d = demande(5, &[], &["pendule", "dessechement", "glas"], (-2, 0), &[(0, 0), (-2, 3)]);
            let r = sans_refus(d, &[fin(), lancer("pendule", 0, 0), lancer("dessechement", cible.0, cible.1)]);
            assert_eq!(refus_dans_la_barre(&r, "glas").is_null(), part, "{cible:?}");
        }
    }

    /// La zone montrée avant de lancer est celle que le sort frappe, ce qu'il prend autour
    /// compris.
    #[test]
    fn la_zone_montree_va_jusqu_a_ceux_d_autour() {
        for (classe, sort, lanceur, cases, bout, touches) in [
            (4, "epidemie", (-3, 0), 13, json!([0, 2]), vec![0, 1, 2]),
            (5, "pendule", (-2, 0), 12, json!([4, 0]), vec![0, 1]),
        ] {
            let mut d = demande(classe, &[], &[sort], lanceur, &[(0, 0), (1, 0), (0, 2), (5, 5)]);
            d["en_main"] = json!(sort);
            let gestes = if sort == "pendule" { vec![fin()] } else { vec![] };
            let vu = &sans_refus(d, &gestes)["en_main"]["vises"]["0,0"];
            let zone = vu["zone"].as_array().unwrap();
            assert!(zone.len() == cases && zone.contains(&bout), "{sort} : {zone:?}");
            let degats = vu["degats"].as_array().unwrap().iter().map(|d| d["ennemi"].as_u64().unwrap());
            assert_eq!(degats.collect::<Vec<_>>(), touches, "{sort}");
        }
    }

    /// Porté, l'ennemi suit le Pandawa, hors d'atteinte ; jeté, il est frappé là où il
    /// tombe.
    #[test]
    fn le_pandawa_porte_puis_jette() {
        let d = || demande(12, &[], &["karcham", "eau_de_vie", "distillation"], (0, 0), &[(1, 0), (4, 0)]);
        let porte = sans_refus(d(), &[lancer("karcham", 1, 0), marcher(0, 2)]);
        assert_eq!(places(&porte), [&json!([0, 2]), &json!([0, 2]), &json!([4, 0])]);
        assert_eq!((&porte["ennemis"][0]["porte"], &porte["ennemis"][1]["porte"]), (&json!(true), &json!(false)));
        assert_eq!(porte["lanceur"]["etats"][0]["nom"], "Porteur");
        assert_eq!(refus_dans_la_barre(&porte, "distillation")["motif"], "condition");
        let jete = sans_refus(d(), &[lancer("karcham", 1, 0), marcher(0, 2), lancer("eau_de_vie", 3, 1)]);
        assert_eq!(places(&jete)[1], &json!([3, 1]));
        assert_eq!(jete["ennemis"][0]["porte"], false);
        assert_eq!(coups(&jete["gestes"][2], 0).len(), 1);
        // Karcham jette aussi, plus loin qu'il ne porte.
        let au_loin = sans_refus(d(), &[lancer("karcham", 1, 0), marcher(0, 2), lancer("karcham", 0, -4)]);
        assert_eq!(places(&au_loin), [&json!([0, 2]), &json!([0, -4]), &json!([4, 0])]);
        assert_eq!((&au_loin["lanceur"]["etats"], portee(&au_loin, "karcham")), (&json!([]), &json!([1, 1])));
        assert_eq!(refus_dans_la_barre(&au_loin, "distillation"), &Value::Null);
        let trop = joue(d(), &[lancer("karcham", 1, 0), marcher(0, 2), lancer("karcham", 0, -5)]);
        assert_eq!(trop["refus"], json!({ "motif": "trop_loin", "distance": 7, "limite": 6 }));
        assert_eq!(joue(d(), &[lancer("karcham", 1, 0), lancer("karcham", 4, 0)])["refus"]["motif"], "case_occupee");
        // Reposé ou retiré à la main, il n'est plus porté.
        for geste in [json!({ "geste": "placer", "ennemi": 0, "case": [1, 0] }), json!({ "geste": "retirer", "ennemi": 0 })] {
            let r = sans_refus(d(), &[lancer("karcham", 1, 0), geste]);
            assert_eq!(r["lanceur"]["etats"], json!([]));
            assert_eq!(refus_dans_la_barre(&r, "distillation"), &Value::Null);
        }
        // Tombé au contact de l'autre ennemi, il n'a pas pris sa place.
        assert_eq!(joue(d(), &[lancer("karcham", 1, 0), lancer("eau_de_vie", 4, 0)])["refus"]["motif"], "case_occupee");
        assert_eq!(refus_dans_la_barre(&sans_refus(d(), &[]), "eau_de_vie")["motif"], "condition");
    }

    /// Un Tonneau et un Bambou posés ne tiennent pas de place sur le plateau : ils ne se
    /// portent pas, ne montrent rien et ne changent aucun coup.
    #[test]
    fn en_combat_un_tonneau_ne_se_porte_pas() {
        let deck = ["ivresse", "ebriete", "bambou", "bambouseraie", "karcham", "eau_de_vie"];
        let d = || demande(12, &[], &deck, (0, 0), &[(1, 0), (4, 0)]);
        for pose in &deck[..4] {
            let r = sans_refus(d(), &[lancer(pose, 0, 1)]);
            assert_eq!((&r["lanceur"]["etats"], &r["lanceur"]["effets"]), (&json!([]), &json!([])), "{pose}");
            assert!(coups(&r["gestes"][0], 0).is_empty(), "{pose}");
            assert_eq!(joue(d(), &[lancer(pose, 0, 1), lancer("karcham", 0, 1)])["refus"]["motif"], "case_vide", "{pose}");
        }
        let jeter = [lancer("karcham", 1, 0), lancer("eau_de_vie", 3, 0)];
        let nu = sans_refus(d(), &jeter);
        let apres = sans_refus(d(), &[&[lancer("ebriete", 0, 1)][..], &jeter].concat());
        assert_eq!(coups(&apres["gestes"][2], 0), coups(&nu["gestes"][1], 0));
        assert!(!coups(&nu["gestes"][1], 1).is_empty(), "l'ennemi jeté tombe à côté de l'autre");
        assert_eq!(nu["sorts"].as_array().unwrap().iter().filter(|s| s["id"] == "karcham").count(), 1);
        // Tonneau posé, Karcham n'a toujours qu'une façon de partir.
        let mut main = d();
        main["en_main"] = json!("karcham");
        let r = sans_refus(main, &[lancer("ebriete", 0, 1)]);
        let vise = &r["en_main"]["vises"]["1,0"];
        assert_eq!((&vise["refus"], &vise["facons"]), (&Value::Null, &Value::Null), "{vise}");
    }

    /// Les PM qu'un sort ou un état donne ou retire tiennent les tours qu'il dit, puis
    /// s'en vont.
    #[test]
    fn les_pm_gagnes_durent_les_tours_qu_il_faut() {
        let pm = |r: &Value| (r["pm"]["reste"].as_i64().unwrap(), r["pm"]["tour"].as_i64().unwrap());
        for (classe, sort, (x, y), attendus) in [
            (8, "agitation", (0, 0), [6, 3, 3]),
            (8, "duel", (1, 0), [0, 3, 3]),
            (9, "pas_chasse", (0, 1), [3, 4, 3]),
            (6, "odorat", (0, 0), [5, 1, 3]),
            (12, "picole", (0, 0), [2, 2, 3]),
            (18, "nouvelle_lune", (0, 0), [5, 5, 3]),
            (14, "masque_du_pleutre", (0, 0), [4, 4, 4]),
        ] {
            let d = demande(classe, &[], &[sort], (0, 0), &[(1, 0)]);
            for (tours, attendu) in attendus.into_iter().enumerate() {
                let mut gestes = vec![lancer(sort, x, y)];
                gestes.extend(vec![fin(); tours]);
                assert_eq!(pm(&sans_refus(d.clone(), &gestes)), (attendu, attendu), "{sort}, {tours} tours après");
            }
        }
        let d = || demande(8, &[], &["agitation"], (0, 0), &[(1, 0)]);
        let r = sans_refus(d(), &[marcher(0, 2), lancer("agitation", 0, 2), marcher(0, 5)]);
        assert_eq!((pm(&r), r["marche"].as_array().unwrap().len()), ((1, 6), 4));
        let effet = &r["lanceur"]["effets"][0];
        assert_eq!((&effet["sort"], &effet["pm"], &effet["tours"]), (&json!("agitation"), &json!(3), &json!(0)));
        // Agitation ne rend pas les PM que Duel a pris.
        let d = demande(8, &[], &["duel", "agitation"], (0, 0), &[(1, 0)]);
        assert_eq!(pm(&sans_refus(d, &[lancer("duel", 1, 0), lancer("agitation", 0, 0)])), (0, 0));
    }

    /// Un effet se cumule jusqu'à sa limite ; au-delà, il repart pour ses tours.
    #[test]
    fn un_effet_se_cumule_jusqu_a_sa_limite() {
        let felin = demande(6, &[], &["bond_du_felin"], (0, 0), &[(5, 5)]);
        assert_eq!(sans_refus(felin, &vec![lancer("bond_du_felin", 0, 0); 3])["pm"]["tour"], 6);
        let vue = |gestes: &[Value]| {
            let r = sans_refus(demande(15, &[], &["longue_vue", "corrosion"], (0, 0), &[(2, 0)]), gestes);
            portee(&r, "corrosion")[1].as_i64().unwrap()
        };
        let (voir, nue) = (lancer("longue_vue", 2, 0), vue(&[]));
        assert_eq!(vue(&[voir.clone(), voir.clone()]), nue + 3);
        assert_eq!(vue(&[voir.clone(), fin(), fin()]), nue, "deux tours");
        assert_eq!(vue(&[voir.clone(), fin(), voir, fin()]), nue + 3, "relancé, il repart pour deux tours");
    }

    /// La portée d'un sort suit ce que les autres y changent : tout de suite ou au tour
    /// d'après, sur tous les sorts ou sur quelques-uns, et la seule portée modifiable.
    #[test]
    fn la_portee_suit_ce_que_les_sorts_y_changent() {
        let deck = ["fleche_de_recul", "pas_chasse", "tirs_eloignes", "sentinelle", "tirs_puissants", "acuite_absolue"];
        let d = || demande(9, &[], &deck, (0, 0), &[(2, 0), (5, 0)]);
        let sur_soi = |sort| lancer(sort, 0, 0);
        for (gestes, recul, chasse) in [
            (vec![], [1, 8], [1, 2]),
            (vec![sur_soi("tirs_eloignes")], [4, 14], [1, 2]),
            (vec![sur_soi("tirs_eloignes"), fin()], [1, 8], [1, 2]),
            (vec![fin(), sur_soi("sentinelle"), fin()], [1, 18], [1, 2]),
            (vec![fin(), sur_soi("sentinelle"), fin(), fin()], [1, 8], [1, 2]),
            (vec![sur_soi("tirs_puissants")], [1, 8], [1, 2]),
            (vec![sur_soi("tirs_puissants"), fin()], [0, 5], [0, 2]),
        ] {
            let r = sans_refus(d(), &gestes);
            assert_eq!((portee(&r, "fleche_de_recul"), portee(&r, "pas_chasse")), (&json!(recul), &json!(chasse)));
        }
        let derriere = lancer("fleche_de_recul", 5, 0);
        assert_eq!(joue(d(), &[fin(), derriere.clone()])["refus"]["motif"], "hors_vue");
        sans_refus(d(), &[fin(), sur_soi("acuite_absolue"), derriere]);
        // Un vol rend au lanceur ce qu'il prend à chaque ennemi touché.
        let vole = demande(7, &[], &["chapardage"], (0, 0), &[(3, 0), (3, 1)]);
        let r = sans_refus(vole.clone(), &[lancer("chapardage", 3, 0), lancer("chapardage", 3, 1)]);
        assert_eq!(r["lanceur"]["effets"][0]["portee"], 4);
        assert_eq!(sans_refus(vole, &[lancer("chapardage", 0, 4)])["lanceur"]["effets"], json!([]));
    }

    /// Un état du lanceur change la visée des sorts qui le lisent, et la rend en partant.
    #[test]
    fn la_visee_suit_les_etats_du_lanceur() {
        let sur_soi = |sort| lancer(sort, 0, 0);
        let lance = lancer("lance_pierre", 3, 0);
        for (classe, deck, geste, sort, avant, apres) in [
            (12, ["picole", "flasque_explosive"], sur_soi("picole"), "flasque_explosive", [1, 8], [1, 4]),
            (12, ["picole", "brassage"], sur_soi("picole"), "brassage", [1, 6], [0, 3]),
            (18, ["nouvelle_lune", "affection"], sur_soi("nouvelle_lune"), "affection", [1, 4], [0, 0]),
            (18, ["nouvelle_lune", "humerus"], sur_soi("nouvelle_lune"), "humerus", [1, 1], [1, 2]),
            (21, ["expiration", "foulee_rubiconde"], sur_soi("expiration"), "foulee_rubiconde", [3, 4], [4, 5]),
            (21, ["recueillement", "plongeon"], sur_soi("recueillement"), "plongeon", [1, 2], [1, 1]),
            (20, ["lance_pierre", "jormun"], lance, "jormun", [0, 0], [0, 9]),
        ] {
            let d = || demande(classe, &[], &deck, (0, 0), &[(1, 0)]);
            assert_eq!(portee(&sans_refus(d(), &[]), sort), &json!(avant), "{sort}, avant");
            assert_eq!(portee(&sans_refus(d(), &[geste]), sort), &json!(apres), "{sort}, après");
        }
        // La moitié de la vie perdue vaut quatre cases au Sacrieur.
        for (vie, attendue) in [(51, [2, 10]), (50, [2, 14])] {
            let mut d = demande(11, &[], &["attirance"], (0, 0), &[(1, 0)]);
            d["requete"]["etats_declares"] = json!({ "vie_restante": vie });
            assert_eq!(portee(&sans_refus(d, &[]), "attirance"), &json!(attendue), "{vie} % de vie");
        }
        // À marée haute, le Périscope ne passe plus derrière un ennemi.
        let d = || demande(15, &[], &["maree", "periscope"], (0, 0), &[(1, 0), (3, 0)]);
        sans_refus(d(), &[lancer("periscope", 3, 0)]);
        assert_eq!(joue(d(), &[sur_soi("maree"), lancer("periscope", 3, 0)])["refus"]["motif"], "hors_vue");
    }

    /// Un masque du Zobal remplace l'autre, avec ce qu'il donnait.
    #[test]
    fn un_masque_retire_ce_que_donnait_l_autre() {
        let d = || demande(14, &[], &["masque_du_couard", "masque_de_l_intrepide"], (0, 0), &[(5, 5)]);
        let couard = sans_refus(d(), &[lancer("masque_du_couard", 0, 0), fin(), fin(), fin()]);
        let effets = &couard["lanceur"]["effets"];
        assert_eq!((&effets[0]["portee"], &effets[0]["tours"]), (&json!(1), &Value::Null));
        let r = sans_refus(d(), &[lancer("masque_du_couard", 0, 0), lancer("masque_de_l_intrepide", 0, 0)]);
        assert_eq!(r["lanceur"]["effets"], json!([]));
    }

    /// La Flèche du Jugement suit la part des PM qui restent, ceux qu'un sort a donnés
    /// compris.
    #[test]
    fn une_ligne_selon_les_pm_compte_ceux_d_un_sort() {
        let jugement = |avant: &[Value]| {
            let gestes = [avant, &[lancer("fleche_du_jugement", 5, 0)]].concat();
            let d = demande(9, &[], &["pas_chasse", "fleche_du_jugement"], (0, 0), &[(5, 0)]);
            coups(&sans_refus(d, &gestes)["gestes"][avant.len()], 0)[0].2
        };
        let (chasse, pas) = (lancer("pas_chasse", 0, 1), |y| marcher(0, y));
        let sur_trois = |n: usize| jugement(&[&[fin()], &[pas(1), pas(2)][..n]].concat());
        let sur_quatre = |n: usize| jugement(&[&[chasse.clone(), fin()], &[pas(2), pas(3)][..n]].concat());
        assert_eq!(sur_trois(0), sur_quatre(0), "tous ses PM");
        assert!(sur_trois(2) < sur_quatre(2) && sur_quatre(2) < sur_trois(1), "un sur trois, deux sur quatre, deux sur trois");
    }

    /// L'état qu'un sort pose lui-même fait la Combinaison, sur l'ennemi qui portait déjà
    /// l'autre : l'Assèchement vole trois de Portée pour le tour.
    #[test]
    fn une_combinaison_part_dans_le_lancer_qui_la_complete() {
        let joue = |second: i16, plus: &[Value]| {
            let d = demande(17, &[], &["onde_sismique", "rafale"], (0, 0), &[(3, 0), (-3, 0)]);
            let gestes = [&[lancer("onde_sismique", 3, 0), lancer("rafale", second, 0)], plus].concat();
            let r = sans_refus(d, &gestes);
            (r["lanceur"]["effets"].as_array().unwrap().iter().map(|e| e["portee"].clone()).collect::<Vec<_>>(), r)
        };
        let (volee, r) = joue(3, &[]);
        assert_eq!((volee, portee(&r, "onde_sismique")), (vec![json!(3)], &json!([1, 11])));
        assert_eq!(joue(-3, &[]).0, Vec::<Value>::new(), "deux ennemis, un état chacun");
        assert_eq!(joue(3, &[fin()]).0, Vec::<Value>::new(), "le tour suivant");
    }

    /// Marée se lance deux fois par tour sur soi, pour rien, et une fois sur une cible.
    #[test]
    fn la_maree_se_retourne_deux_fois_par_tour() {
        let (soi, cible) = (lancer("maree", 0, 0), lancer("maree", 2, 0));
        let joue = |gestes: &[&Value]| {
            let gestes: Vec<Value> = gestes.iter().map(|&g| g.clone()).collect();
            joue(demande(15, &[], &["maree"], (0, 0), &[(2, 0)]), &gestes)
        };
        for (gestes, reste, haute) in [
            (vec![&soi], 12, true),
            (vec![&soi, &soi], 12, false),
            (vec![&soi, &cible], 9, true),
            (vec![&soi, &soi, &cible], 9, false),
            (vec![&soi, &soi, &fin(), &soi], 12, true),
        ] {
            let r = joue(&gestes);
            assert_eq!((&r["refus"], &r["pa"]["reste"]), (&Value::Null, &json!(reste)), "{gestes:?}");
            assert_eq!(noms(&r["lanceur"]).contains(&"Marée Haute".to_string()), haute, "{gestes:?}");
        }
        assert_eq!(joue(&[&soi])["lanceur"]["etats"][0]["dofusdb_id"], 13820);
        assert_eq!(joue(&[&soi, &soi, &soi])["refus"]["motif"], "trop_pres");
        // Le lanceur a pris la place de sa cible : la même case, c'est maintenant lui.
        assert_eq!(joue(&[&cible, &soi])["refus"]["motif"], "trop_loin");
        assert_eq!(joue(&[&cible, &cible, &cible])["refus"], Value::Null);
        assert_eq!(joue(&[&cible, &cible, &cible, &cible])["refus"], json!({ "motif": "par_tour", "limite": 3 }));
    }

    /// La case dit la façon de lancer le sort : sur soi, il charge ; sur un ennemi, il
    /// frappe.
    #[test]
    fn la_case_visee_choisit_la_facon_de_lancer() {
        let r = sans_refus(
            demande(8, &[], &["accumulation"], (0, 0), &[(2, 0)]),
            &[lancer("accumulation", 0, 0), lancer("accumulation", 2, 0)],
        );
        let noms: Vec<&str> = r["gestes"].as_array().unwrap().iter().map(|g| g["nom"].as_str().unwrap()).collect();
        assert_eq!(noms, ["Accumulation (sur soi)", "Accumulation (sur un ennemi)"]);
        let seul = sans_refus(demande(8, &[], &["accumulation"], (0, 0), &[(2, 0)]), &[lancer("accumulation", 2, 0)]);
        assert!(coups(&r["gestes"][1], 0)[0].2 > coups(&seul["gestes"][0], 0)[0].2, "la charge compte");
    }

    /// Le sort en main montre les cases où il part, celles que cache un ennemi, et ce
    /// qu'il y ferait, sans rien jouer.
    #[test]
    fn le_sort_en_main_dit_ce_qu_il_ferait() {
        let mut d = demande(9, &[], &["fleche_de_recul"], (0, 0), &[(2, 0), (5, 0)]);
        d["en_main"] = json!("fleche_de_recul");
        let r = joue(d.clone(), &[]);
        let main = &r["en_main"];
        assert!(main["masquees"].as_array().unwrap().contains(&json!([5, 0])), "derrière le premier ennemi");
        assert!(main["a_portee"].as_array().unwrap().contains(&json!([2, 0])));
        assert!(main["vises"]["1,0"]["degats"].as_array().unwrap().is_empty());
        let vise = &main["vises"]["2,0"];
        assert_eq!(vise["zone"], json!([[2, 0]]));
        assert_eq!(vise["deplacements"][0]["cases"], json!([[3, 0], [4, 0]]));
        let fait = sans_refus(d, &[lancer("fleche_de_recul", 2, 0)]);
        assert_eq!(vise["degats"][0]["degats"], fait["ennemis"][0]["degats"]);
        assert_eq!((&r["pa"]["reste"], &r["ennemis"][0]["case"]), (&json!(12), &json!([2, 0])));
    }

    /// Dans la barre, un sort se grise quand rien ne peut le lancer, jamais parce que
    /// personne n'est à portée.
    #[test]
    fn un_sort_se_grise_quand_il_ne_peut_plus_partir() {
        let d = || demande(8, &[], &["bond", "pression", "epee_divine"], (0, 0), &[(7, 7)]);
        let r = sans_refus(d(), &[]);
        assert_eq!(refus_dans_la_barre(&r, "pression"), &Value::Null);
        let r = sans_refus(d(), &[lancer("bond", 2, 0)]);
        assert_eq!(refus_dans_la_barre(&r, "bond"), &json!({ "motif": "par_tour", "limite": 1 }));
        let r = sans_refus(d(), &[lancer("bond", 2, 0), lancer("epee_divine", 2, 0), lancer("epee_divine", 2, 0)]);
        assert_eq!(refus_dans_la_barre(&r, "pression"), &json!({ "motif": "pa", "cout": 3, "reste": 2 }));
        // Karcham exige une cible : plus personne à viser, il reste allumé.
        let d = demande(12, &[], &["karcham"], (0, 0), &[(1, 0)]);
        let r = sans_refus(d, &[json!({ "geste": "retirer", "ennemi": 0 })]);
        assert_eq!(refus_dans_la_barre(&r, "karcham"), &Value::Null);
    }

    /// Déplacer une pièce à la main ne coûte rien ; retirée, elle ne prend plus rien.
    #[test]
    fn poser_et_retirer_a_la_main() {
        let d = || demande(8, &[], &["epee_divine"], (0, 0), &[(1, 0), (2, 0)]);
        let placer = |ennemi: Option<usize>, case: [i16; 2]| json!({ "geste": "placer", "ennemi": ennemi, "case": case });
        let r = sans_refus(d(), &[placer(None, [5, 5]), placer(Some(0), [6, 5]), lancer("epee_divine", 5, 5)]);
        assert_eq!(places(&r), [&json!([5, 5]), &json!([6, 5]), &json!([2, 0])]);
        assert_eq!((coups(&r["gestes"][2], 0).len(), coups(&r["gestes"][2], 1).len()), (1, 0));
        assert_eq!(r["pm"]["reste"], 3);
        assert_eq!(joue(d(), &[placer(Some(0), [2, 0])])["refus"]["motif"], "case_occupee");
        assert_eq!(joue(d(), &[placer(Some(0), [8, 0])])["refus"]["motif"], "hors_sol");
        let retire = json!({ "geste": "retirer", "ennemi": 0 });
        let r = sans_refus(d(), &[retire.clone(), lancer("epee_divine", 0, 0)]);
        assert_eq!((coups(&r["gestes"][1], 0).len(), coups(&r["gestes"][1], 1).len()), (0, 1));
        assert_eq!(r["ennemis"][0]["case"], Value::Null);
        assert_eq!(joue(d(), &[retire.clone(), retire])["refus"]["motif"], "ennemi_inconnu");
    }

    /// Le Garde Champêtre compte les PM de ce tour et du précédent.
    #[test]
    fn chaque_pm_depense_donne_de_la_puissance_pour_deux_tours() {
        let coup = |objets: &[u32], puissance: i32, gestes: &[Value]| {
            let mut d = demande(8, objets, &["pression"], (0, 0), &[(0, 3)]);
            d["requete"]["invested"]["power"] = json!(puissance);
            let gestes: Vec<Value> = gestes.iter().cloned().chain([lancer("pression", 0, 3)]).collect();
            let r = sans_refus(d, &gestes);
            coups(r["gestes"].as_array().unwrap().last().unwrap(), 0)[0].2
        };
        let sylvestre = [SYLVESTRE];
        let nu = coup(&[], 0, &[]);
        assert_eq!(coup(&sylvestre, 0, &[]), nu);
        for (gestes, pas) in [
            (vec![marcher(0, 2)], 2),
            (vec![marcher(0, 1), marcher(0, 2)], 2),
            (vec![marcher(0, 2), fin()], 2),
            (vec![marcher(0, 2), fin(), marcher(0, 1)], 3),
            (vec![marcher(0, 2), fin(), fin()], 0),
        ] {
            assert_eq!(coup(&sylvestre, 0, &gestes), coup(&[], 8 * pas, &gestes), "{pas} PM");
        }
    }

    /// La Lance-Éclair de Menalt ajoute 6 Dommages Poussée par PM de ce tour et du
    /// précédent. Une poussée de deux cases en compte la moitié.
    #[test]
    fn chaque_pm_depense_renforce_les_poussees_de_menalt() {
        let poussee = |gestes: &[Value]| {
            let d = demande(9, &[MENALT], &["fleche_de_recul"], (0, 0), &[(4, 0), (5, 0)]);
            let gestes: Vec<Value> = gestes.iter().cloned().chain([lancer("fleche_de_recul", 4, 0)]).collect();
            let r = sans_refus(d, &gestes);
            coups(r["gestes"].as_array().unwrap().last().unwrap(), 0).iter().find(|c| c.1 == "poussee").unwrap().2
        };
        let immobile = poussee(&[]);
        assert_eq!(poussee(&[marcher(2, 0)]), immobile + 6);
        assert_eq!(poussee(&[marcher(2, 0), fin(), marcher(0, 0)]), immobile + 12);
        assert_eq!(poussee(&[marcher(2, 0), fin(), fin()]), immobile);
    }

    /// La Muselière compte les ennemis au contact au moment où elle part, sur une Proie :
    /// 22 dommages de base chacun.
    #[test]
    fn les_ennemis_au_contact_se_lisent_sur_le_plateau() {
        let coup = |second: (i16, i16), gestes: &[Value]| {
            let d = demande(18, &[], &["proie", "museliere"], (0, 0), &[(1, 0), second]);
            let lancers = [lancer("proie", 1, 0), lancer("museliere", 1, 0)];
            let r = sans_refus(d, &gestes.iter().cloned().chain(lancers).collect::<Vec<_>>());
            coups(r["gestes"].as_array().unwrap().last().unwrap(), 0)[0].2
        };
        let un = coup((5, 5), &[]);
        let deux = coup((0, 1), &[]);
        assert!(deux > un, "{deux} / {un}");
        assert_eq!(coup((2, 1), &[marcher(1, 1)]), deux, "rejoint en marchant");
        assert_eq!(coup((0, 1), &[marcher(1, -1)]), un, "quitté en marchant");
    }

    /// Une invocation frappe au tour suivant, chez l'ennemi le plus proche de sa case.
    #[test]
    fn une_invocation_frappe_au_plus_proche() {
        for (case, ennemi) in [((2, 0), 0), ((0, 2), 1)] {
            let d = demande(10, &[], &["la_gonflable_transmutee"], (0, 0), &[(4, 0), (0, 4)]);
            let r = sans_refus(d, &[lancer("la_gonflable_transmutee", case.0, case.1), fin()]);
            let debut = &r["gestes"][1]["debut"];
            assert_eq!(coups(debut, ennemi), [("la_gonflable_transmutee", "differe", 50)], "posée en {case:?}");
            assert_eq!(coups(debut, 1 - ennemi), []);
        }
    }

    /// Le Roquet mord la Proie quel que soit l'ennemi que frappe le sort, et ne bouge pas pour
    /// un sort dans le vide.
    #[test]
    fn le_roquet_mord_la_proie() {
        let coups_de = |(voisin, proie): ((i16, i16), (i16, i16)), roquet: bool, sort: Value| {
            let d = demande(18, &[], &["proie", "lance_roquet", "dogue", "tibia"], (0, 0), &[voisin, proie]);
            let prets = [lancer("proie", proie.0, proie.1), lancer("lance_roquet", 1, 1)];
            let r = sans_refus(d, &[&prets[..1 + usize::from(roquet)], &[sort]].concat());
            let dernier = r["gestes"].as_array().unwrap().last().unwrap();
            [0, 1].map(|e| coups(dernier, e).iter().map(|c| c.2).sum::<i64>())
        };
        // 12 x 400 / 100, avec les 300 de Force du Roquet.
        for (ou, sort) in [(((1, 0), (0, 2)), lancer("dogue", 1, 0)), (((1, 0), (0, 3)), lancer("tibia", 0, 0))] {
            let [voisin, proie] = coups_de(ou, false, sort.clone());
            assert!(voisin > 0 && proie == 0, "{sort}");
            assert_eq!(coups_de(ou, true, sort), [voisin, 48]);
        }
        let sur_elle = |roquet| coups_de(((1, 0), (0, 2)), roquet, lancer("dogue", 0, 2))[1];
        assert_eq!(sur_elle(true), sur_elle(false) + 48);
        assert_eq!(coups_de(((3, 0), (0, 3)), true, lancer("tibia", 0, 0)), [0, 0], "personne n'est frappé");
    }

    /// Les Bottes du Cul Botté repoussent au début et à la fin du tour ce qui est au
    /// contact, et rien d'autre ; contre un obstacle, leurs poussées blessent.
    #[test]
    fn les_bottes_repoussent_ce_qui_est_au_contact() {
        let d = |ennemis: &[(i16, i16)]| demande(8, &[BOTTES], &["pression"], (0, 0), ennemis);
        let r = sans_refus(d(&[(1, 0), (0, 2)]), &[]);
        assert_eq!(places(&r)[1..], [&json!([3, 0]), &json!([0, 2])]);
        assert_eq!(coups(&r["ouverture"], 0), []);
        let r = sans_refus(d(&[(1, 0), (2, 0)]), &[]);
        // Deux cases retirées, et les 40 Dommages Poussée des Bottes :
        // (200 / 2 + 32 + 40) x 2 / 4, puis la moitié.
        assert_eq!(coups(&r["ouverture"], 0), [("objet_cul_botte", "poussee", 86)]);
        assert_eq!(coups(&r["ouverture"], 1), [("objet_cul_botte", "poussee", 43)]);
        assert_eq!(r["sources"]["objet_cul_botte"]["nom"], "Bottes du Cul Botté");
        let r = sans_refus(d(&[(4, 0)]), &[marcher(3, 0), fin()]);
        assert_eq!(places(&r)[1], &json!([6, 0]));
        let fin_du_tour = &r["gestes"][1];
        assert_eq!(fin_du_tour["deplacements"].as_array().unwrap().len(), 1);
        assert_eq!(fin_du_tour["debut"]["deplacements"], json!([]), "il n'est plus au contact");
        let mut ecartees = d(&[(1, 0)]);
        ecartees["requete"]["bonus_ecartes"] = json!(["Bottes du Cul Botté"]);
        assert_eq!(places(&sans_refus(ecartees, &[]))[1], &json!([1, 0]));
    }

    /// La poussée des Bottes arme le Dofus Cauchemar dès le premier sort du tour, si elle
    /// bute ; l'entrave déclarée, elle ouvre aussi son Œil.
    #[test]
    fn les_bottes_arment_le_cauchemar() {
        let pression = |objets: &[u32], puissance: i32, inclus: &[&str], second: (i16, i16)| {
            let mut d = demande(8, objets, &["pression"], (0, 0), &[(1, 0), second]);
            d["requete"]["invested"]["power"] = json!(puissance);
            d["requete"]["bonus_inclus"] = json!(inclus);
            let vise = sans_refus(d.clone(), &[])["ennemis"][0]["case"].clone();
            let r = sans_refus(d, &[json!({ "geste": "lancer", "sort": "pression", "case": vise })]);
            (coups(&r["gestes"][0], 0)[0].2, noms(&r["lanceur"]))
        };
        let (contre, loin) = ((2, 0), (0, 4));
        let nu = pression(&[BOTTES], 0, &[], contre).0;
        assert_eq!(pression(&[BOTTES, CAUCHEMAR], 0, &[], loin), (nu, vec![]));
        let (arme, etats) = pression(&[BOTTES, CAUCHEMAR], 0, &[], contre);
        assert_eq!(arme, pression(&[BOTTES], 100, &[], contre).0);
        assert_eq!(etats, ["Éternel Cauchemar"]);
        let (ouvert, etats) = pression(&[BOTTES, CAUCHEMAR], 0, &[dofus_build::OEIL_DU_CAUCHEMAR], contre);
        assert!(ouvert > arme);
        assert_eq!(etats, ["Éternel Cauchemar", "Œil du Cauchemar"]);
    }

    /// Un état porte son nom du jeu, celui de son sort ou celui du sort qu'il renforce ;
    /// ce qui ne sert qu'au calcul ne se montre pas.
    #[test]
    fn les_etats_portent_leur_nom_en_jeu() {
        let apres = |classe: u32, deck: &[&str], lancers: &[(&str, i16)]| {
            let gestes: Vec<Value> = lancers.iter().map(|&(s, x)| lancer(s, x, 0)).collect();
            let r = sans_refus(demande(classe, &[], deck, (0, 0), &[(1, 0), (6, 6)]), &gestes);
            (noms(&r["lanceur"]), noms(&r["ennemis"][0]))
        };
        let trois = [("tetanisation", 1), ("molosse", 1), ("radius", 1)];
        assert_eq!(apres(18, &["tetanisation", "molosse", "radius"], &trois).0, ["Forme Bestiale"]);
        let combinaison = [("lance_flamme", 1), ("onde_sismique", 1)];
        assert_eq!(
            apres(17, &["lance_flamme", "onde_sismique"], &combinaison),
            (vec!["Éruption".to_string()], vec!["Éruption".to_string()])
        );
        assert_eq!(apres(17, &["lance_flamme"], &[("lance_flamme", 1)]).1, ["Feu"]);
        let retrait = [("fleche_cinglante", 1)];
        assert_eq!(apres(9, &["fleche_cinglante"], &retrait).0, Vec::<String>::new());
        assert_eq!(apres(9, &["fleche_cinglante", "fleche_de_redemption"], &retrait).0, ["Flèche de Rédemption"]);
        assert_eq!(apres(14, &["masque_de_l_infatigable"], &[("masque_de_l_infatigable", 0)]).0, ["Intrépide"]);
        assert_eq!(apres(14, &["masque_du_psychopathe"], &[("masque_du_psychopathe", 0)]).0, ["Psychopathe"]);
        assert_eq!(apres(15, &["maree"], &[("maree", 0)]).0, ["Marée Haute"]);
        // Un ennemi au contact renforce la Muselière : le plateau le montre déjà.
        assert_eq!(apres(18, &["museliere"], &[]).0, Vec::<String>::new());
        // Ce qu'attend un coup, puis ce que ce coup a donné.
        let attend = |classe, sort: &str, coup: &str| {
            let deck = [sort, coup];
            let lancers = [(sort, 1), (coup, 1)];
            (apres(classe, &deck, &lancers[..1]).1, apres(classe, &deck, &lancers))
        };
        let voulu = |attente: &[&str], donne: &[&str], reste: &[&str]| {
            let noms = |n: &[&str]| n.iter().map(|x| x.to_string()).collect::<Vec<_>>();
            (noms(attente), (noms(donne), noms(reste)))
        };
        assert_eq!(attend(9, "tir_percant", "fleche_cinglante"), voulu(&["Tir Perçant"], &[], &[]));
        let aboie = voulu(&["Aboiement", "Inébranlable"], &["Rage"], &["Inébranlable"]);
        assert_eq!(attend(18, "aboiement", "carcasse"), aboie);
        let reste = ["Terre", "Sublimation", "Pesanteur"];
        let sublime = voulu(&["Sublimation", "Pesanteur"], &["Sublimation (Force)"], &reste);
        assert_eq!(attend(17, "sublimation", "onde_sismique"), sublime);
        // Le bonus que donne ce coup garde l'icône du sort qui l'attendait.
        let gestes = [lancer("sublimation", 1, 0), lancer("onde_sismique", 1, 0)];
        let r = sans_refus(demande(17, &[], &["sublimation", "onde_sismique"], (0, 0), &[(1, 0)]), &gestes);
        assert_eq!(r["lanceur"]["etats"][0]["dofusdb_id"], 13684);
    }

    /// Ce qu'un sort donne ou retire au tour d'après porte son nom, ce tour-là seulement.
    #[test]
    fn un_effet_du_tour_suivant_porte_le_nom_de_son_sort() {
        for (classe, sort, nom, des_le_lancer) in [
            (6, "roue_de_la_fortune", "Roue de la Fortune", true),
            (6, "odorat", "Odorat", false),
            (8, "precipitation", "Précipitation", false),
            (3, "ruee_vers_l_or", "Ruée vers l'Or", false),
        ] {
            let etats = |suite: usize| {
                let gestes = [fin(), lancer(sort, 0, 0), fin(), fin()];
                noms(&sans_refus(demande(classe, &[], &[sort], (0, 0), &[(1, 0)]), &gestes[..2 + suite])["lanceur"])
            };
            assert_eq!(etats(0).contains(&nom.to_string()), des_le_lancer, "{sort}");
            assert_eq!(etats(1), [nom], "{sort}");
            assert!(etats(2).is_empty(), "{sort} : {:?}", etats(2));
        }
    }

    /// Ce qu'une invocation donne à son lanceur porte son nom, au tour où il en profite.
    #[test]
    fn le_bonus_d_une_invocation_porte_son_nom() {
        let etats = |classe: u32, sorts: &[(&str, i16)]| {
            let deck: Vec<&str> = sorts.iter().filter(|s| s.0 != "fin").map(|s| s.0).collect();
            let gestes: Vec<Value> = sorts.iter().map(|&(s, x)| if s == "fin" { fin() } else { lancer(s, x, 0) }).collect();
            noms(&sans_refus(demande(classe, &[], &deck, (0, 0), &[(1, 1)]), &gestes)["lanceur"])
        };
        let monte = [("foreuse", 2), ("evolution", 2), ("fin", 0)];
        assert_eq!(etats(15, &monte[..1]), ["Foreuse, Évolution I"]);
        assert_eq!(etats(15, &monte[..2]), ["Foreuse, Évolution II"]);
        assert_eq!(etats(15, &monte), ["Foreuse, Évolution II", "Foreuse II"]);
        let pelle = |fins: usize| {
            let mut sorts = vec![("pelle_de_fortune", 1)];
            sorts.extend(std::iter::repeat_n(("fin", 0), fins));
            etats(3, &sorts)
        };
        assert_eq!((pelle(0), pelle(1), pelle(2).len()), (vec!["Pelle de Fortune".into()], vec!["Pelle de Fortune".into()], 0));
        let mut souffle = demande(2, &[], &["dragonnet"], (0, 0), &[(1, 1)]);
        souffle["requete"]["etats_declares"] = json!({ "souffle_du_dragonnet": 1 });
        souffle["requete"]["items"] = json!([17107, 31789, 21228, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let r = sans_refus(souffle, &[lancer("dragonnet", 2, 0), fin()]);
        assert_eq!(noms(&r["lanceur"]), ["Dragonnet", "Souffle du Dragon"]);
    }

    /// La Gardienne donne 1 PM au Steamer pour le tour qui suit celui où il l'a laissée à
    /// l'Évolution III ; surtensée, elle redescend, et ne donne plus rien ensuite.
    #[test]
    fn une_gardienne_evoluee_donne_un_pm() {
        let tours = |monte: &str, quand: &[usize]| -> Vec<(u64, Vec<String>)> {
            let mut gestes = vec![lancer("gardienne", 2, 0)];
            (0..4)
                .map(|tour| {
                    if quand.contains(&tour) {
                        gestes.push(lancer(monte, 2, 0));
                    }
                    let r = sans_refus(demande(15, &[], &["gardienne", monte], (0, 0), &[(1, 1)]), &gestes);
                    gestes.push(fin());
                    (r["pm"]["tour"].as_u64().unwrap(), noms(&r["lanceur"]))
                })
                .collect()
        };
        let pm = |t: &[(u64, Vec<String>)]| t.iter().map(|t| t.0).collect::<Vec<_>>();
        let monte = tours("evolution", &[0, 1]);
        assert_eq!(pm(&monte), [3, 3, 4, 4]);
        assert_eq!(monte[1].1, ["Gardienne, Évolution III"], "rien à l'Évolution II");
        assert_eq!(monte[2].1, ["Gardienne, Évolution III", "Gardienne III"]);
        assert_eq!(pm(&tours("surtension", &[1])), [3, 3, 4, 3]);
    }

    /// Un sort qui tient plusieurs compteurs ne s'affiche qu'une fois, un compteur qui
    /// passe d'un tour à l'autre se compte en entier, et un bonus permanent se tait.
    #[test]
    fn un_etat_par_nom() {
        let etat = |r: &Value, nom: &str| {
            let etats = r["lanceur"]["etats"].as_array().unwrap();
            let vus: Vec<&Value> = etats.iter().filter(|e| e["nom"] == nom).collect();
            assert!(vus.len() <= 1, "{nom} : {vus:?}");
            vus.first().map(|e| e["valeur"].clone())
        };
        let d = demande(17, &[], &["lance_flamme", "ether", "surcharge_runique"], (0, 0), &[(1, 0), (2, 0)]);
        let r = sans_refus(d, &[lancer("lance_flamme", 1, 0), fin(), lancer("lance_flamme", 1, 0), lancer("ether", 1, 0)]);
        assert_eq!(etat(&r, "Surcharge Runique"), Some(json!(3)));
        let r = sans_refus(demande(8, &[THANATENA], &["pression"], (0, 0), &[(1, 0)]), &[]);
        assert_eq!(r["lanceur"]["etats"], json!([]));
    }

    /// La valeur de chaque état du lanceur, et les tours qui lui restent.
    fn cumuls_et_tours(r: &Value) -> Vec<(u64, Option<u64>)> {
        let etats = r["lanceur"]["etats"].as_array().unwrap().iter();
        etats.map(|e| (e["valeur"].as_u64().unwrap(), e["tours"].as_u64())).collect()
    }

    /// Les cumuls d'un sort qui ne partent pas ensemble s'affichent à part, chacun avec les
    /// tours qui lui restent. Au plafond, le plus ancien laisse sa place.
    #[test]
    fn chaque_cumul_affiche_ses_tours() {
        let depart = || demande(11, &[], &["furie"], (0, 0), &[(6, 0), (1, 0)]);
        let etats = |gestes: &[Value]| cumuls_et_tours(&sans_refus(depart(), gestes));
        let furie = || lancer("furie", 1, 0);
        assert_eq!(etats(&[furie(), furie()]), [(2, Some(2))]);
        let deux = [(1, Some(1)), (1, Some(2))];
        assert_eq!(etats(&[furie(), fin(), furie()]), deux);
        assert_eq!(etats(&[furie(), fin(), furie(), fin(), furie()]), deux);
        assert_eq!(etats(&[furie(), fin(), furie(), fin(), fin()]), [(1, Some(0))]);
    }

    /// Une carte en main s'affiche sous son nom, et la combinaison d'une Main jouée tant
    /// qu'elle compte : ce tour-ci et les deux suivants.
    #[test]
    fn les_cartes_et_les_mains_jouees_s_affichent() {
        let deck = ["reflexes", "griffe_de_ceangal", "coussinets", "toupet", "jass", "bonne_pioche"];
        let etats = |gestes: &[Value]| -> Vec<String> {
            let r = sans_refus(demande(6, &[], &deck, (0, 0), &[(5, 5)]), gestes);
            assert_eq!(r["ennemis"][0]["etats"], json!([]));
            let dit = |e: &Value| format!("{} {} {}", e["nom"].as_str().unwrap(), e["valeur"], e["tours"]);
            r["lanceur"]["etats"].as_array().unwrap().iter().map(dit).collect()
        };
        let mut gestes = vec![lancer("toupet", 0, 3), lancer("coussinets", 0, 3)];
        assert_eq!(etats(&gestes), ["Roi de Pique 1 null", "As de Pique 1 null"]);
        gestes.extend([fin(), lancer("reflexes", 0, 0), lancer("griffe_de_ceangal", 0, 3)]);
        assert_eq!(etats(&gestes).len(), 4);
        gestes.push(lancer("jass", 0, 3));
        for tours in ["2", "1", "0"] {
            assert_eq!(etats(&gestes), [format!("Suite Royale de Pique null {tours}")]);
            gestes.push(fin());
        }
        assert!(etats(&gestes).is_empty());
        assert_eq!(etats(&[lancer("bonne_pioche", 0, 0), lancer("bonne_pioche", 0, 0)]), ["Cartes au hasard 2 null"]);
    }

    /// Un bonus qui attend son tour ne s'affiche qu'aux tours où il vaut, une charge par
    /// lancer qui en donne un.
    #[test]
    fn un_bonus_attendu_s_affiche_a_son_tour() {
        // Lancé au premier et au troisième tour : ce que montre l'ouverture de chaque tour.
        let etats = |sort: &str| -> Vec<Vec<(u64, Option<u64>)>> {
            let lance = lancer(sort, 6, 0);
            let suite = [lance.clone(), fin(), fin(), lance, fin(), fin(), fin(), fin()];
            let ouvertures = (0..=suite.len()).filter(|&n| n > 0 && suite[n - 1]["geste"] == "fin_de_tour");
            let jouer = |n: usize| sans_refus(demande(9, &[], &[sort], (0, 0), &[(6, 0)]), &suite[..n]);
            ouvertures.map(|n| cumuls_et_tours(&jouer(n))).collect()
        };
        let un = |tours: u64| vec![(1, Some(tours))];
        assert_eq!(etats("fleche_punitive"), [un(1), un(0), un(1), un(0), vec![], vec![]]);
        assert_eq!(etats("fleche_d_expiation"), [vec![], un(0), vec![], vec![(2, Some(0))], vec![], un(0)]);
    }

    /// Le Crocobur vole à la fin du tour ce qui est au contact à ce moment.
    #[test]
    fn le_crocobur_mord_en_fin_de_tour() {
        let d = || demande(8, &[CROCOBUR], &["pression"], (0, 0), &[(2, 0), (0, 5)]);
        let r = sans_refus(d(), &[fin(), marcher(1, 0), fin()]);
        assert_eq!(coups(&r["gestes"][0], 0), []);
        assert_eq!((coups(&r["gestes"][2], 0).len(), coups(&r["gestes"][2], 1).len()), (1, 0));
        assert_eq!(coups(&r["gestes"][2], 0)[0].0, "objet_crocobur");
        assert_eq!(coups(&r["gestes"][2]["debut"], 0), []);
    }

    /// Éteinte, étendue ou donnée, la Bellaura le montre et ferme les sorts qui
    /// l'excluent, le temps du tour.
    #[test]
    fn la_bellaura_ferme_des_sorts() {
        let deck =
            ["ouroboros", "extension_du_territoire", "concorde", "ovation", "poing_du_dragon", "ziggourat", "horion"];
        let suivie = |gestes: &[Value]| {
            let gestes = [&[fin()], gestes].concat();
            let r = sans_refus(demande(21, &[], &deck, (0, 0), &[(5, 0)]), &gestes);
            let fermes = deck.into_iter().filter(|s| refus_dans_la_barre(&r, s)["motif"] == "condition");
            (noms(&r["lanceur"]).join(", "), fermes.collect::<Vec<_>>())
        };
        for (geste, etat, fermes) in [
            (
                lancer("ouroboros", 0, 0),
                "Ouroboros",
                &["extension_du_territoire", "concorde", "ovation", "ziggourat"][..],
            ),
            (lancer("extension_du_territoire", 0, 0), "Extension du Territoire", &["ziggourat"]),
            (lancer("concorde", 5, 0), "Bellaura détachée", &["ovation", "poing_du_dragon"]),
        ] {
            assert_eq!(suivie(&[geste.clone()]), (etat.to_string(), fermes.to_vec()));
            assert_eq!(suivie(&[geste, fin()]), (String::new(), Vec::new()));
        }
    }

    /// Un état qui retient se montre, arrête une poussée et ses dommages, et ferme les
    /// sorts qui l'excluent, le temps du tour.
    #[test]
    fn un_etat_qui_retient_dure_le_tour() {
        let joues = |classe: u32, gestes: &[&Value]| {
            let deck = if classe == 11 { ["pilori", "hostilite"] } else { ["ataraxie", "transhumance"] };
            let gestes: Vec<Value> = gestes.iter().map(|&g| g.clone()).collect();
            joue(demande(classe, &[], &deck, (3, 0), &[(6, 0)]), &gestes)
        };
        let percute = |fait: &Value| coups(fait, 0).iter().any(|c| c.1 == "poussee");

        let (retient, pousse) = (&lancer("pilori", 6, 0), &lancer("hostilite", 6, 0));
        let libre = joues(11, &[pousse]);
        assert_eq!((places(&libre)[1], percute(&libre["gestes"][0])), (&json!([7, 0]), true));
        let retenu = joues(11, &[retient, pousse]);
        assert_eq!((places(&retenu)[1], percute(&retenu["gestes"][1])), (&json!([6, 0]), false));
        assert_eq!(noms(&retenu["ennemis"][0]), ["Indéplaçable"]);
        assert_eq!(retenu["ennemis"][0]["etats"][0]["tours"], 0);
        let ensuite = joues(11, &[retient, &fin(), pousse]);
        assert_eq!((places(&ensuite)[1], noms(&ensuite["ennemis"][0]).len()), (&json!([7, 0]), 0));

        let (alourdit, saute) = (&lancer("ataraxie", 3, 0), &lancer("transhumance", 3, 3));
        let lourd = joues(1, &[alourdit]);
        assert_eq!(noms(&lourd["lanceur"]).last().unwrap(), "Pesanteur");
        assert_eq!(noms(&lourd["ennemis"][0]).len(), 0);
        assert_eq!(refus_dans_la_barre(&lourd, "transhumance")["motif"], "condition");
        assert_eq!(joues(1, &[alourdit, saute])["refus"]["motif"], "condition");
        let ensuite = joues(1, &[alourdit, &fin(), saute]);
        assert_eq!((&ensuite["refus"], places(&ensuite)[0]), (&Value::Null, &json!([3, 3])));
    }

    /// Des combats de quelques tours, dans un ordre qui change d'une partie à l'autre :
    /// chaque coup tient dans sa fourchette, et chaque ennemi a pris la somme des siens.
    #[test]
    fn un_coup_tient_dans_sa_fourchette() {
        let partie = |classe: u32, saut: usize| -> usize {
            let regles = crate::solve::load_ruleset(classe).unwrap();
            let deck: Vec<&str> = regles.spells.iter().skip(saut * 11).take(24).map(|s| s.id.as_str()).collect();
            let d = demande(classe, &[], &deck, (0, 0), &[(1, 0), (2, 1), (4, 0)]);
            let mut gestes: Vec<Value> = Vec::new();
            for pas in 0..14 {
                let r = sans_refus(d.clone(), &gestes);
                let libres: Vec<&Value> =
                    r["sorts"].as_array().unwrap().iter().filter(|s| s["refus"].is_null()).map(|s| &s["id"]).collect();
                let joue_ce_tour = gestes.iter().rev().take_while(|g| g["geste"] == "lancer").count();
                let suivant = (0..libres.len()).map(|i| libres[(pas * 5 + saut + i) % libres.len()]).find_map(|sort| {
                    let mut d = d.clone();
                    d["en_main"] = sort.clone();
                    let r = sans_refus(d, &gestes);
                    let vises = r["en_main"]["vises"].as_object().unwrap();
                    let (cle, _) = vises.iter().max_by_key(|(_, v)| v["degats"].as_array().map_or(0, Vec::len))?;
                    let (x, y) = cle.split_once(',').unwrap();
                    Some(lancer(sort.as_str().unwrap(), x.parse().unwrap(), y.parse().unwrap()))
                });
                gestes.push(suivant.filter(|_| joue_ce_tour < 5).unwrap_or_else(fin));
            }
            let r = sans_refus(d, &gestes);
            let faits = r["gestes"].as_array().unwrap();
            let coups: Vec<&Value> =
                faits.iter().flat_map(|f| [f, &f["debut"]]).filter_map(|f| f["coups"].as_array()).flatten().collect();
            for c in &coups {
                let degats = c["degats"].as_f64().unwrap();
                let haut = c["critique"][1].as_f64().unwrap_or(0.0).max(c["normal"][1].as_f64().unwrap());
                let bas = c["normal"][0].as_f64().unwrap();
                assert!(bas <= degats && degats < haut + 1.0, "{classe} : {c}");
            }
            for (e, ennemi) in r["ennemis"].as_array().unwrap().iter().enumerate() {
                let somme: f64 = coups.iter().filter(|c| c["ennemi"] == e).map(|c| c["degats"].as_f64().unwrap()).sum();
                assert!((ennemi["degats"].as_f64().unwrap() - somme).abs() < 0.01, "{classe}, ennemi {e}");
            }
            coups.len()
        };
        let partie = &partie;
        let coups: usize = std::thread::scope(|s| {
            let parties: Vec<_> = crate::solve::CLASSES
                .iter()
                .flat_map(|(id, _, _)| (0..3).map(move |saut| s.spawn(move || partie(*id, saut))))
                .collect();
            parties.into_iter().map(|p| p.join().unwrap()).sum()
        });
        assert!(coups > 550, "{coups} coups");
    }

    /// Aucune classe ne refuse un combat, et ce que montre le sort en main est ce que
    /// donne le lancer.
    #[test]
    fn chaque_sort_fait_ce_qu_il_annonce() {
        let classe = |classe: u32| -> usize {
            let regles = crate::solve::load_ruleset(classe).unwrap();
            let mut lances = 0;
            for deck in regles.spells.chunks(24) {
                let deck: Vec<&str> = deck.iter().map(|s| s.id.as_str()).collect();
                for sort in &deck {
                    let mut d = demande(classe, &[], &deck, (0, 0), &[(1, 0), (3, 0), (3, 1)]);
                    d["en_main"] = json!(sort);
                    let r = joue(d.clone(), &[]);
                    let vises = r["en_main"]["vises"].as_object().unwrap();
                    let touches = |v: &Value| v["degats"].as_array().map_or(0, Vec::len);
                    let Some((cle, vise)) = vises.iter().max_by_key(|(_, v)| touches(v)) else { continue };
                    let (x, y) = cle.split_once(',').unwrap();
                    let fait = sans_refus(d, &[lancer(sort, x.parse().unwrap(), y.parse().unwrap())]);
                    assert_eq!(fait["gestes"][0]["deplacements"], vise["deplacements"], "{classe}, {sort}");
                    for p in vise["degats"].as_array().unwrap() {
                        let e = p["ennemi"].as_u64().unwrap() as usize;
                        assert_eq!(p["degats"], fait["ennemis"][e]["degats"], "{classe}, {sort}");
                    }
                    lances += 1;
                }
            }
            lances
        };
        let lances: usize = std::thread::scope(|s| {
            let classes: Vec<_> = crate::solve::CLASSES.iter().map(|(id, _, _)| s.spawn(move || classe(*id))).collect();
            classes.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert!(lances > 500, "{lances} sorts lancés");
    }

    const PIEGES: [&str; 13] = [
        "piege_sournois",
        "piege_d_immobilisation",
        "piege_repulsif",
        "piege_fangeux",
        "piege_insidieux",
        "piege_effroyable",
        "piege_mortel",
        "piege_scelerat",
        "piege_a_fragmentation",
        "piege_de_derive",
        "piege_funeste",
        "calamite",
        "fosse_commune",
    ];

    /// Ce que valent les coups d'une origine reçus par un ennemi.
    fn jets(fait: &Value, ennemi: usize, origine: &str) -> (i64, i64) {
        let coups = fait["coups"].as_array().unwrap().iter();
        let siens = coups.filter(|c| c["ennemi"] == ennemi && c["origine"] == origine);
        siens.fold((0, 0), |(a, b), c| (a + c["normal"][0].as_i64().unwrap(), b + c["normal"][1].as_i64().unwrap()))
    }

    /// Peur amène l'ennemi sur chaque piège du Sram : il y prend ce que dit KrozTrap, sans
    /// critique, et le piège quitte le sol.
    #[test]
    fn un_piege_frappe_comme_dans_kroztrap() {
        for piege in PIEGES {
            let d = demande(4, &[], &[piege, "peur"], (0, 0), &[(1, 0), (6, 6)]);
            let r = sans_refus(d.clone(), &[lancer(piege, 3, 0), lancer("peur", 3, 0)]);
            let (pose, peur) = (&r["gestes"][0], &r["gestes"][1]);
            let rien = json!([]);
            assert_eq!([&pose["coups"], &pose["pieges"], &r["pieges"]], [&rien; 3], "{piege}");
            assert_eq!(peur["pieges"], json!([{ "sort": piege, "case": [3, 0], "apres": 1 }]));
            let poses = json!([{ "sort": piege, "case": [3, 0] }]);
            let mut reseau = json!({ "lanceur": [0, 0], "entree": [3, 0], "poses": poses });
            for champ in ["class", "level", "items", "invested"] {
                reseau[champ] = d["requete"][champ].clone();
            }
            // Deux pièges sans dégâts, que KrozTrap ne pose pas.
            let Ok(texte) = crate::reseau::reseau_json(&serde_json::from_value(reseau).unwrap()) else {
                assert_eq!(jets(peur, 0, "piege"), (0, 0), "{piege}");
                continue;
            };
            let kroztrap: Value = serde_json::from_str(&texte).unwrap();
            let etapes = kroztrap["chaine"]["etapes"].as_array().unwrap().iter().filter(|e| e["quoi"] == "degats");
            let dits: Vec<(i64, i64)> =
                etapes.map(|e| (e["degats"][0].as_i64().unwrap(), e["degats"][1].as_i64().unwrap())).collect();
            assert_eq!(vec![jets(peur, 0, "piege")], dits, "{piege}");
            // Une poussée du piège qui bute sur le lanceur est à son compte aussi.
            for c in peur["coups"].as_array().unwrap() {
                assert_eq!((&c["source"], &c["critique"]), (&json!(piege), &Value::Null));
                assert!(c["origine"] == "piege" || (piege == "piege_repulsif" && c["origine"] == "poussee"), "{c}");
            }
        }
    }

    /// Chaque piège qui part renforce la Chausse-trappe de 8 dégâts de base, cinq fois au
    /// plus, d'un tour à l'autre, jusqu'à ce qu'elle parte. Ce que le joueur déclare pour la
    /// Rotation ne compte pas.
    #[test]
    fn les_pieges_partis_renforcent_la_chausse_trappe() {
        let deck = ["piege_repulsif", "piege_fangeux", "chausse_trappe", "peur"];
        let base = |r: &Value| coups(r["gestes"].as_array().unwrap().last().unwrap(), 0).last().unwrap().2;
        let mut d = demande(4, &[], &deck, (0, 0), &[(1, 0)]);
        d["requete"]["etats_declares"] = json!({ "pieges_declenches": 5 });
        let nue = sans_refus(d.clone(), &[lancer("chausse_trappe", 1, 0)]);
        assert_eq!(noms(&nue["lanceur"]), Vec::<String>::new());
        // La Force compte sur les dégâts de base ajoutés : 28 de base sans piège.
        let par_point = base(&nue) as f64 / 28.0;
        let pieges = [lancer("piege_fangeux", 3, 0), lancer("peur", 3, 0)];
        let un = sans_refus(d.clone(), &pieges);
        let porte = &un["lanceur"]["etats"][0];
        assert_eq!((&porte["nom"], &porte["valeur"]), (&json!("Chausse-trappe"), &json!(1)));
        let ensuite = [&pieges[..], &[fin(), lancer("chausse_trappe", 3, 0), lancer("chausse_trappe", 3, 0)]].concat();
        let r = sans_refus(d, &ensuite);
        let (renforcee, epuisee) = (coups(&r["gestes"][3], 0)[0].2, coups(&r["gestes"][4], 0)[0].2);
        assert!((renforcee as f64 - 36.0 * par_point).abs() < 2.0, "{renforcee}, {par_point} par point");
        assert_eq!((epuisee, noms(&r["lanceur"])), (base(&nue), vec![]));

        // Six pièges autour d'une même case : il y entre, et tous partent.
        let deck = ["piege_sournois", "piege_repulsif", "piege_de_derive", "piege_insidieux", "chausse_trappe"];
        let autour = [(0, 1, 0), (1, 2, 0), (1, 1, 1), (2, 2, 1), (2, 2, -1), (3, 0, 1)];
        let mut gestes = autour.map(|(sort, x, y)| lancer(deck[sort], x, y)).to_vec();
        gestes.push(marcher(1, 0));
        let r = sans_refus(demande(4, &[], &deck, (0, 0), &[(6, 6)]), &gestes);
        assert_eq!(r["gestes"][6]["pieges"].as_array().unwrap().len(), 6);
        assert_eq!(r["lanceur"]["etats"][0]["valeur"], json!(5));
    }

    /// Chaque sort garde les siens jusqu'à son lancer : la Perfidie coûte un PA de moins, la
    /// Marque Mortuaire et les Toxines montent d'un palier.
    #[test]
    fn chaque_sort_garde_ses_pieges_partis() {
        let deck = ["piege_fangeux", "peur", "perfidie", "marque_mortuaire", "toxines"];
        let joue = |gestes: &[Value]| sans_refus(demande(4, &[], &deck, (0, 0), &[(1, 0)]), gestes);
        let cout = |r: &Value| r["sorts"][2]["cout"].clone();
        let etats = |r: &Value| -> Vec<(String, Value, Value)> {
            let e = r["ennemis"][0]["etats"].as_array().unwrap().iter();
            e.map(|e| (e["nom"].as_str().unwrap().to_string(), e["valeur"].clone(), e["tours"].clone())).collect()
        };
        let piege = [lancer("piege_fangeux", 3, 0), lancer("peur", 3, 0)];
        let suite = |fin: &[Value]| joue(&[&piege[..], fin].concat());
        let parti = suite(&[]);
        assert_eq!((noms(&parti["lanceur"]), cout(&parti)), (vec!["Perfidie".into(), "Marque Mortuaire".into()], json!(5)));

        let marque = suite(&[marcher(2, 0), lancer("marque_mortuaire", 3, 0)]);
        assert_eq!((noms(&marque["lanceur"]), cout(&marque)), (vec!["Perfidie".into()], json!(5)));
        assert_eq!(etats(&marque), [("Marque Mortuaire".into(), Value::Null, json!(1))]);
        let frappee = suite(&[marcher(2, 0), lancer("marque_mortuaire", 3, 0), lancer("perfidie", 3, 0), fin()]);
        assert_eq!((noms(&frappee["lanceur"]), cout(&frappee)), (vec![], json!(6)));
        // La marque du tour précédent garde son nom et son sort.
        assert_eq!(etats(&frappee), [("Marque Mortuaire".into(), Value::Null, json!(0))]);
        assert_eq!(frappee["ennemis"][0]["etats"][0]["dofusdb_id"], 14313);

        // 104 % après un piège, 102 % sans.
        let base = |r: &Value, geste: usize| coups(&r["gestes"][geste], 0)[0].2 as f64;
        let sans = joue(&[lancer("marque_mortuaire", 1, 0), lancer("perfidie", 1, 0)]);
        let rapport = base(&frappee, 4) / base(&sans, 1);
        assert!((rapport - 1.04 / 1.02).abs() < 0.004, "{rapport}");

        let toxines = joue(&[lancer("toxines", 1, 0), piege[0].clone(), piege[1].clone()]);
        assert_eq!(etats(&toxines), [("Toxines".into(), json!(2), json!(1))]);
    }

    /// Le coup d'un piège est de mêlée ou à distance selon les places du moment où il tombe,
    /// pas selon celles d'avant le lancer.
    #[test]
    fn un_piege_frappe_de_la_ou_il_amene() {
        let coup = |deck: &[&str], ennemi: (i16, i16), gestes: &[Value], ajout: Value| {
            let mut d = demande(4, &[], deck, (0, 0), &[ennemi]);
            d["requete"]["ajout"] = ajout;
            jets(sans_refus(d, gestes)["gestes"].as_array().unwrap().last().unwrap(), 0, "piege").0 as f64
        };
        let melee = json!({ "stat": "melee", "montant": 50 });
        // Le Scélérat amène à son contact un ennemi qui se tenait à trois cases, puis le
        // frappe ; Peur éloigne sur le Fangeux celui qui était au contact.
        let attire = [lancer("piege_scelerat", 1, 0), marcher(1, 0)];
        let eloigne = [lancer("piege_fangeux", 3, 0), lancer("peur", 3, 0)];
        let [pres, pres_nu] = [melee.clone(), Value::Null].map(|a| coup(&["piege_scelerat"], (4, 0), &attire, a));
        assert!((pres / pres_nu - 1.5).abs() < 0.03, "{pres} pour {pres_nu}");
        let [loin, loin_nu] = [melee, Value::Null].map(|a| coup(&["piege_fangeux", "peur"], (1, 0), &eloigne, a));
        assert_eq!(loin, loin_nu);
    }

    /// La poussée d'un piège qui bute arme le Dofus Cauchemar, comme celle d'un sort.
    #[test]
    fn un_piege_arme_le_cauchemar() {
        for (voisin, etats) in [((2, -2), vec!["Éternel Cauchemar"]), ((4, 4), vec![])] {
            // Peur amène l'ennemi à côté du centre du piège, qui le repousse de deux cases.
            let d = demande(4, &[CAUCHEMAR], &["piege_repulsif", "peur"], (0, 0), &[(1, 0), voisin]);
            let r = sans_refus(d, &[lancer("piege_repulsif", 2, 1), lancer("peur", 3, 0)]);
            assert_eq!(r["pieges"], json!([]));
            assert_eq!(noms(&r["lanceur"]), etats, "{voisin:?} : {}", r["gestes"][1]);
        }
    }

    /// La Concentration de Chakra répond à chaque dégât de piège, un vol par coup, et pas à
    /// un poison ni à un sort.
    #[test]
    fn le_chakra_repond_a_chaque_degat_de_piege() {
        let deck = ["concentration_de_chakra", "piege_fangeux", "piege_insidieux", "piege_repulsif", "peur"];
        let d = |premier: &str| {
            let d = demande(4, &[], &deck, (0, 0), &[(1, 0)]);
            let marque = [fin(), lancer("concentration_de_chakra", 1, 0), lancer(premier, 3, 0), lancer("peur", 3, 0)];
            sans_refus(d, &[&marque[..], &[fin()]].concat())
        };
        let vols = |fait: &Value| coups(fait, 0).iter().filter(|c| c.0 == "concentration_de_chakra").count();
        for piege in ["piege_fangeux", "piege_insidieux"] {
            let r = d(piege);
            let peur = &r["gestes"][3];
            assert_eq!((coups(peur, 0).len(), vols(peur)), (2, 1), "{piege}");
            // Le vol suit le coup qui le déclenche.
            assert_eq!(coups(peur, 0)[1].0, "concentration_de_chakra");
            assert_eq!(noms(&r["ennemis"][0]), Vec::<String>::new());
        }
        // Le poison de l'Insidieux tombe au début du tour suivant, au compte du piège.
        let debut = &d("piege_insidieux")["gestes"][4]["debut"];
        assert_eq!((coups(debut, 0).len(), vols(debut)), (1, 0));
        assert_eq!(coups(debut, 0)[0].0, "piege_insidieux");
    }

    /// Vendetta du Crâ frappe, attire, puis augmente de 10 % les dommages subis ensuite.
    #[test]
    fn vendetta_augmente_les_dommages_apres_son_coup() {
        let d = || demande(9, &[], &["vendetta", "fleche_de_recul", "fleche_glacee"], (0, 0), &[(2, 0)]);
        let nu = sans_refus(d(), &[lancer("fleche_glacee", 2, 0)]);
        let gestes = [lancer("vendetta", 4, 0), lancer("fleche_de_recul", 2, 0), lancer("fleche_glacee", 4, 0)];
        let r = sans_refus(d(), &gestes);
        let recul = &r["gestes"][1];
        assert_eq!(recul["pieges"], json!([{ "sort": "vendetta", "case": [4, 0], "apres": 1 }]));
        assert_eq!(coups(recul, 0).iter().map(|c| c.0).collect::<Vec<_>>(), ["fleche_de_recul", "vendetta"]);
        let (sans, avec) = (coups(&nu["gestes"][0], 0)[0].2, coups(&r["gestes"][2], 0)[0].2);
        assert!((avec as f64 - sans as f64 * 1.1).abs() <= 1.0, "{avec} contre {sans}");
        assert_eq!(noms(&r["ennemis"][0]), ["Vendetta"]);
        // Encore tout le tour suivant, et plus après.
        let suivants = |tours: usize| {
            let gestes = [&gestes[..2], &vec![fin(); tours], &[lancer("fleche_glacee", 4, 0)]].concat();
            coups(sans_refus(d(), &gestes)["gestes"].as_array().unwrap().last().unwrap(), 0)[0].2
        };
        assert_eq!((suivants(1), suivants(2)), (avec, sans));
        // Le piège frappe dans le meilleur élément du lanceur.
        let [agile, fort] = ["agility", "strength"].map(|stat| {
            let mut d = d();
            d["requete"]["invested"] = json!({ stat: 400 });
            coups(&sans_refus(d, &gestes[..2])["gestes"][1], 0)[1].2
        });
        assert_eq!(agile, fort);
    }

    /// Un piège veut un centre libre, sans pièce ni autre centre, et reste au sol d'un tour
    /// à l'autre.
    #[test]
    fn un_piege_garde_sa_case() {
        let d = || demande(4, &[], &["piege_fangeux", "piege_repulsif", "calamite"], (0, 0), &[(3, 0)]);
        let pose = [lancer("piege_fangeux", 2, 0), fin()];
        let r = sans_refus(d(), &pose);
        let au_sol = json!([{
            "sort": "piege_fangeux", "nom": "Piège Fangeux", "dofusdb_id": 12916, "case": [2, 0], "zone": [[2, 0]],
        }]);
        assert_eq!(r["pieges"], au_sol);
        for (sort, x, motif) in [("piege_repulsif", 2, "case_piegee"), ("piege_repulsif", 3, "case_occupee")] {
            let r = joue(d(), &[&pose[..], &[lancer(sort, x, 0)]].concat());
            assert_eq!((&r["refus"]["motif"], &r["pieges"]), (&json!(motif), &au_sol), "{sort} en {x}");
        }
        // Deux zones peuvent se recouvrir : seul le centre est pris.
        let r = sans_refus(d(), &[&pose[..], &[lancer("calamite", 2, 1)]].concat());
        assert_eq!(r["pieges"][1]["zone"].as_array().unwrap().len(), 9);
        // Le sort en main le dit case par case, et montre ce que le piège couvrirait.
        let mut d = d();
        d["en_main"] = json!("piege_repulsif");
        let main = &joue(d, &pose)["en_main"];
        assert_eq!((&main["refuses"]["2,0"]["motif"], &main["vises"]["2,0"]), (&json!("case_piegee"), &Value::Null));
        assert_eq!(main["vises"]["2,1"]["zone"].as_array().unwrap().len(), 5);
    }

    /// Un lanceur qui marche sur un piège le fait partir et s'y arrête ; une pièce posée à la
    /// main n'en déclenche aucun.
    #[test]
    fn une_case_piegee_arrete_la_marche() {
        let d = || demande(4, &[], &["piege_fangeux", "piege_d_immobilisation"], (0, 0), &[(2, 1)]);
        let pose = lancer("piege_fangeux", 1, 0);
        let r = sans_refus(d(), &[pose.clone()]);
        let chemin = |case: Value| {
            let m = r["marche"].as_array().unwrap().iter().find(|m| m["case"] == case);
            m.map(|m| m["chemin"].as_array().unwrap().len())
        };
        // On peut s'y rendre, pas le traverser.
        assert_eq!((chemin(json!([1, 0])), chemin(json!([2, 0]))), (Some(1), None));
        assert_eq!(chemin(json!([1, 1])), Some(2));

        let r = sans_refus(d(), &[pose.clone(), marcher(1, 0)]);
        assert_eq!((&r["pieges"], places(&r)[0], &r["pm"]["reste"]), (&json!([]), &json!([1, 0]), &json!(2)));
        assert_eq!((coups(&r["gestes"][1], 0), &r["gestes"][1]["pieges"][0]["apres"]), (vec![], &json!(1)));

        let place = |ennemi: Value| json!({ "geste": "placer", "ennemi": ennemi, "case": [1, 0] });
        for qui in [json!(0), Value::Null] {
            let r = sans_refus(d(), &[pose.clone(), place(qui.clone())]);
            assert_eq!(r["pieges"].as_array().unwrap().len(), 1, "{qui}");
        }
    }

    /// Les Bottes du Cul Botté poussent au début et à la fin du tour : le piège où elles
    /// amènent un ennemi part à ce moment.
    #[test]
    fn les_bottes_poussent_dans_un_piege() {
        let d = demande(4, &[BOTTES], &["piege_fangeux"], (0, 0), &[(1, 0)]);
        let r = sans_refus(d, &[lancer("piege_fangeux", 4, 0), marcher(2, 0), fin()]);
        let tour = &r["gestes"][2];
        assert_eq!((&tour["pieges"][0]["sort"], places(&r)[1]), (&json!("piege_fangeux"), &json!([4, 0])));
        assert_eq!(coups(tour, 0).iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(), [("piege_fangeux", "piege")]);
        assert_eq!(coups(&tour["debut"], 0), []);
    }

    /// Un glyphe se montre où il est posé, avec sa zone et les tours qui lui restent, et
    /// personne ne le porte. Une frappe différée laissée au sol aussi.
    #[test]
    fn ce_qui_est_au_sol_se_montre() {
        let d = || demande(1, &[], &["terre_brulee"], (0, 0), &[(4, 1), (7, 0)]);
        let pose = [lancer("terre_brulee", 3, 0)];
        let r = sans_refus(d(), &pose);
        let sol = &r["sol"][0];
        assert_eq!(r["sol"].as_array().unwrap().len(), 1);
        let sort = (&sol["sort"], &sol["nom"], &sol["dofusdb_id"]);
        assert_eq!(sort, (&json!("terre_brulee"), &json!("Terre Brûlée"), &json!(12985)));
        assert_eq!((&sol["case"], &sol["tours"], &sol["differe"]), (&json!([3, 0]), &json!(1), &json!(false)));
        assert_eq!(sol["zone"].as_array().unwrap().len(), 25);
        for porteur in [&r["lanceur"], &r["ennemis"][0]] {
            assert!(!noms(porteur).contains(&"Terre Brûlée".to_string()), "{porteur}");
        }
        assert_eq!(r["gestes"][0]["coups"], json!([]));

        let r = sans_refus(d(), &[&pose[..], &[fin()]].concat());
        let debut = &r["gestes"][1]["debut"];
        assert_eq!(coups(debut, 0).iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(), [("terre_brulee", "etat")]);
        assert_eq!(coups(debut, 1), []);
        assert_eq!(r["sol"][0]["tours"], 0);
        let r = sans_refus(d(), &[&pose[..], &[fin(), fin()]].concat());
        assert_eq!((coups(&r["gestes"][2]["debut"], 0).len(), &r["sol"]), (1, &json!([])));

        // Au bord du terrain, elle s'arrête avec lui.
        let d = demande(1, &[], &["terre_brulee"], (4, 0), &[(0, 0)]);
        let au_bord = sans_refus(d, &[lancer("terre_brulee", 7, 0)]);
        assert_eq!(au_bord["sol"][0]["zone"].as_array().unwrap().len(), 15);
    }

    /// Le réglage de la rotation ne décide de rien en combat : le glyphe-aura donne à qui y
    /// passe, et à lui seul.
    #[test]
    fn un_glyphe_aura_donne_a_qui_le_traverse() {
        let porte = |declare: u8, gestes: &[Value]| {
            let mut d = demande(1, &[], &["paturage"], (0, 0), &[(6, 0)]);
            d["requete"]["etats_declares"] = json!({ "sur_le_glyphe_aura": declare });
            noms(&sans_refus(d, &[&[lancer("paturage", 2, 0)][..], gestes].concat())["lanceur"])
        };
        let hors = porte(0, &[]);
        let dedans = porte(0, &[marcher(1, 0)]);
        assert!(dedans.len() > hors.len(), "{hors:?} puis {dedans:?}");
        // (1, 0) est sur le chemin de (1, 1), et reste derrière lui.
        assert_eq!(porte(0, &[marcher(1, 1)]), dedans);
        assert_eq!(porte(0, &[marcher(0, 1)]), hors);
        assert_eq!((porte(1, &[]), porte(1, &[marcher(1, 0)])), (hors, dedans));
    }

    /// Le Bond, sans ligne, montre les cases où il rend vulnérable, et y laisse son état.
    #[test]
    fn un_sort_sans_ligne_montre_sa_zone() {
        let mut d = demande(8, &[], &["bond"], (0, 0), &[(3, 1), (3, 2)]);
        d["en_main"] = json!("bond");
        let r = sans_refus(d, &[]);
        let mut zone: Vec<(i64, i64)> = r["en_main"]["vises"]["3,0"]["zone"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c[0].as_i64().unwrap(), c[1].as_i64().unwrap()))
            .collect();
        zone.sort_unstable();
        assert_eq!(zone, [(2, 0), (3, -1), (3, 1), (4, 0)]);
        let d = demande(8, &[], &["bond"], (0, 0), &[(3, 1), (3, 2)]);
        let r = sans_refus(d, &[lancer("bond", 3, 0)]);
        let portent: Vec<bool> = [0, 1].map(|e| noms(&r["ennemis"][e]).contains(&"Bond".to_string())).to_vec();
        assert_eq!(portent, [true, false]);
    }
}
