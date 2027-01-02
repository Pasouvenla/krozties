//! Un combat joué geste par geste, un état par ennemi.
//!
//! La recherche compte toutes les cibles dans un même état ; ici chaque ennemi porte
//! les siens. Un lancer s'applique à chaque ennemi touché par [`Engine::appliquer`],
//! la fonction de la recherche, avec les montants de cet ennemi : son taux dans la
//! zone, ses résistances, la mêlée ou la distance selon son écart au lanceur. La part
//! du lanceur se lit ensuite sur la cible visée et vaut pour tous.
//!
//! Ce module ne connaît ni la carte ni les déplacements : l'appelant dit où chacun
//! se tient et ce qu'une poussée rencontre.

use std::cell::RefCell;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use dofus_ruleset::{PoseAuSol, RequiresAt, Scope, StateEffect};

use super::*;

/// Un ennemi sur la grille.
#[derive(Clone, Copy, Debug)]
pub struct Ennemi {
    pub case: Case,
    pub resistance: Resistance,
    /// Faux, plus rien ne l'atteint.
    pub present: bool,
}

/// D'où viennent des dégâts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origine {
    /// Les lignes du sort lancé.
    Lancer,
    /// Une poussée arrêtée par un obstacle.
    Poussee,
    /// Un état : un poison, une marque, un glyphe.
    Etat,
    /// Une frappe différée.
    Differe,
    /// Un piège qui part.
    Piege,
}

/// Des dégâts sur un ennemi, au compte du sort à qui ils reviennent.
#[derive(Clone, Debug, PartialEq)]
pub struct Coup {
    pub ennemi: usize,
    pub source: String,
    pub origine: Origine,
    /// L'espérance, celle de la rotation.
    pub degats: Damage,
    /// Du plus petit jet au plus grand, sans coup critique.
    pub normal: (i64, i64),
    /// Les mêmes sur un coup critique, quand il peut y en avoir un.
    pub critique: Option<(i64, i64)>,
}

/// Une poussée d'un lancer qui bute, pour un ennemi qui en prend les dommages : les
/// cases que l'obstacle retire, et sa place, 0 s'il est poussé, puis 1, 2, 3 dans la
/// file percutée.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Butee {
    pub ennemi: usize,
    pub cases: i32,
    pub rang: u8,
}

/// Ce qu'un lancer a fait.
#[derive(Clone, Debug, PartialEq)]
pub struct Bilan {
    /// Le sort, son mode compris.
    pub sort: String,
    pub cout: u8,
    /// Les PA qui restent, gains du lancer compris.
    pub pa: i16,
    /// Les ennemis atteints, du plus proche de l'impact au plus lointain.
    pub touches: Vec<usize>,
    pub coups: Vec<Coup>,
}

/// Qui un lancer atteindrait. Depuis une même place, deux cases au même résultat se
/// valent, à ce que le sort déplace près.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Atteinte {
    /// L'ennemi sur la case visée.
    pub vise: Option<usize>,
    /// Le plus proche de l'impact, sur qui se lit la part du lanceur.
    pub pilote: Option<usize>,
    /// Ligne par ligne, puis pour ce que le sort laisse au sol : les ennemis, et le taux
    /// auquel elle les prend.
    pub lignes: Vec<Vec<(usize, u32)>>,
    /// En masque, les glyphes qu'il déclencherait, et ceux qu'il poserait sous le lanceur,
    /// s'ils peuvent encore servir.
    pub glyphes: u64,
}

/// Où part un lancer : la case visée, et celle où le sort téléporte le lanceur, s'il en
/// change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vers {
    pub visee: Case,
    pub arrivee: Option<Case>,
}

impl From<Case> for Vers {
    fn from(visee: Case) -> Vers {
        Vers { visee, arrivee: None }
    }
}

/// Pourquoi un geste ne se fait pas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refus {
    /// Aucun sort du deck ne porte ce nom.
    SortInconnu,
    /// Le tour n'est pas commencé.
    HorsDuTour,
    Pa { cout: u8, reste: i16 },
    /// Tous les lancers du tour sont faits.
    ParTour(u8),
    /// Tous les lancers du tour sur cette cible sont faits.
    ParCible(u8),
    /// Tours à attendre.
    Relance(u8),
    /// Sa frappe différée est encore en attente sur cette cible.
    EnAttente,
    /// Un état manque, ou l'interdit.
    Condition,
    /// La case visée doit être libre.
    CaseOccupee,
    /// La case visée doit porter un ennemi.
    SansCible,
    Regles(String),
}

impl From<EngineError> for Refus {
    fn from(e: EngineError) -> Self {
        Refus::Regles(e.to_string())
    }
}

/// Un compteur porté, et combien de tours il tient après celui-ci : `None` s'il
/// reste jusqu'à ce qu'un lancer le retire. Des cumuls qui ne partent pas ensemble en
/// font autant d'entrées.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Porte {
    pub id: String,
    pub valeur: u8,
    pub tours: Option<u8>,
}

/// Où se pose une charge différée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pose {
    /// Elle rend un compteur au lanceur.
    Lanceur,
    /// Elle pose un compteur sur chaque ennemi touché.
    Touches,
    /// Elle est sur la cible visée, et frappe autour d'elle où qu'elle soit.
    Visee,
    /// Elle frappe là où le sort l'a posée.
    Sol,
    /// Elle se pose en fin de tour sous la cible, si sa condition tient alors.
    FinDeTour,
}

/// Où se pose une frappe différée : sur la cible quand un état de celle-ci
/// l'accélère ou qu'elle ne prend qu'une case, au sol quand elle a une zone.
fn pose_de(accelerated_by: bool, requires_at: RequiresAt, payload: &[LineDef]) -> Pose {
    let une_case = |l: &LineDef| l.area.as_ref().is_none_or(|a| a.shape == 'P' || a.max_targets == Some(1));
    if requires_at == RequiresAt::TurnEnd {
        Pose::FinDeTour
    } else if accelerated_by || payload.iter().all(une_case) {
        Pose::Visee
    } else {
        Pose::Sol
    }
}

/// Une charge différée du deck, dans l'ordre où le moteur les compile.
struct Charge {
    lignes: Vec<LineDef>,
    delai: u8,
    pose: Pose,
}

/// Une frappe différée posée au sol.
#[derive(Clone, Copy, Hash)]
struct AuSol {
    charge: usize,
    lanceur: Case,
    visee: Case,
    /// Débuts de tour avant qu'elle frappe.
    reste: u8,
}

/// Un glyphe, tant que l'état qui le compte tient : la case que son sort a visée, et d'où.
#[derive(Clone, Copy, Hash)]
struct Glyphe {
    etat: usize,
    lanceur: Case,
    visee: Case,
}

/// Où se pose un glyphe. `occupee` : un ennemi tient la case visée.
pub fn case_du_glyphe(pose: PoseAuSol, lanceur: Case, visee: Case, occupee: bool) -> Case {
    match pose {
        PoseAuSol::LanceurSiEnnemi if occupee => lanceur,
        PoseAuSol::LanceurSiEnnemi | PoseAuSol::CaseVisee => visee,
    }
}

/// Un état qu'un ennemi a reçu loin du centre de sa zone : la part de ses coups qu'il prend,
/// pour cent, tant qu'il ne le reçoit pas à nouveau.
#[derive(Clone, Copy, Hash)]
struct Amorti {
    ennemi: usize,
    etat: usize,
    taux: u32,
}

/// Une pose d'un état sur l'ennemi, et les bonus qu'avait alors le lanceur : ses coups les
/// gardent. Un état en a une, ou une par cumul.
#[derive(Clone, Hash)]
struct Application {
    /// Qui le porte ; pour un glyphe, personne.
    suivi: usize,
    etat: usize,
    /// Les compteurs du lanceur qui changent ces coups.
    res: [u8; MAX_RESOURCES],
    impair: bool,
    /// Les PM du tour et ceux déjà dépensés, si un de ces compteurs les suit.
    pm: (u8, u8),
    par_ennemi: Vec<ParEnnemiTouche>,
}

/// Les poses de cet état sur ce porteur, de la plus ancienne à la dernière.
fn siennes(applications: &[Application], suivi: usize, etat: usize) -> Range<usize> {
    let debut = applications.partition_point(|a| (a.suivi, a.etat) < (suivi, etat));
    let combien = applications[debut..].iter().take_while(|a| (a.suivi, a.etat) == (suivi, etat)).count();
    debut..debut + combien
}

/// D'où frappe un état : son porteur, ou la case du glyphe.
struct Foyer {
    lanceur: Case,
    centre: Case,
    porteur: Option<usize>,
}

/// Ce qu'un sort a laissé au sol et qui frappera, ou frappe déjà, qui s'y tient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reste {
    /// Le sort qui l'a posé.
    pub source: String,
    pub case: Case,
    pub zone: Vec<Case>,
    /// Pour un glyphe, combien de tours il tient après celui-ci ; pour une frappe
    /// différée, combien de tours avant qu'elle tombe.
    pub tours: u8,
    pub differe: bool,
}

/// Ce qu'un ennemi porte, avec la part du lanceur, la même chez tous.
#[derive(Clone, Copy, Hash)]
struct Suivi {
    /// L'état au début du tour, ce qu'il apporte fait.
    etat: State,
    noeud: Node,
    /// Les lancers du tour qui l'ont visé, par sort compilé.
    lances: [u8; MAX_SPELLS],
}

/// Un bonus au lanceur par ennemi touché : il garde le nombre d'ennemis du lancer
/// qui l'a donné.
#[derive(Clone, Copy, Hash)]
struct ParEnnemiTouche {
    compteur: usize,
    /// Ce qu'un ennemi vaut.
    unite: i32,
    plafond: u8,
    touches: u8,
}

/// Un bonus par ennemi que compte un état : ce ne sont pas les ennemis du lancer, mais ceux
/// que cet état vient de frapper, à l'ouverture du tour.
#[derive(Clone, Hash)]
struct ParFrappe {
    /// Le compteur du lanceur qui ouvre le bonus.
    compteur: usize,
    etat: usize,
    frappes: usize,
    /// Le compte du lancer qui a posé l'état de chaque ennemi, que ses frappes gardent.
    figees: Vec<usize>,
}

/// Les ennemis touchés, la mêlée, les PM du tour et ceux qui sont dépensés.
type CleDeMoteur = (u8, bool, u8, u8);

pub struct Combat<'r> {
    regles: &'r Ruleset,
    build: Build,
    scenario: Scenario,
    /// Chaque sort tel que le moteur le compile, dans le même ordre.
    sorts: Vec<SpellDef>,
    charges: Vec<Charge>,
    /// Les compteurs que porte la cible, en masque ; les autres sont au lanceur.
    a_la_cible: Masque,
    /// Les états qui comptent un glyphe : personne ne les porte.
    des_glyphes: Masque,
    /// Ce que des glyphes donnent au lanceur qui s'y tient : l'état, puis le compteur.
    dons: Vec<(usize, usize)>,
    /// De ces états, ceux dont un geste peut encore tirer quelque chose : le glyphe donne à
    /// qui y passe, ou un sort le déclenche.
    glyphes_utiles: Masque,
    /// Les compteurs qui comptent des ennemis : un par ennemi qui le porte.
    denombre: Masque,
    /// Les états d'un ennemi qu'une invocation attend pour le frapper.
    attendus: Masque,
    /// Les sorts lancés sur soi qui changent les états de chaque ennemi, en masque.
    sur_chacun: u32,
    /// Quels compteurs disent quels états du jeu, sur le lanceur et sur un ennemi.
    etats_du_lanceur: Map<u32, Vec<Porteur>>,
    etats_d_un_ennemi: Map<u32, Vec<Porteur>>,
    par_ennemi: Vec<ParEnnemiTouche>,
    par_frappe: Vec<ParFrappe>,
    /// Pour chaque état qui garde les bonus de son lancer, les compteurs du lanceur qui en
    /// donnent.
    gardent: Vec<Option<Vec<usize>>>,
    /// Les états dont chaque cumul a sa propre durée.
    cumulent: Masque,
    /// Les compteurs dont le bonus suit les PM du tour.
    suivent_les_pm: Masque,
    /// Les compteurs dont dépendent les dégâts de chaque sort.
    lus: Vec<Vec<usize>>,
    /// Des dégâts suivent-ils les PM du tour ?
    lit_les_pm: bool,
    /// Un lancer peut-il faire frapper un état, ou une charge en attente ?
    repond: bool,
    moteurs: RefCell<Map<CleDeMoteur, Rc<Engine>>>,
    /// Le tour en cours, ou celui qui va s'ouvrir, à partir de zéro.
    tour: u8,
    ouvert: bool,
    lanceur: Case,
    ennemis: Vec<Ennemi>,
    /// L'ennemi que porte le lanceur : il partage sa case, et aucun sort ne l'atteint.
    emmene: Option<usize>,
    pm_du_tour: u8,
    pm_depenses: u8,
    /// Un par ennemi, puis celui d'un lancer qui ne touche personne.
    suivis: Vec<Suivi>,
    au_sol: Vec<AuSol>,
    glyphes: Vec<Glyphe>,
    amortis: Vec<Amorti>,
    applications: Vec<Application>,
    /// L'aura couvre tout le terrain jusqu'au tour suivant.
    aura_partout: bool,
    /// L'ennemi qui porte l'aura jusqu'au tour suivant.
    aura_sur: Option<usize>,
    /// Les fourchettes ne se calculent pas : voir [`Combat::sans_fourchettes`].
    attendu_seul: bool,
    /// L'espérance des coups déjà chiffrés sans leurs fourchettes, par tout ce dont elle
    /// dépend.
    deja_chiffres: RefCell<Map<u64, Damage>>,
}

/// Tout ce qu'un geste change, pour y revenir : voir [`Combat::moment`].
#[derive(Clone)]
pub struct Moment {
    par_ennemi: Vec<ParEnnemiTouche>,
    par_frappe: Vec<ParFrappe>,
    tour: u8,
    ouvert: bool,
    lanceur: Case,
    ennemis: Vec<Ennemi>,
    emmene: Option<usize>,
    pm_du_tour: u8,
    pm_depenses: u8,
    suivis: Vec<Suivi>,
    au_sol: Vec<AuSol>,
    glyphes: Vec<Glyphe>,
    amortis: Vec<Amorti>,
    applications: Vec<Application>,
    aura_partout: bool,
    aura_sur: Option<usize>,
}

/// La mêlée, à une case ou moins.
fn au_contact(a: Case, b: Case) -> bool {
    a.distance(b) <= 1
}

