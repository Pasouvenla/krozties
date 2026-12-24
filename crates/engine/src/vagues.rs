//! La recherche entre les tours, une vague par tour.
//!
//! Une vague porte les états où un tour peut s'ouvrir, chacun avec les meilleurs dégâts
//! qui y mènent. Deux sortes d'états en sortent avant que leurs tours se cherchent, sans
//! qu'aucun meilleur total ne s'y perde :
//!
//! * celui qu'un autre surpasse partout, sans avoir moins frappé ;
//! * celui qui, même aussi bien loti que tout son groupe réuni, finirait derrière une
//!   suite déjà trouvée.

use super::*;

/// Un état au début d'un tour, et la meilleure façon d'y arriver.
struct Etape {
    etat: State,
    degats: Damage,
    lancers: u16,
    /// Sa place dans la vague d'avant, et la fin de tour qui en vient.
    vient_de: usize,
    issue: Option<Outcome>,
}

impl Etape {
    /// Plus de dégâts, ou autant en moins de lancers.
    fn bat(&self, autre: &Etape) -> bool {
        (self.degats, std::cmp::Reverse(self.lancers)) > (autre.degats, std::cmp::Reverse(autre.lancers))
    }
}

/// Un état d'où partir, avec les dégâts et les lancers qui y ont mené.
pub(super) type Depart = (State, Damage, u16);

/// La meilleure suite jusqu'à l'horizon.
pub(super) struct Chemin {
    pub total: Damage,
    /// Celui des départs donnés qui y mène.
    pub depart: usize,
    /// L'état où chaque tour s'ouvre, et la fin qu'il choisit.
    pub tours: Vec<(State, Outcome)>,
    /// Les états gardés, toutes vagues comprises.
    pub etats: usize,
}

/// Ce qui se compare d'un état à l'autre : au moins autant partout, et il le surpasse.
#[derive(Clone, Copy)]
struct Profil {
    res: [u8; MAX_RESOURCES],
    durees: [u8; MAX_RESOURCES],
    relances: [u8; MAX_SPELLS],
    report: u8,
}

impl Profil {
    fn surpasse(&self, autre: &Profil) -> bool {
        self.report >= autre.report
            && au_moins(&self.res, &autre.res)
            && au_moins(&self.durees, &autre.durees)
            && au_moins(&self.relances, &autre.relances)
    }

    /// Le plus modeste des profils qui surpassent les deux.
    fn reunir(&self, autre: &Profil) -> Profil {
        Profil {
            res: std::array::from_fn(|i| self.res[i].max(autre.res[i])),
            durees: std::array::from_fn(|i| self.durees[i].max(autre.durees[i])),
            relances: std::array::from_fn(|i| self.relances[i].max(autre.relances[i])),
            report: self.report.max(autre.report),
        }
    }
}

/// Sans sortie anticipée : le compilateur compare alors plusieurs octets à la fois.
fn au_moins<const N: usize>(a: &[u8; N], b: &[u8; N]) -> bool {
    a.iter().zip(b).fold(true, |tient, (x, y)| tient & (x >= y))
}

/// Une durée sans décompte : l'état tient jusqu'à ce qu'on le retire.
const SANS_FIN: u8 = u8::MAX;
/// L'état frappe encore à l'ouverture du tour, puis s'en va.
const S_ACHEVE: u8 = 1;

/// Ce que partagent une recherche et celles qui la bornent.
struct Recherche {
    annulable: bool,
    /// La vague qui vaut d'être bornée, et les états qu'une première suite y déroule.
    a_borner: usize,
    tete: usize,
    /// Par groupe d'états comparables, un profil qui les surpasse tous.
    sommets: Map<State, Profil>,
    /// Ce que chaque sommet frappe d'un tour à l'horizon.
    valeurs: Map<(u8, State), Damage>,
}

impl Recherche {
    fn new(annulable: bool, a_borner: usize, tete: usize) -> Self {
        Self { annulable, a_borner, tete, sommets: Map::default(), valeurs: Map::default() }
    }
}

