//! La Main de l'Ecaflip. Ses cartes sont des compteurs comme les autres ; ici, ce qu'une
//! Main donne une fois jouée, au tour même et aux deux suivants.

use super::*;

/// Des cartes : celles qu'on connaît, un bit chacune, et combien d'autres, tirées au hasard.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub(super) struct Cartes {
    connues: u16,
    au_hasard: u8,
}

impl Cartes {
    fn combien(self) -> u8 {
        self.connues.count_ones() as u8 + self.au_hasard
    }

    fn aucune(self) -> bool {
        self == Cartes::default()
    }
}

/// Ce que les Mains des tours passés donnent encore.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(super) struct Jouees {
    /// Les combinaisons qui comptent ce tour, puis celles qui compteront encore au suivant.
    pub(super) combinaisons: [u32; 2],
    /// Les crans de Puissance qui compteront encore au suivant.
    pub(super) ensuite: u8,
    /// La Table, et les tours qu'elle tient, celui-ci compris.
    pub(super) table: Cartes,
    pub(super) reste: u8,
}

impl Jouees {
    /// Ce que le tour qui s'ouvre en lit.
    pub(super) fn pour_ce_tour(&self) -> Jouees {
        Jouees { combinaisons: [self.combinaisons[0], 0], table: self.table, ..Jouees::default() }
    }
}

/// Ce qu'un tour fait de la Main.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(super) struct DuTour {
    /// Les combinaisons qui comptent, et celles que ce tour a jouées.
    comptees: u32,
    posees: u32,
    /// Les crans de Puissance que ses Mains tirées au hasard valent en moyenne.
    hasard: u8,
    table: Cartes,
    /// La Table date de ce tour.
    fraiche: bool,
    /// Elle reviendra en main au prochain.
    pub(super) revient: bool,
}

impl DuTour {
    pub(super) fn depuis(jouees: &Jouees) -> DuTour {
        DuTour { comptees: jouees.combinaisons[0], table: jouees.table, ..DuTour::default() }
    }

    /// Ce que le tour suivant en lira.
    pub(super) fn issue(self) -> DuTour {
        DuTour { comptees: 0, ..self }
    }

    /// Oublie ce que seul le tour suivant lirait.
    #[inline(always)]
    pub(super) fn oublier_la_suite(&mut self) {
        *self = DuTour { comptees: self.comptees, table: self.table, ..DuTour::default() };
    }

    /// La Table, et ce qu'elle devient au prochain tour.
    pub(super) fn ce_qui_reste(&self) -> DuTour {
        DuTour { table: self.table, fraiche: self.fraiche, revient: self.revient, ..DuTour::default() }
    }

    /// Zéro quand aucune Main ne se joue.
    #[inline(always)]
    pub(super) fn empreinte(&self) -> u32 {
        let table = u32::from(self.table.connues) | u32::from(self.table.au_hasard) << 16;
        let suite = u32::from(self.fraiche) << 20 | u32::from(self.revient) << 21 | u32::from(self.hasard) << 24;
        let jouees = self.posees.wrapping_mul(0x9E37_79B1) ^ self.comptees.wrapping_mul(0x85EB_CA77);
        jouees ^ table ^ suite
    }
}

#[derive(Debug)]
struct Combinaison {
    id: String,
    /// Des cartes, et combien il en faut.
    cartes: Vec<(u16, Comparaison, u8)>,
    crans: u8,
    /// Le bit de sa couleur dans le compteur des suites, zéro pour les autres.
    couleur: u8,
}

/// Ce qu'une carte de la Table ajoute à un compteur.
#[derive(Debug)]
struct Apport {
    compteur: usize,
    max: u8,
    par_carte: Vec<u8>,
}

/// Une Main vient d'être jouée.
pub(super) enum Jeu<'a> {
    Combinaison(&'a str),
    AuHasard,
    /// Ses cartes passent sur la Table, sans plus.
    Rien,
}

#[derive(Debug)]
pub(super) struct Poker {
    /// Le compteur de chaque carte, par son bit, et celui des cartes tirées au hasard.
    cartes: Vec<usize>,
    tirees: usize,
    /// Tous ceux-là, en masque.
    compteurs: Masque,
    taille: u8,
    mains: Mains,
    combinaisons: Vec<Combinaison>,
    /// Celles qui sont la suite d'une couleur.
    suites: u32,
    pub(super) puissance: usize,
    couleurs: usize,
    apports: Vec<Apport>,
    /// Les cartes qu'il sert de garder sur la Table.
    utiles: u16,
}