/// Le contexte d'un coup sur une cible à cet endroit.
fn portee_du_coup(lanceur: Case, cible: Case) -> Reach {
    if au_contact(lanceur, cible) {
        Reach::Melee
    } else {
        Reach::Ranged
    }
}

impl<'r> Combat<'r> {
    /// Le combat avant son premier tour. Le placement du scénario ne sert pas : c'est
    /// l'appelant qui place.
    pub fn new(
        regles: &'r Ruleset,
        build: Build,
        scenario: Scenario,
        lanceur: Case,
        ennemis: Vec<Ennemi>,
    ) -> Result<Combat<'r>, EngineError> {
        tient_ses_compteurs(regles)?;
        let sorts: Vec<SpellDef> = build
            .deck
            .iter()
            .filter_map(|id| regles.spells.iter().find(|s| &s.id == id))
            .flat_map(SpellDef::alternatives)
            .collect();
        let pm_du_tour = build.base_mp;
        let porte_par = |id: &str| regles.resources.iter().find(|r| r.id == id).map(|r| r.scope);
        let charges = sorts
            .iter()
            .flat_map(|s| &s.effects)
            .filter_map(|e| match e {
                Effect::Schedule {
                    delay,
                    payload,
                    accelerated_by,
                    requires_at,
                    ..
                } => Some(Charge {
                    delai: delay.known().copied().unwrap_or(0),
                    pose: pose_de(!accelerated_by.is_empty(), *requires_at, payload),
                    lignes: payload.clone(),
                }),
                Effect::ScheduleGain { resource, delay, .. } => Some(Charge {
                    delai: *delay,
                    pose: if porte_par(resource) == Some(Scope::Target) { Pose::Touches } else { Pose::Lanceur },
                    lignes: Vec::new(),
                }),
                _ => None,
            })
            .collect();
        let masque = |f: &dyn Fn(&dofus_ruleset::ResourceDef) -> bool| {
            regles
                .resources
                .iter()
                .enumerate()
                .filter(|(_, r)| f(r))
                .fold(0, |m: Masque, (i, _)| m | (1 << i))
        };
        let par_ennemi = regles
            .resources
            .iter()
            .enumerate()
            .flat_map(|(i, r)| r.modifies_damage.iter().map(move |m| (i, &r.id, m)))
            .filter_map(|(compteur, id, m)| match m {
                DamageModifier::Characteristic {
                    amount, critical_amount, per_target: true, per_target_cap, ..
                } => Some(ParEnnemiTouche {
                    compteur,
                    unite: magnitude(
                        amount.known().copied().unwrap_or(0),
                        *critical_amount,
                        taux_de_pose(regles, id, scenario.mode, build.crit_bonus_percent),
                    ),
                    plafond: per_target_cap.unwrap_or(1),
                    touches: 1,
                }),
                _ => None,
            })
            .collect();
        let rang = |id: &str| regles.resources.iter().position(|r| r.id == id);
        let par_frappe = sorts
            .iter()
            .filter_map(|s| {
                let compteur = s.lines.iter().flat_map(|l| &l.base_bonus).find_map(|b| match b {
                    BaseBonus::PerTargetWhile { resource, .. } => rang(resource),
                    _ => None,
                })?;
                let etat = s.effects.iter().find_map(|e| match e {
                    Effect::Gain { resource, .. } => rang(resource).filter(|&r| {
                        let def = &regles.resources[r];
                        def.scope == Scope::Target
                            && def.au_sol.is_none()
                            && def.while_present.iter().any(|w| matches!(w.trigger, StateTriggerDef::TurnStart))
                    }),
                    _ => None,
                })?;
                Some(ParFrappe {
                    compteur,
                    etat,
                    frappes: 0,
                    figees: vec![0; ennemis.len()],
                })
            })
            .collect();
        let a_la_cible = masque(&|r| r.scope == Scope::Target && r.au_sol.is_none());
        let (des_glyphes, denombre) = (masque(&|r| r.au_sol.is_some()), masque(&|r| r.capped_by_targets));
        let conditions = || sorts.iter().flat_map(|s| &s.lines).filter(|l| l.invocation.is_some()).flat_map(conditions_de);
        let attendus = masque(&|r| conditions().any(|c| c.resources().contains(&r.id.as_str())));
        let d_un_ennemi = |id: &&str| rang(id).is_some_and(|r| a_la_cible & (1 << r) != 0);
        let change_un_ennemi = |s: &SpellDef| s.on_self && s.effects.iter().flat_map(Effect::resources).any(|id| d_un_ennemi(&id));
        let sur_chacun = sorts.iter().enumerate().fold(0, |m, (i, s)| m | u32::from(change_un_ennemi(s)) << i);
        let mut dons = Vec::new();
        for s in &sorts {
            let nommes = |des_glyphes: bool| {
                s.effects.iter().filter_map(move |e| match e {
                    Effect::Gain { resource, du_glyphe, .. } if *du_glyphe != des_glyphes => rang(resource),
                    _ => None,
                })
            };
            for etat in nommes(true).filter(|&r| des_glyphes & (1 << r) != 0) {
                dons.extend(nommes(false).map(|don| (etat, don)));
            }
        }
        let mut combat = Combat {
            lit_les_pm: lisent_les_pm(regles, &sorts),
            regles,
            build,
            scenario,
            sorts,
            charges,
            a_la_cible,
            des_glyphes,
            dons,
            glyphes_utiles: 0,
            denombre,
            attendus,
            sur_chacun,
            etats_du_lanceur: Map::default(),
            etats_d_un_ennemi: porteurs_d_etats(regles, Scope::Target, None),
            par_ennemi,
            par_frappe,
            gardent: vec![None; regles.resources.len()],
            cumulent: 0,
            suivent_les_pm: masque(&|r| r.modifies_damage.iter().chain(r.paliers.iter().flatten()).any(suit_les_pm)),
            lus: Vec::new(),
            repond: false,
            moteurs: RefCell::default(),
            tour: 0,
            ouvert: false,
            lanceur,
            ennemis,
            emmene: None,
            pm_du_tour,
            pm_depenses: 0,
            suivis: Vec::new(),
            au_sol: Vec::new(),
            glyphes: Vec::new(),
            amortis: Vec::new(),
            applications: Vec::new(),
            aura_partout: false,
            aura_sur: None,
            attendu_seul: false,
            deja_chiffres: RefCell::default(),
        };
        let utile = |r: &usize| {
            combat.dons.iter().any(|(etat, _)| etat == r) || combat.sorts.iter().any(|s| combat.declenche(s, *r))
        };
        combat.glyphes_utiles = (0..regles.resources.len()).filter(utile).fold(0, |m, r| m | 1 << r) & des_glyphes;
        let moteur = combat.moteur(1, Reach::Ranged)?;
        debug_assert_eq!(moteur.spells.len(), combat.sorts.len());
        debug_assert!(moteur.spells.iter().zip(&combat.sorts).all(|(s, def)| s.effects.len() == def.effects.len()));
        debug_assert_eq!(moteur.schedules.len(), combat.charges.len());
        combat.etats_du_lanceur = porteurs_d_etats(regles, Scope::Caster, moteur.poker.as_ref());
        combat.lus = moteur.spells.iter().map(|s| compteurs_lus(s, regles)).collect();
        for t in &moteur.state_triggers {
            if let Some(bonus) = &t.bonus {
                combat.gardent[t.state].get_or_insert_with(Vec::new).extend(bonus);
            }
        }
        combat.cumulent = masque(&|r| r.duration.as_ref().is_some_and(|d| d.refresh == Refresh::PerStack));
        // Un piège part après le lancer, pas pendant.
        let au_lancer = |t: &StateTrigger| !matches!(t.kind, TriggerKind::TurnStart | TriggerKind::Piege);
        combat.repond = moteur.state_triggers.iter().any(au_lancer)
            || moteur.schedules.iter().any(|s| !s.acceleration.is_empty());
        let etat = moteur.initial_state();
        combat.suivis = vec![
            Suivi {
                etat,
                noeud: moteur.start_node(&etat),
                lances: [0; MAX_SPELLS],
            };
            combat.ennemis.len() + 1
        ];
        Ok(combat)
    }

    /// Le moteur d'un coup qui touche `touches` ennemis : ce que les règles donnent
    /// par ennemi touché en dépend, comme la mêlée et les PM déjà dépensés.
    fn moteur(&self, touches: usize, portee: Reach) -> Result<Rc<Engine>, EngineError> {
        let pm = if self.lit_les_pm { (self.pm_du_tour, self.pm_depenses) } else { (0, 0) };
        self.moteur_aux_pm(touches, portee, pm)
    }

    fn moteur_aux_pm(
        &self,
        touches: usize,
        portee: Reach,
        (pm_du_tour, pm_depenses): (u8, u8),
    ) -> Result<Rc<Engine>, EngineError> {
        let touches = u8::try_from(touches).unwrap_or(u8::MAX).max(1);
        let cle = (touches, portee == Reach::Melee, pm_du_tour, pm_depenses);
        if let Some(m) = self.moteurs.borrow().get(&cle) {
            return Ok(Rc::clone(m));
        }
        let mut moteur = Engine::new(
            self.regles,
            Build { base_mp: pm_du_tour, ..self.build.clone() },
            Scenario {
                targets: touches,
                etalement: 0,
                placement: None,
                pm_depenses,
                reach: portee,
                dominance: false,
                prune_spells: false,
                // Les poussées qui butent viennent de chaque lancer.
                poussees_bloquees: false,
                ..self.scenario.clone()
            },
        )?;
        // Un compteur d'ennemis vaut un chez celui qui le porte. Celui du lanceur
        // compte les ennemis déjà visés, que chacun suit ici pour son compte.
        for (i, r) in moteur.resources.iter_mut().enumerate() {
            if self.denombre & (1 << i) != 0 {
                r.max = u8::from(self.a_la_cible & (1 << i) != 0);
            }
        }
        for e in moteur.spells.iter_mut().flat_map(|s| &mut s.effects) {
            if let Eff::Gain { resource, amount, jusqu_a: true, .. } = e {
                if self.a_la_cible & (1 << *resource) != 0 {
                    *amount = 1;
                }
            }
        }
        let moteur = Rc::new(moteur);
        self.moteurs.borrow_mut().insert(cle, Rc::clone(&moteur));
        Ok(moteur)
    }

    /// Le combat tel qu'il est, pour essayer des gestes puis y revenir.
    pub fn moment(&self) -> Moment {
        Moment {
            par_ennemi: self.par_ennemi.clone(),
            par_frappe: self.par_frappe.clone(),
            tour: self.tour,
            ouvert: self.ouvert,
            lanceur: self.lanceur,
            ennemis: self.ennemis.clone(),
            emmene: self.emmene,
            pm_du_tour: self.pm_du_tour,
            pm_depenses: self.pm_depenses,
            suivis: self.suivis.clone(),
            au_sol: self.au_sol.clone(),
            glyphes: self.glyphes.clone(),
            amortis: self.amortis.clone(),
            applications: self.applications.clone(),
            aura_partout: self.aura_partout,
            aura_sur: self.aura_sur,
        }
    }

    /// Reprend le combat à ce moment.
    pub fn revenir(&mut self, moment: &Moment) {
        let Moment {
            par_ennemi,
            par_frappe,
            tour,
            ouvert,
            lanceur,
            ennemis,
            emmene,
            pm_du_tour,
            pm_depenses,
            suivis,
            au_sol,
            glyphes,
            amortis,
            applications,
            aura_partout,
            aura_sur,
        } = moment;
        self.par_ennemi.clone_from(par_ennemi);
        self.par_frappe.clone_from(par_frappe);
        self.tour = *tour;
        self.ouvert = *ouvert;
        self.lanceur = *lanceur;
        self.ennemis.clone_from(ennemis);
        self.emmene = *emmene;
        self.pm_du_tour = *pm_du_tour;
        self.pm_depenses = *pm_depenses;
        self.suivis.clone_from(suivis);
        self.au_sol.clone_from(au_sol);
        self.glyphes.clone_from(glyphes);
        self.amortis.clone_from(amortis);
        self.applications.clone_from(applications);
        self.aura_partout = *aura_partout;
        self.aura_sur = *aura_sur;
    }

    /// Tout ce que garde [`Combat::moment`] : deux instants d'un même combat à la même
    /// empreinte se jouent pareil.
    pub fn empreinte(&self, h: &mut impl Hasher) {
        (&self.par_ennemi, &self.par_frappe, self.tour, self.ouvert).hash(h);
        (self.lanceur, self.emmene, self.pm_du_tour, self.pm_depenses).hash(h);
        for e in &self.ennemis {
            (e.case, e.present).hash(h);
        }
        (&self.suivis, &self.au_sol, &self.glyphes, &self.amortis, &self.applications).hash(h);
        (self.aura_partout, self.aura_sur).hash(h);
    }

    /// Ne compte plus que l'espérance de chaque coup, sans ses jets extrêmes : ce qu'il
    /// faut à une recherche.
    pub fn sans_fourchettes(&mut self) {
        self.attendu_seul = true;
    }

    fn impair(&self) -> bool {
        if self.tour % 2 == 0 {
            self.scenario.starting_turn_is_odd
        } else {
            !self.scenario.starting_turn_is_odd
        }
    }

    // -- où chacun se tient ----------------------------------------------------

    /// Il reçoit aussitôt ce que donnent les glyphes de cette case.
    pub fn placer_le_lanceur(&mut self, case: Case) {
        self.lanceur = case;
        self.recevoir_des_glyphes();
    }

    fn recevoir_des_glyphes(&mut self) {
        for i in 0..self.glyphes.len() {
            let g = self.glyphes[i];
            if self.couvre(&g, self.lanceur) {
                for d in 0..self.dons.len() {
                    if self.dons[d].0 == g.etat {
                        self.mettre(self.dons[d].1, 1);
                    }
                }
            }
        }
    }

    pub fn placer(&mut self, ennemi: usize, case: Case) {
        self.ennemis[ennemi].case = case;
    }

    /// Un ennemi mort, ou parti : plus rien ne l'atteint.
    pub fn retirer(&mut self, ennemi: usize) {
        self.ennemis[ennemi].present = false;
    }

    /// L'ennemi que le lanceur porte désormais, ou plus aucun.
    pub fn porter(&mut self, ennemi: Option<usize>) {
        self.emmene = ennemi;
    }

    /// Un sort peut-il l'atteindre ?
    fn atteignable(&self, ennemi: usize) -> bool {
        self.ennemis[ennemi].present && self.emmene != Some(ennemi)
    }

    /// Les PM du tour, et ce que le lanceur en a dépensé depuis son début.
    pub fn compter_les_pm(&mut self, du_tour: u8, depenses: u8) {
        self.pm_du_tour = du_tour;
        self.pm_depenses = depenses;
    }

    /// Des dégâts suivent-ils ces PM ?
    pub fn lit_les_pm(&self) -> bool {
        self.lit_les_pm
    }

    pub fn lanceur(&self) -> Case {
        self.lanceur
    }

    pub fn ennemis(&self) -> &[Ennemi] {
        &self.ennemis
    }

    /// L'ennemi qui se tient sur cette case.
    pub fn ennemi_sur(&self, case: Case) -> Option<usize> {
        (0..self.ennemis.len()).find(|&e| self.atteignable(e) && self.ennemis[e].case == case)
    }

    /// Le rayon de l'aura du lanceur, quand sa classe en a une.
    pub fn aura(&self) -> Option<u8> {
        let aura = self.regles.aura.as_ref()?;
        let res = &self.suivis[self.personne()].noeud.res;
        let tient = |id: &str| self.regles.resources.iter().position(|r| r.id == id).is_some_and(|r| res[r] > 0);
        Some(if self.aura_partout {
            u8::MAX
        } else {
            aura.sizes.iter().find(|t| tient(&t.resource)).map_or(aura.size, |t| t.size)
        })
    }

    /// La case autour de laquelle est l'aura : le lanceur, ou l'ennemi à qui il l'a
    /// donnée.
    pub fn centre_de_l_aura(&self) -> Case {
        self.aura_sur
            .filter(|&e| self.ennemis[e].present)
            .map_or(self.lanceur, |e| self.ennemis[e].case)
    }

    /// Un ennemi que l'aura du lanceur couvre ; tous, pour une classe sans aura.
    pub fn dans_l_aura(&self, ennemi: usize) -> bool {
        let e = &self.ennemis[ennemi];
        e.present && self.aura().is_none_or(|rayon| self.centre_de_l_aura().distance(e.case) <= u16::from(rayon))
    }

    // -- le tour ---------------------------------------------------------------

    /// Le tour en cours ou à venir, à partir de un.
    pub fn tour(&self) -> u8 {
        self.tour + 1
    }

    pub fn ouvert(&self) -> bool {
        self.ouvert
    }

    fn personne(&self) -> usize {
        self.ennemis.len()
    }

    /// Les PA qui restent.
    pub fn pa(&self) -> i16 {
        self.suivis[self.personne()].noeud.ap
    }

    /// Ouvre le tour : les frappes différées arrivées à terme, puis les états qui
    /// frappent, sur chaque ennemi où il se tient.
    pub fn debut_de_tour(&mut self) -> Result<Vec<Coup>, Refus> {
        if self.ouvert {
            return Err(Refus::HorsDuTour);
        }
        self.pm_depenses = 0;
        self.aura_partout = false;
        self.aura_sur = None;
        let impair = self.impair();
        let mut coups = Vec::new();
        let mut frappent: Vec<usize> = Vec::new();
        for i in 0..self.suivis.len() {
            let portee = self.portee_de(i);
            let moteur = self.moteur(1, portee)?;
            let montants = self.montants(i, None, &[], None);
            let (_, etat) = moteur.ouvrir_le_tour(&montants, &self.suivis[i].etat, impair);
            let relevees = montants.releve.into_inner();
            frappent.extend(relevees.iter().filter_map(|r| match r {
                Relevee::Etat { etat, .. } => Some(*etat),
                _ => None,
            }));
            coups.extend(self.coups_releves(relevees, i, impair)?);
            self.suivis[i] = Suivi {
                etat,
                noeud: moteur.start_node(&etat),
                lances: [0; MAX_SPELLS],
            };
        }
        for pose in std::mem::take(&mut self.au_sol) {
            if pose.reste > 1 {
                self.au_sol.push(AuSol { reste: pose.reste - 1, ..pose });
                continue;
            }
            coups.extend(self.frappe_au_sol(&pose, impair)?);
        }
        self.ouvert = true;
        self.balayer();
        self.compter_les_porteurs();
        for p in &mut self.par_frappe {
            p.frappes = frappent.iter().filter(|&&e| e == p.etat).count();
        }
        let sans_frappe: Vec<usize> = self.par_frappe.iter().filter(|p| p.frappes == 0).map(|p| p.compteur).collect();
        for compteur in sans_frappe {
            self.mettre(compteur, 0);
        }
        Ok(coups)
    }

    /// Ferme le tour : les durées et les relances se décomptent.
    pub fn fin_de_tour(&mut self) -> Result<(), Refus> {
        if !self.ouvert {
            return Err(Refus::HorsDuTour);
        }
        let moteur = self.moteur(1, Reach::Ranged)?;
        for (i, suivi) in self.suivis.iter_mut().enumerate() {
            suivi.etat = moteur.advance(&suivi.etat, &moteur.issue(&suivi.noeud));
            for (charge, c) in self.charges.iter().enumerate() {
                if c.pose == Pose::FinDeTour && std::mem::take(&mut suivi.etat.pending[charge]) > 0 {
                    self.au_sol.push(AuSol {
                        charge,
                        lanceur: self.lanceur,
                        visee: self.ennemis[i].case,
                        reste: c.delai,
                    });
                }
            }
        }
        self.tour += 1;
        self.ouvert = false;
        Ok(())
    }

    /// Oublie les glyphes dont l'état est parti.
    fn balayer(&mut self) {
        let res = &self.suivis[self.ennemis.len()].noeud.res;
        self.glyphes.retain(|g| res[g.etat] > 0);
    }

    // -- ce qu'un état garde de son lancer -------------------------------------

    /// `combien` de cet état viennent d'être posés sous ces compteurs : il retient les bonus
    /// du lanceur, s'il les garde. Les poses restent rangées par porteur, puis par état.
    fn retenir(
        &self,
        applications: &mut Vec<Application>,
        suivi: usize,
        etat: usize,
        combien: u8,
        res: &[u8; MAX_RESOURCES],
    ) {
        let Some(bonus) = &self.gardent[etat] else { return };
        let suivi = if self.des_glyphes & (1 << etat) != 0 { self.personne() } else { suivi };
        let mut gardes = [0; MAX_RESOURCES];
        bonus.iter().for_each(|&r| gardes[r] = res[r]);
        let suit_les_pm = bonus.iter().any(|&r| gardes[r] > 0 && self.suivent_les_pm & (1 << r) != 0);
        let neuve = Application {
            suivi,
            etat,
            res: gardes,
            impair: self.impair(),
            pm: if suit_les_pm { (self.pm_du_tour, self.pm_depenses) } else { (0, 0) },
            par_ennemi: self.par_ennemi.iter().filter(|p| gardes[p.compteur] > 0).copied().collect(),
        };
        let siennes = siennes(applications, suivi, etat);
        applications.splice(siennes.end..siennes.end, std::iter::repeat_n(neuve, combien.into()));
        let partent = (siennes.len() + usize::from(combien)).saturating_sub(self.poses_de(etat, res));
        applications.drain(siennes.start..siennes.start + partent);
    }

    /// Combien de ses poses un état compte encore : la dernière, ou une par cumul.
    fn poses_de(&self, etat: usize, res: &[u8; MAX_RESOURCES]) -> usize {
        if self.cumulent & (1 << etat) != 0 {
            res[etat].into()
        } else {
            1
        }
    }

    // -- lancer ----------------------------------------------------------------

    /// Les sorts du deck, un par façon de les lancer.
    pub fn sorts(&self) -> &[SpellDef] {
        &self.sorts
    }

    fn indice(&self, sort: &str) -> Result<usize, Refus> {
        self.sorts
            .iter()
            .position(|s| s.name.fr == sort)
            .or_else(|| self.sorts.iter().position(|s| s.id == sort))
            .ok_or(Refus::SortInconnu)
    }

    /// Ce que coûte chaque sort en ce moment, qu'il puisse partir ou non.
    pub fn couts(&self) -> Vec<u8> {
        let Ok(moteur) = self.moteur(1, Reach::Ranged) else { return Vec::new() };
        let res = &self.suivis[self.personne()].noeud.res;
        moteur.spells.iter().map(|s| moteur.cost_of(s, res)).collect()
    }

    /// Ce que coûte ce sort en ce moment, qu'il puisse partir ou non.
    pub fn cout(&self, sort: &str) -> Result<u8, Refus> {
        let i = self.indice(sort)?;
        let moteur = self.moteur(1, Reach::Ranged)?;
        Ok(moteur.cost_of(&moteur.spells[i], &self.suivis[self.personne()].noeud.res))
    }

    /// Ce que coûterait ce lancer sur cette case, ou pourquoi il ne part pas. Ni la
    /// portée ni la ligne de vue, qui sont à l'appelant.
    pub fn permis(&self, sort: &str, visee: Case) -> Result<u8, Refus> {
        let i = self.indice(sort)?;
        let lancer = self.viser(i, visee.into());
        let moteur = self.moteur(lancer.touches.len(), self.portee_de(lancer.pilote))?;
        self.cout_permis(&moteur, i, &lancer)
    }

    /// Qui ce sort, par son rang, atteindrait sur cette case, qu'il puisse partir ou non.
    /// Ne dépend que des places, de l'aura et de [`Combat::denombres`] ; des glyphes au sol
    /// aussi, pour un sort qui en déclenche.
    pub fn atteinte(&self, i: usize, vers: impl Into<Vers>) -> Atteinte {
        let vers = vers.into();
        let def = &self.sorts[i];
        let Visee { mut lignes, vise, pilote, .. } = self.viser(i, vers);
        let ceux_du_glyphe = |g: &Glyphe| match self.zone_du_glyphe(g.etat) {
            Some(zone) => self.dans_la_zone(zone, g.lanceur, g.visee),
            None => self.ennemi_sur(g.visee).map(|e| (e, 100)).into_iter().collect(),
        };
        let mut glyphes = 0;
        for g in self.glyphes.iter().filter(|g| self.declenche(def, g.etat) && self.couvre(g, vers.visee)) {
            lignes.push(ceux_du_glyphe(g));
            glyphes |= 1 << g.etat;
        }
        for e in &def.effects {
            match e {
                Effect::Schedule { payload, .. } => {
                    lignes.extend(self.atteintes(payload, self.lanceur, vers, def.on_self, None));
                }
                Effect::Gain { resource, .. } => {
                    let etat = self.regles.resources.iter().position(|r| r.id == *resource);
                    let Some(g) = etat.and_then(|etat| self.glyphe_de(etat, vers.visee)) else { continue };
                    lignes.push(ceux_du_glyphe(&g));
                    glyphes |= (u64::from(self.couvre(&g, self.lanceur)) << g.etat) & self.glyphes_utiles;
                }
                _ => {}
            }
        }
        Atteinte { vise, pilote: Some(pilote).filter(|&e| e != self.personne()), lignes, glyphes }
    }

    /// Ce sort, par son rang, déclenche-t-il des glyphes ?
    pub fn declenche_des_glyphes(&self, i: usize) -> bool {
        (0..self.regles.resources.len()).any(|r| self.des_glyphes & (1 << r) != 0 && self.declenche(&self.sorts[i], r))
    }

    /// Les glyphes au sol dont un geste peut encore tirer quelque chose : l'état de chacun,
    /// et où il est.
    pub fn glyphes_utiles(&self) -> impl Iterator<Item = (usize, Case, Case)> + '_ {
        let utile = |g: &&Glyphe| self.glyphes_utiles & (1 << g.etat) != 0;
        self.glyphes.iter().filter(utile).map(|g| (g.etat, g.lanceur, g.visee))
    }

    /// Ce que le lanceur tient des glyphes où il s'est tenu.
    pub fn dons_des_glyphes(&self) -> impl Iterator<Item = usize> + '_ {
        let res = &self.suivis[self.personne()].noeud.res;
        self.dons.iter().map(|&(_, don)| don).filter(|&don| res[don] > 0)
    }

    /// Ce sort fait-il frapper cet état par son étiquette ?
    fn declenche(&self, def: &SpellDef, etat: usize) -> bool {
        let repond = |e: &StateEffect| matches!(&e.trigger, StateTriggerDef::SpellTagged { tag, .. } if def.tags.contains(tag));
        !def.tags.is_empty() && self.regles.resources[etat].while_present.iter().any(repond)
    }

    /// Ce que porte chaque ennemi parmi les états qu'une ligne dénombre, elle frappe
    /// chacun de ceux qui en portent un, et parmi ceux qu'une invocation attend.
    pub fn denombres(&self) -> impl Iterator<Item = u64> + '_ {
        let suivis = &self.suivis[..self.ennemis.len()];
        let lus = (self.denombre | self.attendus) & self.a_la_cible;
        suivis.iter().map(move |s| {
            let porte = |r: &usize| lus & (1 << r) != 0 && s.noeud.res[*r] > 0;
            (0..self.regles.resources.len()).filter(porte).fold(0, |m, r| m | 1 << r)
        })
    }

    /// Combien de fois ce sort, par son rang, peut encore partir ce tour en visant cet
    /// ennemi, ou aucun, et ce qu'il coûte ; `None` si ses états ou ses limites le
    /// retiennent. Ni la place ni les PA ne comptent.
    pub fn restants(&self, i: usize, vise: Option<usize>, pilote: Option<usize>) -> Option<(u8, u8)> {
        let compte_pour = if self.sorts[i].on_self { Some(self.personne()) } else { vise };
        let pilote = pilote.unwrap_or(self.personne());
        // Une condition peut ne valoir qu'à distance.
        let moteur = self.moteur(1, self.portee_de(pilote)).ok()?;
        let reste = self.lancers_restants(&moteur, i, compte_pour, pilote).ok()?;
        Some((reste, moteur.cost_of(&moteur.spells[i], &self.suivis[pilote].noeud.res)))
    }

    /// Les coups de ce sort, par son rang, s'il partait maintenant sur cette case, qu'il
    /// puisse partir ou non.
    pub fn estimer(&self, i: usize, vers: impl Into<Vers>, butees: &[Butee]) -> Result<Vec<Coup>, Refus> {
        let vers = vers.into();
        let mut lancer = self.viser(i, vers);
        lancer.pousser(butees);
        let moteur = self.moteur(self.ennemis_comptes(i, &lancer), self.portee_de(lancer.pilote))?;
        Ok(self.essayer(&moteur, i, &lancer, vers.visee, butees, 0)?.coups)
    }

    /// Ce dont dépend l'estimation de ce sort sur ces ennemis, les places mises à part.
    pub fn lus(&self, i: usize, touches: impl Iterator<Item = usize>, h: &mut impl Hasher) {
        (self.tour, &self.par_ennemi, &self.par_frappe).hash(h);
        if self.lit_les_pm {
            (self.pm_du_tour, self.pm_depenses).hash(h);
        }
        if self.repond {
            for n in self.suivis.iter().map(|s| &s.noeud) {
                (n.res, n.gain_proc, n.budget_used, n.state_proc, n.pending).hash(h);
            }
            self.applications.hash(h);
            return;
        }
        // La part du lanceur est la même chez chacun.
        for e in touches {
            let n = &self.suivis[e].noeud;
            (n.gain_proc, n.budget_used).hash(h);
            for &r in &self.lus[i] {
                h.write_u8(n.res[r]);
            }
        }
    }

    /// Lance un sort du deck, nommé avec son mode ou par son identifiant, sur une
    /// case. `butees` : les poussées de ce lancer qu'un obstacle arrête.
    pub fn lancer(&mut self, sort: &str, vers: impl Into<Vers>, butees: &[Butee]) -> Result<Bilan, Refus> {
        let i = self.indice(sort)?;
        let vers = vers.into();
        let visee = vers.visee;
        let mut lancer = self.viser(i, vers);
        lancer.pousser(butees);
        let combien = self.ennemis_comptes(i, &lancer);
        let moteur = self.moteur(combien, self.portee_de(lancer.pilote))?;
        let cout = self.cout_permis(&moteur, i, &lancer)?;
        for p in &mut self.par_ennemi {
            let donne = |e: &Eff| matches!(e, Eff::Gain { resource, .. } if *resource == p.compteur);
            if moteur.spells[i].effects.iter().any(donne) {
                p.touches = u8::try_from(lancer.touches.len()).unwrap_or(u8::MAX);
            }
        }

        let Essai { coups, apres, posees, applications } = self.essayer(&moteur, i, &lancer, visee, butees, cout)?;
        let du_lanceur = apres
            .iter()
            .find(|(e, _)| *e == lancer.pilote)
            .map(|(_, n)| *n)
            .unwrap_or(apres[apres.len() - 1].1);
        for (e, noeud) in apres {
            self.suivis[e].noeud = noeud;
        }
        for k in 0..self.suivis.len() {
            let mut noeud = self.suivis[k].noeud;
            self.part_du_lanceur(&moteur, &du_lanceur, &mut noeud);
            self.suivis[k].noeud = noeud;
        }
        self.applications = applications.unwrap_or(std::mem::take(&mut self.applications));
        if let Some(cible) = lancer.compte_pour {
            self.suivis[cible].lances[i] += 1;
        }
        self.poser_les_etats(&moteur, i, &lancer, visee);
        for p in &mut self.par_frappe {
            if moteur.spells[i].effects.iter().any(|e| matches!(e, Eff::Gain { resource, .. } if *resource == p.etat)) {
                p.frappes = 0;
                for &e in &lancer.touches {
                    p.figees[e] = combien;
                }
            }
        }
        if let Some(aura) = &self.regles.aura {
            let id = &self.sorts[i].id;
            self.aura_partout |= aura.everywhere_after.contains(id);
            if aura.given_by.contains(id) {
                self.aura_sur = lancer.vise;
            }
        }
        for charge in posees {
            self.au_sol.push(AuSol {
                charge,
                lanceur: self.lanceur,
                visee,
                reste: self.charges[charge].delai,
            });
        }
        self.compter_les_porteurs();
        Ok(Bilan {
            sort: self.sorts[i].name.fr.clone(),
            cout,
            pa: self.pa(),
            touches: lancer.touches,
            coups,
        })
    }

    /// Garde où ce lancer a posé un glyphe, et à quel taux chaque ennemi de sa zone a reçu un
    /// état.
    fn poser_les_etats(&mut self, moteur: &Engine, i: usize, lancer: &Visee, visee: Case) {
        for effet in &moteur.spells[i].effects {
            let Eff::Gain { resource: etat, .. } = *effet else { continue };
            if let Some(g) = self.glyphe_de(etat, visee) {
                self.glyphes.retain(|g| g.etat != etat);
                self.glyphes.push(g);
            } else if self.sorts[i].area.is_some() && self.a_la_cible & (1 << etat) != 0 {
                for &(ennemi, taux) in lancer.lignes.iter().flatten() {
                    self.amortis.retain(|a| (a.ennemi, a.etat) != (ennemi, etat));
                    if taux < 100 {
                        self.amortis.push(Amorti { ennemi, etat, taux });
                    }
                }
            }
        }
        self.recevoir_des_glyphes();
    }

    fn essayer(
        &self,
        moteur: &Engine,
        i: usize,
        lancer: &Visee,
        visee: Case,
        butees: &[Butee],
        cout: u8,
    ) -> Result<Essai, Refus> {
        let impair = self.impair();
        let mut essai = Essai::default();
        let sur_chacun = self.est_sur_chacun(i);
        let mut atteints = if sur_chacun { self.permis_par(moteur, i) } else { lancer.touches.clone() };
        if atteints.is_empty() {
            atteints.push(self.personne());
        }
        for &e in &atteints {
            let premier = essai.apres.is_empty();
            let montants = SurUnEnnemi {
                pour_le_sol: premier,
                applications: RefCell::new(essai.applications.take()),
                ..self.montants(e, Some((i, lancer)), butees, Some(visee))
            };
            let mut avant = self.suivis[e].noeud;
            let mut cout = cout;
            // Ce que chaque ennemi donne au lanceur s'ajoute, d'un lancer payé et compté une fois.
            if let Some((_, deja)) = essai.apres.last().filter(|_| sur_chacun) {
                self.part_du_lanceur(moteur, deja, &mut avant);
                avant.used[i] -= 1;
                cout = 0;
            }
            let fait = moteur.appliquer(&montants, i, &avant, cout, impair, false);
            if e == lancer.pilote {
                essai.posees = montants.au_sol.take();
            }
            essai.applications = montants.applications.take();
            let relevees = montants.releve.into_inner();
            essai.coups.extend(self.coups_releves(relevees, e, impair)?);
            essai.apres.push((e, fait.next));
        }
        let hors_du_sort = |e: &usize| !atteints.contains(e);
        let d_une_invocation: BTreeSet<usize> = lancer.lignes.iter().flatten().map(|&(e, _)| e).filter(hors_du_sort).collect();
        for e in d_une_invocation {
            let montants = self.montants(e, Some((i, lancer)), &[], Some(visee));
            montants.lignes(moteur, &moteur.spells[i], &self.suivis[e].noeud.res, impair);
            essai.coups.extend(self.coups_releves(montants.releve.into_inner(), e, impair)?);
        }
        // Le lanceur ne garde que ce qu'il tient du pilote : ce que les états des autres
        // ennemis touchés lui donnent s'y ajoute.
        let sort = &moteur.spells[i];
        let donne = |e: usize| sort.reponses.iter().any(|r| r.donne() && self.suivis[e].noeud.res[r.etat] > 0);
        let autres = atteints.iter().filter(|&&e| !sur_chacun && e != lancer.pilote && donne(e));
        for &e in autres {
            let Some(du_pilote) = essai.apres.iter().position(|(p, _)| *p == lancer.pilote) else { break };
            let mut noeud = self.suivis[e].noeud;
            let au_coup = noeud.res;
            self.part_du_lanceur(moteur, &essai.apres[du_pilote].1, &mut noeud);
            let montants = self.montants(e, Some((i, lancer)), &[], Some(visee));
            moteur.repondre_aux_coups(&montants, sort, sort.reponses.iter(), &au_coup, &mut noeud, |_, _, _| {});
            self.part_du_lanceur(moteur, &noeud, &mut essai.apres[du_pilote].1);
        }
        Ok(essai)
    }

    /// Met un compteur du lanceur à cette valeur, comme un gain de ce tour : ce qu'il
    /// tient de ses pas ou d'une poussée d'objet, qu'aucun sort ne donne.
    pub fn donner(&mut self, compteur: &str, valeur: u8) {
        if let Some(r) = self.regles.resources.iter().position(|r| r.id == compteur) {
            self.mettre(r, valeur);
        }
    }

    fn mettre(&mut self, r: usize, valeur: u8) {
        let valeur = valeur.min(self.regles.resources[r].max);
        let rang = rangs_des_cumuls(&self.regles).nth(r).flatten();
        for suivi in &mut self.suivis {
            suivi.noeud.res[r] = valeur;
            suivi.noeud.applied |= Masque::from(valeur > 0) << r;
            if let Some(rang) = rang {
                suivi.noeud.frais.poser(rang, valeur);
            }
        }
    }

    /// Les dommages de poussées qu'aucun sort ne fait et que des obstacles arrêtent,
    /// au compte de `source` : celles des Bottes du Cul Botté.
    pub fn pousser(&mut self, source: &str, butees: &[Butee]) -> Result<Vec<Coup>, Refus> {
        if !self.ouvert {
            return Err(Refus::HorsDuTour);
        }
        let impair = self.impair();
        let mut coups = Vec::new();
        for e in 0..self.ennemis.len() {
            if !self.ennemis[e].present || butees.iter().all(|b| b.ennemi != e) {
                continue;
            }
            let moteur = self.moteur(1, self.portee_de(e))?;
            let mut noeud = self.suivis[e].noeud;
            for b in butees.iter().filter(|b| b.ennemi == e) {
                let (attendu, normal) = moteur.degats_de_poussee(&noeud.res, b.cases, b.rang);
                coups.push(Montant { attendu, normal, critique: None }.coup(e, source, Origine::Poussee));
            }
            let montants = self.montants(e, None, butees, None);
            moteur.repondre(TriggerKind::Poussee, &montants, &mut noeud, impair, |_, _| {});
            let (relevees, applications) = (montants.releve.into_inner(), montants.applications.into_inner());
            coups.extend(self.coups_releves(relevees, e, impair)?);
            self.suivis[e].noeud = noeud;
            self.applications = applications.unwrap_or(std::mem::take(&mut self.applications));
            for k in 0..self.suivis.len() {
                let mut autre = self.suivis[k].noeud;
                self.part_du_lanceur(&moteur, &noeud, &mut autre);
                self.suivis[k].noeud = autre;
            }
        }
        self.compter_les_porteurs();
        Ok(coups)
    }

    /// Un piège du lanceur frappe cet ennemi, sans critique, puis les états de l'ennemi
    /// y répondent. Sans élément, le piège frappe dans le meilleur du lanceur.
    pub fn pieger(
        &mut self,
        source: &str,
        element: Option<Element>,
        jets: (i32, i32),
        ennemi: usize,
    ) -> Result<Vec<Coup>, Refus> {
        if !self.ennemis[ennemi].present {
            return Ok(Vec::new());
        }
        let impair = self.impair();
        let moteur = self.moteur(1, self.portee_de(ennemi))?;
        let mut noeud = self.suivis[ennemi].noeud;
        let frappe = Frappe {
            lignes: &[ligne_seche(element.unwrap_or_else(|| best_element(&self.build.profile)), jets)],
            taux: &[Some((0, 100))],
            critique: CritRate::NEVER,
            critique_modifiable: false,
            livraison: Delivery::Spell,
            res: noeud.res,
            une_fois: false,
            deja: true,
            pose: None,
        };
        let mut coups = vec![self.frapper(&moteur, &frappe, ennemi, impair).coup(ennemi, source, Origine::Piege)];
        let montants = self.montants(ennemi, None, &[], None);
        moteur.repondre(TriggerKind::Piege, &montants, &mut noeud, impair, |_, _| {});
        let (relevees, applications) = (montants.releve.into_inner(), montants.applications.into_inner());
        coups.extend(self.coups_releves(relevees, ennemi, impair)?);
        self.suivis[ennemi].noeud = noeud;
        self.applications = applications.unwrap_or(std::mem::take(&mut self.applications));
        Ok(coups)
    }

    /// Fait gagner un compteur à cet ennemi, comme d'un lancer de ce tour : ce qu'un
    /// piège pose en partant.
    pub fn poser(&mut self, ennemi: usize, compteur: &str, montant: u8) {
        let Some(r) = self.regles.resources.iter().position(|r| r.id == compteur) else {
            return;
        };
        let noeud = &mut self.suivis[ennemi].noeud;
        noeud.res[r] = noeud.res[r].saturating_add(montant).min(self.regles.resources[r].max);
        noeud.applied |= 1 << r;
        let res = noeud.res;
        let mut applications = std::mem::take(&mut self.applications);
        self.retenir(&mut applications, ennemi, r, montant, &res);
        self.applications = applications;
        self.compter_les_porteurs();
    }

    /// Des pièges du lanceur sont partis : les compteurs qui les comptent montent, et les
    /// relances qu'ils avancent aussi.
    pub fn compter_les_pieges(&mut self, partis: u8) -> Result<(), Refus> {
        if partis == 0 {
            return Ok(());
        }
        let moteur = self.moteur(1, Reach::Ranged)?;
        for relances in self.suivis.iter_mut().map(|s| &mut s.noeud.relances) {
            for &(rang, tours) in &moteur.avances_par_piege {
                relances.poser(rang, relances.de(rang).saturating_sub(tours.saturating_mul(partis)));
            }
        }
        for (r, def) in self.regles.resources.iter().enumerate() {
            let Some(par_piege) = def.gain_per_trap else { continue };
            for suivi in &mut self.suivis {
                let monte = suivi.noeud.res[r].saturating_add(par_piege.saturating_mul(partis));
                suivi.noeud.res[r] = monte.min(def.max);
                suivi.noeud.applied |= 1 << r;
            }
        }
        Ok(())
    }

    /// Des lignes qu'aucun sort du deck ne porte, au compte de `source` : l'effet d'un
    /// objet. `critique` est leur taux de base, `None` sans critique ; `atteints`, les
    /// ennemis frappés et leur taux.
    pub fn frapper_hors_sort(
        &self,
        source: &str,
        lignes: &[LineDef],
        critique: Option<u8>,
        atteints: &[(usize, u32)],
    ) -> Result<Vec<Coup>, Refus> {
        let taux = critique.map_or(CritRate::NEVER, |c| taux_critique(i32::from(c), self.build.crit_bonus_percent));
        let rangs: HashMap<String, usize> =
            self.regles.resources.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
        let vie = Vie::du_combat(self.regles, &self.build, &self.scenario);
        let moteur = self.moteur(atteints.len(), Reach::Ranged)?;
        let compilees: Vec<Line> = lignes
            .iter()
            .zip(tirages(lignes))
            .map(|(l, tirage)| {
                let mut ligne = compile_line(
                    l,
                    &rangs,
                    moteur.poker.as_ref(),
                    l.critical.known().copied(),
                    l.normal.known().copied(),
                    taux,
                    &self.build.profile,
                    &Cibles::default(),
                    self.pm_depenses,
                    self.pm_du_tour,
                    &vie,
                    Reach::Ranged,
                );
                ligne.tirage = tirage;
                ligne
            })
            .collect();
        let coup = |(rang, &(e, part)): (usize, &(usize, u32))| {
            let frappe = Frappe {
                lignes: &compilees,
                taux: &vec![Some((rang, part)); compilees.len()],
                critique: taux,
                critique_modifiable: critique.is_some(),
                livraison: Delivery::Spell,
                res: self.suivis[e].noeud.res,
                une_fois: false,
                deja: true,
                pose: None,
            };
            self.frapper(&moteur, &frappe, e, self.impair()).coup(e, source, Origine::Etat)
        };
        Ok(atteints.iter().enumerate().filter(|(_, (e, _))| self.ennemis[*e].present).map(coup).collect())
    }

    /// Ce sort, lancé sur soi, change-t-il les états de chaque ennemi ?
    fn est_sur_chacun(&self, i: usize) -> bool {
        self.sur_chacun & (1 << i) != 0
    }

    /// Les ennemis dont l'état permet ce sort, du plus proche du lanceur au plus lointain.
    fn permis_par(&self, moteur: &Engine, i: usize) -> Vec<usize> {
        let permet = |&e: &usize| {
            self.atteignable(e) && moteur.conditions_tiennent(&moteur.spells[i], &self.suivis[e].noeud.res)
        };
        let mut ennemis: Vec<usize> = (0..self.ennemis.len()).filter(permet).collect();
        ennemis.sort_by_key(|&e| (self.lanceur.distance(self.ennemis[e].case), e));
        ennemis
    }

    /// Combien d'ennemis comptent les bonus de ce lancer.
    fn ennemis_comptes(&self, i: usize, lancer: &Visee) -> usize {
        if self.est_sur_chacun(i) {
            return 1;
        }
        let lit = |b: &BaseBonus, compteur: usize| {
            matches!(b, BaseBonus::PerTargetWhile { resource, .. } if *resource == self.regles.resources[compteur].id)
        };
        let dans_l_aura = |e: &Effect| matches!(e, Effect::Gain { in_aura: true, per_target_cap: Some(_), .. });
        if self.sorts[i].effects.iter().any(dans_l_aura) {
            return self.combien_dans_l_aura();
        }
        self.par_frappe
            .iter()
            .find(|p| {
                self.suivis[self.personne()].noeud.res[p.compteur] > 0
                    && self.sorts[i].lines.iter().flat_map(|l| &l.base_bonus).any(|b| lit(b, p.compteur))
            })
            .map_or(lancer.touches.len(), |p| p.frappes)
    }

    fn combien_dans_l_aura(&self) -> usize {
        (0..self.ennemis.len()).filter(|&e| self.dans_l_aura(e)).count()
    }

    /// Qui un lancer sur cette case atteint, ligne par ligne.
    fn viser(&self, i: usize, vers: Vers) -> Visee {
        let sort = &self.sorts[i];
        let visee = vers.visee;
        let vise = if sort.on_self { None } else { self.ennemi_sur(visee) };
        let mut lignes = match &sort.area {
            Some(zone) => vec![self.dans_la_zone(zone, self.lanceur, visee)],
            None => self.atteintes(&sort.lines, self.lanceur, vers, sort.on_self, None),
        };
        // Une invocation frappe pour son compte : sa ligne ne dit pas qui le sort atteint.
        let d_une_invocation = |k: usize| sort.lines.get(k).is_some_and(|l| l.invocation.is_some());
        let mut touches: Vec<usize> = Vec::new();
        for (_, pris) in lignes.iter().enumerate().filter(|(k, _)| !d_une_invocation(*k)) {
            for &(e, _) in pris {
                if !touches.contains(&e) {
                    touches.push(e);
                }
            }
        }
        // Sans ligne à lui ni zone, un sort n'atteint que la case visée.
        if sort.area.is_none() && (0..sort.lines.len()).all(d_une_invocation) {
            touches.extend(vise);
        }
        // Une ligne que l'aura retient ne change pas qui le sort atteint.
        for (ligne, pris) in sort.lines.iter().zip(&mut lignes) {
            pris.retain(|&(e, _)| match ligne.selon_aura {
                Some(SelonAura::Dedans) => self.dans_l_aura(e),
                Some(SelonAura::UnSeulEnnemi) => self.combien_dans_l_aura() == 1,
                Some(SelonAura::PasUnSeulEnnemi) => self.combien_dans_l_aura() != 1,
                None => true,
            });
            // Celle qui attend un état ne répond qu'à un sort qui frappe.
            if touches.is_empty() && ligne.invocation.is_some() && ligne.active_at.is_some() {
                pris.clear();
            }
        }
        touches.sort_by_key(|&e| (visee.distance(self.ennemis[e].case), e));
        let pilote = vise
            .filter(|v| touches.contains(v))
            .or(touches.first().copied())
            .filter(|_| !sort.on_self)
            .unwrap_or(self.personne());
        Visee {
            lignes,
            vise,
            pilote,
            compte_pour: if sort.on_self { Some(self.personne()) } else { vise },
            touches,
        }
    }

    /// Les compteurs de cet ennemi remplissent-ils cette condition ?
    fn tient(&self, c: &ResourceIs, e: usize) -> bool {
        let de = |id: &str| self.regles.resources.iter().position(|r| r.id == id);
        let total = c.resources().into_iter().filter_map(de).fold(0u8, |n, r| n.saturating_add(self.suivis[e].noeud.res[r]));
        let (comparaison, seuil) = comparaison(c);
        comparaison.tient(total, seuil)
    }

    /// Les ennemis que cette zone prend autour de cette case, et à quel taux.
    fn dans_la_zone(&self, zone: &AreaDef, lanceur: Case, centre: Case) -> Vec<(usize, u32)> {
        let presents: Vec<usize> = (0..self.ennemis.len()).filter(|&e| self.atteignable(e)).collect();
        let cases: Vec<Case> = presents.iter().map(|&e| self.ennemis[e].case).collect();
        let touches = touches_de_la_zone(zone, lanceur, centre, &cases).unwrap_or_default();
        touches.into_iter().map(|(rang, taux)| (presents[rang], taux)).collect()
    }

    /// Les ennemis que chaque ligne atteint depuis `lanceur` vers la case visée, chacun
    /// avec son rang et le taux auquel il la prend. `porteur` : celui dont un état
    /// frappe, atteint même porté par le lanceur. Une invocation frappe l'ennemi le plus
    /// proche de sa case, parmi ceux qui portent l'état que sa ligne attend.
    fn atteintes(
        &self,
        lignes: &[LineDef],
        lanceur: Case,
        Vers { visee, arrivee }: Vers,
        sur_soi: bool,
        porteur: Option<usize>,
    ) -> Vec<Vec<(usize, u32)>> {
        let presents: Vec<usize> = (0..self.ennemis.len())
            .filter(|&e| self.atteignable(e) || (porteur == Some(e) && self.ennemis[e].present))
            .collect();
        let cases: Vec<Case> = presents.iter().map(|&e| self.ennemis[e].case).collect();
        let proche = |l: &LineDef| {
            let attendu = |&&e: &&usize| conditions_de(l).all(|c| self.tient(&c, e));
            presents.iter().filter(attendu).map(|&e| self.ennemis[e].case).min_by_key(|c| visee.distance(*c))
        };
        let mut out: Vec<Vec<(usize, u32)>> = lignes
            .iter()
            .map(|l| {
                let invocation = l.invocation.is_some();
                let visee = Some(l).filter(|_| invocation).and_then(proche).unwrap_or(visee);
                let sur_la_case = || -> Vec<(usize, u32)> {
                    if sur_soi && !invocation {
                        Vec::new()
                    } else {
                        porteur.or_else(|| self.ennemi_sur(visee)).map(|e| (e, 100)).into_iter().collect()
                    }
                };
                if l.rebound_within.is_some() || l.autour.is_some() {
                    Vec::new()
                } else if l.par_porteur {
                    sur_la_case()
                } else if let Some(c) = self.denombre_par(l).filter(|_| porteur.is_none()) {
                    // Une frappe par ennemi qui porte ce que la ligne compte.
                    presents
                        .iter()
                        .filter(|&&e| self.suivis[e].noeud.res[c] > 0)
                        .map(|&e| (e, 100))
                        .collect()
                } else if l.every_target || l.in_aura {
                    let mut tous: Vec<usize> = presents.clone();
                    tous.retain(|&e| !l.in_aura || self.dans_l_aura(e));
                    tous.sort_by_key(|&e| (visee.distance(self.ennemis[e].case), e));
                    tous.into_iter().map(|e| (e, 100)).collect()
                } else {
                    match l.area.as_ref() {
                        // Une forme que la grille ne dessine pas : la case visée.
                        Some(a) => touches_de_la_zone(a, lanceur, visee, &cases)
                            .map(|t| t.into_iter().map(|(k, taux)| (presents[k], taux)).collect())
                            .unwrap_or_else(sur_la_case),
                        None => sur_la_case(),
                    }
                }
            })
            .collect();
        // Un rebond va à l'ennemi le plus proche que les autres lignes n'ont pas
        // atteint.
        for (k, l) in lignes.iter().enumerate() {
            let Some(rayon) = l.rebound_within else { continue };
            let deja: Vec<usize> = out.iter().flatten().map(|(e, _)| *e).collect();
            let suivant = presents
                .iter()
                .copied()
                .filter(|e| !deja.contains(e) && visee.distance(self.ennemis[*e].case) <= u16::from(rayon))
                .min_by_key(|&e| (visee.distance(self.ennemis[e].case), e));
            out[k] = suivant.map(|e| (e, 100)).into_iter().collect();
        }
        let deja: Vec<usize> = out.iter().flatten().map(|(e, _)| *e).collect();
        for (k, l) in lignes.iter().enumerate() {
            let Some((autour, area)) = l.autour.zip(l.area.as_ref()) else { continue };
            let depart = Depart { lanceur, visee, arrivee };
            let touches = touches_autour(autour, area, depart, &cases, |rang| deja.contains(&presents[rang]));
            out[k] = touches.unwrap_or_default().into_iter().map(|(rang, taux)| (presents[rang], taux)).collect();
        }
        out
    }

    /// Le compteur d'ennemis que cette ligne lit, si elle frappe chacun de ceux qui
    /// le portent.
    fn denombre_par(&self, ligne: &LineDef) -> Option<usize> {
        ligne.repeats_per.iter().find_map(|id| {
            self.regles
                .resources
                .iter()
                .position(|r| &r.id == id)
                .filter(|&r| self.denombre & self.a_la_cible & (1 << r) != 0)
        })
    }

    fn cout_permis(&self, moteur: &Engine, i: usize, lancer: &Visee) -> Result<u8, Refus> {
        if !self.ouvert {
            return Err(Refus::HorsDuTour);
        }
        match self.sorts[i].aim {
            Some(Aim::EmptyCell) if lancer.vise.is_some() => return Err(Refus::CaseOccupee),
            Some(Aim::Enemy) if lancer.vise.is_none() => return Err(Refus::SansCible),
            _ => {}
        }
        self.lancers_restants(moteur, i, lancer.compte_pour, lancer.pilote)?;
        let noeud = &self.suivis[lancer.pilote].noeud;
        let cout = moteur.cost_of(&moteur.spells[i], &noeud.res);
        if i16::from(cout) > noeud.ap {
            return Err(Refus::Pa { cout, reste: noeud.ap });
        }
        Ok(cout)
    }

    /// Combien de fois ce sort peut encore partir ce tour, ou ce qui le retient, ses PA
    /// mis à part.
    fn lancers_restants(
        &self,
        moteur: &Engine,
        i: usize,
        compte_pour: Option<usize>,
        pilote: usize,
    ) -> Result<u8, Refus> {
        let def = &self.sorts[i];
        let sort = &moteur.spells[i];
        let pilote = &self.suivis[pilote];
        let noeud = &pilote.noeud;
        let du_groupe = |lances: &[u8; MAX_SPELLS]| {
            (0..self.sorts.len())
                .filter(|j| sort.groupe & (1 << j) != 0)
                .fold(0u8, |n, j| n.saturating_add(lances[j]))
        };
        let gagnes = |par_point: u8, plafond: u8| {
            sort.extra_casts
                .map_or(0, |(r, _, _)| noeud.res[r].saturating_mul(par_point).min(plafond))
        };
        let extra = def.extra_casts.as_ref();
        let par_tour = def
            .casts_per_turn
            .saturating_add(extra.map_or(0, |x| gagnes(x.per_stack, x.cap)));
        let mut reste = par_tour.saturating_sub(du_groupe(&noeud.used));
        if reste == 0 {
            return Err(Refus::ParTour(par_tour));
        }
        if let (Some(par_cible), Some(cible)) = (def.casts_per_target, compte_pour) {
            // La limite par cible se compte mode par mode.
            let par_cible = par_cible.saturating_add(extra.map_or(0, |x| gagnes(x.per_target, x.per_target)));
            reste = reste.min(par_cible.saturating_sub(self.suivis[cible].lances[i]));
            if reste == 0 {
                return Err(Refus::ParCible(par_cible));
            }
        }
        let relance = moteur.relance(i, &pilote.etat, noeud);
        if relance > 0 {
            return Err(Refus::Relance(relance));
        }
        if sort.schedule.is_some_and(|s| noeud.pending[s] > 0) {
            return Err(Refus::EnAttente);
        }
        let un_ennemi_permet = || self.est_sur_chacun(i) && !self.permis_par(moteur, i).is_empty();
        if !moteur.conditions_tiennent(sort, &noeud.res) && !un_ennemi_permet() {
            return Err(Refus::Condition);
        }
        Ok(reste)
    }

    // -- la part de chacun -----------------------------------------------------

    /// Reprend dans `vers` tout ce qui, dans `de`, est au lanceur.
    fn part_du_lanceur(&self, moteur: &Engine, de: &Node, vers: &mut Node) {
        for r in 0..self.regles.resources.len() {
            if self.a_la_cible & (1 << r) == 0 {
                vers.res[r] = de.res[r];
                if let Some(rang) = moteur.resources[r].cumuls {
                    vers.frais.poser(rang, de.frais.de(rang));
                }
            }
        }
        let cible = self.a_la_cible;
        vers.applied = (de.applied & !cible) | (vers.applied & cible);
        vers.gain_proc = (de.gain_proc & !cible) | (vers.gain_proc & cible);
        let melange = |d: u32, v: u32, garde: u32| (d & !garde) | (v & garde);
        let detentes = moteur
            .state_triggers
            .iter()
            .enumerate()
            .filter(|(_, t)| cible & (1 << t.state) != 0)
            .fold(0u32, |m, (k, _)| m | (1 << k));
        vers.state_proc = melange(de.state_proc, vers.state_proc, detentes);
        for (s, charge) in self.charges.iter().enumerate() {
            if charge.pose == Pose::Lanceur {
                vers.pending[s] = de.pending[s];
                vers.arming = melange(de.arming, vers.arming, !(1 << s));
            }
        }
        vers.ap = de.ap;
        vers.used = de.used;
        vers.ap_bonus_claimed = melange(de.ap_bonus_claimed, vers.ap_bonus_claimed, moteur.rendus_par_cible);
        vers.budget_used = de.budget_used;
        vers.carry = de.carry;
        vers.fired = de.fired;
        vers.relances = de.relances;
        vers.main = de.main;
    }

    /// Sur soi, un compteur d'ennemis se lit au nombre de ceux qui le portent.
    fn compter_les_porteurs(&mut self) {
        let personne = self.personne();
        for r in 0..self.regles.resources.len() {
            if self.denombre & self.a_la_cible & (1 << r) != 0 {
                let porteurs = (0..personne)
                    .filter(|&e| self.ennemis[e].present && self.suivis[e].noeud.res[r] > 0)
                    .count();
                self.suivis[personne].noeud.res[r] = u8::try_from(porteurs).unwrap_or(u8::MAX);
            }
        }
    }

    fn portee_de(&self, suivi: usize) -> Reach {
        self.ennemis
            .get(suivi)
            .map_or(Reach::Ranged, |e| portee_du_coup(self.lanceur, e.case))
    }

    // -- les montants ----------------------------------------------------------

    fn montants<'c>(
        &'c self,
        suivi: usize,
        lancer: Option<(usize, &Visee)>,
        butees: &[Butee],
        visee: Option<Case>,
    ) -> SurUnEnnemi<'c, 'r> {
        let present = self.ennemis.get(suivi).is_some_and(|e| e.present);
        // Un sort qui part sur chacun à son tour a chaque ennemi pour première cible.
        let premier = lancer.is_some_and(|(i, _)| self.est_sur_chacun(i));
        let rang = |rang: usize| if premier { 0 } else { rang };
        SurUnEnnemi {
            combat: self,
            suivi,
            present,
            sort: lancer.map(|(i, _)| i),
            vise: lancer.is_some_and(|(_, l)| l.vise == Some(suivi) || (l.vise.is_none() && l.pilote == suivi)),
            sur_la_case: lancer.is_some_and(|(_, l)| l.vise == Some(suivi)),
            taux: lancer.map_or_else(Vec::new, |(_, l)| {
                l.lignes
                    .iter()
                    .map(|t| t.iter().enumerate().find(|(_, (e, _))| *e == suivi).map(|(k, (_, taux))| (rang(k), *taux)))
                    .collect()
            }),
            poussees: butees.iter().filter(|b| b.ennemi == suivi).map(|b| (None, b.cases, b.rang)).collect(),
            bute: !butees.is_empty(),
            personne: lancer.is_some_and(|(_, l)| l.touches.is_empty()) && visee.is_some(),
            visee,
            pour_le_sol: suivi == self.personne(),
            au_sol: RefCell::new(Vec::new()),
            releve: RefCell::new(Vec::new()),
            applications: RefCell::new(None),
        }
    }

    /// Les compteurs du moteur, chaque bonus par ennemi touché au nombre du lancer
    /// qui l'a donné, et sans ceux de l'aura sur un ennemi qui n'y est pas.
    fn compteurs_du_moment<'m>(
        &self,
        moteur: &'m Engine,
        ennemi: usize,
        par_ennemi: &[ParEnnemiTouche],
    ) -> std::borrow::Cow<'m, [Resource]> {
        let hors_de_l_aura = !self.dans_l_aura(ennemi);
        if par_ennemi.is_empty() && !hors_de_l_aura {
            return std::borrow::Cow::Borrowed(&moteur.resources);
        }
        let mut compteurs = moteur.resources.clone();
        if hors_de_l_aura {
            for (c, def) in compteurs.iter_mut().zip(&self.regles.resources) {
                let mut defs = def.modifies_damage.iter();
                c.modifiers
                    .retain(|_| !matches!(defs.next(), Some(DamageModifier::FinalMultiplier { in_aura: true, .. })));
            }
        }
        for p in par_ennemi {
            let defs = &self.regles.resources[p.compteur].modifies_damage;
            for (m, def) in compteurs[p.compteur].modifiers.iter_mut().zip(defs) {
                if let (
                    Modifier::Characteristic(montant, _),
                    DamageModifier::Characteristic { per_target: true, .. },
                ) = (m, def)
                {
                    *montant = p.unite * i32::from(p.touches.min(p.plafond));
                }
            }
        }
        std::borrow::Cow::Owned(compteurs)
    }

    /// Ce que les lignes du sort `i` infligent à un ennemi. Une recherche refait le même
    /// coup depuis bien des cases : son espérance ne se chiffre qu'une fois.
    fn frapper_du_sort(&self, moteur: &Engine, i: usize, frappe: &Frappe, ennemi: usize, impair: bool) -> Montant {
        if !self.attendu_seul {
            return self.frapper(moteur, frappe, ennemi, impair);
        }
        let au_contact = portee_du_coup(self.lanceur, self.ennemis[ennemi].case) == Reach::Melee;
        let mut h = StateHash.build_hasher();
        (i, ennemi, impair, frappe.taux, &self.par_ennemi, self.dans_l_aura(ennemi), au_contact).hash(&mut h);
        // Ce dont dépendent ses lignes une fois compilées.
        let Scenario { targets, pm_depenses, .. } = moteur.scenario;
        (targets, pm_depenses, moteur.build.base_mp).hash(&mut h);
        for &r in &self.lus[i] {
            h.write_u8(frappe.res[r]);
        }
        let cle = h.finish();
        if let Some(&attendu) = self.deja_chiffres.borrow().get(&cle) {
            return Montant { attendu, ..Montant::default() };
        }
        let montant = self.frapper(moteur, frappe, ennemi, impair);
        self.deja_chiffres.borrow_mut().insert(cle, montant.attendu);
        montant
    }

    /// Ce que des lignes infligent à un ennemi : son espérance et ses fourchettes.
    /// `taux` donne, ligne par ligne, le rang de l'ennemi parmi ceux qu'elle atteint
    /// et le taux auquel il la prend.
    fn frapper(&self, moteur: &Engine, frappe: &Frappe, ennemi: usize, impair: bool) -> Montant {
        if let Some(issues) = issues_d_un_tirage(&moteur.resources, &frappe.res, |m| m.change(frappe.lignes)) {
            let sous = |res| self.frapper(moteur, &Frappe { res, ..*frappe }, ennemi, impair);
            let montants: Vec<(Montant, i64)> = issues.into_iter().map(|(res, chances)| (sous(res), chances)).collect();
            let attendu = moyenne(montants.iter().map(|(m, chances)| (m.attendu, *chances)));
            let etendu = montants.into_iter().map(|(m, _)| m).reduce(Montant::etendre).unwrap_or_default();
            return Montant { attendu, ..etendu };
        }
        let e = &self.ennemis[ennemi];
        let contexte = CastContext {
            delivery: frappe.livraison,
            reach: portee_du_coup(self.lanceur, e.case),
        };
        // Le coup d'un état garde ce que son lancer avait.
        let (impair, par_ennemi) =
            frappe.pose.map_or((impair, &self.par_ennemi), |pose| (pose.impair, &pose.par_ennemi));
        let mult = self
            .multiplicateur(impair)
            .and(FinalMultiplier::for_cast(&self.build.profile, &e.resistance, contexte));
        let compteurs = self.compteurs_du_moment(moteur, ennemi, par_ennemi);
        let taux_critique = taux_sous_les_etats(frappe.critique, frappe.critique_modifiable, &frappe.res, &compteurs);
        let etats = sous_les_etats(
            &frappe.res,
            mult,
            &self.build.profile,
            &e.resistance,
            &compteurs,
            contexte,
        );
        let mut montant = Montant::default();
        let mut deja = frappe.deja;
        // Les fourchettes se lisent par taux : les lignes d'un même tirage restent
        // ensemble.
        let mut par_taux: Vec<(u32, Vec<Line>)> = Vec::new();
        for (ligne, taux) in frappe.lignes.iter().zip(frappe.taux) {
            let Some((rang, taux)) = *taux else { continue };
            let plafond = ligne.plafond_cibles.iter().map(|r| usize::from(frappe.res[*r])).sum::<usize>();
            if !ligne.plafond_cibles.is_empty() && rang >= plafond || ligne.epargne.is_some_and(|r| frappe.res[r] > 0) {
                continue;
            }
            let fois = if frappe.une_fois { 1 } else { repetitions(ligne, &frappe.res) };
            if fois == 0 {
                continue;
            }
            let mode = self.scenario.mode;
            let une = |deja: bool| {
                let sous = |r: &[u8; MAX_RESOURCES]| une_cible_de_la_ligne(ligne, r, taux_critique, &etats, mode, deja);
                en_moyenne(ligne, &frappe.res, &compteurs, sous).map(|une| une.0 * i64::from(taux) / 100)
            };
            let Some(premiere) = une(deja) else {
                continue;
            };
            let suivante = if fois > 1 && etats.premier_a_part() { une(true).unwrap_or(premiere) } else { premiere };
            montant.attendu += Damage(premiere + suivante * (fois - 1));
            deja |= ligne.invocation.is_none();
            if self.attendu_seul {
                continue;
            }
            let mut seule = ligne.clone();
            if frappe.une_fois {
                seule.repeats_per.clear();
            }
            match par_taux.iter_mut().find(|(t, _)| *t == taux) {
                Some((_, l)) => l.push(seule),
                None => par_taux.push((taux, vec![seule])),
            }
        }
        // Une attaque d'invocation a son propre taux.
        let peut = par_taux.iter().flat_map(|(_, l)| l).any(|l| l.crit.unwrap_or(taux_critique) != CritRate::NEVER);
        let sous = |res: &[u8; MAX_RESOURCES]| {
            let mut normal = (0, 0);
            let mut critique = peut.then_some((0, 0));
            let mut deja = frappe.deja;
            for (taux, lignes) in &par_taux {
                let part = |(a, b): (i64, i64)| (a * i64::from(*taux) / 100, b * i64::from(*taux) / 100);
                let (n, c, _) = moteur.fourchettes(lignes, peut, &etats, res, deja);
                deja |= lignes.iter().any(|l| l.invocation.is_none());
                let n = part(n);
                normal = (normal.0 + n.0, normal.1 + n.1);
                critique = match (critique, c.map(part)) {
                    (Some(a), Some(b)) => Some((a.0 + b.0, a.1 + b.1)),
                    _ => None,
                };
            }
            (normal, critique)
        };
        // Des cartes encore inconnues : de ce qu'elles donnent de moins à ce qu'elles donnent de plus.
        let attente = EnAttente::dans(&compteurs, &frappe.res).filter(|_| !par_taux.is_empty());
        let etendue = |a: (i64, i64), b: (i64, i64)| (a.0.min(b.0), a.1.max(b.1));
        (montant.normal, montant.critique) = match attente {
            None => sous(&frappe.res),
            Some(cartes) => cartes
                .issues(par_taux.iter().flat_map(|(_, l)| l), &frappe.res)
                .iter()
                .map(|(res, _)| sous(res))
                .reduce(|(n, c), (n2, c2)| (etendue(n, n2), c.zip(c2).map(|(a, b)| etendue(a, b))))
                .unwrap_or_default(),
        };
        montant
    }

    fn multiplicateur(&self, impair: bool) -> FinalMultiplier {
        let absent = if impair { When::EvenTurns } else { When::OddTurns };
        let percents: Vec<u32> = self
            .build
            .modifiers
            .iter()
            .filter(|m| m.when != absent)
            .map(|m| m.percent)
            .collect();
        FinalMultiplier::from_percents(&percents)
    }

    /// Un état vient de répondre : son porteur d'abord, puis les ennemis que sa zone atteint
    /// autour ; un glyphe prend ceux qui s'y tiennent.
    fn frappe_d_etat(
        &self,
        etat: usize,
        effet: usize,
        foyer: &Foyer,
        res: &[u8; MAX_RESOURCES],
        impair: bool,
        poses: &[Application],
    ) -> Result<Vec<Coup>, Refus> {
        let def = &self.regles.resources[etat].while_present[effet];
        let mut atteintes = self.atteintes(&def.lines, foyer.lanceur, foyer.centre.into(), false, foyer.porteur);
        let recu = |a: &&Amorti| Some(a.ennemi) == foyer.porteur && a.etat == etat;
        if let Some(recu) = self.amortis.iter().find(recu) {
            atteintes.iter_mut().flatten().for_each(|(_, taux)| *taux = *taux * recu.taux / 100);
        }
        let figees = self.par_frappe.iter().find(|p| p.etat == etat).zip(foyer.porteur);
        let combien = match figees {
            Some((p, porteur)) => p.figees[porteur],
            None => atteintes.iter().map(Vec::len).max().unwrap_or(1),
        };
        let mut touches: Vec<usize> = Vec::new();
        for &(e, _) in atteintes.iter().flatten() {
            if !touches.contains(&e) {
                touches.push(e);
            }
        }
        // Un état frappe sans les autres : seuls son palier et les bonus qu'il garde se lisent.
        // Chaque cumul frappe pour les siens.
        let par_cumul = !poses.is_empty() && self.cumulent & (1 << etat) != 0;
        let poses: Vec<Option<&Application>> = if poses.is_empty() { vec![None] } else { poses.iter().map(Some).collect() };
        let mut coups: Vec<(String, Montant)> = Vec::new();
        for pose in poses {
            let moteur = match pose {
                Some(pose) => self.moteur_aux_pm(combien, Reach::Ranged, pose.pm)?,
                None => self.moteur(combien, Reach::Ranged)?,
            };
            let Some(detente) = moteur.state_triggers.iter().find(|t| t.state == etat && t.effect == effet) else {
                return Ok(Vec::new());
            };
            let mut lus = pose.map_or([0; MAX_RESOURCES], |pose| pose.res);
            if let Some(p) = detente.palier {
                lus[p] = if par_cumul { 1 } else { res[p] };
            }
            for (rang, &e) in touches.iter().enumerate() {
                let taux: Vec<Option<(usize, u32)>> = atteintes
                    .iter()
                    .map(|t| t.iter().enumerate().find(|(_, (x, _))| *x == e).map(|(rang, (_, taux))| (rang, *taux)))
                    .collect();
                let frappe = Frappe {
                    lignes: &detente.lines,
                    taux: &taux,
                    critique: detente.crit_rate,
                    critique_modifiable: pose.is_some() && detente.crit_rate != CritRate::NEVER,
                    livraison: Delivery::Spell,
                    res: lus,
                    une_fois: false,
                    deja: true,
                    pose,
                };
                let montant = self.frapper(&moteur, &frappe, e, impair);
                match coups.get_mut(rang) {
                    Some((_, somme)) => *somme = std::mem::take(somme).plus(montant),
                    None => coups.push((detente.source.clone(), montant)),
                }
            }
        }
        let coups = touches.into_iter().zip(coups);
        Ok(coups.map(|(e, (source, montant))| montant.coup(e, &source, Origine::Etat)).collect())
    }

    /// Une charge qui échoit : sur l'ennemi qui la porte, ou dans sa zone au sol.
    fn frappe_de_charge(
        &self,
        charge: usize,
        atteintes: &[Vec<(usize, u32)>],
        impair: bool,
    ) -> Result<Vec<Coup>, Refus> {
        let combien = atteintes.iter().map(Vec::len).max().unwrap_or(1);
        let moteur = self.moteur(combien, Reach::Ranged)?;
        let compilee = &moteur.schedules[charge];
        let mut touches: Vec<usize> = Vec::new();
        for &(e, _) in atteintes.iter().flatten() {
            if !touches.contains(&e) {
                touches.push(e);
            }
        }
        Ok(touches
            .into_iter()
            .map(|e| {
                let taux: Vec<Option<(usize, u32)>> = atteintes
                    .iter()
                    .map(|t| t.iter().enumerate().find(|(_, (x, _))| *x == e).map(|(rang, (_, taux))| (rang, *taux)))
                    .collect();
                let m = self.frapper(
                    &moteur,
                    &Frappe {
                        lignes: &compilee.lines,
                        taux: &taux,
                        critique: compilee.crit_rate,
                        critique_modifiable: false,
                        livraison: Delivery::Spell,
                        res: [0; MAX_RESOURCES],
                        une_fois: false,
                        deja: true,
                        pose: None,
                    },
                    e,
                    impair,
                );
                m.coup(e, &compilee.source, Origine::Differe)
            })
            .collect())
    }

    fn frappe_au_sol(&self, pose: &AuSol, impair: bool) -> Result<Vec<Coup>, Refus> {
        let lignes = &self.charges[pose.charge].lignes;
        let atteintes = self.atteintes(lignes, pose.lanceur, pose.visee.into(), false, None);
        self.frappe_de_charge(pose.charge, &atteintes, impair)
    }

    /// Les dégâts que le moteur a demandés pendant un geste, chiffrés.
    fn coups_releves(&self, relevees: Vec<Relevee>, suivi: usize, impair: bool) -> Result<Vec<Coup>, Refus> {
        let mut coups = Vec::new();
        for r in relevees {
            match r {
                Relevee::Coup(c) => coups.push(c),
                Relevee::Etat { etat, effet, res, poses } => {
                    if let Some(foyer) = self.foyer(etat, suivi) {
                        coups.extend(self.frappe_d_etat(etat, effet, &foyer, &res, impair, &poses)?);
                    }
                }
                Relevee::Charge(charge) => {
                    let centre = self.ennemis[suivi].case;
                    let atteintes =
                        self.atteintes(&self.charges[charge].lignes, self.lanceur, centre.into(), false, Some(suivi));
                    coups.extend(self.frappe_de_charge(charge, &atteintes, impair)?);
                }
            }
        }
        Ok(coups)
    }

    /// D'où frappe un état qui répond sur ce suivi.
    fn foyer(&self, etat: usize, suivi: usize) -> Option<Foyer> {
        if self.des_glyphes & (1 << etat) != 0 {
            return self.glyphe(etat).map(|g| Foyer { lanceur: g.lanceur, centre: g.visee, porteur: None });
        }
        let porteur = if self.a_la_cible & (1 << etat) != 0 {
            Some(suivi).filter(|&s| s < self.personne())
        } else {
            self.cible_du_lanceur(suivi)
        };
        porteur.map(|p| Foyer { lanceur: self.lanceur, centre: self.ennemis[p].case, porteur })
    }

    fn glyphe(&self, etat: usize) -> Option<&Glyphe> {
        self.glyphes.iter().find(|g| g.etat == etat)
    }

    /// Le glyphe que poserait ce compteur, pour un sort lancé sur cette case ; `None` s'il
    /// n'en compte pas un.
    fn glyphe_de(&self, etat: usize, visee: Case) -> Option<Glyphe> {
        let pose = self.regles.resources[etat].au_sol?;
        let visee = case_du_glyphe(pose, self.lanceur, visee, self.ennemi_sur(visee).is_some());
        Some(Glyphe { etat, lanceur: self.lanceur, visee })
    }

    /// Les cases d'un glyphe, celles de ses coups ; la seule case visée sans zone.
    fn zone_du_glyphe(&self, etat: usize) -> Option<&AreaDef> {
        self.regles.resources[etat].while_present.iter().flat_map(|e| &e.lines).find_map(|l| l.area.as_ref())
    }

    fn couvre(&self, glyphe: &Glyphe, case: Case) -> bool {
        match self.zone_du_glyphe(glyphe.etat) {
            Some(zone) => {
                touches_de_la_zone(zone, glyphe.lanceur, glyphe.visee, &[case]).is_some_and(|t| !t.is_empty())
            }
            None => case == glyphe.visee,
        }
    }

    /// Un état du lanceur qui frappe ne vise personne : il prend l'ennemi le plus
    /// proche, une seule fois.
    fn cible_du_lanceur(&self, suivi: usize) -> Option<usize> {
        (0..self.ennemis.len())
            .filter(|&e| self.ennemis[e].present)
            .min_by_key(|&e| (self.lanceur.distance(self.ennemis[e].case), e))
            .filter(|&e| e == suivi)
    }

    // -- lire l'état -----------------------------------------------------------

    fn portes(&self, suivi: usize, masque: Masque) -> Vec<Porte> {
        let Suivi { etat, noeud, .. } = &self.suivis[suivi];
        let mut portes = Vec::new();
        for ((i, r), rang) in self.regles.resources.iter().enumerate().zip(rangs_des_cumuls(&self.regles)) {
            if masque & (1 << i) == 0 || noeud.res[i] == 0 {
                continue;
            }
            let mut porte = |valeur, tours| portes.push(Porte { id: r.id.clone(), valeur, tours });
            match (&r.duration, rang) {
                (Some(d), Some(rang)) => {
                    let avant = ages(r.max, etat.res[i], etat.timer[i]);
                    let restent = vieillir(d.turns, avant, noeud.res[i], noeud.frais.de(rang));
                    for (tours, cumuls) in (0u8..).zip(restent).filter(|(_, cumuls)| *cumuls > 0) {
                        porte(cumuls, Some(tours));
                    }
                }
                (Some(d), None) if noeud.applied & (1 << i) != 0 => porte(noeud.res[i], Some(d.turns)),
                (Some(_), None) => porte(noeud.res[i], Some(etat.timer[i].saturating_sub(1))),
                (None, _) => porte(noeud.res[i], self.reste_a_glisser(i)),
            }
        }
        portes
    }

    /// Un compteur qui passe de l'un à l'autre tient un tour de plus par compteur qui suit,
    /// tant qu'ils agissent.
    fn reste_a_glisser(&self, i: usize) -> Option<u8> {
        let compteurs = &self.regles.resources;
        let suivant = |i: &usize| {
            let id = compteurs[*i].shifts_into.as_ref()?;
            compteurs.iter().position(|x| x.id == *id).filter(|s| self.lus.iter().any(|lus| lus.contains(s)))
        };
        let recoit = compteurs.iter().any(|x| x.shifts_into.as_ref() == Some(&compteurs[i].id));
        (recoit || compteurs[i].shifts_into.is_some()).then(|| std::iter::successors(suivant(&i), suivant).count() as u8)
    }

    /// Ce que le lanceur porte.
    pub fn du_lanceur(&self) -> Vec<Porte> {
        self.portes(self.personne(), !(self.a_la_cible | self.des_glyphes))
    }

    /// Ce qui est au sol, les glyphes d'abord.
    pub fn restes(&self) -> Vec<Reste> {
        let Ok(moteur) = self.moteur(1, Reach::Ranged) else { return Vec::new() };
        let cases = |lignes: &mut dyn Iterator<Item = &LineDef>, lanceur, visee| {
            let mut zone: Vec<Case> = Vec::new();
            for l in lignes {
                let siennes = l.area.as_ref().and_then(|a| cases_de_la_zone(a, lanceur, visee));
                for c in siennes.unwrap_or_else(|| vec![visee]) {
                    if !zone.contains(&c) {
                        zone.push(c);
                    }
                }
            }
            zone
        };
        let glyphe = |g: &Glyphe| {
            let detente = moteur.state_triggers.iter().find(|t| t.state == g.etat)?;
            let mut lignes = self.regles.resources[g.etat].while_present.iter().flat_map(|e| &e.lines);
            let porte = self.portes(self.personne(), 1 << g.etat);
            Some(Reste {
                source: detente.source.clone(),
                case: g.visee,
                zone: cases(&mut lignes, g.lanceur, g.visee),
                tours: porte.first().and_then(|p| p.tours).unwrap_or(0),
                differe: false,
            })
        };
        let differee = |a: &AuSol| Reste {
            source: moteur.schedules[a.charge].source.clone(),
            case: a.visee,
            zone: cases(&mut self.charges[a.charge].lignes.iter(), a.lanceur, a.visee),
            tours: a.reste,
            differe: true,
        };
        self.glyphes.iter().filter_map(glyphe).chain(self.au_sol.iter().map(differee)).collect()
    }

    /// Les combinaisons des Mains jouées qui comptent encore, et les tours qui leur restent.
    pub fn mains_jouees(&self) -> Vec<(String, u8)> {
        let Ok(moteur) = self.moteur(1, Reach::Ranged) else { return Vec::new() };
        let Suivi { etat, noeud, .. } = &self.suivis[self.personne()];
        let comptees = moteur.poker.iter().flat_map(|p| p.comptees(&etat.jouees, &noeud.main));
        comptees.map(|(id, tours)| (id.to_string(), tours)).collect()
    }

    /// Ce qu'un ennemi porte.
    pub fn de_l_ennemi(&self, ennemi: usize) -> Vec<Porte> {
        self.portes(ennemi, self.a_la_cible)
    }

    /// Les PM que lui donnent les états qu'il porte.
    pub fn pm_des_etats(&self) -> i32 {
        let res = &self.suivis[self.personne()].noeud.res;
        let etats = self.regles.resources.iter().zip(res).filter(|(r, v)| **v > 0 && r.scope == Scope::Caster);
        let pm = |(r, v): (&dofus_ruleset::ResourceDef, &u8)| {
            let de_ce_rang = r.pm_par_valeur.get(usize::from(*v) - 1).copied().unwrap_or(0);
            i32::from(r.grants_mp.unwrap_or(0)) + i32::from(de_ce_rang)
        };
        etats.map(pm).sum()
    }

    /// Le lanceur porte-t-il cet état du jeu ? `None` quand aucun compteur ne le suit.
    pub fn le_lanceur_porte(&self, etat: u32) -> Option<bool> {
        self.porte(self.personne(), self.etats_du_lanceur.get(&etat))
    }

    /// Cet ennemi porte-t-il cet état du jeu ? `None` quand aucun compteur ne le suit.
    pub fn l_ennemi_porte(&self, ennemi: usize, etat: u32) -> Option<bool> {
        self.porte(ennemi, self.etats_d_un_ennemi.get(&etat))
    }

    fn porte(&self, suivi: usize, porteurs: Option<&Vec<Porteur>>) -> Option<bool> {
        let res = &self.suivis[suivi].noeud.res;
        porteurs.map(|p| p.iter().any(|p| p.porte(res)))
    }
}

