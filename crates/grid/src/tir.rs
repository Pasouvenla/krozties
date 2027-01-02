//! Le tir : un lanceur, une case visée, des cibles posées, et qui est touché.
//! L'éloignement de chaque cible se mesure sur la grille. Ni ligne de vue (c'est
//! `vue`, pour l'appelant qui a une carte), ni dégâts (c'est le moteur).

use crate::{cases_de_zone, couvre, crans_de_perte, Case};

/// Les contraintes de lancement d'un sort. `en_ligne` veut dire « que sur un
/// axe » ; les deux booléens à vrai autorisent l'un ou l'autre, les deux à faux
/// laissent viser librement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contraintes {
    pub portee_min: u16,
    pub portee_max: u16,
    pub en_ligne: bool,
    pub en_diagonale: bool,
}

impl Contraintes {
    /// Une portée libre, sans contrainte d'axe. Le défaut de la plupart des
    /// sorts du parc.
    pub const fn libre(portee_min: u16, portee_max: u16) -> Self {
        Self {
            portee_min,
            portee_max,
            en_ligne: false,
            en_diagonale: false,
        }
    }
}

/// Pourquoi un tir ne part pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refus {
    TropPres {
        distance: u16,
        minimum: u16,
    },
    TropLoin {
        distance: u16,
        maximum: u16,
    },
    /// Le sort exige un axe ou une diagonale, la visée n'en suit aucun.
    HorsAxe,
    /// La forme lit la direction du tir, et la visée n'est pas alignée : un tir en
    /// biais n'oriente aucune zone.
    DirectionIndeterminee,
    /// La forme n'est pas dessinée. Voir `cases_de_zone`.
    FormeNonDessinee(char),
}

/// Une cible atteinte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Touche {
    /// Son rang dans la liste passée à `tir`, pour la retrouver.
    pub indice: usize,
    pub case: Case,
    /// Sa distance à la case d'impact, en cases (zéro sur l'impact).
    pub eloignement: u16,
    /// Les crans de perte qu'elle subit, voir [`crans_de_perte`].
    pub crans: u16,
}

/// Ce qu'un tir couvre et qui il atteint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tir {
    pub impact: Case,
    /// Toutes les cases de la zone, triées, sans doublon.
    pub cases: Vec<Case>,
    /// Les cibles atteintes, de la plus proche de l'impact à la plus lointaine.
    /// ⚠️ L'ordre compte : un sort plafonné à `n` cibles frappe les `n` premières.
    pub touches: Vec<Touche>,
}

/// Les formes qui lisent la direction du tir. Un test vérifie que les autres
/// rendent les mêmes cases dans les quatre directions.
pub const FORMES_ORIENTEES: [char; 8] = ['T', '-', 'L', '/', 'U', 'V', 'R', 'F'];

/// La direction d'un tir, du lanceur vers la case visée : un des quatre axes, ou une
/// diagonale exacte. `None` pour un tir en biais, qui n'oriente aucune zone, et pour
/// qui se vise lui-même.
pub fn direction_de_tir(lanceur: Case, visee: Case) -> Option<(i16, i16)> {
    let dx = visee.x - lanceur.x;
    let dy = visee.y - lanceur.y;
    let aligne = dx == 0 || dy == 0 || dx.abs() == dy.abs();
    (aligne && (dx, dy) != (0, 0)).then_some((dx.signum(), dy.signum()))
}

/// Le sens dans lequel cette forme se dessine. Les lignes suivent aussi une
/// diagonale ; les autres formes orientées ne se tirent que sur un axe. Une forme
/// symétrique se moque du sens : un test le vérifie forme par forme.
fn orientation(forme: char, lanceur: Case, visee: Case) -> Option<(i16, i16)> {
    let direction = direction_de_tir(lanceur, visee);
    if matches!(forme, 'T' | '-' | 'L' | '/') {
        return direction;
    }
    if forme == 'l' || FORMES_ORIENTEES.contains(&forme) {
        return direction.filter(|&(dx, dy)| dx == 0 || dy == 0);
    }
    Some(direction.unwrap_or((1, 0)))
}

