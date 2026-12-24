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
fn trier(vague: &mut [Etape]) {
    vague.sort_unstable_by(|a, b| {
        (b.degats, a.lancers, a.vient_de, &a.issue).cmp(&(a.degats, b.lancers, b.vient_de, &b.issue))
    });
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
    /// Les états gardés, toutes vagues comprises.
    pub etats: usize,
}

/// Ce qui se compare d'un état à l'autre : au moins autant partout, et il le surpasse.
/// Les compteurs d'abord, puis leurs durées, les relances et les PA reportés.
#[derive(Clone, Copy)]
struct Profil([u8; PROFIL]);

const DUREES: usize = MAX_RESOURCES;
const RELANCES: usize = DUREES + MAX_RESOURCES;
/// Combien de cumuls tiennent encore un tour, deux, trois…, pour chaque compteur où chacun a
/// sa durée.
const CUMULS: usize = RELANCES + MAX_SPELLS;
const REPORT: usize = CUMULS + MAX_CUMULS * TOURS;
const PROFIL: usize = REPORT + 1;

impl Profil {
    /// Sans sortie anticipée : le compilateur compare alors plusieurs octets à la fois.
    fn surpasse(&self, autre: &Profil) -> bool {
        self.0.iter().zip(&autre.0).fold(true, |tient, (a, b)| tient & (a >= b))
    }

    /// Le plus modeste des profils qui surpassent les deux.
    fn reunir(&self, autre: &Profil) -> Profil {
        Profil(std::array::from_fn(|d| self.0[d].max(autre.0[d])))
    }
}

/// Les tours qu'un cumul peut tenir encore.
const TOURS: usize = AGES - 1;
/// Une durée sans décompte : l'état tient jusqu'à ce qu'on le retire.
const SANS_FIN: u8 = u8::MAX;
/// L'état frappe encore à l'ouverture du tour, puis s'en va.
const S_ACHEVE: u8 = 1;

/// Ce que vaut, en dégâts, de passer de `bas` à `haut` sur une dimension du profil.
struct Poids {
    dimension: usize,
    bas: u8,
    haut: u8,
    vaut: i64,
}

impl Poids {
    /// La part qu'en a ce profil.
    fn part(&self, profil: &Profil) -> i64 {
        let ecart = |v: u8| i64::from(v.clamp(self.bas, self.haut) - self.bas);
        self.vaut * ecart(profil.0[self.dimension]) / ecart(self.haut)
    }
}

/// Ce que partagent une recherche et celles qui la bornent.
struct Recherche {
    annulable: bool,
    /// Compte-t-elle dans [`AVANCEMENT`] ?
    suivie: bool,
    /// Au-delà de tant d'états, une vague vaut d'être triée de près.
    a_borner: usize,
    /// Les états qu'une première suite garde par tour.
    tete: usize,
    /// Plutôt que la borner, elle n'en garde que ces états-là.
    approchee: bool,
    /// Un paquet se coupe au-delà de ce nombre d'états par tour à venir.
    mince: usize,
    /// Ce que chaque état frappe au mieux d'un tour à l'horizon. `None` si on l'interrompt.
    valeurs: std::sync::Mutex<Map<(u8, State), std::sync::Arc<std::sync::OnceLock<Option<Damage>>>>>,
    poids: std::sync::OnceLock<Vec<Poids>>,
}

