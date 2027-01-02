//! La recherche entre les tours, une vague par tour.
//!
//! Une vague porte les états où un tour peut s'ouvrir, chacun avec les meilleurs dégâts
//! qui y mènent. Deux sortes d'états en sortent avant que leurs tours se cherchent, sans
//! qu'aucun meilleur total ne s'y perde :
//!
//! * celui qu'un autre surpasse partout, sans avoir moins frappé ;
//! * celui qui, même aussi bien loti que tout son paquet réuni, finirait derrière une
//!   suite déjà trouvée.
//!
//! [`Engine::approcher`] ne garde, elle, que les états les plus prometteurs : elle va
//! vite, et peut manquer la meilleure suite.

use super::gardes::RANGS;
use super::*;
use std::hash::BuildHasher;

/// Un état au début d'un tour, et la meilleure façon d'y arriver.
#[derive(Clone, Copy)]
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

/// De la meilleure étape à la moins bonne, et à égalité dans l'ordre de celles d'où elles
/// viennent.
fn comparer(a: &Etape, b: &Etape) -> std::cmp::Ordering {
    (b.degats, a.lancers, a.vient_de, &a.issue).cmp(&(a.degats, b.lancers, b.vient_de, &b.issue))
}

fn trier(vague: &mut [Etape]) {
    vague.sort_unstable_by(comparer);
}

/// Des étapes, une seule par état : la meilleure, et la première venue à égalité.
#[derive(Default)]
struct Reunion {
    etapes: Vec<Etape>,
    places: Map<State, usize>,
}

impl Reunion {
    fn ajouter(&mut self, candidate: Etape) {
        match self.places.entry(candidate.etat) {
            std::collections::hash_map::Entry::Vacant(place) => {
                place.insert(self.etapes.len());
                self.etapes.push(candidate);
            }
            std::collections::hash_map::Entry::Occupied(place) => {
                let deja = &mut self.etapes[*place.get()];
                if candidate.bat(deja) {
                    *deja = candidate;
                }
            }
        }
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
    /// Les états gardés, tour par tour.
    vagues: Vec<Vec<Etape>>,
}

impl Chemin {
    pub fn etats(&self) -> usize {
        self.vagues.iter().map(Vec::len).sum()
    }
}

/// Le chemin qui passe par cette étape et cette fin de la dernière de ces vagues, et le départ
/// d'où il vient.
fn remonter(vagues: &[Vec<Etape>], mut place: usize, mut issue: Outcome) -> (usize, Vec<(State, Outcome)>) {
    let mut tours = Vec::with_capacity(vagues.len());
    for vague in vagues.iter().rev() {
        let e = &vague[place];
        tours.push((e.etat, issue));
        place = e.vient_de;
        let Some(avant) = e.issue else { break };
        issue = avant;
    }
    tours.reverse();
    (place, tours)
}

/// Une suite qui se rejoue sans fin. Voir [`Engine::boucler`].
pub(super) struct Boucle {
    pub degats: Damage,
    /// Les tours qui y mènent, puis les siens, comme [`Chemin::tours`].
    pub ouverture: Vec<(State, Outcome)>,
    pub cycle: Vec<(State, Outcome)>,
    pub etats: usize,
}

/// Ce qui se compare d'un état à l'autre : au moins autant partout, et il le surpasse.
#[derive(Clone, Copy)]
struct Profil {
    /// Les compteurs d'abord, puis leurs durées, les relances, les PA reportés, et ce que les
    /// Mains jouées vaudront encore au tour suivant.
    octets: [u8; PROFIL],
    /// Voir [`Jouees::combinaisons`]. Les rejouer n'ajoute rien : mieux vaut les avoir en
    /// moins, à Puissance égale.
    jouees: [u32; 2],
    /// Voir [`Engine::situer_les_gardes`].
    gardes: [i16; RANGS],
}

const DUREES: usize = MAX_RESOURCES;
const RELANCES: usize = DUREES + MAX_RESOURCES;
/// Combien de cumuls tiennent encore un tour, deux, trois…, pour chaque compteur où chacun a
/// sa durée.
const CUMULS: usize = RELANCES + MAX_SPELLS;
const REPORT: usize = CUMULS + MAX_CUMULS * TOURS;
const ENSUITE: usize = REPORT + 1;
const PROFIL: usize = ENSUITE + 1;

impl Profil {
    fn surpasse(&self, autre: &Profil, poker: Option<&Poker>) -> bool {
        // Sans sortie anticipée : le compilateur compare alors plusieurs octets à la fois.
        self.octets.iter().zip(&autre.octets).fold(true, |tient, (a, b)| tient & (a >= b))
            && self.gardes.iter().zip(&autre.gardes).fold(true, |tient, (a, b)| tient & (a >= b))
            && poker.is_none_or(|p| {
                let avance = |d: usize| self.octets[d] - autre.octets[d];
                // Ce que l'autre y gagnerait en les jouant à son tour.
                let rattrape = |t: usize| p.crans(self.jouees[t] & !autre.jouees[t]);
                avance(p.puissance) >= rattrape(0) && avance(ENSUITE) >= rattrape(1)
            })
    }

    /// Le plus modeste des profils qui surpassent les deux.
    fn reunir(&self, autre: &Profil) -> Profil {
        Profil {
            octets: std::array::from_fn(|d| self.octets[d].max(autre.octets[d])),
            jouees: std::array::from_fn(|t| self.jouees[t] & autre.jouees[t]),
            gardes: std::array::from_fn(|g| self.gardes[g].max(autre.gardes[g])),
        }
    }
}

/// Le moins et le plus que porte un groupe de profils.
#[derive(Clone, Copy)]
struct Etendue {
    bas: [u8; PROFIL],
    haut: Profil,
}

impl Etendue {
    fn de(profils: impl Iterator<Item = Profil>) -> Option<Etendue> {
        profils.map(|p| Etendue { bas: p.octets, haut: p }).reduce(|a, b| a.reunir(&b))
    }

    fn reunir(&self, autre: &Etendue) -> Etendue {
        Etendue {
            bas: std::array::from_fn(|d| self.bas[d].min(autre.bas[d])),
            haut: self.haut.reunir(&autre.haut),
        }
    }