fn suit_les_pm(m: &DamageModifier) -> bool {
    match m {
        DamageModifier::Characteristic { per_mp_used, .. } => *per_mp_used,
        DamageModifier::DomainPercent { less_per_mp_used, .. } => *less_per_mp_used != 0,
        _ => false,
    }
}

/// Un bonus des règles ou une ligne de ces sorts suit-il les PM du tour ?
fn lisent_les_pm(regles: &Ruleset, sorts: &[SpellDef]) -> bool {
    let ligne =
        |l: &LineDef| l.scales_with_mp_left || l.base_bonus.iter().any(|b| matches!(b, BaseBonus::PerMpUsed { .. }));
    let differee = |e: &Effect| matches!(e, Effect::Schedule { payload, .. } if payload.iter().any(ligne));
    regles.resources.iter().any(|r| {
        r.modifies_damage.iter().chain(r.paliers.iter().flatten()).any(suit_les_pm)
            || r.while_present.iter().flat_map(|w| &w.lines).any(ligne)
    }) || sorts.iter().any(|s| s.lines.iter().any(ligne) || s.effects.iter().any(differee))
}

/// Les compteurs dont dépendent les dégâts d'un sort : ce que ses lignes et ses poussées
/// lisent, et ce que ses propres effets demandent avant de frapper.
fn compteurs_lus(sort: &Spell, regles: &Ruleset) -> Vec<usize> {
    let mut lus = sort.damage_deps.clone();
    lus.extend(regles.resources.iter().enumerate().filter_map(|(r, def)| {
        let mut bonus = def.modifies_damage.iter().chain(def.paliers.iter().flatten());
        bonus.any(|m| matches!(m, DamageModifier::PushDamage { .. })).then_some(r)
    }));
    for e in sort.effects.iter().chain(sort.reponses.iter().flat_map(|r| &r.effets)) {
        if let Eff::Gain { requires: Some(x), .. }
        | Eff::Consume { requires: Some(x), .. }
        | Eff::Reset { requires: Some(x), .. } = e
        {
            lus.push(x.res);
            lus.extend(x.et.iter().flatten().map(|(r, ..)| *r));
            lus.extend((0..MAX_RESOURCES).filter(|r| x.aucun & (1 << r) != 0));
        }
    }
    lus.sort_unstable();
    lus.dedup();
    lus
}

