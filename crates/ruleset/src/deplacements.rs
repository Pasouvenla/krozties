//! Ce qu'un sort fait des places : poussées, attirances, téléportations, échanges,
//! et les états qui commandent les étapes suivantes ; ce qu'il change des PM, de la
//! Portée et de la visée du lanceur. Lu dans la fiche de la classe, dans l'ordre où le
//! sort l'applique.

use dofus_damage::Element;
use serde::{Deserialize, Serialize};

use crate::snapshot::RawMove;
use crate::{AreaDef, PushDef};

/// Une étape : ce qu'elle fait, à qui, et dans quelle zone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveDef {
    pub kind: MoveKind,
    pub mask: MaskDef,
    #[serde(default)]
    pub zone: Option<AreaDef>,
    /// L'étape ne part que ce nombre de fois sur cent, tirée au sort.
    #[serde(default)]
    pub chance: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastAt {
    /// La case de chaque cible.
    Target,
    /// La case que visait le sort.
    Impact,
    Caster,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveKind {
    /// Éloigne la cible de la case visée. `along` : dans le sens du tir. `hurts` : ce
    /// que l'obstacle retire se paie en dommages.
    Push { cells: u8, along: bool, hurts: bool },
    /// Rapproche la cible de la case visée, ou du lanceur avec `along`.
    Pull { cells: u8, along: bool },
    /// Repousse jusqu'à la case visée ce qui se tient devant le lanceur.
    PushToImpact,
    /// Le lanceur recule, ou avance, par rapport à chaque cible.
    CasterBack { cells: u8 },
    CasterForward { cells: u8 },
    /// Le lanceur va sur la case visée ; avec une zone, sur sa case libre la plus
    /// proche de celle-ci.
    Teleport,
    /// Le lanceur et la cible échangent leurs places.
    Swap,
    /// Le lanceur va à l'opposé de la case visée.
    CasterAcrossImpact,
    /// La cible va à l'opposé du lanceur.
    TargetAcrossCaster,
    /// La cible va à l'opposé de la case visée.
    TargetAcrossImpact,
    /// La cible retourne là où elle était avant son dernier déplacement.
    PreviousCell,
    /// La cible retourne là où elle a commencé le tour.
    TurnStartCell,
    Carry,
    /// Jette sur la case visée ce que porte le lanceur.
    Throw,
    /// Pose un état du jeu, pour tant de tours, sans fin sous zéro.
    SetState { state: u32, turns: i32 },
    ClearState { state: u32 },
    Adjust(AdjustDef),
    /// Retire tout ce que ce sort a changé des PM, de la Portée et de la visée.
    Dispel { spell: u32 },
    /// Lance un sous-sort : ses étapes, depuis le lanceur, sur une autre case.
    Cast { at: CastAt, moves: Vec<MoveDef> },
    /// Pose un piège sur la case visée : il part quand quelqu'un entre dans la zone de
    /// l'étape, et joue alors les siennes autour de sa case.
    Trap { source: u32, moves: Vec<MoveDef> },
    /// Le coup d'un piège ; sans élément, dans le meilleur du lanceur. `turn_end` : un
    /// poison, qui attend la fin du tour.
    Hit { element: Option<Element>, low: i32, high: i32, turn_end: bool },
    /// Des dégâts de base en plus pour les coups suivants du même piège.
    Boost { amount: i32 },
}

/// Ce qu'une étape change au lanceur, et pour combien de temps.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AdjustDef {
    pub what: Adjust,
    /// En tours, celui où il commence compris ; sans fin sous zéro.
    pub turns: i32,
    /// Les tours à attendre avant qu'il commence.
    #[serde(default)]
    pub delay: u8,
    /// Le sort qui le porte, et combien il en cumule ; zéro : sans limite.
    pub source: u32,
    #[serde(default)]
    pub stack: u8,
    /// Pris à chaque ennemi touché.
    #[serde(default)]
    pub stolen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Adjust {
    Mp(i32),
    Range(i32),
    /// La visée de ces sorts, par leur identifiant ; zéro les désigne tous.
    Aim { spells: Vec<u32>, aim: AimDef },
}

/// Ce qui change dans la façon de viser un sort.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AimDef {
    /// En plus, ou en moins, de la portée du sort.
    pub min_range: i32,
    pub max_range: i32,
    /// À la place de sa portée, quel que soit le reste.
    pub fixed_min_range: Option<u8>,
    pub fixed_max_range: Option<u8>,
    pub range_boostable: Option<bool>,
    pub in_line: Option<bool>,
    pub needs_line_of_sight: Option<bool>,
    pub needs_free_cell: Option<bool>,
    pub needs_taken_cell: Option<bool>,
}