impl Poker {
    /// `reprend` : un sort peut reprendre la Table. `pousse` : les Dommages Poussée comptent.
    pub(super) fn new(
        ruleset: &Ruleset,
        rangs: &HashMap<String, usize>,
        resources: &[Resource],
        reprend: bool,
        pousse: bool,
    ) -> Option<Poker> {
        let main = ruleset.hand.as_ref()?;
        let ids = ruleset.cartes();
        let masque = |c: &ResourceIs| {
            c.resources().iter().filter_map(|r| ids.iter().position(|id| id == r)).fold(0u16, |m, b| m | 1 << b)
        };
        let combinaisons: Vec<Combinaison> = main
            .combinations
            .iter()
            .map(|c| Combinaison {
                id: c.id.clone(),
                cartes: c
                    .all_of
                    .iter()
                    .map(|x| {
                        let (comparaison, seuil) = comparaison(x);
                        (masque(x), comparaison, seuil)
                    })
                    .collect(),
                crans: ruleset.crans(&main.power, c.power).unwrap_or(0),
                couleur: c.suit.map_or(0, |s| 1 << s),
            })
            .collect();
        let apports: Vec<Apport> = main
            .table
            .iter()
            .map(|t| Apport {
                compteur: rangs[&t.resource],
                max: resources[rangs[&t.resource]].max,
                par_carte: ids
                    .iter()
                    .map(|c| t.per_card.get(c).and_then(|v| ruleset.crans(&t.resource, *v)).unwrap_or(0))
                    .collect(),
            })
            .filter(|a| pousse || resources[a.compteur].change_les_lignes())
            .collect();
        let cartes: Vec<usize> = ids.iter().map(|c| rangs[c]).collect();
        let tirees = rangs[&main.drawn];
        let donne = |b: &usize| reprend || apports.iter().any(|a| a.par_carte[*b] > 0);
        Some(Poker {
            compteurs: cartes.iter().fold(1 << tirees, |m, r| m | 1 << r),
            utiles: (0..cartes.len()).filter(donne).fold(0, |m, b| m | 1 << b),
            mains: Mains::new(&combinaisons, cartes.len(), main.size),
            suites: combinaisons.iter().enumerate().filter(|(_, c)| c.couleur > 0).fold(0, |m, (k, _)| m | 1 << k),
            puissance: rangs[&main.power],
            couleurs: rangs[&main.suits],
            taille: main.size,
            cartes,
            tirees,
            combinaisons,
            apports,
        })
    }

    /// Le rang d'une combinaison.
    pub(super) fn rang(&self, id: &str) -> Option<usize> {
        self.combinaisons.iter().position(|c| c.id == id)
    }

    /// Ces cartes, en masque.
    pub(super) fn masque(&self, compteurs: impl Iterator<Item = usize>) -> u16 {
        compteurs.filter_map(|r| self.cartes.iter().position(|c| *c == r)).fold(0, |m, b| m | 1 << b)
    }