/// Ce qu'une ligne attend des compteurs.
fn conditions_de(ligne: &LineDef) -> impl Iterator<Item = ResourceIs> {
    ligne.active_at.as_ref().map(|a| a.conditions()).unwrap_or_default().into_iter()
}

/// Qui un lancer atteint.
struct Visee {
    /// Pour chaque ligne, les ennemis atteints et leur taux ; pour un sort sans ligne, ceux
    /// de sa zone.
    lignes: Vec<Vec<(usize, u32)>>,
    /// L'ennemi sur la case visée.
    vise: Option<usize>,
    /// Le suivi dont le nœud donne la part du lanceur.
    pilote: usize,
    /// Le suivi sur lequel compte la limite par cible.
    compte_pour: Option<usize>,
    /// Tous les ennemis atteints, du plus proche de l'impact au plus lointain.
    touches: Vec<usize>,
}

/// Ce que ferait un lancer.
#[derive(Default)]
struct Essai {
    coups: Vec<Coup>,
    /// Où il laisse chaque ennemi atteint, ou le lanceur seul.
    apres: Vec<(usize, Node)>,
    /// Les frappes différées qu'il pose au sol.
    posees: Vec<usize>,
    /// Ce que gardent les états de chacun, si ce lancer en pose un.
    applications: Option<Vec<Application>>,
}