    fn varie(&self, d: usize) -> bool {
        self.bas[d] < self.haut.octets[d]
    }
}

/// Les tours qu'un cumul peut tenir encore.
const TOURS: usize = AGES - 1;
/// Une durée sans décompte : l'état tient jusqu'à ce qu'on le retire.
const SANS_FIN: u8 = u8::MAX;
/// L'état frappe encore à l'ouverture du tour, puis s'en va.
const S_ACHEVE: u8 = 1;

/// Ce que vaut, en dégâts, de passer de `bas` à `haut` sur une dimension du profil.
#[derive(Clone)]
struct Poids {
    dimension: usize,
    bas: u8,
    haut: u8,
    /// Au dernier tour, et sur les deux derniers.
    vaut: [i64; 2],
    /// Un compteur sans durée sert encore à chacun des tours d'avant.
    dure: bool,
}

impl Poids {
    /// La part qu'en a ce profil, quand il reste ces tours à jouer. Un compteur monte souvent
    /// plus haut aux tours suivants, et y vaut d'autant plus.
    fn part(&self, profil: &Profil, restent: u8) -> i64 {
        let [dernier, deux] = self.vaut;
        let vaut = match restent {
            0 | 1 => dernier,
            _ if self.dure => deux + (deux - dernier).max(0) * i64::from(restent - 2),
            _ => deux,
        };
        let compteur = self.dimension < DUREES || self.dimension == ENSUITE;
        let sommet = if compteur { u8::MAX } else { self.haut };
        let ecart = |v: u8| i64::from(v.clamp(self.bas, sommet) - self.bas);
        vaut * ecart(profil.octets[self.dimension]) / ecart(self.haut)
    }
}

/// Un calcul par morceau de la vague, sur plusieurs fils, dans l'ordre.
fn par_morceaux<R: Send>(vague: &[Etape], fils: usize, calcul: impl Fn(&[Etape]) -> R + Sync) -> Vec<R> {
    let taille = vague.len().div_ceil(4 * fils.max(1)).max(1_024);
    let morceaux: Vec<&[Etape]> = vague.chunks(taille).collect();
    partager(morceaux.len(), fils, |m, _| Some(calcul(morceaux[m]))).unwrap_or_default()
}

/// Ce que partagent une recherche et celles qui la bornent.
struct Recherche {
    annulable: bool,
    /// Compte-t-elle dans [`AVANCEMENT`] ?
    suivie: bool,
    /// Les tours du combat.
    horizon: u8,
    /// Au-delà de tant d'états, une vague vaut d'être triée de près.
    a_borner: usize,
    /// Les états qu'une première suite garde par tour.
    tete: usize,
    /// Plutôt que la borner, elle n'en garde que ces états-là.
    approchee: bool,
    /// Voir [`Tour::noeuds`].
    noeuds: usize,
    /// Le travail d'une recherche approchée, comme [`Engine::sous_budget`] le compte : elle
    /// garde moins d'états quand chacun coûte cher, sans descendre sous `au_moins`.
    travail: u64,
    au_moins: usize,
    /// Un paquet se coupe au-delà de ce nombre d'états par tour à venir.
    mince: usize,
    /// Ce que chaque état frappe au mieux d'un tour à l'horizon. `None` si on l'interrompt.
    valeurs: std::sync::Mutex<Map<(u8, State), std::sync::Arc<std::sync::OnceLock<Option<Damage>>>>>,
    poids: std::sync::OnceLock<Vec<Poids>>,
}

impl Recherche {
    fn new(horizon: u8, annulable: bool, a_borner: usize, tete: usize, mince: usize) -> Self {
        Self {
            annulable,
            suivie: false,
            horizon,
            a_borner,
            tete,
            approchee: false,
            noeuds: TOUS,
            travail: u64::MAX,
            au_moins: 1,
            mince,
            valeurs: Default::default(),
            poids: Default::default(),
        }
    }
}

impl Engine {
    /// Ce qu'un élagage compare au plus : au-delà, chaque état ne se compare qu'aux premiers
    /// gardés. En laisser passer ne change aucun résultat.
    const COMPARAISONS: usize = 16_000_000;
    /// Une vague qui coûterait tant de fois le budget, au prix de la précédente, ne se cherche
    /// pas.
    const SANS_ESPOIR: u64 = 25;
    /// Les états qu'une pesée garde par tour, et les nœuds par niveau de PA.
    const ESSAYES: usize = 16;
    const NOEUDS_ESSAYES: usize = 10;
    /// Les états qu'une recherche approchée garde par tour, et les nœuds par niveau de PA.
    const LARGEURS: [usize; 2] = [100, 1_000];
    pub(super) const NOEUDS: usize = 2_000;
    /// Les tours d'un combat où chercher une boucle, les états qu'il garde et les nœuds.
    const TOURS_DE_BOUCLE: u8 = 15;
    const LARGEURS_DE_BOUCLE: [usize; 2] = [100, 300];
    pub(super) const NOEUDS_DE_BOUCLE: usize = 500;
    /// Les étapes d'une vague qu'un fil réunit à la fois.
    const MORCEAU: usize = if cfg!(test) { 2 } else { 512 };

    /// La meilleure suite depuis l'un de ces départs, au début du tour `depuis`. À égalité
    /// de dégâts la plus courte, puis le premier départ. `None` si on l'interrompt.
    pub(super) fn derouler(
        &self,
        depuis: u8,
        departs: Vec<Depart>,
        annulable: bool,
        suivie: bool,
    ) -> Option<Chemin> {
        let recherche = Recherche { suivie, ..Recherche::new(self.scenario.horizon, annulable, 1_000, 256, 600) };
        self.avancer(&recherche, depuis, departs, self.fils(), true)
    }

    /// Une bonne suite plutôt que la meilleure : à chaque tour, seuls les états les plus
    /// prometteurs avancent, autant que ce travail en laisse chercher.
    pub(super) fn approcher(&self, departs: Vec<Depart>, annulable: bool, travail: u64) -> Option<Chemin> {
        // Ce qu'une recherche interrompue a laissé dépend des fils : le travail compté aussi.
        self.outcomes_cache.lock().expect("cache lock").clear();
        let [au_moins, tete] = Self::LARGEURS;
        let recherche = Recherche {
            suivie: true,
            approchee: true,
            noeuds: Self::NOEUDS,
            travail,
            au_moins,
            ..Recherche::new(self.scenario.horizon, annulable, tete, tete, 0)
        };
        self.avancer(&recherche, 0, departs, self.fils(), true)
    }

    /// Une bonne boucle, prise dans les suites d'un long combat : un état y revient, ou un qui
    /// le surpasse, donc ce qui les sépare se rejoue sans fin et frappe au moins autant à
    /// chaque fois. `None` si rien n'y revient.
    pub(super) fn boucler(&self, travail: u64) -> Option<Boucle> {
        self.outcomes_cache.lock().expect("cache lock").clear();
        let [au_moins, tete] = Self::LARGEURS_DE_BOUCLE;
        let recherche = Recherche {
            approchee: true,
            noeuds: Self::NOEUDS_DE_BOUCLE,
            travail,
            au_moins,
            ..Recherche::new(Self::TOURS_DE_BOUCLE, false, tete, tete, 0)
        };
        let depart = vec![(self.initial_state(), Damage::ZERO, 0)];
        let vagues = self.avancer(&recherche, 0, depart, self.fils(), true)?.vagues;
        let situes: Vec<Vec<(State, Profil)>> =
            vagues.iter().map(|vague| vague.iter().map(|e| self.situer(&e.etat)).collect()).collect();
        // Les dégâts, les tours, où elle finit et par quelle étape.
        let mut meilleure: Option<(Damage, i64, usize, usize)> = None;
        for (fin, vague) in vagues.iter().enumerate() {
            for (place, e) in vague.iter().enumerate() {
                let (groupe, profil) = &situes[fin][place];
                let mut la = e.vient_de;
                for debut in (0..fin).rev() {
                    let (avant, (de_groupe, de_profil)) = (&vagues[debut][la], &situes[debut][la]);
                    let tours = fin - debut;
                    // Une boucle revient au même état à la même parité.
                    if tours % 2 == 0 && groupe == de_groupe && profil.surpasse(de_profil, self.poker.as_deref()) {
                        let (degats, tours) = (Damage(e.degats.0 - avant.degats.0), tours as i64);
                        if meilleure.is_none_or(|(d, t, ..)| degats.0 * t > d.0 * tours) {
                            meilleure = Some((degats, tours, fin, place));
                        }
                    }
                    la = avant.vient_de;
                }
            }
        }
        let (degats, tours, fin, place) = meilleure?;
        let e = &vagues[fin][place];
        let (_, mut ouverture) = remonter(&vagues[..fin], e.vient_de, e.issue?);
        let cycle = ouverture.split_off(fin - tours as usize);
        Some(Boucle { degats, ouverture, cycle, etats: vagues.iter().map(Vec::len).sum() })
    }

    /// `principale` pour la recherche demandée, faux pour celles qui la bornent.
    fn avancer(
        &self,
        recherche: &Recherche,
        depuis: u8,
        departs: Vec<Depart>,
        fils: usize,
        principale: bool,
    ) -> Option<Chemin> {
        let suivi = principale && recherche.suivie;
        let mut vague: Vec<Etape> = departs
            .into_iter()
            .enumerate()
            .map(|(vient_de, (etat, degats, lancers))| Etape { etat, degats, lancers, vient_de, issue: None })
            .collect();
        trier(&mut vague);
        let mut atteint = Damage::ZERO;
        let mut poids: Vec<Poids> = recherche.poids.get().cloned().unwrap_or_default();
        let mut vagues: Vec<Vec<Etape>> = Vec::new();
        let debut = self.travail();
        let mut deja_fait = debut;
        for tour in depuis..recherche.horizon {
            // Ce qu'a coûté chaque état du tour d'avant.
            let fait = if principale { self.travail() } else { deja_fait };
            let chacun = (fait - deja_fait) / vagues.last().map_or(1, Vec::len) as u64;
            deja_fait = fait;
            if recherche.approchee {
                let mut combien = recherche.tete;
                if principale {
                    // Autant que le reste du travail le permet, au même prix.
                    let restent = u64::from(recherche.horizon - tour);
                    let par_tour = recherche.travail.saturating_sub(fait - debut) / restent;
                    combien = usize::try_from(par_tour / chacun.max(1)).unwrap_or(combien);
                    combien = combien.clamp(recherche.au_moins, recherche.tete);
                }
                self.choisir(recherche, tour, &mut vague, combien, &mut poids, fils, principale)?;
            } else {
                trier(&mut vague);
                self.elaguer(&mut vague);
                let attendu = chacun.saturating_mul(vague.len() as u64);
                if attendu / Self::SANS_ESPOIR > self.budget.load(Ordering::Relaxed) {
                    return None;
                }
                if self.scenario.dominance && vague.len() > recherche.a_borner {
                    atteint = self.borner(recherche, tour, &mut vague, atteint, fils, principale)?;
                    self.elaguer(&mut vague);
                }
            }
            if suivi {
                AVANCEMENT.vague(u32::from(tour - depuis), vague.len());
            }
            let suivante = self.vague_suivante(recherche, tour, &vague, fils, suivi)?;
            vagues.push(std::mem::replace(&mut vague, suivante));
        }
        // Le travail compté ne dépend des fils qu'en cours de route : lu à la fin, il dit
        // partout la même chose.
        if self.interrompre(recherche.annulable) {
            return None;
        }

        // Le dernier tour ne laisse qu'une étape, et la vague de départ est triée.
        let arrivee = vague.first()?;
        let (depart, tours) = match arrivee.issue {
            Some(issue) => remonter(&vagues, arrivee.vient_de, issue),
            None => (arrivee.vient_de, Vec::new()),
        };
        Some(Chemin { total: arrivee.degats, depart, tours, vagues })
    }