    /// Les compteurs des cartes, tirées comprises.
    pub(super) fn compteurs(&self) -> impl Iterator<Item = usize> + '_ {
        self.cartes.iter().copied().chain([self.tirees])
    }

    /// Ceux où se compte ce que donnent les Mains jouées.
    pub(super) fn donnes(&self) -> impl Iterator<Item = usize> + '_ {
        self.apports.iter().map(|a| a.compteur).chain([self.puissance, self.couleurs])
    }

    fn main_de(&self, res: &[u8; MAX_RESOURCES]) -> Cartes {
        let connues = self.cartes.iter().enumerate().fold(0, |m, (b, &r)| m | u16::from(res[r]) << b);
        Cartes { connues, au_hasard: res[self.tirees] }
    }

    /// Les cartes que ce gain ajoute à la Main, tant qu'elle a de la place.
    pub(super) fn piochees(&self, compteur: usize, combien: u8, res: &[u8; MAX_RESOURCES]) -> u8 {
        if self.compteurs & (1 << compteur) == 0 {
            return combien;
        }
        combien.min(self.taille.saturating_sub(self.main_de(res).combien()))
    }

    /// La combinaison d'une Main pleine, par son rang.
    pub(super) fn combinaison(&self, res: &[u8; MAX_RESOURCES]) -> Option<usize> {
        self.mains.valeur(self.main_de(res).connues)?.rang
    }

    /// Une Main pleine qui a une combinaison, ou peut en avoir une.
    pub(super) fn gagnante(&self, res: &[u8; MAX_RESOURCES]) -> bool {
        let main = self.main_de(res);
        main.combien() == self.taille && self.mains.valeur(main.connues).is_some()
    }

    /// Combien de tirages de ses cartes au hasard donnent cette combinaison à la Main.
    pub(super) fn tirages(&self, res: &[u8; MAX_RESOURCES], rang: usize) -> i64 {
        let main = self.main_de(res);
        let ordres: i64 = (1..=i64::from(main.au_hasard)).product();
        let pleine = main.combien() == self.taille;
        self.mains.valeur(main.connues).filter(|_| pleine).map_or(0, |v| i64::from(v.pleines[rang]) * ordres)
    }

    /// Les crans que valent ces combinaisons ensemble.
    pub(super) fn crans(&self, combinaisons: u32) -> u8 {
        let mut reste = combinaisons & !self.suites;
        let mut crans = 0u8;
        while reste != 0 {
            crans = crans.saturating_add(self.combinaisons[reste.trailing_zeros() as usize].crans);
            reste &= reste - 1;
        }
        crans
    }

    /// Celles d'entre elles que `Profil` ne range pas : les suites d'une couleur.
    pub(super) fn suites(&self, combinaisons: u32) -> u32 {
        combinaisons & self.suites
    }

    /// Joue toute la Main, pleine s'il le faut.
    pub(super) fn jouer(&self, res: &mut [u8; MAX_RESOURCES], tour: &mut DuTour, pleine: bool) -> Option<Jeu<'_>> {
        let main = self.main_de(res);
        if main.aucune() || (pleine && main.combien() < self.taille) {
            return None;
        }
        self.tenir(res, Cartes::default());
        Some(self.compter(res, tour, main))
    }

    /// Pioche cette carte, puis joue toutes celles de sa couleur si la Main en avait une.
    pub(super) fn jouer_la_couleur(
        &self,
        res: &mut [u8; MAX_RESOURCES],
        tour: &mut DuTour,
        couleur: u16,
        pioche: u16,
    ) -> Option<Jeu<'_>> {
        let mut main = self.main_de(res);
        let avait = main.connues & couleur != 0;
        if main.combien() < self.taille {
            main.connues |= pioche;
        }
        let jouees = if avait { main.connues & couleur } else { 0 };
        self.tenir(res, Cartes { connues: main.connues & !jouees, ..main });
        avait.then(|| self.compter(res, tour, Cartes { connues: jouees, au_hasard: 0 }))
    }

    /// Compte la combinaison de ces cartes, une fois tant qu'elle dure, et les met sur la Table.
    fn compter(&self, res: &mut [u8; MAX_RESOURCES], tour: &mut DuTour, cartes: Cartes) -> Jeu<'_> {
        self.mettre_sur_la_table(res, tour, cartes);
        tour.fraiche = !tour.table.aucune();
        let valeur = self.mains.valeur(cartes.connues).filter(|_| cartes.combien() == self.taille);
        let Some(valeur) = valeur else { return Jeu::Rien };
        let Some(rang) = valeur.rang else {
            tour.hasard = tour.hasard.saturating_add(valeur.crans);
            res[self.puissance] = res[self.puissance].saturating_add(valeur.crans);
            return Jeu::AuHasard;
        };
        let combinaison = &self.combinaisons[rang];
        if tour.comptees & (1 << rang) == 0 {
            res[self.puissance] = res[self.puissance].saturating_add(combinaison.crans);
            res[self.couleurs] |= combinaison.couleur;
        }
        tour.comptees |= 1 << rang;
        tour.posees |= 1 << rang;
        Jeu::Combinaison(&combinaison.id)
    }

    /// Les combinaisons qui comptent, et les tours qui leur restent après celui-ci.
    pub(super) fn comptees(&self, avant: &Jouees, tour: &DuTour) -> impl Iterator<Item = (&str, u8)> {
        let (comptees, posees, encore) = (tour.comptees, tour.posees, avant.combinaisons[1]);
        let y_est = |masque: u32, rang: usize| masque >> rang & 1 == 1;
        let restent = move |k| if y_est(posees, k) { TOURS_APRES } else { u8::from(y_est(encore, k)) };
        let comptent = self.combinaisons.iter().enumerate().filter(move |(k, _)| y_est(comptees, *k));
        comptent.map(move |(k, c)| (c.id.as_str(), restent(k)))
    }

    pub(super) fn defausser(&self, res: &mut [u8; MAX_RESOURCES]) {
        self.tenir(res, Cartes::default());
    }

    /// Les cartes de la Table reviennent en main, s'il y en a.
    pub(super) fn reprendre(&self, res: &mut [u8; MAX_RESOURCES], tour: &mut DuTour) {
        if !tour.table.aucune() {
            self.tenir(res, tour.table);
            self.mettre_sur_la_table(res, tour, Cartes::default());
            tour.fraiche = false;
        }
    }

    /// La Main ne tient plus que ces cartes.
    fn tenir(&self, res: &mut [u8; MAX_RESOURCES], cartes: Cartes) {
        for (b, &r) in self.cartes.iter().enumerate() {
            res[r] = (cartes.connues >> b & 1) as u8;
        }
        res[self.tirees] = cartes.au_hasard;
    }

    fn mettre_sur_la_table(&self, res: &mut [u8; MAX_RESOURCES], tour: &mut DuTour, cartes: Cartes) {
        tour.table = Cartes { connues: cartes.connues & self.utiles, ..cartes };
        self.compter_la_table(res, tour.table);
    }

    /// Ce que ces cartes donnent sur la Table, une carte au hasard pour ses chances d'y être.
    fn compter_la_table(&self, res: &mut [u8; MAX_RESOURCES], table: Cartes) {
        let tirages = (self.cartes.len() as u32).pow(table.au_hasard.into());
        let manquee = (self.cartes.len() as u32 - 1).pow(table.au_hasard.into());
        for a in &self.apports {
            let parts = |la: bool| {
                let y_est = |b: usize| (table.connues >> b & 1 == 1) == la;
                a.par_carte.iter().enumerate().filter(|(b, _)| y_est(*b)).map(|(_, p)| u32::from(*p)).sum::<u32>()
            };
            let au_hasard = (parts(false) * (tirages - manquee) + tirages / 2) / tirages;
            res[a.compteur] = (parts(true) + au_hasard).min(a.max.into()) as u8;
        }
    }

    /// Ce que le tour ne laisse pas tel quel au suivant : [`Self::tour_suivant`] le recompte.
    pub(super) fn oublier(&self, res: &mut [u8; MAX_RESOURCES]) {
        self.donnes().for_each(|r| res[r] = 0);
    }

    /// Ce que le tour suivant garde des Mains jouées, et `res` tel qu'il s'ouvre.
    pub(super) fn tour_suivant(&self, avant: &Jouees, tour: &DuTour, res: &mut [u8; MAX_RESOURCES]) -> Jouees {
        let [_, encore] = avant.combinaisons;
        let combinaisons = [encore | tour.posees, tour.posees];
        let neuves = self.crans(tour.posees & !encore).saturating_add(tour.hasard);
        res[self.puissance] = avant.ensuite.saturating_add(neuves);
        let suites = self.combinaisons.iter().enumerate().filter(|(k, _)| combinaisons[0] >> k & 1 == 1);
        res[self.couleurs] = suites.fold(0, |m, (_, c)| m | c.couleur);
        let mut reste = if tour.fraiche { TOURS_APRES } else { avant.reste.saturating_sub(1) };
        let mut table = if reste > 0 { tour.table } else { Cartes::default() };
        if tour.revient && !table.aucune() {
            self.tenir(res, table);
            table = Cartes::default();
        }
        if table.aucune() {
            reste = 0;
        }
        self.compter_la_table(res, table);
        Jouees { combinaisons, ensuite: self.crans(tour.posees).saturating_add(tour.hasard), table, reste }
    }

    /// Ce que `a` laisse vaut-il au moins ce que laisse `b`, quoi que jouent les tours
    /// suivants ? Une combinaison déjà jouée ne s'y ajoute plus : il faut l'avoir valu avant.
    pub(super) fn domine(&self, a: &DuTour, b: &DuTour) -> bool {
        let manque = b.posees & !a.posees;
        self.suites(manque) == 0
            && a.hasard >= b.hasard.saturating_add(self.crans(manque))
            && a.ce_qui_reste() == b.ce_qui_reste()
    }
}