impl Visee {
    /// Les ennemis que ses poussées blessent sont atteints aussi.
    fn pousser(&mut self, butees: &[Butee]) {
        for b in butees {
            if !self.touches.contains(&b.ennemi) {
                self.touches.push(b.ennemi);
            }
        }
    }
}

/// Une ligne sans critique ni bonus d'un compteur, sur un seul ennemi.
fn ligne_seche(element: Element, jets: (i32, i32)) -> Line {
    Line {
        element,
        normal: Some(jets),
        critical: Some(jets),
        facteur: None,
        part: None,
        dommages_fixes: 0,
        puissance_propre: 0,
        sans_critique: true,
        invocation: None,
        crit: None,
        per_resource: Vec::new(),
        per_resource_gated: Vec::new(),
        steps: Vec::new(),
        while_resource: Vec::new(),
        while_all: Vec::new(),
        repeats_per: Vec::new(),
        par_cible: vec![100],
        plafond_cibles: Vec::new(),
        active_at: Vec::new(),
        combinaison: None,
        brut: None,
        tirage: None,
        jette: None,
        autour: false,
        rebond: false,
        epargne: None,
    }
}

/// Des lignes à chiffrer sur un ennemi.
struct Frappe<'a> {
    lignes: &'a [Line],
    taux: &'a [Option<(usize, u32)>],
    critique: CritRate,
    critique_modifiable: bool,
    livraison: Delivery,
    res: [u8; MAX_RESOURCES],
    /// Une ligne répétée par ennemi : chacun n'en prend qu'une.
    une_fois: bool,
    /// Ni un sort ni l'arme : ce que l'ennemi doit au premier coup n'y compte pas.
    deja: bool,
    /// Pour le coup d'un état qui les garde, les bonus de son lancer.
    pose: Option<&'a Application>,
}