impl Engine {
    /// Au-delà, un état ne se compare plus qu'aux premiers gardés : en laisser passer ne
    /// change aucun résultat, tous les comparer coûterait plus que chercher leurs tours.
    const COMPARES: usize = 2_000;

    /// La meilleure suite depuis l'un de ces départs, au début du tour `depuis`. À égalité
    /// de dégâts la plus courte, puis le premier départ. `None` si on l'interrompt.
    pub(super) fn derouler(
        &self,
        depuis: u8,
        departs: Vec<Depart>,
        annulable: bool,
        suivi: bool,
    ) -> Option<Chemin> {
        self.avancer(&mut Recherche::new(annulable, 128, 16), depuis, departs, false, suivi)
    }

    /// Étroite, la recherche ne garde que la tête de chaque vague : une bonne suite, vite.
    fn avancer(
        &self,
        recherche: &mut Recherche,
        depuis: u8,
        departs: Vec<Depart>,
        etroite: bool,
        suivi: bool,
    ) -> Option<Chemin> {
        let fils = self.fils();
        let mut vague: Vec<Etape> = departs
            .into_iter()
            .enumerate()
            .map(|(vient_de, (etat, degats, lancers))| Etape { etat, degats, lancers, vient_de, issue: None })
            .collect();
        self.elaguer(&mut vague);
        let mut passees: Vec<Vec<Etape>> = Vec::new();
        for tour in depuis..self.scenario.horizon {
            if etroite {
                vague.truncate(recherche.tete);
            } else if self.scenario.dominance && vague.len() > recherche.a_borner {
                self.borner(recherche, tour, &mut vague)?;
            }
            if self.interrompre(recherche.annulable) {
                return None;
            }
            if suivi {
                AVANCEMENT.vague(u32::from(tour - depuis), vague.len());
            }
            let odd = self.turn_is_odd(tour);
            let travail: Vec<(State, bool)> = vague.iter().map(|e| (e.etat, odd)).collect();
            self.chercher_les_tours(&travail, fils, recherche.annulable, suivi);
            let dernier = tour + 1 == self.scenario.horizon;
            let mut suivante: Vec<Etape> = Vec::new();
            let mut places: Map<State, usize> = Map::default();
            for (vient_de, e) in vague.iter().enumerate() {
                if self.interrompre(recherche.annulable) {
                    return None;
                }
                let (ouverture, ouvert) = self.turn_start(&e.etat, odd);
                for &(degats, issue, lancers) in self.turn_outcomes(&ouvert, odd).iter() {
                    let candidate = Etape {
                        // Après le dernier tour, seuls les dégâts comptent.
                        etat: if dernier { State::default() } else { self.advance(&ouvert, &issue) },
                        degats: e.degats + ouverture + degats,
                        lancers: e.lancers.saturating_add(u16::from(lancers)),
                        vient_de,
                        issue: Some(issue),
                    };
                    match places.entry(candidate.etat) {
                        std::collections::hash_map::Entry::Vacant(place) => {
                            place.insert(suivante.len());
                            suivante.push(candidate);
                        }
                        std::collections::hash_map::Entry::Occupied(place) => {
                            let deja = &mut suivante[*place.get()];
                            if candidate.bat(deja) {
                                *deja = candidate;
                            }
                        }
                    }
                }
            }
            self.elaguer(&mut suivante);
            passees.push(std::mem::replace(&mut vague, suivante));
        }

        // La vague est triée : sa première étape est la meilleure.
        let arrivee = vague.first()?;
        let (total, mut depart, mut issue) = (arrivee.degats, arrivee.vient_de, arrivee.issue);
        let mut tours = Vec::with_capacity(passees.len());
        for etapes in passees.iter().rev() {
            let e = &etapes[depart];
            tours.push((e.etat, issue?));
            (depart, issue) = (e.vient_de, e.issue);
        }
        tours.reverse();
        Some(Chemin { total, depart, tours, etats: passees.iter().map(Vec::len).sum() })
    }