    /// Ne garde de la vague que les étapes qui promettent le plus, sans celles qu'une autre
    /// surpasse.
    #[allow(clippy::too_many_arguments)]
    fn choisir(
        &self,
        recherche: &Recherche,
        tour: u8,
        vague: &mut Vec<Etape>,
        combien: usize,
        poids: &mut Vec<Poids>,
        fils: usize,
        principale: bool,
    ) -> Option<()> {
        let restent = recherche.horizon - tour;
        let mut a_part = Map::default();
        if principale && vague.len() > combien {
            // Ce qui ne varie qu'à partir de cette vague n'a pas encore été pesé.
            let etendues = par_morceaux(vague, fils, |m| Etendue::de(m.iter().map(|e| self.situer(&e.etat).1)));
            let etendue = etendues.into_iter().flatten().reduce(|a, b| a.reunir(&b))?;
            let (groupe, _) = self.situer(&vague.iter().min_by(|a, b| comparer(a, b))?.etat);
            poids.extend(self.peser(recherche, restent.min(2), &groupe, &etendue, poids, fils)?);
            a_part = self.a_part(recherche, vague, fils)?;
        }
        // Comparer entre elles toutes les étapes coûterait plus que chercher leurs tours.
        self.garder_les_prometteurs(vague, combien.saturating_mul(4), principale, restent, poids, &a_part, fils);
        trier(vague);
        self.elaguer(vague);
        self.garder_les_prometteurs(vague, combien, principale, restent, poids, &a_part, fils);
        trier(vague);
        Some(())
    }

    /// Les états où mènent les tours de cette vague, chacun par sa meilleure façon d'y arriver.
    fn vague_suivante(
        &self,
        recherche: &Recherche,
        tour: u8,
        vague: &[Etape],
        fils: usize,
        suivi: bool,
    ) -> Option<Vec<Etape>> {
        let odd = self.turn_is_odd(tour);
        let dernier = tour + 1 == recherche.horizon;
        let travail: Vec<(State, bool)> = vague.iter().map(|e| (e.etat, odd)).collect();
        self.chercher_les_tours(&travail, dernier, recherche.noeuds, fils, recherche.annulable, suivi)?;
        // Ce que ces étapes de la vague atteignent, chaque état dans la part de son empreinte.
        let atteindre = |parts: &mut [Reunion], etapes: std::ops::Range<usize>| {
            let mut atteints = 0;
            for vient_de in etapes {
                if self.interrompre(recherche.annulable) {
                    return None;
                }
                let e = &vague[vient_de];
                let (ouverture, ouvert) = self.turn_start(&e.etat, odd);
                let fins = self.fins_du_tour(&ouvert, odd, dernier, recherche.noeuds);
                atteints += fins.len() as u64;
                for &(degats, issue, lancers) in fins.iter() {
                    // Après le dernier tour, seuls les dégâts comptent.
                    let etat = if dernier { State::default() } else { self.advance(&ouvert, &issue) };
                    let part = if parts.len() > 1 { (StateHash.hash_one(etat) >> 40) as usize % parts.len() } else { 0 };
                    parts[part].ajouter(Etape {
                        etat,
                        degats: e.degats + ouverture + degats,
                        lancers: e.lancers.saturating_add(u16::from(lancers)),
                        vient_de,
                        issue: Some(issue),
                    });
                }
            }
            self.stats.ajouter(&Stats { reached: atteints, ..Stats::default() });
            Some(())
        };
        let vides = || -> Vec<Reunion> { (0..fils.max(1)).map(|_| Reunion::default()).collect() };
        let mut parts = vides();
        if fils <= 1 {
            atteindre(&mut parts, 0..vague.len())?;
        } else {
            // Chaque fil réunit des morceaux de la vague, puis une part de tous les morceaux,
            // dans leur ordre : le résultat est celui d'un seul fil.
            let morceau = vague.len().div_ceil(4 * fils).clamp(1, Self::MORCEAU);
            for debut in (0..vague.len()).step_by(4 * fils * morceau) {
                let morceaux = partager(4 * fils, fils, |m, _| {
                    let mut parts = vides();
                    let borne = |i: usize| (debut + i * morceau).min(vague.len());
                    atteindre(&mut parts, borne(m)..borne(m + 1))?;
                    Some(parts)
                })?;
                let deja: Vec<std::sync::Mutex<Reunion>> = parts.into_iter().map(Into::into).collect();
                parts = partager(fils, fils, |p, _| {
                    let mut part = std::mem::take(&mut *deja[p].lock().expect("une part par fil"));
                    morceaux.iter().flat_map(|parts| &parts[p].etapes).for_each(|e| part.ajouter(*e));
                    Some(part)
                })?;
            }
        }
        Some(parts.into_iter().flat_map(|part| part.etapes).collect())
    }

    /// Retire d'une vague triée les étapes qu'une meilleure surpasse.
    fn elaguer(&self, vague: &mut Vec<Etape>) {
        if !self.scenario.dominance {
            return;
        }
        let compares = Self::COMPARAISONS / vague.len().max(1);
        let mut gardes: Map<State, Vec<Profil>> = Map::default();
        vague.retain(|e| {
            let (groupe, profil) = self.situer(&e.etat);
            let deja = gardes.entry(groupe).or_default();
            if deja.iter().take(compares).any(|g| g.surpasse(&profil, self.poker.as_deref())) {
                return false;
            }
            deja.push(profil);
            true
        });
    }

    /// Retire de la vague les états sans avenir, et rend ce qu'on sait déjà atteindre. Un
    /// paquet d'états se juge d'un coup, au sommet de ce qu'ils ont ; tant qu'il en garde
    /// trop, il se coupe selon ce qui pèse le plus. La recherche principale s'en tient là
    /// quand juger lui a coûté plus de tours que la vague n'a d'états.
    fn borner(
        &self,
        recherche: &Recherche,
        tour: u8,
        vague: &mut Vec<Etape>,
        atteint: Damage,
        fils: usize,
        principale: bool,
    ) -> Option<Damage> {
        let (situes, mut paquets) = self.grouper(vague);
        let poids = self.poids(recherche, tour, &situes, &paquets, fils)?;
        let atteint = atteint.max(self.premiere_suite(recherche, tour, vague, poids, fils)?);

        let mince = recherche.mince * usize::from(recherche.horizon - tour - 1);
        let lire = |i: usize, d: usize| situes[i].1.octets[d];
        let mut garde = vec![false; vague.len()];
        let trop = self.stats().turn_searches + vague.len() as u64;
        while !paquets.is_empty() {
            if principale && self.stats().turn_searches > trop {
                paquets.iter().flatten().for_each(|&i| garde[i] = true);
                break;
            }
            let plafonds = partager(paquets.len(), fils, |p, fils| {
                let sommet = paquets[p].iter().map(|&i| situes[i].1).reduce(|a, b| a.reunir(&b))?;
                self.plafond(recherche, tour, self.du_profil(&situes[paquets[p][0]].0, &sommet), fils)
            })?;
            let mut coupes: Vec<Vec<usize>> = Vec::new();
            for (mut paquet, plafond) in paquets.into_iter().zip(plafonds) {
                paquet.retain(|&i| vague[i].degats + plafond >= atteint);
                let varie = |d: &usize| paquet.iter().any(|&i| lire(i, *d) != lire(paquet[0], *d));
                let coupe = poids.iter().map(|p| p.dimension).find(varie).filter(|_| paquet.len() > mince);
                let Some(d) = coupe else {
                    paquet.iter().for_each(|&i| garde[i] = true);
                    continue;
                };
                let mut morceaux: std::collections::BTreeMap<u8, Vec<usize>> = Default::default();
                for i in paquet {
                    morceaux.entry(lire(i, d)).or_default().push(i);
                }
                coupes.extend(morceaux.into_values());
            }
            paquets = coupes;
        }
        let mut garde = garde.into_iter();
        vague.retain(|_| garde.next() == Some(true));
        Some(atteint)
    }