#[derive(Default)]
struct Montant {
    attendu: Damage,
    normal: (i64, i64),
    critique: Option<(i64, i64)>,
}

impl Montant {
    /// Les fourchettes, de ce que l'un donne de moins à ce que l'autre donne de plus.
    fn etendre(self, autre: Montant) -> Montant {
        let etendue = |a: (i64, i64), b: (i64, i64)| (a.0.min(b.0), a.1.max(b.1));
        Montant {
            normal: etendue(self.normal, autre.normal),
            critique: match (self.critique, autre.critique) {
                (Some(a), Some(b)) => Some(etendue(a, b)),
                (a, b) => a.or(b),
            },
            ..self
        }
    }

    fn plus(self, autre: Montant) -> Montant {
        let somme = |(a, b): ((i64, i64), (i64, i64))| (a.0 + b.0, a.1 + b.1);
        Montant {
            attendu: self.attendu + autre.attendu,
            normal: somme((self.normal, autre.normal)),
            critique: self.critique.zip(autre.critique).map(somme),
        }
    }

    fn coup(self, ennemi: usize, source: &str, origine: Origine) -> Coup {
        Coup {
            ennemi,
            source: source.to_string(),
            origine,
            degats: self.attendu,
            normal: self.normal,
            critique: self.critique,
        }
    }
}