/// La visée respecte-t-elle la portée et l'axe. Un sort qui se lance en diagonale y compte
/// sa portée en pas : la case juste en diagonale est à 1, et non à 2.
pub fn visee_permise(lanceur: Case, visee: Case, c: Contraintes) -> Result<(), Refus> {
    let (dx, dy) = (visee.x - lanceur.x, visee.y - lanceur.y);
    let sur_diagonale = c.en_diagonale && dx.unsigned_abs() == dy.unsigned_abs();
    let distance = if sur_diagonale { dx.unsigned_abs() } else { lanceur.distance(visee) };
    if distance < c.portee_min {
        return Err(Refus::TropPres {
            distance,
            minimum: c.portee_min,
        });
    }
    if distance > c.portee_max {
        return Err(Refus::TropLoin {
            distance,
            maximum: c.portee_max,
        });
    }
    if !c.en_ligne && !c.en_diagonale {
        return Ok(());
    }
    // Se viser soi-même satisfait tous les axes : il n'y a pas de biais.
    if dx == 0 && dy == 0 {
        return Ok(());
    }
    let sur_axe = c.en_ligne && (dx == 0 || dy == 0);
    if sur_axe || sur_diagonale {
        Ok(())
    } else {
        Err(Refus::HorsAxe)
    }
}

/// Tirer : qui est touché, et à quelle distance de l'impact. Deux cibles peuvent
/// partager une case : la grille ne connaît pas les corps.
pub fn tir(
    forme: char,
    taille: u16,
    taille2: u16,
    lanceur: Case,
    visee: Case,
    cibles: &[Case],
    contraintes: Contraintes,
) -> Result<Tir, Refus> {
    visee_permise(lanceur, visee, contraintes)?;
    let zone = ZonePosee::poser(forme, taille, taille2, lanceur, visee)?;
    Ok(Tir {
        impact: visee,
        cases: cases_de_zone(zone.forme, zone.taille, zone.taille2, zone.depart, zone.direction).unwrap_or_default(),
        touches: touches(forme, taille, taille2, lanceur, visee, cibles)?,
    })
}

/// Une zone sur la grille : la case d'où elle part, et le sens du tir.
#[derive(Clone, Copy, Debug)]
pub struct ZonePosee {
    forme: char,
    taille: u16,
    taille2: u16,
    depart: Case,
    direction: (i16, i16),
}

impl ZonePosee {
    pub fn poser(
        forme: char,
        taille: u16,
        taille2: u16,
        lanceur: Case,
        visee: Case,
    ) -> Result<ZonePosee, Refus> {
        let direction = orientation(forme, lanceur, visee).ok_or(Refus::DirectionIndeterminee)?;
        let zone = if forme == 'l' {
            // La ligne depuis le lanceur, seule dont la longueur vient du tir : de la case
            // qui le suit jusqu'à la visée incluse.
            let suivante = Case::new(lanceur.x + direction.0, lanceur.y + direction.1);
            let taille = lanceur.distance(visee).saturating_sub(1);
            ZonePosee { forme: 'L', taille, taille2, depart: suivante, direction }
        } else {
            ZonePosee { forme, taille, taille2, depart: visee, direction }
        };
        couvre(zone.forme, zone.taille, taille2, zone.depart, direction, visee).ok_or(Refus::FormeNonDessinee(forme))?;
        Ok(zone)
    }

    pub fn couvre(&self, case: Case) -> bool {
        couvre(self.forme, self.taille, self.taille2, self.depart, self.direction, case) == Some(true)
    }
}

/// Les cibles que la zone atteint, comme [`Tir::touches`], sans dessiner ses cases.
pub fn touches(
    forme: char,
    taille: u16,
    taille2: u16,
    lanceur: Case,
    visee: Case,
    cibles: &[Case],
) -> Result<Vec<Touche>, Refus> {
    let zone = ZonePosee::poser(forme, taille, taille2, lanceur, visee)?;
    let mut touches: Vec<Touche> = cibles
        .iter()
        .enumerate()
        .filter(|(_, c)| zone.couvre(**c))
        .map(|(indice, &case)| Touche {
            indice,
            case,
            eloignement: visee.distance(case),
            crans: crans_de_perte(forme, taille, taille2, visee, zone.direction, case),
        })
        .collect();
    touches.sort_by_key(|t| (t.eloignement, t.indice));
    Ok(touches)
}