/// Qui une étape touche, le masque de la donnée réduit au lanceur et aux ennemis.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskDef {
    pub enemies: bool,
    /// Le lanceur, s'il est dans la zone.
    pub caster_in_zone: bool,
    /// Le lanceur, où qu'il soit.
    pub caster: bool,
    /// L'ennemi que porte le lanceur, quelle que soit la zone.
    #[serde(default)]
    pub carried: bool,
    /// Les états que le lanceur doit porter, ou non.
    #[serde(default)]
    pub caster_states: Vec<(u32, bool)>,
    /// Ceux de la cible.
    #[serde(default)]
    pub target_states: Vec<(u32, bool)>,
    /// La cible se tient dans l'aura du lanceur, ou hors d'elle.
    #[serde(default)]
    pub in_aura: Option<bool>,
    /// La cible porte cette aura, ou non.
    #[serde(default)]
    pub holds_aura: Option<bool>,
    #[serde(default)]
    pub counter: Option<CounterIn>,
    /// La cible vient d'échanger sa place avec une autre.
    #[serde(default)]
    pub swapped: bool,
}

/// Un compteur du lanceur, entre deux bornes comprises.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterIn {
    pub counter: u32,
    pub min: u8,
    pub max: u8,
}

/// Une étape de la fiche. `None` quand elle ne peut toucher ni le lanceur ni un
/// ennemi, ou demande un portail ; une erreur quand elle ne se lit pas.
pub(crate) fn lire(e: &RawMove) -> Result<Option<MoveDef>, String> {
    let Some(mut mask) = lire_le_masque(&e.target)? else {
        return Ok(None);
    };
    let cells = u8::try_from(e.dice_num.unwrap_or(0)).unwrap_or(u8::MAX);
    let along = e.dice_side == Some(1);
    let state = || {
        e.value
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| format!("effet {} sans état", e.id))
    };
    let kind = match e.id {
        5 => MoveKind::Push { cells, along, hurts: true },
        1103 => MoveKind::Push { cells, along, hurts: false },
        6 => MoveKind::Pull { cells, along },
        783 => MoveKind::PushToImpact,
        1041 => MoveKind::CasterBack { cells },
        1042 => MoveKind::CasterForward { cells },
        4 => MoveKind::Teleport,
        8 => MoveKind::Swap,
        1104 => MoveKind::CasterAcrossImpact,
        1105 => MoveKind::TargetAcrossCaster,
        1106 => MoveKind::TargetAcrossImpact,
        1100 => MoveKind::PreviousCell,
        1099 => MoveKind::TurnStartCell,
        50 => MoveKind::Carry,
        51 => MoveKind::Throw,
        950 => MoveKind::SetState { state: state()?, turns: e.duration.unwrap_or(0) },
        951 => MoveKind::ClearState { state: state()? },
        406 => {
            if !au_lanceur(&mut mask) {
                return Ok(None);
            }
            MoveKind::Dispel { spell: state()? }
        }
        792 | 793 | 1017 | 1018 | 1019 | 1160 | 2017 | 2160 | 2792 | 2793 | 2794 | 2795 | 2960 | 3026 => {
            let at = match e.id {
                2794 | 2795 | 2960 | 3026 => CastAt::Impact,
                1017 | 1019 | 2017 => CastAt::Caster,
                _ => CastAt::Target,
            };
            // La cible y lance elle-même le sous-sort : seul le lanceur du sort est joué.
            if matches!(e.id, 792 | 793 | 1017 | 2017 | 2792..=2795) {
                mask.enemies = false;
                if !mask.caster && !mask.caster_in_zone {
                    return Ok(None);
                }
            }
            let moves = lire_tous(&e.moves)?;
            if moves.is_empty() {
                return Ok(None);
            }
            MoveKind::Cast { at, moves }
        }
        400 => MoveKind::Trap {
            source: e.subspell.ok_or_else(|| "un piège sans sous-sort".to_string())?,
            moves: lire_tous(&e.moves)?,
        },
        96..=100 | 2822 => {
            // Un piège déplace tout le monde, mais ne blesse que les ennemis.
            (mask.caster, mask.caster_in_zone) = (false, false);
            if !mask.enemies {
                return Ok(None);
            }
            let low = e.dice_num.unwrap_or(0);
            MoveKind::Hit {
                element: element_du_coup(e.id),
                low,
                high: e.dice_side.filter(|&n| n > 0).unwrap_or(low),
                turn_end: e.turn_end,
            }
        }
        293 => MoveKind::Boost { amount: e.value.unwrap_or(0) },
        autre => {
            let what = reglage(e).ok_or_else(|| format!("effet {autre} inconnu"))?;
            let stolen = autre == 320;
            let touche = if stolen {
                (mask.caster, mask.caster_in_zone) = (false, false);
                mask.enemies
            } else {
                au_lanceur(&mut mask)
            };
            if !touche {
                return Ok(None);
            }
            MoveKind::Adjust(AdjustDef {
                what,
                turns: e.duration.unwrap_or(0),
                delay: e.delay.unwrap_or(0),
                source: e.source.ok_or_else(|| format!("effet {autre} sans sort"))?,
                stack: e.stack.unwrap_or(0),
                stolen,
            })
        }
    };
    let zone = e.zone.as_ref().map(|z| AreaDef {
        shape: z.shape,
        size: z.size,
        size2: z.size2,
        max_targets: z.cells,
        falloff_percent: z.falloff_percent,
        falloff_steps: z.falloff_steps,
    });
    Ok(Some(MoveDef { kind, mask, zone, chance: e.random }))
}