/// Des dégâts que le moteur a demandés, à chiffrer une fois le geste fini.
enum Relevee {
    Coup(Coup),
    Etat {
        etat: usize,
        effet: usize,
        res: [u8; MAX_RESOURCES],
        /// Ce qu'il garde de ses lancers.
        poses: Vec<Application>,
    },
    Charge(usize),
}

/// Les montants d'un geste sur un seul ennemi. Aucun effet ne dépend d'un montant :
/// les coups des états et des charges se relèvent, et se chiffrent après.
struct SurUnEnnemi<'c, 'r> {
    combat: &'c Combat<'r>,
    suivi: usize,
    present: bool,
    sort: Option<usize>,
    /// Ce suivi est-il la cible visée.
    vise: bool,
    /// Se tient-il sur la case visée.
    sur_la_case: bool,
    taux: Vec<Option<(usize, u32)>>,
    poussees: Vec<Poussee>,
    /// Une poussée du lancer bute, sur cet ennemi ou sur un autre.
    bute: bool,
    /// Le lancer n'atteint personne : ses frappes différées restent sur sa case.
    personne: bool,
    /// La case que vise le lancer.
    visee: Option<Case>,
    /// Les glyphes frappent une fois par geste, quel que soit le nombre d'ennemis atteints :
    /// est-ce sur ce suivi ?
    pour_le_sol: bool,
    au_sol: RefCell<Vec<usize>>,
    releve: RefCell<Vec<Relevee>>,
    /// Celles du combat, dès que ce geste y ajoute.
    applications: RefCell<Option<Vec<Application>>>,
}

