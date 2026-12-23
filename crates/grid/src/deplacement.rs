//! Les déplacements forcés : leur direction, leur longueur, ce qui les arrête, et
//! qui ils percutent.

use std::cmp::Ordering;

use crate::Case;

/// Un pas dans l'une des huit directions.
pub type Pas = (i16, i16);

/// La direction d'une poussée, de son origine vers celui qu'elle éloigne : la
/// diagonale quand les deux écarts sont égaux, sinon l'axe du plus grand. `None`
/// sur l'origine même. Une attirance va en sens inverse.
pub fn direction(origine: Case, cible: Case) -> Option<Pas> {
    let (dx, dy) = (cible.x - origine.x, cible.y - origine.y);
    if dx == 0 && dy == 0 {
        return None;
    }
    Some(match dx.abs().cmp(&dy.abs()) {
        Ordering::Equal => (dx.signum(), dy.signum()),
        Ordering::Greater => (dx.signum(), 0),
        Ordering::Less => (0, dy.signum()),
    })
}

/// Ce qui met fin à un déplacement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arret {
    /// Il va au bout.
    AuBout,
    /// La case suivante n'est pas libre, ou, en diagonale, l'un de ses deux angles.
    Barre,
    /// Il entre sur une case qui le retient : un piège.
    Retenu,
}

/// Ce qu'un déplacement a fait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trajet {
    /// Les cases traversées, dans l'ordre : la dernière est l'arrivée.
    pub cases: Vec<Case>,
    pub arret: Arret,
    /// Ce qui manque à la distance, en cases : un pas diagonal en vaut deux.
    pub restantes: i32,
}

impl Trajet {
    /// Où le déplacement s'arrête, parti de `depart`.
    pub fn arrivee(&self, depart: Case) -> Case {
        self.cases.last().copied().unwrap_or(depart)
    }
}

/// Déplace de `distance` cases depuis `depart`, dans la direction `pas`. En
/// diagonale, un pas couvre deux cases, arrondi au-dessus, et les deux cases de
/// l'angle doivent être libres elles aussi. `retient` dit quelles cases arrêtent
/// celui qui y entre.
pub fn trajet(
    depart: Case,
    (ux, uy): Pas,
    distance: i32,
    libre: impl Fn(Case) -> bool,
    retient: impl Fn(Case) -> bool,
) -> Trajet {
    let diagonal = ux != 0 && uy != 0;
    let largeur = if diagonal { 2 } else { 1 };
    let voulus = (distance.max(0) + largeur - 1) / largeur;
    let mut t = Trajet { cases: Vec::new(), arret: Arret::AuBout, restantes: 0 };
    let mut ici = depart;
    for faits in 0..voulus {
        let suivante = Case::new(ici.x + ux, ici.y + uy);
        let passe = libre(suivante)
            && (!diagonal || (libre(Case::new(suivante.x, ici.y)) && libre(Case::new(ici.x, suivante.y))));
        if !passe {
            t.arret = Arret::Barre;
            t.restantes = (voulus - faits) * largeur;
            break;
        }
        ici = suivante;
        t.cases.push(ici);
        if retient(ici) {
            t.arret = Arret::Retenu;
            t.restantes = (voulus - faits - 1) * largeur;
            break;
        }
    }
    t
}

/// Ceux qu'une poussée barrée percute : la file collée devant l'arrivée, dans la
/// direction de la poussée, jusqu'à la première case sans personne et sans dépasser
/// les cases restantes. `occupant` dit qui se tient sur une case.
pub fn file<T>(arrivee: Case, (ux, uy): Pas, restantes: i32, occupant: impl Fn(Case) -> Option<T>) -> Vec<T> {
    let longueur = i16::try_from(restantes.max(0)).unwrap_or(i16::MAX);
    (1..=longueur)
        .map_while(|n| occupant(Case::new(arrivee.x + ux * n, arrivee.y + uy * n)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn c(x: i16, y: i16) -> Case {
        Case::new(x, y)
    }

    #[test]
    fn la_diagonale_veut_des_ecarts_egaux() {
        let o = c(0, 0);
        assert_eq!(direction(o, c(3, 0)), Some((1, 0)));
        assert_eq!(direction(o, c(0, -2)), Some((0, -1)));
        assert_eq!(direction(o, c(-2, 2)), Some((-1, 1)));
        assert_eq!(direction(o, c(2, 1)), Some((1, 0)));
        assert_eq!(direction(o, c(-4, 5)), Some((0, 1)));
        assert_eq!(direction(o, o), None);
    }

    /// Sur un axe, un pas par case. En diagonale, un pas pour deux, arrondi
    /// au-dessus.
    #[test]
    fn la_diagonale_fait_la_moitie_des_pas() {
        let va = |pas, distance| trajet(c(0, 0), pas, distance, |_| true, |_| false);
        assert_eq!(va((1, 0), 3).cases, vec![c(1, 0), c(2, 0), c(3, 0)]);
        assert_eq!(va((1, -1), 4).cases, vec![c(1, -1), c(2, -2)]);
        assert_eq!(va((1, 1), 3).cases.len(), 2);
        assert_eq!(va((1, 1), 1).arrivee(c(0, 0)), c(1, 1));
        assert_eq!(va((1, 0), 0).arrivee(c(0, 0)), c(0, 0));
        assert_eq!(va((1, 1), 3).restantes, 0);
    }

    /// Un obstacle arrête devant lui ; en diagonale, un seul angle occupé suffit,
    /// et chaque pas manqué vaut deux cases.
    #[test]
    fn un_obstacle_ou_un_angle_arrete() {
        let mur = |m: Case| move |x: Case| x != m;
        let axe = trajet(c(0, 0), (1, 0), 4, mur(c(3, 0)), |_| false);
        assert_eq!((axe.arrivee(c(0, 0)), axe.arret, axe.restantes), (c(2, 0), Arret::Barre, 2));
        for angle in [c(2, 1), c(1, 2)] {
            let coin = trajet(c(0, 0), (1, 1), 4, mur(angle), |_| false);
            assert_eq!((coin.arrivee(c(0, 0)), coin.arret, coin.restantes), (c(1, 1), Arret::Barre, 2));
        }
    }

    /// Une case qui retient laisse entrer, puis arrête.
    #[test]
    fn une_case_qui_retient_arrete_apres_l_entree() {
        let t = trajet(c(0, 0), (0, 1), 4, |_| true, |x| x == c(0, 2));
        assert_eq!((t.arrivee(c(0, 0)), t.arret, t.restantes), (c(0, 2), Arret::Retenu, 2));
        let au_bout = trajet(c(0, 0), (0, 1), 2, |_| true, |x| x == c(0, 2));
        assert_eq!((au_bout.arret, au_bout.restantes), (Arret::Retenu, 0));
    }

    /// La file s'arrête au premier vide, et aux cases restantes.
    #[test]
    fn la_file_suit_la_poussee() {
        let poses = [c(1, 0), c(2, 0), c(4, 0)];
        let qui = |x: Case| poses.iter().position(|&p| p == x);
        assert_eq!(file(c(0, 0), (1, 0), 4, qui), vec![0, 1]);
        assert_eq!(file(c(0, 0), (1, 0), 1, qui), vec![0]);
        assert_eq!(file(c(0, 0), (0, 1), 4, qui), Vec::<usize>::new());
        assert_eq!(file(c(0, 0), (1, 0), 0, qui), Vec::<usize>::new());
    }
}