/// Les tours que tient ce qu'une Main donne, après celui où elle se joue.
const TOURS_APRES: u8 = 2;

/// Ce que des cartes d'une Main lui font valoir, complétées au hasard s'il en manque.
#[derive(Debug)]
struct Valeur {
    /// Pour chaque combinaison, combien de Mains pleines l'ont et contiennent ces cartes.
    pleines: Vec<u16>,
    /// Les crans qu'elles valent en moyenne.
    crans: u8,
    /// La combinaison d'une Main pleine.
    rang: Option<usize>,
}

#[derive(Debug)]
struct Mains {
    /// Pour chaque Main, le numéro de sa valeur, à partir de un ; zéro si aucune combinaison
    /// ne peut y venir.
    numeros: Vec<u16>,
    valeurs: Vec<Valeur>,
}

impl Mains {
    fn new(combinaisons: &[Combinaison], cartes: usize, taille: u8) -> Mains {
        let toutes = u16::MAX >> (u16::BITS as usize - cartes);
        let mut mains = Mains { numeros: vec![0; usize::from(toutes) + 1], valeurs: Vec::new() };
        for pleine in (0..=toutes).filter(|m| m.count_ones() == u32::from(taille)) {
            let tient = |c: &Combinaison| {
                c.cartes.iter().all(|&(m, comparaison, n)| comparaison.tient((pleine & m).count_ones() as u8, n))
            };
            let Some(rang) = combinaisons.iter().position(tient) else { continue };
            // Toutes les parties de cette Main, d'elle-même à aucune carte.
            let mut partie = pleine;
            loop {
                let numero = &mut mains.numeros[usize::from(partie)];
                if *numero == 0 {
                    mains.valeurs.push(Valeur { pleines: vec![0; combinaisons.len()], crans: 0, rang: None });
                    *numero = mains.valeurs.len() as u16;
                }
                mains.valeurs[usize::from(*numero) - 1].pleines[rang] += 1;
                if partie == 0 {
                    break;
                }
                partie = (partie - 1) & pleine;
            }
        }
        for (main, numero) in mains.numeros.iter().enumerate().filter(|(_, n)| **n > 0) {
            let valeur = &mut mains.valeurs[usize::from(*numero) - 1];
            let manquent = u64::from(u32::from(taille) - main.count_ones());
            let ordres: u64 = (1..=manquent).product();
            let tirages = (cartes as u64).pow(manquent as u32);
            let crans = valeur.pleines.iter().zip(combinaisons).map(|(n, c)| u64::from(*n) * u64::from(c.crans));
            valeur.crans = u8::try_from((crans.sum::<u64>() * ordres + tirages / 2) / tirages).unwrap_or(u8::MAX);
            valeur.rang = valeur.pleines.iter().position(|n| *n > 0).filter(|_| manquent == 0);
        }
        mains
    }

