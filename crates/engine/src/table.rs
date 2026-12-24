//! La table des dégâts d'un sort, remplie à la demande : une entrée se calcule à
//! sa première lecture. Un sort dont les dégâts suivent beaucoup de compteurs en
//! a des millions, et une recherche n'en lit qu'une petite part.

use dofus_damage::Damage;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::OnceLock;

/// Les entrées d'une page : quatre kilo-octets, alloués quand on y lit.
const PAGE: usize = 512;

/// Au-delà, la seule liste des pages prendrait cinquante méga-octets : la table ne garde
/// que ses dernières entrées lues, une par place.
const ENTREES_MAX: usize = 1 << 30;
const PLACES: usize = 1 << 18;

type Page = Box<[AtomicI64]>;

#[derive(Debug)]
pub(crate) enum Table {
    /// Une entrée vaut zéro tant qu'elle n'est pas calculée, puis son montant plus un.
    Entiere(Vec<OnceLock<Page>>),
    Dernieres(OnceLock<Box<[Place]>>),
}

/// Un montant, et l'empreinte de son entrée mêlée à lui : si deux fils y écrivent à la fois,
/// l'une ne va plus avec l'autre, et l'entrée se recalcule.
#[derive(Debug, Default)]
pub(crate) struct Place {
    empreinte: AtomicU64,
    montant: AtomicI64,
}

/// Une autre pour chaque entrée, jamais nulle, et qui ne ressemble pas à ses voisines.
fn empreinte(index: usize) -> u64 {
    let mut n = (index as u64).wrapping_add(1);
    n = (n ^ n >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    n = (n ^ n >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    n ^ n >> 31
}

impl Table {
    /// Une table de `entrees` entrées, toutes à calculer.
    pub(crate) fn de(entrees: usize) -> Self {
        if entrees > ENTREES_MAX {
            return Table::Dernieres(OnceLock::new());
        }
        Table::Entiere((0..entrees.div_ceil(PAGE)).map(|_| OnceLock::new()).collect())
    }

    /// L'entrée `index`, que `calculer` donne la première fois. Deux fils qui la
    /// lisent ensemble la calculent tous deux, et trouvent le même montant.
    #[inline]
    pub(crate) fn lire(&self, index: usize, calculer: impl FnOnce() -> Damage) -> Damage {
        let pages = match self {
            Table::Entiere(pages) => pages,
            Table::Dernieres(places) => return lire_une_place(places, index, calculer),
        };
        let page = pages[index / PAGE].get_or_init(|| (0..PAGE).map(|_| AtomicI64::new(0)).collect());
        let entree = &page[index % PAGE];
        match entree.load(Ordering::Relaxed) {
            0 => {
                let montant = calculer();
                entree.store(montant.0.wrapping_add(1), Ordering::Relaxed);
                montant
            }
            lu => Damage(lu.wrapping_sub(1)),
        }
    }
}

fn lire_une_place(
    places: &OnceLock<Box<[Place]>>,
    index: usize,
    calculer: impl FnOnce() -> Damage,
) -> Damage {
    let empreinte = empreinte(index);
    let place = &places.get_or_init(|| (0..PLACES).map(|_| Place::default()).collect())[empreinte as usize % PLACES];
    let montant = place.montant.load(Ordering::Relaxed);
    if place.empreinte.load(Ordering::Relaxed) ^ montant as u64 == empreinte {
        return Damage(montant);
    }
    let montant = calculer();
    place.montant.store(montant.0, Ordering::Relaxed);
    place.empreinte.store(empreinte ^ montant.0 as u64, Ordering::Relaxed);
    montant
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Chaque entrée se calcule une fois, à sa première lecture, un montant nul
    /// compris, et garde son montant.
    #[test]
    fn une_entree_se_calcule_une_seule_fois() {
        for table in [Table::de(3 * PAGE + 1), Table::de(usize::MAX)] {
            let calculs = Cell::new(0);
            let lire = |i: usize, v: i64| {
                table.lire(i, || {
                    calculs.set(calculs.get() + 1);
                    Damage(v)
                })
            };
            let lues = [(0, 0), (1, 7), (PAGE - 1, 8), (PAGE, 9), (3 * PAGE, i64::MAX)];
            for (i, v) in lues {
                assert_eq!(lire(i, v), Damage(v));
            }
            for (i, v) in lues {
                assert_eq!(lire(i, 123), Damage(v), "l'entrée {i} garde son premier montant");
            }
            assert_eq!(calculs.get(), lues.len());
        }
    }

    /// Une table trop grande pour être gardée rend toujours le montant de l'entrée lue, même
    /// quand plusieurs se disputent une place.
    #[test]
    fn deux_entrees_d_une_meme_place_ne_se_confondent_pas() {
        let table = Table::de(usize::MAX);
        let place = |i: usize| empreinte(i) as usize % PLACES;
        let rivale = (1..).find(|&i| place(i) == place(0)).unwrap();
        for (i, v) in [(0, 5), (rivale, 6), (0, 7), (usize::MAX - 1, 8)] {
            assert_eq!(table.lire(i, || Damage(v)), Damage(v), "l'entrée {i}");
        }
        assert_eq!(table.lire(0, || Damage(9)), Damage(7));
    }
}