    /// Trie la vague de la meilleure étape à la moins bonne, et retire celles qu'une
    /// meilleure surpasse.
    fn elaguer(&self, vague: &mut Vec<Etape>) {
        vague.sort_by(|a, b| b.degats.cmp(&a.degats).then(a.lancers.cmp(&b.lancers)));
        if !self.scenario.dominance {
            return;
        }
        let mut gardes: Map<State, Vec<Profil>> = Map::default();
        vague.retain(|e| {
            let (groupe, profil) = self.situer(&e.etat);
            let deja = gardes.entry(groupe).or_default();
            if deja.iter().take(Self::COMPARES).any(|g| g.surpasse(&profil)) {
                return false;
            }
            deja.push(profil);
            true
        });
    }

    /// Retire de la vague les états sans avenir : une suite étroite dit ce qu'on sait déjà
    /// faire, et le sommet d'un groupe ce qu'aucun de ses états ne dépassera.
    fn borner(&self, recherche: &mut Recherche, tour: u8, vague: &mut Vec<Etape>) -> Option<()> {
        let tete = vague.iter().take(recherche.tete).map(|e| (e.etat, e.degats, e.lancers)).collect();
        let atteint = self.avancer(recherche, tour, tete, true, false)?.total;
        let mut combien: Map<State, usize> = Map::default();
        let mut groupes = Vec::with_capacity(vague.len());
        for e in vague.iter() {
            let (groupe, profil) = self.situer(&e.etat);
            recherche.sommets.entry(groupe).and_modify(|s| *s = s.reunir(&profil)).or_insert(profil);
            *combien.entry(groupe).or_default() += 1;
            groupes.push(groupe);
        }
        // Un groupe trop mince coûterait plus à borner qu'à chercher.
        let mince = vague.len() / 32;
        let mut plafonds: Map<State, Damage> = Map::default();
        for (groupe, _) in combien.into_iter().filter(|(_, combien)| *combien > mince) {
            let sommet = self.au_sommet(recherche, &groupe);
            let plafond = match recherche.valeurs.get(&(tour, sommet)) {
                Some(&valeur) => valeur,
                None => {
                    let valeur = self.avancer(recherche, tour, vec![(sommet, Damage::ZERO, 0)], false, false)?.total;
                    recherche.valeurs.insert((tour, sommet), valeur);
                    valeur
                }
            };
            plafonds.insert(groupe, plafond);
        }
        let mut groupes = groupes.iter();
        vague.retain(|e| {
            let plafond = groupes.next().and_then(|groupe| plafonds.get(groupe));
            plafond.is_none_or(|p| e.degats + *p >= atteint)
        });
        Some(())
    }

    /// Le groupe d'un état, soit ce que deux états doivent avoir de pareil pour se comparer,
    /// et son profil parmi eux.
    fn situer(&self, etat: &State) -> (State, Profil) {
        let mut groupe = State { carry: 0, cooldown: [0; MAX_SPELLS], ..*etat };
        let mut profil = Profil {
            res: [0; MAX_RESOURCES],
            durees: [0; MAX_RESOURCES],
            relances: etat.cooldown.map(|c| u8::MAX - c),
            report: etat.carry,
        };
        for (i, r) in self.resources.iter().enumerate() {
            let (valeur, reste, bit) = (etat.res[i], etat.timer[i], 1 << i);
            profil.res[i] = match r.monotone {
                Monotone::Increasing => valeur,
                Monotone::Decreasing => u8::MAX - valeur,
                Monotone::None => continue,
            };
            groupe.res[i] = 0;
            groupe.timer[i] = 0;
            groupe.expiring &= !bit;
            profil.durees[i] = if r.duration.is_none() || valeur <= r.default {
                0
            } else if etat.expiring & bit != 0 {
                S_ACHEVE
            } else if reste == 0 {
                SANS_FIN
            } else {
                S_ACHEVE + reste
            };
        }
        (groupe, profil)
    }