/// `None` : le meilleur du lanceur.
fn element_du_coup(effet: u32) -> Option<Element> {
    match effet {
        96 => Some(Element::Water),
        97 => Some(Element::Earth),
        98 => Some(Element::Air),
        99 => Some(Element::Fire),
        100 => Some(Element::Neutral),
        _ => None,
    }
}

/// Réduit le masque au lanceur ; `false` s'il ne le touche pas.
fn au_lanceur(mask: &mut MaskDef) -> bool {
    mask.enemies = false;
    mask.caster || mask.caster_in_zone
}

/// Ce que change un effet de PM, de Portée ou de visée ; `None` pour un autre effet.
fn reglage(e: &RawMove) -> Option<Adjust> {
    let n = e.dice_num.unwrap_or(0);
    let v = e.value.unwrap_or(0);
    let fixe = u8::try_from(v).ok();
    let aim = match e.id {
        78 | 128 => return Some(Adjust::Mp(n)),
        127 | 169 => return Some(Adjust::Mp(-n)),
        117 | 320 => return Some(Adjust::Range(n)),
        116 => return Some(Adjust::Range(-n)),
        280 => AimDef { min_range: v, ..AimDef::default() },
        295 => AimDef { min_range: -v, ..AimDef::default() },
        281 => AimDef { max_range: v, ..AimDef::default() },
        294 => AimDef { max_range: -v, ..AimDef::default() },
        282 => AimDef { range_boostable: Some(true), ..AimDef::default() },
        2914 => AimDef { range_boostable: Some(false), ..AimDef::default() },
        288 => AimDef { in_line: Some(false), ..AimDef::default() },
        289 => AimDef { needs_line_of_sight: Some(false), ..AimDef::default() },
        297 => AimDef { needs_taken_cell: Some(false), ..AimDef::default() },
        299 => AimDef { needs_free_cell: Some(true), ..AimDef::default() },
        314 => AimDef { needs_taken_cell: Some(true), ..AimDef::default() },
        2905 => AimDef { fixed_max_range: fixe, ..AimDef::default() },
        2906 => AimDef { fixed_min_range: fixe, ..AimDef::default() },
        _ => return None,
    };
    Some(Adjust::Aim { spells: e.spells.clone(), aim })
}

pub(crate) fn lire_tous(etapes: &[RawMove]) -> Result<Vec<MoveDef>, String> {
    etapes.iter().filter_map(|e| lire(e).transpose()).collect()
}

/// Une étape, sous-sorts compris, fait-elle cette poussée d'un ennemi ? Celle qui
/// cherche sa cible sur toute la carte par un état ne touche que celle du sort.
pub(crate) fn la_poussee_se_fait(etapes: &[MoveDef], poussee: &PushDef) -> bool {
    let forme = |z: &Option<AreaDef>| z.as_ref().map(|z| (z.shape, z.size, z.size2));
    etapes.iter().any(|m| match &m.kind {
        MoveKind::Cast { moves, .. } => la_poussee_se_fait(moves, poussee),
        MoveKind::Push { cells, hurts: true, .. } => {
            let sur_la_cible = m.zone.as_ref().is_some_and(|z| z.shape == 'a')
                && m.mask.target_states.iter().any(|(_, present)| *present)
                && poussee.zone.as_ref().map_or(true, |z| z.shape == 'P');
            *cells == poussee.cells && m.mask.enemies && (sur_la_cible || forme(&m.zone) == forme(&poussee.zone))
        }
        _ => false,
    })
}

