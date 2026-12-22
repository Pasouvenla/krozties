//! Ce qu'un sort fait des places : poussées, attirances, téléportations, échanges,
//! et les états qui commandent les étapes suivantes. Lu dans la fiche de la classe,
//! dans l'ordre où le sort l'applique.

use serde::{Deserialize, Serialize};

use crate::snapshot::RawMove;
use crate::{AreaDef, PushDef};

/// Une étape : ce qu'elle fait, à qui, et dans quelle zone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveDef {
    pub kind: MoveKind,
    pub mask: MaskDef,
    #[serde(default)]
    pub zone: Option<AreaDef>,
    /// L'étape ne part que ce nombre de fois sur cent, tirée au sort.
    #[serde(default)]
    pub chance: Option<u8>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Lance un sous-sort : ses étapes, depuis le lanceur, sur une autre case.
    Cast { at: CastAt, moves: Vec<MoveDef> },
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
/// ennemi, ou demande un portail ou une vie entamée ; une erreur quand elle ne se
/// lit pas.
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
        autre => return Err(format!("effet {autre} inconnu")),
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
            "" | "g" | "r" => {}
            "K" => m.carried = true,
            "A" => m.enemies = true,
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
            // Une vie déjà basse : le combat ne suit pas la vie.
            j if j.starts_with('V') && nombre(1).is_some() => return Ok(None),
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
        assert_eq!(lire_le_masque("a,A,R").unwrap(), None, "par un portail");
        assert_eq!(lire_le_masque("C,V50,v40").unwrap(), None, "une vie entamée");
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
}
