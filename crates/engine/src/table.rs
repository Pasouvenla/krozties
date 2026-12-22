//! La table des dégâts d'un sort, remplie à la demande : une entrée se calcule à
//! sa première lecture. Un sort dont les dégâts suivent beaucoup de compteurs en
//! a des millions, et une recherche n'en lit qu'une petite part.

use dofus_damage::Damage;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;

/// Les entrées d'une page : quatre kilo-octets, alloués quand on y lit.
const PAGE: usize = 512;

/// Au-delà, la seule liste des pages prendrait cinquante méga-octets : la table
/// ne garde rien et chaque lecture recalcule. Aucun deck jouable n'en approche.
const ENTREES_MAX: usize = 1 << 30;

type Page = Box<[AtomicI64]>;

/// Une entrée vaut zéro tant qu'elle n'est pas calculée, puis son montant plus un.
#[derive(Debug)]
pub(crate) struct Table {
    pages: Vec<OnceLock<Page>>,
}

impl Table {
    /// Une table de `entrees` entrées, toutes à calculer.
    pub(crate) fn de(entrees: usize) -> Self {
        let gardees = if entrees > ENTREES_MAX { 0 } else { entrees };
        Table {
            pages: (0..gardees.div_ceil(PAGE)).map(|_| OnceLock::new()).collect(),
        }
    }

    /// L'entrée `index`, que `calculer` donne la première fois. Deux fils qui la
    /// lisent ensemble la calculent tous deux, et trouvent le même montant.
    #[inline]
    pub(crate) fn lire(&self, index: usize, calculer: impl FnOnce() -> Damage) -> Damage {
        if self.pages.is_empty() {
            return calculer();
        }
        let page = self.pages[index / PAGE].get_or_init(|| (0..PAGE).map(|_| AtomicI64::new(0)).collect());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Chaque entrée se calcule une fois, à sa première lecture, un montant nul
    /// compris, et garde son montant.
    #[test]
    fn une_entree_se_calcule_une_seule_fois() {
        let table = Table::de(3 * PAGE + 1);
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

    /// Une table trop grande pour être gardée rend quand même ses montants.
    #[test]
    fn une_table_demesuree_se_recalcule() {
        let table = Table::de(usize::MAX);
        assert!(table.pages.is_empty());
        assert_eq!(table.lire(usize::MAX - 1, || Damage(5)), Damage(5));
        assert_eq!(table.lire(usize::MAX - 1, || Damage(6)), Damage(6));
    }
}