impl Recherche {
    fn new(annulable: bool, a_borner: usize, tete: usize, mince: usize) -> Self {
        Self {
            annulable,
            suivie: false,
            a_borner,
            tete,
            approchee: false,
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
        let recherche = Recherche { suivie, ..Recherche::new(annulable, 1_000, 256, 600) };
        self.avancer(&recherche, depuis, departs, self.fils(), true)
    }

    /// Une bonne suite plutôt que la meilleure : à chaque tour, seuls les états les plus
    /// prometteurs avancent, jusqu'à `largeur`.
    pub(super) fn approcher(&self, departs: Vec<Depart>, annulable: bool, largeur: usize) -> Option<Chemin> {
        let recherche = Recherche { suivie: true, approchee: true, ..Recherche::new(annulable, largeur, largeur, 0) };
        self.avancer(&recherche, 0, departs, self.fils(), true)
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
        let mut passees: Vec<Vec<Etape>> = Vec::new();
        for tour in depuis..self.scenario.horizon {
            self.elaguer(&mut vague);
            if self.scenario.dominance && vague.len() > recherche.a_borner {
                if recherche.approchee {
                    let (situes, paquets) = self.grouper(&vague);
                    let poids = self.poids(recherche, tour, &situes, &paquets, fils)?;
                    let par_groupe = recherche.tete.div_ceil(paquets.len());
                    self.garder_les_prometteurs(&mut vague, recherche.tete, par_groupe, poids);
                } else {
                    atteint = self.borner(recherche, tour, &mut vague, atteint, fils, principale)?;
                    self.elaguer(&mut vague);
                }
            }
            if suivi {
                AVANCEMENT.vague(u32::from(tour - depuis), vague.len());
            }
            let suivante = self.vague_suivante(recherche, tour, &vague, fils, suivi)?;
            passees.push(std::mem::replace(&mut vague, suivante));
        }
        // Le travail compté ne dépend des fils qu'en cours de route : lu à la fin, il dit
        // partout la même chose.
        if self.interrompre(recherche.annulable) {
            return None;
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

    /// Les états où mènent les tours de cette vague, triés, chacun par sa meilleure façon d'y
    /// arriver.
    fn vague_suivante(
        &self,
        recherche: &Recherche,
        tour: u8,
        vague: &[Etape],
        fils: usize,
        suivi: bool,
    ) -> Option<Vec<Etape>> {
        let odd = self.turn_is_odd(tour);
        let dernier = tour + 1 == self.scenario.horizon;
        let travail: Vec<(State, bool)> = vague.iter().map(|e| (e.etat, odd)).collect();
        self.chercher_les_tours(&travail, dernier, fils, recherche.annulable, suivi)?;
        // Ce que ces étapes de la vague atteignent, chaque état dans la part de son empreinte.
        let atteindre = |parts: &mut [Reunion], etapes: std::ops::Range<usize>| {
            let mut atteints = 0;
            for vient_de in etapes {
                if self.interrompre(recherche.annulable) {
                    return None;
                }
                let e = &vague[vient_de];
                let (ouverture, ouvert) = self.turn_start(&e.etat, odd);
                let fins = self.fins_du_tour(&ouvert, odd, dernier);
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
        let mut suivante: Vec<Etape> = parts.into_iter().flat_map(|part| part.etapes).collect();
        trier(&mut suivante);
        Some(suivante)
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
            if deja.iter().take(compares).any(|g| g.surpasse(&profil)) {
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

        let mince = recherche.mince * usize::from(self.scenario.horizon - tour - 1);
        let lire = |i: usize, d: usize| situes[i].1.0[d];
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
            let profils: Vec<Profil> = fourni.iter().map(|&i| situes[i].1).collect();
            let poids = self.peser(recherche, tour, &situes[fourni[0]].0, &profils, fils)?;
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
        for t in tour..self.scenario.horizon {
            self.garder_les_prometteurs(&mut etapes, 2 * combien, usize::MAX, poids);
            self.elaguer(&mut etapes);
            self.garder_les_prometteurs(&mut etapes, combien, usize::MAX, poids);
            etapes = self.vague_suivante(recherche, t, &etapes, fils, false)?;
        }
        etapes.first().map(|e| e.degats)
    }

    /// Les étapes qui promettent le plus : leurs dégâts, et la moitié de ce que pèse leur
    /// profil. Un compteur ne rend tout ce qu'il vaut que s'il reste des tours pour en jouer.
    fn garder_les_prometteurs(
        &self,
        vague: &mut Vec<Etape>,
        combien: usize,
        par_groupe: usize,
        poids: &[Poids],
    ) {
        if vague.len() <= combien {
            return;
        }
        vague.sort_by_cached_key(|e| {
            let (_, profil) = self.situer(&e.etat);
            std::cmp::Reverse(e.degats.0 + poids.iter().map(|p| p.part(&profil)).sum::<i64>() / 2)
        });
        if par_groupe < combien {
            let mut gardes: Map<State, usize> = Map::default();
            vague.retain(|e| {
                let deja = gardes.entry(self.situer(&e.etat).0).or_default();
                *deja += 1;
                *deja <= par_groupe
            });
        }
        vague.truncate(combien);
        trier(vague);
    }

    /// Ce que pèse chaque dimension d'un groupe d'états, de la plus lourde à la plus légère :
    /// ce que perd le mieux loti, sur les deux derniers tours, quand elle seule tombe au plus
    /// bas. Celles qui n'y perdent rien n'y sont pas.
    fn peser(
        &self,
        recherche: &Recherche,
        tour: u8,
        groupe: &State,
        profils: &[Profil],
        fils: usize,
    ) -> Option<Vec<Poids>> {
        let extreme = |d: usize| {
            let valeurs = || profils.iter().map(|p| p.0[d]);
            (valeurs().min().unwrap_or(0), valeurs().max().unwrap_or(0))
        };
        let extremes: [(u8, u8); PROFIL] = std::array::from_fn(extreme);
        let varient: Vec<usize> = (0..PROFIL).filter(|&d| extremes[d].0 < extremes[d].1).collect();
        let sommet = Profil(extremes.map(|(_, haut)| haut));
        let seule = Recherche::new(recherche.annulable, usize::MAX, 1, 0);
        let depuis = tour.max(self.scenario.horizon.saturating_sub(2));
        // Le premier garde tout, chacun des suivants perd une dimension.
        let totaux = partager(varient.len() + 1, fils, |i, fils| {
            let mut profil = sommet;
            if let Some(&d) = i.checked_sub(1).and_then(|i| varient.get(i)) {
                profil.0[d] = extremes[d].0;
            }
            self.plafond(&seule, depuis, self.du_profil(groupe, &profil), fils)
        })?;
        let mut poids: Vec<Poids> = varient
            .iter()
            .zip(&totaux[1..])
            .map(|(&dimension, moindre)| Poids {
                dimension,
                bas: extremes[dimension].0,
                haut: extremes[dimension].1,
                vaut: totaux[0].0 - moindre.0,
            })
            .filter(|p| p.vaut > 0)
            .collect();
        poids.sort_by_key(|p| std::cmp::Reverse(p.vaut));
        Some(poids)
    }

    /// Le groupe d'un état, soit ce que deux états doivent avoir de pareil pour se comparer,
    /// et son profil parmi eux.
    fn situer(&self, etat: &State) -> (State, Profil) {
        let mut groupe = State { carry: 0, cooldown: [0; MAX_SPELLS], ..*etat };
        let mut profil = Profil([0; PROFIL]);
        for (d, relance) in etat.cooldown.iter().enumerate() {
            profil.0[RELANCES + d] = u8::MAX - relance;
        }
        profil.0[REPORT] = etat.carry;
        for (i, r) in self.resources.iter().enumerate() {
            let (valeur, reste, bit) = (etat.res[i], etat.timer[i], 1 << i);
            profil.0[i] = match r.monotone {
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
                    profil.0[CUMULS + rang * TOURS + k - 1] = tiennent;
                }
                continue;
            }
            profil.0[DUREES + i] = if r.duration.is_none() || valeur <= r.default {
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
        let mut etat = State {
            carry: profil.0[REPORT],
            cooldown: std::array::from_fn(|i| u8::MAX - profil.0[RELANCES + i]),
            ..*groupe
        };
        for (i, r) in self.resources.iter().enumerate() {
            etat.res[i] = match r.monotone {
                Monotone::Increasing => profil.0[i],
                Monotone::Decreasing => u8::MAX - profil.0[i],
                Monotone::None => continue,
            };
            if let Some(rang) = r.cumuls {
                // Il n'en tient jamais plus un tour plus tard.
                let mut restent = Ages::default();
                let mut tiennent = etat.res[i];
                for (k, &encore) in profil.0[CUMULS + rang * TOURS..][..TOURS].iter().enumerate() {
                    restent[k] = tiennent.saturating_sub(encore);
                    tiennent = tiennent.min(encore);
                }
                restent[TOURS] = tiennent;
                etat.timer[i] = minuteur(r.max, &restent);
                etat.expiring |= u32::from(restent[0] > 0) << i;
                continue;
            }
            match profil.0[DUREES + i] {
                0 | SANS_FIN => {}
                S_ACHEVE => etat.expiring |= 1 << i,
                duree => etat.timer[i] = duree - S_ACHEVE,
            }
        }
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

    /// Le chemin de cette recherche sur tout le combat, et ses lancers. `None` au-delà du
    /// budget du moteur.
    fn chemin(moteur: &Engine, recherche: &Recherche, fils: usize, principale: bool) -> Option<(Chemin, usize)> {
        let depart = vec![(moteur.initial_state(), Damage::ZERO, 0)];
        let chemin = moteur.avancer(recherche, 0, depart, fils, principale)?;
        let tours = moteur.raconter(0, &chemin.tours);
        let frappe = |t: &TurnPlan| t.casts.iter().fold(t.opening_damage, |somme, c| somme + c.damage);
        let joue = tours.iter().map(frappe).fold(Damage::ZERO, |somme, d| somme + d);
        assert_eq!(joue, chemin.total, "la rotation racontée frappe ce que la recherche annonce");
        Some((chemin, tours.iter().map(|t| t.casts.len()).sum()))
    }

    /// Une durée, un report de PA, une charge en vol, un état sans ordre et une glyphe armée :
    /// chacun change la suite d'un de ces decks.
    const CHOISIS: &[(&str, &[&str])] = &[
        ("iop", &["epee_destructrice", "epee_divine", "fureur"]),
        ("xelor", &["clepsydre", "gelure", "poussiere", "rayon_obscur"]),
        ("xelor", &["distorsion", "gelure", "rouage", "sablier"]),
        ("pandawa", &["absinthe", "brassage", "karcham", "pandikulation"]),
        ("xelor", &["gelure", "gousset", "horloge", "permutation"]),
    ];

    /// Même bornée dès deux états, par une suite d'un seul et jusqu'à des paquets d'un seul,
    /// la recherche trouve ce que trouve celle qui n'écarte rien : les mêmes dégâts, en autant
    /// de lancers. L'approchée n'en trouve jamais plus, presque autant avec cinq états par
    /// tour, et autant quand rien ne l'arrête.
    #[test]
    fn rien_de_meilleur_n_est_ecarte() {
        let (mut fautes, mut bornees, mut moindres) = (Vec::new(), 0, 0);
        let (mut meilleures, mut a_cinq) = (0.0, 0.0);
        chaque_deck(CHOISIS, 8, 6, |classe, rs, deck| {
            // Sans rien écarter, certains combats seraient trop longs.
            let complete = moteur(rs, deck, false).sous_budget(300_000);
            let sans_borne = || Recherche::new(false, usize::MAX, 1, 0);
            let Some((attendu, lancers)) = chemin(&complete, &sans_borne(), 1, false) else {
                return;
            };
            let moteur = moteur(rs, deck, true);
            let bornee = Recherche::new(false, 2, 1, 0);
            let trouve = chemin(&moteur, &bornee, 1, false).map(|(c, lancers)| (c.total, lancers));
            bornees += usize::from(!bornee.valeurs.lock().unwrap().is_empty());
            if trouve != Some((attendu.total, lancers)) {
                fautes.push(format!("{classe} {deck:?} : {trouve:?} au lieu de {:?}", (attendu.total, lancers)));
            }
            for largeur in [2, 5, usize::MAX] {
                let approchee = Recherche { approchee: true, ..Recherche::new(false, largeur, largeur, 0) };
                let total = chemin(&moteur, &approchee, 1, true).map(|(c, _)| c.total);
                moindres += usize::from(total < Some(attendu.total));
                if largeur == 5 {
                    meilleures += attendu.total.as_f64();
                    a_cinq += total.map_or(0.0, |t| t.as_f64());
                }
                if total > Some(attendu.total) || (largeur == usize::MAX && total != Some(attendu.total)) {
                    fautes.push(format!("{classe} {deck:?}, à {largeur} : {total:?} pour {:?}", attendu.total));
                }
            }
        });
        assert!(fautes.is_empty(), "{}", fautes.join("\n"));
        assert!(bornees >= 40, "{bornees} recherches bornées seulement");
        assert!(moindres > 0, "l'approchée n'a rien écarté");
        assert!(a_cinq > 0.995 * meilleures, "{a_cinq:.0} pour {meilleures:.0}");
    }

    /// Le dernier tour réunit toutes ses fins en une étape : la meilleure façon de finir.
    #[test]
    fn le_dernier_tour_ne_garde_que_sa_meilleure_fin() {
        let rs = regles("sram");
        let moteur = moteur(&rs, &["fourberie", "arnaque", "larcin"], true);
        let depart = Etape { etat: moteur.initial_state(), degats: Damage::ZERO, lancers: 0, vient_de: 0, issue: None };
        let recherche = Recherche::new(false, 2, 1, 0);
        let mener = |tour: u8, vague: &[Etape]| moteur.vague_suivante(&recherche, tour, vague, 1, false).unwrap();
        let vague = mener(moteur.scenario.horizon - 2, &[depart]);
        let fins = mener(moteur.scenario.horizon - 1, &vague);
        let une_a_une = vague.iter().map(|e| mener(moteur.scenario.horizon - 1, &[*e])[0].degats).max();
        assert!(vague.len() > 1 && fins.len() == 1, "{} étapes, {} fins", vague.len(), fins.len());
        assert_eq!(Some(fins[0].degats), une_a_une);
    }

    /// Le nombre de fils ne change ni la rotation, ni les états gardés, ni le travail compté,
    /// donc pas non plus le budget où une recherche renonce.
    #[test]
    fn le_nombre_de_fils_ne_change_rien() {
        let mut compares = 0;
        chaque_deck(CHOISIS, 3, 8, |classe, rs, deck| {
            let suivre = |fils: usize| {
                let moteur = moteur(rs, deck, true).sous_budget(1_000_000);
                let (chemin, _) = chemin(&moteur, &Recherche::new(false, 20, 4, 3), fils, true)?;
                let s = moteur.stats();
                Some((chemin.tours, chemin.etats, [s.nodes, s.turn_searches, s.outcomes, s.reached, s.revisits, s.dominated]))
            };
            let seul = suivre(1);
            compares += usize::from(seul.is_some());
            for fils in [2, 5] {
                assert!(suivre(fils) == seul, "{classe} {deck:?}, à {fils} fils");
            }
        });
        assert!(compares >= 40, "{compares} recherches comparées seulement");
    }

    /// Une recherche aboutit sous un budget égal à son travail, et renonce à un de moins.
    #[test]
    fn une_recherche_renonce_juste_au_dela_de_son_budget() {
        let mut limites = 0;
        chaque_deck(CHOISIS, 2, 6, |classe, rs, deck| {
            let suivre = |budget: u64, fils: usize| {
                let moteur = moteur(rs, deck, true).sous_budget(budget);
                let aboutit = chemin(&moteur, &Recherche::new(false, 20, 4, 3), fils, true).is_some();
                let s = moteur.stats();
                (aboutit, s.nodes + 8 * s.reached)
            };
            let (aboutit, travail) = suivre(1_000_000, 1);
            if !aboutit {
                return;
            }
            limites += 1;
            for fils in [1, 5] {
                assert!(suivre(travail, fils).0, "{classe} {deck:?}, à {fils} fils : {travail} suffit");
                assert!(!suivre(travail - 1, fils).0, "{classe} {deck:?}, à {fils} fils : {travail} dépasse");
            }
        });
        assert!(limites >= 25, "{limites} recherches seulement");
    }

    /// Un point de mieux, et une fin de tour écarte l'autre ; un point qui se discute, et
    /// aucune des deux n'écarte l'autre.
    #[test]
    fn une_fin_de_tour_ecarte_ce_qu_elle_vaut_partout() {
        let rs = regles("xelor");
        let moteur = moteur(&rs, &["gousset", "sablier", "permutation", "fletrissement", "horloge"], true);
        let charge = |fin_de_tour: bool| {
            moteur.schedules.iter().position(|s| s.requires_at_turn_end.is_some() == fin_de_tour).unwrap()
        };
        let compteur = |id: &str| moteur.resources.iter().position(|r| r.label == id).unwrap();
        let (gousset, sablier) = (charge(true), charge(false));
        let (telefrag, horloge, cumul) = (compteur("telefrag"), compteur("horloge"), compteur("fletrissement_cumul"));
        let rang = moteur.resources[cumul].cumuls.unwrap();
        let mut nue = moteur.issue(&moteur.start_node(&moteur.initial_state()));
        for compteur in [telefrag, horloge, cumul] {
            nue.res[compteur] = 1;
        }
        type Changement<'a> = &'a dyn Fn(&mut Outcome);
        // Ce qui change, puis si la fin changée écarte la nue, et si la nue l'écarte.
        let cas: [(&str, Changement, bool, bool); 10] = [
            ("une relance entamée", &|o| o.fired |= 1, false, true),
            ("une relance rendue", &|o| o.remises |= 1, true, false),
            ("un PA reporté", &|o| o.carry += 1, true, false),
            ("une charge pour le prochain tour", &|o| o.pending[sablier] = 2, true, false),
            ("une charge pour plus tard", &|o| o.pending[sablier] = 3, false, false),
            ("une glyphe armée", &|o| o.arming |= 1 << gousset, true, false),
            ("un cumul de plus", &|o| o.res[cumul] += 1, true, false),
            ("un cumul plus récent", &|o| o.frais.poser(rang, 1), true, false),
            ("une durée renouvelée", &|o| o.applied |= 1 << horloge, true, false),
            ("un état sans ordre", &|o| o.res[telefrag] = 0, false, false),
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
            etat.expiring |= u32::from(restent[0] > 0) << i;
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
                assert_eq!(de_a.surpasse(&de_b), autant, "{a:?} contre {b:?}");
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
                assert!(dure.surpasse(&passe), "{longue} contre {courte}");
                assert_eq!(passe.surpasse(&dure), rang == moindre, "{courte} contre {longue}");

                let (_, haute) = moteur.situer(&etat(2, courte));
                let sommet = moteur.du_profil(&groupe, &dure.reunir(&haute));
                assert_eq!(sommet, etat(2, longue), "{longue} et {courte}");
            }
        }
    }
}
