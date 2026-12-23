//! La grille de Dofus : des cases, des distances, et les cases qu'une zone
//! couvre. Le module ne calcule aucun dégât et ne connaît aucun sort : étant
//! donné une forme, une taille et un point d'impact, il rend les cases touchées.
//!
//! # Le repère
//!
//! Une case porte deux entiers. Les quatre directions du jeu font varier l'un
//! ou l'autre de un : la distance entre deux cases est la somme des écarts
//! absolus.

/// Une case de la grille.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Case {
    pub x: i16,
    pub y: i16,
}

impl Case {
    pub const fn new(x: i16, y: i16) -> Self {
        Self { x, y }
    }

    /// La distance du jeu entre deux cases.
    pub fn distance(self, autre: Case) -> u16 {
        let dx = (self.x - autre.x).unsigned_abs();
        let dy = (self.y - autre.y).unsigned_abs();
        dx + dy
    }

    fn plus(self, dx: i16, dy: i16) -> Case {
        Case::new(self.x + dx, self.y + dy)
    }
}

/// Les quatre directions du jeu, dans l'ordre horaire.
pub const DIRECTIONS: [(i16, i16); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

/// Les cases qu'une zone couvre autour d'un point d'impact, dans l'ordre. `direction`
/// est celle du tir, du lanceur vers l'impact ; seules les formes orientées la lisent
/// (lignes, cône, demi-cercle, rectangle, fourche). Rend `None` pour la ligne
/// depuis le lanceur `l`, dont la longueur est la distance de tir : c'est `tir` qui
/// la dessine.
pub fn cases_de_zone(
    forme: char,
    taille: u16,
    taille2: u16,
    impact: Case,
    direction: (i16, i16),
) -> Option<Vec<Case>> {
    couvre(forme, taille, taille2, impact, direction, impact)?;
    // La dent de la fourche dépasse sa taille d'une case, et une diagonale avance de
    // deux cases de côté quand le tir en suit une.
    let r = i16::try_from(taille.max(if forme == 'R' { taille2 } else { 0 })).unwrap_or(0) + 1;
    let r = if direction.0 != 0 && direction.1 != 0 { 2 * r } else { r };
    let dedans = |c: &Case| couvre(forme, taille, taille2, impact, direction, *c) == Some(true);
    Some((-r..=r).flat_map(|dx| (-r..=r).map(move |dy| impact.plus(dx, dy))).filter(dedans).collect())
}

/// Cette case est-elle dans la zone ? `None` pour une forme que la grille ne dessine
/// pas.
pub fn couvre(
    forme: char,
    taille: u16,
    taille2: u16,
    impact: Case,
    direction: (i16, i16),
    case: Case,
) -> Option<bool> {
    let r = i16::try_from(taille).unwrap_or(0);
    let r2 = i16::try_from(taille2).unwrap_or(i16::MAX);
    let (dx, dy) = (case.x - impact.x, case.y - impact.y);
    let (ax, ay) = (dx.abs(), dy.abs());
    // La case dans le sens du tir, et de côté ; `None` entre deux pas d'une diagonale.
    let reperee = || -> Option<(i16, i16)> {
        let (ux, uy) = direction;
        let pas = (ux * ux + uy * uy).max(1);
        let (avant, cote) = (dx * ux + dy * uy, dy * ux - dx * uy);
        (avant % pas == 0 && cote % pas == 0 && (direction != (0, 0) || (dx, dy) == (0, 0)))
            .then_some((avant / pas, cote / pas))
    };
    let orientee = |dedans: &dyn Fn(i16, i16) -> bool| reperee().is_some_and(|(avant, cote)| dedans(avant, cote));
    Some(match forme {
        // Une seule case.
        'P' => (dx, dy) == (0, 0),
        // Cercle : ce qui est à une distance de `taille2` à `r`, la distance étant
        // la somme des écarts. Deux fois r fois (r + 1), plus un, quand `taille2`
        // vaut zéro ; sinon sans le centre ni ce qui est plus près que `taille2`.
        'C' => (r2..=r).contains(&(ax + ay)),
        // Anneau : la couronne seule, à la distance exacte.
        'O' => ax + ay == r,
        // ⚠️ `X` et `+` ont le même nombre de cases (`4N + 1`), pas la même forme. La
        // lettre décrit ce que le joueur voit, et l'écran tourne le repère de 45
        // degrés : une croix sur les quatre directions du jeu apparaît en X, une croix
        // sur les diagonales en +.
        //
        // Les croix ont quatre bras, de la distance `taille2` à `taille`, et le
        // centre seulement quand `taille2` vaut zéro : les poussées de Botte en
        // `X1,1`, `X2,2` et `X3,3` ne touchent chacune que les cases à cette
        // distance. `Q` est la croix de `X` toujours sans son centre, `#` celle
        // de `+` ; les pièges du Sram frappent en `X` et poussent ou attirent en
        // `Q`, sauf celui qui se tient au milieu.
        'X' | 'Q' | '+' | '#' => {
            let bras = if matches!(forme, 'X' | 'Q') { ax == 0 || ay == 0 } else { ax == ay };
            let centre = taille2 == 0 && matches!(forme, 'X' | '+');
            bras && (r2.max(1)..=r).contains(&ax.max(ay)) || centre && (dx, dy) == (0, 0)
        }
        // Étoile : la croix ET les diagonales.
        '*' => (ax == 0 || ay == 0 || ax == ay) && ax.max(ay) <= r,
        // Carré plein.
        'G' => ax.max(ay) <= r,
        // Carré privé de ses deux diagonales, donc de son centre.
        'W' => ax.max(ay) <= r && ax != ay,
        // Ligne perpendiculaire au tir, `r` de chaque côté. `-` est la même pour un
        // tir en diagonale.
        'T' | '-' => orientee(&|avant, cote| avant == 0 && cote.abs() <= r),
        // Ligne droite dans le sens du tir : l'impact, puis `r` cases derrière lui.
        // `/` est la même pour un tir en diagonale.
        'L' | '/' => orientee(&|avant, cote| cote == 0 && (0..=r).contains(&avant)),
        // Le « demi-cercle » est un V qui revient vers le lanceur : la case visée,
        // puis à chaque cran une case de chaque côté, un cran en arrière. `2N + 1`
        // cases.
        'U' => orientee(&|avant, cote| (-r..=0).contains(&avant) && cote.abs() == -avant),
        // Cône, ouvert à l'opposé du lanceur : des rangs de 1, 3, 5 cases.
        'V' => orientee(&|avant, cote| (0..=r).contains(&avant) && cote.abs() <= avant),
        // Rectangle : `2 * taille + 1` de large, `taille2 + 1` de profond, depuis
        // l'impact dans le sens du tir.
        'R' => orientee(&|avant, cote| (0..=r2).contains(&avant) && cote.abs() <= r),
        // La fourche : trois dents qui partent de la case visée, droit devant et en
        // diagonale vers l'avant, de `taille + 1` cases chacune.
        'F' => orientee(&|avant, cote| (0..=r + 1).contains(&avant) && (cote == 0 || cote.abs() == avant)),
        // La ligne depuis le lanceur, que `tir` dessine parce qu'il sait d'où
        // part le tir.
        _ => return None,
    })
}

/// Au-delà de cette taille, une zone ne perd rien avec l'éloignement.
const TAILLE_SANS_PERTE: u16 = 50;

/// Les crans de perte que subit une case de la zone : zéro, elle prend la ligne
/// entière. Le jeu ne compte pas des cases, chaque forme a sa mesure :
///
/// - une zone percée au centre part de son premier rang, qui ne perd rien ;
/// - une forme en diagonale avance d'un cran par case en diagonale ;
/// - un carré compte le plus grand des deux écarts ;
/// - un cône et une fourche comptent les rangs dans le sens du tir.
pub fn crans_de_perte(
    forme: char,
    taille: u16,
    taille2: u16,
    impact: Case,
    direction: (i16, i16),
    case: Case,
) -> u16 {
    if taille > TAILLE_SANS_PERTE {
        return 0;
    }
    let dx = (case.x - impact.x).unsigned_abs();
    let dy = (case.y - impact.y).unsigned_abs();
    let (rang, premier) = match forme {
        'C' | 'X' | 'Q' | 'l' => (dx + dy, taille2),
        'O' => (dx + dy, taille),
        '+' => ((dx + dy) / 2, taille2),
        '-' | '/' | 'U' | '#' => ((dx + dy) / 2, 0),
        'G' | 'R' | 'W' => (dx.max(dy), 0),
        'V' | 'F' => (if direction.0 == 0 { dy } else { dx }, 0),
        'a' | 'A' | ';' => (0, 0),
        _ => (dx + dy, 0),
    };
    rang.saturating_sub(premier)
}

pub mod deplacement;
/// Le tir : placer le lanceur et les cibles, et dire qui est touché.
pub mod tir;
pub mod vue;