    fn valeur(&self, connues: u16) -> Option<&Valeur> {
        self.valeurs.get(usize::from(self.numeros[usize::from(connues)]).checked_sub(1)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vagues::tests::{moteur, regles};

    /// Deux fins de tour ne se comparent qu'à Table égale, et une Main jouée ne se rattrape
    /// que par autant de Puissance.
    #[test]
    fn une_main_jouee_ne_se_perd_pas() {
        let moteur = moteur(&regles("ecaflip"), &["yams", "tout_ou_rien", "odorat"], true);
        let poker = moteur.poker.as_ref().unwrap();
        let joue = |id: &str| DuTour { posees: 1 << poker.rang(id).unwrap(), ..DuTour::default() };
        let au_hasard = |hasard: u8| DuTour { hasard, ..DuTour::default() };
        let rien = DuTour::default();
        let valets = joue("carre_valet");
        assert!(poker.domine(&valets, &rien) && poker.domine(&valets, &valets));
        assert!(!poker.domine(&rien, &valets) && !poker.domine(&au_hasard(15), &valets));
        assert!(poker.domine(&au_hasard(16), &valets));
        assert!(!poker.domine(&au_hasard(200), &joue("suite_royale_coeur")));

        let table = |connues: u16| DuTour { table: Cartes { connues, au_hasard: 0 }, ..valets };
        assert!(poker.domine(&table(1), &table(1)));
        assert!(!poker.domine(&table(2), &table(1)));
        assert!(!poker.domine(&DuTour { fraiche: true, ..table(1) }, &table(1)));
        assert!(!poker.domine(&DuTour { revient: true, ..table(1) }, &table(1)));
    }
}