impl Montants for SurUnEnnemi<'_, '_> {
    fn lignes(&self, moteur: &Engine, sort: &Spell, res: &[u8; MAX_RESOURCES], impair: bool) -> Damage {
        let Some(i) = self.sort.filter(|_| self.present && self.taux.iter().any(Option::is_some)) else {
            return Damage::ZERO;
        };
        let combat = self.combat;
        // Une ligne qui frappe chaque porteur d'un compteur d'ennemis le lit à leur
        // nombre, et n'en frappe qu'un ici.
        let mut res = *res;
        let denombre = combat.sorts[i].lines.iter().find_map(|l| combat.denombre_par(l));
        if let Some(c) = denombre {
            res[c] = combat.suivis[combat.personne()].noeud.res[c];
        }
        let montant = combat.frapper_du_sort(
            moteur,
            i,
            &Frappe {
                lignes: &sort.lines,
                taux: &self.taux,
                critique: sort.crit_rate,
                critique_modifiable: sort.can_crit,
                livraison: sort.lancer.delivery,
                res,
                une_fois: denombre.is_some(),
                deja: false,
                pose: None,
            },
            self.suivi,
            impair,
        );
        let attendu = montant.attendu;
        if attendu != Damage::ZERO {
            self.releve
                .borrow_mut()
                .push(Relevee::Coup(montant.coup(self.suivi, &sort.id, Origine::Lancer)));
        }
        attendu
    }

    fn detente(&self, _: &Engine, detente: &StateTrigger, res: &[u8; MAX_RESOURCES], _: bool) -> Damage {
        let glyphe = self.combat.des_glyphes & (1 << detente.state) != 0;
        let releve = if glyphe { self.pour_le_sol } else { self.present };
        if releve {
            let porteur = if glyphe { self.combat.personne() } else { self.suivi };
            let neuves = self.applications.borrow();
            let toutes = neuves.as_ref().unwrap_or(&self.combat.applications);
            let siennes = &toutes[siennes(toutes, porteur, detente.state)];
            let parties = siennes.len().saturating_sub(self.combat.poses_de(detente.state, res));
            self.releve.borrow_mut().push(Relevee::Etat {
                etat: detente.state,
                effet: detente.effect,
                res: *res,
                poses: siennes[parties..].to_vec(),
            });
        }
        Damage::ZERO
    }

    fn d_avant(&self, _: &Engine, _: &StateTrigger, _: &[u8; MAX_RESOURCES], _: &[u8; MAX_RESOURCES]) -> Damage {
        Damage::ZERO
    }

    fn garder(&self, _: &Engine, etat: usize, combien: u8, node: &mut Node, _: bool) {
        let combat = self.combat;
        if combat.gardent[etat].is_some() {
            let mut applications = self.applications.borrow_mut();
            let toutes = applications.get_or_insert_with(|| combat.applications.clone());
            combat.retenir(toutes, self.suivi, etat, combien, &node.res);
        }
    }

    fn charge(&self, moteur: &Engine, charge: usize, _: bool) -> Damage {
        if self.present && !moteur.schedules[charge].lines.is_empty() {
            self.releve.borrow_mut().push(Relevee::Charge(charge));
        }
        Damage::ZERO
    }

    fn poussees<'a>(&'a self, _: &'a Spell) -> &'a [Poussee] {
        &self.poussees
    }

    fn poussee(&self, sort: &Spell, (attendu, normal): Bute) {
        if self.present {
            let montant = Montant { attendu, normal, critique: None };
            self.releve.borrow_mut().push(Relevee::Coup(montant.coup(self.suivi, &sort.id, Origine::Poussee)));
        }
    }

    fn bute(&self, _: bool) -> bool {
        self.bute
    }

    fn ferme(&self, _: &Engine, compteur: usize) -> bool {
        let combat = self.combat;
        let bit: Masque = 1 << compteur;
        if combat.a_la_cible & bit == 0 {
            return combat.denombre & bit != 0;
        }
        // Un compteur de la cible ne monte que sur un ennemi.
        self.suivi == combat.personne()
    }

    fn sans_effet(&self, effet: usize, sur: Option<Sur>) -> bool {
        let combat = self.combat;
        if sur.is_some_and(|s| (s == Sur::Cible) != self.sur_la_case) {
            return true;
        }
        match self.sort.map(|i| &combat.sorts[i].effects[effet]) {
            Some(Effect::Gain { in_aura: true, per_target_cap: Some(_), .. }) => combat.combien_dans_l_aura() == 0,
            Some(Effect::Gain { in_aura: true, .. }) => {
                self.suivi == combat.personne() || !combat.dans_l_aura(self.suivi)
            }
            // Le glyphe s'en charge, une fois posé.
            Some(Effect::Gain { du_glyphe: true, .. }) => true,
            _ => false,
        }
    }

    fn rang(&self, _: &Spell, ligne: usize, de_pres: bool) -> Option<usize> {
        let ennemi = self.combat.ennemis.get(self.suivi).filter(|_| self.present)?;
        let a_portee = !de_pres || portee_du_coup(self.combat.lanceur, ennemi.case) == Reach::Melee;
        self.taux.get(ligne).copied().flatten().filter(|_| a_portee).map(|(rang, _)| rang)
    }

    fn arme(&self, _: &Engine, charge: usize) -> bool {
        match self.combat.charges[charge].pose {
            Pose::Lanceur => true,
            Pose::Touches => !self.personne,
            Pose::FinDeTour => !self.personne && self.vise,
            Pose::Visee if !self.personne => self.vise,
            Pose::Visee | Pose::Sol => {
                self.au_sol.borrow_mut().push(charge);
                false
            }
        }
    }

    fn poussee_de_tour(&self, _: &Engine, _: usize, _: Damage) -> Damage {
        Damage::ZERO
    }

    /// Un glyphe part quand le sort vise une de ses cases, quoi que le joueur ait déclaré.
    fn repond(&self, sort: &Spell, detente: &StateTrigger, res: &[u8; MAX_RESOURCES]) -> bool {
        let combat = self.combat;
        if combat.des_glyphes & (1 << detente.state) == 0 {
            return Tables.repond(sort, detente, res);
        }
        let couvre = |g: &Glyphe| self.visee.is_some_and(|c| combat.couvre(g, c));
        combat.glyphe(detente.state).is_some_and(couvre)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode, StateHash};
    use std::hash::BuildHasher;

    /// Tout ce qu'un geste change se voit à l'empreinte, et un moment le rend.
    #[test]
    fn un_moment_rend_tout_ce_que_l_empreinte_voit() {
        let iop = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets/iop.yaml");
        let regles = Ruleset::load(iop).unwrap();
        let build = Build {
            name: "banc".into(),
            profile: Default::default(),
            base_ap: 7,
            base_mp: 3,
            crit_bonus_percent: 0,
            modifiers: vec![],
            deck: vec![],
        };
        let scenario = Scenario {
            poussees_bloquees: false,
            horizon: 1,
            etalement: 0,
            placement: None,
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
        };
        let ennemi = |x| Ennemi { case: Case::new(x, 0), resistance: Resistance::NONE, present: true };
        let mut c = Combat::new(&regles, build, scenario, Case::new(0, 0), vec![ennemi(1), ennemi(2)]).unwrap();
        let empreinte = |c: &Combat| {
            let mut h = StateHash.build_hasher();
            c.empreinte(&mut h);
            h.finish()
        };
        let changer: [fn(&mut Combat); 18] = [
            |c| c.par_ennemi.push(ParEnnemiTouche { compteur: 0, unite: 1, plafond: 1, touches: 1 }),
            |c| c.par_frappe.push(ParFrappe { compteur: 0, etat: 1, frappes: 1, figees: vec![] }),
            |c| c.tour += 1,
            |c| c.ouvert = true,
            |c| c.lanceur.x += 1,
            |c| c.ennemis[1].case.y += 1,
            |c| c.ennemis[1].present = false,
            |c| c.emmene = Some(1),
            |c| c.pm_du_tour += 1,
            |c| c.pm_depenses += 1,
            |c| c.suivis[1].noeud.ap += 1,
            |c| c.suivis[1].lances[0] += 1,
            |c| c.au_sol.push(AuSol { charge: 0, lanceur: c.lanceur, visee: c.lanceur, reste: 1 }),
            |c| c.glyphes.push(Glyphe { etat: 0, lanceur: c.lanceur, visee: c.lanceur }),
            |c| c.amortis.push(Amorti { ennemi: 0, etat: 0, taux: 90 }),
            |c| {
                let (res, pm, par_ennemi) = ([0; MAX_RESOURCES], (0, 0), vec![]);
                c.applications.push(Application { suivi: 0, etat: 0, res, impair: true, pm, par_ennemi });
            },
            |c| c.aura_partout = true,
            |c| c.aura_sur = Some(1),
        ];
        let (depart, avant) = (c.moment(), empreinte(&c));
        for (i, change) in changer.iter().enumerate() {
            change(&mut c);
            assert_ne!(empreinte(&c), avant, "changement {i}");
            c.revenir(&depart);
            assert_eq!(empreinte(&c), avant, "changement {i}");
        }
    }
}