/// Les jetons d'un masque : ses virgules, hors des accolades.
fn jetons(texte: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut debut, mut dedans) = (0, false);
    for (i, c) in texte.char_indices() {
        match c {
            '{' => dedans = true,
            '}' => dedans = false,
            ',' if !dedans => {
                out.push(&texte[debut..i]);
                debut = i + 1;
            }
            _ => {}
        }
    }
    out.push(&texte[debut..]);
    out
}

fn lire_le_masque(texte: &str) -> Result<Option<MaskDef>, String> {
    let mut m = MaskDef::default();
    for jeton in jetons(texte) {
        let illisible = || format!("masque « {texte} » : « {jeton} » inconnu");
        let nombre = |rang: usize| jeton.get(rang..).and_then(|n| n.parse::<u32>().ok());
        match jeton {
            // Ses alliés, leurs invocations : jamais une de nos pièces.
            "" | "g" | "r" | "i" | "l" | "m" => {}
            "K" => m.carried = true,
            "A" | "L" | "M" => m.enemies = true,
            "a" | "c" => m.caster_in_zone = true,
            "C" => m.caster = true,
            "T" => m.swapped = true,
            "R" => return Ok(None),
            j if j.starts_with("ICH") => m.in_aura = Some(true),
            j if j.starts_with("ich") => m.in_aura = Some(false),
            j if j.starts_with("HCH") => m.holds_aura = Some(true),
            j if j.starts_with("hch") => m.holds_aura = Some(false),
            j if j.starts_with("*Ct") => m.counter = Some(compteur(&j[3..]).ok_or_else(illisible)?),
            j if j.starts_with("*E") || j.starts_with("*e") => {
                m.caster_states.push((nombre(2).ok_or_else(illisible)?, j.starts_with("*E")));
            }
            j if j.starts_with(['E', 'e']) => {
                m.target_states.push((nombre(1).ok_or_else(illisible)?, j.starts_with('E')));
            }
            // Pas ce monstre, pas cette classe, une vie encore haute : vrai de nos pièces.
            j if j.starts_with(['f', 'b', 'v']) && nombre(1).is_some() => {}
            _ => return Err(illisible()),
        }
    }
    Ok((m.enemies || m.caster || m.caster_in_zone).then_some(m))
}

