//! Multi-turn rotation solver.
//!
//! Two nested searches:
//!
//! * within a turn, enumerate reachable end-of-turn states under the AP budget,
//!   cast limits, cooldowns and resource rules;
//! * across turns, one wave of states per turn, without those another one beats
//!   everywhere (`vagues.rs`).
//!
//! Cost is roughly `horizon * |inter-turn states| * |within-turn states|`, and
//! each state count is a product of per-mechanic domains: the wall is mechanic
//! count rather than spell count, and one spell carrying a persistent state
//! costs more than six stateless ones.

#![forbid(unsafe_code)]

pub mod combat;
mod gardes;
mod howard;
mod poker;
mod table;
#[cfg(test)]
mod un_tour;
mod vagues;

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

pub use dofus_damage::Reach;

use dofus_damage::{
    compat_midpoint_crit, expected_line, raw_line, CastContext, CritRate, Damage, DamageProfile,
    Delivery, Element, FinalMultiplier, Resistance, SpellLine, SCALE,
};
pub use dofus_grid::Case;
use gardes::Gardes;
use poker::{DuTour, Jeu, Jouees, Poker};
use table::Table;
use dofus_ruleset::{
    AreaDef, Aim, AtCap, Autour, BaseBonus, Condition, Critere, DamageModifier, Effect, Jet, LineDef, Maybe,
    Monotone, OnExpire, Refresh, RequiresAt, ResourceIs, Ruleset, Scope, SelonAura, SpellDef,
    StateTrigger as StateTriggerDef, Sur,
};

/// A small multiply-xor hasher for solver states.
///
/// The standard library defaults to SipHash, which is the right choice for maps
/// keyed on untrusted input. These maps are keyed on states the solver itself
/// produced, and they are probed millions of times per solve, so the
/// cryptographic strength is pure cost.
#[derive(Default, Clone, Copy)]
pub struct StateHasher(u64);

impl std::hash::Hasher for StateHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 ^= self.0 >> 29;
    }
    fn write_u8(&mut self, value: u8) {
        self.write_u64(u64::from(value));
    }
    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
    fn write_i16(&mut self, value: i16) {
        self.write_u64(value as u64);
    }
}

#[derive(Default, Clone, Copy)]
pub struct StateHash;

impl std::hash::BuildHasher for StateHash {
    type Hasher = StateHasher;
    fn build_hasher(&self) -> StateHasher {
        StateHasher(0)
    }
}

type Map<K, V> = HashMap<K, V, StateHash>;

/// Resources per engine. A state holds a byte or two for each, so every search pays for
/// this number; a [`Masque`] has room for more.
pub const MAX_RESOURCES: usize = 40;
/// One bit per resource.
type Masque = u64;
/// Spells per engine; their masks are u32, which is the hard ceiling.
pub const MAX_SPELLS: usize = 32;
/// A la place des lancers d'un sort que plus rien ne fera partir de ce tour.
const FERME: u8 = u8::MAX;
pub const MAX_BUDGETS: usize = 4;
pub const MAX_SCHEDULES: usize = 4;
pub const MAX_STATE_TRIGGERS: usize = 16;
/// Les compteurs dont chaque cumul tient sa propre durée : un quartet chacun dans [`Frais`].
pub const MAX_CUMULS: usize = 8;
/// Les sorts dont un lancer change la relance : un quartet chacun dans [`Relances`].
pub const MAX_RELANCES: usize = 16;

/// Whether stealing AP from the target is assumed to work. It is not: a steal
/// is opposed by the target's AP-removal resistance, and endgame monsters carry
/// enough of it that the attempt fails, so counting the stolen AP would spend
/// action points the turn never has. A named constant rather than a deletion
/// from the rulesets, because the game data does say the spell steals AP; the
/// spells concerned declare the assumption so the player reads it too.
pub const AP_THEFT_LANDS: bool = false;

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Always,
    OddTurns,
    EvenTurns,
}

/// Le lanceur, la case visée et les ennemis, en cases de grille. Personne ne
/// bouge entre deux sorts, comme `pm_depenses` déclare une dépense sans simuler
/// le trajet ; chaque sort peut viser sa propre case (`visees`, par identifiant, ou par
/// nom pour chaque façon de le lancer), celle où sa zone touche le plus d'ennemis, et
/// vise `visee` sinon.
#[derive(Clone, Debug)]
pub struct Placement {
    pub lanceur: Case,
    pub visee: Case,
    pub ennemis: Vec<Case>,
    pub visees: HashMap<String, Case>,
    /// L'ennemi porté que jette chaque sort, sous les mêmes noms : la case de `visees` est
    /// alors celle d'un objet jeté. Un sort absent n'a personne à jeter.
    pub jets: HashMap<String, EnnemiJete>,
    /// La case où chaque sort téléporte le lanceur avant de frapper autour de lui, sous les
    /// mêmes noms ; un sort absent le laisse à sa place.
    pub arrivees: HashMap<String, Case>,
    /// Les ennemis que chaque sort peut viser d'ici, sous les mêmes noms : ceux qu'un état
    /// posé sur plusieurs peut marquer. Un sort absent les atteint tous.
    pub a_portee: HashMap<String, Vec<Case>>,
    /// Les poussées de chaque sort qui butent depuis sa case visée, par
    /// identifiant : seules elles font des dommages de poussée. Un sort absent
    /// ne pousse personne contre rien.
    pub poussees: HashMap<String, Vec<PousseeSurLaCarte>>,
}

/// L'ennemi qu'un sort jette, par son rang, la case où il tombe, et les poussées qui butent
/// depuis elle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnnemiJete {
    pub ennemi: usize,
    pub case: Case,
    pub poussees: Vec<PousseeSurLaCarte>,
}

/// La note d'un lancer qui jette l'ennemi porté, et non un objet.
pub const JETTE_UN_ENNEMI: &str = "jette un ennemi";

/// Une poussée d'un sort qui bute, pour un ennemi : les états qu'elle demande au
/// lanceur, les cases que l'obstacle retire, et la place de l'ennemi : 0 s'il est
/// poussé, puis 1, 2, 3 dans la file percutée, chacun prenant la moitié du
/// précédent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PousseeSurLaCarte {
    pub lanceur: Option<Critere>,
    pub cases: i32,
    pub rang: u8,
}

/// Où se tiennent les ennemis, pour la seule chose qui en dépende : combien de
/// fois une ligne de zone frappe, et à quel taux.
///
/// * `Declarees` : le joueur annonce un nombre d'ennemis et un étalement, et la
///   cible `i` se tient à `i * etalement` cases de l'impact.
/// * `Placees` porte des positions sur la grille : le moteur dessine la zone de
///   chaque ligne, regarde qui tombe dedans, et lit la distance.
///
/// Une forme que la grille ne sait pas dessiner retombe sur le régime déclaré,
/// et `placement_ignore` la nomme.
#[derive(Clone, Debug)]
pub enum Cibles {
    Declarees {
        combien: u8,
        etalement: u8,
    },
    Placees {
        lanceur: Case,
        visee: Case,
        ennemis: Vec<Case>,
        visees: HashMap<String, Case>,
        /// L'ennemi que jette chaque sort, et la case où il tombe.
        jets: HashMap<String, (usize, Case)>,
        /// La case où chaque sort téléporte le lanceur.
        arrivees: HashMap<String, Case>,
        /// Les ennemis que chaque sort peut viser.
        a_portee: HashMap<String, Vec<Case>>,
    },
}

impl Default for Cibles {
    fn default() -> Self {
        Cibles::Declarees {
            combien: 1,
            etalement: 0,
        }
    }
}

impl Cibles {
    /// Ce que le scénario met en jeu : le placement s'il y en a un, sinon la
    /// déclaration.
    pub fn depuis(scenario: &Scenario) -> Cibles {
        match &scenario.placement {
            Some(p) => Cibles::Placees {
                lanceur: p.lanceur,
                visee: p.visee,
                ennemis: p.ennemis.clone(),
                visees: p.visees.clone(),
                jets: p.jets.iter().map(|(nom, j)| (nom.clone(), (j.ennemi, j.case))).collect(),
                arrivees: p.arrivees.clone(),
                a_portee: p.a_portee.clone(),
            },
            None => Cibles::Declarees {
                combien: scenario.targets,
                etalement: scenario.etalement,
            },
        }
    }

    /// Les cibles telles qu'un sort les voit : sa propre case visée, au premier de ces
    /// noms qui en a une, l'ennemi qu'il jette, la case où il emmène le lanceur et les
    /// ennemis à sa portée, seuls de leur espèce.
    pub fn pour(&self, noms: &[&str]) -> Cibles {
        fn seul<T: Clone>(noms: &[&str], tous: &HashMap<String, T>) -> HashMap<String, T> {
            noms.iter().find_map(|n| tous.get_key_value(*n)).map(|(n, x)| (n.clone(), x.clone())).into_iter().collect()
        }
        match self {
            Cibles::Placees {
                lanceur,
                visee,
                ennemis,
                visees,
                jets,
                arrivees,
                a_portee,
            } => Cibles::Placees {
                lanceur: *lanceur,
                visee: noms.iter().find_map(|n| visees.get(*n)).copied().unwrap_or(*visee),
                ennemis: ennemis.clone(),
                visees: HashMap::new(),
                jets: seul(noms, jets),
                arrivees: seul(noms, arrivees),
                a_portee: seul(noms, a_portee),
            },
            declarees => declarees.clone(),
        }
    }

    /// Les mêmes, chaque ennemi à portée visé à son tour ; rien sans placement.
    fn sur_chacun(&self) -> Vec<Cibles> {
        let Cibles::Placees { ennemis, a_portee, .. } = self else {
            return Vec::new();
        };
        let sur = |case: &Case| {
            let mut ici = self.clone();
            if let Cibles::Placees { visee, .. } = &mut ici {
                *visee = *case;
            }
            ici
        };
        a_portee.values().next().unwrap_or(ennemis).iter().map(sur).collect()
    }

    /// Combien d'ennemis le scénario met en jeu, toutes zones confondues : non le
    /// nombre de cibles d'une ligne, bornée par sa propre zone, mais le plafond
    /// commun que lisent les effets qui comptent des ennemis sans dessiner de zone.
    pub fn nombre(&self) -> u8 {
        match self {
            Cibles::Declarees { combien, .. } => (*combien).max(1),
            Cibles::Placees { ennemis, .. } => {
                u8::try_from(ennemis.len()).unwrap_or(u8::MAX).max(1)
            }
        }
    }

    /// Les lignes dont la zone n'a pas pu être dessinée, retombées sur le régime
    /// déclaré : le seul moyen pour un appelant de savoir que le placement n'a pas
    /// servi sur ces sorts-là.
    pub fn placement_ignore(&self, ruleset: &Ruleset) -> Vec<String> {
        let Cibles::Placees { lanceur, visee, visees, .. } = self else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // Les modes d'un sort ont leurs propres lignes, et leur nom dit lequel.
        for spell in ruleset.spells.iter().flat_map(SpellDef::alternatives) {
            let visee = visees.get(&spell.id).unwrap_or(visee);
            for (i, line) in spell.lines.iter().enumerate() {
                // Ni le rebond ni la ligne qui frappe chaque ennemi ne lisent
                // leur zone.
                if line.every_target || line.rebound_within.is_some() {
                    continue;
                }
                let Some(area) = &line.area else { continue };
                if cases_de_la_zone(area, *lanceur, *visee).is_none() {
                    out.push(format!(
                        "{} (ligne {i}, forme {})",
                        spell.name.fr, area.shape
                    ));
                }
            }
        }
        out
    }
}

/// Les cases qu'une zone couvre, ou `None` quand la grille ne sait pas la
/// dessiner.
///
/// Le cas `l` est à part et c'est la grille qui le dit : la ligne depuis le
/// lanceur n'a pas de longueur propre, la sienne est la distance de tir.
pub fn cases_de_la_zone(area: &AreaDef, lanceur: Case, visee: Case) -> Option<Vec<Case>> {
    let taille = u16::from(area.size.unwrap_or(0));
    let taille2 = u16::from(area.size2);
    dofus_grid::tir::tir(
        area.shape,
        taille,
        taille2,
        lanceur,
        visee,
        &[],
        dofus_grid::tir::Contraintes::libre(0, u16::MAX),
    )
    .ok()
    .map(|t| t.cases)
}

/// A multiplicative final-damage modifier that comes from the build, not from
/// any spell. Turn-parity bonuses are invisible in spell data and live here.
#[derive(Clone, Debug)]
pub struct BuildModifier {
    pub id: String,
    pub percent: u32,
    pub when: When,
}

#[derive(Clone, Debug)]
pub struct Build {
    pub name: String,
    pub profile: DamageProfile,
    pub base_ap: u8,
    /// Les PM du build. Sert à convertir « PM dépensés » en « fraction de PM
    /// restants », ce que le Zénith du Iop lit. Zéro vaut « inconnu », et la
    /// fraction est alors prise à un.
    pub base_mp: u8,
    pub crit_bonus_percent: i32,
    pub modifiers: Vec<BuildModifier>,
    /// Spell ids in play. This is where the elemental path and the variant
    /// selection live: one ruleset serves every path of a class.
    pub deck: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Crit-weighted expectation over the roll distribution, after resistance.
    /// The objective anyone should actually optimise.
    Expected,
    /// Midpoint of the critical range, every hit critical, no resistance: the
    /// assumptions of the original prototypes, kept so the engine can be compared
    /// with them cast for cast. It overstates every spell by
    /// `(1 - p) * (critical - normal)` per line.
    PrototypeCompat,
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub horizon: u8,
    /// La valeur de départ des compteurs que le joueur renseigne lui-même.
    ///
    /// Indexée comme les ressources du ruleset. Un compteur marqué
    /// `declared_by_player` démarre le combat ici et n'en bouge plus.
    pub etats_declares: Vec<(String, u8)>,
    /// Combien de PM le joueur compte dépenser dans le tour : une déclaration,
    /// comme « Ennemis touchés », pas une simulation du déplacement. Quatre sorts du
    /// parc en dépendent : la Tourbière de l'Enutrof monte de 5 par PM utilisé
    /// jusqu'à six, le Zénith du Iop ajoute une ligne entière proportionnelle aux PM
    /// restants.
    pub pm_depenses: u8,
    /// Combien de cases séparent deux ennemis touchés par une même zone, déclaré
    /// par le joueur : le jeu retire `falloff_percent` par cran d'éloignement de
    /// l'impact. À zéro, tout le monde est collé au centre et prend cent pour cent,
    /// ce qui est un plafond ; à un, la deuxième cible est une case plus loin, la
    /// troisième deux, et ainsi de suite.
    pub etalement: u8,
    /// Où se tiennent le lanceur et les ennemis, quand le joueur les a posés sur
    /// une grille. Présent, il l'emporte sur `targets` et `etalement` pour toute
    /// ligne dont la zone se dessine ; les deux champs déclarés restent le repli,
    /// pour les formes que la grille ne dessine pas et pour tout appelant qui ne
    /// place rien.
    #[allow(clippy::doc_markdown)]
    pub placement: Option<Placement>,
    /// Turn parity matters when the build carries a parity-conditional bonus,
    /// and a player bursting on combat turn 3 has the opposite parity to one
    /// opening on turn 1.
    pub starting_turn_is_odd: bool,
    pub resistance: Resistance,
    /// Drop end-of-turn outcomes that another outcome beats on every dimension
    /// surviving the turn.
    ///
    /// Lossless if, and only if, the monotonicity the ruleset declares is true.
    /// A false declaration does not crash anything: it silently returns a
    /// suboptimal rotation, which is the worst way for a solver to be wrong.
    /// Turning this off gives the prune-free search to check against, which is
    /// what `dominance_changes_nothing` does.
    pub dominance: bool,
    /// Skip spells proved never worth casting. Separate from `dominance` so the
    /// two prunings can be measured, and disproved, one at a time: folding them
    /// into one flag would have let either one take credit for the other's gain.
    ///
    /// `dominance: false` overrides this: the exhaustive search is exhaustive.
    pub prune_spells: bool,
    /// Player-asserted limits standing in for positional prerequisites, such as
    /// how many Telefrags are realistically reachable in a turn.
    pub budgets: Vec<(String, u8)>,
    /// Les poussées de la rotation butent contre un obstacle : chaque sort qui
    /// repousse l'ennemi ajoute ses dommages de poussée, toute sa distance comptée
    /// bloquée. Une déclaration du joueur : le solveur ne sait pas où sont les
    /// murs.
    pub poussees_bloquees: bool,
    /// Combien d'ennemis le joueur suppose toucher, pour voir comment la
    /// rotation change quand ils sont plusieurs.
    ///
    /// Chaque ligne de dégâts frappe au plus `min(targets, sa zone)` fois : un
    /// sort mono-cible reste à une frappe quel que soit ce nombre, ce qui est
    /// tout l'intérêt du réglage. Sans ce plafond le classement des sorts ne
    /// bougerait pas d'un cran, la valeur de chacun étant simplement
    /// multipliée par le même facteur.
    ///
    /// Un au minimum ; le solveur traite zéro comme un.
    pub targets: u8,
    pub mode: Mode,
    /// Where the player fights, for the spells whose own range does not settle
    /// it. A spell capped at range 1 is always melee and a spell starting at
    /// range 2 is always ranged whatever this says; everything in between
    /// follows it. This is a real choice with real consequences on a build
    /// carrying `% Dommages mêlée` or `% Dommages distance`, so it is asked
    /// rather than assumed.
    pub reach: Reach,
}

/// The reach a spell is actually cast at, given its own range and the player's
/// positioning.
pub fn reach_for(range: Option<(u8, u8)>, preference: Reach) -> Reach {
    match range {
        Some((_, max)) if max <= 1 => Reach::Melee,
        Some((min, _)) if min >= 2 => Reach::Ranged,
        _ => preference,
    }
}

// ---------------------------------------------------------------------------
// Compiled form
// ---------------------------------------------------------------------------

/// What a state does to every damage line while it is up.
///
/// Distinct from a line's own bonus, which touches only the spell declaring it.
/// Horloge raises its own base damage; a Iop's Puissance raises everything, and
/// no per-line bonus can express that.
#[derive(Clone, Copy, Debug)]
enum Modifier {
    /// Le pourcentage, et s'il s'agit de % de dommages finaux du lanceur, qui
    /// s'additionnent, plutôt que de dommages subis.
    FinalMultiplier(u32, bool),
    /// Le second membre est l'element dont la caracteristique monte. Absent,
    /// les cinq montent : c'est la Puissance, qui n'a pas d'element. Present,
    /// c'est un vol, qui en a un.
    Characteristic(i32, Option<Element>),
    BaseDamage(i32),
    /// Dommages fixes, ajoutés après l'arrondi caractéristique.
    FlatDamage(i32),
    /// Points de taux de coup critique. Le seul modificateur qui ne touche pas
    /// un étage du calcul mais le TIRAGE lui-même.
    CritRate(i32),
    /// Dommages Critiques fixes, ajoutés au bonus du build.
    CritDamage(i32),
    /// Résistance Critique retirée à la CIBLE. Elle se soustrait du bonus
    /// critique de l'attaquant, donc en retirer en rend.
    CritResistance(i32),
    /// Dommages Poussée : ils ne touchent aucune ligne, seulement la formule
    /// de poussée, que le lancer recalcule quand l'un d'eux est actif.
    PushDamage(i32),
    /// Des % de dommages d'un domaine, un facteur à part : voir
    /// `DamageModifier::DomainPercent`. Ne vaut que pour un lancer de ce
    /// domaine.
    DomainPercent(Option<Delivery>, Option<Reach>, i32),
    /// Voir `DamageModifier::MinimumRolls`.
    JetsAuMinimum,
}

impl Modifier {
    /// Peut-il changer les dégâts d'une de ces lignes ?
    fn change(&self, lignes: &[Line]) -> bool {
        match self {
            Modifier::PushDamage(..) => false,
            // Le Neutre tire de la Force, comme la Terre.
            Modifier::Characteristic(_, Some(e)) => {
                lignes.iter().any(|l| l.element == *e || (l.element == Element::Neutral && *e == Element::Earth))
            }
            _ => true,
        }
    }
}

/// Voir [`dofus_ruleset::AtTurnStart`].
#[derive(Clone, Debug)]
struct Ouvreur {
    requires: Option<Exigence>,
    avant_ce_tour: bool,
    effets: Vec<Eff>,
}

#[derive(Clone, Debug)]
struct Resource {
    /// L'identifiant du fichier, pour pouvoir NOMMER l'état dans la sortie.
    label: String,
    max: u8,
    default: u8,
    /// Declared in the ruleset. Licenses Pareto pruning, and is checked
    /// against a prune-free search rather than trusted.
    monotone: Monotone,
    duration: Option<(u8, OnExpire)>,
    /// Chaque cumul tient sa propre durée ([`Refresh::PerStack`]) : son rang dans
    /// [`Frais`].
    cumuls: Option<usize>,
    modifiers: Vec<Modifier>,
    /// Voir `ResourceDef::paliers` : les bonus de la valeur `v` sont
    /// `paliers[v - 1]`, appliqués une fois.
    paliers: Vec<Vec<Modifier>>,
    /// Voir `ResourceDef::une_issue_sur`, zéro sans tirage. Le compteur vaut 1 tant que
    /// l'issue n'est pas connue, et `k + 2` là où [`issues_d_un_tirage`] suppose la k-ième.
    une_issue_sur: u8,
    /// Voir `ResourceDef::une_cible` : seule la première cible d'un coup de zone
    /// porte l'état.
    une_cible: bool,
    /// Un coup du lanceur le retire : ses bonus ne valent que pour le premier.
    use_au_coup: bool,
    /// Voir `ResourceDef::pa_par_valeur`.
    pa_par_valeur: Vec<i8>,
    /// Voir `ResourceDef::cyclique`.
    cyclique: bool,
    /// Voir `ResourceDef::poussees_par_tour` : les cases de chaque poussée,
    /// vide quand le joueur ne déclare pas ses poussées bloquées.
    poussees: Vec<i32>,
    gain_per_turn: u8,
    /// Le compteur ne monte que tant que cet autre etat est present. Sans lui,
    /// `gain_per_turn` monte des le premier tour et sans qu'on ait rien lance.
    gain_per_turn_while: Option<usize>,
    gain_at_turn_end: u8,
    /// Le compteur dont celui-ci prend la valeur en fin de tour. Voir
    /// [`dofus_ruleset::ResourceDef::copies_at_turn_end`].
    copie: Option<usize>,
    /// Ce compteur ne monte qu'une fois par tour, quel que soit le nombre de
    /// sorts qui le donnent.
    gain_once_per_turn: bool,
    /// Des PA donnes au debut de chaque tour ou l'etat est porte, par charge.
    grants_ap: u8,
    /// Le compteur ou passe cette valeur a la fin du tour. Voir
    /// [`dofus_ruleset::ResourceDef::shifts_into`].
    glisse_vers: Option<usize>,
    /// Les détentes qui font monter ce compteur, en masque : remis à zéro, il peut
    /// remonter dans le même tour.
    remontees: u32,
    /// L'etat que l'expiration de celui-ci pose pour le tour qui suit. Voir
    /// [`dofus_ruleset::DurationDef::then_gain`].
    puis: Option<usize>,
    /// Le compteur sans lequel cette expiration ne pose rien. Voir
    /// [`dofus_ruleset::DurationDef::then_gain_while`].
    puis_sous: Option<usize>,
    /// Ce compteur retombe au debut de chaque tour ou cet etat-la tient, apres
    /// les effets de debut de tour. Voir
    /// [`dofus_ruleset::ResourceDef::reset_at_turn_start_while`].
    remis_sous: Option<usize>,
    /// Ce compteur perd, au debut de chaque tour, autant de crans que cet
    /// etat-la en porte, apres les effets de debut de tour. Voir
    /// [`dofus_ruleset::ResourceDef::lose_at_turn_start_while`].
    perd_sous: Option<usize>,
    /// Le total dont se retire ce que ce compteur perd en fin de tour. Voir
    /// [`dofus_ruleset::ResourceDef::drains`].
    vide: Option<usize>,
    /// Les sorts compiles dont la relance retombe a zero quand cet etat
    /// s'acheve de lui-meme, en masque. Voir
    /// [`dofus_ruleset::DurationDef::then_reset_cooldowns`].
    relances_a_l_expiration: u32,
    /// Les compteurs parmi lesquels chaque point de celui-ci est une carte
    /// tirée au hasard. Voir [`dofus_ruleset::ResourceDef::random_among`].
    tirage_parmi: Vec<usize>,
    /// Ce qu'il change aux autres au début du tour, et sous quelle condition. Voir
    /// [`dofus_ruleset::ResourceDef::at_turn_start`].
    ouvreur: Option<Ouvreur>,
}

#[derive(Clone, Debug)]
struct Line {
    element: Element,
    normal: Option<(i32, i32)>,
    critical: Option<(i32, i32)>,
    /// Voir `LineDef::facteur` : multiplie avec les autres %.
    facteur: Option<u32>,
    /// Les PM restants et ceux du tour, quand la ligne les lit et qu'il en manque : voir
    /// `LineDef::scales_with_mp_left`.
    part: Option<(i32, i32)>,
    /// Voir `LineDef::dommages_fixes` : les Dommages d'un objet de classe,
    /// pour ce seul sort.
    dommages_fixes: i32,
    /// Voir `LineDef::puissance_propre` : la Maîtrise d'arme.
    puissance_propre: i32,
    /// Voir `LineDef::sans_critique`.
    sans_critique: bool,
    /// Voir `LineDef::invocation` : la part que l'invocateur transmet.
    invocation: Option<u32>,
    /// Voir `LineDef::taux_critique` : le taux propre de la ligne.
    crit: Option<CritRate>,
    per_resource: Vec<(usize, i32)>,
    /// `(compteur, garde, montant)` : ne compte que tant que la garde est
    /// presente. Vide partout sauf sur la Muselière de l'Ouginak, dont le
    /// bonus par ennemi au contact demande que la cible soit la Proie.
    per_resource_gated: Vec<(usize, usize, i32)>,
    /// Bonus par palier, quand chaque cran ne vaut pas le meme. Cumulatifs : a
    /// deux crans, la somme des deux premiers paliers. Au-dela de la liste, le
    /// dernier se repete.
    steps: Vec<(usize, Vec<i32>)>,
    while_resource: Vec<(usize, i32)>,
    /// Ajouté tant que ces compteurs sont tous là.
    while_all: Vec<(Vec<usize>, i32)>,
    /// La ligne frappe une fois par point de ces ressources, additionnees.
    /// Vide, elle frappe une fois tout court.
    repeats_per: Vec<usize>,
    /// Combien de fois cette ligne frappe sur le nombre de cibles du scénario,
    /// et à quel taux chacune. Calculé une fois à la compilation : le scénario
    /// ne change pas en cours de recherche.
    par_cible: Vec<u32>,
    /// Le nombre de cibles frappées est plafonné par la somme de ces compteurs.
    /// Vide, toutes les cibles de `par_cible` sont frappées.
    ///
    /// La Runification sur soi déclenche ses runes, pas ses ennemis : à deux
    /// runes vivantes et trois ennemis, elle frappe deux fois.
    plafond_cibles: Vec<usize>,
    /// La ligne ne frappe que si toutes ces conditions tiennent. Chacune somme un
    /// ou plusieurs compteurs. Sert aux paliers qui changent de largeur et ne
    /// peuvent donc pas s'écrire en bonus de base.
    active_at: Vec<(Vec<usize>, Comparaison, u8)>,
    /// La combinaison que doit tenir la Main, par son rang.
    combinaison: Option<(Arc<Poker>, usize)>,
    /// Des dégâts en pourcentage de vie, déjà chiffrés : la valeur BRUTE, que
    /// seules les résistances réduisent. Aucune fourchette ne s'applique alors.
    brut: Option<i32>,
    /// Voir `LineDef::tirage`.
    tirage: Option<Tirage>,
    /// Voir `LineDef::jette`.
    jette: Option<Jet>,
    /// Voir `LineDef::autour` : elle ne frappe que les autres ennemis.
    autour: bool,
    /// Voir `LineDef::rebound_within` : elle en frappe un que les autres lignes n'atteignent pas.
    rebond: bool,
    /// Voir `LineDef::epargne`.
    epargne: Option<usize>,
}

impl Line {
    /// Sa première cible est-elle celle que vise le sort ?
    fn vise_la_cible(&self) -> bool {
        !self.autour && !self.rebond
    }

    /// Frappe-t-elle le `rang`-ième des ennemis qu'elle atteint, vu l'état des compteurs ?
    fn frappe(&self, rang: usize, res: &[u8; MAX_RESOURCES]) -> bool {
        let places = || self.plafond_cibles.iter().map(|r| usize::from(res[*r])).sum::<usize>();
        ligne_active(self, res)
            && repetitions(self, res) > 0
            && (self.plafond_cibles.is_empty() || rang < places())
    }

    /// Les compteurs dont dépendent ses dégâts. Il n'en manque aucun : une table de
    /// dégâts ne varie qu'avec eux.
    fn lus(&self) -> Vec<usize> {
        let mut lus: Vec<usize> = self.per_resource.iter().chain(&self.while_resource).map(|(r, _)| *r).collect();
        lus.extend(self.steps.iter().map(|(r, _)| *r));
        lus.extend(self.per_resource_gated.iter().flat_map(|(r, garde, _)| [*r, *garde]));
        lus.extend(self.repeats_per.iter().chain(&self.plafond_cibles));
        lus.extend(self.while_all.iter().flat_map(|(rs, _)| rs));
        lus.extend(self.active_at.iter().flat_map(|(rs, ..)| rs));
        lus.extend(self.combinaison.iter().flat_map(|(poker, _)| poker.compteurs()));
        lus.extend(self.epargne);
        lus
    }
}

/// La part d'une ligne dans son tirage (`LineDef::tirage`).
#[derive(Clone, Copy, Debug)]
struct Tirage {
    /// L'indice du tirage parmi ceux de la liste.
    groupe: usize,
    /// L'issue de la ligne, propre au tirage : les lignes d'une même issue
    /// partent ensemble.
    issue: usize,
    /// La chance de l'issue, en fraction : la ligne compte pour cette part.
    part: (u32, u32),
}

/// Les tirages d'une liste de lignes, ligne par ligne. Une ligne sans
/// `issue` est une issue à elle seule ; une issue sans `chance` partage
/// également le tirage avec les autres.
fn tirages(defs: &[LineDef]) -> Vec<Option<Tirage>> {
    let mut noms: Vec<&str> = Vec::new();
    // L'issue d'une ligne : la sienne, ou une à elle seule, après les autres.
    let issue_de = |i: usize, d: &LineDef| d.issue.map_or(256 + i, usize::from);
    defs.iter()
        .enumerate()
        .map(|(i, d)| {
            let nom = d.tirage.as_deref()?;
            let groupe = noms.iter().position(|n| *n == nom).unwrap_or_else(|| {
                noms.push(nom);
                noms.len() - 1
            });
            let mut issues: Vec<usize> = defs
                .iter()
                .enumerate()
                .filter(|(_, e)| e.tirage.as_deref() == Some(nom))
                .map(|(j, e)| issue_de(j, e))
                .collect();
            issues.sort_unstable();
            issues.dedup();
            let part = match d.chance {
                Some(c) => (u32::from(c), 100),
                None => (1, issues.len() as u32),
            };
            Some(Tirage { groupe, issue: issue_de(i, d), part })
        })
        .collect()
}

/// La vie du lanceur, pour les dégâts en pourcentage de vie : ses points de
/// vie, et les deux réglages que la classe déclare, en pour cent. Constante
/// toute la rotation : le % de vie restante déclaré est une intention de jeu,
/// soins et régénération compris, et le sacrifice du Châtiment ne le fait pas
/// baisser.
#[derive(Clone, Copy, Debug)]
struct Vie {
    max: i32,
    /// Sans la Vitalité.
    base: i32,
    restante: u8,
    erosion: u8,
}

impl Vie {
    /// Chaque réglage à sa valeur saisie, à défaut à celle que la classe déclare, à
    /// défaut à celle du jeu : pleine vie, 10 % d'érosion.
    fn du_combat(ruleset: &Ruleset, build: &Build, scenario: &Scenario) -> Vie {
        let reglage = |nom: &str, faute: u8| -> u8 {
            scenario
                .etats_declares
                .iter()
                .find(|(n, _)| n == nom)
                .map(|(_, v)| *v)
                .or_else(|| ruleset.resource(nom).map(|r| r.default))
                .unwrap_or(faute)
        };
        Vie {
            max: build.profile.life,
            base: dofus_damage::vie_de_base(build.profile.level),
            restante: reglage("vie_restante", 100).min(100),
            erosion: reglage("erosion", 10).min(100),
        }
    }

    /// La valeur brute d'une ligne, arrondie à l'inférieur.
    fn degats(&self, p: &dofus_ruleset::PercentOfLife) -> i32 {
        let max = i64::from(self.max.max(0));
        let r = i64::from(self.restante.min(100));
        // La vie visée, en « points de vie × pour cent ».
        let part = match p.of {
            dofus_ruleset::LifeShare::Remaining => max * r,
            dofus_ruleset::LifeShare::Larger => max * r.max(100 - r),
            // L'érosion porte sur la vie perdue, toute perte venant de dommages
            // reçus : à 60 % de vie et 20 % d'érosion, 8 % de la vie max.
            dofus_ruleset::LifeShare::Eroded => {
                max * i64::from(self.erosion.min(100)) * (100 - r) / 100
            }
            dofus_ruleset::LifeShare::Base => i64::from(self.base.max(0)) * 100,
        };
        i32::try_from(part * i64::from(p.percent) / 10_000).unwrap_or(i32::MAX)
    }
}

/// Ce que fait une ligne sur le porteur d'un état ([`dofus_ruleset::WhenHit`]).
#[derive(Clone, Debug)]
struct Reponse {
    ligne: usize,
    etat: usize,
    /// Seulement de près.
    de_pres: bool,
    /// Voir [`dofus_ruleset::WhenHit::after_cast`].
    apres_le_lancer: bool,
    effets: Vec<Eff>,
    /// Le sort qui pose l'état : les PA que rend une réponse sont les siens.
    poseur: usize,
}

impl Reponse {
    /// Fait-elle autre chose que retirer son propre état ?
    fn donne(&self) -> bool {
        self.effets.iter().any(|e| !matches!(e, Eff::Reset { resource, .. } if *resource == self.etat))
    }
}

#[derive(Clone, Debug)]
enum Eff {
    Damage,
    Gain {
        resource: usize,
        amount: u8,
        ap_bonus: Option<(u8, bool)>,
        budget: Option<usize>,
        at_cap: AtCap,
        requires: Option<Exigence>,
        /// Le compteur monte JUSQU'À `amount`, qui vaut alors le nombre
        /// d'ennemis que la zone du sort atteint.
        jusqu_a: bool,
        /// Seulement sur un coup critique : voir `Effect::Gain::on_critical`.
        si_critique: bool,
        /// Seulement quand une poussée du lancer bute.
        si_bute: bool,
        /// Voir `Effect::Gain::sur`.
        sur: Option<Sur>,
        /// Seulement quand le gain d'avant a eu lieu.
        a_la_suite: bool,
    },
    Consume {
        resource: usize,
        amount: u8,
        requires: Option<Exigence>,
        sur: Option<Sur>,
    },
    /// Retire `amount` en puisant dans ces compteurs, dans l'ordre. Quand
    /// `zone` est vrai, `amount` vaut le nombre d'ennemis que la zone du sort
    /// atteint, posé par `compile_spell`.
    ConsumeAcross {
        resources: Vec<usize>,
        amount: u8,
        zone: bool,
    },
    StealAp {
        amount: u8,
        requires: Option<Exigence>,
    },
    CarryAp {
        amount: u8,
        cap: u8,
        requires: Option<Exigence>,
    },
    Reset {
        resource: usize,
        requires: Option<Exigence>,
    },
    Toggle {
        resource: usize,
    },
    Schedule {
        index: usize,
        /// Checked when the spell is cast. Unmet, nothing is armed.
        requires: Option<Exigence>,
    },
    /// Le tour du lanceur s'arrete : plus aucun PA.
    FinDuTour,
    /// Joue toute la Main, pleine s'il le faut.
    JoueLaMain {
        pleine: bool,
    },
    /// Pioche une carte de cette couleur, puis les joue toutes s'il y en avait une.
    JoueUneCouleur {
        couleur: u16,
        pioche: u16,
    },
    Defausse,
    ReprendLaTable {
        au_tour_suivant: bool,
    },
    /// Change la relance de ces sorts. Leurs rangs dans `Node::relances` se résolvent une
    /// fois tout le deck compilé : un sort peut en nommer un qui le suit.
    Relances {
        sorts: Vec<(String, Attente)>,
        rangs: Vec<(usize, Attente)>,
        requires: Option<Exigence>,
    },
}

/// Ce que devient l'attente d'un sort en relance.
#[derive(Clone, Copy, Debug)]
enum Attente {
    Fixee(u8),
    Avancee(u8),
}

/// Damage that lands later, on a countdown other events can shorten, as
/// compiled from the ruleset: the final-damage multipliers are not resolved
/// until the build is in hand.
#[derive(Clone, Debug)]
struct ScheduleSpec {
    label: String,
    /// Le sort qui arme la charge, à qui ses dégâts sont attribués.
    source: String,
    delay: u8,
    acceleration: Vec<(usize, u8, bool)>,
    lines: Vec<Line>,
    crit_rate: CritRate,
    /// La ressource qui apparaît à l'échéance, s'il y en a une. Une charge de
    /// la Fuite du Temps ne frappe pas : elle pose un Téléfrag au tour suivant.
    grants: Option<(usize, u8)>,
    requires_at_turn_end: Option<Exigence>,
}

#[derive(Clone, Debug)]
struct Schedule {
    label: String,
    source: String,
    delay: u8,
    /// Ses lignes compilées et leur taux de critique, pour les fourchettes que
    /// KrozZone affiche. Vides pour une charge qui ne pose qu'un compteur.
    lines: Vec<Line>,
    crit_rate: CritRate,
    /// (resource consumed, turns removed, resolve on reaching zero).
    acceleration: Vec<(usize, u8, bool)>,
    damage_odd: Damage,
    damage_even: Damage,
    grants: Option<(usize, u8)>,
    /// Condition relue une fois le tour joue, pour les charges qui s'arment a
    /// ce moment-la. `None` pour celles qui s'arment au lancer.
    requires_at_turn_end: Option<Exigence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TriggerKind {
    TurnStart,
    Consumed(usize),
    /// Un sort portant cette étiquette vient de se résoudre.
    Tagged(u16),
    /// Un sort du lanceur vient d'infliger des dommages de poussée au porteur.
    Poussee,
    /// Un piège du lanceur vient de blesser le porteur, ce que seul un combat voit.
    Piege,
}

/// Damage a state deals on its own, with no spell being cast.
#[derive(Clone, Debug)]
struct StateTrigger {
    label: String,
    /// Le sort qui applique l'état. Ses dégâts lui reviennent, pas au lancer
    /// qui a déclenché la détente : l'Aiguille pose l'état, la Réfraction ne
    /// fait que le consommer.
    source: String,
    state: usize,
    /// La place de cette détente parmi les `while_present` de l'état.
    effect: usize,
    /// Ses lignes compilées et leur taux de critique, pour les fourchettes
    /// que KrozZone affiche : `damage_odd` n'en garde que l'espérance.
    lines: Vec<Line>,
    /// Les mêmes chez chacun de ses porteurs, quand plusieurs ennemis le portent.
    porteurs: Vec<Vec<Line>>,
    /// Posé sur l'ennemi, il garde les bonus de son lancer : ces compteurs du lanceur en
    /// donnent.
    bonus: Option<Vec<usize>>,
    /// La place de ce qu'il en garde, parmi [`Gardes`].
    garde: Option<usize>,
    crit_rate: CritRate,
    kind: TriggerKind,
    /// Charges de l'état dépensées à chaque déclenchement. Zéro pour une
    /// détente qui ne s'use pas, comme le poison de début de tour.
    spends: u8,
    /// Crans que l'état prend à chaque déclenchement, sa durée renouvelée.
    gains: u8,
    once_per_turn: bool,
    /// La condition sans laquelle la détente ne part pas. Voir
    /// `StateEffect::requires`.
    requires: Option<Exigence>,
    /// Cette condition ne tiendra jamais de la rotation.
    eteint: bool,
    /// Le compteur dont depend le montant, quand les lignes portent des
    /// paliers. `None` pour une detente qui frappe toujours pour la meme
    /// chose, ce qui est le cas de tous les poisons du parc sauf les Toxines
    /// du Sram, dont le poison monte de six crans.
    palier: Option<usize>,
    /// Un montant par valeur du compteur, indexe par elle. Longueur 1 quand il
    /// n'y a pas de palier, et le montant est alors une constante comme avant.
    ///
    /// Une table plutot qu'un calcul : `turn_start` tourne une fois par etat
    /// atteignable et n'a pas le droit d'allouer, alors que le domaine du
    /// compteur tient en quelques valeurs.
    damage_odd: Vec<Damage>,
    damage_even: Vec<Damage>,
}

impl StateTrigger {
    /// Elle frappe quelqu'un : un éclat qui ne prend que les autres ne fait rien à un ennemi
    /// seul.
    fn frappe(&self) -> bool {
        !self.eteint && self.lines.iter().any(|l| !l.par_cible.is_empty())
    }

    /// Le montant que cette detente vaut dans CET etat.
    fn damage(&self, res: &[u8], odd: bool) -> Damage {
        let table = if odd {
            &self.damage_odd
        } else {
            &self.damage_even
        };
        let k = self.palier.map_or(0, |r| usize::from(res[r]));
        // Le compteur ne depasse jamais son `max`, dont la table a la taille.
        // Le `min` est une ceinture, pas une conversion.
        table[k.min(table.len() - 1)]
    }
}

#[derive(Debug)]
struct Spell {
    id: String,
    name: String,
    /// Les étiquettes de ce sort, en masque : `removes_ap`, `removes_mp`,
    /// `removes_range`. Un masque plutôt que des chaînes, la comparaison
    /// tombant dans la boucle de recherche.
    tags: u16,
    tags_require: Option<Exigence>,
    ap_base: u8,
    /// L'arme du build : les % de dommages d'armes au lieu de ceux des sorts.
    arme: bool,
    /// Ce sort peut-il critiquer du tout. Un taux nul ne le dit pas : un sort
    /// à 0 % qui PEUT critiquer gagne les points qu'une ressource lui donne,
    /// un sort déclaré `can_crit: false` n'en gagne jamais.
    can_crit: bool,
    cost_reduction: Option<(usize, u8, u8)>,
    /// `(compteur, PA par point, plafond du surcoût)`. Le symétrique de
    /// `cost_reduction`, pour un sort qui coûte plus cher une fois lancé.
    cost_increase: Option<(usize, u8, u8)>,
    /// Effective single-target cap: the lower of the per-turn and per-target
    /// limits, which are different numbers and only coincide while there is one
    /// target. Gelure is 4 per turn but 2 per target.
    cast_cap: u8,
    /// Les sorts compilés qui sont des MODES du même sort du jeu, celui-ci
    /// compris, en masque d'indices. Un seul bit pour un sort sans mode.
    ///
    /// Ils se partagent les lancers du tour et la relance : trois
    /// Accumulations dans le tour, qu'elles visent un ennemi ou le lanceur.
    groupe: u32,
    /// Les lancers par tour du sort du jeu, que ses modes se partagent.
    /// `cast_cap` reste le plafond de CE mode, par cible comprise.
    quota: u8,
    /// Lancers supplémentaires gagnés dans le tour, selon une ressource :
    /// `(indice, par point, plafond)`. Le Régulateur du Xélor en gagne un
    /// quand la cible porte un Téléfrag.
    extra_casts: Option<(usize, u8, u8)>,
    /// Son lancer ne compte pas dans ceux du tour.
    rend_son_lancer: bool,
    /// Voir [`dofus_ruleset::ModeDef::apart`].
    ferme_le_tour: bool,
    cooldown: u8,
    /// Son rang dans `Node::relances`, si un lancer du deck change sa relance.
    suivi: Option<usize>,
    /// Tours à attendre au début du combat avant le premier lancer
    /// (`initialCooldown`), autre chose que `cooldown`, l'intervalle entre deux
    /// lancers. Dix-neuf sorts du parc en portent un, tous à 1, dont le Pacte
    /// Bestial de l'Osamodas.
    initial_cooldown: u8,
    /// The schedule this spell starts, if any. A second cast is blocked while
    /// one is already pending.
    schedule: Option<usize>,
    crit_rate: CritRate,
    /// Casting range, straight from the ruleset. Decides melee vs ranged.
    range: Option<(u8, u8)>,
    /// Proved never worth casting on this build, so the search skips it.
    /// See [`Engine::prune_dominated`] for what "proved" means here.
    dominated_by: Option<String>,
    /// Reads no resource, writes no resource, sets off no state, is always castable and
    /// deals damage that depends on no resource: the only spells a static damage
    /// comparison can rank, so the only ones the reduction may drop. They also commute,
    /// but walking a single ordering of them was measured to buy nothing more.
    inert: bool,
    /// Ne frappe pas, ne laisse rien et ne déclenche rien : la recherche s'en passe.
    vain: bool,
    requires: Option<Exigence>,
    /// La condition de lancement de la donnée : Porteur pour le Pandawa, un
    /// masque pour le Zobal, la Lance en main pour le Forgelance.
    critere: Option<CritereCompile>,
    /// Chaque poussée du sort : sa condition sur l'état du lanceur, ses dommages
    /// aux Dommages Poussée du build, ses cases et si l'ennemi est percuté, pour
    /// les recalculer quand un buff en ajoute. Vide si le joueur ne déclare pas
    /// que ses poussées butent, ou si aucune ne bute sur la carte.
    poussees: Vec<Poussee>,
    /// Interdit tant que cette ressource est la, l'inverse de `requires`. Les
    /// huit glyphes elementaires du Feca s'excluent ainsi les uns les autres
    /// dans le tour.
    blocked_by: Option<usize>,
    /// Interdit tant que cette ressource est à son plafond.
    bloque_au_plafond: Option<usize>,
    /// `(a, b)` : n'est permis que tant que `a` dépasse `b`.
    exige_surplus: Option<(usize, usize)>,
    /// Voir `SpellDef::places`.
    places: i32,
    effects: Vec<Eff>,
    lines: Vec<Line>,
    /// Ce que répondent à ses lignes les états de la cible, dans l'ordre des lignes.
    reponses: Vec<Reponse>,
    /// Les PA que rend, une fois par tour, l'état qu'il pose quand un coup le frappe.
    rendus_au_coup: i16,
    /// Les PA qu'il rend une fois par tour le sont, en combat, pour chaque cible.
    rendu_par_cible: bool,
    /// Resources whose value changes this spell's damage. Almost always empty:
    /// only a spell like Glas, whose base scales with a stack count, has any.
    damage_deps: Vec<usize>,
    /// Les mêmes en masque, zéro pour un sort qui ne frappe pas.
    lit: Masque,
    /// Damage for every combination of `damage_deps` and each turn parity. The
    /// pipeline runs once per entry read instead of once per node visited, which
    /// is several million times per solve.
    table: Table,
    /// The final multiplier of an even turn, then of an odd one, cast context
    /// included.
    mult: [FinalMultiplier; 2],
    lancer: CastContext,
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// What survives from one turn to the next.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct State {
    res: [u8; MAX_RESOURCES],
    timer: [u8; MAX_RESOURCES],
    cooldown: [u8; MAX_SPELLS],
    carry: u8,
    /// Zero means nothing pending. Otherwise the countdown, offset by one, so
    /// that a value of 1 means "resolves at the start of this turn".
    pending: [u8; MAX_SCHEDULES],
    /// Les etats a tick de debut de tour dont la duree s'acheve : encore la
    /// pour le tick, retires juste apres. Voir `advance`.
    expiring: Masque,
    jouees: Jouees,
}

impl Default for State {
    fn default() -> Self {
        State {
            res: [0; MAX_RESOURCES],
            timer: [0; MAX_RESOURCES],
            cooldown: [0; MAX_SPELLS],
            carry: 0,
            pending: [0; MAX_SCHEDULES],
            expiring: 0,
            jouees: Jouees::default(),
        }
    }
}

/// Ce que chaque compteur à durée par cumul a pris ce tour-ci, un quartet chacun.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
struct Frais(u32);

impl Frais {
    fn de(self, rang: usize) -> u8 {
        (self.0 >> (4 * rang)) as u8 & 15
    }

    fn poser(&mut self, rang: usize, cumuls: u8) {
        self.0 = self.0 & !(15 << (4 * rang)) | u32::from(cumuls) << (4 * rang);
    }
}

/// Les tours que les sorts dont un lancer change la relance attendent encore, celui-ci
/// compris, un quartet chacun.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
struct Relances(u64);
const _: () = assert!(dofus_ruleset::RELANCE_MAX < 16);

impl Relances {
    fn de(self, rang: usize) -> u8 {
        (self.0 >> (4 * rang)) as u8 & 15
    }

    fn poser(&mut self, rang: usize, tours: u8) {
        self.0 = self.0 & !(15 << (4 * rang)) | u64::from(tours) << (4 * rang);
    }
}

/// Les cumuls d'un compteur par tours qui leur restent, celui qui s'ouvre compris ; en
/// tête, ceux qui n'attendent que leur dernier tic.
type Ages = [u8; AGES];
const AGES: usize = dofus_ruleset::TOURS_PAR_CUMUL as usize + 1;

/// Lus dans le total d'un compteur et dans son minuteur.
fn ages(max: u8, total: u8, minuteur: u8) -> Ages {
    let mut ages = Ages::default();
    let mut reste = minuteur;
    for cumuls in &mut ages[1..] {
        *cumuls = reste % (max + 1);
        reste /= max + 1;
    }
    ages[0] = total - ages.iter().sum::<u8>();
    ages
}

/// L'inverse de [`ages`] : un chiffre par tour restant, en base `max + 1`.
fn minuteur(max: u8, ages: &Ages) -> u8 {
    ages[1..].iter().rev().fold(0, |n, cumuls| n * (max + 1) + cumuls)
}

/// Au tour suivant : les cumuls posés ce tour pour toute leur durée, et les plus récents
/// des autres jusqu'au total, avec un tour de moins.
fn vieillir(turns: u8, avant: Ages, total: u8, poses: u8) -> Ages {
    let mut ages = Ages::default();
    ages[usize::from(turns)] = poses;
    let mut place = total - poses;
    for k in (1..AGES).rev() {
        let gardes = avant[k].min(place);
        ages[k - 1] += gardes;
        place -= gardes;
    }
    ages
}

/// La place dans [`Frais`] de chaque compteur dont les cumuls ont leur propre durée.
fn rangs_des_cumuls(ruleset: &Ruleset) -> impl Iterator<Item = Option<usize>> + '_ {
    let mut rangs = 0..;
    let par_cumul = |r: &dofus_ruleset::ResourceDef| r.duration.as_ref().is_some_and(|d| d.refresh == Refresh::PerStack);
    ruleset.resources.iter().map(move |r| if par_cumul(r) { rangs.next() } else { None })
}

/// A node partway through a turn.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Node {
    ap: i16,
    res: [u8; MAX_RESOURCES],
    frais: Frais,
    used: [u8; MAX_SPELLS],
    ap_bonus_claimed: u32,
    budget_used: [u8; MAX_BUDGETS],
    carry: u8,
    applied: Masque,
    fired: u32,
    pending: [u8; MAX_SCHEDULES],
    /// Charges dont le sort a ete lance ce tour-ci et dont la condition se lira
    /// une fois le tour joue. Le Gousset du Xelor en est : il consomme le
    /// Telefrag qu'il exige, donc seul l'etat final dit si sa glyphe se pose.
    arming: u32,
    /// State triggers that have already fired this turn, for the ones capped at
    /// once a turn. Turn-local, so it never reaches the outcome.
    state_proc: u32,
    /// Compteurs deja montes ce tour-ci, pour ceux plafonnes a un gain par
    /// tour. Un bit par ressource, et non par sort : le Choeur Strident de
    /// l'Eniripsa monte sur QUATRE sorts differents qui se partagent la meme
    /// permission. Turn-local comme `state_proc`.
    gain_proc: Masque,
    relances: Relances,
    main: DuTour,
}

impl std::hash::Hash for Node {
    /// Le nœud entier d'un seul trait : la recherche d'un tour ne fait presque que ça.
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, etat: &mut H) {
        let [r0, r1, r2, r3, r4] = mots(&self.res);
        let [u0, u1, u2, u3] = mots(&self.used);
        let paire = |bas: u32, haut: u32| u64::from(bas) | u64::from(haut) << 32;
        const { assert!(MAX_STATE_TRIGGERS + MAX_SCHEDULES <= 32) };
        etat.write_u64(brasser([
            [r0, r1],
            [r2, r3],
            [r4, self.applied],
            [u0, u1],
            [u2, u3],
            [
                paire(u32::from(self.ap as u16) | u32::from(self.carry) << 16, u32::from_le_bytes(self.budget_used)),
                paire(u32::from_le_bytes(self.pending), self.ap_bonus_claimed),
            ],
            [self.gain_proc, self.relances.0],
            [
                paire(self.fired, self.arming << MAX_STATE_TRIGGERS | self.state_proc),
                paire(self.frais.0, self.main.empreinte()),
            ],
        ]));
    }
}

fn mots<const OCTETS: usize, const MOTS: usize>(octets: &[u8; OCTETS]) -> [u64; MOTS] {
    const { assert!(OCTETS == 8 * MOTS) };
    std::array::from_fn(|i| u64::from_le_bytes(octets[8 * i..8 * i + 8].try_into().expect("huit octets")))
}

/// Une somme de produits, dont les deux moitiés se replient : chaque bit lu pèse sur tout
/// le résultat.
fn brasser<const N: usize>(paires: [[u64; 2]; N]) -> u64 {
    let mut cle = 0x9E37_79B9_7F4A_7C15u64;
    let mut suivante = || {
        cle = cle.wrapping_mul(0xD134_2543_DE82_EF95).wrapping_add(0x9E37_79B9_7F4A_7C15);
        cle
    };
    let somme = paires.iter().fold(0u128, |somme, [a, b]| {
        let (a, b) = (a.wrapping_add(suivante()), b.wrapping_add(suivante()));
        somme.wrapping_add(u128::from(a) * u128::from(b))
    });
    somme as u64 ^ (somme >> 64) as u64
}

/// The part of a turn's outcome that the next turn can tell apart. Everything
/// else is collapsed, which is what stops cast orderings multiplying.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Outcome {
    res: [u8; MAX_RESOURCES],
    frais: Frais,
    carry: u8,
    applied: Masque,
    fired: u32,
    pending: [u8; MAX_SCHEDULES],
    arming: u32,
    relances: Relances,
    main: DuTour,
}

impl Default for Outcome {
    fn default() -> Self {
        Outcome {
            res: [0; MAX_RESOURCES],
            frais: Frais::default(),
            carry: 0,
            applied: 0,
            fired: 0,
            pending: [0; MAX_SCHEDULES],
            arming: 0,
            relances: Relances::default(),
            main: DuTour::default(),
        }
    }
}

/// Ce qu'un lancer laisse : le nœud d'après, ses dégâts, et pour la rotation
/// affichée ce qu'il faut en dire.
struct Lancer {
    next: Node,
    degats: Damage,
    notes: Vec<String>,
    /// Ce que le lancer déclenche chez d'autres sorts, compris dans `degats`.
    procs: Vec<(String, Damage)>,
}

/// Une poussée qui bute : sa condition, les cases que l'obstacle retire, et la place de
/// l'ennemi dans la file percutée.
type Poussee = (Option<CritereCompile>, i32, u8);

/// Ce qu'inflige une poussée arrêtée : son espérance, et de combien à combien quand un
/// tirage en décide.
type Bute = (Damage, (i64, i64));

/// D'où un lancer tire ses montants : des tables de la recherche, qui comptent
/// toutes les cibles, ou de ce qu'un seul ennemi en prend.
trait Montants {
    fn lignes(&self, moteur: &Engine, sort: &Spell, res: &[u8; MAX_RESOURCES], impair: bool) -> Damage;
    fn detente(&self, moteur: &Engine, detente: &StateTrigger, res: &[u8; MAX_RESOURCES], impair: bool) -> Damage;
    /// Ce qu'y ajoutent les bonus qu'un poison garde des tours d'avant.
    fn d_avant(
        &self,
        moteur: &Engine,
        detente: &StateTrigger,
        res: &[u8; MAX_RESOURCES],
        timer: &[u8; MAX_RESOURCES],
    ) -> Damage;
    /// `combien` de cet état viennent d'être posés : il garde les bonus du moment.
    fn garder(&self, moteur: &Engine, etat: usize, combien: u8, node: &mut Node, impair: bool);
    fn charge(&self, moteur: &Engine, charge: usize, impair: bool) -> Damage;
    fn poussees<'a>(&'a self, sort: &'a Spell) -> &'a [Poussee];
    /// Une poussée de ce lancer vient de buter.
    fn poussee(&self, _sort: &Spell, _pris: Bute) {}
    /// Une poussée de ce lancer bute-t-elle ? `ici` : sur ce nœud.
    fn bute(&self, ici: bool) -> bool {
        ici
    }
    /// Un compteur que ce lancer ne fait pas monter.
    fn ferme(&self, _moteur: &Engine, _compteur: usize) -> bool {
        false
    }
    /// Un gain ou une dépense de ce lancer, le `_effet`-ième de ses effets, qui n'a pas
    /// lieu ici. `sur` : à qui il va.
    fn sans_effet(&self, _effet: usize, sur: Option<Sur>) -> bool {
        sur == Some(Sur::Autres)
    }
    /// Le rang de ce porteur parmi ceux que cette ligne atteint, `de_pres` s'il le faut.
    fn rang(&self, sort: &Spell, ligne: usize, de_pres: bool) -> Option<usize> {
        let ligne = &sort.lines[ligne];
        let a_portee = !de_pres || sort.lancer.reach == Reach::Melee;
        (ligne.vise_la_cible() && !ligne.par_cible.is_empty() && a_portee).then_some(0)
    }
    /// Une charge que ce lancer arme sur ce nœud.
    fn arme(&self, _moteur: &Engine, _charge: usize) -> bool {
        true
    }
    /// Cet état répond-il à l'étiquette du sort lancé ?
    fn repond(&self, sort: &Spell, detente: &StateTrigger, res: &[u8; MAX_RESOURCES]) -> bool {
        condition_met(&sort.tags_require, res) && condition_met(&detente.requires, res)
    }
    /// Ce que vaut ici une poussée qu'un compteur inflige au début du tour.
    fn poussee_de_tour(&self, _moteur: &Engine, _compteur: usize, degats: Damage) -> Damage {
        degats
    }
}

/// Les montants de la recherche.
struct Tables;

impl Montants for Tables {
    #[inline(always)]
    fn lignes(&self, moteur: &Engine, sort: &Spell, res: &[u8; MAX_RESOURCES], impair: bool) -> Damage {
        moteur.line_damage(sort, res, impair)
    }
    #[inline(always)]
    fn detente(&self, moteur: &Engine, detente: &StateTrigger, res: &[u8; MAX_RESOURCES], impair: bool) -> Damage {
        detente.damage(res, impair) + moteur.bonus_du_tour(detente, res)
    }
    #[inline(always)]
    fn d_avant(
        &self,
        moteur: &Engine,
        detente: &StateTrigger,
        res: &[u8; MAX_RESOURCES],
        timer: &[u8; MAX_RESOURCES],
    ) -> Damage {
        moteur.bonus_d_avant(detente, res, timer)
    }
    #[inline(always)]
    fn garder(&self, moteur: &Engine, etat: usize, combien: u8, node: &mut Node, impair: bool) {
        if moteur.gardes.etats & (1 << etat) != 0 {
            moteur.garder_les_bonus(etat, combien, node, impair);
        }
    }
    #[inline(always)]
    fn charge(&self, moteur: &Engine, charge: usize, impair: bool) -> Damage {
        let charge = &moteur.schedules[charge];
        if impair {
            charge.damage_odd
        } else {
            charge.damage_even
        }
    }
    #[inline(always)]
    fn poussees<'a>(&'a self, sort: &'a Spell) -> &'a [Poussee] {
        &sort.poussees
    }
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Cast {
    pub id: String,
    pub spell: String,
    pub ap_cost: u8,
    /// AP left once this cast is resolved, gains and steals included. What a
    /// player actually watches while playing a turn.
    pub ap_left: i16,
    /// Tout ce que ce lancer a fait tomber, procs d'états compris.
    pub damage: Damage,
    /// La part de `damage` qui revient à un autre sort : l'état qu'un tiers a
    /// posé et que ce lancer déclenche, `(id du sort source, dégâts)`. La
    /// répartition par sort la rend à qui de droit, plutôt qu'au sort qui
    /// consomme l'état.
    pub procs: Vec<(String, Damage)>,
    pub notes: Vec<String>,
    /// Voir [`dofus_ruleset::ModeDef::apart`] : rien que le joueur ait à lancer.
    pub apart: bool,
}

#[derive(Clone, Debug)]
pub struct TurnPlan {
    pub turn: u8,
    pub odd: bool,
    /// Damage that lands before anything is cast: a scheduled payload coming
    /// due, a state ticking.
    pub opening_damage: Damage,
    /// D'où viennent ces dégâts d'ouverture : `(id du sort source, dégâts)`.
    pub opening_sources: Vec<(String, Damage)>,
    pub opening: Vec<String>,
    pub damage: Damage,
    pub casts: Vec<Cast>,
    /// AP left unspent at the end of the turn. A rotation that ends a turn with
    /// spare AP is one a player will not follow: every build runs 12 AP
    /// precisely so that nothing is left over.
    pub ap_left: i16,
}

#[derive(Clone, Debug)]
pub struct Solution {
    pub total: Damage,
    pub turns: Vec<TurnPlan>,
    pub inter_turn_states: usize,
}

/// Un état a-t-il une place pour chaque compteur de ces règles ?
fn tient_ses_compteurs(ruleset: &Ruleset) -> Result<(), EngineError> {
    if ruleset.resources.len() > MAX_RESOURCES {
        return Err(EngineError::TooMany(format!("ruleset has more than {MAX_RESOURCES} resources")));
    }
    Ok(())
}

#[derive(Debug)]
pub enum EngineError {
    UnknownSpell(String),
    TooMany(String),
    MissingData(Vec<String>),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::UnknownSpell(s) => {
                write!(f, "the deck names `{s}`, which the ruleset does not define")
            }
            EngineError::TooMany(s) => write!(f, "{s}"),
            EngineError::MissingData(gaps) => {
                writeln!(
                    f,
                    "cannot compute expected damage, {} value(s) are not recorded:",
                    gaps.len()
                )?;
                for g in gaps {
                    writeln!(f, "  - {g}")?;
                }
                write!(
                    f,
                    "read them off the in-game tooltips, or solve in prototype-compat mode"
                )
            }
        }
    }
}

impl std::error::Error for EngineError {}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// Counters, so that optimisation work is aimed rather than guessed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Casts tried inside turn searches.
    pub nodes: u64,
    /// Turn searches run: one per distinct start of turn.
    pub turn_searches: u64,
    /// Distinct end-of-turn outcomes kept across all turn searches.
    pub outcomes: u64,
    /// States the turns led to, counted once per state and end of turn they came from.
    pub reached: u64,
    /// Casts that led to a node already reached with at least as much damage.
    pub revisits: u64,
    /// End-of-turn outcomes dropped because another was at least as good on
    /// every dimension that survives the turn.
    pub dominated: u64,
}

/// Les mêmes compteurs que [`Stats`], mais partageables entre fils, pour
/// confier deux recherches à deux cœurs.
#[derive(Default)]
struct Counters {
    nodes: std::sync::atomic::AtomicU64,
    turn_searches: std::sync::atomic::AtomicU64,
    outcomes: std::sync::atomic::AtomicU64,
    reached: std::sync::atomic::AtomicU64,
    revisits: std::sync::atomic::AtomicU64,
    dominated: std::sync::atomic::AtomicU64,
}

impl Counters {
    fn ajouter(&self, s: &Stats) {
        use std::sync::atomic::Ordering::Relaxed;
        self.nodes.fetch_add(s.nodes, Relaxed);
        self.turn_searches.fetch_add(s.turn_searches, Relaxed);
        self.outcomes.fetch_add(s.outcomes, Relaxed);
        self.reached.fetch_add(s.reached, Relaxed);
        self.revisits.fetch_add(s.revisits, Relaxed);
        self.dominated.fetch_add(s.dominated, Relaxed);
    }
    fn snapshot(&self) -> Stats {
        use std::sync::atomic::Ordering::Relaxed;
        Stats {
            nodes: self.nodes.load(Relaxed),
            turn_searches: self.turn_searches.load(Relaxed),
            outcomes: self.outcomes.load(Relaxed),
            reached: self.reached.load(Relaxed),
            revisits: self.revisits.load(Relaxed),
            dominated: self.dominated.load(Relaxed),
        }
    }
}

pub struct Engine {
    /// Recherches intra-tour déjà faites, indexées par l'état de départ et la
    /// parité du tour. Voir [`Engine::turn_outcomes`].
    outcomes_cache: std::sync::Mutex<OutcomeCache>,
    /// Spells the search skips, each with the spell that made it pointless.
    /// Surfaced rather than silently dropped: a tool that quietly ignores half
    /// a deck is indistinguishable from one that is broken.
    pruned: Vec<(String, String)>,
    resources: Vec<Resource>,
    spells: Vec<Spell>,
    schedules: Vec<Schedule>,
    state_triggers: Vec<StateTrigger>,
    budget_limits: Vec<u8>,
    /// `(compteur, valeur)` des réglages que le joueur renseigne, gardés pour les
    /// reposer au début de chaque tour : un compteur déclaré dit ce que le joueur
    /// fait dans un tour. La Chausse-trappe du Sram monte de huit dégâts de base par
    /// piège déclenché, et « les effets sont retirés après utilisation du sort » :
    /// sans remise à zéro, ses trois lancers du tour toucheraient le bonus ; sans
    /// ce repos, les tours suivants n'en toucheraient plus.
    declares: Vec<(usize, u8)>,
    build: Build,
    scenario: Scenario,
    duration_mask: Masque,
    /// Les ressources qui portent un tick de debut de tour.
    ticking: Masque,
    /// Ce qui agit de soi-même au début du tour, compteur par compteur : le rang de chaque
    /// détente, puis, sans rang, ce que le compteur change aux autres.
    ouvertures: Vec<(usize, Option<usize>)>,
    cooldown_mask: u32,
    /// Les relances qu'un piège avance, et d'autant de tours : leur rang dans
    /// `Node::relances`.
    avances_par_piege: Vec<(usize, u8)>,
    /// Les sorts que la recherche essaie.
    cherches: Vec<usize>,
    /// Voir [`sorts_fermes`].
    fermes: Vec<[u8; MAX_SPELLS]>,
    /// Voir [`Spell::lancers_au_plus`].
    au_plus: [u8; MAX_SPELLS],
    /// Les sorts qui rendent des PA, combien, et si c'est une seule fois par tour.
    rendus: Vec<(usize, i16, bool)>,
    /// Ceux qui les rendent une fois par cible, en combat : un bit par sort.
    rendus_par_cible: u32,
    /// Les sorts gratuits, et le compteur que chacun monte : voir [`Spell::gratuit`].
    gratuits: Vec<(usize, usize)>,
    /// Les états dont un sort du deck fait une condition de lancer : seuls ceux-là
    /// sont annotés dans la rotation, car eux seuls expliquent pourquoi un sort
    /// passe avant un autre.
    gating_mask: Masque,
    /// Les compteurs qu'un autre remplit en glissant à la fin du tour.
    glissement_cibles: Masque,
    poker: Option<Arc<Poker>>,
    gardes: Gardes,
    stats: Counters,
    /// Le nombre de nœuds au-delà duquel la recherche renonce, `u64::MAX` sans
    /// budget. Voir [`Engine::sous_budget`].
    budget: std::sync::atomic::AtomicU64,
}

impl Engine {
    pub fn new(ruleset: &Ruleset, build: Build, scenario: Scenario) -> Result<Engine, EngineError> {
        // Le placement l'emporte sur le nombre d'ennemis et l'étalement
        // déclarés, et retombe sur eux forme par forme. Construit une seule
        // fois : rien ne bouge pendant la résolution.
        let cibles = Cibles::depuis(&scenario);
        let vie = Vie::du_combat(ruleset, &build, &scenario);
        // Un modificateur d'état tel que le moteur le lit, à la valeur normale ou critique
        // que donne `taux`, celui du sort qui pose l'état. Une fermeture, et non une boucle
        // en place : les paliers d'un compteur (voir `ResourceDef::paliers`) se compilent
        // de la même façon.
        let compiler = |m: &DamageModifier, taux: CritRate| match m {
            DamageModifier::FinalMultiplier {
                percent,
                critical_percent,
                finaux,
                in_aura: _,
            } => Modifier::FinalMultiplier(
                magnitude(percent.known().copied().unwrap_or(100), *critical_percent, taux),
                *finaux,
            ),
            DamageModifier::Characteristic {
                amount,
                critical_amount,
                element,
                per_target,
                per_target_cap,
                per_mp_used,
            } => {
                // Un bonus par cible touchée vaut autant de fois
                // que le scénario compte d'ennemis, sans dépasser
                // son Cumul, que seul DofusBook porte. Un bonus par
                // PM dépensé vaut autant de fois que le joueur en
                // déclare ; les deux ne se cumulent sur aucun sort
                // du parc.
                let fois = if *per_target {
                    let plafond = per_target_cap.unwrap_or(1);
                    i32::from(cibles.nombre().min(plafond))
                } else if *per_mp_used {
                    i32::from(scenario.pm_depenses)
                } else {
                    1
                };
                Modifier::Characteristic(
                    magnitude(amount.known().copied().unwrap_or(0), *critical_amount, taux) * fois,
                    *element,
                )
            }
            DamageModifier::BaseDamage { amount, critical_amount } => {
                Modifier::BaseDamage(magnitude(amount.known().copied().unwrap_or(0), *critical_amount, taux))
            }
            DamageModifier::FlatDamage { amount, critical_amount } => {
                Modifier::FlatDamage(magnitude(amount.known().copied().unwrap_or(0), *critical_amount, taux))
            }
            DamageModifier::CriticalRate { percent, critical_percent } => {
                Modifier::CritRate(magnitude(percent.known().copied().unwrap_or(0), *critical_percent, taux))
            }
            DamageModifier::CriticalDamage { amount, critical_amount } => {
                Modifier::CritDamage(magnitude(amount.known().copied().unwrap_or(0), *critical_amount, taux))
            }
            DamageModifier::CriticalResistance { amount, critical_amount } => {
                Modifier::CritResistance(magnitude(amount.known().copied().unwrap_or(0), *critical_amount, taux))
            }
            DamageModifier::PushDamage { amount, critical_amount } => {
                Modifier::PushDamage(magnitude(amount.known().copied().unwrap_or(0), *critical_amount, taux))
            }
            DamageModifier::DomainPercent { delivery, reach, percent, less_per_mp_used } => {
                let moins = less_per_mp_used * i32::from(scenario.pm_depenses);
                Modifier::DomainPercent(*delivery, *reach, (*percent - moins).max(0))
            }
            DamageModifier::MinimumRolls => Modifier::JetsAuMinimum,
        };
        let mut res_index = HashMap::new();
        tient_ses_compteurs(ruleset)?;
        let mut resources = Vec::new();
        for (i, r) in ruleset.resources.iter().enumerate() {
            res_index.insert(r.id.clone(), i);
            let taux = taux_de_pose(ruleset, &r.id, scenario.mode, build.crit_bonus_percent);
            resources.push(Resource {
                label: r.id.clone(),
                max: if r.capped_by_targets {
                    r.max.min(cibles.nombre())
                } else {
                    r.max
                },
                default: r.default,
                monotone: if ruleset.agit_pour_le_mieux(r) { r.monotone } else { Monotone::None },
                duration: r.duration.as_ref().map(|d| (d.turns, d.on_expire)),
                cumuls: None,
                gain_per_turn: r.gain_per_turn.unwrap_or(0),
                gain_per_turn_while: r.gain_per_turn_while.as_ref().map(|g| res_index[g]),
                gain_at_turn_end: r.gain_at_turn_end.unwrap_or(0),
                copie: None,
                gain_once_per_turn: r.gain_once_per_turn,
                grants_ap: r.grants_ap.unwrap_or(0),
                // Résolus après la boucle : la chaîne peut viser un compteur
                // déclaré plus bas, et les relances, des sorts pas encore
                // compilés.
                glisse_vers: None,
                remontees: 0,
                puis: None,
                puis_sous: None,
                remis_sous: None,
                perd_sous: None,
                vide: None,
                une_cible: r.une_cible,
                use_au_coup: r.when_hit.iter().any(|w| w.spent),
                relances_a_l_expiration: 0,
                tirage_parmi: Vec::new(),
                ouvreur: None,
                modifiers: r.modifies_damage.iter().map(|m| compiler(m, taux)).collect(),
                paliers: r.paliers.iter().map(|p| p.iter().map(|m| compiler(m, taux)).collect()).collect(),
                une_issue_sur: r.une_issue_sur.unwrap_or(0),
                pa_par_valeur: r.pa_par_valeur.clone(),
                cyclique: r.cyclique,
                poussees: if scenario.poussees_bloquees {
                    r.poussees_par_tour.iter().map(|c| i32::from(*c)).collect()
                } else {
                    Vec::new()
                },
            });
        }

        for (i, r) in ruleset.resources.iter().enumerate() {
            resources[i].glisse_vers = r.shifts_into.as_ref().map(|t| res_index[t]);
            let duree = r.duration.as_ref();
            resources[i].puis = duree.and_then(|d| d.then_gain.as_ref()).map(|t| res_index[t]);
            resources[i].puis_sous = duree.and_then(|d| d.then_gain_while.as_ref()).map(|t| res_index[t]);
            resources[i].remis_sous = r.reset_at_turn_start_while.as_ref().map(|t| res_index[t]);
            resources[i].perd_sous = r.lose_at_turn_start_while.as_ref().map(|t| res_index[t]);
            resources[i].vide = r.drains.as_ref().map(|t| res_index[t]);
            resources[i].copie = r.copies_at_turn_end.as_ref().map(|t| res_index[t]);
            resources[i].tirage_parmi = r.random_among.iter().map(|t| res_index[t]).collect();
        }
        for (r, rang) in resources.iter_mut().zip(rangs_des_cumuls(ruleset)) {
            r.cumuls = rang;
        }
        if resources.iter().filter(|r| r.cumuls.is_some()).count() > MAX_CUMULS {
            return Err(EngineError::TooMany(format!(
                "ruleset has more than {MAX_CUMULS} counters whose stacks keep their own duration"
            )));
        }
        let glissement_cibles = resources
            .iter()
            .filter_map(|r| r.glisse_vers)
            .fold(0, |m: Masque, t| m | (1 << t));

        let mut budget_names: Vec<String> = Vec::new();

        let mut tag_names: Vec<String> = Vec::new();
        let mut schedule_specs: Vec<ScheduleSpec> = Vec::new();
        let mut spells = Vec::new();
        let defs = build
            .deck
            .iter()
            .map(|id| {
                ruleset
                    .spells
                    .iter()
                    .find(|s| &s.id == id)
                    .ok_or_else(|| EngineError::UnknownSpell(id.clone()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Le refus se prononce avant la boucle, et nomme le nombre à
        // retirer. Un sort à modes en occupe un par mode : c'est ce total
        // qui se compare au plafond, et le compte à retirer reste en sorts
        // du deck.
        let places = defs.iter().map(|d| 1 + d.modes.len()).sum::<usize>();
        if places > MAX_SPELLS {
            let mut a_retirer = 0;
            let mut reste = places;
            for d in defs.iter().rev() {
                if reste <= MAX_SPELLS {
                    break;
                }
                reste -= 1 + d.modes.len();
                a_retirer += 1;
            }
            return Err(EngineError::TooMany(format!(
                "votre deck compte {} sorts et le calculateur en prend {MAX_SPELLS} au \
                 plus, modes de lancer compris : décochez-en {a_retirer}",
                build.deck.len(),
            )));
        }
        let reprend = |e: &Effect| matches!(e, Effect::TakeBackTable { .. });
        let poker = Poker::new(
            ruleset,
            &res_index,
            &resources,
            defs.iter().flat_map(|d| d.alternatives()).any(|d| d.effects.iter().any(reprend)),
            scenario.poussees_bloquees || scenario.placement.is_some() || !scenario.dominance,
        )
        .map(Arc::new);
        let etats_du_lanceur = porteurs_d_etats(ruleset, Scope::Caster, poker.as_ref());
        for def in defs {
            let debut = spells.len();
            let apart = std::iter::once(false).chain(def.modes.iter().map(|m| m.apart));
            for (alt, apart) in def.alternatives().into_iter().zip(apart) {
                let noms = [alt.name.fr.as_str(), alt.id.as_str()];
                let mut sort = compile_spell(
                    &alt,
                    &res_index,
                    poker.as_ref(),
                    &mut budget_names,
                    &mut schedule_specs,
                    &mut tag_names,
                    &build,
                    scenario.mode,
                    &cibles.pour(&noms),
                    scenario.pm_depenses,
                    scenario.reach,
                    &vie,
                )?;
                sort.critere = alt
                    .cast_criterion
                    .as_ref()
                    .map(|c| CritereCompile::de(c, &etats_du_lanceur));
                // Sur la carte, les poussées que le placement fait buter, ennemi
                // par ennemi. Sans carte, toute la poussée comptée bloquée, sur la
                // cible visée seule : ce que le joueur déclare. Sans Résistance
                // Poussée, dans les deux cas.
                let poussee = |lanceur: Option<&Critere>, cases: i32, rang: u8| {
                    (lanceur.map(|c| CritereCompile::de(c, &etats_du_lanceur)), cases, rang)
                };
                if let Some(placement) = &scenario.placement {
                    sort.poussees = noms
                        .iter()
                        .find_map(|n| placement.poussees.get(*n))
                        .into_iter()
                        .flatten()
                        .map(|b| poussee(b.lanceur.as_ref(), b.cases, b.rang))
                        .collect();
                } else if scenario.poussees_bloquees {
                    sort.poussees = alt
                        .pushes
                        .iter()
                        .map(|p| poussee(p.caster.as_ref(), i32::from(p.cells), 0))
                        .collect();
                }
                // Un objet jeté pousse les ennemis de leur place ; un ennemi jeté, ceux qui
                // l'entourent, que seule la carte connaît.
                if let Some(objet) = alt.lines.iter().find(|l| l.jette == Some(Jet::Objet)) {
                    let porteurs: Vec<_> = objet
                        .active_at
                        .iter()
                        .flat_map(|a| a.conditions())
                        .flat_map(|c| c.resources().into_iter().map(|r| Porteur::Compteur(res_index[r], true)).collect::<Vec<_>>())
                        .collect();
                    let sous = |present: bool, critere: Option<CritereCompile>| {
                        let garde = CritereCompile::Etat { porteurs: porteurs.clone(), present };
                        Some(match critere {
                            Some(c) => CritereCompile::Et(vec![c, garde]),
                            None => garde,
                        })
                    };
                    for (critere, ..) in &mut sort.poussees {
                        *critere = sous(true, critere.take());
                    }
                    let jete = scenario.placement.as_ref().and_then(|p| noms.iter().find_map(|n| p.jets.get(*n)));
                    sort.poussees.extend(jete.into_iter().flat_map(|j| &j.poussees).map(|b| {
                        let (critere, cases, rang) = poussee(b.lanceur.as_ref(), b.cases, b.rang);
                        (sous(false, critere), cases, rang)
                    }));
                }
                // Un état qui interdit de lancer ferme tout sort dont la
                // condition ne l'exige pas : le Pandawa qui porte ne fait que
                // jeter. Un état peut aussi ne fermer que l'arme.
                for (r, def) in ruleset.resources.iter().enumerate() {
                    let ferme = def.prevents_spell_cast || (alt.arme && def.prevents_weapon);
                    if !ferme
                        || alt
                            .cast_criterion
                            .as_ref()
                            .is_some_and(|c| c.exige_un_de(&def.game_states))
                    {
                        continue;
                    }
                    let garde = CritereCompile::Etat {
                        porteurs: vec![Porteur::Compteur(r, true)],
                        present: false,
                    };
                    sort.critere = Some(match sort.critere.take() {
                        Some(c) => CritereCompile::Et(vec![c, garde]),
                        None => garde,
                    });
                }
                sort.ferme_le_tour = apart;
                spells.push(sort);
            }
            let groupe = (debut..spells.len()).filter(|&i| !spells[i].ferme_le_tour).fold(0u32, |m, i| m | (1 << i));
            for (i, s) in spells.iter_mut().enumerate().skip(debut) {
                s.groupe = if s.ferme_le_tour { 1 << i } else { groupe };
            }
        }
        // Les relances que remet la fin d'un état, en masque des sorts compilés :
        // tous les modes d'un sort nommé. Un sort nommé hors du deck ne remet rien.
        let masque_de = |ids: &[String]| {
            spells
                .iter()
                .enumerate()
                .filter(|(_, s)| ids.contains(&s.id))
                .fold(0u32, |m, (i, _)| m | (1 << i))
        };
        for (i, r) in ruleset.resources.iter().enumerate() {
            if let Some(d) = &r.duration {
                resources[i].relances_a_l_expiration = masque_de(&d.then_reset_cooldowns);
            }
        }
        // Celles que change un lancer ou un piège se suivent dans le tour, un rang par sort
        // du jeu.
        let par_piege = || ruleset.spells.iter().filter(|d| d.cooldown_per_trap > 0);
        let nommes: BTreeSet<String> = spells
            .iter()
            .flat_map(|s| &s.effects)
            .filter_map(|e| if let Eff::Relances { sorts, .. } = e { Some(sorts) } else { None })
            .flatten()
            .map(|(id, _)| id)
            .chain(par_piege().map(|d| &d.id))
            .filter(|id| spells.iter().any(|s| &s.id == *id))
            .cloned()
            .collect();
        if nommes.len() > MAX_RELANCES {
            return Err(EngineError::TooMany(format!(
                "ruleset changes the cooldown of more than {MAX_RELANCES} spells"
            )));
        }
        let rang = |id: &String| nommes.iter().position(|n| n == id);
        let avances_par_piege = par_piege().filter_map(|d| Some((rang(&d.id)?, d.cooldown_per_trap))).collect();
        for s in &mut spells {
            s.suivi = rang(&s.id);
            for e in &mut s.effects {
                if let Eff::Relances { sorts, rangs, .. } = e {
                    *rangs = sorts.iter().filter_map(|(id, attente)| Some((rang(id)?, *attente))).collect();
                }
            }
        }
        if budget_names.len() > MAX_BUDGETS {
            return Err(EngineError::TooMany(format!(
                "ruleset uses more than {MAX_BUDGETS} budgets"
            )));
        }

        // Calcule AVANT que le scenario ne parte dans la structure.
        let declares: Vec<(usize, u8)> = scenario
            .etats_declares
            .iter()
            .filter_map(|(nom, valeur)| {
                let i = resources.iter().position(|r| &r.label == nom)?;
                Some((i, (*valeur).min(resources[i].max)))
            })
            .collect();
        let budget_limits = budget_names
            .iter()
            .map(|name| {
                scenario
                    .budgets
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| *v)
                    .unwrap_or(u8::MAX)
            })
            .collect();

        // Ce que les réglages du joueur donnent tout le combat.
        let des_reglages = ruleset.resources.iter().enumerate().map(|(i, r)| {
            let valeur = declares.iter().find(|(d, _)| *d == i).map_or(r.default, |(_, v)| *v);
            100 + r.finaux(valeur)
        });
        let odd: Vec<u32> = build
            .modifiers
            .iter()
            .filter(|m| m.when != When::EvenTurns)
            .map(|m| m.percent)
            .chain(des_reglages.clone())
            .collect();
        let even: Vec<u32> = build
            .modifiers
            .iter()
            .filter(|m| m.when != When::OddTurns)
            .map(|m| m.percent)
            .chain(des_reglages.clone())
            .collect();
        let a_tous_les_tours = build.modifiers.iter().filter(|m| m.when == When::Always).map(|m| m.percent);
        let toujours: Vec<u32> = a_tous_les_tours.chain(des_reglages).collect();

        let duration_mask = resources
            .iter()
            .enumerate()
            .filter(|(_, r)| r.duration.is_some() && r.cumuls.is_none())
            .fold(0, |m: Masque, (i, _)| m | (1 << i));
        let cooldown_mask = spells
            .iter()
            .enumerate()
            .filter(|(_, s)| s.cooldown > 0 && s.suivi.is_none())
            .fold(0u32, |m, (i, _)| m | (1 << i));
        // Un etat compte comme commandant un lancer des qu'UN sort du deck en
        // fait sa condition. C'est le deck qui decide, pas le fichier : la
        // Lance n'explique rien dans une rotation ou aucun sort ne l'exige.
        let gating_mask = spells
            .iter()
            .flat_map(|s| {
                s.requires
                    .into_iter()
                    .flat_map(Exigence::compteurs)
                    .chain(s.bloque_au_plafond)
                    .chain(s.exige_surplus.map(|(a, _)| a))
            })
            .fold(0, |m: Masque, r| m | (1 << r));

        // The build's own conditional final-damage modifiers, and NOTHING else.
        // The cast-context factor is deliberately kept out of these two: it
        // differs per spell, and folding it in here as well as per spell would
        // apply it twice, which is exactly the bug this split exists to stop.
        let odd_mult = FinalMultiplier::from_percents(&odd);
        let even_mult = FinalMultiplier::from_percents(&even);

        // Damage a state or a schedule deals later has no spell of its own to
        // take a range from, so it uses the player's usual position. Whether a
        // delayed payload should instead inherit the reach of the cast that
        // started it is an open question; nothing in the data answers it, and
        // assuming it silently would be worse than saying so.
        let lancer_ambiant = CastContext {
            delivery: Delivery::Spell,
            reach: scenario.reach,
        };
        let ambient = FinalMultiplier::for_cast(&build.profile, &scenario.resistance, lancer_ambiant);
        let odd_ambient = odd_mult.and(ambient);
        let even_ambient = even_mult.and(ambient);
        let zero = [0u8; MAX_RESOURCES];
        let args = (&build.profile, scenario.mode, &scenario.resistance);

        // A state's damage figures belong to the spell that applies it, so its
        // critical rate does too. Nothing in the data says whether a state's own
        // damage can crit at all; this assumes it behaves like its source, which
        // is an assumption and not an observation.
        let mut state_triggers: Vec<StateTrigger> = Vec::new();
        for (i, def) in ruleset.resources.iter().enumerate() {
            if def.while_present.is_empty() {
                continue;
            }
            // Le sort qui applique l'état, ou dont le piège l'applique : il donne son
            // taux de critique à l'état, et c'est aussi à lui que les dégâts de l'état
            // reviennent.
            let par_son_piege = |s: &&Spell| {
                let pose = |e: &Effect| matches!(e, Effect::Gain { resource, .. } if *resource == def.id);
                ruleset.spells.iter().any(|d| d.id == s.id && d.trap_effects.iter().any(pose))
            };
            let l_applique = |s: &&Spell| {
                s.effects
                    .iter()
                    .any(|e| matches!(e, Eff::Gain { resource, .. } if *resource == i))
            };
            // De plusieurs, celui que l'état nomme.
            let nomme = |s: &&Spell| {
                let du_sort = |d: &SpellDef| d.id == s.id && d.dofusdb_id == def.dofusdb_source;
                def.dofusdb_source.is_some() && ruleset.spells.iter().any(du_sort)
            };
            let applicant = spells.iter().filter(l_applique).find(nomme).or_else(|| spells.iter().find(l_applique));
            let applicant = applicant.or_else(|| spells.iter().find(par_son_piege));
            let crit_rate = applicant.map_or(CritRate::NEVER, |s| s.crit_rate);
            let source = applicant.map_or_else(|| def.id.clone(), |s| s.id.clone());
            for (effect_index, effect) in def.while_present.iter().enumerate() {
                // Quand la donnee donne a ces degats leur propre taux de base,
                // c'est lui qui compte, et non celui du sort qui pose l'etat.
                let crit_rate = match (effect.crit_base_percent, scenario.mode) {
                    (None, _) => crit_rate,
                    (Some(_), Mode::PrototypeCompat) => CritRate::ALWAYS,
                    (Some(base), Mode::Expected) => {
                        taux_critique(i32::from(base), build.crit_bonus_percent)
                    }
                };
                if state_triggers.len() >= MAX_STATE_TRIGGERS {
                    return Err(EngineError::TooMany(format!(
                        "ruleset has more than {MAX_STATE_TRIGGERS} state triggers"
                    )));
                }
                let (kind, label) = match &effect.trigger {
                    StateTriggerDef::TurnStart => (
                        TriggerKind::TurnStart,
                        format!("{} (début de tour)", def.id),
                    ),
                    StateTriggerDef::ResourceConsumed { resource } => (
                        TriggerKind::Consumed(res_index[resource]),
                        format!("{} (proc)", def.id),
                    ),
                    StateTriggerDef::SpellTagged { tag, .. } => {
                        // Une étiquette qu'aucun sort du deck ne porte donne un
                        // bit qui ne s'allumera jamais : la détente existe et
                        // ne part pas, ce qui est le comportement voulu quand
                        // le joueur n'a pas pris le sort qui la déclenche.
                        let bit = tag_bit(&mut tag_names, tag)?;
                        (TriggerKind::Tagged(bit), format!("{} (proc)", def.id))
                    }
                    StateTriggerDef::PushDamage { .. } => {
                        (TriggerKind::Poussee, format!("{} (poussée)", def.id))
                    }
                    StateTriggerDef::TrapDamage { .. } => (TriggerKind::Piege, format!("{} (piège)", def.id)),
                };
                let spends = match &effect.trigger {
                    StateTriggerDef::SpellTagged { spends, .. }
                    | StateTriggerDef::PushDamage { spends } => *spends,
                    _ => 0,
                };
                let gains = match &effect.trigger {
                    StateTriggerDef::TrapDamage { gains } => *gains,
                    _ => 0,
                };
                let mut missing = Vec::new();
                for (j, l) in effect.lines.iter().enumerate() {
                    // Une ligne en pourcentage de vie n'a pas de fourchette.
                    if l.critical.known().is_none() && !l.sans_fourchette() {
                        missing.push(format!("{}.while_present.lines[{j}].critical", def.id));
                    }
                    if l.normal.known().is_none() && scenario.mode == Mode::Expected && !l.sans_fourchette() {
                        missing.push(format!("{}.while_present.lines[{j}].normal", def.id));
                    }
                }
                if !missing.is_empty() {
                    return Err(EngineError::MissingData(missing));
                }
                let compiler = |cibles: &Cibles| -> Vec<Line> {
                    let une = |(l, tirage): (&LineDef, Option<Tirage>)| {
                        let mut ligne = compile_line(
                            l,
                            &res_index,
                            poker.as_ref(),
                            l.critical.known().copied(),
                            l.normal.known().copied(),
                            crit_rate,
                            &build.profile,
                            cibles,
                            scenario.pm_depenses,
                            build.base_mp,
                            &vie,
                            scenario.reach,
                        );
                        if let Some((autour, area)) = l.autour.zip(l.area.as_ref()) {
                            ligne.par_cible = taux_des_autres(autour, area, &[], cibles);
                        }
                        ligne.tirage = tirage;
                        ligne
                    };
                    effect.lines.iter().zip(tirages(&effect.lines)).map(une).collect()
                };
                let du_sort = cibles.pour(&[&source]);
                let lines = compiler(&du_sort);
                // Le compteur que lisent les lignes, s'il y en a un : le montant
                // d'une détente se tabule sur son domaine au lieu d'être figé à
                // compteurs nuls.
                let mut compteurs: Vec<usize> = lines.iter().flat_map(Line::lus).collect();
                compteurs.sort_unstable();
                compteurs.dedup();
                let palier = match compteurs.len() {
                    0 => None,
                    1 => Some(compteurs[0]),
                    _ => {
                        return Err(EngineError::TooMany(format!(
                            "l'etat `{}` fait dependre ses degats de {} compteurs ; \
                             un seul palier est supporte",
                            def.id,
                            compteurs.len()
                        )))
                    }
                };
                let etendue = palier.map_or(1, |r| usize::from(resources[r].max) + 1);
                let chiffrer = |lines: &[Line], k: usize, mult: FinalMultiplier| {
                    let mut res = zero;
                    if let Some(r) = palier {
                        res[r] = k as u8;
                    }
                    compute_lines(lines, crit_rate, false, &res, mult, args.0, args.1, args.2, &resources, lancer_ambiant)
                };
                // Un état que portent plusieurs ennemis part de chacun : de celui qui en a
                // le plus autour de lui d'abord.
                let mut porteurs: Vec<Vec<Line>> = Vec::new();
                if def.capped_by_targets && palier == Some(i) {
                    porteurs.extend(du_sort.sur_chacun().iter().map(compiler));
                    porteurs.sort_by_key(|lines| std::cmp::Reverse(chiffrer(lines, 1, odd_ambient)));
                }
                let par_cran = |mult: FinalMultiplier| -> Vec<Damage> {
                    let cumules = |k: usize| porteurs.iter().take(k).map(|l| chiffrer(l, 1, mult));
                    let au_cran = |k: usize| match porteurs.is_empty() {
                        true => chiffrer(&lines, k, mult),
                        false => cumules(k).fold(Damage::ZERO, |somme, d| somme + d),
                    };
                    (0..etendue).map(au_cran).collect()
                };
                let (damage_odd, damage_even) = (par_cran(odd_ambient), par_cran(even_ambient));
                if gains > 0 {
                    resources[i].remontees |= 1 << state_triggers.len();
                }
                state_triggers.push(StateTrigger {
                    effect: effect_index,
                    lines,
                    porteurs,
                    bonus: None,
                    garde: None,
                    crit_rate,
                    requires: effect
                        .requires
                        .as_ref()
                        .map(|c| compile_condition(c, &res_index)),
                    spends,
                    gains,
                    source: source.clone(),
                    palier,
                    damage_odd,
                    damage_even,
                    label,
                    state: i,
                    kind,
                    once_per_turn: effect.once_per_turn,
                    eteint: false,
                });
            }
        }

        let mut schedules: Vec<Schedule> = schedule_specs
            .into_iter()
            .map(|s| Schedule {
                source: s.source.clone(),
                grants: s.grants,
                requires_at_turn_end: s.requires_at_turn_end,
                damage_odd: compute_lines(
                    &s.lines,
                    s.crit_rate,
                    false,
                    &zero,
                    odd_ambient,
                    args.0,
                    args.1,
                    args.2,
                    &resources,
                    lancer_ambiant,
                ),
                damage_even: compute_lines(
                    &s.lines,
                    s.crit_rate,
                    false,
                    &zero,
                    even_ambient,
                    args.0,
                    args.1,
                    args.2,
                    &resources,
                    lancer_ambiant,
                ),
                label: s.label,
                delay: s.delay,
                lines: s.lines,
                crit_rate: s.crit_rate,
                acceleration: s.acceleration,
            })
            .collect();

        // Les états de la cible qu'un sort de ce deck pose, et ce qu'ils répondent à un coup.
        let mut marques: Vec<(Option<Element>, Reponse)> = Vec::new();
        for (etat, r) in ruleset.resources.iter().enumerate() {
            let pose = |e: &Eff| matches!(e, Eff::Gain { resource, .. } if *resource == etat);
            let declare = declares.iter().any(|(d, v)| *d == etat && *v > 0);
            let poseur = spells.iter().position(|s| s.effects.iter().any(pose));
            if !declare && poseur.is_none() {
                continue;
            }
            let poseur = poseur.unwrap_or(0);
            for w in &r.when_hit {
                let compiler = |e| compile_effect(e, &res_index, poker.as_ref(), &mut budget_names);
                let mut effets: Vec<Eff> = w.effects.iter().map(compiler).collect();
                effets.extend(w.spent.then_some(Eff::Reset { resource: etat, requires: None }));
                spells[poseur].rendus_au_coup += rendus_une_fois(&effets);
                marques.push((w.element, Reponse { ligne: 0, etat, de_pres: w.melee, apres_le_lancer: w.after_cast, effets, poseur }));
            }
        }
        for spell in &mut spells {
            let coups = spell.lines.iter().enumerate().filter(|(_, l)| l.invocation.is_none());
            spell.reponses = coups
                .flat_map(|(ligne, l)| {
                    let siennes = marques.iter().filter(|(element, _)| element.is_none_or(|e| e == l.element));
                    siennes.map(move |(_, r)| Reponse { ligne, ..r.clone() })
                })
                .collect();
        }

        for (r, compteur) in ruleset.resources.iter().zip(&mut resources) {
            let compiler = |e| compile_effect(e, &res_index, poker.as_ref(), &mut budget_names);
            compteur.ouvreur = r.at_turn_start.as_ref().map(|a| {
                let requires = a.requires.as_ref().map(|c| compile_condition(c, &res_index));
                Ouvreur { requires, avant_ce_tour: a.before_turn, effets: a.effects.iter().map(compiler).collect() }
            });
        }

        // Ce que donnent les Mains, dès qu'un sort en joue.
        let joue = |e: &Eff| matches!(e, Eff::JoueLaMain { .. } | Eff::JoueUneCouleur { .. });
        let donnes: Vec<usize> = poker
            .iter()
            .filter(|_| spells.iter().any(|s| s.effects.iter().any(joue)))
            .flat_map(|p| p.donnes())
            .collect();
        // Un état qui ne peut JAMAIS monter ne mérite pas une dimension dans
        // les tables de dégâts. Elles sont denses, produit des domaines de
        // leurs dépendances : quatre compteurs à six crans que personne ne pose
        // multiplieraient chaque table par deux mille quatre cents.
        let mut atteignable: Vec<bool> = resources
            .iter()
            .enumerate()
            .map(|(i, r)| {
                r.default > 0
                    || r.gain_per_turn > 0
                    || r.gain_at_turn_end > 0
                    || declares.iter().any(|(d, v)| *d == i && *v > 0)
                    || schedules.iter().any(|s| s.grants.is_some_and(|(g, _)| g == i))
                    || donnes.contains(&i)
                    // Une bascule pose son compteur à un aussi : le Berserk du
                    // Sacrieur n'a qu'elle.
                    || spells.iter().any(|s| {
                        s.effects.iter().chain(s.reponses.iter().flat_map(|r| &r.effets)).any(|e| {
                            matches!(e, Eff::Gain { resource, .. } | Eff::Toggle { resource } if *resource == i)
                        })
                    })
            })
            .collect();
        // Et ce qu'un compteur atteignable verse dans un autre en fin de tour
        // ou pose en expirant l'est aussi, de proche en proche.
        loop {
            let mut change = false;
            for i in 0..resources.len() {
                for t in [resources[i].glisse_vers, resources[i].puis].into_iter().flatten() {
                    if atteignable[i] && !atteignable[t] {
                        atteignable[t] = true;
                        change = true;
                    }
                }
                for e in resources[i].ouvreur.as_ref().filter(|_| atteignable[i]).map_or(&[][..], |o| &o.effets) {
                    if let Eff::Gain { resource, .. } = e {
                        change |= !std::mem::replace(&mut atteignable[*resource], true);
                    }
                }
                if resources[i].copie.is_some_and(|source| atteignable[source]) && !atteignable[i] {
                    atteignable[i] = true;
                    change = true;
                }
            }
            if !change {
                break;
            }
        }

        for spell in &mut spells {
            let mut deps: Vec<usize> = spell.lines.iter().flat_map(Line::lus).collect();
            // A state that changes every spell's damage is a dependency of
            // every spell, whether or not that spell mentions it.
            deps.extend(
                resources
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| r.change_les_lignes() && atteignable[*i])
                    .map(|(i, _)| i),
            );
            // Des cartes tirées au hasard parmi ce que le sort lit : leur compteur
            // en est aussi, voir `en_moyenne`.
            let tirages: Vec<usize> = resources
                .iter()
                .enumerate()
                .filter(|(i, r)| atteignable[*i] && r.tirage_parmi.iter().any(|t| deps.contains(t)))
                .map(|(i, _)| i)
                .collect();
            deps.extend(tirages);
            deps.sort_unstable();
            deps.dedup();
            spell.lit = if spell.lines.is_empty() { 0 } else { deps.iter().fold(0, |m, d| m | 1 << d) };
            spell.damage_deps = deps;
        }
        for spell in &mut spells {
            // `% Dommages aux sorts` (`% Dommages d'armes` pour l'arme) and
            // whichever of `% mêlée` / `% distance` this spell's range selects.
            // Composed ONCE per spell here: it cannot change during a fight.
            spell.lancer = CastContext {
                delivery: if spell.arme { Delivery::Weapon } else { Delivery::Spell },
                reach: reach_for(spell.range, scenario.reach),
            };
            let context = FinalMultiplier::for_cast(&build.profile, &scenario.resistance, spell.lancer);
            spell.mult = [even_mult.and(context), odd_mult.and(context)];
            let entrees = spell
                .damage_deps
                .iter()
                .fold(2usize, |n, &d| n.saturating_mul(radix(&resources, d)));
            spell.table = Table::de(entrees);
        }

        // Une condition que démentent des compteurs qui resteront à zéro ne tiendra jamais :
        // l'étiquette ou l'état qui la pose ne fait rien.
        if scenario.dominance {
            let jamais = |e: &Option<Exigence>| {
                e.is_some_and(|e| !e.tient(&zero) && e.compteurs().all(|r| !atteignable[r]))
            };
            spells.iter_mut().filter(|s| jamais(&s.tags_require)).for_each(|s| s.tags = 0);
            state_triggers.iter_mut().for_each(|t| t.eteint = jamais(&t.requires));
            // Ni un état qui ne répond qu'à des coups que ce sort ne porte pas.
            for s in &mut spells {
                let mut reponses = std::mem::take(&mut s.reponses);
                reponses.retain(|r| Tables.rang(s, r.ligne, r.de_pres).is_some());
                s.reponses = reponses;
            }
        }

        // Un compteur que rien ne lit ne doit pas démultiplier les états : chaque
        // sort élémentaire du Huppermage compte sa rune pour la Surcharge Runique,
        // inutilement quand elle n'est pas au deck. Leurs écritures sont retirées,
        // sous le même drapeau que les autres réductions : `dominance: false` garde
        // tout, et un test compare.
        while scenario.dominance {
            let cherches = spells.iter().filter(|s| !(s.vain && scenario.prune_spells));
            let lus = compteurs_lus(cherches, &resources, &schedules, &state_triggers, poker.as_deref());
            let une_carte = poker.iter().flat_map(|p| p.compteurs()).any(|r| lus[r]);
            let compte = |e: &Eff| match e {
                // Un gain qui donne des PA ou use un budget compte, lu ou non.
                Eff::Gain {
                    resource,
                    ap_bonus: None,
                    budget: None,
                    ..
                }
                | Eff::Consume { resource, .. }
                | Eff::Reset { resource, .. }
                | Eff::Toggle { resource } => lus[*resource],
                Eff::ConsumeAcross { resources, .. } => resources.iter().any(|r| lus[*r]),
                Eff::Relances { rangs, .. } => !rangs.is_empty(),
                Eff::Defausse | Eff::ReprendLaTable { .. } => une_carte,
                _ => true,
            };
            for spell in &mut spells {
                spell.effects.retain(compte);
                spell.reponses.iter_mut().for_each(|r| r.effets.retain(compte));
                spell.reponses.retain(|r| !r.effets.is_empty());
            }
            for (i, r) in resources.iter_mut().enumerate() {
                if !lus[i] {
                    r.gain_per_turn = 0;
                    r.gain_at_turn_end = 0;
                }
            }
            for s in &mut schedules {
                if s.grants.is_some_and(|(r, _)| !lus[r]) {
                    s.grants = None;
                }
            }
            // Un sort sans effet n'est plus un lecteur : ce que lui seul lisait part à son tour.
            let mut trouves = 0;
            for spell in spells.iter_mut().filter(|s| !s.vain) {
                spell.vain = spell.ne_fait_rien(&state_triggers);
                trouves += u32::from(spell.vain);
            }
            if trouves == 0 {
                break;
            }
        }

        // Sous le même drapeau que l'élagage de fin de tour : `dominance: false`
        // donne la recherche complète, contre laquelle la réduction se vérifie. Un
        // sort « inerte » ne lit ni n'écrit aucune ressource, et ses dégâts n'en
        // dépendent d'aucune.
        for spell in spells.iter_mut() {
            spell.inert = spell.ne_laisse_rien(&state_triggers)
                && spell.requires.is_none()
                && spell.critere.is_none()
                && spell.poussees.is_empty()
                && spell.schedule.is_none()
                && spell.cost_reduction.is_none()
                // Un sort qui RENCHERIT ne peut pas être jugé sur `ap_base` :
                // l'élagage ne compare que des coûts fixes, et le laisser
                // passer ici le ferait paraître moins cher qu'il n'est dès son
                // deuxième lancer.
                && spell.cost_increase.is_none()
                && spell.extra_casts.is_none()
                && spell.damage_deps.is_empty()
                && spell.bloque_au_plafond.is_none()
                && spell.exige_surplus.is_none()
                // Un mode partage ses lancers avec les autres : le comparer seul
                // à un sort voisin ignorerait ce que ses frères lui prennent.
                && spell.groupe.count_ones() == 1
                // Un sort qu'on ne peut pas toujours lancer ne remplace pas son voisin.
                && spell.blocked_by.is_none()
                && spell.initial_cooldown == 0;
        }

        let pruned = if scenario.dominance && scenario.prune_spells {
            // Ce que les etats peuvent ajouter au budget d'un tour, chacun a
            // son plafond. Sans ce terme le plafond d'elagage serait
            // sous-estime et un sort qu'il fallait garder tomberait.
            let pa_des_etats: i32 = resources
                .iter()
                .map(|r| {
                    i32::from(r.grants_ap) * i32::from(r.max)
                        + r.pa_par_valeur.iter().copied().max().map_or(0, |p| i32::from(p.max(0)))
                })
                .sum();
            let degats = |s: &Spell, impair: bool| {
                compute_damage(
                    s,
                    &zero,
                    s.mult[usize::from(impair)],
                    &build.profile,
                    scenario.mode,
                    &scenario.resistance,
                    &resources,
                    s.lancer,
                )
            };
            prune_dominated(&mut spells, build.base_ap, pa_des_etats, degats)
        } else {
            Vec::new()
        };

        let mut ouvertures = Vec::new();
        for (i, r) in resources.iter().enumerate() {
            let siennes = |(_, t): &(usize, &StateTrigger)| t.state == i && t.kind == TriggerKind::TurnStart;
            ouvertures.extend(state_triggers.iter().enumerate().filter(siennes).map(|(ti, _)| (i, Some(ti))));
            ouvertures.extend(r.ouvreur.is_some().then_some((i, None)));
        }
        let ticking = ouvertures.iter().fold(0, |m: Masque, (i, _)| m | (1 << i));

        let mut moteur = Engine {
            cherches: (0..spells.len()).filter(|&i| spells[i].se_cherche()).collect(),
            fermes: sorts_fermes(&spells),
            au_plus: std::array::from_fn(|i| spells.get(i).map_or(0, Spell::lancers_au_plus)),
            rendus: spells
                .iter()
                .enumerate()
                .flat_map(|(i, s)| {
                    let (une_fois, a_chaque_lancer) = s.pa_rendus();
                    [(i, une_fois, true), (i, a_chaque_lancer, false)]
                })
                .filter(|(_, pa, _)| *pa > 0)
                .collect(),
            rendus_par_cible: spells.iter().enumerate().fold(0, |m, (i, s)| m | u32::from(s.rendu_par_cible) << i),
            gratuits: if scenario.dominance {
                let gratuit = |(i, s): (usize, &Spell)| Some((i, s.gratuit(&resources, &state_triggers)?));
                spells.iter().enumerate().filter_map(gratuit).collect()
            } else {
                Vec::new()
            },
            pruned,
            resources,
            spells,
            schedules,
            state_triggers,
            budget_limits,
            build,
            scenario,
            duration_mask,
            ticking,
            ouvertures,
            cooldown_mask,
            avances_par_piege,
            gating_mask,
            glissement_cibles,
            poker,
            declares,
            stats: Counters::default(),
            budget: std::sync::atomic::AtomicU64::new(u64::MAX),
            outcomes_cache: std::sync::Mutex::new(Map::default()),
            gardes: Gardes::aucune([even_ambient, odd_ambient], lancer_ambiant),
        };
        moteur.preparer_les_gardes(ruleset, &atteignable, FinalMultiplier::from_percents(&toujours).and(ambient));
        Ok(moteur)
    }

    fn initial_state(&self) -> State {
        let mut s = State::default();
        for (i, r) in self.resources.iter().enumerate() {
            s.res[i] = r.default;
        }
        // Les compteurs que le joueur renseigne : ils partent de sa valeur et
        // n'en bougent plus, rien ne les gagne ni ne les consomme.
        for (nom, valeur) in &self.scenario.etats_declares {
            if let Some(i) = self.resources.iter().position(|r| &r.label == nom) {
                s.res[i] = (*valeur).min(self.resources[i].max);
            }
        }
        // Un sort à délai initial commence le combat déjà en attente. Le
        // compteur de relance sert des deux côtés : le poser ici suffit,
        // la décrémentation de fin de tour fait le reste.
        for (i, spell) in self.spells.iter().enumerate() {
            s.cooldown[i] = spell.initial_cooldown;
        }
        s
    }

    fn turn_is_odd(&self, turn: u8) -> bool {
        if turn % 2 == 0 {
            self.scenario.starting_turn_is_odd
        } else {
            !self.scenario.starting_turn_is_odd
        }
    }

    /// Le nombre de lancers permis dans le tour, ressource comprise.
    ///
    /// Lu AVANT les effets du lancer, comme la réduction de coût : le
    /// Régulateur consomme le Téléfrag qui lui accorde son second lancer, et
    /// le lire après le lui retirerait au moment même où il le gagne.
    fn cap_of(&self, spell: &Spell, res: &[u8; MAX_RESOURCES]) -> u8 {
        match spell.extra_casts {
            Some((r, per_stack, cap)) => spell
                .cast_cap
                .saturating_add(res[r].saturating_mul(per_stack).min(cap)),
            None => spell.cast_cap,
        }
    }

    /// Les Dommages Poussée que les états portés ajoutent à ceux du build.
    fn dommages_poussee_en_plus(&self, res: &[u8; MAX_RESOURCES]) -> i32 {
        let mut bonus = 0;
        for (i, resource) in self.resources.iter().enumerate() {
            if res[i] == 0 {
                continue;
            }
            for (modifier, fois) in resource.bonus(res[i]) {
                if let Modifier::PushDamage(amount) = modifier {
                    bonus += amount * fois;
                }
            }
        }
        bonus
    }

    /// Ce qu'inflige une poussée arrêtée, sous les états portés.
    fn degats_de_poussee(&self, res: &[u8; MAX_RESOURCES], cases: i32, rang: u8) -> Bute {
        let sous = |res: &[u8; MAX_RESOURCES]| {
            i64::from(dofus_damage::degats_de_poussee(
                self.build.profile.level,
                self.build.profile.push_damage + self.dommages_poussee_en_plus(res),
                0,
                cases,
                rang,
            ))
        };
        let Some(issues) = issues_d_un_tirage(&self.resources, res, |m| matches!(m, Modifier::PushDamage(..))) else {
            let points = sous(res);
            return (Damage::from_int(points), (points, points));
        };
        let points: Vec<(i64, i64)> = issues.iter().map(|(res, chances)| (sous(res), *chances)).collect();
        let bornes = points.iter().fold((i64::MAX, i64::MIN), |(bas, haut), (p, _)| (bas.min(*p), haut.max(*p)));
        (moyenne(points.iter().map(|(p, chances)| (Damage::from_int(*p), *chances))), bornes)
    }

    fn cost_of(&self, spell: &Spell, res: &[u8; MAX_RESOURCES]) -> u8 {
        // Read BEFORE this cast's own effects: a spell that grants its own
        // reduction stack does not discount the cast that grants it. Le
        // surcoût se lit au même moment et pour la même raison : la Paume
        // Explosive pose elle-même le compteur qui la renchérit, et le lancer
        // qui le pose se paie encore au prix plein.
        let cost = match spell.cost_reduction {
            Some((r, per_stack, floor)) => spell
                .ap_base
                .saturating_sub(res[r].saturating_mul(per_stack))
                .max(floor),
            None => spell.ap_base,
        };
        match spell.cost_increase {
            Some((r, per_stack, ceiling)) => {
                cost.saturating_add(res[r].saturating_mul(per_stack).min(ceiling))
            }
            None => cost,
        }
    }

    #[inline]
    fn line_damage(&self, spell: &Spell, res: &[u8; MAX_RESOURCES], odd: bool) -> Damage {
        self.entree(spell, encode(&spell.damage_deps, &self.resources, res), odd)
    }

    /// Une entrée de la table d'un sort, calculée à sa première lecture.
    #[inline]
    fn entree(&self, spell: &Spell, index: usize, odd: bool) -> Damage {
        spell
            .table
            .lire(2 * index + usize::from(odd), || self.calculer_l_entree(spell, index, odd))
    }

    /// Les dégâts d'une entrée, sur les seuls compteurs que son indice porte.
    #[cold]
    fn calculer_l_entree(&self, spell: &Spell, index: usize, odd: bool) -> Damage {
        compute_damage(
            spell,
            &decode(index, &spell.damage_deps, &self.resources),
            spell.mult[usize::from(odd)],
            &self.build.profile,
            self.scenario.mode,
            &self.scenario.resistance,
            &self.resources,
            spell.lancer,
        )
    }

    // -- within a turn ------------------------------------------------------

    /// Everything that lands before a single spell is cast: a scheduled payload
    /// coming due, a state ticking. Returns the damage and the state as the
    /// turn actually starts, with resolved schedules cleared.
    fn turn_start(&self, state: &State, odd: bool) -> (Damage, State) {
        self.ouvrir_le_tour(&Tables, state, odd)
    }

    #[inline(always)]
    fn ouvrir_le_tour<M: Montants>(&self, montants: &M, state: &State, odd: bool) -> (Damage, State) {
        let mut opened = *state;
        let mut damage = Damage::ZERO;
        for (i, schedule) in self.schedules.iter().enumerate() {
            if opened.pending[i] == 1 {
                damage += montants.charge(self, i, odd);
                if let Some((r, amount)) = schedule.grants {
                    let amount = self.piochees(r, amount, &opened.res);
                    opened.res[r] = (opened.res[r] + amount).min(self.resources[r].max);
                    // Un gain differe vit a partir du tour ou il arrive : sans
                    // ce minuteur, la Puissance de l'Age d'Or, qui arrive au
                    // tour suivant, ne serait jamais repartie.
                    if let Some((turns, _)) = self.resources[r].duration {
                        opened.timer[r] = turns + 1;
                    }
                }
                opened.pending[i] = 0;
            }
        }
        // Les reglages du joueur reviennent a leur valeur a chaque tour. Ils
        // decrivent ce qu'il fait DANS un tour, pas une reserve qui s'epuise :
        // un sort qui les consomme les retrouve au tour suivant.
        for (i, valeur) in &self.declares {
            opened.res[*i] = *valeur;
        }
        // Stacks that climb on their own, before anything is cast.
        for (i, resource) in self.resources.iter().enumerate() {
            // Un compteur peut n'avoir le droit de monter que tant qu'un
            // autre etat tient : c'est ce qui distingue une MATURATION, qui
            // part d'un lancer, d'une horloge qui tourne depuis le debut du
            // combat.
            let autorise = match resource.gain_per_turn_while {
                Some(garde) => opened.res[garde] > 0,
                None => true,
            };
            if resource.gain_per_turn > 0 && autorise {
                opened.res[i] = if resource.cyclique && opened.res[i] >= resource.max {
                    1
                } else {
                    (opened.res[i] + resource.gain_per_turn).min(resource.max)
                };
            }
        }
        damage += self.agir_d_eux_memes(montants, &mut opened, odd, |_, _| {});
        for (i, d) in self.poussees_de_tour(&opened.res) {
            damage += montants.poussee_de_tour(self, i, d);
        }
        // Les etats dont la duree s'est achevee viennent de tiquer une
        // derniere fois : ils partent avant le premier lancer du tour.
        let mut partants = opened.expiring;
        while partants != 0 {
            let i = partants.trailing_zeros() as usize;
            partants &= partants - 1;
            let r = &self.resources[i];
            if r.cumuls.is_some() {
                opened.res[i] -= ages(r.max, opened.res[i], opened.timer[i])[0];
            } else if let Some((_, on_expire)) = r.duration {
                opened.res[i] = match on_expire {
                    OnExpire::ResetToDefault => r.default,
                    OnExpire::DecrementOne => opened.res[i].saturating_sub(1),
                };
            }
        }
        opened.expiring = 0;
        // Les compteurs qui meurent au début du tour tant qu'un état tient :
        // après leurs effets de début de tour, qu'ils ont donc joués.
        for (i, r) in self.resources.iter().enumerate() {
            if r.remis_sous.is_some_and(|garde| opened.res[garde] > 0) {
                opened.res[i] = r.default;
            }
            if let Some(garde) = r.perd_sous {
                opened.res[i] = opened.res[i].saturating_sub(opened.res[garde]);
            }
        }
        self.ouvrir_les_gardes(&mut opened);
        (damage, opened)
    }

    /// Ce que les compteurs font d'eux-mêmes au début du tour, l'un après l'autre : leurs
    /// dégâts, puis ce qu'ils changent aux autres. `dire` reçoit chaque détente qui part.
    #[inline(always)]
    fn agir_d_eux_memes<M: Montants>(
        &self,
        montants: &M,
        State { res, timer, .. }: &mut State,
        odd: bool,
        mut dire: impl FnMut(&StateTrigger, Damage),
    ) -> Damage {
        let mut degats = Damage::ZERO;
        let mut frapper = |detente: &StateTrigger, res: &[u8; MAX_RESOURCES], timer: &[u8; MAX_RESOURCES]| {
            if res[detente.state] > 0 && condition_met(&detente.requires, res) {
                let siens = montants.detente(self, detente, res, odd) + montants.d_avant(self, detente, res, timer);
                degats += siens;
                dire(detente, siens);
            }
        };
        for &(i, detente) in &self.ouvertures {
            if let Some(ti) = detente {
                frapper(&self.state_triggers[ti], res, timer);
                continue;
            }
            let Some(Ouvreur { requires, avant_ce_tour, effets }) = &self.resources[i].ouvreur else { continue };
            for _ in 0..res[i] {
                if !condition_met(requires, res) {
                    break;
                }
                for e in effets {
                    match e {
                        Eff::Gain { resource, amount, requires, .. } if condition_met(requires, res) => {
                            let r = &self.resources[*resource];
                            // Posé pour le tour qui s'ouvre, comme un gain différé.
                            if let Some((turns, _)) = r.duration {
                                timer[*resource] = timer[*resource].max(turns + u8::from(!avant_ce_tour));
                            }
                            res[*resource] = res[*resource].saturating_add(*amount).min(r.max);
                        }
                        Eff::Reset { resource, requires } if condition_met(requires, res) => {
                            res[*resource] = self.resources[*resource].default;
                        }
                        Eff::Consume { resource, amount, requires, .. }
                            if res[*resource] > 0 && condition_met(requires, res) =>
                        {
                            res[*resource] = res[*resource].saturating_sub(*amount);
                            let perdu = TriggerKind::Consumed(*resource);
                            self.state_triggers.iter().filter(|t| t.kind == perdu).for_each(|t| frapper(t, res, timer));
                        }
                        _ => {}
                    }
                }
            }
        }
        degats
    }

    /// Ce que ce gain ajoute au compteur, son plafond mis à part : une carte ne se pioche que
    /// si la Main a de la place.
    #[inline(always)]
    fn piochees(&self, compteur: usize, combien: u8, res: &[u8; MAX_RESOURCES]) -> u8 {
        self.poker.as_ref().map_or(combien, |p| p.piochees(compteur, combien, res))
    }

    /// Les poussées que des compteurs infligent d'eux-mêmes au début du tour,
    /// une par entrée : `(compteur, dégâts)`. Les Bottes du Cul Botté. Lues sur
    /// l'état du début de tour, ses Dommages Poussée compris.
    fn poussees_de_tour<'a>(&'a self, res: &'a [u8; MAX_RESOURCES]) -> impl Iterator<Item = (usize, Damage)> + 'a {
        self.resources
            .iter()
            .enumerate()
            .filter(move |(i, r)| !r.poussees.is_empty() && res[*i] > 0)
            .flat_map(move |(i, r)| {
                r.poussees.iter().map(move |cases| (i, self.degats_de_poussee(res, *cases, 0).0))
            })
    }

    /// The same thing, described. Kept apart from `turn_start` because that one
    /// runs once per reachable state and must not allocate.
    fn turn_start_notes(&self, state: &State, odd: bool) -> Vec<String> {
        let mut notes = Vec::new();
        // Deux charges d'un même sort ne s'annoncent qu'une fois.
        for (i, schedule) in self.schedules.iter().enumerate() {
            let note = format!("{} arrive à échéance", schedule.label);
            if state.pending[i] == 1 && !notes.contains(&note) {
                notes.push(note);
            }
        }
        self.agir_d_eux_memes(&Tables, &mut { *state }, odd, |detente, _| notes.push(detente.label.clone()));
        for (i, _) in self.poussees_de_tour(&state.res) {
            let note = format!("{} (poussée)", self.resources[i].label);
            if notes.last() != Some(&note) {
                notes.push(note);
            }
        }
        notes
    }

    /// À quel sort revient chaque part des dégâts d'ouverture. Même découpage
    /// que `turn_start`, mais nommé.
    fn turn_start_sources(&self, state: &State, odd: bool) -> Vec<(String, Damage)> {
        let mut out = Vec::new();
        for (i, schedule) in self.schedules.iter().enumerate() {
            if state.pending[i] == 1 {
                out.push((
                    schedule.source.clone(),
                    if odd {
                        schedule.damage_odd
                    } else {
                        schedule.damage_even
                    },
                ));
            }
        }
        // Les états qui montent d'eux-mêmes le font avant, donc l'état lu ici
        // est celui d'après ce gain : même ordre que `turn_start`.
        let mut opened = *state;
        for (i, resource) in self.resources.iter().enumerate() {
            // Un compteur peut n'avoir le droit de monter que tant qu'un
            // autre etat tient : c'est ce qui distingue une MATURATION, qui
            // part d'un lancer, d'une horloge qui tourne depuis le debut du
            // combat.
            let autorise = match resource.gain_per_turn_while {
                Some(garde) => opened.res[garde] > 0,
                None => true,
            };
            if resource.gain_per_turn > 0 && autorise {
                opened.res[i] = if resource.cyclique && opened.res[i] >= resource.max {
                    1
                } else {
                    (opened.res[i] + resource.gain_per_turn).min(resource.max)
                };
            }
        }
        self.agir_d_eux_memes(&Tables, &mut opened, odd, |detente, d| out.push((detente.source.clone(), d)));
        // Une ligne par compteur, ses poussées additionnées : les deux des
        // Bottes du Cul Botté se liraient sinon comme un doublon.
        for (i, d) in self.poussees_de_tour(&opened.res) {
            match out.last_mut() {
                Some((source, total)) if *source == self.resources[i].label => *total += d,
                _ => out.push((self.resources[i].label.clone(), d)),
            }
        }
        out
    }

    /// Enumerate every reachable end-of-turn outcome.
    ///
    /// The value search records no cast sequences at all. Building them costs a
    /// vector of owned strings at every node visited, which on this shape of
    /// problem dominates the arithmetic it is meant to be measuring. The chosen
    /// sequences are rebuilt afterwards, once per turn on the winning path.
    fn start_node(&self, state: &State) -> Node {
        Node {
            // Les PA du tour : ceux du build, le report de la veille, et ce que
            // les etats portes donnent. Le troisieme terme est nul partout sauf
            // sur le Pacte Bestial de l'Osamodas.
            ap: i16::from(self.build.base_ap)
                + i16::from(state.carry)
                + self
                    .resources
                    .iter()
                    .enumerate()
                    .map(|(i, r)| r.pa(state.res[i]))
                    .sum::<i16>(),
            res: state.res,
            frais: Frais::default(),
            used: [0; MAX_SPELLS],
            ap_bonus_claimed: 0,
            budget_used: [0; MAX_BUDGETS],
            carry: 0,
            applied: 0,
            fired: 0,
            pending: state.pending,
            arming: 0,
            state_proc: 0,
            gain_proc: 0,
            relances: self.relances(state),
            main: DuTour::depuis(&state.jouees),
        }
    }

    fn relances(&self, etat: &State) -> Relances {
        let mut relances = Relances::default();
        for (spell, tours) in self.spells.iter().zip(etat.cooldown) {
            if let Some(rang) = spell.suivi {
                relances.poser(rang, tours);
            }
        }
        relances
    }

    /// Les tours que ce sort attend encore, celui-ci compris : zéro, il peut partir.
    #[inline(always)]
    fn relance(&self, i: usize, arrivee: &State, node: &Node) -> u8 {
        let spell = &self.spells[i];
        match spell.suivi {
            Some(rang) => node.relances.de(rang),
            None if node.fired & spell.groupe != 0 => spell.cooldown,
            None => arrivee.cooldown[i],
        }
    }

    /// Les fins de tour possibles depuis un état, mémorisées : `solve` et
    /// `steady_state` parcourent le même espace d'états.
    ///
    /// La clé oublie les minuteurs : le tour ne les lit jamais (seuls `turn_start`
    /// et `advance` s'en servent), donc deux états qui ne diffèrent que par eux ont
    /// les mêmes fins de tour. D'une relance qu'aucun lancer ne change, il lit seulement
    /// si elle court. Les fins dominées sont écartées : triées par dégâts d'abord, une fin
    /// ne peut être dominée que par une fin déjà gardée.
    fn turn_outcomes(&self, state: &State, odd: bool) -> Fins {
        self.fins_du_tour(state, odd, false, TOUS)
    }

    /// [`Self::turn_outcomes`], ou au dernier tour du combat sa seule meilleure fin : ce
    /// qu'elle laisse ne sert plus. `noeuds` : voir [`Tour::noeuds`].
    fn fins_du_tour(&self, state: &State, odd: bool, dernier: bool, noeuds: usize) -> Fins {
        self.fins_deja_cherchees(state, odd, dernier, noeuds, true, None).expect("un tour attendu se trouve")
    }

    /// Les fins de ce tour, cherchées si elles ne l'ont pas été. `None` si on l'abandonne, ou
    /// si un autre fil s'en charge et qu'on ne l'attend pas.
    fn fins_deja_cherchees(
        &self,
        state: &State,
        odd: bool,
        dernier: bool,
        noeuds: usize,
        attendre: bool,
        abandon: Option<bool>,
    ) -> Option<Fins> {
        let cle = (
            State {
                timer: [0; MAX_RESOURCES],
                cooldown: std::array::from_fn(|i| {
                    let suivie = self.spells.get(i).is_some_and(|s| s.suivi.is_some());
                    if suivie { state.cooldown[i] } else { state.cooldown[i].min(1) }
                }),
                jouees: state.jouees.pour_ce_tour(),
                ..*state
            },
            odd,
            dernier,
            noeuds,
        );
        // Le verrou n'est tenu que le temps de lire ou de prendre une place.
        let place = match self.outcomes_cache.lock().expect("cache lock").entry(cle) {
            std::collections::hash_map::Entry::Vacant(libre) => std::sync::Arc::clone(libre.insert(Default::default())),
            std::collections::hash_map::Entry::Occupied(prise) if attendre || prise.get().get().is_some() => {
                std::sync::Arc::clone(prise.get())
            }
            std::collections::hash_map::Entry::Occupied(_) => return None,
        };
        // Calculé sur la clé et non sur l'état reçu : quel que soit celui des
        // variantes qui remplit la place en premier, le résultat est le même.
        let fins = place.get_or_init(|| {
            let tour = Tour { ouvert: &cle.0, odd, dernier, noeuds, abandon };
            let (fins, compte) = self.compute_turn_outcomes(&tour)?;
            self.stats.ajouter(&compte);
            Some(std::sync::Arc::new(fins))
        });
        if fins.is_none() {
            // Un tour abandonné se cherchera de nouveau.
            self.outcomes_cache.lock().expect("cache lock").remove(&cle);
        }
        fins.clone()
    }

    /// Les issues du tour, chacune avec ses dégâts et le nombre de lancers qui
    /// y mènent, puis ce que les chercher a coûté. `None` si on l'abandonne.
    fn compute_turn_outcomes(&self, tour: &Tour) -> Option<(Vec<(Damage, Outcome, u8)>, Stats)> {
        let depart = self.start_node(tour.ouvert);
        Some(self.retenir(self.explorer(tour, depart, (Damage::ZERO, 0), None)?))
    }

    /// Les fins d'une exploration, de la meilleure à la moins bonne, sans celles qu'une autre
    /// vaut partout.
    fn retenir(&self, exploration: Exploration) -> (Vec<(Damage, Outcome, u8)>, Stats) {
        let mut found: Vec<(Damage, Outcome, u8)> =
            exploration.fins.into_iter().map(|(o, (d, l))| (d, o, l)).collect();
        let mut compte = Stats {
            nodes: exploration.visites - exploration.comptes,
            turn_searches: 1,
            outcomes: found.len() as u64,
            reached: 0,
            revisits: exploration.revus,
            dominated: 0,
        };
        // À dégâts égaux, la fin de tour la plus courte d'abord : une plus longue ne
        // l'écarte pas.
        found.sort_unstable_by(|a, b| (b.0, a.2, &a.1).cmp(&(a.0, b.2, &b.1)));
        if !self.scenario.dominance {
            return (found, compte);
        }

        let before = found.len();
        // Une Main laisse des milliers de fins, dont peu se comparent.
        let mut familles: Map<Outcome, Vec<Outcome>> = Map::default();
        found.retain(|(_, fin, _)| {
            let gardees = familles.entry(self.famille(fin)).or_default();
            let garde = !gardees.iter().any(|k| self.state_dominates(k, fin));
            if garde {
                gardees.push(*fin);
            }
            garde
        });
        compte.dominated = (before - found.len()) as u64;
        (found, compte)
    }

    /// Ce que deux fins de tour ont de pareil dès que l'une écarte l'autre.
    fn famille(&self, fin: &Outcome) -> Outcome {
        let mut pareil = Outcome { main: fin.main.ce_qui_reste(), ..Outcome::default() };
        for (i, r) in self.resources.iter().enumerate() {
            if r.monotone == Monotone::None {
                pareil.res[i] = fin.res[i];
            }
        }
        pareil
    }

    /// Tout ce que le tour peut faire depuis ce nœud, déjà atteint par ces dégâts et ces
    /// lancers.
    ///
    /// Les nœuds s'ouvrent du plus haut niveau au plus bas. Un lancer n'en remonte pas, donc
    /// un nœud ne s'ouvre qu'une fois connue la meilleure façon d'y arriver, puis s'oublie.
    /// `ouverts` les garde. `None` si on l'abandonne.
    fn explorer(
        &self,
        tour: &Tour,
        mut depart: Node,
        acquis: Acquis,
        mut ouverts: Option<&mut Map<Node, Acquis>>,
    ) -> Option<Exploration> {
        let mut exploration = Exploration::default();
        self.simplifier(&mut depart, tour.dernier);
        let mut niveaux: Vec<Map<Node, Acquis>> = Vec::new();
        noter(&mut niveaux, self.niveau(&depart), depart, acquis);
        while let Some(noeuds) = niveaux.iter_mut().rfind(|n| !n.is_empty()).map(std::mem::take) {
            let mut noeuds: Vec<(Node, Acquis)> = noeuds.into_iter().collect();
            if noeuds.len() > tour.noeuds {
                exploration.visites += Self::PROMESSE * noeuds.len() as u64;
                self.restreindre(tour, &mut noeuds);
            }
            for (node, acquis) in noeuds {
                if let Some(ouverts) = &mut ouverts {
                    garder(ouverts, node, acquis);
                }
                garder(&mut exploration.fins, self.fin(tour, &node), acquis);
                if tour.abandon.is_some_and(|annulable| self.fait_abandonner(&mut exploration, annulable)) {
                    return None;
                }
                for (i, cost) in self.a_essayer(&node, tour.ouvert) {
                    let Lancer { mut next, degats, .. } =
                        self.appliquer(&Tables, i, &node, cost, tour.odd, false);
                    let acquis = (acquis.0 + degats, acquis.1.saturating_add(1));
                    exploration.visites += 1;
                    let neuf = if self.simplifier(&mut next, tour.dernier) {
                        garder(&mut exploration.fins, self.fin(tour, &next), acquis)
                    } else {
                        noter(&mut niveaux, self.niveau(&next), next, acquis)
                    };
                    exploration.revus += u64::from(!neuf);
                }
            }
        }
        Some(exploration)
    }

    /// Ce que coûte une promesse, en lancers essayés.
    const PROMESSE: u64 = 4;

    /// Ne laisse que tant de nœuds à un niveau : un tiers à ceux qui promettent le plus, un
    /// tiers à ceux qui ont le plus frappé, le reste au meilleur de chaque état des compteurs.
    fn restreindre(&self, tour: &Tour, noeuds: &mut Vec<(Node, Acquis)>) {
        let ranger = |vaut: &dyn Fn(&Node, Damage) -> Damage| -> Vec<usize> {
            let mut rangs: Vec<_> = noeuds
                .iter()
                .enumerate()
                .map(|(i, (node, (degats, lancers)))| (std::cmp::Reverse(vaut(node, *degats)), *lancers, i))
                .collect();
            rangs.sort_unstable();
            rangs.into_iter().map(|(.., i)| i).collect()
        };
        let promettent = ranger(&|node, degats| degats + self.promesse(tour, node));
        let ont_frappe = ranger(&|_, degats| degats);
        let mut gardes = vec![false; noeuds.len()];
        let mut etats: Map<[u8; MAX_RESOURCES], ()> = Map::default();
        let mut prendre = |rangs: &[usize], mut places: usize, un_par_etat: bool| {
            for &i in rangs {
                if places == 0 {
                    break;
                }
                if !gardes[i] && (etats.insert(noeuds[i].0.res, ()).is_none() || !un_par_etat) {
                    gardes[i] = true;
                    places -= 1;
                }
            }
            places
        };
        let tiers = tour.noeuds / 3;
        prendre(&promettent, tiers, false);
        prendre(&ont_frappe, tiers, false);
        let libres = prendre(&promettent, tour.noeuds - 2 * tiers, true);
        prendre(&promettent, libres, false);
        *noeuds = promettent.into_iter().filter(|&i| gardes[i]).map(|i| noeuds[i]).collect();
    }

    /// Ce que feraient les PA de ce nœud si rien ne changeait d'ici la fin du tour : ses coups,
    /// ceux du meilleur rendement d'abord.
    fn promesse(&self, tour: &Tour, node: &Node) -> Damage {
        let mut coups = [(0, 0, 0, 0); MAX_SPELLS];
        let mut combien = 0;
        for &i in &self.cherches {
            let sort = &self.spells[i];
            if sort.lines.is_empty() {
                continue;
            }
            let Some(cout) = self.peut_partir(i, node, tour.ouvert) else { continue };
            let degats = self.line_damage(sort, &node.res, tour.odd).0;
            let rendement = degats / i64::from(cout.max(1));
            let mut place = combien;
            while place > 0 && coups[place - 1].0 < rendement {
                coups[place] = coups[place - 1];
                place -= 1;
            }
            // Un mode n'a pas d'autre borne que ses PA : gratuit, il n'en aurait aucune.
            let limite = if cout == 0 { self.cap_of(sort, &node.res) } else { self.au_plus[i] };
            let restent = usize::from(limite.saturating_sub(node.used[i]));
            coups[place] = (rendement, degats, usize::from(cout), restent);
            combien += 1;
        }
        let mut pa = self.niveau(node);
        let mut promis = 0;
        for &(_, degats, cout, restent) in &coups[..combien] {
            let fois = pa.checked_div(cout).map_or(restent, |fois| fois.min(restent));
            promis += degats * fois as i64;
            pa -= fois * cout;
        }
        Damage(promis)
    }

    /// Une recherche compte ses lancers au moins tous les tant, et regarde alors si elle va
    /// plus loin.
    const POINT: u64 = 1 << 16;

    #[inline(always)]
    fn fait_abandonner(&self, exploration: &mut Exploration, annulable: bool) -> bool {
        let nouveaux = exploration.visites - exploration.comptes;
        if nouveaux < Self::POINT {
            return false;
        }
        exploration.comptes = exploration.visites;
        self.stats.nodes.fetch_add(nouveaux, Ordering::Relaxed);
        self.interrompre(annulable)
    }

    /// Les sorts à essayer depuis ce nœud, et leur coût. Un coup attend le sort gratuit qui le
    /// renforce : le lancer d'abord vaut toujours au moins autant.
    #[inline(always)]
    fn a_essayer<'a>(&'a self, node: &'a Node, ouvert: &'a State) -> impl Iterator<Item = (usize, u8)> + 'a {
        let a_venir = |&(i, r): &(usize, usize)| {
            node.res[r] < self.resources[r].max && self.peut_partir(i, node, ouvert).is_some()
        };
        let attendus = self.gratuits.iter().filter(|g| a_venir(g)).fold(0, |m: Masque, g| m | 1 << g.1);
        self.cherches.iter().filter_map(move |&i| {
            if attendus != 0 && self.spells[i].lit & attendus != 0 {
                return None;
            }
            Some((i, self.peut_partir(i, node, ouvert)?))
        })
    }

    /// Les PA qui restent, et tous ceux que des lancers peuvent encore rendre : un lancer n'en
    /// ajoute pas.
    #[inline(always)]
    fn niveau(&self, node: &Node) -> usize {
        let a_rendre = |&(i, pa, une_fois): &(usize, i16, bool)| {
            let fois = if une_fois {
                u8::from(node.ap_bonus_claimed & (1 << i) == 0)
            } else {
                self.au_plus[i].saturating_sub(node.used[i])
            };
            pa * i16::from(fois)
        };
        usize::try_from(node.ap + self.rendus.iter().map(a_rendre).sum::<i16>()).unwrap_or(0)
    }

    /// Les PA que coûte ce sort s'il peut partir de ce nœud.
    #[inline(always)]
    fn peut_partir(&self, i: usize, node: &Node, incoming: &State) -> Option<u8> {
        let spell = &self.spells[i];
        if node.used[i] >= self.cap_of(spell, &node.res) {
            return None;
        }
        // Les modes d'un même sort puisent dans les mêmes lancers.
        if spell.groupe.count_ones() > 1 {
            let mut freres = spell.groupe;
            let mut lances = 0u8;
            while freres != 0 {
                lances = lances.saturating_add(node.used[freres.trailing_zeros() as usize]);
                freres &= freres - 1;
            }
            let quota = match spell.extra_casts {
                Some((r, per_stack, cap)) => spell
                    .quota
                    .saturating_add(node.res[r].saturating_mul(per_stack).min(cap)),
                None => spell.quota,
            };
            if lances >= quota {
                return None;
            }
        }
        if self.relance(i, incoming, node) > 0 {
            return None;
        }
        // One pending payload at a time: recasting while one is in flight
        // would either overwrite it or need a second state dimension.
        if spell.schedule.is_some_and(|s| node.pending[s] > 0) {
            return None;
        }
        if !self.conditions_tiennent(spell, &node.res) {
            return None;
        }
        let cost = self.cost_of(spell, &node.res);
        (i16::from(cost) <= node.ap).then_some(cost)
    }

    /// Joue ces lancers dans l'ordre depuis ce nœud : où ils mènent, leurs dégâts et le récit
    /// de chacun. L'erreur est le rang de celui qui ne peut pas partir.
    fn jouer(
        &self,
        tour: &Tour,
        mut node: Node,
        lancers: &[usize],
    ) -> Result<(Node, Damage, Vec<Cast>), usize> {
        let mut total = Damage::ZERO;
        let mut casts = Vec::with_capacity(lancers.len());
        for (rang, &i) in lancers.iter().enumerate() {
            let cost = self.peut_partir(i, &node, tour.ouvert).ok_or(rang)?;
            let Lancer { next, degats, notes, procs } =
                self.appliquer(&Tables, i, &node, cost, tour.odd, true);
            casts.push(Cast {
                id: self.spells[i].id.clone(),
                procs,
                spell: self.spells[i].name.clone(),
                ap_cost: cost,
                ap_left: next.ap,
                damage: degats,
                notes,
                apart: self.spells[i].ferme_le_tour,
            });
            total += degats;
            node = next;
        }
        Ok((node, total, casts))
    }

    /// Les lancers qui mènent de ce nœud à cette fin par sa meilleure façon, les premiers dans
    /// l'ordre du deck quand plusieurs se valent.
    fn retrouver(&self, tour: &Tour, node: Node, acquis: Acquis, wanted: &Outcome) -> Vec<usize> {
        let mut ouverts = Map::default();
        let exploration = self.explorer(tour, node, acquis, Some(&mut ouverts)).expect("un tour déjà trouvé");
        let mut lancers = Vec::new();
        let voulu = (*wanted, exploration.fins[wanted]);
        assert!(self.descendre(tour, node, acquis, &mut ouverts, &voulu, &mut lancers), "une fin se retrouve");
        lancers
    }

    /// Ajoute à `lancers` ceux qui mènent de ce nœud à la fin voulue, s'il y en a. Un chemin
    /// qui la vaut passe par chaque nœud de sa meilleure façon, et n'y repasse pas.
    fn descendre(
        &self,
        tour: &Tour,
        mut node: Node,
        acquis: Acquis,
        ouverts: &mut Map<Node, Acquis>,
        voulu: &(Outcome, Acquis),
        lancers: &mut Vec<usize>,
    ) -> bool {
        self.simplifier(&mut node, tour.dernier);
        if (self.fin(tour, &node), acquis) == *voulu {
            return true;
        }
        if ouverts.get(&node) != Some(&acquis) {
            return false;
        }
        ouverts.remove(&node);
        for (i, cost) in self.a_essayer(&node, tour.ouvert) {
            let Lancer { next, degats, .. } = self.appliquer(&Tables, i, &node, cost, tour.odd, false);
            lancers.push(i);
            let acquis = (acquis.0 + degats, acquis.1.saturating_add(1));
            if self.descendre(tour, next, acquis, ouverts, voulu, lancers) {
                return true;
            }
            lancers.pop();
        }
        false
    }

    /// Rebuild one turn's cast sequence. Runs once per turn on the winning
    /// path, so it searches that turn again rather than sharing the cached one.
    fn turn_plan(&self, tour: &Tour, wanted: &Outcome) -> (Damage, Vec<Cast>, i16) {
        let depart = self.start_node(tour.ouvert);
        let lancers = self.retrouver(tour, depart, (Damage::ZERO, 0), wanted);
        let (node, damage, casts) = self.jouer(tour, depart, &lancers).expect("un tour trouvé se rejoue");
        (damage, casts, node.ap)
    }

    /// Oublie de ce nœud ce que la suite du tour ne lira pas : les lancers d'un sort qui ne
    /// peut plus partir, les poses sans durée, les départs sans relance, et au dernier tour
    /// ce qui ne servirait qu'au suivant. Vrai quand plus aucun sort ne peut partir.
    #[inline(always)]
    fn simplifier(&self, node: &mut Node, dernier: bool) -> bool {
        let reste = usize::try_from(node.ap).unwrap_or(0).min(self.fermes.len() - 1);
        let mut tous = FERME;
        for ((lances, ferme), au_plus) in node.used.iter_mut().zip(&self.fermes[reste]).zip(&self.au_plus) {
            *lances |= if *lances >= *au_plus { FERME } else { *ferme };
            tous &= *lances;
        }
        node.applied &= self.duration_mask;
        node.fired &= self.cooldown_mask;
        self.oublier_les_gardes(&mut node.res, dernier);
        if dernier {
            node.frais = Frais::default();
            node.carry = 0;
            node.applied = 0;
            node.arming = 0;
            node.main.oublier_la_suite();
        }
        tous == FERME
    }

    /// [`Self::issue`], ou rien au dernier tour : ce qu'il laisse ne sert plus.
    #[inline(always)]
    fn fin(&self, tour: &Tour, node: &Node) -> Outcome {
        if tour.dernier { Outcome::default() } else { self.issue(node) }
    }

    /// Ce qu'un tour arrêté à ce nœud laisse au suivant.
    #[inline(always)]
    fn issue(&self, node: &Node) -> Outcome {
        let mut res = node.res;
        if let Some(poker) = &self.poker {
            poker.oublier(&mut res);
        }
        Outcome {
            res,
            frais: node.frais,
            carry: node.carry,
            applied: node.applied & self.duration_mask,
            fired: node.fired & self.cooldown_mask,
            pending: node.pending,
            arming: node.arming,
            relances: node.relances,
            main: node.main.issue(),
        }
    }

    /// Le nœud où mène le lancer du sort `i`, qui peut partir et coûte `cost` :
    /// ses effets dans l'ordre, puis les états qui lui répondent.
    #[inline(always)]
    fn appliquer<M: Montants>(
        &self,
        montants: &M,
        i: usize,
        node: &Node,
        cost: u8,
        odd: bool,
        recording: bool,
    ) -> Lancer {
        let spell = &self.spells[i];
        let mut next = *node;
        next.ap -= i16::from(cost);
        next.used[i] = next.used[i].saturating_add(u8::from(!spell.rend_son_lancer));
        if spell.ferme_le_tour {
            next.used = [FERME; MAX_SPELLS];
        }
        next.fired |= 1 << i;
        if let Some(rang) = spell.suivi {
            next.relances.poser(rang, spell.cooldown);
        }
        let mut cast_damage = Damage::ZERO;
        // Les dommages de poussée, quand le joueur déclare que ses poussées
        // butent : lus sur l'état d'AVANT le lancer, comme le masque du jeu.
        let mut pousse = false;
        let poussees = montants.poussees(spell);
        if !poussees.is_empty() {
            for (critere, cases, rang) in poussees {
                if critere.as_ref().is_none_or(|c| c.tient(&node.res)) {
                    let pris = self.degats_de_poussee(&node.res, *cases, *rang);
                    montants.poussee(spell, pris);
                    cast_damage += pris.0;
                    pousse = true;
                }
            }
        }
        let mut notes = Vec::new();
        // Dire ce que le lancer EXIGEAIT rend lisible l'ordre choisi : sans
        // ça, un sort placé en deuxième position a l'air d'y être par hasard.
        if recording {
            if let Some(exigence) = spell.requires {
                notes.push(format!("exige {}", self.resources[exigence.res].label));
            }
            if spell.lines.iter().any(|l| l.jette == Some(Jet::Cible) && ligne_active(l, &node.res)) {
                notes.push(JETTE_UN_ENNEMI.to_string());
            }
        }
        // Ce que ce lancer déclenche chez d'AUTRES sorts. Compté dans
        // `cast_damage` parce que c'est bien ce tour-là qu'il tombe, mais
        // listé à part pour que la répartition par sort le rende à qui de
        // droit.
        let mut procs: Vec<(String, Damage)> = Vec::new();

        let repondre_aux_coups = |au_coup: &_, apres: bool, next: &mut Node, notes: &mut Vec<String>| {
            let reponses = spell.reponses.iter().filter(|r| r.apres_le_lancer == apres);
            self.repondre_aux_coups(montants, spell, reponses, au_coup, next, |r, monte, pa| {
                if recording && monte && self.gating_mask & (1 << r) != 0 {
                    notes.push(format!("pose {}", self.resources[r].label));
                }
                if recording && pa > 0 {
                    notes.push(format!("+{pa} PA"));
                }
            });
        };
        let mut au_coup = None;
        let mut gagne = false;
        for (k, eff) in spell.effects.iter().enumerate() {
            match eff {
                Eff::Damage => {
                    cast_damage += montants.lignes(self, spell, &next.res, odd);
                    if !spell.reponses.is_empty() {
                        let compteurs = next.res;
                        repondre_aux_coups(&compteurs, false, &mut next, &mut notes);
                        au_coup = Some(compteurs);
                    }
                }
                Eff::Gain { resource, amount, budget, requires, si_critique, si_bute, sur, a_la_suite, .. } => {
                    let precedent = gagne;
                    gagne &= *a_la_suite;
                    if montants.ferme(self, *resource)
                        || montants.sans_effet(k, *sur)
                        || (*si_bute && !montants.bute(pousse))
                        || (*a_la_suite && !precedent)
                    {
                        continue;
                    }
                    // Un gain de coup critique ne part que d'un lancer qui
                    // critique : au seuil de la règle, comme les
                    // valeurs critiques des effets.
                    if *si_critique
                        && taux_sous_les_etats(spell.crit_rate, spell.can_crit, &node.res, &self.resources).permille()
                            < dofus_ruleset::CRITICAL_EFFECT_THRESHOLD * 10
                    {
                        continue;
                    }
                    // La condition porte sur le GAIN, pas sur le lancer :
                    // Poussière frappe toujours mais ne téléporte que ce qui
                    // est déjà Téléfrag, donc n'en génère que s'il y en a un.
                    if !condition_met(requires, &next.res) {
                        if recording && !a_la_suite {
                            notes.push("sans génération".to_string());
                        }
                        continue;
                    }
                    let avant = next.res[*resource];
                    let Some(pa) = self.gagner(&mut next, eff, i) else {
                        let deja_monte = self.resources[*resource].gain_once_per_turn
                            && next.gain_proc & (1 << resource) != 0;
                        if recording && (budget.is_some() || deja_monte) {
                            notes.push("sans génération".to_string());
                        }
                        continue;
                    };
                    gagne = true;
                    montants.garder(self, *resource, *amount, &mut next, odd);
                    // Ce qui OUVRE les sorts suivants mérite d'être dit.
                    if recording
                        && self.gating_mask & (1 << resource) != 0
                        && next.res[*resource] > avant
                    {
                        notes.push(format!("pose {}", self.resources[*resource].label));
                    }
                    if recording && pa > 0 {
                        notes.push(format!("+{pa} PA"));
                    }
                }
                Eff::Consume {
                    resource,
                    amount,
                    requires,
                    sur,
                } => {
                    // Rien à retirer : rien n'y répond.
                    if next.res[*resource] == 0
                        || montants.sans_effet(k, *sur)
                        || !condition_met(requires, &next.res)
                    {
                        continue;
                    }
                    let avant = next.res[*resource];
                    next.res[*resource] = next.res[*resource].saturating_sub(*amount);
                    // Ce qui FERME les sorts suivants aussi.
                    if recording
                        && self.gating_mask & (1 << resource) != 0
                        && next.res[*resource] < avant
                    {
                        notes.push(format!("retire {}", self.resources[*resource].label));
                    }

                    // A consumption can bring a pending payload forward.
                    for (si, schedule) in self.schedules.iter().enumerate() {
                        if next.pending[si] == 0 {
                            continue;
                        }
                        for (source, reduce, immediate) in &schedule.acceleration {
                            if source != resource {
                                continue;
                            }
                            next.pending[si] = next.pending[si].saturating_sub(*reduce).max(1);
                            if next.pending[si] == 1 && *immediate {
                                cast_damage += montants.charge(self, si, odd);
                                next.pending[si] = 0;
                                if recording {
                                    notes.push("charge déclenchée".to_string());
                                }
                            }
                        }
                    }

                    // A state can answer the loss.
                    for (ti, trigger) in self.state_triggers.iter().enumerate() {
                        if trigger.kind != TriggerKind::Consumed(*resource)
                            || next.res[trigger.state] == 0
                            || !condition_met(&trigger.requires, &next.res)
                        {
                            continue;
                        }
                        if trigger.once_per_turn && next.state_proc & (1 << ti) != 0 {
                            continue;
                        }
                        let du_proc = montants.detente(self, trigger, &next.res, odd);
                        cast_damage += du_proc;
                        next.state_proc |= 1 << ti;
                        if recording {
                            notes.push(trigger.label.clone());
                            procs.push((trigger.source.clone(), du_proc));
                        }
                    }
                }
                Eff::StealAp { amount, requires } => {
                    // Le vol de PA n'aboutit pas : voir AP_THEFT_LANDS. On
                    // garde la trace du lancer, sans le PA.
                    if AP_THEFT_LANDS && condition_met(requires, &next.res) {
                        next.ap += i16::from(*amount);
                        if recording {
                            notes.push(format!("vole {amount} PA"));
                        }
                    }
                }
                Eff::CarryAp {
                    amount,
                    cap,
                    requires,
                } => {
                    if condition_met(requires, &next.res) {
                        next.carry = (next.carry + amount).min(*cap);
                        if recording {
                            notes.push(format!("reporte {amount} PA"));
                        }
                    }
                }
                Eff::Reset { resource, requires } => {
                    if condition_met(requires, &next.res) {
                        self.remettre(&mut next, *resource);
                    }
                }
                // Un seul cran : le chargement du fichier le vérifie. Rendu à
                // un, l'état repart pour toute sa durée, comme un gain.
                Eff::Toggle { resource } => {
                    next.res[*resource] = u8::from(next.res[*resource] == 0);
                    if next.res[*resource] == 1 {
                        next.applied |= 1 << resource;
                    }
                }
                // Plus rien ne part après lui : ses PA restants sont perdus.
                Eff::FinDuTour => {
                    next.ap = 0;
                    if recording {
                        notes.push("termine le tour".to_string());
                    }
                }
                Eff::JoueLaMain { .. } | Eff::JoueUneCouleur { .. } => {
                    let jeu = self.poker.as_ref().and_then(|p| match eff {
                        Eff::JoueUneCouleur { couleur, pioche } => {
                            p.jouer_la_couleur(&mut next.res, &mut next.main, *couleur, *pioche)
                        }
                        _ => p.jouer(&mut next.res, &mut next.main, matches!(eff, Eff::JoueLaMain { pleine: true })),
                    });
                    if recording {
                        notes.extend(jeu.map(|jeu| match jeu {
                            Jeu::Combinaison(id) => format!("joue {id}"),
                            Jeu::AuHasard => "joue une Main au hasard".to_string(),
                            Jeu::Rien if matches!(eff, Eff::JoueUneCouleur { .. }) => "joue sa couleur".to_string(),
                            Jeu::Rien => "joue sans combinaison".to_string(),
                        }));
                    }
                }
                Eff::Defausse => {
                    if let Some(p) = &self.poker {
                        p.defausser(&mut next.res);
                    }
                }
                Eff::ReprendLaTable { au_tour_suivant } => {
                    if *au_tour_suivant {
                        next.main.revient = true;
                    } else if let Some(p) = &self.poker {
                        p.reprendre(&mut next.res, &mut next.main);
                    }
                }
                // Les lancers par tour, eux, restent comptés.
                Eff::Relances { rangs, requires, .. } => {
                    if condition_met(requires, &next.res) {
                        let avant = next.relances;
                        for &(rang, attente) in rangs {
                            let reste = match attente {
                                Attente::Fixee(tours) => tours,
                                Attente::Avancee(tours) => avant.de(rang).saturating_sub(tours),
                            };
                            next.relances.poser(rang, reste);
                        }
                        if recording && next.relances != avant {
                            notes.push("change des relances".to_string());
                        }
                    }
                }
                // Aucun état ni aucune charge n'écoute ces compteurs, le
                // chargement du fichier le vérifie : un simple retrait.
                Eff::ConsumeAcross {
                    resources, amount, ..
                } => {
                    let mut reste = *amount;
                    for &r in resources {
                        let pris = next.res[r].min(reste);
                        next.res[r] -= pris;
                        reste -= pris;
                    }
                }
                Eff::Schedule { index, requires } => {
                    // La condition se lit sur l'état AU MOMENT DU LANCER.
                    // Non remplie, rien n'est armé : le sort se réduit à sa
                    // ligne immédiate, ce qui est exactement ce qui se passe
                    // en jeu quand la cible ne porte pas l'état attendu.
                    // Une charge dont la condition se lit en fin de tour
                    // s'arme toujours ICI : c'est `advance` qui tranchera,
                    // sur l'etat final, si elle tient.
                    if self.schedules[*index].requires_at_turn_end.is_some() {
                        if !montants.arme(self, *index) {
                            continue;
                        }
                        next.arming |= 1 << index;
                        if recording {
                            notes.push("glyphe posée en fin de tour".to_string());
                        }
                        continue;
                    }
                    let armable = requires.is_none_or(|e| e.tient(&next.res));
                    gagne = armable;
                    if armable && !montants.arme(self, *index) {
                        continue;
                    }
                    let delay = self.schedules[*index].delay;
                    if armable {
                        next.pending[*index] = delay + 1;
                    }
                    if recording {
                        let note = match delay {
                            _ if !armable => "sans effet différé".to_string(),
                            1 => "retardé d'un tour".to_string(),
                            d => format!("retardé de {d} tours"),
                        };
                        if !notes.contains(&note) {
                            notes.push(note);
                        }
                    }
                }
            }
        }

        if let Some(au_coup) = au_coup {
            repondre_aux_coups(&au_coup, true, &mut next, &mut notes);
        }

        // Les marques qui répondent au sort lui-même, une fois tous ses
        // effets résolus. L'Enutrof pose Éboulement, puis chaque sort qui
        // tente un retrait de Portée fait répondre la marque et lui coûte
        // une charge ; à zéro la marque disparaît. Après les effets, et non
        // avant : un sort qui poserait la marque et porterait l'étiquette ne
        // doit pas se déclencher sur lui-même au tour de sa pose.
        if spell.tags != 0 {
            for (ti, trigger) in self.state_triggers.iter().enumerate() {
                let TriggerKind::Tagged(bit) = trigger.kind else {
                    continue;
                };
                if spell.tags & bit == 0
                    || next.res[trigger.state] == 0
                    || !montants.repond(spell, trigger, &next.res)
                {
                    continue;
                }
                if trigger.once_per_turn && next.state_proc & (1 << ti) != 0 {
                    continue;
                }
                let du_proc = montants.detente(self, trigger, &next.res, odd);
                cast_damage += du_proc;
                next.state_proc |= 1 << ti;
                next.res[trigger.state] =
                    next.res[trigger.state].saturating_sub(trigger.spends);
                if recording {
                    notes.push(trigger.label.clone());
                    procs.push((trigger.source.clone(), du_proc));
                }
            }
        }

        // Après les effets, comme les marques, pour la même raison d'ordre.
        if pousse {
            cast_damage += self.repondre(TriggerKind::Poussee, montants, &mut next, odd, |trigger, du_proc| {
                if recording {
                    notes.push(trigger.label.clone());
                    procs.push((trigger.source.clone(), du_proc));
                }
            });
        }

        Lancer {
            next,
            degats: cast_damage,
            notes,
            procs,
        }
    }

    /// Fait ce gain, dont la condition tient : les PA qu'il rend, ou rien s'il n'a pas lieu.
    /// Ces PA sont ceux du sort `a_qui`.
    #[inline(always)]
    fn gagner(&self, node: &mut Node, gain: &Eff, a_qui: usize) -> Option<u8> {
        let Eff::Gain { resource, amount, ap_bonus, budget, at_cap, jusqu_a, .. } = gain else { return None };
        let r = &self.resources[*resource];
        let avant = node.res[*resource];
        let deja_pris = node.ap_bonus_claimed & (1 << a_qui) != 0;
        let a_rendre = ap_bonus.filter(|(_, une_fois)| !une_fois || !deja_pris).map(|(pa, _)| pa);
        // Au plafond, un gain dont les PA sont déjà pris ne prend rien au budget.
        let pour_rien = budget.is_some() && ap_bonus.is_some() && a_rendre.is_none();
        // Un compteur plafonné à un gain par tour l'est pour tous les sorts qui le montent.
        let deja_monte = r.gain_once_per_turn && node.gain_proc & (1 << resource) != 0;
        if (avant >= r.max && (*at_cap == AtCap::Skip || pour_rien))
            || budget.is_some_and(|b| node.budget_used[b] >= self.budget_limits[b])
            || deja_monte
        {
            return None;
        }
        let monte = if *jusqu_a {
            avant.max(*amount)
        } else {
            avant.saturating_add(self.piochees(*resource, *amount, &node.res))
        };
        self.monter(node, *resource, monte, *amount);
        // Sans limite, compter séparerait des états qui se valent.
        if let Some(b) = budget.filter(|b| self.budget_limits[*b] < u8::MAX) {
            node.budget_used[b] += 1;
        }
        if let Some(pa) = a_rendre {
            node.ap += i16::from(pa);
            node.ap_bonus_claimed |= 1 << a_qui;
        }
        Some(a_rendre.unwrap_or(0))
    }

    /// Porte ce compteur à `valeur`, bornée à son maximum, par un gain de `amount`.
    #[inline(always)]
    fn monter(&self, node: &mut Node, compteur: usize, valeur: u8, amount: u8) {
        let r = &self.resources[compteur];
        node.res[compteur] = valeur.min(r.max);
        node.applied |= 1 << compteur;
        if let Some(rang) = r.cumuls {
            let poses = node.frais.de(rang).saturating_add(amount);
            node.frais.poser(rang, poses.min(r.max));
        }
        if r.gain_once_per_turn {
            node.gain_proc |= 1 << compteur;
        }
    }

    /// Rend ce compteur à sa valeur de départ.
    #[inline(always)]
    fn remettre(&self, node: &mut Node, compteur: usize) {
        let r = &self.resources[compteur];
        node.res[compteur] = r.default;
        node.state_proc &= !r.remontees;
        if let Some(rang) = r.cumuls {
            node.frais.poser(rang, 0);
        }
    }

    /// Ce que répondent à ce lancer les états du porteur, ligne par ligne. `au_coup` : les
    /// compteurs quand il a frappé ; `dire` reçoit chaque gain : son compteur, s'il a monté, et
    /// les PA rendus.
    fn repondre_aux_coups<'a, M: Montants>(
        &self,
        montants: &M,
        spell: &Spell,
        reponses: impl Iterator<Item = &'a Reponse>,
        au_coup: &[u8; MAX_RESOURCES],
        next: &mut Node,
        mut dire: impl FnMut(usize, bool, u8),
    ) {
        for r in reponses {
            let rang = || montants.rang(spell, r.ligne, r.de_pres);
            if next.res[r.etat] == 0 || !rang().is_some_and(|k| spell.lines[r.ligne].frappe(k, au_coup)) {
                continue;
            }
            let mut gagne = false;
            for e in &r.effets {
                match e {
                    Eff::Gain { resource, requires, a_la_suite, .. } => {
                        let precedent = gagne;
                        gagne &= *a_la_suite;
                        if (*a_la_suite && !precedent)
                            || montants.ferme(self, *resource)
                            || !condition_met(requires, &next.res)
                        {
                            continue;
                        }
                        let avant = next.res[*resource];
                        if let Some(pa) = self.gagner(next, e, r.poseur) {
                            gagne = true;
                            dire(*resource, next.res[*resource] > avant, pa);
                        }
                    }
                    Eff::Consume { resource, amount, requires, .. } if condition_met(requires, &next.res) => {
                        next.res[*resource] = next.res[*resource].saturating_sub(*amount);
                    }
                    Eff::Reset { resource, requires } if condition_met(requires, &next.res) => {
                        self.remettre(next, *resource);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Les états qui répondent aux dommages que `cause` vient de faire au porteur : la
    /// Flibuste du Steamer ou la Noa du Forgelance à une poussée, la Concentration de
    /// Chakra du Sram à un piège. `dire` reçoit chaque détente qui part.
    #[inline(always)]
    fn repondre<M: Montants>(
        &self,
        cause: TriggerKind,
        montants: &M,
        next: &mut Node,
        odd: bool,
        mut dire: impl FnMut(&StateTrigger, Damage),
    ) -> Damage {
        let mut degats = Damage::ZERO;
        for (ti, trigger) in self.state_triggers.iter().enumerate() {
            if trigger.kind != cause
                || next.res[trigger.state] == 0
                || !condition_met(&trigger.requires, &next.res)
            {
                continue;
            }
            if trigger.once_per_turn && next.state_proc & (1 << ti) != 0 {
                continue;
            }
            let du_proc = montants.detente(self, trigger, &next.res, odd);
            degats += du_proc;
            next.state_proc |= 1 << ti;
            next.res[trigger.state] = next.res[trigger.state].saturating_sub(trigger.spends);
            if trigger.gains > 0 {
                let monte = next.res[trigger.state].saturating_add(trigger.gains);
                next.res[trigger.state] = monte.min(self.resources[trigger.state].max);
                next.applied |= 1 << trigger.state;
                montants.garder(self, trigger.state, trigger.gains, next, odd);
            }
            dire(trigger, du_proc);
        }
        degats
    }

    // -- across turns -------------------------------------------------------

    fn advance(&self, previous: &State, outcome: &Outcome) -> State {
        let mut s = State {
            res: outcome.res,
            timer: previous.timer,
            cooldown: previous.cooldown,
            carry: outcome.carry,
            pending: outcome.pending,
            expiring: 0,
            jouees: Jouees::default(),
        };
        // Les etats que l'expiration d'un autre pose, poses apres la boucle :
        // la cible peut etre plus bas dans la liste, et la boucle lui
        // retirerait aussitot le tour qu'on vient de lui donner. Un cran par
        // etat qui expire : deux poupees qui partent au meme tour en posent
        // deux.
        let mut suites = [0u8; MAX_RESOURCES];
        // Les sorts dont la fin d'un etat remet la relance, remis une fois les
        // relances du tour posees.
        let mut relances_remises: u32 = 0;
        for (i, r) in self.resources.iter().enumerate() {
            let Some((turns, on_expire)) = r.duration else {
                continue;
            };
            if let Some(rang) = r.cumuls {
                let avant = ages(r.max, previous.res[i], previous.timer[i]);
                let mut apres = vieillir(turns, avant, outcome.res[i], outcome.frais.de(rang));
                // Un poison frappe une dernière fois avant de partir, comme plus bas.
                if self.ticking & (1 << i) == 0 {
                    apres[0] = 0;
                }
                s.res[i] = apres.iter().sum();
                s.timer[i] = minuteur(r.max, &apres);
                s.expiring |= Masque::from(apres[0] > 0) << i;
                continue;
            }
            let expire = if outcome.applied & (1 << i) != 0 {
                // Une durée de zéro veut dire « le tour de la pose, et lui
                // seul » : l'état sert aux lancers qui suivent dans le même
                // tour, puis disparaît avant le suivant (Coupe-gorge, Volcan).
                //
                // `turns: 1` ne dit pas cela : les durées se décomptent en fin
                // de tour, et un état posé au tour N avec `turns: 1` vit encore
                // tout le tour N+1 (voir `DurationDef::turns`).
                if turns == 0 {
                    true
                } else {
                    s.timer[i] = turns;
                    false
                }
            } else if s.timer[i] > 0 {
                s.timer[i] -= 1;
                s.timer[i] == 0
            } else {
                false
            };
            if !expire {
                continue;
            }
            if let Some(t) = r.puis.filter(|_| r.puis_sous.is_none_or(|c| outcome.res[c] > 0)) {
                if s.res[i] > 0 {
                    suites[t] = suites[t].saturating_add(1);
                }
            }
            // Un état encore là qui s'achève : ses sorts reviennent. Retiré
            // avant son terme par un lancer, il ne remet plus rien.
            if s.res[i] > 0 {
                relances_remises |= r.relances_a_l_expiration;
            }
            // ⚠️ UN POISON POSE POUR d TOURS FRAPPE d FOIS. Le jeu decompte les
            // durees au debut du tour du lanceur, APRES le tour de la cible :
            // le poison pose au tour N tique encore au tour de la cible qui
            // suit le tour N+d-1, puis part. Ce moteur compte ce tick au debut
            // du tour N+d ; l'etat reste donc la pour lui, et `turn_start` le
            // retire aussitot apres, avant tout lancer.
            if self.ticking & (1 << i) != 0 && s.res[i] > 0 {
                s.expiring |= 1 << i;
            } else {
                s.res[i] = match on_expire {
                    OnExpire::ResetToDefault => r.default,
                    OnExpire::DecrementOne => s.res[i].saturating_sub(1),
                };
            }
        }
        for (t, n) in suites.into_iter().enumerate().filter(|(_, n)| *n > 0) {
            let r = &self.resources[t];
            s.res[t] = s.res[t].saturating_add(n).min(r.max);
            // Pose pour le tour qui s'ouvre : il vit ce tour-la et ceux que
            // sa propre duree ajoute.
            if let Some((turns, _)) = r.duration {
                s.timer[t] = turns + 1;
            }
        }
        // Les compteurs qui glissent : ce que le tour a posé passe dans le
        // compteur du tour d'avant, et ainsi de suite. Tout se lit sur l'état
        // de FIN de tour, pour que la chaîne se décale d'un seul cran. Un
        // compteur qui glisse sans que rien ne glisse en lui repart de zéro.
        //
        // Le bout de la chaîne perd sa valeur : ce sont des cumuls arrivés à
        // leur terme, qui quittent aussi le total qui les porte.
        for (i, r) in self.resources.iter().enumerate() {
            if let Some(t) = r.vide {
                s.res[t] = s.res[t].saturating_sub(outcome.res[i]);
            }
        }
        for (i, r) in self.resources.iter().enumerate() {
            if let Some(t) = r.glisse_vers {
                s.res[t] = outcome.res[i];
            }
        }
        for (i, r) in self.resources.iter().enumerate() {
            if r.glisse_vers.is_some() && self.glissement_cibles & (1 << i) == 0 {
                s.res[i] = r.default;
            }
        }
        for (i, spell) in self.spells.iter().enumerate() {
            // `cooldown` est l'intervalle entre deux lancers (`minCastInterval`) :
            // lancé au tour 3 avec un intervalle de 3, le sort revient au tour 6. Un
            // mode lancé met en relance tous les modes du sort.
            let attente = match spell.suivi {
                Some(rang) => outcome.relances.de(rang),
                None if outcome.fired & spell.groupe != 0 => spell.cooldown,
                None => previous.cooldown[i],
            };
            s.cooldown[i] = attente.saturating_sub(1);
            // La fin d'un état remet la relance au tour qui s'ouvre, même
            // d'un sort lancé dans ce tour-ci.
            if relances_remises & (1 << i) != 0 {
                s.cooldown[i] = 0;
            }
        }
        for i in 0..self.schedules.len() {
            s.pending[i] = self.attente(outcome, i);
        }
        // Acquis en fin de tour, donc absent au tour un.
        for (i, resource) in self.resources.iter().enumerate() {
            if resource.gain_at_turn_end > 0 {
                s.res[i] = (s.res[i] + resource.gain_at_turn_end).min(resource.max);
            }
            if let Some(source) = resource.copie {
                let copiee = outcome.res[source].min(resource.max);
                match resource.duration {
                    None => s.res[i] = copiee,
                    // Posée pour le tour qui s'ouvre, comme plus haut.
                    Some((turns, _)) if copiee > 0 => (s.res[i], s.timer[i]) = (copiee, turns + 1),
                    Some(_) => {}
                }
            }
        }
        if let Some(poker) = &self.poker {
            s.jouees = poker.tour_suivant(&previous.jouees, &outcome.main, &mut s.res);
        }
        self.vieillir_les_gardes(previous, outcome, &mut s);
        s
    }

    /// Combien de débuts de tour une charge attend encore, ce tour fini : à un, elle
    /// part au prochain ; à zéro, rien n'attend.
    ///
    /// La condition d'une charge armée se lit sur l'état FINAL, après tout ce que le
    /// tour a consommé et réappliqué : un Gousset qui mange son propre Téléfrag ne
    /// pose rien, sauf si un lancer ultérieur en a remis un.
    fn attente(&self, outcome: &Outcome, i: usize) -> u8 {
        let armee = outcome.arming & (1 << i) != 0
            && self.schedules[i].requires_at_turn_end.is_some_and(|e| e.tient(&outcome.res));
        match outcome.pending[i] {
            _ if armee => 1,
            0 => 0,
            n => (n - 1).max(1),
        }
    }

    /// Whether `a` is at least as good as `b` for every turn that follows.
    ///
    /// Conservative on purpose: equality is demanded wherever the order is not
    /// obvious. Getting this wrong does not crash anything, it silently returns a
    /// suboptimal rotation, so it only claims what it can justify.
    fn state_dominates(&self, a: &Outcome, b: &Outcome) -> bool {
        // Starting a cooldown is never better, so `a` may have started a subset.
        if a.fired & !b.fired != 0 {
            return false;
        }
        // Attendre moins un sort n'est jamais pire.
        let plus_tot = |rang| a.relances.de(rang) <= b.relances.de(rang);
        if a.relances != b.relances && !(0..MAX_RELANCES).all(plus_tot) {
            return false;
        }
        // A payload due at the next turn beats having none. Any other one keeps its
        // spell from being cast again until it lands.
        let attentes = |i| (self.attente(a, i), self.attente(b, i));
        if !(0..self.schedules.len()).map(attentes).all(|(x, y)| x == y || (x, y) == (1, 0)) {
            return false;
        }
        if a.carry < b.carry {
            return false;
        }
        if self.poker.as_ref().is_some_and(|p| !p.domine(&a.main, &b.main)) {
            return false;
        }
        self.resources.iter().enumerate().all(|(i, r)| {
            let bit = 1 << i;
            let (x, y) = (a.res[i], b.res[i]);
            let (chez_a, chez_b) = (a.applied & bit != 0, b.applied & bit != 0);
            // As many stacks, and as many of them new: none leaves earlier than in `b`.
            if let Some(rang) = r.cumuls {
                let (m, n) = (a.frais.de(rang), b.frais.de(rang));
                return match r.monotone {
                    Monotone::Increasing => x >= y && m >= n,
                    Monotone::Decreasing => x <= y && m <= n,
                    Monotone::None => x == y && m == n,
                };
            }
            // Refreshing a duration is never worse for a counter one wants more of,
            // and a duration means nothing at the default.
            match r.monotone {
                Monotone::Increasing => x >= y && (chez_a || !chez_b || y <= r.default),
                Monotone::Decreasing => x <= y,
                Monotone::None => x == y && (chez_a == chez_b || x == r.default),
            }
        }) && self.gardent_autant(a, b)
    }

    pub fn stats(&self) -> Stats {
        self.stats.snapshot()
    }

    /// Spells the search skipped, and what made each one pointless.
    pub fn pruned(&self) -> &[(String, String)] {
        &self.pruned
    }

    /// Résout, ou rend `None` si [`ARRET`] a été demandé en cours de route.
    ///
    /// C'est ce que l'application appelle : elle a un bouton pour interrompre.
    /// Le CLI et les tests passent par [`Self::solve`], qui ne s'interrompt
    /// pas et ne peut donc pas rendre `None`.
    pub fn solve_annulable(&self) -> Option<Solution> {
        self.resoudre(true)
    }

    /// Une recherche qui renonce au-delà de ce travail : un par lancer essayé, et
    /// [`Self::ARRIVEE`] par état atteint d'un tour à l'autre. Sous ce budget,
    /// [`Self::solve_annulable`] rend la rotation exacte, au-delà elle rend `None`
    /// comme pour un arrêt, et [`ARRET`] dit lequel des deux. Rien ne fait varier
    /// ce compte d'une machine à l'autre : la même demande aboutit ou renonce
    /// partout.
    pub fn sous_budget(self, travail: u64) -> Self {
        self.budget.store(travail, std::sync::atomic::Ordering::Relaxed);
        self
    }

    /// Ce que coûte un état atteint, en lancers essayés.
    const ARRIVEE: u64 = 8;

    /// Retire le budget, pour ce qui se calcule après la recherche.
    pub fn sans_budget(&self) {
        self.budget.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    }

    fn hors_budget(&self) -> bool {
        self.travail() > self.budget.load(Ordering::Relaxed)
    }

    fn travail(&self) -> u64 {
        let fait = self.stats();
        fait.nodes + Self::ARRIVEE * fait.reached
    }

    /// Un arrêt demandé, ou le budget dépassé.
    fn interrompre(&self, annulable: bool) -> bool {
        (annulable && ARRET.demande()) || self.hors_budget()
    }

    pub fn solve(&self) -> Solution {
        // `false` : aucun arrêt n'est lu sur ce chemin, donc `None` est
        // impossible et ce déballage ne peut pas tomber.
        self.resoudre(false)
            .expect("une résolution non annulable rend toujours un résultat")
    }

    /// Une bonne rotation, vite, quand la meilleure coûterait trop : la recherche garde
    /// d'autant plus d'états que ce travail le permet, compté comme
    /// [`Self::sous_budget`]. `None` comme [`Self::solve_annulable`].
    pub fn solve_approchee(&self, travail: u64) -> Option<Solution> {
        self.suivre(Self::NOEUDS, |depart| self.approcher(depart, true, travail))
    }

    fn resoudre(&self, annulable: bool) -> Option<Solution> {
        self.suivre(TOUS, |depart| self.derouler(0, depart, annulable, true))
    }

    /// La rotation que cette recherche trouve depuis le début du combat.
    fn suivre(
        &self,
        noeuds: usize,
        recherche: impl FnOnce(Vec<vagues::Depart>) -> Option<vagues::Chemin>,
    ) -> Option<Solution> {
        ARRET.oublier();
        AVANCEMENT.demarre(u32::from(self.scenario.horizon));
        let chemin = recherche(vec![(self.initial_state(), Damage::ZERO, 0)]);
        AVANCEMENT.termine();
        let chemin = chemin?;
        Some(Solution {
            total: chemin.total,
            turns: self.raconter(0, &chemin.tours, noeuds),
            inter_turn_states: chemin.etats(),
        })
    }

    /// Les tours d'un chemin, à partir du tour `depuis` : leurs lancers se retrouvent une
    /// fois par tour, sur le chemin gagnant seulement. `noeuds` : ceux qu'a ouverts la
    /// recherche.
    fn raconter(&self, depuis: u8, tours: &[(State, Outcome)], noeuds: usize) -> Vec<TurnPlan> {
        self.raconter_chacun(tours.len(), |i| {
            let turn = depuis + i as u8;
            let (state, issue) = &tours[i];
            let dernier = turn + 1 == self.scenario.horizon;
            let tour = Tour { ouvert: state, odd: self.turn_is_odd(turn), dernier, noeuds, abandon: None };
            self.raconter_le_tour(turn + 1, &tour, issue)
        })
    }

    /// Retrouver un tour garde tous ses nœuds en mémoire : quatre à la fois, pas plus.
    fn raconter_chacun(&self, combien: usize, un: impl Fn(usize) -> TurnPlan + Sync) -> Vec<TurnPlan> {
        partager(combien, self.fils().min(4), |i, _| Some(un(i))).unwrap_or_default()
    }

    /// Le tour qui part de cet état, encore fermé, et finit ainsi.
    fn raconter_le_tour(&self, turn: u8, tour: &Tour, issue: &Outcome) -> TurnPlan {
        let (state, odd) = (tour.ouvert, tour.odd);
        let (opening_damage, opened) = self.turn_start(state, odd);
        let (damage, casts, ap_left) = self.turn_plan(&Tour { ouvert: &opened, ..*tour }, issue);
        TurnPlan {
            turn,
            odd,
            opening_damage,
            opening_sources: self.turn_start_sources(state, odd),
            opening: self.turn_start_notes(state, odd),
            damage,
            casts,
            ap_left,
        }
    }

    /// Rejoue une rotation donnée, tour par tour : les lancers de chaque tour
    /// dans l'ordre, nommés comme la rotation les nomme (le mode entre
    /// parenthèses) ou par l'identifiant du sort, qui désigne alors son propre
    /// mode.
    ///
    /// Le chemin des conseils par tour : ce qu'un sort écarté vaudrait à un
    /// instant se lit en rejouant la rotation avec lui. Les règles sont celles
    /// de la recherche, lancer par lancer ; un lancer qui ne peut pas partir à
    /// son tour (PA, relance, lancers par tour, condition) arrête tout et se
    /// nomme.
    pub fn replay(&self, tours: &[Vec<String>]) -> Result<Solution, String> {
        self.rejeu_et_etat(tours).map(|(solution, _)| solution)
    }

    /// Les lancers d'un tour, nommés comme la rotation les nomme ou par
    /// l'identifiant du sort.
    fn indices(&self, t: usize, lancers: &[String]) -> Result<Vec<usize>, String> {
        lancers
            .iter()
            .enumerate()
            .map(|(k, nom)| {
                self.spells
                    .iter()
                    .position(|s| &s.name == nom)
                    .or_else(|| self.spells.iter().position(|s| &s.id == nom))
                    .ok_or_else(|| format!("tour {}, lancer {} : « {nom} » n'est pas dans le deck", t + 1, k + 1))
            })
            .collect()
    }

    /// Un tour rejoué jusqu'au dernier lancer imposé : où il mène, ses dégâts et ses lancers.
    fn rejouer_le_tour(
        &self,
        t: usize,
        lancers: &[String],
        opened: &State,
        odd: bool,
    ) -> Result<(Node, Damage, Vec<Cast>), String> {
        let tour = Tour { ouvert: opened, odd, dernier: false, noeuds: TOUS, abandon: None };
        self.jouer(&tour, self.start_node(opened), &self.indices(t, lancers)?)
            .map_err(|rang| ne_peut_pas_partir(t, rang, lancers))
    }

    /// Le rejeu, et l'état du combat au début du tour qui suit.
    fn rejeu_et_etat(&self, tours: &[Vec<String>]) -> Result<(Solution, State), String> {
        let mut state = self.initial_state();
        let mut turns = Vec::new();
        let mut total = Damage::ZERO;
        for (t, lancers) in tours.iter().enumerate() {
            let turn = u8::try_from(t).map_err(|_| "trop de tours à rejouer".to_string())?;
            let odd = self.turn_is_odd(turn);
            let (opening_damage, opened) = self.turn_start(&state, odd);
            let opening = self.turn_start_notes(&state, odd);
            let opening_sources = self.turn_start_sources(&state, odd);
            let (node, damage, casts) = self.rejouer_le_tour(t, lancers, &opened, odd)?;
            total += opening_damage + damage;
            turns.push(TurnPlan {
                turn: turn + 1,
                odd,
                opening_damage,
                opening_sources,
                opening,
                damage,
                casts,
                ap_left: node.ap,
            });
            state = self.advance(&opened, &self.issue(&node));
        }
        let solution = Solution {
            total,
            turns,
            inter_turn_states: 0,
        };
        Ok((solution, state))
    }

    /// Les compteurs à l'instant d'une reprise, par l'identifiant de leur
    /// règle : les tours passés rejoués, puis les lancers déjà faits du tour en
    /// cours. Ce que le joueur voit avant de les corriger.
    pub fn compteurs_a_la_reprise(&self, passes: &[Vec<String>], ce_tour: &[String]) -> Result<Vec<(String, u8)>, String> {
        let (_, state) = self.rejeu_et_etat(passes)?;
        let turn = u8::try_from(passes.len()).map_err(|_| "trop de tours à rejouer".to_string())?;
        let odd = self.turn_is_odd(turn);
        let (_, opened) = self.turn_start(&state, odd);
        let (node, ..) = self.rejouer_le_tour(passes.len(), ce_tour, &opened, odd)?;
        Ok(self.resources.iter().zip(node.res).map(|(r, v)| (r.label.clone(), v)).collect())
    }

    /// Reprend un combat qui a dévié : les tours passés rejoués tels qu'ils
    /// ont été joués, le tour en cours repris après ses lancers déjà faits,
    /// moins les PA perdus et avec les compteurs que le joueur corrige (la
    /// Lance retirée), puis la meilleure suite jusqu'à l'horizon.
    pub fn reprendre(
        &self,
        passes: &[Vec<String>],
        ce_tour: &[String],
        pa_en_moins: i16,
        compteurs: &[(String, u8)],
    ) -> Result<Solution, String> {
        let (mut solution, state) = self.rejeu_et_etat(passes)?;
        let turn = u8::try_from(passes.len()).map_err(|_| "trop de tours à rejouer".to_string())?;
        if turn >= self.scenario.horizon {
            return Err(format!("le combat a déjà joué ses {} tours", self.scenario.horizon));
        }
        let compteurs = compteurs
            .iter()
            .map(|(id, v)| {
                self.resources
                    .iter()
                    .position(|r| &r.label == id)
                    .map(|i| (i, *v))
                    .ok_or_else(|| format!("« {id} » n'est pas un compteur de la classe"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let odd = self.turn_is_odd(turn);
        let (opening_damage, opened) = self.turn_start(&state, odd);
        let opening = self.turn_start_notes(&state, odd);
        let opening_sources = self.turn_start_sources(&state, odd);
        let (mut node, mut damage, mut casts) = self.rejouer_le_tour(passes.len(), ce_tour, &opened, odd)?;
        node.ap = (node.ap - pa_en_moins).max(0);
        for (r, v) in compteurs {
            node.res[r] = v;
        }
        let tour = Tour { ouvert: &opened, odd, dernier: false, noeuds: TOUS, abandon: None };
        let faits = (damage, u8::try_from(casts.len()).unwrap_or(u8::MAX));
        let (issues, _) = self.retenir(self.explorer(&tour, node, faits, None).expect("rien ne l'abandonne"));
        let departs = issues
            .iter()
            .map(|(damage, issue, lancers)| (self.advance(&opened, issue), *damage, u16::from(*lancers)))
            .collect();
        let suite = self
            .derouler(turn + 1, departs, false, false)
            .expect("une suite non annulable rend toujours un résultat");
        let lancers = self.retrouver(&tour, node, faits, &issues[suite.depart].1);
        let (node, encore, suivants) = self.jouer(&tour, node, &lancers).expect("un tour trouvé se rejoue");
        damage += encore;
        casts.extend(suivants);
        solution.total += opening_damage + damage;
        solution.turns.push(TurnPlan {
            turn: turn + 1,
            odd,
            opening_damage,
            opening_sources,
            opening,
            damage,
            casts,
            ap_left: node.ap,
        });
        let ensuite = self.raconter(turn + 1, &suite.tours, TOUS);
        for tour in &ensuite {
            solution.total += tour.opening_damage + tour.damage;
        }
        solution.turns.extend(ensuite);
        solution.inter_turn_states = suite.etats();
        Ok(solution)
    }

    /// Ce que chaque sort du deck vaudrait à la place d'un lancer d'une
    /// rotation donnée : la rotation rejouée jusqu'à lui, puis ce sort à sa
    /// place. Rendus du plus fort au plus faible, ceux qui ne peuvent pas
    /// partir à cet instant écartés.
    ///
    /// La valeur est celle du LANCER, à cet instant : un sort qui prépare les
    /// suivants (une Puissance) y vaut ce qu'il frappe lui-même, et la suite
    /// de la rotation n'est pas rejouée.
    pub fn remplacants(&self, tours: &[Vec<String>], tour: usize, lancer: usize) -> Result<Vec<Cast>, String> {
        let courant = tours.get(tour).ok_or_else(|| format!("la rotation n'a pas de tour {}", tour + 1))?;
        if lancer >= courant.len() {
            return Err(format!("le tour {} n'a pas de lancer {}", tour + 1, lancer + 1));
        }
        let mut prefixe: Vec<Vec<String>> = tours[..tour].to_vec();
        prefixe.push(courant[..lancer].to_vec());
        let mut vus = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for s in self.spells.iter().filter(|s| !s.ferme_le_tour) {
            if !vus.insert(s.name.clone()) {
                continue;
            }
            let mut script = prefixe.clone();
            if let Some(dernier) = script.last_mut() {
                dernier.push(s.name.clone());
            }
            if let Ok(rejeu) = self.replay(&script) {
                if let Some(c) = rejeu.turns.last().and_then(|t| t.casts.last()) {
                    out.push(c.clone());
                }
            }
        }
        out.sort_by(|a, b| b.damage.cmp(&a.damage).then_with(|| a.spell.cmp(&b.spell)));
        Ok(out)
    }
}

fn ne_peut_pas_partir(t: usize, k: usize, lancers: &[String]) -> String {
    format!(
        "tour {}, lancer {} : « {} » ne peut pas partir à cet instant (PA, relance, lancers par tour ou condition)",
        t + 1,
        k + 1,
        lancers.get(k).map_or("?", String::as_str)
    )
}

/// Un tour à jouer : l'état où il s'est ouvert, sa parité, et si le combat finit avec lui.
struct Tour<'a> {
    ouvert: &'a State,
    odd: bool,
    dernier: bool,
    /// Ceux qui s'ouvrent au plus à chaque niveau de PA : [`TOUS`], sauf dans une recherche
    /// approchée.
    noeuds: usize,
    /// Sa recherche s'abandonne-t-elle en route, et comment : voir [`Engine::interrompre`].
    abandon: Option<bool>,
}

const TOUS: usize = usize::MAX;

/// Les dégâts et les lancers qui ont mené quelque part dans un tour.
type Acquis = (Damage, u8);

/// Ce qu'un tour peut faire.
#[derive(Default)]
struct Exploration {
    /// Chaque fin, par sa meilleure façon d'y arriver.
    fins: Map<Outcome, Acquis>,
    /// Les lancers essayés, et ceux qui menaient où l'on savait déjà aller aussi bien.
    visites: u64,
    revus: u64,
    /// Ceux que le moteur a déjà comptés.
    comptes: u64,
}

/// Garde cette façon d'arriver là si c'est la meilleure connue.
fn garder<K: std::hash::Hash + Eq>(connues: &mut Map<K, Acquis>, ou: K, acquis: Acquis) -> bool {
    match connues.entry(ou) {
        std::collections::hash_map::Entry::Vacant(place) => {
            place.insert(acquis);
            true
        }
        std::collections::hash_map::Entry::Occupied(mut place) => {
            let mieux = bat(acquis, *place.get());
            if mieux {
                place.insert(acquis);
            }
            mieux
        }
    }
}

/// [`garder`], parmi les nœuds de ce niveau.
fn noter(niveaux: &mut Vec<Map<Node, Acquis>>, niveau: usize, node: Node, acquis: Acquis) -> bool {
    if niveaux.len() <= niveau {
        niveaux.resize_with(niveau + 1, Map::default);
    }
    garder(&mut niveaux[niveau], node, acquis)
}

/// Garde tant d'éléments d'une liste triée : une moitié au seul mérite, l'autre partagée entre
/// les groupes.
fn repartir<T, G: std::hash::Hash + Eq>(tries: &mut Vec<T>, combien: usize, groupe: impl Fn(&T) -> G) {
    let groupes: Map<G, ()> = tries.iter().map(|e| (groupe(e), ())).collect();
    let chacun = combien.div_ceil(groupes.len().max(1));
    let mut premiers = combien / 2;
    let mut gardes: Map<G, usize> = Map::default();
    tries.retain(|e| {
        let deja = gardes.entry(groupe(e)).or_default();
        *deja += 1;
        let premier = premiers > 0;
        premiers -= usize::from(premier);
        premier || *deja <= chacun
    });
    tries.truncate(combien);
}

/// Plus de dégâts, ou autant en moins de lancers.
fn bat(a: Acquis, b: Acquis) -> bool {
    a.0 > b.0 || (a.0 == b.0 && a.1 < b.1)
}

/// Ce qu'un lancer ou un gain exige : un compteur, un seuil, et s'il faut
/// l'atteindre EXACTEMENT.
///
/// L'exactitude sert aux compteurs qui codent autre chose qu'une quantité :
/// l'élément de la rune du Huppermage vaut 1 pour la Terre et 2 pour le Feu,
/// et « au moins 1 » y voudrait dire « Terre ou mieux », ce qui n'a pas de
/// sens.
///
/// Une conjonction en porte jusqu'à trois (`Condition::All`) : `res` est le
/// compteur de la première, celui que la rotation nomme quand un lancer
/// l'exige, et les autres suivent dans `et`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Exigence {
    res: usize,
    seuil: u8,
    cmp: Comparaison,
    et: [Option<(usize, u8, Comparaison)>; 2],
    /// `none_of` : ces compteurs, en masque, valent tous zéro.
    aucun: Masque,
}

/// Comment un compteur se compare à son seuil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comparaison {
    AuMoins,
    Exactement,
    AuPlus,
}

impl Comparaison {
    fn tient(self, valeur: u8, seuil: u8) -> bool {
        match self {
            Comparaison::AuMoins => valeur >= seuil,
            Comparaison::Exactement => valeur == seuil,
            Comparaison::AuPlus => valeur <= seuil,
        }
    }
}

impl Exigence {
    fn tient(self, res: &[u8; MAX_RESOURCES]) -> bool {
        self.cmp.tient(res[self.res], self.seuil)
            && self.et.iter().flatten().all(|&(r, seuil, cmp)| cmp.tient(res[r], seuil))
            && (self.aucun == 0 || (0..MAX_RESOURCES).all(|r| self.aucun & (1 << r) == 0 || res[r] == 0))
    }

    /// Les compteurs que la condition lit, la première clause en tête.
    fn compteurs(self) -> impl Iterator<Item = usize> {
        std::iter::once(self.res)
            .chain(self.et.into_iter().flatten().map(|(r, _, _)| r))
            .chain((0..MAX_RESOURCES).filter(move |r| self.aucun & (1 << r) != 0))
    }
}

fn condition_met(requires: &Option<Exigence>, res: &[u8; MAX_RESOURCES]) -> bool {
    requires.is_none_or(|e| e.tient(res))
}

/// La condition de lancement de la donnée, compilée sur les compteurs qui
/// représentent chaque état du jeu (voir `ResourceDef::game_states`).
///
/// ⚠️ UN ÉTAT QU'AUCUN COMPTEUR NE REPRÉSENTE, LE LANCEUR NE L'A JAMAIS :
/// `porteurs` est vide, `HS=X` est faux et `HS!X` vrai. Un sort qui exige un
/// état que la rotation ne sait pas produire n'est donc jamais proposé, ce qui
/// est la seule erreur acceptable : trop peu plutôt qu'injouable.
#[derive(Clone, Debug)]
enum CritereCompile {
    /// Le lanceur porte l'état si l'un de ces porteurs le dit.
    Etat {
        porteurs: Vec<Porteur>,
        present: bool,
    },
    Et(Vec<CritereCompile>),
    Ou(Vec<CritereCompile>),
}

/// Ce qui dit qu'un état du jeu est sur le lanceur.
#[derive(Clone, Debug)]
enum Porteur {
    /// `(r, true)` quand le compteur `r` vaut au moins un, `(r, false)` quand
    /// il vaut zéro.
    Compteur(usize, bool),
    /// Quand une combinaison tient en main.
    MainGagnante(Arc<Poker>),
}

impl Porteur {
    fn porte(&self, res: &[u8; MAX_RESOURCES]) -> bool {
        match self {
            Porteur::Compteur(r, si_present) => {
                if *si_present {
                    res[*r] > 0
                } else {
                    res[*r] == 0
                }
            }
            Porteur::MainGagnante(poker) => poker.gagnante(res),
        }
    }

    fn lus(&self, v: &mut Vec<usize>) {
        match self {
            Porteur::Compteur(r, _) => v.push(*r),
            Porteur::MainGagnante(poker) => v.extend(poker.compteurs()),
        }
    }
}

/// Quels compteurs disent quels états du jeu, sur le lanceur ou sur la cible.
fn porteurs_d_etats(ruleset: &Ruleset, scope: Scope, poker: Option<&Arc<Poker>>) -> Map<u32, Vec<Porteur>> {
    let mut etats: Map<u32, Vec<Porteur>> = Map::default();
    for (i, r) in ruleset.resources.iter().enumerate().filter(|(_, r)| r.scope == scope) {
        for (liste, si_present) in [(&r.game_states, true), (&r.game_states_when_zero, false)] {
            for e in liste {
                etats.entry(*e).or_default().push(Porteur::Compteur(i, si_present));
            }
        }
    }
    if let (Scope::Caster, Some(poker), Some(main)) = (scope, poker, &ruleset.hand) {
        for e in &main.game_states {
            etats.entry(*e).or_default().push(Porteur::MainGagnante(Arc::clone(poker)));
        }
    }
    etats
}

impl CritereCompile {
    fn de(c: &dofus_ruleset::Critere, etats: &Map<u32, Vec<Porteur>>) -> Self {
        match c {
            dofus_ruleset::Critere::Etat { etat, present } => CritereCompile::Etat {
                porteurs: etats.get(etat).cloned().unwrap_or_default(),
                present: *present,
            },
            dofus_ruleset::Critere::Et(t) => CritereCompile::Et(t.iter().map(|c| Self::de(c, etats)).collect()),
            dofus_ruleset::Critere::Ou(t) => CritereCompile::Ou(t.iter().map(|c| Self::de(c, etats)).collect()),
        }
    }

    fn tient(&self, res: &[u8; MAX_RESOURCES]) -> bool {
        match self {
            CritereCompile::Etat { porteurs, present } => {
                porteurs.iter().any(|p| p.porte(res)) == *present
            }
            CritereCompile::Et(t) => t.iter().all(|c| c.tient(res)),
            CritereCompile::Ou(t) => t.iter().any(|c| c.tient(res)),
        }
    }

    /// Les compteurs que la condition lit.
    fn lus(&self, v: &mut Vec<usize>) {
        match self {
            CritereCompile::Etat { porteurs, .. } => porteurs.iter().for_each(|p| p.lus(v)),
            CritereCompile::Et(t) | CritereCompile::Ou(t) => t.iter().for_each(|c| c.lus(v)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Les étiquettes rencontrées, dans l'ordre de première apparition : l'indice
/// devient le bit du masque. Seize au plus, ce qui laisse de la marge sur les
/// trois qui existent.
const MAX_TAGS: usize = 16;

fn tag_bit(tags: &mut Vec<String>, nom: &str) -> Result<u16, EngineError> {
    if let Some(i) = tags.iter().position(|t| t == nom) {
        return Ok(1 << i);
    }
    if tags.len() >= MAX_TAGS {
        return Err(EngineError::TooMany(format!(
            "ruleset has more than {MAX_TAGS} spell tags"
        )));
    }
    tags.push(nom.to_string());
    Ok(1 << (tags.len() - 1))
}

#[allow(clippy::too_many_arguments)]
fn compile_spell(
    def: &SpellDef,
    res_index: &HashMap<String, usize>,
    poker: Option<&Arc<Poker>>,
    budgets: &mut Vec<String>,
    schedules: &mut Vec<ScheduleSpec>,
    tags: &mut Vec<String>,
    build: &Build,
    mode: Mode,
    cibles: &Cibles,
    pm_depenses: u8,
    reach: Reach,
    vie: &Vie,
) -> Result<Spell, EngineError> {
    let mut missing = Vec::new();

    let crit_rate = taux_du_sort(def, mode, build.crit_bonus_percent).unwrap_or_else(|| {
        missing.push(format!("{}.crit.base_rate", def.id));
        CritRate::NEVER
    });

    let mut lines = Vec::new();
    let tirages_du_sort = tirages(&def.lines);
    let au_contact = reach_for(def.range, reach);
    for (i, line) in def.lines.iter().enumerate() {
        let critical = line.critical.known().copied();
        let normal = line.normal.known().copied();
        // Une ligne en pourcentage de vie n'a pas de fourchette : sa valeur se
        // lit sur la vie du lanceur, et `compile_line` la chiffre. Un sort qui
        // ne peut pas faire de coup critique n'a pas de valeur critique à
        // fournir : son taux est `NEVER`, et des sorts comme Runification
        // n'ont aucune ligne critique.
        if critical.is_none() && def.crit.can_crit && !line.sans_fourchette() {
            missing.push(format!("{}.lines[{i}].critical", def.id));
        }
        if normal.is_none() && mode == Mode::Expected && !line.sans_fourchette() {
            missing.push(format!("{}.lines[{i}].normal", def.id));
        }
        lines.push(compile_line(
            line,
            res_index,
            poker,
            critical,
            normal,
            crit_rate,
            &build.profile,
            cibles,
            pm_depenses,
            build.base_mp,
            vie,
            au_contact,
        ));
        if let Some(l) = lines.last_mut() {
            l.tirage = tirages_du_sort[i];
        }
    }
    // Un rebond, une ligne `autour`, frappent des ennemis que les AUTRES lignes n'ont
    // pas atteints : leur compte ne se lit qu'une fois toutes les lignes connues.
    let principale = |l: &LineDef| l.rebound_within.is_none() && l.autour.is_none();
    let principales: Vec<Option<&AreaDef>> =
        def.lines.iter().filter(|l| principale(l)).map(|l| l.area.as_ref()).collect();
    for (line, source) in lines.iter_mut().zip(&def.lines) {
        if let Some(rayon) = source.rebound_within {
            line.par_cible = rebond(rayon, &principales, cibles);
        } else if let Some((autour, area)) = source.autour.zip(source.area.as_ref()) {
            line.par_cible = taux_des_autres(autour, area, &principales, cibles);
        }
    }
    // Combien d'ennemis la zone du sort atteint, pour les compteurs qui
    // montent jusqu'à elle : ceux de ses lignes, et les autres.
    let le_plus = |garde: &dyn Fn(&LineDef) -> bool| {
        let gardees = lines.iter().zip(&def.lines).filter(|(_, source)| garde(source));
        gardees.map(|(line, _)| line.par_cible.len()).max()
    };
    let zone = le_plus(&principale).unwrap_or(1) + le_plus(&|l| l.autour.is_some()).unwrap_or(0);

    for effect in &def.effects {
        if let Effect::Schedule {
            id,
            delay,
            accelerated_by,
            payload,
            ..
        } = effect
        {
            if delay.is_unknown() {
                missing.push(format!("{}.schedule[{id}].delay", def.id));
            }
            for a in accelerated_by {
                if a.reduce_by.is_unknown() {
                    missing.push(format!(
                        "{}.schedule[{id}].accelerated_by.reduce_by",
                        def.id
                    ));
                }
            }
            for (j, line) in payload.iter().enumerate() {
                if line.critical.known().is_none() {
                    missing.push(format!("{}.schedule[{id}].payload[{j}].critical", def.id));
                }
                if line.normal.known().is_none() && mode == Mode::Expected {
                    missing.push(format!("{}.schedule[{id}].payload[{j}].normal", def.id));
                }
            }
        }
    }

    if !missing.is_empty() {
        return Err(EngineError::MissingData(missing));
    }

    let cost_increase = def
        .ap_cost
        .increased_by
        .as_ref()
        .map(|ci| (res_index[&ci.resource], ci.per_stack, ci.ceiling));

    let cost_reduction = match &def.ap_cost.reduced_by {
        Some(cr) => {
            let per_stack = *cr.per_stack.known().ok_or_else(|| {
                EngineError::MissingData(vec![format!("{}.ap_cost.reduced_by.per_stack", def.id)])
            })?;
            Some((res_index[&cr.resource], per_stack, cr.floor))
        }
        None => None,
    };

    let mut schedule = None;
    let effects = def
        .effects
        .iter()
        .map(|e| {
            if let Effect::Schedule {
                delay,
                accelerated_by,
                payload,
                requires,
                requires_at,
                ..
            } = e
            {
                let index = schedules.len();
                schedule = Some(index);
                schedules.push(ScheduleSpec {
                    source: def.id.clone(),
                    // Le libellé sert à l'affichage : le nom du sort parle au
                    // joueur, l'identifiant du schedule ne parle qu'au fichier.
                    label: def.name.fr.clone(),
                    delay: delay.known().copied().unwrap_or(0),
                    acceleration: accelerated_by
                        .iter()
                        .map(|a| {
                            (
                                res_index[&a.on_consumed],
                                a.reduce_by.known().copied().unwrap_or(0),
                                a.resolve_immediately_at_zero,
                            )
                        })
                        .collect(),
                    lines: payload
                        .iter()
                        .map(|l| {
                            compile_line(
                                l,
                                res_index,
                                poker,
                                l.critical.known().copied(),
                                l.normal.known().copied(),
                                crit_rate,
                                &build.profile,
                                cibles,
                                pm_depenses,
                                build.base_mp,
                                vie,
                                au_contact,
                            )
                        })
                        .zip(tirages(payload))
                        .map(|(mut l, t)| {
                            l.tirage = t;
                            l
                        })
                        .collect(),
                    crit_rate,
                    grants: None,
                    requires_at_turn_end: match requires_at {
                        RequiresAt::TurnEnd => {
                            requires.as_ref().map(|c| compile_condition(c, res_index))
                        }
                        RequiresAt::Cast => None,
                    },
                });
                Eff::Schedule {
                    index,
                    // Lue en fin de tour, la condition ne bloque pas le lancer :
                    // c'est l'etat final qui decidera si la charge s'arme.
                    requires: match requires_at {
                        RequiresAt::TurnEnd => None,
                        RequiresAt::Cast => {
                            requires.as_ref().map(|c| compile_condition(c, res_index))
                        }
                    },
                }
            } else if let Effect::ScheduleGain {
                resource,
                delay,
                amount,
                requires,
                ..
            } = e
            {
                // Même machinerie que `Schedule`, avec une charge sans dégâts :
                // le compte à rebours vit dans `pending`, se résout au début du
                // tour, et rend la ressource au lieu de frapper.
                //
                // Le budget de Téléfrag n'est pas consommé : il chiffre ce que
                // le joueur met en place par tour en se déplaçant, et la Fuite
                // du Temps arme un tour à l'avance, une route de plus. Deux
                // charges arrivant au même début de tour ne donnent qu'un
                // Téléfrag, la ressource étant plafonnée à un.
                let index = schedules.len();
                schedule = Some(index);
                schedules.push(ScheduleSpec {
                    source: def.id.clone(),
                    label: def.name.fr.clone(),
                    delay: *delay,
                    acceleration: Vec::new(),
                    lines: Vec::new(),
                    crit_rate,
                    grants: Some((res_index[resource], *amount)),
                    requires_at_turn_end: None,
                });
                Eff::Schedule {
                    index,
                    requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
                }
            } else {
                let mut eff = compile_effect(e, res_index, poker, budgets);
                match &mut eff {
                    Eff::Gain {
                        amount,
                        jusqu_a: true,
                        ..
                    }
                    | Eff::ConsumeAcross {
                        amount,
                        zone: true,
                        ..
                    } => *amount = u8::try_from(zone).unwrap_or(u8::MAX),
                    _ => {}
                }
                // Un gain par ennemi : autant de fois qu'il y en a, dans la limite
                // que donne la règle, les PA rendus dans le tour compris.
                if let (Effect::Gain { per_target_cap: Some(plafond), .. }, Eff::Gain { amount, ap_bonus, .. }) =
                    (e, &mut eff)
                {
                    let fois = cibles.nombre().min(*plafond);
                    *amount = amount.saturating_mul(fois);
                    if let Some((pa, _)) = ap_bonus {
                        *pa = pa.saturating_mul(fois);
                    }
                }
                eff
            }
        })
        .collect();

    let mut masque = 0u16;
    for t in &def.tags {
        masque |= tag_bit(tags, t)?;
    }

    // Deux plafonds distincts, le second par cible : la Gelure du Xélor part
    // quatre fois dans le tour mais deux fois au plus sur la même cible, donc
    // deux lancers sur un ennemi, quatre sur deux. Un sort lancé sur soi n'a
    // qu'une cible ; un sort dont la case visée ne porte pas ce qu'il exige ne
    // part pas.
    let plafond = |par_tour: u8, par_cible: Option<u8>| {
        if visee_refusee(def.aim, cibles) {
            0
        } else {
            par_cible.map_or(par_tour, |t| {
                let cibles_du_sort = if def.on_self { 1 } else { def.cibles.unwrap_or(cibles.nombre()) };
                par_tour.min(t.saturating_mul(cibles_du_sort))
            })
        }
    };
    let cast_cap = plafond(def.casts_per_turn, def.casts_per_target);
    // Ce qu'un état ajoute se relit sur les deux plafonds, au nombre de cibles du
    // sort : un lancer de plus par tour ne donne pas un second lancer sur la même
    // cible.
    let extra_casts = def.extra_casts.as_ref().map(|e| {
        let r = res_index[&e.resource];
        let en_plus = if e.per_target == 0 { e.cap } else { e.per_stack };
        let gagnes = plafond(
            def.casts_per_turn.saturating_add(en_plus),
            def.casts_per_target.map(|t| t.saturating_add(e.per_target)),
        )
        .saturating_sub(cast_cap);
        if e.per_target == 0 {
            (r, e.per_stack, gagnes)
        } else {
            (r, gagnes, gagnes)
        }
    });

    Ok(Spell {
        id: def.id.clone(),
        name: def.name.fr.clone(),
        tags: masque,
        tags_require: def.tags_require.as_ref().map(|c| compile_condition(c, res_index)),
        ap_base: def.ap_cost.base,
        arme: def.arme,
        can_crit: def.crit.can_crit,
        cost_reduction,
        cost_increase,
        cast_cap,
        // Posés par `Engine::new`, qui seul voit les modes d'un même sort.
        groupe: 0,
        ferme_le_tour: false,
        quota: def.casts_per_turn,
        extra_casts,
        rend_son_lancer: def.refunds_cast,
        cooldown: def.cooldown_turns,
        suivi: None,
        initial_cooldown: def.initial_cooldown,
        schedule,
        crit_rate,
        range: def.range,
        dominated_by: None,
        inert: false,
        vain: false,
        // Une exigence marquee `requires_only_at_range` tombe au corps a
        // corps : le sort y touche dans ses DEUX modes, et l'exiger quand
        // meme interdisait des rotations parfaitement jouables.
        requires: def
            .requires
            .as_ref()
            .filter(|_| !def.requires_only_at_range || reach != Reach::Melee)
            .map(|c| compile_condition(c, res_index)),
        // Rempli par l'appelant, qui connaît les états que chaque compteur
        // représente.
        critere: None,
        poussees: Vec::new(),
        blocked_by: def.blocked_by.as_ref().map(|r| res_index[r]),
        bloque_au_plafond: def.blocked_at_max.as_ref().map(|r| res_index[r]),
        exige_surplus: def
            .requires_more_than
            .as_ref()
            .map(|s| (res_index[&s.resource], res_index[&s.than])),
        places: i32::from(def.places),
        effects,
        lines,
        reponses: Vec::new(),
        rendus_au_coup: 0,
        rendu_par_cible: def.effects.iter().any(|e| {
            matches!(e, Effect::Gain { ap_bonus: Some(b), .. } if b.per_target)
        }),
        damage_deps: Vec::new(),
        lit: 0,
        // Posés par l'appelant, qui connaît les autres compteurs.
        table: Table::de(0),
        mult: [FinalMultiplier::NEUTRAL; 2],
        lancer: CastContext {
            delivery: Delivery::Spell,
            reach,
        },
    })
}

impl Resource {
    /// Ce compteur change-t-il les lignes de dégâts ? Des Dommages Poussée ne
    /// touchent que la formule de poussée, que le lancer recalcule : un compteur
    /// qui ne porte qu'eux n'entre pas dans les tables, qu'il multiplierait par son
    /// nombre de valeurs.
    fn change_les_lignes(&self) -> bool {
        self.modifiers
            .iter()
            .chain(self.paliers.iter().flatten())
            .any(|m| !matches!(m, Modifier::PushDamage(..)))
    }

    /// Les bonus du compteur à la valeur `v`, chacun avec le nombre de fois
    /// qu'il compte : ses modificateurs par charge, puis le palier de cette
    /// valeur, une fois (`ResourceDef::paliers`).
    fn bonus(&self, v: u8) -> impl Iterator<Item = (&Modifier, i32)> {
        let premier = if self.une_issue_sur > 0 { 2 } else { 1 };
        let palier = usize::from(v).checked_sub(premier).and_then(|k| self.paliers.get(k));
        self.modifiers
            .iter()
            .map(move |m| (m, i32::from(v)))
            .chain(palier.into_iter().flatten().map(|m| (m, 1)))
    }

    /// Les PA que donne la valeur `v` : par charge, plus ceux de son palier.
    fn pa(&self, v: u8) -> i16 {
        let palier = usize::from(v).checked_sub(1).and_then(|k| self.pa_par_valeur.get(k));
        i16::from(self.grants_ap) * i16::from(v) + palier.map_or(0, |p| i16::from(*p))
    }
}

fn radix(resources: &[Resource], resource: usize) -> usize {
    usize::from(resources[resource].max) + 1
}

fn encode(deps: &[usize], resources: &[Resource], res: &[u8; MAX_RESOURCES]) -> usize {
    deps.iter().fold(0usize, |idx, &d| {
        idx * radix(resources, d) + usize::from(res[d])
    })
}

fn decode(mut idx: usize, deps: &[usize], resources: &[Resource]) -> [u8; MAX_RESOURCES] {
    let mut res = [0u8; MAX_RESOURCES];
    for &d in deps.iter().rev() {
        let r = radix(resources, d);
        res[d] = (idx % r) as u8;
        idx /= r;
    }
    res
}

#[allow(clippy::too_many_arguments)]
fn compute_damage(
    spell: &Spell,
    res: &[u8; MAX_RESOURCES],
    mult: FinalMultiplier,
    profile: &DamageProfile,
    mode: Mode,
    resistance: &Resistance,
    resources: &[Resource],
    lancer: CastContext,
) -> Damage {
    compute_lines(
        &spell.lines,
        spell.crit_rate,
        spell.can_crit,
        res,
        mult,
        profile,
        mode,
        resistance,
        resources,
        lancer,
    )
}

/// À partir de ce critique au build, tout coup qui peut critiquer critique ;
/// en dessous, le taux reste celui du sort plus celui du build, plafonné à
/// cent. Le même seuil que celui des valeurs critiques des effets : c'est la
/// même règle.
pub const CRITIQUE_CERTAIN: i32 = dofus_ruleset::CRITICAL_EFFECT_THRESHOLD;

/// Le taux d'un sort qui peut critiquer, vu le critique du build.
///
/// Public pour que les Zones de sorts disent le même taux que la rotation.
pub fn taux_critique(base: i32, critique_du_build: i32) -> CritRate {
    if critique_du_build >= CRITIQUE_CERTAIN {
        CritRate::ALWAYS
    } else {
        CritRate::from_percent(base + critique_du_build)
    }
}

/// Le taux de ce sort au critique du build, ou rien quand la donnée ne le dit pas.
fn taux_du_sort(def: &SpellDef, mode: Mode, critique_du_build: i32) -> Option<CritRate> {
    match (mode, &def.crit.base_rate) {
        // A spell that cannot critical at all never does, whatever the build
        // carries. This is not the same as a base rate of zero, which still
        // takes the build's critical bonus.
        (_, _) if !def.crit.can_crit => Some(CritRate::NEVER),
        (Mode::PrototypeCompat, _) => Some(CritRate::ALWAYS),
        (Mode::Expected, Maybe::Known(base)) => Some(taux_critique(i32::from(*base), critique_du_build)),
        (Mode::Expected, Maybe::Unknown(_)) => None,
    }
}

/// Le taux du sort qui pose cet état : c'est ce lancer qui critique ou non, et qui fixe ce
/// que l'état vaut. Le plus bas quand plusieurs le posent ; sans sort, le critique du build.
fn taux_de_pose(ruleset: &Ruleset, etat: &str, mode: Mode, critique_du_build: i32) -> CritRate {
    let pose = |e: &Effect| matches!(e, Effect::Gain { resource, .. } if resource == etat);
    ruleset
        .spells
        .iter()
        .filter(|s| s.effects.iter().chain(s.modes.iter().flat_map(|m| &m.effects)).any(pose))
        .filter_map(|s| taux_du_sort(s, mode, critique_du_build))
        .min()
        .unwrap_or_else(|| taux_critique(0, critique_du_build))
}

/// Le taux de coup critique d'un lancer à `crit_rate`, relevé par les états
/// présents dans `res`.
///
/// `crit_modifiable` : le taux peut-il être relevé par une ressource. Faux pour
/// un sort qui ne critique pas.
fn taux_sous_les_etats(
    crit_rate: CritRate,
    crit_modifiable: bool,
    res: &[u8; MAX_RESOURCES],
    resources: &[Resource],
) -> CritRate {
    let mut crit_bonus = 0i32;
    for (i, resource) in resources.iter().enumerate() {
        if res[i] == 0 {
            continue;
        }
        for (modifier, fois) in resource.bonus(res[i]) {
            if let Modifier::CritRate(percent) = modifier {
                crit_bonus += percent * fois;
            }
        }
    }
    if crit_modifiable && crit_bonus != 0 && crit_rate != CritRate::ALWAYS {
        CritRate::from_percent(crit_rate.permille() / 10 + crit_bonus)
    } else {
        crit_rate
    }
}

/// Ce que les états présents dans `res` font au reste d'un coup. La rotation et
/// [`Engine::damage_table`] passent toutes deux par ici : un état ne s'y compte que
/// d'une façon.
struct SousLesEtats {
    mult: FinalMultiplier,
    /// Le même après un premier coup, sans les états que ce coup a retirés.
    ensuite: FinalMultiplier,
    profile: DamageProfile,
    /// Le même sans aucun état : ce que l'invocateur transmet à une invocation.
    repos: DamageProfile,
    /// Des dommages de base en plus, sur chaque ligne.
    flat_base: i32,
    resistance: Resistance,
    jets_au_minimum: bool,
}

impl SousLesEtats {
    /// Ce qui multiplie cette ligne. `deja` : un coup d'avant a retiré ce qui ne valait que
    /// pour le premier. Le facteur propre à la ligne multiplie avec les autres %, au même
    /// arrondi ; une attaque d'invocation ne prend aucun %.
    fn mult(&self, line: &Line, deja: bool) -> FinalMultiplier {
        let base = match line.invocation {
            Some(_) => FinalMultiplier::NEUTRAL,
            None if deja => self.ensuite,
            None => self.mult,
        };
        let base = line.facteur.map_or(base, |f| base.times(f));
        line.part.map_or(base, |(reste, total)| base.en_part(reste, total))
    }

    /// Le premier coup vaut-il autre chose que les suivants ?
    fn premier_a_part(&self) -> bool {
        self.mult != self.ensuite
    }

    /// La fourchette que tire cette ligne, avec `bonus` de base en plus.
    fn jet(&self, line: &Line, (lo, hi): (i32, i32), bonus: i32) -> (i32, i32) {
        let hi = if self.jets_au_minimum && line.invocation.is_none() { lo } else { hi };
        (lo + bonus, hi + bonus)
    }
}

fn sous_les_etats(
    res: &[u8; MAX_RESOURCES],
    mult: FinalMultiplier,
    profile: &DamageProfile,
    resistance: &Resistance,
    resources: &[Resource],
    // Sort ou arme, mêlée ou distance : ce que lisent les % d'un domaine
    // (`Modifier::DomainPercent`).
    lancer: CastContext,
) -> SousLesEtats {
    // A state's buff can land at three different stages of the pipeline, and
    // the same nominal figure is worth different amounts at each of them.
    let mut mult = mult;
    let mut ensuite = mult;
    let mut adjusted = *profile;
    let mut flat_base = 0i32;
    let mut resistance_ajustee = *resistance;
    let mut jets_au_minimum = false;

    for (i, resource) in resources.iter().enumerate() {
        if res[i] == 0 {
            continue;
        }
        // Un buff cumulable vaut son montant par charge : l'Arcanin de
        // l'Ouginak donne 100 Puissance et se cumule deux fois, donc 200 à
        // deux charges.
        for (modifier, charges) in resource.bonus(res[i]) {
            match modifier {
                Modifier::FinalMultiplier(percent, finaux) => {
                    // Les crans d'un même état s'additionnent, ils ne se
                    // composent pas : « % Dommages finaux » est une statistique
                    // du personnage, et dix projections de portail à 2 % font
                    // 20 %, appliqués une fois. Deux états différents, eux, se
                    // composent, ce que fait la boucle extérieure.
                    //
                    // En i64 et pas en `saturating_sub` : un état qui réduit les
                    // dégâts porte un pourcentage sous cent (les 65 % du
                    // Holmgang), qu'une soustraction saturée ramènerait à un
                    // multiplicateur neutre.
                    //
                    // Les % de dommages finaux s'additionnent aussi à ceux des
                    // Dofus et de l'équipement ; des dommages subis par la cible,
                    // eux, multiplient.
                    if charges > 0 {
                        let bonus = (i64::from(*percent) - 100) * i64::from(charges);
                        let avec = |mult: FinalMultiplier| {
                            if *finaux {
                                mult.plus_finaux(bonus)
                            } else {
                                mult.times(u32::try_from((100 + bonus).max(0)).unwrap_or(0))
                            }
                        };
                        mult = avec(mult);
                        if !resource.use_au_coup {
                            ensuite = avec(ensuite);
                        }
                    }
                }
                Modifier::Characteristic(amount, element) => {
                    let a = *amount;
                    match element {
                        // Pas d'element : c'est de la Puissance, elle leve les
                        // cinq lignes.
                        None => {
                            for stats in adjusted.elements.iter_mut() {
                                stats.characteristic += a * charges;
                            }
                        }
                        // Un element : c'est un vol de caracteristique. ⚠️ La
                        // Terre emporte le Neutre, les deux tirant de la Force.
                        Some(e) => {
                            adjusted.elements[e.index()].characteristic += a * charges;
                            if *e == Element::Earth {
                                adjusted.elements[Element::Neutral.index()].characteristic +=
                                    a * charges;
                            }
                        }
                    }
                }
                Modifier::BaseDamage(amount) => flat_base += amount * charges,
                // Au même étage que les « Dommages » de l'équipement : après
                // l'arrondi caractéristique, et non dedans.
                Modifier::FlatDamage(amount) => {
                    for stats in adjusted.elements.iter_mut() {
                        stats.flat_damage += amount * charges;
                    }
                }
                Modifier::CritRate(..) => {} // traité dans la première passe
                Modifier::CritDamage(amount) => adjusted.flat_crit_damage += amount * charges,
                // La résistance critique se SOUSTRAIT du bonus critique de
                // l'attaquant : en retirer à la cible en rend au lanceur.
                Modifier::CritResistance(amount) => resistance_ajustee.critical -= amount * charges,
                // Hors des lignes : le lancer qui pousse le lit, voir
                // `Engine::poussee_du_lancer`.
                Modifier::PushDamage(..) => {}
                Modifier::JetsAuMinimum => jets_au_minimum = true,
                // Des % d'un domaine : seulement sur un lancer de ce domaine,
                // en facteur à part (voir `DamageModifier::DomainPercent`).
                Modifier::DomainPercent(livraison, portee, pourcent) => {
                    if livraison.is_none_or(|l| l == lancer.delivery)
                        && portee.is_none_or(|r| r == lancer.reach)
                    {
                        mult = mult.times_bonus(pourcent * charges);
                        ensuite = ensuite.times_bonus(pourcent * charges);
                    }
                }
            }
        }
    }
    SousLesEtats {
        mult,
        ensuite,
        profile: adjusted,
        repos: *profile,
        flat_base,
        resistance: resistance_ajustee,
        jets_au_minimum,
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_lines(
    lines: &[Line],
    crit_rate: CritRate,
    // `crit_modifiable` : le taux peut-il être relevé par une ressource. Faux
    // pour un sort qui ne critique pas, et pour les charges utiles précalculées
    // à compteurs nuls, où aucun modificateur ne s'applique de toute façon.
    crit_modifiable: bool,
    res: &[u8; MAX_RESOURCES],
    mult: FinalMultiplier,
    profile: &DamageProfile,
    mode: Mode,
    resistance: &Resistance,
    resources: &[Resource],
    // Sort ou arme, mêlée ou distance : ce que lisent les % d'un domaine
    // (`Modifier::DomainPercent`).
    lancer: CastContext,
) -> Damage {
    if let Some(issues) = issues_d_un_tirage(resources, res, |m| m.change(lines)) {
        return moyenne(issues.iter().map(|(res, chances)| {
            let sous =
                compute_lines(lines, crit_rate, crit_modifiable, res, mult, profile, mode, resistance, resources, lancer);
            (sous, *chances)
        }));
    }
    let taux_du_lancer = crit_rate;
    let crit_rate = taux_sous_les_etats(taux_du_lancer, crit_modifiable, res, resources);
    let etats = sous_les_etats(res, mult, profile, resistance, resources, lancer);
    // Un état qu'un sort à cible unique a posé ne se porte que sur la première
    // cible d'un coup de zone : les autres prennent le coup sans lui.
    let autres = resources
        .iter()
        .enumerate()
        .any(|(i, r)| r.une_cible && res[i] > 0)
        .then(|| {
            let mut sans = *res;
            for (i, r) in resources.iter().enumerate() {
                if r.une_cible {
                    sans[i] = 0;
                }
            }
            let taux = taux_sous_les_etats(taux_du_lancer, crit_modifiable, &sans, resources);
            (sans, taux, sous_les_etats(&sans, mult, profile, resistance, resources, lancer))
        });
    let mut total = Damage::ZERO;
    // Une ligne d'avant a-t-elle déjà frappé la cible visée ?
    let mut deja = false;
    // Ce que les lignes d'avant ont pris des ennemis qu'un état n'épargne pas encore.
    let mut pris = 0;
    for line in lines {
        // Une ligne qui se repete par point de ressource ne frappe pas du tout
        // quand la ressource est a zero.
        let repetitions = repetitions(line, res);
        if repetitions == 0 {
            continue;
        }
        let sur_la_cible = |deja: bool| {
            en_moyenne(line, res, resources, |r| une_cible_de_la_ligne(line, r, crit_rate, &etats, mode, deja))
        };
        let Some(une) = sur_la_cible(deja) else {
            continue;
        };
        let suivante = if repetitions > 1 && !deja && etats.premier_a_part() {
            sur_la_cible(true).unwrap_or(une)
        } else {
            une
        };
        // Le plafond de cibles : la ligne ne frappe pas plus de fois que la
        // somme de ses compteurs. Vide, elle frappe toutes ses cibles, et la
        // borne vaut alors leur nombre.
        let cibles_frappees = if let Some(r) = line.epargne {
            let libres = usize::from(resources[r].max.saturating_sub(res[r])).saturating_sub(pris);
            let frappees = line.par_cible.len().min(libres);
            pris += frappees;
            frappees
        } else if line.plafond_cibles.is_empty() {
            line.par_cible.len()
        } else {
            line.plafond_cibles
                .iter()
                .map(|r| usize::from(res[*r]))
                .sum::<usize>()
                .min(line.par_cible.len())
        };
        let vise = line.vise_la_cible();
        let une_autre = match &autres {
            Some((sans, taux, etats)) if cibles_frappees > 1 || !vise => {
                en_moyenne(line, sans, resources, |r| une_cible_de_la_ligne(line, r, *taux, etats, mode, false))
                    .unwrap_or(une)
            }
            _ => une,
        };
        deja |= vise && cibles_frappees > 0 && line.invocation.is_none();
        for fois in 0..repetitions {
            // Une ligne mono-cible porte `[100]` : la boucle tourne une fois et
            // le taux ne retire rien, ce qui rend le cas courant gratuit.
            for (k, taux) in line.par_cible.iter().take(cibles_frappees).enumerate() {
                let une = match (k, fois) {
                    (0, 0) if vise => une,
                    (0, _) if vise => suivante,
                    _ => une_autre,
                };
                total += if *taux == 100 {
                    une
                } else {
                    Damage(une.0 * i64::from(*taux) / 100)
                };
            }
        }
    }
    total
}

/// Des compteurs, et combien de chances y mènent.
type Issue = ([u8; MAX_RESOURCES], i64);

/// Ce que peut donner l'effet qu'un compteur a tiré au hasard
/// ([`dofus_ruleset::ResourceDef::une_issue_sur`]), s'il en porte un. Les issues dont aucun
/// bonus ne `compte` se rangent ensemble, avec celles qui ne donnent rien.
fn issues_d_un_tirage(
    resources: &[Resource],
    res: &[u8; MAX_RESOURCES],
    compte: impl Fn(&Modifier) -> bool,
) -> Option<Vec<Issue>> {
    let (tire, r) = resources.iter().enumerate().find(|(i, r)| res[*i] == 1 && r.une_issue_sur > 0)?;
    let valant = |valeur: usize| {
        let mut res = *res;
        res[tire] = valeur as u8;
        res
    };
    let mut issues: Vec<Issue> =
        (0..r.paliers.len()).filter(|k| r.paliers[*k].iter().any(&compte)).map(|k| (valant(k + 2), 1)).collect();
    let sans_effet = i64::from(r.une_issue_sur) - issues.len() as i64;
    if sans_effet > 0 {
        issues.push((valant(0), sans_effet));
    }
    Some(issues)
}

/// La moyenne de ces dégâts, chacun avec ses chances.
fn moyenne(degats: impl Iterator<Item = (Damage, i64)>) -> Damage {
    let (somme, chances) = degats.fold((0, 0), |(somme, sur), (d, chances)| (somme + d.0 * chances, sur + chances));
    Damage(somme / chances)
}

/// Des cartes tirées au hasard et pas encore connues ([`dofus_ruleset::ResourceDef::random_among`]).
struct EnAttente<'a> {
    compteur: usize,
    combien: u8,
    parmi: &'a [usize],
}

impl EnAttente<'_> {
    fn dans<'a>(resources: &'a [Resource], res: &[u8; MAX_RESOURCES]) -> Option<EnAttente<'a>> {
        let (compteur, r) = resources.iter().enumerate().find(|(i, r)| res[*i] > 0 && !r.tirage_parmi.is_empty())?;
        Some(EnAttente { compteur, combien: res[compteur], parmi: &r.tirage_parmi })
    }

    /// Combien de façons de les tirer, toutes aussi probables.
    fn tirages(&self) -> i64 {
        (self.parmi.len() as i64).pow(self.combien.into())
    }

    /// Ce que ces lignes peuvent y gagner : les compteurs, et combien de tirages y mènent.
    fn issues<'l>(
        &self,
        lignes: impl IntoIterator<Item = &'l Line>,
        res: &[u8; MAX_RESOURCES],
    ) -> Vec<Issue> {
        let mut lues: Vec<usize> = lignes.into_iter().flat_map(Line::lus).filter(|r| self.parmi.contains(r)).collect();
        lues.retain(|r| res[*r] == 0);
        lues.sort_unstable();
        lues.dedup();
        let au_plus = usize::from(self.combien).min(lues.len());
        // Combien de tirages donnent telles n cartes lues et aucune autre : la n-ième
        // différence des tirages qui s'en tiennent à certaines d'entre elles.
        let autres = self.parmi.len() - lues.len();
        let mut parmi: Vec<i64> = (0..=au_plus).map(|n| ((autres + n) as i64).pow(self.combien.into())).collect();
        let mut exactement = Vec::with_capacity(parmi.len());
        while let Some(n) = parmi.first() {
            exactement.push(*n);
            parmi = parmi.windows(2).map(|w| w[1] - w[0]).collect();
        }
        let mut depart = *res;
        depart[self.compteur] = 0;
        let mut issues = vec![(depart, 0)];
        for r in lues {
            for i in 0..issues.len() {
                let (mut avec, n) = issues[i];
                if n < au_plus {
                    avec[r] = 1;
                    issues.push((avec, n + 1));
                }
            }
        }
        issues.into_iter().map(|(res, n)| (res, exactement[n])).filter(|(_, n)| *n > 0).collect()
    }
}

/// Ce qu'une ligne frappe d'après `une`, ou rien si ses conditions ne tiennent pas. Des
/// cartes tirées au hasard comptent pour la moyenne de ce qu'elles peuvent être.
fn en_moyenne(
    line: &Line,
    res: &[u8; MAX_RESOURCES],
    resources: &[Resource],
    une: impl Fn(&[u8; MAX_RESOURCES]) -> Option<Damage>,
) -> Option<Damage> {
    let Some(attente) = EnAttente::dans(resources, res) else {
        return if ligne_active(line, res) { une(res) } else { None };
    };
    // Une combinaison ne lit aucune carte à part : ses dégâts sont les mêmes d'un tirage à l'autre.
    let issues = match &line.combinaison {
        Some((poker, rang)) if conditions_de_la_ligne(line, res) => vec![(*res, poker.tirages(res, *rang))],
        Some(_) => Vec::new(),
        None => attente.issues([line], res).into_iter().filter(|(r, _)| ligne_active(line, r)).collect(),
    };
    let frappent = issues.iter().filter(|(_, n)| *n > 0).filter_map(|(r, n)| Some(une(r)?.0 * n));
    let somme = frappent.reduce(|a, b| a + b)?;
    Some(Damage(somme / attente.tirages()))
}

/// Ce que les compteurs ajoutent aux dégâts de base d'une ligne. Un palier « tant que
/// l'état est là » compte une fois, quel que soit le nombre de crans.
fn bonus_de_base(line: &Line, res: &[u8; MAX_RESOURCES]) -> i32 {
    let par_cran = line.per_resource.iter().map(|(r, a)| a * i32::from(res[*r])).sum::<i32>();
    let gardes = line
        .per_resource_gated
        .iter()
        .map(|(r, garde, a)| if res[*garde] > 0 { a * i32::from(res[*r]) } else { 0 })
        .sum::<i32>();
    let paliers = line
        .steps
        .iter()
        .map(|(r, paliers)| {
            (0..usize::from(res[*r])).map(|i| paliers[i.min(paliers.len().saturating_sub(1))]).sum::<i32>()
        })
        .sum::<i32>();
    let presents = line.while_resource.iter().map(|(r, a)| if res[*r] > 0 { *a } else { 0 }).sum::<i32>();
    let reunis = |(rs, _): &&(Vec<usize>, i32)| rs.iter().all(|r| res[*r] > 0);
    let ensemble = line.while_all.iter().filter(reunis).map(|(_, a)| *a).sum::<i32>();
    par_cran + gardes + paliers + presents + ensemble
}

/// Ce qu'une ligne inflige à une cible, sous les états `etats` et au taux
/// `crit_rate` qu'ils donnent, une issue de tirage comptée pour sa chance ;
/// `None` pour une ligne sans fourchette. `deja` : voir [`SousLesEtats::mult`].
fn une_cible_de_la_ligne(
    line: &Line,
    res: &[u8; MAX_RESOURCES],
    crit_rate: CritRate,
    etats: &SousLesEtats,
    mode: Mode,
    deja: bool,
) -> Option<Damage> {
    // Une ligne en pourcentage de vie est BRUTE : ni bonus de base, ni
    // fourchette, ni critique, ni multiplicateur. Seules les résistances de
    // la cible la réduisent. Ses cibles et ses répétitions, elles, restent
    // celles de toute ligne.
    let une = if let Some(valeur) = line.brut {
        raw_line(valeur, line.element, &etats.resistance)
    } else {
        let bonus = bonus_de_base(line, res) + etats.flat_base;

        let shift = |range: Option<(i32, i32)>| range.map(|r| etats.jet(line, r, bonus));
        // Un sort qui ne peut pas critiquer n'a pas de fourchette critique : son
        // taux est `NEVER`, et on retombe sur la fourchette normale plutôt que de
        // paniquer.
        let Some(critical) = shift(line.critical).or_else(|| shift(line.normal)) else {
            return None;
        };

        // Une ligne sans critique garde son jet normal. Une attaque
        // d'invocation ne prend que la part transmise des caracteristiques,
        // sans dommage critique, ni bonus de combat de l'invocateur.
        let transmis = line.invocation.map(|f| profil_transmis(&etats.repos, f));
        let profile = transmis.as_ref().unwrap_or(&etats.profile);
        let propre = dommages_propres(line, profile);
        let profile = propre.as_ref().unwrap_or(profile);
        let mult = etats.mult(line, deja);
        let crit_rate = if line.sans_critique { CritRate::NEVER } else { line.crit.unwrap_or(crit_rate) };
        let critical = if line.sans_critique { shift(line.normal).unwrap_or(critical) } else { critical };

        // Chaque instance traverse le pipeline pour son compte : arrondir une
        // fois sur un jet multiplie ne donne pas le meme nombre qu'arrondir N
        // fois sur le jet nominal.
        //
        // Vaut aussi entre cibles : la deuxieme prend son propre arrondi, et
        // son propre taux quand la zone est degressive.
        match mode {
            Mode::PrototypeCompat => compat_midpoint_crit(
                &SpellLine {
                    element: line.element,
                    normal: critical,
                    critical,
                },
                profile,
                mult,
            ),
            Mode::Expected => {
                let normal = shift(line.normal).unwrap_or(critical);
                expected_line(
                    &SpellLine {
                        element: line.element,
                        normal,
                        critical,
                    },
                    profile,
                    mult,
                    crit_rate,
                    &etats.resistance,
                )
            }
        }
    };
    // Une issue d'un tirage compte pour sa chance : la moyenne des issues.
    Some(match line.tirage {
        Some(Tirage { part: (n, d), .. }) => Damage(une.0 * i64::from(n) / i64::from(d)),
        None => une,
    })
}

/// Le profil que voit une ligne qui porte ses propres Dommages
/// (`LineDef::dommages_fixes`) ou sa propre Puissance
/// (`LineDef::puissance_propre`), ou rien quand elle n'en porte pas.
///
/// Les Dommages au même étage que ceux de l'équipement, et comme eux sur
/// l'élément de la ligne : la statistique « Dommages » s'ajoute une fois à
/// chaque élément. La Puissance avec celle du build, dans le multiplicateur de
/// la caractéristique.
fn dommages_propres(line: &Line, profil: &DamageProfile) -> Option<DamageProfile> {
    (line.dommages_fixes != 0 || line.puissance_propre != 0).then(|| {
        let mut p = *profil;
        p.elements[line.element.index()].flat_damage += line.dommages_fixes;
        p.power += line.puissance_propre;
        p
    })
}

/// Which magnitude an effect uses when the game gives two.
///
/// A cast either crits or it does not, and an effect like "grants 250 Puissance,
/// 300 on a critical" has one value, not an average. Averaging would invent a
/// bonus the game never grants, so the choice is a threshold, the one of
/// [`dofus_ruleset::CRITICAL_EFFECT_THRESHOLD`] (78 %, the rule).
///
/// Damage lines are untouched by this: they carry both ranges and the pipeline
/// weights them by the real rate.
fn magnitude<T>(normal: T, critical: Option<T>, rate: CritRate) -> T {
    match critical {
        Some(c) if rate.permille() >= dofus_ruleset::CRITICAL_EFFECT_THRESHOLD * 10 => c,
        _ => normal,
    }
}

/// L'élément sur lequel le build frappe le plus fort : celui dont la
/// caractéristique, qui multiplie le jet, est la plus haute. À égalité, les
/// dommages fixes de l'élément départagent, puis l'ordre Terre, Neutre, Feu,
/// Eau, Air : un build à 300 en Force et 300 en Agilité, avec des dommages Air,
/// frappe en Air.
fn best_element(profile: &DamageProfile) -> Element {
    let ordre = [
        Element::Earth,
        Element::Neutral,
        Element::Fire,
        Element::Water,
        Element::Air,
    ];
    let mut retenu = ordre[0];
    for e in ordre.into_iter().skip(1) {
        let (actuel, candidat) = (profile.elements[retenu.index()], profile.elements[e.index()]);
        if candidat.characteristic > actuel.characteristic
            || (candidat.characteristic == actuel.characteristic
                && candidat.flat_damage > actuel.flat_damage)
        {
            retenu = e;
        }
    }
    retenu
}

/// Le meilleur élément d'un build, pour qui calcule hors de ce moteur.
///
/// Le simulateur de pièges en a besoin pour la Concentration de Chakra, qui
/// vole de la vie « dans le meilleur élément du lanceur ». Exposer la règle
/// plutôt que la recopier : deux copies finiraient par désigner deux éléments
/// différents pour le même personnage.
pub fn meilleur_element(profile: &DamageProfile) -> Element {
    best_element(profile)
}

/// L'élément dans lequel une ligne frappe sur ce build : celui qu'elle écrit, ou
/// celui que ses caractéristiques désignent.
pub fn element_de_la_ligne(line: &dofus_ruleset::LineDef, profile: &DamageProfile) -> Element {
    match (line.best_element, line.worst_element) {
        (true, _) => best_element(profile),
        (_, true) => worst_element(profile),
        // `Ruleset::problems()` refuse au chargement toute ligne sans
        // element ET sans l'un des deux drapeaux : ce cas n'arrive pas.
        _ => line.element.unwrap_or(Element::Fire),
    }
}

/// L'element sur lequel le build frappe le plus faiblement (effet 2832).
fn worst_element(profile: &DamageProfile) -> Element {
    extreme_element(profile, false)
}

fn extreme_element(profile: &DamageProfile, haut: bool) -> Element {
    let mut retenu = Element::ALL[0];
    let mut score = profile.elements[retenu as usize].characteristic;
    for e in Element::ALL {
        let s = profile.elements[e as usize].characteristic;
        if (haut && s > score) || (!haut && s < score) {
            score = s;
            retenu = e;
        }
    }
    retenu
}

/// Les ennemis que cette zone atteint, du plus proche de l'impact au plus
/// lointain, chacun avec son rang dans `ennemis` et le taux auquel il la prend.
/// `None` quand la grille ne sait pas dessiner cette forme.
pub fn touches_de_la_zone(
    area: &AreaDef,
    lanceur: Case,
    visee: Case,
    ennemis: &[Case],
) -> Option<Vec<(usize, u32)>> {
    let touches = dofus_grid::tir::touches(
        area.shape,
        u16::from(area.size.unwrap_or(0)),
        u16::from(area.size2),
        lanceur,
        visee,
        ennemis,
    )
    .ok()?;
    let plafond = usize::from(area.max_targets.unwrap_or(u16::MAX).max(1));
    Some(
        touches
            .iter()
            .take(plafond)
            .map(|x| (x.indice, taux_a(area, u32::from(x.crans))))
            .collect(),
    )
}

/// Le taux d'une ligne sur une cible qui subit `crans` crans de perte.
fn taux_a(area: &AreaDef, crans: u32) -> u32 {
    let crans = crans.min(u32::from(area.falloff_steps));
    100u32.saturating_sub(crans * u32::from(area.falloff_percent))
}

/// Le taux auquel chaque cible touchée prend cette ligne, la première d'abord.
/// Une zone dont la forme n'est pas décodée suit le nombre d'ennemis annoncé :
/// la ramener à une cible serait faux à coup sûr sur un sort « en zone ».
fn taux_par_cible(area: Option<&dofus_ruleset::AreaDef>, cibles: &Cibles) -> Vec<u32> {
    let Some(a) = area else {
        return vec![100];
    };
    let plafond = a.max_targets.map_or(u32::MAX, u32::from).max(1);
    // Le régime PLACÉ : la zone se dessine, on regarde qui tombe dedans, et on
    // lit chaque distance au lieu de la déduire.
    //
    // ⚠️ IL NE S'IMPOSE PAS QUAND LA FORME NE SE DESSINE PAS. `touches_de_la_zone`
    // rend `None` dans ce cas, et le régime déclaré reprend la main. Un
    // placement qui rendrait alors une zone vide effacerait des dégâts réels
    // sans le dire ; `Cibles::placement_ignore` nomme ces lignes.
    if let Cibles::Placees { lanceur, visee, ennemis, .. } = cibles {
        if let Some(touches) = touches_de_la_zone(a, *lanceur, *visee, ennemis) {
            return touches.into_iter().map(|(_, taux)| taux).collect();
        }
    }
    let Cibles::Declarees {
        combien: cibles,
        etalement,
    } = *cibles
    else {
        // Placement présent mais zone indessinable : on retombe sur le nombre
        // d'ennemis posés, tous à l'impact, ce qui est un plafond, annoncé.
        let combien = (u32::from(cibles.nombre())).min(plafond) as usize;
        return vec![100; combien];
    };
    let cibles = u32::from(cibles.max(1));
    let combien = cibles.min(plafond) as usize;
    // À étalement nul, personne ne s'éloigne : c'est le plafond d'avant, et
    // c'est le défaut.
    if etalement == 0 || a.falloff_percent == 0 || a.falloff_steps == 0 {
        return vec![100; combien];
    }
    // La première cible est sur l'impact et prend tout ; chaque suivante
    // s'éloigne de `etalement` cases, et le jeu retire `falloff_percent` par
    // cran, au plus `falloff_steps` fois. Toucher un ennemi de plus rapporte
    // toujours plus au total, simplement moins que le précédent : un test
    // vérifie que la courbe ne décroît pas.
    (0..combien)
        .map(|i| taux_a(a, i as u32 * u32::from(etalement)))
        .collect()
}

/// Le taux auquel chaque cible prend un sort qui jette, la première d'abord : un ennemi
/// jeté le prend entier, sur la case d'impact ; un objet la laisse vide.
fn taux_d_un_jet(jet: Jet, area: &AreaDef, cibles: &Cibles) -> Vec<u32> {
    match (jet, cibles) {
        (Jet::Objet, Cibles::Declarees { combien, etalement }) => {
            let autour = area.max_targets.map_or(u32::MAX, |n| u32::from(n).saturating_sub(1)).max(1);
            (0..u32::from(*combien).max(1).min(autour)).map(|i| taux_a(area, 1 + i * u32::from(*etalement))).collect()
        }
        (Jet::Cible, Cibles::Placees { lanceur, ennemis, jets, .. }) => {
            let Some(&(jete, visee)) = jets.values().next() else {
                return Vec::new();
            };
            let autres: Vec<Case> = (0..ennemis.len()).filter(|i| *i != jete).map(|i| ennemis[i]).collect();
            let autour = touches_de_la_zone(area, *lanceur, visee, &autres).into_iter().flatten();
            std::iter::once(100).chain(autour.map(|(_, taux)| taux)).collect()
        }
        _ => taux_par_cible(Some(area), cibles),
    }
}

/// Combien de fois un rebond frappe : une fois s'il reste un ennemi que les
/// autres lignes du sort n'atteignent pas, à `rayon` cases au plus de la case
/// visée, et zéro sinon.
///
/// Sans placement, les ennemis déclarés sont tous supposés dans la zone des
/// autres lignes tant qu'elle a de la place, comme partout ailleurs : le
/// rebond ne trouve alors quelqu'un que s'ils sont plus nombreux qu'elle n'en
/// frappe.
fn rebond(rayon: u8, principales: &[Option<&AreaDef>], cibles: &Cibles) -> Vec<u32> {
    let declare = || {
        let deja = principales
            .iter()
            .map(|a| taux_par_cible(*a, cibles).len())
            .max()
            .unwrap_or(0);
        if usize::from(cibles.nombre()) > deja {
            vec![100]
        } else {
            Vec::new()
        }
    };
    let Cibles::Placees {
        lanceur,
        visee,
        ennemis,
        ..
    } = cibles
    else {
        return declare();
    };
    // Une zone que la grille ne dessine pas : on retombe sur le régime déclaré, comme les
    // lignes elles-mêmes.
    let Some(atteints) = deja_pris(principales, *lanceur, *visee, ennemis) else {
        return declare();
    };
    let Ok(cercle) = dofus_grid::tir::tir(
        'C',
        u16::from(rayon),
        0,
        *lanceur,
        *visee,
        ennemis,
        dofus_grid::tir::Contraintes::libre(0, u16::MAX),
    ) else {
        return declare();
    };
    if cercle.touches.iter().any(|x| !atteints[x.indice]) {
        vec![100]
    } else {
        Vec::new()
    }
}

/// Les ennemis que ces lignes prennent, par leur rang : ceux de leur zone, ou celui de la
/// case visée. `None` quand la grille ne sait pas dessiner l'une d'elles.
fn deja_pris(lignes: &[Option<&AreaDef>], lanceur: Case, visee: Case, ennemis: &[Case]) -> Option<Vec<bool>> {
    let mut pris: Vec<bool> = vec![false; ennemis.len()];
    for zone in lignes {
        match zone {
            None => ennemis.iter().zip(&mut pris).filter(|(e, _)| **e == visee).for_each(|(_, p)| *p = true),
            Some(a) => {
                for (rang, _) in touches_de_la_zone(a, lanceur, visee, ennemis)? {
                    pris[rang] = true;
                }
            }
        }
    }
    Some(pris)
}

/// Le taux auquel la prennent ceux que les autres lignes ont épargnés, le plus proche
/// d'abord. `principales` : la zone de ces autres lignes, `None` pour la case visée ; vide
/// quand c'est un état qui frappe, son porteur au centre.
///
/// Sans placement, les ennemis déclarés que les autres lignes n'ont pas pris sont dans la
/// zone, du plus proche au plus lointain, tant qu'elle a de la place.
fn taux_des_autres(autour: Autour, area: &AreaDef, principales: &[Option<&AreaDef>], cibles: &Cibles) -> Vec<u32> {
    let plafond = usize::from(area.max_targets.unwrap_or(u16::MAX).max(1));
    let declare = |etalement: u32| -> Vec<u32> {
        let pris = principales.iter().map(|a| taux_par_cible(*a, cibles).len()).max().unwrap_or(1);
        let crans = |rang: usize| (rang as u32 * etalement).saturating_sub(area.size2.into());
        (pris..usize::from(cibles.nombre())).take(plafond).map(|rang| taux_a(area, crans(rang))).collect()
    };
    let (lanceur, visee, ennemis, arrivees) = match cibles {
        Cibles::Declarees { etalement, .. } => return declare(u32::from(*etalement)),
        Cibles::Placees { lanceur, visee, ennemis, arrivees, .. } => (*lanceur, *visee, ennemis, arrivees),
    };
    let depart = Depart { lanceur, visee, arrivee: arrivees.values().next().copied() };
    let touches = deja_pris(principales, lanceur, visee, ennemis)
        .and_then(|pris| touches_autour(autour, area, depart, ennemis, |rang| pris[rang]));
    match touches {
        Some(touches) => touches.into_iter().map(|(_, taux)| taux).collect(),
        None => declare(0),
    }
}

/// D'où part un sort, et où il téléporte le lanceur, s'il le fait.
#[derive(Clone, Copy, Debug)]
pub struct Depart {
    pub lanceur: Case,
    pub visee: Case,
    pub arrivee: Option<Case>,
}

impl Depart {
    /// Le centre d'une zone `autour`.
    pub fn centre(self, autour: Autour) -> Case {
        match autour {
            Autour::Cible | Autour::CaseVisee => self.visee,
            Autour::Arrivee => self.arrivee.unwrap_or(self.lanceur),
        }
    }

    /// Où elle trouve l'ennemi qui se tenait sur cette case : celui de la case où le lanceur
    /// arrive a pris la sienne.
    pub fn place(self, autour: Autour, case: Case) -> Case {
        if autour == Autour::Arrivee && case == self.centre(autour) {
            self.lanceur
        } else {
            case
        }
    }
}

/// Les ennemis qu'une zone `autour` atteint, du plus proche de son centre au plus lointain,
/// chacun par son rang et avec le taux auquel il la prend : ni ceux que les autres lignes
/// ont `pris`, ni celui dont elle part. `None` quand la grille ne sait pas la dessiner.
pub fn touches_autour(
    autour: Autour,
    area: &AreaDef,
    depart: Depart,
    ennemis: &[Case],
    pris: impl Fn(usize) -> bool,
) -> Option<Vec<(usize, u32)>> {
    let Depart { lanceur, visee, .. } = depart;
    if autour == Autour::Cible && visee != lanceur && !ennemis.contains(&visee) {
        return Some(Vec::new());
    }
    let restent: Vec<usize> = (0..ennemis.len())
        .filter(|&rang| !pris(rang) && !(autour == Autour::Cible && ennemis[rang] == visee))
        .collect();
    let cases: Vec<Case> = restent.iter().map(|&rang| depart.place(autour, ennemis[rang])).collect();
    let touches = touches_de_la_zone(area, lanceur, depart.centre(autour), &cases)?;
    Some(touches.into_iter().map(|(k, taux)| (restent[k], taux)).collect())
}

/// La case visée ne porte pas ce que le sort exige.
///
/// Ne se lit qu'avec un placement : sans grille, le joueur est supposé viser
/// ce qu'il faut, et chaque mode reste ouvert au solveur.
fn visee_refusee(aim: Option<Aim>, cibles: &Cibles) -> bool {
    let Cibles::Placees { visee, ennemis, .. } = cibles else {
        return false;
    };
    let occupee = ennemis.contains(visee);
    match aim {
        Some(Aim::EmptyCell) => occupee,
        Some(Aim::Enemy) => !occupee,
        None => false,
    }
}

/// Les compteurs dont la valeur change quelque chose : un lancer permis ou
/// interdit, un coût, des dégâts, une charge, un état qui frappe.
///
/// Tout le reste n'est qu'écrit, et ses écritures ne font que multiplier les
/// états de la recherche.
fn compteurs_lus<'a>(
    spells: impl Iterator<Item = &'a Spell>,
    resources: &[Resource],
    schedules: &[Schedule],
    triggers: &[StateTrigger],
    poker: Option<&Poker>,
) -> [bool; MAX_RESOURCES] {
    let mut lus = [false; MAX_RESOURCES];
    // Une Main jouée se lit toute.
    let mut main_lue = false;
    for s in spells {
        main_lue |= s.effects.iter().any(|e| matches!(e, Eff::JoueLaMain { .. } | Eff::JoueUneCouleur { .. }));
        let lecteurs = s
            .requires
            .into_iter()
            .flat_map(Exigence::compteurs)
            .chain(s.tags_require.into_iter().flat_map(Exigence::compteurs))
            .chain(s.blocked_by)
            .chain(s.bloque_au_plafond)
            .chain(s.exige_surplus.into_iter().flat_map(|(a, b)| [a, b]))
            .chain(s.cost_reduction.map(|(r, ..)| r))
            .chain(s.cost_increase.map(|(r, ..)| r))
            .chain(s.extra_casts.map(|(r, ..)| r))
            .chain(s.damage_deps.iter().copied())
            .chain(s.reponses.iter().filter(|r| r.donne()).map(|r| r.etat))
            .chain(s.effects.iter().chain(s.reponses.iter().flat_map(|r| &r.effets)).filter_map(|e| match e {
                Eff::Gain { requires, .. }
                | Eff::StealAp { requires, .. }
                | Eff::CarryAp { requires, .. }
                | Eff::Reset { requires, .. }
                | Eff::Consume { requires, .. }
                | Eff::Schedule { requires, .. }
                | Eff::Relances { requires, .. } => *requires,
                _ => None,
            }).flat_map(Exigence::compteurs));
        for r in lecteurs {
            lus[r] = true;
        }
        // Une condition de lancement LIT les compteurs qui disent ses états :
        // sans cette ligne, un compteur que seule elle regarde verrait ses
        // écritures retirées, et la condition deviendrait muette.
        if let Some(c) = &s.critere {
            let mut v = Vec::new();
            c.lus(&mut v);
            for r in v {
                lus[r] = true;
            }
        }
        for c in s.poussees.iter().filter_map(|(c, _, _)| c.as_ref()) {
            let mut v = Vec::new();
            c.lus(&mut v);
            for r in v {
                lus[r] = true;
            }
        }
    }
    for s in schedules {
        for (r, ..) in &s.acceleration {
            lus[*r] = true;
        }
        for r in s.requires_at_turn_end.into_iter().flat_map(Exigence::compteurs) {
            lus[r] = true;
        }
    }
    for t in triggers.iter().filter(|t| t.frappe()) {
        lus[t.state] = true;
        if let TriggerKind::Consumed(r) = t.kind {
            lus[r] = true;
        }
        for r in t.requires.into_iter().flat_map(Exigence::compteurs) {
            lus[r] = true;
        }
        if let Some(r) = t.palier {
            lus[r] = true;
        }
    }
    for (i, Ouvreur { requires, effets, .. }) in resources.iter().enumerate().filter_map(|(i, r)| Some((i, r.ouvreur.as_ref()?))) {
        lus[i] = true;
        let condition = |e: &Eff| match e {
            Eff::Gain { requires, .. } | Eff::Consume { requires, .. } | Eff::Reset { requires, .. } => *requires,
            _ => None,
        };
        let conditions = requires.iter().copied().chain(effets.iter().filter_map(condition));
        conditions.flat_map(Exigence::compteurs).for_each(|r| lus[r] = true);
    }
    // La place qu'elle a pour une carte lue dépend de toutes les autres.
    if let Some(p) = poker.filter(|p| main_lue || p.compteurs().any(|r| lus[r])) {
        p.compteurs().for_each(|r| lus[r] = true);
    }
    for (i, r) in resources.iter().enumerate() {
        // Un état dont la fin rend des sorts compte, même que rien ne lit.
        if !r.modifiers.is_empty()
            || !r.paliers.is_empty()
            || r.grants_ap > 0
            || !r.pa_par_valeur.is_empty()
            || r.relances_a_l_expiration != 0
            || !r.poussees.is_empty()
        {
            lus[i] = true;
        }
    }
    // Ce qui nourrit un compteur lu est lu à son tour : la garde d'une
    // maturation, la source d'un glissement.
    loop {
        let mut change = false;
        for (i, r) in resources.iter().enumerate() {
            let nourrit = r.gain_per_turn_while.filter(|_| lus[i]);
            if let Some(g) = nourrit {
                if !lus[g] {
                    lus[g] = true;
                    change = true;
                }
            }
            if let Some(t) = r.glisse_vers {
                if lus[t] && !lus[i] {
                    lus[i] = true;
                    change = true;
                }
            }
            // Le bout de chaîne qui vide un total lu.
            if let Some(t) = r.vide {
                if lus[t] && !lus[i] {
                    lus[i] = true;
                    change = true;
                }
            }
            // Celui dont un compteur lu prend la valeur.
            if let Some(source) = r.copie.filter(|_| lus[i]) {
                if !lus[source] {
                    lus[source] = true;
                    change = true;
                }
            }
            // La garde qui fait retomber un compteur lu, ou lui retire un cran.
            if let Some(g) = r.perd_sous.filter(|_| lus[i]) {
                if !lus[g] {
                    lus[g] = true;
                    change = true;
                }
            }
            if let Some(g) = r.remis_sous.filter(|_| lus[i]) {
                if !lus[g] {
                    lus[g] = true;
                    change = true;
                }
            }
        }
        if !change {
            break;
        }
    }
    // Un etat dont l'expiration en pose un autre, lu, est lu lui aussi : sans
    // lui, le gain de Saoul serait retire et la Gueule de Bois ne verrait
    // jamais le Pandawa sortir de Saoul.
    loop {
        let mut change = false;
        for (i, r) in resources.iter().enumerate() {
            if r.puis.is_some_and(|t| lus[t]) {
                for lu in [Some(i), r.puis_sous].into_iter().flatten() {
                    change |= !lus[lu];
                    lus[lu] = true;
                }
            }
        }
        if !change {
            break;
        }
    }
    lus
}

/// Ce que l'invocateur transmet à son invocation : la part `f` (en pour cent)
/// de chaque caractéristique (jamais sous zéro), de la Puissance et des
/// dommages de chaque élément, et aucun dommage critique.
fn profil_transmis(profil: &DamageProfile, f: u32) -> DamageProfile {
    let part = |v: i32| (i64::from(v) * i64::from(f)).div_euclid(100) as i32;
    let mut p = profil.clone();
    for e in p.elements.iter_mut() {
        e.characteristic = part(e.characteristic.max(0));
        e.flat_damage = part(e.flat_damage);
    }
    p.power = part(p.power);
    p.flat_crit_damage = 0;
    p
}

/// Combien de fois la ligne frappe : une fois, ou la somme de ses compteurs.
fn repetitions(line: &Line, res: &[u8]) -> i64 {
    if line.repeats_per.is_empty() {
        return 1;
    }
    line.repeats_per.iter().map(|r| i64::from(res[*r])).sum()
}

/// Cette ligne frappe-t-elle, vu l'état des compteurs ?
fn ligne_active(line: &Line, res: &[u8; MAX_RESOURCES]) -> bool {
    conditions_de_la_ligne(line, res)
        && line.combinaison.as_ref().is_none_or(|(poker, rang)| poker.combinaison(res) == Some(*rang))
}

/// Ses conditions, sa combinaison mise à part.
fn conditions_de_la_ligne(line: &Line, res: &[u8; MAX_RESOURCES]) -> bool {
    let somme = |compteurs: &[usize]| compteurs.iter().fold(0u8, |n, r| n.saturating_add(res[*r]));
    line.active_at.iter().all(|(compteurs, comparaison, seuil)| comparaison.tient(somme(compteurs), *seuil))
}

/// Comment se compare un total, et à quoi.
fn comparaison(c: &ResourceIs) -> (Comparaison, u8) {
    match (c.exactly, c.at_least) {
        (Some(n), _) => (Comparaison::Exactement, n),
        (None, n) => (Comparaison::AuMoins, n.unwrap_or(0)),
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_line(
    line: &LineDef,
    res_index: &HashMap<String, usize>,
    poker: Option<&Arc<Poker>>,
    critical: Option<(i32, i32)>,
    normal: Option<(i32, i32)>,
    crit_rate: CritRate,
    profile: &DamageProfile,
    cibles: &Cibles,
    pm_depenses: u8,
    base_mp: u8,
    vie: &Vie,
    reach: Reach,
) -> Line {
    let mut per_resource = Vec::new();
    let mut per_resource_gated = Vec::new();
    let mut steps = Vec::new();
    let mut while_resource = Vec::new();
    let mut while_all = Vec::new();
    // Ce qui ne depend d'aucune ressource et se replie dans la fourchette.
    let mut fixe = 0i32;
    // L'aura couvre tous les ennemis du scénario.
    let un_seul = cibles.nombre() == 1;
    let hors_de_l_aura = match line.selon_aura {
        Some(SelonAura::UnSeulEnnemi) => !un_seul,
        Some(SelonAura::PasUnSeulEnnemi) => un_seul,
        Some(SelonAura::Dedans) | None => false,
    };
    let par_cible = if hors_de_l_aura {
        Vec::new()
    } else if line.every_target {
        vec![100; usize::from(cibles.nombre())]
    } else if let Some((jet, zone)) = line.jette.zip(line.area.as_ref()) {
        taux_d_un_jet(jet, zone, cibles)
    } else {
        taux_par_cible(line.area.as_ref(), cibles)
    };
    // Les ennemis dans la zone, et ceux au-dela du premier.
    let dans_la_zone = i32::try_from(par_cible.len()).unwrap_or(i32::MAX);
    let touches = |cap: u8| dans_la_zone.min(i32::from(cap));
    let en_plus = |cap: u8| dans_la_zone.saturating_sub(1).clamp(0, i32::from(cap));
    for b in &line.base_bonus {
        match b {
            BaseBonus::Steps {
                resource,
                steps: paliers,
            } => steps.push((res_index[resource], paliers.clone())),
            BaseBonus::PerResource {
                resource,
                amount,
                critical_amount,
            } => per_resource.push((
                res_index[resource],
                magnitude(*amount, *critical_amount, crit_rate),
            )),
            // Même convention que `PerResource` : une valeur par lancer,
            // choisie au seuil de [`CRITICAL_EFFECT_THRESHOLD`].
            BaseBonus::PerResourceGated {
                resource,
                amount,
                gated_by,
                critical_amount,
            } => per_resource_gated.push((
                res_index[resource],
                res_index[gated_by],
                magnitude(*amount, *critical_amount, crit_rate),
            )),
            BaseBonus::PerMpUsed {
                amount,
                cap,
                critical_amount,
            } => {
                let crans = i32::from(pm_depenses).min(i32::from(*cap));
                fixe += magnitude(*amount, *critical_amount, crit_rate) * crans;
            }
            // Le nombre d'ennemis est connu à la compilation : le bonus se
            // replie ici en un simple ajout, sans dimension d'état en plus.
            BaseBonus::PerExtraTarget {
                amount,
                cap,
                critical_amount,
            } => fixe += magnitude(*amount, *critical_amount, crit_rate) * en_plus(*cap),
            BaseBonus::PerTarget {
                amount,
                cap,
                critical_amount,
            } => fixe += magnitude(*amount, *critical_amount, crit_rate) * touches(*cap),
            // Le produit se calcule ici, comme pour `PerExtraTarget`, mais il
            // ne se replie PAS dans la fourchette : il rejoint les termes lus a
            // chaque noeud de la recherche, pour ne compter que les tours ou la
            // ressource est la. Sans ressource, zero.
            BaseBonus::PerTargetWhile {
                resource,
                amount,
                cap,
                critical_amount,
            } => while_resource.push((
                res_index[resource],
                magnitude(*amount, *critical_amount, crit_rate) * touches(*cap),
            )),
            BaseBonus::WhileResource { melee: true, .. } if reach != Reach::Melee => {}
            BaseBonus::WhileResource {
                resource,
                amount,
                critical_amount,
                ..
            } => while_resource.push((
                res_index[resource],
                magnitude(*amount, *critical_amount, crit_rate),
            )),
            BaseBonus::WhileAll { resources, amount } => {
                while_all.push((resources.iter().map(|r| res_index[r]).collect(), *amount));
            }
        }
    }
    // Ce que les PM dépensés laissent du coup, fixe pour toute la résolution.
    let part = (line.scales_with_mp_left && (pm_depenses > 0 || base_mp == 0))
        .then(|| (i32::from(base_mp.saturating_sub(pm_depenses)), i32::from(base_mp)));
    let decale = |r: Option<(i32, i32)>| r.map(|(a, b)| (a + fixe, b + fixe));
    Line {
        per_resource_gated,
        element: element_de_la_ligne(line, profile),
        normal: decale(normal),
        critical: decale(critical),
        facteur: line.facteur,
        part,
        dommages_fixes: line.dommages_fixes,
        puissance_propre: line.puissance_propre,
        sans_critique: line.sans_critique,
        invocation: line.invocation,
        crit: line.taux_critique.map(|p| CritRate::from_percent(i32::from(p))),
        per_resource,
        steps,
        while_resource,
        while_all,
        repeats_per: line.repeats_per.iter().map(|r| res_index[r]).collect(),
        plafond_cibles: line
            .targets_capped_by
            .iter()
            .map(|r| res_index[r])
            .collect(),
        par_cible,
        active_at: line
            .active_at
            .iter()
            .flat_map(|a| a.conditions())
            .map(|c| {
                let (comparaison, seuil) = comparaison(&c);
                (c.resources().iter().map(|r| res_index[*r]).collect(), comparaison, seuil)
            })
            .collect(),
        // Le chargement du fichier refuse une combinaison inconnue.
        combinaison: line
            .active_at
            .as_ref()
            .and_then(|a| a.combination.as_ref())
            .and_then(|id| poker.and_then(|p| Some((Arc::clone(p), p.rang(id)?)))),
        brut: line.percent_of_life.map(|p| vie.degats(&p)),
        // La liste entière le dit : `tirages`, une fois ses lignes compilées.
        tirage: None,
        jette: line.jette,
        autour: line.autour.is_some(),
        rebond: line.rebound_within.is_some(),
        epargne: line.epargne.as_ref().map(|r| res_index[r]),
    }
}

fn compile_condition(c: &Condition, res_index: &HashMap<String, usize>) -> Exigence {
    // « Aucun de ces compteurs » se lit en masque, à côté des clauses ; sa
    // clause nommée est le premier d'entre eux, à zéro.
    let mut aucun: Masque = 0;
    let mut clause = |c: &Condition| match c {
        Condition::TargetHas { resource } | Condition::CasterHas { resource } => {
            (res_index[resource], 1, Comparaison::AuMoins)
        }
        Condition::AtLeast {
            resource, amount, ..
        } => (res_index[resource], *amount, Comparaison::AuMoins),
        Condition::Exactly { resource, amount } => (res_index[resource], *amount, Comparaison::Exactement),
        Condition::AtMost { resource, amount } => (res_index[resource], *amount, Comparaison::AuPlus),
        Condition::NoneOf { none_of } => {
            for r in none_of {
                aucun |= 1 << res_index[r];
            }
            // Le chargement du fichier refuse une liste vide.
            (res_index[&none_of[0]], 0, Comparaison::AuPlus)
        }
        // Le chargement du fichier refuse un `all` imbriqué.
        Condition::All { .. } => unreachable!("`all` imbriqué"),
    };
    let clauses: Vec<(usize, u8, Comparaison)> = match c {
        Condition::All { all } => all.iter().map(&mut clause).collect(),
        _ => vec![clause(c)],
    };
    // Le chargement du fichier borne une conjonction à trois clauses ; une
    // conjonction vide ne demande rien, et vaut « au moins zéro ».
    let (res, seuil, cmp) = clauses.first().copied().unwrap_or((0, 0, Comparaison::AuMoins));
    Exigence {
        res,
        seuil,
        cmp,
        et: [clauses.get(1).copied(), clauses.get(2).copied()],
        aucun,
    }
}

/// L'indice d'un budget, en le déclarant au passage s'il est nouveau.
fn budget_index(budgets: &mut Vec<String>, name: &str) -> usize {
    if let Some(i) = budgets.iter().position(|b| b == name) {
        return i;
    }
    budgets.push(name.to_string());
    budgets.len() - 1
}

fn compile_effect(
    e: &Effect,
    res_index: &HashMap<String, usize>,
    poker: Option<&Arc<Poker>>,
    budgets: &mut Vec<String>,
) -> Eff {
    let mut budget_index = |name: &String| budget_index(budgets, name);
    let cartes = |ids: &[String]| poker.map_or(0, |p| p.masque(ids.iter().map(|id| res_index[id])));
    match e {
        // Traités en amont par `compile_spell`, qui seul tient le registre des
        // charges en attente.
        Effect::Schedule { .. } | Effect::ScheduleGain { .. } => {
            unreachable!("les charges différées sont compilées par compile_spell")
        }
        Effect::Damage => Eff::Damage,
        Effect::Gain {
            resource,
            amount,
            ap_bonus,
            budget,
            at_cap,
            requires,
            up_to_zone,
            on_critical,
            on_push_damage,
            // Multiplié dans `compile_spell`, qui seul connaît les cibles.
            per_target_cap: _,
            // Lus en combat seulement.
            in_aura: _,
            du_glyphe: _,
            sur,
            after_gain,
        } => Eff::Gain {
            resource: res_index[resource],
            // Remplacé par la taille de la zone dans `compile_spell`, qui seul
            // connaît les lignes du sort.
            amount: *amount,
            ap_bonus: ap_bonus
                .as_ref()
                .map(|b| (b.amount, b.once_per_spell_per_turn)),
            budget: budget.as_ref().map(&mut budget_index),
            at_cap: *at_cap,
            requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
            jusqu_a: *up_to_zone,
            si_critique: *on_critical,
            si_bute: *on_push_damage,
            sur: *sur,
            a_la_suite: *after_gain,
        },
        Effect::Consume {
            resource,
            amount,
            requires,
            sur,
        } => Eff::Consume {
            requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
            resource: res_index[resource],
            amount: *amount,
            sur: *sur,
        },
        Effect::ConsumeAcross {
            resources,
            amount,
            by_zone,
        } => Eff::ConsumeAcross {
            resources: resources.iter().map(|r| res_index[r]).collect(),
            amount: *amount,
            zone: *by_zone,
        },
        Effect::StealAp { amount, requires } => Eff::StealAp {
            amount: *amount,
            requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
        },
        Effect::CarryAp {
            amount,
            cap,
            requires,
        } => Eff::CarryAp {
            amount: *amount,
            cap: *cap,
            requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
        },
        Effect::Reset { resource, requires } => Eff::Reset {
            resource: res_index[resource],
            requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
        },
        Effect::Toggle { resource } => Eff::Toggle {
            resource: res_index[resource],
        },
        Effect::EndTurn => Eff::FinDuTour,
        Effect::PlayHand { only_full, cards, .. } if cards.is_empty() => Eff::JoueLaMain { pleine: *only_full },
        Effect::PlayHand { cards, drawing, .. } => Eff::JoueUneCouleur {
            couleur: cartes(cards),
            pioche: cartes(drawing.as_slice()),
        },
        Effect::DiscardHand => Eff::Defausse,
        Effect::TakeBackTable { next_turn } => Eff::ReprendLaTable { au_tour_suivant: *next_turn },
        Effect::Cooldowns { set, shorten, requires } => Eff::Relances {
            sorts: set
                .iter()
                .map(|(id, tours)| (id.clone(), Attente::Fixee(*tours)))
                .chain(shorten.iter().map(|(id, tours)| (id.clone(), Attente::Avancee(*tours))))
                .collect(),
            rangs: Vec::new(),
            requires: requires.as_ref().map(|c| compile_condition(c, res_index)),
        },
    }
}

impl fmt::Display for Solution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for t in &self.turns {
            let total = t.opening_damage + t.damage;
            writeln!(
                f,
                "Tour {} ({})  {}",
                t.turn,
                if t.odd { "impair" } else { "pair" },
                total
            )?;
            for note in &t.opening {
                writeln!(f, "      {note}")?;
            }
            if t.ap_left > 0 {
                writeln!(f, "      >>> {} PA non dépensés", t.ap_left)?;
            }
            for (i, c) in t.casts.iter().enumerate() {
                let notes = if c.notes.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", c.notes.join(", "))
                };
                writeln!(
                    f,
                    "   {}. {} ({} PA)  {}{}",
                    i + 1,
                    c.spell,
                    c.ap_cost,
                    c.damage,
                    notes
                )?;
            }
        }
        write!(f, "Total {} sur {} tours", self.total, self.turns.len())
    }
}

impl Spell {
    /// Ses dégâts mis à part, un lancer ne change ni compteur ni charge, et ne fait frapper
    /// aucun état.
    fn ne_laisse_rien(&self, triggers: &[StateTrigger]) -> bool {
        // Un retrait de PA fait frapper la marque de Monnaie Sonnante : ses propres dégâts ne
        // disent pas ce qu'il vaut.
        let declenche = |t: &StateTrigger| matches!(t.kind, TriggerKind::Tagged(tag) if self.tags & tag != 0);
        self.reponses.is_empty()
            && self.effects.iter().all(|e| matches!(e, Eff::Damage))
            && !triggers.iter().any(declenche)
    }

    /// Le lancer ne coûte que ses PA.
    fn ne_fait_rien(&self, triggers: &[StateTrigger]) -> bool {
        self.lines.is_empty() && self.poussees.is_empty() && self.ne_laisse_rien(triggers)
    }

    /// Le compteur que ce sort monte, s'il ne fait que cela, pour ce tour seulement, en
    /// rendant tout ce qu'il coûte, et que plus y vaut mieux.
    fn gratuit(&self, resources: &[Resource], triggers: &[StateTrigger]) -> Option<usize> {
        let [Eff::Gain {
            resource,
            ap_bonus: Some((pa, une_fois)),
            budget: None,
            at_cap: AtCap::Refresh,
            requires: None,
            jusqu_a: false,
            si_critique: false,
            si_bute: false,
            ..
        }] = &self.effects[..]
        else {
            return None;
        };
        let r = &resources[*resource];
        let pour_ce_tour = matches!(r.duration, Some((0, OnExpire::ResetToDefault))) && r.monotone == Monotone::Increasing;
        let declenche = |t: &StateTrigger| matches!(t.kind, TriggerKind::Tagged(tag) if self.tags & tag != 0);
        let ne_fait_que_cela = self.lines.is_empty()
            && self.poussees.is_empty()
            && self.schedule.is_none()
            && self.cooldown == 0
            && self.suivi.is_none()
            && self.groupe.count_ones() == 1
            && !triggers.iter().any(declenche);
        let rend_tout = *pa >= self.ap_base && self.cost_increase.is_none();
        let a_chaque_fois = !une_fois || self.lancers_au_plus() == 1;
        (pour_ce_tour && ne_fait_que_cela && rend_tout && a_chaque_fois).then_some(*resource)
    }

    /// La recherche essaie-t-elle ce sort ?
    fn se_cherche(&self) -> bool {
        self.dominated_by.is_none() && !self.vain
    }

    /// Le plus de lancers que ce sort fasse dans un tour. Sans borne pour un mode : ses
    /// lancers comptent aussi pour les autres modes du sort.
    fn lancers_au_plus(&self) -> u8 {
        if self.groupe.count_ones() > 1 {
            return u8::MAX;
        }
        self.cast_cap.saturating_add(self.extra_casts.map_or(0, |(_, _, plafond)| plafond))
    }

    /// Le moins de PA que ce sort puisse coûter.
    fn cout_au_moins(&self) -> i32 {
        i32::from(self.cost_reduction.map_or(self.ap_base, |(_, _, plancher)| plancher.min(self.ap_base)))
    }

    /// Les PA que rend ce sort une fois par tour, et ceux que rend chaque lancer. Un seul
    /// de ses effets donne les premiers : le plus grand les borne.
    fn pa_rendus(&self) -> (i16, i16) {
        let a_chaque_lancer = self.effects.iter().map(|effet| match effet {
            Eff::Gain { ap_bonus: Some((pa, false)), .. } => i16::from(*pa),
            _ => 0,
        });
        (rendus_une_fois(&self.effects).max(self.rendus_au_coup), a_chaque_lancer.sum())
    }

    /// Les PA que vole chaque lancer.
    fn pa_voles(&self) -> i32 {
        let vole = |e: &Eff| match e {
            Eff::StealAp { amount, .. } if AP_THEFT_LANDS => i32::from(*amount),
            _ => 0,
        };
        self.effects.iter().map(vole).sum()
    }

    /// Le plus de PA que ce sort puisse faire gagner dans un tour, son coût déduit.
    fn pa_gagnes_au_plus(&self) -> i32 {
        let (une_fois, rendus) = self.pa_rendus();
        let (une_fois, a_chaque_lancer) =
            (i32::from(une_fois), i32::from(rendus) + self.pa_voles() - self.cout_au_moins());
        let suivants = i32::from(self.lancers_au_plus()) - 1;
        (une_fois + a_chaque_lancer + suivants * a_chaque_lancer.max(0)).max(0)
    }
}

/// Le plus de PA qu'un de ces effets rende une fois par tour.
fn rendus_une_fois(effets: &[Eff]) -> i16 {
    let rendus = effets.iter().filter_map(|e| match e {
        Eff::Gain { ap_bonus: Some((pa, true)), .. } => Some(i16::from(*pa)),
        _ => None,
    });
    rendus.max().unwrap_or(0)
}

/// Selon les PA qui restent, les sorts qui ne partiront plus du tour, à [`FERME`] : ceux
/// que la recherche écarte, et les trop chers, même au plus bas de leur coût et avec tous
/// les PA que d'autres font gagner. La dernière ligne vaut pour tout reste plus grand.
fn sorts_fermes(spells: &[Spell]) -> Vec<[u8; MAX_SPELLS]> {
    let joues = || spells.iter().filter(|s| s.se_cherche());
    let plus_cher = joues().map(Spell::cout_au_moins).max().unwrap_or(0);
    // Ceux que rendra un coup ne coûtent plus rien : le sort qui les vaut est déjà parti.
    let au_coup: i32 = joues().map(|s| i32::from(s.rendus_au_coup)).sum();
    (0..=plus_cher)
        .map(|reste| {
            let reste = reste + au_coup;
            // Les PA que gagnent les sorts à portée en mettent d'autres à portée.
            let mut pa = reste;
            loop {
                let gagnes: i32 =
                    joues().filter(|s| s.cout_au_moins() <= pa).map(Spell::pa_gagnes_au_plus).sum();
                if reste + gagnes <= pa {
                    break;
                }
                pa = reste + gagnes;
            }
            let a_portee = |s: &Spell| s.se_cherche() && s.cout_au_moins() <= pa;
            std::array::from_fn(|i| {
                // Un mode ne se ferme qu'avec tous les autres : ils se partagent leurs lancers.
                let ouvert = spells.get(i).is_some_and(|s| {
                    spells.iter().enumerate().any(|(j, autre)| s.groupe & (1 << j) != 0 && a_portee(autre))
                });
                if ouvert { 0 } else { FERME }
            })
        })
        .collect()
}

/// Drop spells that can be proved never worth casting.
///
/// A spell is a candidate only when it does nothing besides damage: no resource
/// gained or spent, no AP stolen or carried, no schedule armed, no state set off,
/// no cooldown, no cast condition, and a damage figure that depends on no resource.
/// Anything else has a value that depends on the state, which a static comparison
/// cannot see.
///
/// `B` dealing more damage per AP does not make `A` useless, because `B` runs
/// out of casts: `A` is only dropped when the spells beating it can, on their
/// own, absorb every AP the turn could hold.
fn prune_dominated(
    spells: &mut [Spell],
    base_ap: u8,
    // Ce que les etats portes peuvent ajouter au budget, tous a leur plafond.
    // Zero partout sauf sur l'Osamodas.
    pa_des_etats: i32,
    // Les degats d'un sort sans compteur, sur un tour pair ou impair.
    degats: impl Fn(&Spell, bool) -> Damage,
) -> Vec<(String, String)> {
    // An upper bound on the AP one turn can hold. What matters is the net: a
    // spell costing 3 and refunding 2 shrinks the turn's budget, so only spells
    // that give back more than they cost raise the ceiling. `CarryAp` hands AP
    // to the next turn and enters through the incoming carry instead.
    let carry_ceiling: i32 = spells
        .iter()
        .flat_map(|s| s.effects.iter())
        .filter_map(|e| match e {
            Eff::CarryAp { cap, .. } => Some(i32::from(*cap)),
            _ => None,
        })
        .max()
        .unwrap_or(0);

    let ap_ceiling: i32 = i32::from(base_ap)
        + carry_ceiling
        + pa_des_etats
        + spells
            .iter()
            .map(|s| {
                let (une_fois, a_chaque_lancer) = s.pa_rendus();
                let gained = i32::from(une_fois + a_chaque_lancer) + s.pa_voles();
                let net = gained - i32::from(s.ap_base);
                net.max(0) * i32::from(s.cast_cap)
            })
            .sum::<i32>();

    let plain: Vec<usize> = (0..spells.len())
        .filter(|&i| {
            let s = &spells[i];
            s.inert && s.cooldown == 0 && s.suivi.is_none() && s.cast_cap > 0 && s.ap_base > 0
        })
        .collect();

    let valeur: HashMap<usize, [Damage; 2]> = plain
        .iter()
        .map(|&i| (i, [degats(&spells[i], false), degats(&spells[i], true)]))
        .collect();

    let mut pruned = Vec::new();
    for &a in &plain {
        // Who beats `a`: no dearer, never less damage on either turn parity,
        // and not itself already dropped. Ties are broken by index so two
        // identical spells never eliminate each other.
        let mut absorbable: i32 = 0;
        let mut best_reason: Option<String> = None;
        for &b in &plain {
            if a == b || spells[b].dominated_by.is_some() {
                continue;
            }
            let (x, y) = (&spells[a], &spells[b]);
            let cheaper = y.ap_base <= x.ap_base;
            let ([xp, xi], [yp, yi]) = (valeur[&a], valeur[&b]);
            let stronger = yi >= xi && yp >= xp;
            let strict = y.ap_base < x.ap_base || yi > xi || yp > xp || b < a;
            if cheaper && stronger && strict {
                absorbable += i32::from(y.ap_base) * i32::from(y.cast_cap);
                if best_reason.is_none() {
                    best_reason = Some(y.name.clone());
                }
            }
        }
        if absorbable >= ap_ceiling {
            if let Some(reason) = best_reason {
                spells[a].dominated_by = Some(reason.clone());
                pruned.push((spells[a].name.clone(), reason));
            }
        }
    }
    pruned
}

// ---------------------------------------------------------------------------
// Steady state: opener plus loop
// ---------------------------------------------------------------------------

/// One node of the between-turn graph.
///
/// Parity is part of the identity, not a detail. A build carrying an odd-turn
/// bonus has genuinely different turns depending on where it stands, so a cycle
/// has to return to the same state AND the same parity. That makes the graph
/// bipartite, so every cycle has even length: a rotation that repeats every
/// turn shows up as a two-turn cycle whose halves happen to be identical.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LoopNode {
    pub odd: bool,
    state: State,
}

/// Les fins de tour déjà calculées, indexées par l'état de départ et la
/// parité, derrière un `Arc` : lues bien plus souvent qu'écrites, elles se
/// partagent sans recopie sous le verrou.
/// Les fins d'un tour, de la meilleure à la moins bonne : leurs dégâts, ce qu'elles laissent et
/// leurs lancers.
type Fins = std::sync::Arc<Vec<(Damage, Outcome, u8)>>;

/// Les tours déjà cherchés. Une place vide est celle d'un tour qu'un fil cherche.
/// `None` : il l'a abandonné.
type OutcomeCache = Map<(State, bool, bool, usize), std::sync::Arc<std::sync::OnceLock<Option<Fins>>>>;

/// A walk through the between-turn graph: each step is the state it starts from
/// and the end-of-turn outcome chosen there.
type Walk = Vec<(LoopNode, Outcome)>;

/// Le graphe entre tours en tableaux plats, pour Howard. Les arêtes du nœud
/// `u` sont `debut[u]..debut[u + 1]` ; `issue` dit laquelle des fins de tour
/// du nœud chaque arête prend, pour retrouver le tour joué sans stocker
/// l'`Outcome` lui-même.
struct GrapheCompact {
    noeuds: Vec<LoopNode>,
    debut: Vec<u32>,
    vers: Vec<u32>,
    poids: Vec<i64>,
    issue: Vec<u32>,
}

/// One turn of the between-turn graph: what it is worth, and where it leads.
#[derive(Clone, Copy)]
struct Edge {
    damage: Damage,
    outcome: Outcome,
    to: LoopNode,
}

impl Engine {
    /// Taille du graphe entre tours : nœuds et arêtes. Pour mesurer avant de
    /// choisir un algorithme.
    pub fn graph_size(&self) -> (usize, usize) {
        let (order, edges, _) = self.reachable_graph(usize::MAX);
        let aretes = edges.values().map(Vec::len).sum();
        let puits = order
            .iter()
            .filter(|n| edges.get(n).is_none_or(Vec::is_empty))
            .count();
        if puits > 0 {
            eprintln!("   {puits} états sans aucun successeur");
        }
        (order.len(), aretes)
    }

    /// Every between-turn state the build can reach, and the turns joining them:
    /// the graph a steady-state search runs on, finite because the state is.
    /// Arrêté dès qu'il dépasse `plafond` nœuds, le booléen le disant : la boucle
    /// renonce au-delà de toute façon.
    fn reachable_graph(&self, plafond: usize) -> (Vec<LoopNode>, Map<LoopNode, Vec<Edge>>, bool) {
        let start = LoopNode {
            odd: self.turn_is_odd(0),
            state: self.initial_state(),
        };
        let mut order = vec![start];
        let mut edges: Map<LoopNode, Vec<Edge>> = Map::default();
        let mut queue = vec![start];
        edges.insert(start, Vec::new());

        while let Some(node) = queue.pop() {
            if order.len() > plafond {
                return (order, edges, false);
            }
            let (opening, opened) = self.turn_start(&node.state, node.odd);
            let mut out = Vec::new();
            for &(damage, outcome, _) in self.turn_outcomes(&opened, node.odd).iter() {
                let next = LoopNode {
                    odd: !node.odd,
                    state: self.advance(&opened, &outcome),
                };
                out.push(Edge {
                    damage: opening + damage,
                    outcome,
                    to: next,
                });
                if let std::collections::hash_map::Entry::Vacant(place) = edges.entry(next) {
                    place.insert(Vec::new());
                    order.push(next);
                    queue.push(next);
                }
            }
            edges.insert(node, out);
        }
        (order, edges, true)
    }
}

/// The best repeatable rotation, and the opening that leads into it.
#[derive(Clone, Debug)]
pub struct SteadyState {
    /// Turns played once, before the cycle begins. Possibly empty.
    pub opener: Vec<TurnPlan>,
    /// The cycle itself, repeated for as long as the fight lasts.
    pub cycle: Vec<TurnPlan>,
    /// Damage per turn of the cycle, as an exact fraction: total damage over
    /// the cycle divided by its length. Kept exact rather than rounded, since
    /// the whole comparison between two cycles rests on it.
    pub per_turn: (i64, u32),
    /// Between-turn states explored. Un minimum seulement quand la boucle a
    /// renoncé pour [`GaveUp::TooManyStates`] : l'exploration s'arrête au
    /// plafond.
    pub states: usize,
    /// Arêtes du graphe entre tours. Le coût de Karp est `états x arêtes`, et
    /// c'est presque toujours ce produit qui fait renoncer, pas le nombre
    /// d'états seul.
    pub edges: usize,
    /// Ce qui a fait renoncer, quand la boucle n'a pas été cherchée.
    pub gave_up: Option<GaveUp>,
}

/// Laquelle des deux bornes a été franchie, le nombre d'états ou le produit
/// états x arêtes : le message au joueur dit pourquoi la boucle a renoncé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaveUp {
    /// Trop d'états pour que la table de Karp tienne en mémoire.
    TooManyStates,
    /// Assez peu d'états, mais un graphe trop dense : trop d'arêtes pour la
    /// recherche.
    TooMuchWork,
    /// Howard n'a pas convergé dans ses itérations : pas de boucle plutôt
    /// qu'une boucle que rien ne garantit.
    NotConverged,
}

impl SteadyState {
    fn sans_boucle(gave_up: GaveUp, states: usize, edges: usize) -> SteadyState {
        SteadyState { opener: Vec::new(), cycle: Vec::new(), per_turn: (0, 1), states, edges, gave_up: Some(gave_up) }
    }

    /// Damage per turn, for display.
    pub fn per_turn_value(&self) -> f64 {
        self.per_turn.0 as f64 / f64::from(self.per_turn.1) / SCALE as f64
    }
}

impl Engine {
    /// Au-delà de ce produit `états x arêtes`, Karp ne cherche pas la boucle : sa
    /// table fait `(n+1) × n` et son coût `n x E`. Cent millions passent sous la
    /// seconde ; un deck Xélor complet (12 235 états, 1 183 497 arêtes) en demande
    /// 14,5 milliards. Howard prend le relais au-delà, jusqu'à
    /// [`Self::MAX_CYCLE_STATES`].
    pub const MAX_LOOP_WORK: usize = 100_000_000;
    /// La table de Karp fait `(n+1) x n` : au-dela, elle ne tient plus en
    /// memoire quel que soit le temps disponible. 4000 etats font 256 Mo.
    pub const MAX_LOOP_STATES: usize = 4000;
    /// Au-dela des bornes de Karp, Howard cherche la boucle jusqu'a ces deux-ci.
    ///
    /// Le Huppermage de quatorze sorts y tient, a trois cibles comprises
    /// (25 203 etats, 3,2 millions d'aretes), ses paliers de runes non. Le
    /// graphe compact coute seize octets par arete, 64 Mo au plafond.
    pub const MAX_CYCLE_STATES: usize = 30_000;
    pub const MAX_CYCLE_EDGES: usize = 4_000_000;
    /// Les iterations de Howard avant de renoncer, plutot que de rendre une
    /// boucle que rien ne garantit.
    const MAX_HOWARD_ITERATIONS: usize = 1_000;
    /// Les états cherchés avant la première lecture de ces plafonds : assez pour
    /// occuper tous les fils, assez peu pour renoncer tôt.
    const PREMIER_LOT: usize = 64;

    /// The rotation that maximises damage per turn over an unbounded fight.
    ///
    /// A fixed horizon cannot answer "is it worth delaying this spell": on the
    /// last turns of the window a delay is free, because the fight stops before
    /// the cost lands. So the question is asked over the between-turn graph:
    /// the cycle with the highest mean weight, exactly, by Karp's algorithm in
    /// O(V·E), or past Karp's bounds by Howard's policy iteration (`howard.rs`),
    /// one value per state instead of one per state and path length.
    pub fn steady_state(&self) -> SteadyState {
        // `solve` n'a cherché que les états qu'il garde : le reste du graphe se
        // cherche ici, en parallèle, sans relancer la barre d'avancement. Jamais
        // au-delà du plafond d'états : la boucle y renonce, et `states` ne dit
        // alors qu'un minimum (les pages écrivent « plus de »).
        let entier = self.chauffer(Self::MAX_CYCLE_STATES, Self::MAX_CYCLE_EDGES);
        if self.hors_budget() {
            return SteadyState::sans_boucle(GaveUp::TooMuchWork, 0, 0);
        }
        // Karp tant qu'il tient, comme avant : ses boucles n'ont pas bougé.
        // Howard au-delà, qui trouve la même moyenne, les tests les
        // confrontant sur les petits graphes.
        if entier {
            let (order, edges, complet) = self.reachable_graph(Self::MAX_LOOP_STATES);
            let aretes: usize = edges.values().map(Vec::len).sum();
            if complet && order.len().saturating_mul(aretes) <= Self::MAX_LOOP_WORK {
                return self.karp(&order, &edges, aretes);
            }
        }
        self.boucle_howard()
    }

    /// [`Self::steady_state`], qui renonce au-delà de ce travail, compté comme
    /// [`Self::sous_budget`].
    pub fn steady_state_sous(&self, travail: u64) -> SteadyState {
        self.budget.store(self.travail().saturating_add(travail), Ordering::Relaxed);
        let boucle = self.steady_state();
        self.sans_budget();
        boucle
    }

    /// Une bonne boucle, quand la meilleure coûterait trop : rejouée sans fin, elle frappe au
    /// moins ce qu'elle annonce.
    pub fn boucle_approchee(&self, travail: u64) -> SteadyState {
        let Some(boucle) = self.boucler(travail) else {
            return SteadyState::sans_boucle(GaveUp::NotConverged, 0, 0);
        };
        let depuis = |tours: &[(State, Outcome)], combien: usize| -> Vec<TurnPlan> {
            self.raconter_chacun(tours.len(), |i| {
                let (state, issue) = &tours[i];
                let odd = self.turn_is_odd((combien + i) as u8);
                let tour = Tour { ouvert: state, odd, dernier: false, noeuds: Self::NOEUDS_DE_BOUCLE, abandon: None };
                self.raconter_le_tour((i + 1) as u8, &tour, issue)
            })
        };
        SteadyState {
            opener: depuis(&boucle.ouverture, 0),
            cycle: depuis(&boucle.cycle, boucle.ouverture.len()),
            per_turn: (boucle.degats.0, boucle.cycle.len() as u32),
            states: boucle.etats,
            edges: 0,
            gave_up: None,
        }
    }

    /// La boucle par Howard, sur tout graphe sous [`Self::MAX_CYCLE_STATES`]
    /// et [`Self::MAX_CYCLE_EDGES`].
    ///
    /// Publique pour être confrontée à Karp sur les petits graphes, où les deux
    /// doivent trouver la même moyenne au point près. [`Self::steady_state`]
    /// ne l'appelle qu'au-delà des bornes de Karp.
    pub fn steady_state_howard(&self) -> SteadyState {
        self.chauffer(Self::MAX_CYCLE_STATES, Self::MAX_CYCLE_EDGES);
        self.boucle_howard()
    }

    /// [`Self::steady_state_howard`] sur un cache déjà chauffé.
    fn boucle_howard(&self) -> SteadyState {
        let g = match self.graphe_compact(Self::MAX_CYCLE_STATES, Self::MAX_CYCLE_EDGES) {
            Ok(g) => g,
            Err((gave_up, states, edges)) => return SteadyState::sans_boucle(gave_up, states, edges),
        };
        let (states, edges) = (g.noeuds.len(), g.vers.len());
        let graphe = howard::Graphe {
            debut: &g.debut,
            vers: &g.vers,
            poids: &g.poids,
        };
        let Some((pol, eta)) = howard::howard(&graphe, Self::MAX_HOWARD_ITERATIONS) else {
            return SteadyState::sans_boucle(GaveUp::NotConverged, states, edges);
        };
        // La politique suivie depuis le départ : l'ouverture, puis la boucle
        // où elle entre. Le premier nœud revu ferme la boucle.
        let mut position = vec![usize::MAX; states];
        let mut chemin: Vec<usize> = Vec::new();
        let mut u = 0;
        while position[u] == usize::MAX {
            position[u] = chemin.len();
            chemin.push(u);
            u = g.vers[pol[u] as usize] as usize;
        }
        let entree = position[u];
        let pas = |u: usize| -> (LoopNode, Outcome) {
            let node = g.noeuds[u];
            let (_, opened) = self.turn_start(&node.state, node.odd);
            let issue = self.turn_outcomes(&opened, node.odd)[g.issue[pol[u] as usize] as usize].1;
            (node, issue)
        };
        let opener: Walk = chemin[..entree].iter().map(|&u| pas(u)).collect();
        let cycle: Walk = chemin[entree..].iter().map(|&u| pas(u)).collect();
        let moyenne = eta[0];
        SteadyState {
            opener: self.plan_path(&opener),
            cycle: self.plan_path(&cycle),
            per_turn: (
                i64::try_from(moyenne.num).unwrap_or(i64::MAX),
                u32::try_from(moyenne.den).unwrap_or(u32::MAX),
            ),
            states,
            edges,
            gave_up: None,
        }
    }

    /// Le graphe entre tours en indices, pour Howard : seize octets par arête,
    /// au lieu de la centaine qu'une `Edge` porte avec ses deux états. `Err`
    /// dès qu'un plafond est franchi, avec ce qui a été compté jusque-là.
    fn graphe_compact(
        &self,
        max_etats: usize,
        max_aretes: usize,
    ) -> Result<GrapheCompact, (GaveUp, usize, usize)> {
        let depart = LoopNode {
            odd: self.turn_is_odd(0),
            state: self.initial_state(),
        };
        let mut index: Map<LoopNode, u32> = Map::default();
        index.insert(depart, 0);
        let mut g = GrapheCompact {
            noeuds: vec![depart],
            debut: vec![0],
            vers: Vec::new(),
            poids: Vec::new(),
            issue: Vec::new(),
        };
        let mut u = 0;
        while u < g.noeuds.len() {
            let node = g.noeuds[u];
            let (opening, opened) = self.turn_start(&node.state, node.odd);
            for (k, &(damage, outcome, _)) in self.turn_outcomes(&opened, node.odd).iter().enumerate() {
                let next = LoopNode {
                    odd: !node.odd,
                    state: self.advance(&opened, &outcome),
                };
                let v = *index.entry(next).or_insert_with(|| {
                    g.noeuds.push(next);
                    (g.noeuds.len() - 1) as u32
                });
                g.vers.push(v);
                g.poids.push((opening + damage).0);
                g.issue.push(k as u32);
            }
            g.debut.push(g.vers.len() as u32);
            if g.noeuds.len() > max_etats {
                return Err((GaveUp::TooManyStates, g.noeuds.len(), g.vers.len()));
            }
            if g.vers.len() > max_aretes {
                return Err((GaveUp::TooMuchWork, g.noeuds.len(), g.vers.len()));
            }
            u += 1;
        }
        Ok(g)
    }

    /// La boucle par Karp, sur un graphe complet sous ses bornes.
    fn karp(
        &self,
        order: &[LoopNode],
        edges: &Map<LoopNode, Vec<Edge>>,
        aretes: usize,
    ) -> SteadyState {
        let n = order.len();
        let index: Map<LoopNode, usize> = order
            .iter()
            .enumerate()
            .map(|(i, node)| (*node, i))
            .collect();

        // d[k][v]: heaviest walk of EXACTLY k edges from the source to v.
        // `None` where no such walk exists, which is not the same as a walk
        // worth nothing.
        const NONE: Option<i64> = None;
        let mut d = vec![vec![NONE; n]; n + 1];
        // Le prédécesseur qui réalise chaque d[k][v], pour pouvoir remonter le
        // chemin de n arêtes qui contient le cycle.
        let mut pred: Vec<Vec<Option<(usize, Outcome)>>> = vec![vec![None; n]; n + 1];
        d[0][0] = Some(0);
        for k in 1..=n {
            for (u, node) in order.iter().enumerate() {
                let Some(from) = d[k - 1][u] else { continue };
                for edge in &edges[node] {
                    let v = index[&edge.to];
                    let value = from + edge.damage.0;
                    if d[k][v].is_none_or(|current| value > current) {
                        d[k][v] = Some(value);
                        pred[k][v] = Some((u, edge.outcome));
                    }
                }
            }
        }

        // Karp: the best mean over all cycles is
        //   max over v of  min over k<n of  (d[n][v] - d[k][v]) / (n - k)
        // Compared as exact fractions: a rounded division here would pick the
        // wrong cycle whenever two are close, which is exactly when it matters.
        let mut best: Option<(i64, u32, usize)> = None;
        for v in 0..n {
            let Some(dn) = d[n][v] else { continue };
            let mut worst: Option<(i64, u32)> = None;
            for (k, row) in d.iter().enumerate().take(n) {
                let Some(dk) = row[v] else { continue };
                let num = dn - dk;
                let den = (n - k) as u32;
                let lower = worst.is_none_or(|(bn, bd)| {
                    i128::from(num) * i128::from(bd) < i128::from(bn) * i128::from(den)
                });
                if lower {
                    worst = Some((num, den));
                }
            }
            if let Some((num, den)) = worst {
                let better = best.is_none_or(|(bn, bd, _)| {
                    i128::from(num) * i128::from(bd) > i128::from(bn) * i128::from(den)
                });
                if better {
                    best = Some((num, den, v));
                }
            }
        }

        let Some((num, den, winner)) = best else {
            // No cycle at all: nothing repeats, so there is no steady state.
            // Ce n'est PAS un abandon : la recherche est allee au bout et n'a
            // rien trouve, d'ou `gave_up: None`.
            return SteadyState {
                opener: Vec::new(),
                cycle: Vec::new(),
                per_turn: (0, 1),
                states: n,
                edges: aretes,
                gave_up: None,
            };
        };

        let (opener_nodes, cycle_nodes) =
            self.trace_cycle(order, edges, (num, den), winner, &pred);
        SteadyState {
            opener: self.plan_path(&opener_nodes),
            cycle: self.plan_path(&cycle_nodes),
            per_turn: (num, den),
            states: n,
            edges: aretes,
            gave_up: None,
        }
    }
}

impl Engine {
    /// Split the graph into the cycle worth repeating and the walk that leads
    /// into it.
    ///
    /// Karp names a vertex whose heaviest n-edge walk ends on an optimal cycle.
    /// Walking that path backwards, the first vertex that repeats closes the
    /// cycle: everything between the two visits IS the cycle. Following tight
    /// edges forward from the SOURCE instead does not work, because the source
    /// need not lie on the cycle, and the walk can reach a vertex with no tight
    /// edge left to take.
    ///
    /// The opener is then the best way in: with every edge reweighted as
    /// `w * den - num`, every cycle has non-positive weight, so longest paths
    /// are well defined and one Bellman-Ford pass gives the walk from the
    /// starting state to whichever vertex of the cycle is worth entering at.
    fn trace_cycle(
        &self,
        order: &[LoopNode],
        edges: &Map<LoopNode, Vec<Edge>>,
        mean: (i64, u32),
        winner: usize,
        pred: &[Vec<Option<(usize, Outcome)>>],
    ) -> (Walk, Walk) {
        let n = order.len();
        let index: Map<LoopNode, usize> = order
            .iter()
            .enumerate()
            .map(|(i, node)| (*node, i))
            .collect();

        // Remonter le chemin de n arêtes aboutissant au sommet désigné.
        let mut walk: Vec<(usize, Outcome)> = Vec::new();
        let mut here = winner;
        for k in (1..=n).rev() {
            let Some((u, outcome)) = pred[k][here] else {
                break;
            };
            walk.push((u, outcome));
            here = u;
        }
        walk.reverse();

        // Le premier sommet qui se répète ferme le cycle. `walk` ne contient
        // que les sommets de départ de chaque arête : sur un graphe minuscule,
        // le cycle 0 → 1 → 0 laisse [0, 1], où rien ne se répète, et la
        // sentinelle rétablit la suite complète des sommets visités.
        let mut position: Vec<Option<usize>> = vec![None; n];
        let mut cycle: Walk = Vec::new();
        let sommets: Vec<usize> = walk
            .iter()
            .map(|(u, _)| *u)
            .chain(std::iter::once(winner))
            .collect();
        for (i, u) in sommets.iter().enumerate() {
            if let Some(debut) = position[*u] {
                cycle = walk[debut..i]
                    .iter()
                    .map(|(v, o)| (order[*v], *o))
                    .collect();
                break;
            }
            position[*u] = Some(i);
        }
        if cycle.is_empty() {
            return (Vec::new(), Vec::new());
        }

        // L'entrée du cycle, et le meilleur chemin depuis l'état de départ.
        let sur_le_cycle: Map<LoopNode, ()> = cycle.iter().map(|(node, _)| (*node, ())).collect();
        let (num, den) = (i128::from(mean.0), i128::from(mean.1));
        let ajuste = |d: Damage| i128::from(d.0) * den - num;

        let mut potentiel: Vec<Option<i128>> = vec![None; n];
        let mut venant_de: Vec<Option<(usize, Outcome)>> = vec![None; n];
        potentiel[0] = Some(0);
        for _ in 0..n {
            let mut change = false;
            for (u, node) in order.iter().enumerate() {
                let Some(ici) = potentiel[u] else { continue };
                for edge in &edges[node] {
                    let v = index[&edge.to];
                    let valeur = ici + ajuste(edge.damage);
                    if potentiel[v].is_none_or(|courant| valeur > courant) {
                        potentiel[v] = Some(valeur);
                        venant_de[v] = Some((u, edge.outcome));
                        change = true;
                    }
                }
            }
            if !change {
                break;
            }
        }

        // Le sommet du cycle où il vaut le mieux entrer.
        let entree = cycle
            .iter()
            .filter_map(|(node, _)| {
                let i = index[node];
                potentiel[i].map(|p| (p, i))
            })
            .max_by_key(|(p, _)| *p)
            .map(|(_, i)| i);

        let mut opener: Walk = Vec::new();
        if let Some(mut v) = entree {
            let mut vus = vec![false; n];
            while v != 0 && !vus[v] {
                vus[v] = true;
                let Some((u, outcome)) = venant_de[v] else {
                    break;
                };
                opener.push((order[u], outcome));
                v = u;
            }
            opener.reverse();
        }

        // Faire commencer le cycle là où l'opener y entre, pour que la lecture
        // suive l'ordre où les tours se jouent réellement.
        if let Some(v) = entree {
            if let Some(pos) = cycle.iter().position(|(node, _)| index[node] == v) {
                cycle.rotate_left(pos);
            }
        }
        let _ = sur_le_cycle;
        (opener, cycle)
    }

    /// Turn a walk through the graph into readable turns.
    fn plan_path(&self, path: &[(LoopNode, Outcome)]) -> Vec<TurnPlan> {
        self.raconter_chacun(path.len(), |i| {
            let (node, issue) = &path[i];
            let tour = Tour { ouvert: &node.state, odd: node.odd, dernier: false, noeuds: TOUS, abandon: None };
            self.raconter_le_tour((i + 1) as u8, &tour, issue)
        })
    }
}

/// L'avancement de la recherche en cours, pour l'interface. Un seul compteur
/// pour tout le processus suffit : il ne sert qu'à dessiner une barre,
/// l'interface ne lance jamais deux résolutions, et rien de ce que le moteur
/// calcule n'en dépend. Écrit par la recherche, lu par l'application.
pub static AVANCEMENT: Avancement = Avancement::NEUF;

/// La demande d'arrêt de la recherche en cours : un calcul peut durer des
/// minutes. Un seul drapeau pour tout le processus, comme [`AVANCEMENT`] ;
/// chaque résolution le remet à zéro en démarrant, pour qu'un arrêt demandé
/// trop tard ne tue pas la suivante. L'arrêt est coopératif : la recherche le
/// lit entre deux états, s'arrête en quelques dixièmes de seconde, et ne rend
/// rien plutôt qu'un demi-résultat.
pub static ARRET: Arret = Arret(AtomicBool::new(false));

#[derive(Debug)]
pub struct Arret(AtomicBool);

impl Arret {
    /// Demande l'arrêt de la recherche en cours, s'il y en a une.
    pub fn demander(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn oublier(&self) {
        self.0.store(false, Ordering::Relaxed);
    }

    /// L'arrêt a-t-il été demandé depuis le début de la dernière recherche ?
    pub fn demande(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Où en est la recherche : le tour exploré, sur combien, et ce qui a déjà été
/// visité dans ce tour.
#[derive(Debug)]
pub struct Avancement {
    tour: AtomicU32,
    tours: AtomicU32,
    faits: AtomicU32,
    a_faire: AtomicU32,
    etats: AtomicU64,
    en_cours: AtomicBool,
}

impl Avancement {
    const NEUF: Self = Self {
        tour: AtomicU32::new(0),
        tours: AtomicU32::new(0),
        faits: AtomicU32::new(0),
        a_faire: AtomicU32::new(0),
        etats: AtomicU64::new(0),
        en_cours: AtomicBool::new(false),
    };

    fn demarre(&self, tours: u32) {
        self.tours.store(tours.max(1), Ordering::Relaxed);
        self.tour.store(0, Ordering::Relaxed);
        self.faits.store(0, Ordering::Relaxed);
        self.a_faire.store(0, Ordering::Relaxed);
        self.etats.store(0, Ordering::Relaxed);
        self.en_cours.store(true, Ordering::Relaxed);
    }

    fn vague(&self, tour: u32, combien: usize) {
        self.tour.store(tour, Ordering::Relaxed);
        self.faits.store(0, Ordering::Relaxed);
        self.a_faire
            .store(u32::try_from(combien).unwrap_or(u32::MAX), Ordering::Relaxed);
    }

    fn un_de_plus(&self) {
        self.faits.fetch_add(1, Ordering::Relaxed);
        self.etats.fetch_add(1, Ordering::Relaxed);
    }

    fn termine(&self) {
        self.en_cours.store(false, Ordering::Relaxed);
    }

    /// Le tour en cours d'exploration, sur combien, combien d'états visités, et
    /// si une recherche tourne.
    ///
    /// La fraction vaut le tour commencé plus ce qui est fait dedans, sur
    /// l'horizon. Elle ne recule jamais et ne dépasse jamais un, la largeur
    /// d'abord parcourue s'arrêtant dès qu'elle n'ouvre plus rien de neuf.
    pub fn lire(&self) -> (u32, u32, f64, u64, bool) {
        let tours = self.tours.load(Ordering::Relaxed).max(1);
        let tour = self.tour.load(Ordering::Relaxed);
        let a_faire = self.a_faire.load(Ordering::Relaxed);
        let faits = self.faits.load(Ordering::Relaxed);
        let dedans = if a_faire == 0 {
            0.0
        } else {
            f64::from(faits.min(a_faire)) / f64::from(a_faire)
        };
        let fraction = ((f64::from(tour) + dedans) / f64::from(tours)).clamp(0.0, 1.0);
        (
            tour + 1,
            tours,
            fraction,
            self.etats.load(Ordering::Relaxed),
            self.en_cours.load(Ordering::Relaxed),
        )
    }
}

impl Engine {
    /// Les fils d'une recherche. `DOFUS_MONOFIL` force la version séquentielle, pour
    /// mesurer ce que le parallélisme rend réellement.
    fn fils(&self) -> usize {
        if std::env::var_os("DOFUS_MONOFIL").is_some() {
            return 1;
        }
        std::thread::available_parallelism().map_or(1, |n| n.get()).min(16)
    }

    /// Les tours de chaque état atteignable, en largeur depuis l'ouverture, laissés au
    /// cache pour la boucle. Faux au-delà de ce nombre d'états ou d'arêtes.
    fn chauffer(&self, max_etats: usize, max_aretes: usize) -> bool {
        let fils = self.fils();
        let mut vus: std::collections::HashSet<(State, bool)> = std::collections::HashSet::new();
        let depart = (self.initial_state(), self.turn_is_odd(0));
        let mut vague = vec![depart];
        vus.insert(depart);
        // Par lots qui doublent : une vague porte des milliers d'états, et les
        // premiers suffisent souvent à passer le plafond.
        let mut lot = Self::PREMIER_LOT;
        let mut aretes = 0usize;
        while !vague.is_empty() {
            let mut suivante = Vec::new();
            let mut reste = &vague[..];
            while !reste.is_empty() {
                let (travail, suite) = reste.split_at(lot.min(reste.len()));
                reste = suite;
                if travail.len() == lot {
                    lot = lot.saturating_mul(2);
                }
                if self.chercher_les_tours(travail, false, TOUS, fils, false, false).is_none() {
                    return false;
                }
                for (etat, odd) in travail {
                    let (_, ouvert) = self.turn_start(etat, *odd);
                    let issues = self.turn_outcomes(&ouvert, *odd);
                    aretes += issues.len();
                    for &(_, issue, _) in issues.iter() {
                        let prochain = (self.advance(&ouvert, &issue), !odd);
                        if vus.insert(prochain) {
                            suivante.push(prochain);
                        }
                    }
                }
                if vus.len() > max_etats || aretes > max_aretes {
                    return false;
                }
            }
            vague = suivante;
        }
        true
    }

    /// Les tours possibles depuis chacun de ces états, laissés au cache. `None` si on
    /// l'interrompt. `dernier` : voir [`Self::fins_du_tour`].
    fn chercher_les_tours(
        &self,
        travail: &[(State, bool)],
        dernier: bool,
        noeuds: usize,
        fils: usize,
        annulable: bool,
        suivi: bool,
    ) -> Option<()> {
        // Un tour qu'un autre fil cherche passe après ceux que personne ne cherche.
        let mut reste = travail.to_vec();
        for attendre in [false, true] {
            let faits = partager(reste.len(), fils, |i, _| {
                // L'arrêt se lit ici, et pas seulement entre les vagues : une vague porte
                // des milliers d'états.
                if self.interrompre(annulable) {
                    return None;
                }
                let (etat, odd) = reste[i];
                let (_, ouvert) = self.turn_start(&etat, odd);
                let abandon = Some(annulable);
                let fait = self.fins_deja_cherchees(&ouvert, odd, dernier, noeuds, attendre, abandon).is_some();
                if !fait && self.interrompre(annulable) {
                    return None;
                }
                if fait && suivi {
                    AVANCEMENT.un_de_plus();
                }
                Some(fait)
            })?;
            let mut faits = faits.into_iter();
            reste.retain(|_| faits.next() == Some(false));
        }
        Some(())
    }
}

/// Fait ces calculs sur plusieurs fils et rend leurs résultats dans l'ordre, ou `None` si
/// l'un d'eux rend `None`. Chacun reçoit son rang, et les fils qu'il peut occuper à son tour.
///
/// Une file partagée plutôt qu'un découpage par fil : deux recherches n'ont aucune raison de
/// coûter pareil, et celui qui reçoit la part contenant la plus lourde ferait attendre les
/// autres. Chaque fil prend le calcul suivant quand il a fini le précédent.
fn partager<T: Send>(
    combien: usize,
    fils: usize,
    calcul: impl Fn(usize, usize) -> Option<T> + Sync,
) -> Option<Vec<T>> {
    if fils <= 1 || combien <= 1 {
        return (0..combien).map(|i| calcul(i, fils)).collect();
    }
    let chacun = (fils / combien).max(1);
    let curseur = std::sync::atomic::AtomicUsize::new(0);
    let ouvrier = || {
        let mut faits = Vec::new();
        loop {
            let i = curseur.fetch_add(1, Ordering::Relaxed);
            if i >= combien {
                return Some(faits);
            }
            faits.push((i, calcul(i, chacun)?));
        }
    };
    std::thread::scope(|portee| {
        let ouvriers: Vec<_> = (0..fils.min(combien)).map(|_| portee.spawn(&ouvrier)).collect();
        let mut faits = Vec::with_capacity(combien);
        for fil in ouvriers {
            faits.extend(fil.join().expect("un fil de recherche s'est interrompu")?);
        }
        faits.sort_unstable_by_key(|(i, _)| *i);
        Some(faits.into_iter().map(|(_, fait)| fait).collect())
    })
}

#[cfg(test)]
mod seuil_critique {
    use super::*;

    /// Le seuil est une marche, pas une pente.
    ///
    /// Deux builds du meme cote du seuil recoivent la MEME magnitude, quel que
    /// soit l'ecart entre leurs taux. Tester cela sur des totaux de rotation ne
    /// marche pas : le taux de critique pese aussi sur les lignes de degats,
    /// qui varient continument. C'est la regle elle-meme qu'il faut interroger.
    #[test]
    fn le_seuil_est_une_marche() {
        let seuil = dofus_ruleset::CRITICAL_EFFECT_THRESHOLD;
        for taux in [0, 10, 40, seuil - 1] {
            assert_eq!(
                magnitude(250, Some(300), CritRate::from_percent(taux)),
                250,
                "a {taux} % de critique, sous le seuil de {seuil} %, la valeur normale s'applique"
            );
        }
        for taux in [seuil, seuil + 5, 100] {
            assert_eq!(
                magnitude(250, Some(300), CritRate::from_percent(taux)),
                300,
                "a {taux} % de critique, au seuil de {seuil} % ou au-dessus, la valeur critique s'applique"
            );
        }
    }

    /// Sans valeur critique dans les donnees, le taux ne change rien.
    #[test]
    fn sans_valeur_critique_le_taux_ne_change_rien() {
        for taux in [0, 50, 100] {
            assert_eq!(magnitude(250, None, CritRate::from_percent(taux)), 250);
        }
    }

    /// Un sort qui ne peut pas critiquer prend la valeur normale, meme si le
    /// build est a 100 % de critique.
    #[test]
    fn un_sort_sans_critique_prend_la_valeur_normale() {
        assert_eq!(magnitude(250, Some(300), CritRate::NEVER), 250);
    }
}

/// One row of a spell's damage table, as a player reads it.
#[derive(Clone, Debug)]
pub struct DamageRow {
    /// How many charges of the spell's own stack are held. Zero is the plain
    /// cast.
    pub charges: u8,
    /// Which resource those charges are of, for the label.
    pub resource: Option<String>,
    /// Damage range on a normal hit, summed across every line, after the
    /// build's stats and the target's resistance.
    pub normal: (i64, i64),
    /// Same on a critical hit. `None` when the spell cannot critical.
    pub critical: Option<(i64, i64)>,
    /// The same figures split by element, in the order the lines are declared.
    /// A spell striking in four elements at once, like the Xelor's Glas, reads
    /// as a single total otherwise, and the total says nothing about which
    /// resistance is going to eat it.
    pub by_element: Vec<ElementRow>,
}

/// Ce qu'un état frappe à chaque coup, sur ce build. Voir
/// [`Engine::state_damage_table`].
#[derive(Clone, Debug)]
pub struct StateDamageRow {
    /// L'état, par son identifiant dans les règles.
    pub state: String,
    /// La place de la détente parmi les `while_present` de l'état.
    pub effect: usize,
    /// Le taux de critique de ces coups, en pour mille.
    pub crit_permille: i32,
    pub normal: (i64, i64),
    pub critical: Option<(i64, i64)>,
    pub by_element: Vec<ElementRow>,
}

/// Ce qu'une frappe différée inflige à son échéance, sur ce build. Voir
/// [`Engine::scheduled_damage_table`].
#[derive(Clone, Debug)]
pub struct ScheduledDamageRow {
    /// Le nombre de tours entre le lancer et le coup.
    pub delay: u8,
    /// Le taux de critique du coup, en pour mille.
    pub crit_permille: i32,
    pub normal: (i64, i64),
    pub critical: Option<(i64, i64)>,
    pub by_element: Vec<ElementRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementRow {
    pub element: Element,
    pub normal: (i64, i64),
    pub critical: Option<(i64, i64)>,
}

impl Engine {
    /// Les conditions d'un lancer qui ne tiennent qu'aux compteurs : ni le
    /// coût, ni les limites de lancers, ni les délais.
    #[inline]
    fn conditions_tiennent(&self, spell: &Spell, res: &[u8; MAX_RESOURCES]) -> bool {
        if let Some(exigence) = spell.requires {
            if !exigence.tient(res) {
                return false;
            }
        }
        // La condition de lancement de la donnée, sur les états du lanceur.
        if let Some(critere) = &spell.critere {
            if !critere.tient(res) {
                return false;
            }
        }
        // L'inverse : interdit tant que la ressource est la. Le Feca qui
        // vient de poser un glyphe elementaire porte l'Hypoglyphe, et les
        // sept autres glyphes lui sont fermes jusqu'a la fin du tour.
        if let Some(r) = spell.blocked_by {
            if res[r] > 0 {
                return false;
            }
        }
        // Plus de cible pour ce mode : tous les ennemis portent déjà ce
        // que le sort pose.
        if let Some(r) = spell.bloque_au_plafond {
            if i32::from(res[r]) + spell.places > i32::from(self.resources[r].max) {
                return false;
            }
        }
        if let Some((a, b)) = spell.exige_surplus {
            if i32::from(res[a]) < i32::from(res[b]) + spell.places {
                return false;
            }
        }
        true
    }

    /// Ce sort se lance-t-il, ces compteurs valant ce qu'on donne et les autres
    /// leur valeur de départ ?
    ///
    /// Les mêmes conditions que la recherche, par la même fonction : exigence,
    /// condition de lancement de la donnée, blocages. Ni le coût, ni les
    /// limites de lancers, ni les délais, qui dépendent du tour. Un sort à
    /// modes se lance si l'un d'eux le peut. `None` pour un sort hors du deck
    /// ou un compteur inconnu.
    pub fn lancable(&self, spell_id: &str, compteurs: &[(&str, u8)]) -> Option<bool> {
        let mut res = [0u8; MAX_RESOURCES];
        for (i, r) in self.resources.iter().enumerate() {
            res[i] = r.default;
        }
        for (nom, v) in compteurs {
            let i = self.resources.iter().position(|r| r.label == *nom)?;
            res[i] = *v;
        }
        let mut modes = self.spells.iter().filter(|s| s.id == spell_id).peekable();
        modes.peek()?;
        Some(modes.any(|s| self.conditions_tiennent(s, &res)))
    }

    /// Les sorts que le moteur a reellement compiles, dans l'ordre du deck.
    pub fn spell_ids(&self) -> Vec<&str> {
        // Un sort à modes est compilé une fois par mode, sous le même
        // identifiant : il ne se nomme qu'une fois.
        let mut ids: Vec<&str> = Vec::new();
        for s in &self.spells {
            if !ids.contains(&s.id.as_str()) {
                ids.push(s.id.as_str());
            }
        }
        ids
    }

    /// Les fourchettes de ces lignes sur ce build, normale et critique, et
    /// leur partage par élément : le calcul d'une ligne de
    /// [`Engine::damage_table`], sorti pour servir aussi aux coups des états.
    /// `deja` : voir [`SousLesEtats::mult`].
    fn fourchettes(
        &self,
        lines: &[Line],
        peut_crit: bool,
        etats: &SousLesEtats,
        res: &[u8; MAX_RESOURCES],
        mut deja: bool,
    ) -> ((i64, i64), Option<(i64, i64)>, Vec<ElementRow>) {
        let mut peut_crit = peut_crit;
        // Chaque ligne active : son élément, son tirage, ses fourchettes
        // normale et critique.
        let mut coups: Vec<(Element, Option<(usize, usize)>, Option<(i64, i64)>, Option<(i64, i64)>)> = Vec::new();
        for line in lines {
            if !ligne_active(line, res) {
                continue;
            }
            // Une ligne qui se repete par point de ressource ne frappe
            // pas quand il n'y en a aucun, et frappe N fois sinon.
            let repetitions = repetitions(line, res);
            if repetitions == 0 {
                continue;
            }
            // Des dégâts en pourcentage de vie : un seul montant, critique ou non.
            if let Some(valeur) = line.brut {
                let coup = raw_line(valeur, line.element, &etats.resistance).0 / SCALE * repetitions;
                coups.push((
                    line.element,
                    line.tirage.map(|t| (t.groupe, t.issue)),
                    Some((coup, coup)),
                    Some((coup, coup)),
                ));
                deja |= line.invocation.is_none();
                continue;
            }
            let bonus = bonus_de_base(line, res) + etats.flat_base;
            let transmis = line.invocation.map(|f| profil_transmis(&etats.repos, f));
            let profil = transmis.as_ref().unwrap_or(&etats.profile);
            let propre = dommages_propres(line, profil);
            let profil = propre.as_ref().unwrap_or(profil);
            // Le premier coup, puis les suivants.
            let coups_de = |r: (i32, i32), critique: bool| {
                let jet = etats.jet(line, r, bonus);
                let l = SpellLine { element: line.element, normal: jet, critical: jet };
                let un = |deja| {
                    dofus_damage::range(&l, profil, etats.mult(line, deja), critique, &etats.resistance)
                };
                let ((a, b), (c, d)) = (un(deja), un(true));
                (a + c * (repetitions - 1), b + d * (repetitions - 1))
            };
            let normale = line.normal.map(|r| coups_de(r, false));
            // Une ligne sans critique vaut, sur un coup critique, son jet normal.
            let sans_critique = line.sans_critique || line.crit == Some(CritRate::NEVER);
            let critique = if sans_critique { line.normal } else { line.critical };
            let critique = match critique {
                Some(r) if peut_crit => Some(coups_de(r, !sans_critique)),
                _ => {
                    peut_crit = false;
                    None
                }
            };
            coups.push((line.element, line.tirage.map(|t| (t.groupe, t.issue)), normale, critique));
            deja |= line.invocation.is_none();
        }
        // Les issues d'un tirage ne s'additionnent pas : le sort n'en joue
        // qu'une. Les lignes d'une même issue, elles, partent ensemble et
        // s'additionnent ; le tirage prend l'étendue de ses issues, de la plus
        // basse à la plus haute. Chaque élément de même, sur les issues qui le
        // portent.
        let ajouter = |a: Option<(i64, i64)>, b: Option<(i64, i64)>| match (a, b) {
            (Some(a), Some(b)) => Some((a.0 + b.0, a.1 + b.1)),
            (a, b) => a.or(b),
        };
        let etendre = |a: Option<(i64, i64)>, b: Option<(i64, i64)>| match (a, b) {
            (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
            (a, b) => a.or(b),
        };
        type Fourchettes = (Option<(i64, i64)>, Option<(i64, i64)>);
        // Réunit des entrées par clé, en gardant l'ordre de première vue.
        fn reunir<K: PartialEq + Copy>(
            entrees: impl Iterator<Item = (K, Fourchettes)>,
            f: impl Fn(Option<(i64, i64)>, Option<(i64, i64)>) -> Option<(i64, i64)>,
        ) -> Vec<(K, Fourchettes)> {
            let mut out: Vec<(K, Fourchettes)> = Vec::new();
            for (k, (n, c)) in entrees {
                match out.iter_mut().find(|(x, _)| *x == k) {
                    Some((_, (xn, xc))) => {
                        *xn = f(*xn, n);
                        *xc = f(*xc, c);
                    }
                    None => out.push((k, (n, c))),
                }
            }
            out
        }
        // Chaque issue additionne ses lignes ; les lignes hors tirage
        // s'additionnent entre elles, par élément.
        let par_issue = reunir(coups.iter().map(|&(e, t, n, c)| ((e, t), (n, c))), ajouter);
        // Chaque tirage prend, élément par élément puis en tout, l'étendue de
        // ses issues.
        let par_tirage = reunir(
            par_issue.iter().filter_map(|((e, t), nc)| t.map(|(g, i)| ((*e, g, i), *nc))),
            ajouter,
        );
        let etendue_par_element = reunir(par_tirage.iter().map(|((e, g, _), nc)| ((*e, *g), *nc)), etendre);
        let par_issue_en_tout = reunir(par_tirage.iter().map(|((_, g, i), nc)| ((*g, *i), *nc)), ajouter);
        let etendue = reunir(par_issue_en_tout.iter().map(|((g, _), nc)| (*g, *nc)), etendre);
        let mut normal = (0i64, 0i64);
        let mut critical = (0i64, 0i64);
        let hors_tirage = par_issue.iter().filter(|((_, t), _)| t.is_none()).map(|(_, nc)| *nc);
        for (n, c) in hors_tirage.chain(etendue.iter().map(|(_, nc)| *nc)) {
            if let Some((a, b)) = n {
                normal = (normal.0 + a, normal.1 + b);
            }
            if let Some((a, b)) = c {
                critical = (critical.0 + a, critical.1 + b);
            }
        }
        // Par élément, dans l'ordre des lignes : chaque tirage une fois, à son
        // étendue. Une zone qui répète produit deux lignes du même élément :
        // elles se cumulent sur une seule entrée, sinon l'infobulle afficherait
        // deux fois « Feu ».
        let mut vus: Vec<(Element, usize)> = Vec::new();
        let mut entrees: Vec<(Element, Fourchettes)> = Vec::new();
        for ((e, t), nc) in &par_issue {
            match t {
                None => entrees.push((*e, *nc)),
                Some((g, _)) if !vus.contains(&(*e, *g)) => {
                    vus.push((*e, *g));
                    if let Some((_, x)) = etendue_par_element.iter().find(|(k, _)| *k == (*e, *g)) {
                        entrees.push((*e, *x));
                    }
                }
                Some(_) => {}
            }
        }
        let mut par_element: Vec<ElementRow> = Vec::new();
        for (element, (n, c)) in entrees {
            if let Some((a, b)) = n {
                match par_element.iter_mut().find(|e| e.element == element) {
                    Some(e) => {
                        e.normal.0 += a;
                        e.normal.1 += b;
                    }
                    None => par_element.push(ElementRow {
                        element,
                        normal: (a, b),
                        critical: None,
                    }),
                }
            }
            if let Some((a, b)) = c {
                if let Some(e) = par_element.iter_mut().find(|e| e.element == element) {
                    match &mut e.critical {
                        Some(x) => {
                            x.0 += a;
                            x.1 += b;
                        }
                        None => e.critical = Some((a, b)),
                    }
                }
            }
        }
        if !peut_crit {
            for e in &mut par_element {
                e.critical = None;
            }
        }
        (normal, peut_crit.then_some(critical), par_element)
    }

    /// Les coups des états que ce sort pose, détente par détente, au palier de
    /// base : l'état tout juste posé, à un cran. Un poison, un glyphe, une
    /// Sentence : le sort qui les pose n'a souvent aucune ligne à lui, et sa
    /// [`Engine::damage_table`] est vide. Une détente qui ne fait que monter son état
    /// n'est pas un coup, et le même coup parti d'un objet n'en est pas un second.
    ///
    /// Le multiplicateur est celui qu'`Engine::new` donne aux détentes : les
    /// modificateurs des tours impairs, et le contexte d'un lancer à la
    /// position habituelle du joueur, un état n'ayant pas de portée à lui. Posé sur
    /// l'ennemi, l'état garde les bonus que le joueur déclare. Un
    /// test vérifie, sur toutes les classes, que le montant que la rotation
    /// compte à chaque coup tombe au milieu de la fourchette affichée.
    pub fn state_damage_table(&self, spell_id: &str) -> Vec<StateDamageRow> {
        let depart = self.initial_state().res;
        self.state_triggers
            .iter()
            .filter(|t| t.source == spell_id && t.lines.iter().any(|l| l.jette != Some(Jet::Objet)))
            .map(|t| {
                let mut gardes = [0u8; MAX_RESOURCES];
                t.bonus.iter().flatten().for_each(|&r| gardes[r] = depart[r]);
                let etats = self.hors_du_lancer(true, &gardes);
                let critique = taux_sous_les_etats(t.crit_rate, t.crit_rate != CritRate::NEVER, &gardes, &self.resources);
                // Un réglage du joueur que ses lignes lisent garde sa valeur, comme
                // dans la rotation : les Piliers de la Terre restés intacts.
                let mut res = [0u8; MAX_RESOURCES];
                for (i, valeur) in &self.declares {
                    res[*i] = *valeur;
                }
                res[t.state] = 1;
                // Éteint à zéro par le compteur qu'il lit (la Fiole vide), un coup se lit à la
                // valeur qui frappe le plus.
                if let Some(lu) = t.palier.filter(|_| !t.lines.iter().any(|l| ligne_active(l, &res))) {
                    let frappe = |v: &u8| t.damage_odd.get(usize::from(*v)).copied();
                    res[lu] = (0..=self.resources[lu].max).rev().max_by_key(frappe).unwrap_or(0);
                }
                let (normal, critical, by_element) =
                    self.fourchettes(&t.lines, t.crit_rate != CritRate::NEVER, &etats, &res, false);
                StateDamageRow {
                    state: self.resources[t.state].label.clone(),
                    effect: t.effect,
                    crit_permille: critique.permille(),
                    normal,
                    critical,
                    by_element,
                }
            })
            .collect()
    }

    /// Les frappes que ce sort remet à plus tard, dans l'ordre où ses règles les
    /// écrivent, pour un lancer au premier tour. Une charge qui ne pose qu'un
    /// compteur n'en est pas une.
    pub fn scheduled_damage_table(&self, spell_id: &str) -> Vec<ScheduledDamageRow> {
        self.schedules
            .iter()
            .filter(|s| s.source == spell_id && !s.lines.is_empty())
            .map(|s| {
                let etats = self.hors_du_lancer(s.delay % 2 == 0, &[0u8; MAX_RESOURCES]);
                let (normal, critical, by_element) = self.fourchettes(
                    &s.lines,
                    s.crit_rate != CritRate::NEVER,
                    &etats,
                    &[0u8; MAX_RESOURCES],
                    false,
                );
                ScheduledDamageRow {
                    delay: s.delay,
                    crit_permille: s.crit_rate.permille(),
                    normal,
                    critical,
                    by_element,
                }
            })
            .collect()
    }

    /// Le contexte d'un coup qui tombe hors d'un lancer, celui d'un état ou d'une
    /// frappe différée, à un tour impair ou pair, sous ces seuls compteurs.
    fn hors_du_lancer(&self, impair: bool, res: &[u8; MAX_RESOURCES]) -> SousLesEtats {
        let absent = if impair { When::EvenTurns } else { When::OddTurns };
        let percents: Vec<u32> = self
            .build
            .modifiers
            .iter()
            .filter(|m| m.when != absent)
            .map(|m| m.percent)
            .collect();
        let lancer = CastContext {
            delivery: Delivery::Spell,
            reach: self.scenario.reach,
        };
        let context = FinalMultiplier::for_cast(&self.build.profile, &self.scenario.resistance, lancer);
        let mult = FinalMultiplier::from_percents(&percents).and(context);
        sous_les_etats(res, mult, &self.build.profile, &self.scenario.resistance, &self.resources, lancer)
    }

    /// Le taux d'un lancer à `taux`, relevé par les états du départ du combat comme
    /// dans la rotation : la Bellaura Turquoise en ajoute dix.
    pub fn taux_au_depart(&self, taux: CritRate) -> CritRate {
        taux_sous_les_etats(taux, true, &self.initial_state().res, &self.resources)
    }

    /// What each spell actually hits for on this build, charge by charge: the
    /// computed damage after characteristics, damage bonuses, multipliers and
    /// resistance, normal and critical side by side. Charges are enumerated over
    /// the spell's own stack, the resource its lines read; a spell without one
    /// gets a single row. A spell that strikes in none of them gets no table.
    pub fn damage_table(&self, spell_id: &str) -> Vec<DamageRow> {
        let Some(spell) = self.spells.iter().find(|s| s.id == spell_id) else {
            return Vec::new();
        };
        // Ce que prend la cible : une ligne `autour` ne la frappe pas, ni celle qui attend
        // plusieurs ennemis dans l'aura.
        let lignes: Vec<Line> =
            spell.lines.iter().filter(|l| !l.autour && !l.par_cible.is_empty()).cloned().collect();
        // A spell with no damage line of its own gets no table. The Xelor's
        // Aiguille is the case: it carries `lines: []` and hits through the
        // state it applies, so a table would read "Dégâts 0 - 0" where the
        // honest answer is that the damage is not the spell's own.
        if !lignes.iter().any(|l| l.normal.is_some() || l.brut.is_some_and(|v| v > 0)) {
            return Vec::new();
        }

        // The resource this spell's own damage reads. Only its own stack is
        // enumerated; a build-wide buff belongs to the build, not to the row.
        // `while_resource` compte au même titre que les deux autres : le
        // Carnavalo du Zobal a deux lignes, 24-28 « Lanceur sans
        // Psychopathe » et 39-43 « Lanceur sous Psychopathe ». Une carte en main n'est
        // pas une charge.
        let cartes: Vec<usize> = self.poker.iter().flat_map(|p| p.compteurs()).collect();
        // Ce que le lanceur jette non plus : la table dit l'ennemi jeté.
        let jetes = lignes.iter().filter(|l| l.jette.is_some()).flat_map(|l| &l.active_at);
        let jetes: Vec<usize> = jetes.flat_map(|(rs, ..)| rs.iter().copied()).collect();
        let lus: Vec<usize> = lignes
            .iter()
            .flat_map(|l| {
                l.per_resource
                    .iter()
                    .map(|(r, _)| *r)
                    .chain(l.steps.iter().map(|(r, _)| *r))
                    .chain(l.while_resource.iter().map(|(r, _)| *r))
                    .chain(l.repeats_per.iter().copied())
                    .chain(l.plafond_cibles.iter().copied())
                    .chain(l.active_at.iter().flat_map(|(rs, ..)| rs.iter().copied()))
            })
            .filter(|r| !cartes.contains(r) && !jetes.contains(r))
            .collect();
        let propre = lus.first().copied();
        // Un lancer qui passe d'un compteur à l'autre vaut une charge à chaque tour où le
        // sort le lit.
        let suite = std::iter::successors(propre, |&r| self.resources[r].glisse_vers).take(self.resources.len());
        let maillons: Vec<usize> = suite.filter(|r| lus.contains(r)).collect();
        let par_maillon = maillons.len() > 1 && maillons.iter().all(|&r| self.resources[r].max == 1);

        let (etats, depart) = self.au_premier_lancer(spell);
        let max_charges = if par_maillon { maillons.len() as u8 } else { propre.map_or(0, |r| self.resources[r].max) };
        let table: Vec<DamageRow> = (0..=max_charges)
            .map(|charges| {
                let mut res = depart;
                if par_maillon {
                    maillons.iter().take(charges.into()).for_each(|&r| res[r] = 1);
                } else if let Some(r) = propre {
                    res[r] = charges;
                }
                let (normal, critical, by_element) =
                    self.fourchettes(&lignes, spell.crit_rate != CritRate::NEVER, &etats, &res, false);
                DamageRow {
                    charges,
                    resource: propre.map(|r| self.resources[r].label.clone()),
                    normal,
                    critical,
                    by_element,
                }
            })
            .collect();
        if table.iter().all(|r| r.by_element.is_empty()) {
            return Vec::new();
        }
        table
    }

    /// Ce que prend, sans charge, un ennemi que seule une ligne `autour` du sort atteint :
    /// la fourchette normale, et la critique si elle peut l'être.
    pub fn damage_around(&self, spell_id: &str) -> Option<((i64, i64), Option<(i64, i64)>)> {
        let spell = self.spells.iter().find(|s| s.id == spell_id)?;
        let lignes: Vec<Line> = spell.lines.iter().filter(|l| l.autour).cloned().collect();
        let (etats, depart) = self.au_premier_lancer(spell);
        let (normal, critical, by_element) =
            self.fourchettes(&lignes, spell.crit_rate != CritRate::NEVER, &etats, &depart, false);
        (!by_element.is_empty()).then_some((normal, critical))
    }

    /// Le contexte d'un lancer de ce sort au premier tour, et les compteurs au départ du
    /// combat : ceux que le joueur déclare et que la rotation repose à chaque tour (la
    /// Bellaura d'une lignée), les autres à leur défaut. Ils lèvent chaque ligne comme dans
    /// la rotation.
    fn au_premier_lancer(&self, spell: &Spell) -> (SousLesEtats, [u8; MAX_RESOURCES]) {
        let lancer = CastContext {
            delivery: if spell.arme { Delivery::Weapon } else { Delivery::Spell },
            reach: reach_for(spell.range, self.scenario.reach),
        };
        let context = FinalMultiplier::for_cast(&self.build.profile, &self.scenario.resistance, lancer);
        let percents: Vec<u32> = self
            .build
            .modifiers
            .iter()
            .filter(|m| m.when != When::EvenTurns)
            .map(|m| m.percent)
            .collect();
        let mult = FinalMultiplier::from_percents(&percents).and(context);
        let depart = self.initial_state().res;
        let etats = sous_les_etats(
            &depart,
            mult,
            &self.build.profile,
            &self.scenario.resistance,
            &self.resources,
            lancer,
        );
        (etats, depart)
    }
}

#[cfg(test)]
mod coups_d_etat {
    //! Les fourchettes d'un coup d'état, que KrozZone affiche, et le montant
    //! que la rotation compte à chaque coup sortent du même calcul.
    use super::*;
    use dofus_damage::ElementStats;
    use dofus_ruleset::{snapshot::Snapshot, Effect as Eff, Ruleset};

    pub(crate) const CLASSES: &[(&str, u32)] = &[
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

    /// Un moteur sans critique, au build qui porte de tout ce qui lève un coup :
    /// Puissance, caractéristiques, dommages, pourcentages, et deux
    /// multiplicateurs, dont un des tours impairs seulement.
    pub(crate) fn banc(rs: &Ruleset, deck: &[String], horizon: u8, dominance: bool) -> Result<Engine, EngineError> {
        banc_sur(1, rs, deck, horizon, dominance)
    }

    fn banc_sur(
        targets: u8,
        rs: &Ruleset,
        deck: &[String],
        horizon: u8,
        dominance: bool,
    ) -> Result<Engine, EngineError> {
        let build = Build {
            name: "banc".into(),
            profile: DamageProfile {
                power: 200,
                percent_spell: 15,
                percent_ranged: 20,
                elements: [ElementStats {
                    characteristic: 700,
                    flat_damage: 90,
                }; 5],
                ..Default::default()
            },
            base_ap: 12,
            base_mp: 3,
            crit_bonus_percent: -200,
            modifiers: vec![
                BuildModifier {
                    id: "banc".into(),
                    percent: 110,
                    when: When::Always,
                },
                BuildModifier {
                    id: "impairs".into(),
                    percent: 120,
                    when: When::OddTurns,
                },
            ],
            deck: deck.to_vec(),
        };
        let scenario = Scenario {
            poussees_bloquees: false,
            horizon,
            pm_depenses: 0,
            etalement: 0,
            placement: None,
            // Les réglages à zéro par défaut, à leur plafond : un coup qui les
            // attend se compare aussi.
            etats_declares: rs
                .resources
                .iter()
                .filter(|r| r.declared_by_player && r.default == 0)
                .map(|r| (r.id.clone(), r.max))
                .collect(),
            targets,
            starting_turn_is_odd: true,
            resistance: Resistance::NONE,
            budgets: vec![],
            dominance,
            prune_spells: false,
            mode: Mode::Expected,
            reach: Reach::Ranged,
        };
        Engine::new(rs, build, scenario)
    }

    /// Sans critique, le montant qu'une détente vaut dans la rotation tombe au
    /// milieu de la fourchette que la table donne, à un point près d'arrondi,
    /// pour chaque sort de toutes les classes qui pose un état qui frappe. Le
    /// build porte des dommages aux sorts, à distance et un multiplicateur :
    /// un chemin qui en oublierait un s'écarterait de plusieurs points.
    #[test]
    fn le_coup_affiche_est_celui_que_la_rotation_compte() {
        let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut vus = 0;
        for (classe, breed) in CLASSES {
            let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml"))
                .unwrap_or_else(|e| panic!("{e}"));
            let snap =
                Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
            rs.merge_snapshot(&snap);
            let frappe = |id: &str| {
                rs.resources.iter().any(|r| r.id == id && !r.while_present.is_empty())
            };
            let deck: Vec<String> = rs
                .spells
                .iter()
                .filter(|s| {
                    s.effects
                        .iter()
                        .any(|e| matches!(e, Eff::Gain { resource, .. } if frappe(resource)))
                })
                .map(|s| s.id.clone())
                .collect();
            if deck.is_empty() {
                continue;
            }
            let sur = |n| banc_sur(n, &rs, &deck, 1, true).unwrap_or_else(|e| panic!("{classe} : {e}"));
            let (seul, a_deux) = (sur(1), sur(2));
            for (id, moteur) in deck.iter().flat_map(|id| [(id, &seul), (id, &a_deux)]) {
                let table = moteur.state_damage_table(id);
                assert!(!table.is_empty(), "{classe} : {id} pose un état qui frappe, sans coup");
                for row in table {
                    let t = moteur
                        .state_triggers
                        .iter()
                        .find(|t| {
                            t.source == *id
                                && t.effect == row.effect
                                && moteur.resources[t.state].label == row.state
                        })
                        .expect("la ligne vient d'une détente");
                    // Un éclat autour du porteur a besoin d'un autre ennemi, que les autres
                    // coups compteraient en plus.
                    let autour = t.lines.iter().any(|l| l.autour);
                    if autour != std::ptr::eq(moteur, &a_deux) {
                        assert!(!autour || t.damage_odd.iter().all(|d| *d == Damage::ZERO), "{classe} : {id}");
                        continue;
                    }
                    let k = t.palier.map_or(0, |r| {
                        if r == t.state {
                            1
                        } else {
                            moteur.declares.iter().find(|(d, _)| *d == r).map_or(0, |(_, v)| usize::from(*v))
                        }
                    });
                    let au_cran = |k: usize| {
                        let mut res = moteur.initial_state().res;
                        t.palier.into_iter().for_each(|r| res[r] = k as u8);
                        moteur.coup_pose(t, &res, true)
                    };
                    let compte = Some(au_cran(k.min(t.damage_odd.len() - 1))).filter(|d| *d != Damage::ZERO);
                    let compte = compte.or((0..t.damage_odd.len()).map(au_cran).max()).unwrap().as_f64();
                    let milieu = (row.normal.0 + row.normal.1) as f64 / 2.0;
                    assert!(
                        row.normal.0 > 0 && (compte - milieu).abs() <= 1.0,
                        "{classe} : {id}, {} n°{} : la rotation compte {compte}, \
                         la table donne {:?}",
                        row.state,
                        row.effect,
                        row.normal
                    );
                    vus += 1;
                }
            }
        }
        assert!(vus >= 39, "{vus} détentes seulement");
    }

    /// La même règle pour une frappe différée, sur le tour où elle tombe : un
    /// tour pair n'a pas le multiplicateur des tours impairs.
    #[test]
    fn la_frappe_differee_affichee_est_celle_que_la_rotation_compte() {
        let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut vues = (0, 0);
        for (classe, breed) in CLASSES {
            let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml"))
                .unwrap_or_else(|e| panic!("{e}"));
            let snap =
                Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
            rs.merge_snapshot(&snap);
            for sort in &rs.spells {
                let attendues = sort
                    .effects
                    .iter()
                    .filter(|e| matches!(e, Eff::Schedule { payload, .. } if !payload.is_empty()))
                    .count();
                if attendues == 0 {
                    continue;
                }
                let moteur = banc(&rs, std::slice::from_ref(&sort.id), 1, true)
                    .unwrap_or_else(|e| panic!("{classe} : {e}"));
                let table = moteur.scheduled_damage_table(&sort.id);
                assert_eq!(table.len(), attendues, "{classe} : {}", sort.id);
                let charges = moteur.schedules.iter().filter(|s| !s.lines.is_empty());
                for (ligne, charge) in table.iter().zip(charges) {
                    let impair = ligne.delay % 2 == 0;
                    let compte = if impair { charge.damage_odd } else { charge.damage_even }.as_f64();
                    let milieu = (ligne.normal.0 + ligne.normal.1) as f64 / 2.0;
                    assert!(
                        ligne.normal.0 > 0 && (compte - milieu).abs() <= 1.0,
                        "{classe} : {}, dans {} tours : la rotation compte {compte}, la table donne {:?}",
                        sort.id,
                        ligne.delay,
                        ligne.normal
                    );
                    if impair {
                        vues.0 += 1;
                    } else {
                        vues.1 += 1;
                    }
                }
            }
        }
        assert!(vues.0 >= 2 && vues.1 >= 4, "{vues:?} frappes différées, tours impairs puis pairs");
    }
}