    /// L'état au sommet d'un groupe : l'inverse de [`Self::situer`].
    fn au_sommet(&self, recherche: &Recherche, groupe: &State) -> State {
        let sommet = &recherche.sommets[groupe];
        let mut etat = State { carry: sommet.report, cooldown: sommet.relances.map(|r| u8::MAX - r), ..*groupe };
        for (i, r) in self.resources.iter().enumerate() {
            etat.res[i] = match r.monotone {
                Monotone::Increasing => sommet.res[i],
                Monotone::Decreasing => u8::MAX - sommet.res[i],
                Monotone::None => continue,
            };
            match sommet.durees[i] {
                0 | SANS_FIN => {}
                S_ACHEVE => etat.expiring |= 1 << i,
                duree => etat.timer[i] = duree - S_ACHEVE,
            }
        }
        etat
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coups_d_etat::{banc, CLASSES};
    use dofus_ruleset::{snapshot::Snapshot, Ruleset};

    fn regles(classe: &str) -> Ruleset {
        let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let breed = CLASSES.iter().find(|(nom, _)| *nom == classe).unwrap().1;
        let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
        rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
        rs.pour_la_rotation();
        rs
    }

    fn moteur(rs: &Ruleset, deck: &[&str], dominance: bool) -> Engine {
        let deck: Vec<String> = deck.iter().map(|s| s.to_string()).collect();
        banc(rs, &deck, 4, dominance).unwrap_or_else(|e| panic!("{deck:?} : {e}"))
    }

    /// Même bornée dès deux états, et par une suite d'un seul, la recherche trouve ce que
    /// trouve celle qui n'écarte rien : les mêmes dégâts, en autant de lancers.
    #[test]
    fn rien_de_meilleur_n_est_ecarte() {
        // Une durée, un report de PA, une charge en vol, un état sans ordre et une glyphe
        // armée : chacun change la suite d'un de ces decks.
        let choisis: [(&str, &[&str]); 5] = [
            ("iop", &["epee_destructrice", "epee_divine", "fureur"]),
            ("xelor", &["clepsydre", "gelure", "poussiere", "rayon_obscur"]),
            ("xelor", &["distorsion", "gelure", "rouage", "sablier"]),
            ("pandawa", &["absinthe", "brassage", "karcham", "pandikulation"]),
            ("xelor", &["gelure", "gousset", "horloge", "permutation"]),
        ];
        let mut graine = 1u64;
        let mut tirer = |n: usize| {
            graine = graine.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (graine >> 33) as usize % n
        };
        let (mut fautes, mut bornees) = (Vec::new(), 0);
        for (classe, _) in CLASSES {
            let rs = regles(classe);
            let sorts: Vec<&str> =
                rs.spells.iter().filter(|s| s.outside_rotation.is_none()).map(|s| s.id.as_str()).collect();
            let mut decks: Vec<Vec<&str>> =
                choisis.iter().filter(|(c, _)| c == classe).map(|(_, deck)| deck.to_vec()).collect();
            for _ in 0..8 {
                let mut deck: Vec<&str> = (0..6).map(|_| sorts[tirer(sorts.len())]).collect();
                deck.sort_unstable();
                deck.dedup();
                decks.push(deck);
            }
            for deck in decks {
                // `None` : sans rien écarter, ce combat-là serait trop long.
                let trouver = |dominance: bool| {
                    let moteur = moteur(&rs, &deck, dominance).sous_budget(300_000);
                    let mut recherche = Recherche::new(false, 2, 1);
                    let depart = vec![(moteur.initial_state(), Damage::ZERO, 0)];
                    let chemin = moteur.avancer(&mut recherche, 0, depart, false, false)?;
                    let lancers: usize = moteur.raconter(0, &chemin.tours).iter().map(|t| t.casts.len()).sum();
                    Some(((chemin.total, lancers), recherche.valeurs.len()))
                };
                let Some((attendu, _)) = trouver(false) else {
                    continue;
                };
                let trouve = trouver(true);
                bornees += usize::from(trouve.is_some_and(|(_, sommets)| sommets > 0));
                if trouve.map(|(chemin, _)| chemin) != Some(attendu) {
                    fautes.push(format!("{classe} {deck:?} : {trouve:?} au lieu de {attendu:?}"));
                }
            }
        }
        assert!(fautes.is_empty(), "{}", fautes.join("\n"));
        assert!(bornees >= 40, "{bornees} recherches bornées seulement");
    }

    /// Un point de mieux, et une fin de tour écarte l'autre ; un point qui se discute, et
    /// aucune des deux n'écarte l'autre.
    #[test]
    fn une_fin_de_tour_ecarte_ce_qu_elle_vaut_partout() {
        let rs = regles("xelor");
        let moteur = moteur(&rs, &["gousset", "sablier", "permutation", "fletrissement"], true);
        let charge = |fin_de_tour: bool| {
            moteur.schedules.iter().position(|s| s.requires_at_turn_end.is_some() == fin_de_tour).unwrap()
        };
        let compteur = |id: &str| moteur.resources.iter().position(|r| r.label == id).unwrap();
        let (gousset, sablier) = (charge(true), charge(false));
        let (telefrag, cumul) = (compteur("telefrag"), compteur("fletrissement_cumul"));
        let mut nue = moteur.issue(&moteur.start_node(&moteur.initial_state()));
        nue.res[telefrag] = 1;
        nue.res[cumul] = 1;
        type Changement<'a> = &'a dyn Fn(&mut Outcome);
        // Ce qui change, puis si la fin changée écarte la nue, et si la nue l'écarte.
        let cas: [(&str, Changement, bool, bool); 9] = [
            ("une relance entamée", &|o| o.fired |= 1, false, true),
            ("une relance rendue", &|o| o.remises |= 1, true, false),
            ("un PA reporté", &|o| o.carry += 1, true, false),
            ("une charge pour le prochain tour", &|o| o.pending[sablier] = 2, true, false),
            ("une charge pour plus tard", &|o| o.pending[sablier] = 3, false, false),
            ("une glyphe armée", &|o| o.arming |= 1 << gousset, true, false),
            ("un cumul de plus", &|o| o.res[cumul] += 1, true, false),
            ("une durée renouvelée", &|o| o.applied |= 1 << cumul, true, false),
            ("un état sans ordre", &|o| o.res[telefrag] = 0, false, false),
        ];
        for (quoi, changer, l_ecarte, ecartee) in cas {
            let mut changee = nue;
            changer(&mut changee);
            assert_eq!(moteur.state_dominates(&changee, &nue), l_ecarte, "{quoi}");
            assert_eq!(moteur.state_dominates(&nue, &changee), ecartee, "{quoi}, dans l'autre sens");
        }
    }

    /// Le sommet d'un groupe a la plus haute valeur et la plus longue durée de ses états,
    /// sans plus : il s'achève quand tous s'achèvent, et tient sans fin dès qu'un seul tient.
    #[test]
    fn le_sommet_d_un_groupe_vaut_chacun_de_ses_etats() {
        let rs = regles("iop");
        let moteur = moteur(&rs, &["fureur"], true);
        let i = moteur.resources.iter().position(|r| r.label == "fureur_enchainee").unwrap();
        let etat = |valeur: u8, duree: u8| {
            let mut etat = moteur.initial_state();
            etat.res[i] = valeur;
            match duree {
                S_ACHEVE => etat.expiring |= 1 << i,
                SANS_FIN => {}
                _ => etat.timer[i] = duree - S_ACHEVE,
            }
            etat
        };
        let durees = [S_ACHEVE, S_ACHEVE + 1, S_ACHEVE + 2, SANS_FIN];
        for (rang, longue) in durees.into_iter().enumerate() {
            for (moindre, courte) in durees[..=rang].iter().copied().enumerate() {
                let (groupe, dure) = moteur.situer(&etat(1, longue));
                let (_, passe) = moteur.situer(&etat(1, courte));
                assert!(dure.surpasse(&passe), "{longue} contre {courte}");
                assert_eq!(passe.surpasse(&dure), rang == moindre, "{courte} contre {longue}");

                let (_, haute) = moteur.situer(&etat(2, courte));
                let mut recherche = Recherche::new(false, 2, 1);
                recherche.sommets.insert(groupe, dure.reunir(&haute));
                let sommet = moteur.au_sommet(&recherche, &groupe);
                assert_eq!(sommet, etat(2, longue), "{longue} et {courte}");
            }
        }
    }
}