/// `33276=2` ou `33276>2`.
fn compteur(texte: &str) -> Option<CounterIn> {
    let (nom, valeur) = texte.split_once(['=', '>'])?;
    let valeur: u8 = valeur.parse().ok()?;
    let (min, max) = if texte.contains('>') { (valeur.checked_add(1)?, u8::MAX) } else { (valeur, valeur) };
    Some(CounterIn { counter: nom.parse().ok()?, min, max })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_masque_se_reduit_au_lanceur_et_aux_ennemis() {
        let m = lire_le_masque("a,A,*E3531,e7,ICH{11,12},*Ct33276>2").unwrap().unwrap();
        assert!(m.enemies && m.caster_in_zone && !m.caster);
        assert_eq!((m.caster_states, m.target_states), (vec![(3531, true)], vec![(7, false)]));
        assert_eq!(m.in_aura, Some(true));
        assert_eq!(m.counter, Some(CounterIn { counter: 33276, min: 3, max: u8::MAX }));
        assert_eq!(lire_le_masque("g").unwrap(), None, "les seuls alliés");
        assert_eq!(lire_le_masque("i").unwrap(), None, "les seules invocations");
        let tous = lire_le_masque("l,L,m,M,c").unwrap().unwrap();
        assert!(tous.enemies && tous.caster_in_zone, "joueurs, monstres et lanceur");
        assert_eq!(lire_le_masque("a,A,R").unwrap(), None, "par un portail");
        assert!(lire_le_masque("a,A,Z").is_err());
        assert!(lire_le_masque("a,A,Exx").is_err());
    }

    #[test]
    fn un_sous_sort_sans_etape_pour_nous_disparait() {
        let brut = |id, target: &str, moves| RawMove { id, target: target.into(), moves, ..RawMove::default() };
        let pousse = |cible: &str| RawMove { dice_num: Some(2), ..brut(5, cible, vec![]) };
        assert_eq!(lire(&brut(1160, "A", vec![pousse("g")])).unwrap(), None);
        assert_eq!(lire(&brut(792, "A", vec![pousse("A")])).unwrap(), None, "l'ennemi le lancerait");
        let Some(MoveDef { kind: MoveKind::Cast { at, moves }, .. }) = lire(&brut(2794, "a,A", vec![pousse("A")])).unwrap()
        else {
            panic!("un sous-sort")
        };
        assert_eq!((at, moves.len()), (CastAt::Impact, 1));
        assert!(lire(&brut(12, "A", vec![])).is_err());
    }

    /// Un piège garde tout ce qu'il fait, même rien, et ses coups ne visent que les
    /// ennemis.
    #[test]
    fn un_piege_garde_ses_etapes_et_ne_blesse_que_les_ennemis() {
        let brut = |id, target: &str, a, b| RawMove {
            id,
            target: target.into(),
            dice_num: Some(a),
            dice_side: Some(b),
            value: Some(20),
            ..RawMove::default()
        };
        let pose = |moves| RawMove { subspell: Some(921), moves, ..brut(400, "a,A", 921, 3) };
        let coup = |element, low, high, turn_end| MoveKind::Hit { element, low, high, turn_end };
        let poison = RawMove { turn_end: true, ..brut(98, "A", 8, 9) };
        let (pousse, sur_un_allie) = (brut(5, "a,A", 2, 0), brut(97, "g", 1, 2));
        let etapes = vec![pousse, poison, brut(2822, "a,A", 16, 0), sur_un_allie, brut(293, "C", 921, 0)];
        let Some(MoveDef { kind: MoveKind::Trap { source, moves }, mask, .. }) = lire(&pose(etapes)).unwrap() else {
            panic!("un piège")
        };
        assert_eq!((source, mask.enemies, mask.caster_in_zone), (921, true, true), "tout le monde le déclenche");
        let lues: Vec<(MoveKind, bool, bool)> =
            moves.into_iter().map(|m| (m.kind, m.mask.enemies, m.mask.caster_in_zone || m.mask.caster)).collect();
        assert_eq!(
            lues,
            vec![
                (MoveKind::Push { cells: 2, along: false, hurts: true }, true, true),
                (coup(Some(Element::Air), 8, 9, true), true, false),
                (coup(None, 16, 16, false), true, false),
                (MoveKind::Boost { amount: 20 }, false, true),
            ]
        );
        assert!(matches!(lire(&pose(vec![])), Ok(Some(MoveDef { kind: MoveKind::Trap { .. }, .. }))));
        assert!(lire(&RawMove { subspell: None, ..pose(vec![]) }).is_err());
    }

    #[test]
    fn un_reglage_ne_vaut_que_pour_le_lanceur() {
        let brut = |id, target: &str| RawMove {
            id,
            target: target.into(),
            dice_num: Some(3),
            value: Some(4),
            duration: Some(2),
            source: Some(900),
            spells: vec![12],
            ..RawMove::default()
        };
        let lu = |id, target: &str| match lire(&brut(id, target)).unwrap() {
            Some(MoveDef { kind: MoveKind::Adjust(a), mask, .. }) => Some((a.what, a.stolen, mask.enemies)),
            None => None,
            autre => panic!("{autre:?}"),
        };
        assert_eq!(lu(128, "a,A"), Some((Adjust::Mp(3), false, false)));
        assert_eq!(lu(169, "C"), Some((Adjust::Mp(-3), false, false)));
        assert_eq!(lu(116, "C"), Some((Adjust::Range(-3), false, false)));
        assert_eq!(lu(116, "g,A"), None, "la Portée d'un ennemi");
        assert_eq!(lu(320, "a,A"), Some((Adjust::Range(3), true, true)), "volée à l'ennemi");
        assert_eq!(lu(320, "C"), None);
        let nue = AimDef::default();
        for (id, aim) in [
            (280, AimDef { min_range: 4, ..nue }),
            (295, AimDef { min_range: -4, ..nue }),
            (281, AimDef { max_range: 4, ..nue }),
            (294, AimDef { max_range: -4, ..nue }),
            (282, AimDef { range_boostable: Some(true), ..nue }),
            (2914, AimDef { range_boostable: Some(false), ..nue }),
            (288, AimDef { in_line: Some(false), ..nue }),
            (289, AimDef { needs_line_of_sight: Some(false), ..nue }),
            (297, AimDef { needs_taken_cell: Some(false), ..nue }),
            (299, AimDef { needs_free_cell: Some(true), ..nue }),
            (314, AimDef { needs_taken_cell: Some(true), ..nue }),
            (2905, AimDef { fixed_max_range: Some(4), ..nue }),
            (2906, AimDef { fixed_min_range: Some(4), ..nue }),
        ] {
            assert_eq!(lu(id, "C"), Some((Adjust::Aim { spells: vec![12], aim }, false, false)), "{id}");
        }
        assert!(lire(&RawMove { source: None, ..brut(128, "C") }).is_err());
        let retire = lire(&brut(406, "C")).unwrap().map(|m| m.kind);
        assert_eq!(retire, Some(MoveKind::Dispel { spell: 4 }));
    }
}