    /// Où se situe chaque étape, et celles qui se comparent entre elles.
    fn grouper(&self, vague: &[Etape]) -> (Vec<(State, Profil)>, Vec<Vec<usize>>) {
        let situes: Vec<(State, Profil)> = vague.iter().map(|e| self.situer(&e.etat)).collect();
        let mut groupes: Map<State, usize> = Map::default();
        let mut paquets: Vec<Vec<usize>> = Vec::new();
        for (i, (groupe, _)) in situes.iter().enumerate() {
            let rang = *groupes.entry(*groupe).or_insert(paquets.len());
            if rang == paquets.len() {
                paquets.push(Vec::new());
            }
            paquets[rang].push(i);
        }
        (situes, paquets)
    }

    /// Ce que pèse chaque dimension, lu une fois par recherche sur le paquet le plus fourni.
    fn poids<'a>(
        &self,
        recherche: &'a Recherche,
        tour: u8,
        situes: &[(State, Profil)],
        paquets: &[Vec<usize>],
        fils: usize,
    ) -> Option<&'a [Poids]> {
        if recherche.poids.get().is_none() {
            let fourni = paquets.iter().max_by_key(|p| p.len())?;
            let etendue = Etendue::de(fourni.iter().map(|&i| situes[i].1))?;
            let tours = (recherche.horizon - tour).min(2);
            let poids = self.peser(recherche, tours, &situes[fourni[0]].0, &etendue, &[], fils)?;
            let _ = recherche.poids.set(poids);
        }
        recherche.poids.get().map(Vec::as_slice)
    }

    /// Ce que cet état frappe au mieux d'ici à l'horizon, cherché une seule fois.
    fn plafond(&self, recherche: &Recherche, tour: u8, etat: State, fils: usize) -> Option<Damage> {
        let place = std::sync::Arc::clone(recherche.valeurs.lock().expect("cache lock").entry((tour, etat)).or_default());
        *place.get_or_init(|| {
            Some(self.avancer(recherche, tour, vec![(etat, Damage::ZERO, 0)], fils, false)?.total)
        })
    }

    /// Une bonne suite, vite : à chaque tour, seuls les états les plus prometteurs avancent.
    fn premiere_suite(
        &self,
        recherche: &Recherche,
        tour: u8,
        vague: &[Etape],
        poids: &[Poids],
        fils: usize,
    ) -> Option<Damage> {
        let combien = (vague.len() / 16).clamp(1, recherche.tete);
        let mut etapes = vague.to_vec();
        for t in tour..recherche.horizon {
            let restent = recherche.horizon - t;
            self.garder_les_prometteurs(&mut etapes, 2 * combien, false, restent, poids, &Map::default(), fils);
            trier(&mut etapes);
            self.elaguer(&mut etapes);
            self.garder_les_prometteurs(&mut etapes, combien, false, restent, poids, &Map::default(), fils);
            etapes = self.vague_suivante(recherche, t, &etapes, fils, false)?;
        }
        etapes.first().map(|e| e.degats)
    }

    /// Les compteurs sans ordre de cet état, et le reste à son point de départ.
    fn sans_ordre(&self, etat: &State) -> State {
        let mut seuls = State { cooldown: [0; MAX_SPELLS], ..self.initial_state() };
        for i in (0..self.resources.len()).filter(|&i| self.resources[i].monotone == Monotone::None) {
            seuls.res[i] = etat.res[i];
        }
        seuls
    }

    /// Ce que les compteurs sans ordre de chaque état font frapper au dernier tour : aucun
    /// poids ne dit ce que vaut une Main.
    fn a_part(&self, recherche: &Recherche, vague: &[Etape], fils: usize) -> Option<Map<State, i64>> {
        let odd = self.turn_is_odd(recherche.horizon - 1);
        let seuls = |m: &[Etape]| m.iter().map(|e| (self.sans_ordre(&e.etat), 0)).collect::<Map<State, i64>>();
        let mut valeurs: Map<State, i64> = par_morceaux(vague, fils, seuls).into_iter().flatten().collect();
        if valeurs.len() < 2 {
            return Some(Map::default());
        }
        let travail: Vec<(State, bool)> = valeurs.keys().map(|&seuls| (seuls, odd)).collect();
        self.chercher_les_tours(&travail, true, Self::NOEUDS_ESSAYES, fils, recherche.annulable, false)?;
        for (seuls, vaut) in &mut valeurs {
            let (ouverture, ouvert) = self.turn_start(seuls, odd);
            let fins = self.fins_du_tour(&ouvert, odd, true, Self::NOEUDS_ESSAYES);
            *vaut = fins.first().map_or(0, |fin| (ouverture + fin.0).0);
        }
        Some(valeurs)
    }

    /// Les étapes qui promettent le plus : leurs dégâts, ce que valent leurs compteurs sans
    /// ordre, et une bonne part de ce que pèse leur profil. Un compteur ne rend tout ce qu'il
    /// vaut que s'il reste des tours pour en jouer.
    #[allow(clippy::too_many_arguments)]
    fn garder_les_prometteurs(
        &self,
        vague: &mut Vec<Etape>,
        combien: usize,
        par_groupe: bool,
        restent: u8,
        poids: &[Poids],
        a_part: &Map<State, i64>,
        fils: usize,
    ) {
        if vague.len() <= combien {
            return;
        }
        let promettre = |e: &Etape| {
            let (groupe, profil) = self.situer(&e.etat);
            let seuls = if a_part.is_empty() { 0 } else { a_part[&self.sans_ordre(&e.etat)] };
            let pesent: i64 = poids.iter().map(|p| p.part(&profil, restent)).sum();
            (std::cmp::Reverse(e.degats.0 + seuls + pesent * 3 / 4), StateHash.hash_one(groupe))
        };
        let promesses = par_morceaux(vague, fils, |m| m.iter().map(promettre).collect::<Vec<_>>()).concat();
        let mut rangs: Vec<usize> = (0..vague.len()).collect();
        rangs.sort_unstable_by(|&a, &b| {
            promesses[a].0.cmp(&promesses[b].0).then_with(|| comparer(&vague[a], &vague[b]))
        });
        if par_groupe {
            repartir(&mut rangs, combien, |&i| promesses[i].1);
        }
        rangs.truncate(combien);
        *vague = rangs.into_iter().map(|i| vague[i]).collect();
    }

    /// Ce que pèse chaque dimension d'un groupe d'états, de la plus lourde à la plus légère :
    /// ce que perd le mieux loti, sur ces derniers tours, quand elle seule tombe au plus bas.
    /// Celles qui n'y perdent rien n'y sont pas, ni celles qu'on a `deja` pesées. D'un tour à
    /// l'autre, seuls les états les plus prometteurs avancent, selon ce que chaque dimension
    /// pèse sur les tours d'après.
    fn peser(
        &self,
        recherche: &Recherche,
        tours: u8,
        groupe: &State,
        etendue: &Etendue,
        deja: &[Poids],
        fils: usize,
    ) -> Option<Vec<Poids>> {
        let varient: Vec<usize> =
            (0..PROFIL).filter(|&d| etendue.varie(d) && deja.iter().all(|p| p.dimension != d)).collect();
        if varient.is_empty() {
            return Some(Vec::new());
        }
        let seule = Recherche {
            approchee: true,
            noeuds: Self::NOEUDS_ESSAYES,
            ..Recherche::new(recherche.horizon, recherche.annulable, Self::ESSAYES, Self::ESSAYES, 0)
        };
        if tours > 1 {
            let _ = seule.poids.set(self.peser(recherche, tours - 1, groupe, etendue, &[], fils)?);
        }
        let depuis = recherche.horizon - tours;
        // Le premier garde tout, chacun des suivants perd une dimension.
        let totaux = partager(varient.len() + 1, fils, |i, fils| {
            let mut profil = etendue.haut;
            if let Some(&d) = i.checked_sub(1).and_then(|i| varient.get(i)) {
                profil.octets[d] = etendue.bas[d];
            }
            self.plafond(&seule, depuis, self.du_profil(groupe, &profil), fils)
        })?;
        let au_dernier = |d: usize| seule.poids.get()?.iter().find(|p| p.dimension == d).map(|p| p.vaut[0]);
        let mut poids: Vec<Poids> = varient
            .iter()
            .zip(&totaux[1..])
            .map(|(&dimension, moindre)| {
                let vaut = totaux[0].0 - moindre.0;
                Poids {
                    dimension,
                    bas: etendue.bas[dimension],
                    haut: etendue.haut.octets[dimension],
                    vaut: [if tours > 1 { au_dernier(dimension).unwrap_or(0) } else { vaut }, vaut],
                    dure: self.resources.get(dimension).is_some_and(|r| r.duration.is_none()),
                }
            })
            .filter(|p| p.vaut[1] > 0)
            .collect();
        poids.sort_by_key(|p| std::cmp::Reverse(p.vaut[1]));
        Some(poids)
    }

    /// Le groupe d'un état, soit ce que deux états doivent avoir de pareil pour se comparer,
    /// et son profil parmi eux.
    fn situer(&self, etat: &State) -> (State, Profil) {
        let mut groupe = State { carry: 0, cooldown: [0; MAX_SPELLS], ..*etat };
        let gardes = self.situer_les_gardes(etat, &mut groupe);
        let mut profil = Profil { octets: [0; PROFIL], jouees: [0; 2], gardes };
        let octets = &mut profil.octets;
        for (d, relance) in etat.cooldown.iter().enumerate() {
            octets[RELANCES + d] = u8::MAX - relance;
        }
        octets[REPORT] = etat.carry;
        if let Some(poker) = &self.poker {
            // Les suites d'une couleur ne se comparent pas entre elles.
            groupe.jouees.combinaisons = etat.jouees.combinaisons.map(|c| poker.suites(c));
            groupe.jouees.ensuite = 0;
            profil.jouees = std::array::from_fn(|t| etat.jouees.combinaisons[t] ^ groupe.jouees.combinaisons[t]);
            octets[ENSUITE] = etat.jouees.ensuite;
        }
        for (i, r) in self.resources.iter().enumerate() {
            let (valeur, reste, bit) = (etat.res[i], etat.timer[i], 1 << i);
            octets[i] = match r.monotone {
                Monotone::Increasing => valeur,
                Monotone::Decreasing => u8::MAX - valeur,
                Monotone::None => continue,
            };
            groupe.res[i] = 0;
            groupe.timer[i] = 0;
            groupe.expiring &= !bit;
            if let Some(rang) = r.cumuls {
                let mut tiennent = 0;
                for (k, cumuls) in ages(r.max, valeur, reste).into_iter().enumerate().skip(1).rev() {
                    tiennent += cumuls;
                    octets[CUMULS + rang * TOURS + k - 1] = tiennent;
                }
                continue;
            }
            octets[DUREES + i] = if r.duration.is_none() || valeur <= r.default {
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

    /// L'état de ce groupe qui a ce profil : l'inverse de [`Self::situer`].
    fn du_profil(&self, groupe: &State, profil: &Profil) -> State {
        let octets = &profil.octets;
        let mut etat = State {
            carry: octets[REPORT],
            cooldown: std::array::from_fn(|i| u8::MAX - octets[RELANCES + i]),
            ..*groupe
        };
        etat.jouees.ensuite = octets[ENSUITE];
        for (toutes, sans_suite) in etat.jouees.combinaisons.iter_mut().zip(profil.jouees) {
            *toutes |= sans_suite;
        }
        for (i, r) in self.resources.iter().enumerate() {
            etat.res[i] = match r.monotone {
                Monotone::Increasing => octets[i],
                Monotone::Decreasing => u8::MAX - octets[i],
                Monotone::None => continue,
            };
            if let Some(rang) = r.cumuls {
                // Il n'en tient jamais plus un tour plus tard.
                let mut restent = Ages::default();
                let mut tiennent = etat.res[i];
                for (k, &encore) in octets[CUMULS + rang * TOURS..][..TOURS].iter().enumerate() {
                    restent[k] = tiennent.saturating_sub(encore);
                    tiennent = tiennent.min(encore);
                }
                restent[TOURS] = tiennent;
                etat.timer[i] = minuteur(r.max, &restent);
                etat.expiring |= Masque::from(restent[0] > 0) << i;
                continue;
            }
            match octets[DUREES + i] {
                0 | SANS_FIN => {}
                S_ACHEVE => etat.expiring |= 1 << i,
                duree => etat.timer[i] = duree - S_ACHEVE,
            }
        }
        self.remettre_les_gardes(&profil.gardes, &mut etat);
        etat
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::coups_d_etat::{banc, CLASSES};
    use dofus_ruleset::{snapshot::Snapshot, Ruleset};

    pub(crate) fn regles(classe: &str) -> Ruleset {
        let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let breed = CLASSES.iter().find(|(nom, _)| *nom == classe).unwrap().1;
        let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
        rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
        rs.pour_la_rotation();
        rs
    }

    pub(crate) fn moteur(rs: &Ruleset, deck: &[&str], dominance: bool) -> Engine {
        let deck: Vec<String> = deck.iter().map(|s| s.to_string()).collect();
        banc(rs, &deck, 4, dominance).unwrap_or_else(|e| panic!("{deck:?} : {e}"))
    }

    /// Le sommet du groupe de ces états.
    pub(crate) fn sommet(moteur: &Engine, etats: &[State]) -> State {
        let (groupe, premier) = moteur.situer(&etats[0]);
        let profil = etats[1..].iter().fold(premier, |profil, etat| profil.reunir(&moteur.situer(etat).1));
        moteur.du_profil(&groupe, &profil)
    }

    /// Des decks de chaque classe : ceux qu'on lui choisit, et d'autres tirés au sort, toujours
    /// les mêmes.
    pub(crate) fn chaque_deck(
        choisis: &[(&str, &[&str])],
        tires: usize,
        taille: usize,
        mut essayer: impl FnMut(&str, &Ruleset, &[&str]),
    ) {
        let mut graine = 1u64;
        let mut tirer = |n: usize| {
            graine = graine.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (graine >> 33) as usize % n
        };
        for (classe, _) in CLASSES {
            let rs = regles(classe);
            let sorts: Vec<&str> =
                rs.spells.iter().filter(|s| s.outside_rotation.is_none()).map(|s| s.id.as_str()).collect();
            let mut decks: Vec<Vec<&str>> =
                choisis.iter().filter(|(c, _)| c == classe).map(|(_, deck)| deck.to_vec()).collect();
            for _ in 0..tires {
                let mut deck: Vec<&str> = (0..taille).map(|_| sorts[tirer(sorts.len())]).collect();
                deck.sort_unstable();
                deck.dedup();
                decks.push(deck);
            }
            decks.iter().for_each(|deck| essayer(classe, &rs, deck));
        }
    }

    /// Une recherche sur tout le combat de ce moteur.
    fn recherche(moteur: &Engine, a_borner: usize, tete: usize, mince: usize) -> Recherche {
        Recherche::new(moteur.scenario.horizon, false, a_borner, tete, mince)
    }

    /// Le chemin de cette recherche sur tout le combat, et ses lancers. `None` au-delà du
    /// budget du moteur.
    fn chemin(moteur: &Engine, recherche: &Recherche, fils: usize, principale: bool) -> Option<(Chemin, usize)> {
        let depart = vec![(moteur.initial_state(), Damage::ZERO, 0)];
        let chemin = moteur.avancer(recherche, 0, depart, fils, principale)?;
        let tours = moteur.raconter(0, &chemin.tours, recherche.noeuds);
        let frappe = |t: &TurnPlan| t.casts.iter().fold(t.opening_damage, |somme, c| somme + c.damage);
        let joue = tours.iter().map(frappe).fold(Damage::ZERO, |somme, d| somme + d);
        assert_eq!(joue, chemin.total, "la rotation racontée frappe ce que la recherche annonce");
        Some((chemin, tours.iter().map(|t| t.casts.len()).sum()))
    }

    /// Une durée, un report de PA, une charge en vol, un état sans ordre, une glyphe armée, ce
    /// que les Mains jouées vaudront encore, et ce que les poisons gardent des bonus de leur
    /// lancer : chacun change la suite d'un de ces decks.
    const CHOISIS: &[(&str, &[&str])] = &[
        ("enutrof", &["eboulement", "opportunite", "orpaillage", "pelle_de_fortune"]),
        ("sram", &["arnaque", "arsenic", "injection_toxique", "manigance"]),
        ("cra", &["fleche_assaillante", "fleche_harcelante", "fleche_tyrannique", "tirs_puissants"]),
        ("ouginak", &["arcanin", "battue", "rogne", "vertebre"]),
        ("iop", &["epee_destructrice", "epee_divine", "fureur"]),
        ("xelor", &["clepsydre", "gelure", "poussiere", "rayon_obscur"]),
        ("xelor", &["distorsion", "gelure", "rouage", "sablier"]),
        ("pandawa", &["absinthe", "brassage", "karcham", "pandikulation"]),
        ("xelor", &["gelure", "gousset", "horloge", "permutation"]),
        ("ecaflip", &["blakjak", "langue_rapeuse", "pelotage", "peril", "rekop", "topkaj"]),
        ("ecaflip", &["blakjak", "griffe_de_ceangal", "pile_ou_face", "seconde_chance", "yams"]),
        ("ecaflip", &["jass", "redistribution", "reflexes", "topkaj", "yams"]),
    ];

    /// Même bornée dès deux états, par une suite d'un seul et jusqu'à des paquets d'un seul,
    /// la recherche trouve ce que trouve celle qui n'écarte rien : les mêmes dégâts, en autant
    /// de lancers. L'approchée n'en trouve jamais plus, presque autant avec cinq états par
    /// tour ou dix nœuds par niveau de PA, et autant quand rien ne l'arrête.
    #[test]
    fn rien_de_meilleur_n_est_ecarte() {
        let (mut fautes, mut bornees, mut moindres) = (Vec::new(), 0, 0);
        let (mut meilleures, mut a_cinq, mut a_dix_noeuds) = (0.0, 0.0, 0.0);
        chaque_deck(CHOISIS, 8, 6, |classe, rs, deck| {
            // Sans rien écarter, certains combats seraient trop longs.
            let complete = moteur(rs, deck, false).sous_budget(300_000);
            let sans_borne = recherche(&complete, usize::MAX, 1, 0);
            let Some((attendu, lancers)) = chemin(&complete, &sans_borne, 1, false) else {
                return;
            };
            let moteur = moteur(rs, deck, true);
            let bornee = recherche(&moteur, 2, 1, 0);
            let trouve = chemin(&moteur, &bornee, 1, false).map(|(c, lancers)| (c.total, lancers));
            bornees += usize::from(!bornee.valeurs.lock().unwrap().is_empty());
            if trouve != Some((attendu.total, lancers)) {
                fautes.push(format!("{classe} {deck:?} : {trouve:?} au lieu de {:?}", (attendu.total, lancers)));
            }
            meilleures += attendu.total.as_f64();
            for (largeur, noeuds) in [(2, TOUS), (5, TOUS), (100, 10), (usize::MAX, TOUS)] {
                let approchee = Recherche { approchee: true, noeuds, ..recherche(&moteur, largeur, largeur, 0) };
                let total = chemin(&moteur, &approchee, 1, true).expect("rien ne l'arrête").0.total;
                moindres += usize::from(total < attendu.total);
                match largeur {
                    5 => a_cinq += total.as_f64(),
                    100 => a_dix_noeuds += total.as_f64(),
                    _ => {}
                }
                if total > attendu.total || (largeur == usize::MAX && total != attendu.total) {
                    fautes.push(format!("{classe} {deck:?}, à {largeur} : {total:?} pour {:?}", attendu.total));
                }
            }
        });
        assert!(fautes.is_empty(), "{}", fautes.join("\n"));
        assert!(bornees >= 40, "{bornees} recherches bornées seulement");
        assert!(moindres > 0, "l'approchée n'a rien écarté");
        assert!(a_cinq > 0.995 * meilleures, "à cinq états : {a_cinq:.0} pour {meilleures:.0}");
        assert!(a_dix_noeuds > 0.98 * meilleures, "à dix nœuds : {a_dix_noeuds:.0} pour {meilleures:.0}");
    }

    /// Avec très peu d'états, ou de nœuds, l'approchée trouve encore la meilleure rotation ou
    /// presque : elle ouvre d'abord les meilleurs nœuds, donne sa valeur à une Main, pèse les
    /// compteurs qui n'apparaissent qu'en cours de combat, davantage ceux qui n'ont pas de
    /// durée, et garde de chaque groupe. Il faut chacun de ces choix à l'un de ces decks.
    #[test]
    fn l_approchee_garde_ce_qui_promet() {
        let decks: [(&str, &[&str], u8, usize, usize); 6] = [
            ("pandawa", &["absinthe", "bombance", "ethylo", "pandatak", "picole", "ribote"], 4, 100, 10),
            ("ecaflip", &["baraka", "esprit_felin", "langue_rapeuse", "lapement", "rekop", "toupet", "yams"], 8, 5, TOUS),
            ("xelor", &["compte_goutte", "gelure", "glas", "ralentissement", "refraction", "souvenir"], 4, 5, TOUS),
            ("huppermage", &["propagation", "rafale", "stalactite", "surcharge_runique", "tribut", "volcan"], 4, 5, TOUS),
            ("iop", &["accumulation", "colere_de_iop", "emprise", "epee_de_iop", "friction", "massacre"], 6, 10, TOUS),
            ("forgelance", &["charge_heroique", "eclipse", "jormun", "lance_pierre", "noa", "renommee", "vajra"], 4, 5, TOUS),
        ];
        for (classe, deck, tours, largeur, noeuds) in decks {
            let rs = regles(classe);
            let deck: Vec<String> = deck.iter().map(|s| s.to_string()).collect();
            let moteur = banc(&rs, &deck, tours, true).unwrap_or_else(|e| panic!("{deck:?} : {e}"));
            let exacte = moteur.solve().total;
            let approchee = Recherche { approchee: true, noeuds, ..recherche(&moteur, largeur, largeur, 0) };
            let total = chemin(&moteur, &approchee, 1, true).expect("rien ne l'arrête").0.total;
            assert!(total.as_f64() > 0.985 * exacte.as_f64(), "{classe} {deck:?} : {total:?} pour {exacte:?}");
        }
    }

    /// Une recherche approchée garde d'autant moins d'états que son travail est court, jamais
    /// moins que son plancher, et ne le dépasse guère.
    #[test]
    fn l_approchee_tient_dans_son_travail() {
        let rs = regles("cra");
        let deck: Vec<&str> =
            rs.spells.iter().filter(|s| s.outside_rotation.is_none()).map(|s| s.id.as_str()).take(16).collect();
        let suivre = |travail: u64| {
            let moteur = moteur(&rs, &deck, true);
            let approchee =
                Recherche { approchee: true, travail, au_moins: 3, ..recherche(&moteur, 1_000, 1_000, 0) };
            let (chemin, _) = chemin(&moteur, &approchee, 1, true).unwrap();
            (chemin.vagues[1..].iter().map(Vec::len).collect::<Vec<_>>(), moteur.travail())
        };
        let ((peu, fait), (plus, _)) = (suivre(600_000), suivre(1_200_000));
        assert!(peu.iter().zip(&plus).all(|(peu, plus)| 3 < *peu && peu < plus), "{peu:?} puis {plus:?}");
        assert!(fait < 720_000, "{fait}");
        assert_eq!(suivre(0).0, [3, 3, 3]);
    }

    /// Une boucle approchée se rejoue sans fin, frappe à chaque fois ce qu'elle annonce, et ne
    /// dépasse pas la meilleure.
    #[test]
    fn une_boucle_approchee_se_rejoue_sans_fin() {
        let (mut comparees, mut meilleures, mut trouvees) = (0, 0.0, 0.0);
        chaque_deck(CHOISIS, 4, 6, |classe, rs, deck| {
            let exacte = moteur(rs, deck, true).steady_state_sous(300_000);
            if exacte.gave_up.is_some() {
                return;
            }
            let moteur = moteur(rs, deck, true);
            let boucle = moteur.boucle_approchee(100_000);
            assert_eq!(boucle.gave_up, None, "{classe} {deck:?}");
            let (vaut, meilleure) = (boucle.per_turn_value(), exacte.per_turn_value());
            assert!(vaut < meilleure + 0.001, "{classe} {deck:?} : {vaut} pour {meilleure}");
            comparees += 1;
            meilleures += meilleure;
            trouvees += vaut;

            let frappent = |tours: &[TurnPlan]| -> i64 { tours.iter().map(|t| (t.opening_damage + t.damage).0).sum() };
            assert_eq!(frappent(&boucle.cycle), boucle.per_turn.0, "{classe} {deck:?}");
            let noms = |tours: &[TurnPlan]| -> Vec<Vec<String>> {
                tours.iter().map(|t| t.casts.iter().map(|c| c.spell.clone()).collect()).collect()
            };
            let mut tours = noms(&boucle.opener);
            for _ in 0..3 {
                tours.extend(noms(&boucle.cycle));
            }
            let rejeu = moteur.replay(&tours).unwrap_or_else(|e| panic!("{classe} {deck:?} : {e}"));
            for fois in rejeu.turns[boucle.opener.len()..].chunks(boucle.cycle.len()) {
                assert!(frappent(fois) >= boucle.per_turn.0, "{classe} {deck:?} : {} pour {:?}", frappent(fois), boucle.per_turn);
            }
        });
        assert!(comparees >= 60, "{comparees} boucles comparées seulement");
        assert!(trouvees > 0.995 * meilleures, "{trouvees:.0} pour {meilleures:.0}");
    }

    /// La meilleure boucle renonce au-delà de son travail, et le moteur reste sans limite.
    #[test]
    fn la_meilleure_boucle_renonce_au_dela_de_son_travail() {
        let rs = regles("iop");
        let moteur = moteur(&rs, &["epee_destructrice", "epee_divine", "fureur"], true);
        assert_eq!(moteur.steady_state_sous(0).gave_up, Some(GaveUp::TooMuchWork));
        assert_eq!(moteur.steady_state().gave_up, None);
    }

    /// Un compteur vaut sa pente, au-delà de ce qu'on a pesé compris, et sans durée un cran de
    /// plus par tour d'avant. Une durée n'a rien au-delà.
    #[test]
    fn un_poids_suit_sa_pente_et_les_tours_qui_restent() {
        let part = |dimension: usize, dure: bool, vaut: u8, restent: u8| {
            let mut octets = [0; PROFIL];
            octets[dimension] = vaut;
            let poids = Poids { dimension, bas: 2, haut: 4, vaut: [100, 300], dure };
            poids.part(&Profil { octets, jouees: [0; 2], gardes: [0; RANGS] }, restent)
        };
        assert_eq!([0, 2, 3, 4, 6].map(|vaut| part(0, false, vaut, 1)), [0, 0, 50, 100, 200]);
        assert_eq!([1, 2, 3, 5].map(|restent| part(0, false, 4, restent)), [100, 300, 300, 300]);
        assert_eq!([1, 2, 3, 5].map(|restent| part(0, true, 4, restent)), [100, 300, 500, 900]);
        assert_eq!([3, 4, 6].map(|vaut| part(DUREES, false, vaut, 1)), [50, 100, 100]);
    }

    /// Une combinaison qui compte déjà ne se gagne plus : l'état qui l'a ne surpasse celui qui
    /// ne l'a pas qu'en valant autant de plus, ce tour et le suivant.
    #[test]
    fn une_combinaison_a_gagner_vaut_son_avance() {
        let moteur = moteur(&regles("ecaflip"), &["pile_ou_face", "rekop", "odorat"], true);
        let poker = moteur.poker.as_ref().unwrap();
        // La Puissance de ce tour et du suivant, et les Mains qui la donnent.
        let etat = |crans: [u8; 2], mains: [&str; 2]| {
            let mut etat = moteur.initial_state();
            etat.res[poker.puissance] = crans[0];
            etat.jouees.ensuite = crans[1];
            etat.jouees.combinaisons = mains.map(|id| poker.rang(id).map_or(0, |k| 1 << k));
            etat
        };
        let surpasse = |a: &State, b: &State| {
            let ((groupe, profil), (autre, en_face)) = (moteur.situer(a), moteur.situer(b));
            groupe == autre && profil.surpasse(&en_face, moteur.poker.as_deref())
        };
        let rien = etat([0, 0], ["", ""]);
        let dames = etat([24, 24], ["carre_dame"; 2]);
        let valets = etat([16, 16], ["carre_valet"; 2]);
        assert!(surpasse(&dames, &rien) && surpasse(&dames, &dames));
        assert!(!surpasse(&dames, &valets), "rejouées, les Dames s'y ajouteraient");
        assert!(surpasse(&etat([40, 40], ["carre_dame"; 2]), &valets));
        assert!(!surpasse(&etat([40, 39], ["carre_dame"; 2]), &valets));
        assert!(!surpasse(&etat([39, 40], ["carre_dame"; 2]), &valets));
        // Donnée par une Main tirée au hasard, cette Puissance laisse tout à gagner.
        assert!(surpasse(&etat([16, 16], ["", ""]), &valets));
        // Les suites de deux couleurs ne se comparent pas.
        let suite = |id| etat([0, 0], [id; 2]);
        assert!(!surpasse(&suite("suite_royale_pique"), &suite("suite_royale_coeur")));

        // Le sommet de deux états les surpasse tous les deux.
        let profils = [&dames, &valets].map(|e| moteur.situer(e).1);
        let sommet = profils[0].reunir(&profils[1]);
        assert!(profils.iter().all(|p| sommet.surpasse(p, moteur.poker.as_deref())));
    }

    /// Une moitié va au seul mérite ; de l'autre, chaque groupe garde ses premiers.
    #[test]
    fn une_moitie_va_au_merite_l_autre_aux_groupes() {
        let garder = |combien: usize| {
            let mut tries: Vec<(char, usize)> = "aaaaaabbc".chars().zip(0..).collect();
            repartir(&mut tries, combien, |e| e.0);
            tries.into_iter().map(|e| e.1).collect::<Vec<_>>()
        };
        assert_eq!(garder(6), [0, 1, 2, 6, 7, 8]);
        assert_eq!(garder(3), [0, 6, 8]);
        assert_eq!(garder(2), [0, 6]);
    }

    /// Le dernier tour réunit toutes ses fins en une étape : la meilleure façon de finir.
    #[test]
    fn le_dernier_tour_ne_garde_que_sa_meilleure_fin() {
        let rs = regles("sram");
        let moteur = moteur(&rs, &["fourberie", "arnaque", "larcin"], true);
        let depart = Etape { etat: moteur.initial_state(), degats: Damage::ZERO, lancers: 0, vient_de: 0, issue: None };
        let recherche = recherche(&moteur, 2, 1, 0);
        let mener = |tour: u8, vague: &[Etape]| moteur.vague_suivante(&recherche, tour, vague, 1, false).unwrap();
        let vague = mener(moteur.scenario.horizon - 2, &[depart]);
        let fins = mener(moteur.scenario.horizon - 1, &vague);
        let une_a_une = vague.iter().map(|e| mener(moteur.scenario.horizon - 1, &[*e])[0].degats).max();
        assert!(vague.len() > 1 && fins.len() == 1, "{} étapes, {} fins", vague.len(), fins.len());
        assert_eq!(Some(fins[0].degats), une_a_une);
    }

    /// Le nombre de fils ne change ni la rotation, ni les états gardés, ni le travail compté,
    /// donc pas non plus le budget où une recherche renonce, ni ce qu'une approchée garde.
    #[test]
    fn le_nombre_de_fils_ne_change_rien() {
        let mut compares = 0;
        chaque_deck(CHOISIS, 3, 8, |classe, rs, deck| {
            let suivre = |fils: usize, approchee: bool| {
                let moteur = moteur(rs, deck, true).sous_budget(1_000_000);
                let recherche = if approchee {
                    Recherche { approchee, noeuds: 50, travail: 100_000, ..recherche(&moteur, 20, 20, 0) }
                } else {
                    recherche(&moteur, 20, 4, 3)
                };
                let (chemin, _) = chemin(&moteur, &recherche, fils, true)?;
                let s = moteur.stats();
                let travail = [s.nodes, s.turn_searches, s.outcomes, s.reached, s.revisits, s.dominated];
                Some((chemin.etats(), chemin.tours, travail))
            };
            for approchee in [false, true] {
                let seul = suivre(1, approchee);
                compares += usize::from(seul.is_some() && !approchee);
                for fils in [2, 5] {
                    assert!(suivre(fils, approchee) == seul, "{classe} {deck:?}, à {fils} fils, approchée : {approchee}");
                }
            }
        });
        assert!(compares >= 40, "{compares} recherches comparées seulement");
    }

    /// Une recherche aboutit sous un budget égal à son travail, sauf les rares qui y renoncent
    /// d'avance, et renonce à un de moins.
    #[test]
    fn une_recherche_renonce_juste_au_dela_de_son_budget() {
        let (mut aboutissent, mut renoncent) = (0, 0);
        chaque_deck(CHOISIS, 2, 6, |classe, rs, deck| {
            let suivre = |budget: u64, fils: usize| {
                let moteur = moteur(rs, deck, true).sous_budget(budget);
                let aboutit = chemin(&moteur, &recherche(&moteur, 20, 4, 3), fils, true).is_some();
                let s = moteur.stats();
                (aboutit, s.nodes + 8 * s.reached)
            };
            let (aboutit, travail) = suivre(1_000_000, 1);
            if !aboutit {
                return;
            }
            for fils in [1, 5] {
                let (aboutit, fait) = suivre(travail, fils);
                *(if aboutit { &mut aboutissent } else { &mut renoncent }) += 1;
                assert!(aboutit || fait < travail, "{classe} {deck:?}, à {fils} fils : {travail} suffit");
                assert!(!suivre(travail - 1, fils).0, "{classe} {deck:?}, à {fils} fils : {travail} dépasse");
            }
        });
        assert!(aboutissent >= 50 && 20 * renoncent <= aboutissent, "{renoncent} renoncent pour {aboutissent}");
    }

    /// Une vague bien trop chère se voit avant d'être cherchée : le budget n'y passe pas.
    #[test]
    fn une_recherche_sans_espoir_renonce_aussitot() {
        let rs = regles("ecaflip");
        let deck = ["topkaj", "yams", "bond_du_felin", "seconde_chance", "bonne_pioche", "pile_ou_face", "jass", "kraps"]
            .map(String::from);
        let moteur = |tours: u8| banc(&rs, &deck, tours, true).unwrap_or_else(|e| panic!("{e}"));
        let un_tour = moteur(1);
        un_tour.solve();
        let budget = 4 * un_tour.travail();
        let serre = moteur(3).sous_budget(budget);
        assert!(serre.solve_annulable().is_none());
        assert!(serre.travail() <= budget, "{} pour {budget}", serre.travail());
    }

    /// Un tour plus long que le budget s'arrête en route, et se cherche de nouveau quand le
    /// budget le permet.
    #[test]
    fn un_tour_abandonne_se_cherche_de_nouveau() {
        let rs = regles("ecaflip");
        let deck = ["topkaj", "yams", "bond_du_felin", "seconde_chance", "bonne_pioche", "pile_ou_face", "jass", "kraps"]
            .map(String::from);
        let moteur = || banc(&rs, &deck, 1, true).unwrap_or_else(|e| panic!("{e}"));
        let entier = moteur();
        let attendu = entier.solve().total;
        let borne = moteur().sous_budget(1_000);
        assert!(borne.solve_annulable().is_none());
        let d_un_trait = moteur();
        let (_, ouvert) = d_un_trait.turn_start(&d_un_trait.initial_state(), true);
        d_un_trait.fins_deja_cherchees(&ouvert, true, true, TOUS, true, None).unwrap();
        let (en_route, en_tout) = (borne.stats().nodes, d_un_trait.stats().nodes);
        assert!(en_route < en_tout, "{en_route} lancers sur {en_tout}");
        assert_eq!(entier.stats().nodes, en_tout);
        borne.sans_budget();
        assert_eq!(borne.solve_annulable().unwrap().total, attendu);
        assert_eq!(borne.stats().nodes, en_route + en_tout);
    }

    /// Un point de mieux, et une fin de tour écarte l'autre ; un point qui se discute, et
    /// aucune des deux n'écarte l'autre.
    #[test]
    fn une_fin_de_tour_ecarte_ce_qu_elle_vaut_partout() {
        let rs = regles("xelor");
        let deck = ["gousset", "sablier", "permutation", "fletrissement", "horloge", "fuite_du_temps"];
        let moteur = moteur(&rs, &deck, true);
        let charge = |fin_de_tour: bool| {
            moteur.schedules.iter().position(|s| s.requires_at_turn_end.is_some() == fin_de_tour).unwrap()
        };
        let compteur = |id: &str| moteur.resources.iter().position(|r| r.label == id).unwrap();
        let (gousset, sablier) = (charge(true), charge(false));
        let sans_ordre = compteur("pa_de_la_fuite_du_temps");
        let (telefrag, horloge, cumul) = (compteur("telefrag"), compteur("horloge"), compteur("fletrissement_cumul"));
        let rang = moteur.resources[cumul].cumuls.unwrap();
        let mut nue = moteur.issue(&moteur.start_node(&moteur.initial_state()));
        nue.relances.poser(3, 2);
        for compteur in [telefrag, sans_ordre, horloge, cumul] {
            nue.res[compteur] = 1;
        }
        type Changement<'a> = &'a dyn Fn(&mut Outcome);
        // Ce qui change, puis si la fin changée écarte la nue, et si la nue l'écarte.
        let cas: [(&str, Changement, bool, bool); 10] = [
            ("une relance entamée", &|o| o.fired |= 1, false, true),
            ("un sort revenu plus tôt", &|o| o.relances.poser(3, 1), true, false),
            ("un PA reporté", &|o| o.carry += 1, true, false),
            ("une charge pour le prochain tour", &|o| o.pending[sablier] = 2, true, false),
            ("une charge pour plus tard", &|o| o.pending[sablier] = 3, false, false),
            ("une glyphe armée", &|o| o.arming |= 1 << gousset, true, false),
            ("un cumul de plus", &|o| o.res[cumul] += 1, true, false),
            ("un cumul plus récent", &|o| o.frais.poser(rang, 1), true, false),
            ("une durée renouvelée", &|o| o.applied |= 1 << horloge, true, false),
            ("un état sans ordre", &|o| o.res[sans_ordre] = 0, false, false),
        ];
        for (quoi, changer, l_ecarte, ecartee) in cas {
            let mut changee = nue;
            changer(&mut changee);
            assert_eq!(moteur.state_dominates(&changee, &nue), l_ecarte, "{quoi}");
            assert_eq!(moteur.state_dominates(&nue, &changee), ecartee, "{quoi}, dans l'autre sens");
        }
    }

    /// Où chaque cumul a sa durée, un état en vaut un autre s'il en garde autant à chaque
    /// échéance, et le sommet en garde autant que le mieux loti.
    #[test]
    fn le_sommet_compte_les_cumuls_a_chaque_echeance() {
        let rs = regles("xelor");
        let moteur = moteur(&rs, &["fletrissement", "petrification"], true);
        let i = moteur.resources.iter().position(|r| r.label == "fletrissement_cumul").unwrap();
        let max = moteur.resources[i].max;
        let etat = |restent: &Ages| {
            let mut etat = moteur.initial_state();
            etat.res[i] = restent.iter().sum();
            etat.timer[i] = minuteur(max, restent);
            etat.expiring |= Masque::from(restent[0] > 0) << i;
            etat
        };
        let tiennent = |restent: &Ages| -> Ages { std::array::from_fn(|k| restent[k..].iter().sum()) };
        let mut tous: Vec<Ages> = vec![Ages::default()];
        for k in 0..AGES {
            tous = tous
                .iter()
                .flat_map(|restent| {
                    (0..=max - restent.iter().sum::<u8>()).map(move |n| {
                        let mut restent = *restent;
                        restent[k] = n;
                        restent
                    })
                })
                .collect();
        }
        assert!(tous.len() > 30, "{}", tous.len());
        for a in &tous {
            for b in &tous {
                let ((groupe, de_a), (_, de_b)) = (moteur.situer(&etat(a)), moteur.situer(&etat(b)));
                let (gardes_a, gardes_b) = (tiennent(a), tiennent(b));
                let autant = gardes_a.iter().zip(&gardes_b).all(|(x, y)| x >= y);
                assert_eq!(de_a.surpasse(&de_b, None), autant, "{a:?} contre {b:?}");
                let sommet = moteur.du_profil(&groupe, &de_a.reunir(&de_b));
                let lus = ages(max, sommet.res[i], sommet.timer[i]);
                let attendu: Ages = std::array::from_fn(|k| gardes_a[k].max(gardes_b[k]));
                assert_eq!(tiennent(&lus), attendu, "{a:?} et {b:?}");
                assert_eq!(sommet, etat(&lus), "{a:?} et {b:?}");
            }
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
                assert!(dure.surpasse(&passe, None), "{longue} contre {courte}");
                assert_eq!(passe.surpasse(&dure, None), rang == moindre, "{courte} contre {longue}");

                let (_, haute) = moteur.situer(&etat(2, courte));
                let sommet = moteur.du_profil(&groupe, &dure.reunir(&haute));
                assert_eq!(sommet, etat(2, longue), "{longue} et {courte}");
            }
        }
    }
}
