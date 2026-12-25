//! Ce que chaque sort fait vraiment dans le jeu : ses effets réels, à son plus
//! haut grade, et le graphe des sous-sorts qu'ils lancent ou posent au sol
//! (pièges, glyphes), avec ce que lancent en arrivant les monstres qu'ils invoquent.
//! `tools/import_jeu.py` l'écrit dans `data/arbres`, sans les effets d'infobulle ni les
//! animations. L'application ne le lit pas : les tests le confrontent aux règles.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::Deserialize;

use crate::snapshot::PlacedEffect;

/// Les effets qui lancent un sous-sort : son identifiant dans `dice_num`, son
/// grade dans `dice_side`.
pub const LANCE_UN_SOUS_SORT: [u32; 9] = [1160, 2160, 2960, 792, 2794, 2795, 1017, 1018, 1019];

/// Les effets qui invoquent un monstre : son identifiant dans `dice_num`, son grade dans
/// `dice_side`.
const INVOQUE: [u32; 4] = [181, 405, 1008, 1011];

#[derive(Clone, Debug, Deserialize)]
pub struct Arbre {
    pub breed: u32,
    #[serde(default)]
    pub game_version: Option<String>,
    pub spells: Vec<Racine>,
    pub subspells: Vec<SousSort>,
    /// Les monstres que ces sorts invoquent et qui lancent un sort en arrivant.
    pub summons: Vec<Invocation>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Invocation {
    pub monster: u32,
    pub grade: u8,
    pub name: String,
    /// Son identifiant et son grade ; ses effets sont parmi les sous-sorts.
    pub starting_spell: (u32, u8),
}

/// Un sort de la classe, à son plus haut grade.
#[derive(Clone, Debug, Deserialize)]
pub struct Racine {
    pub id: u32,
    #[serde(default)]
    pub grade: Option<u8>,
    pub real_effects: Vec<PlacedEffect>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SousSort {
    pub id: u32,
    pub grade: u8,
    #[serde(default)]
    pub name: String,
    pub real_effects: Vec<PlacedEffect>,
}

/// Un effet qu'un sort applique, et les masques de cible des lancers de
/// sous-sorts qui y mènent, du plus proche du sort au plus lointain : ce que le
/// jeu exige avant de l'appliquer.
#[derive(Clone, Debug)]
pub struct Atteint<'a> {
    pub effet: &'a PlacedEffect,
    pub conditions: Vec<&'a str>,
}

impl Arbre {
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Arbre, String> {
        let path = path.as_ref();
        let texte = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&texte).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Tous les effets réels de la classe, sorts et sous-sorts, posés au sol
    /// compris, sans chemin : de quoi vérifier qu'un chiffre existe dans le jeu.
    pub fn effets_de_la_classe(&self) -> impl Iterator<Item = &PlacedEffect> {
        self.spells
            .iter()
            .flat_map(|s| s.real_effects.iter())
            .chain(self.subspells.iter().flat_map(|s| s.real_effects.iter()))
    }

    /// Tout ce que le sort applique quand il est lancé, sous-sorts lancés
    /// compris ; un sous-sort posé au sol ne part qu'à son déclenchement, et ne
    /// se suit pas ici. Chaque sous-sort n'est
    /// suivi qu'une fois, par le premier chemin rencontré : les tirages de
    /// l'Ecaflip atteignent les mêmes par des milliers de chemins.
    pub fn atteints(&self, sort: u32) -> Vec<Atteint<'_>> {
        self.atteints_sans(sort, &BTreeSet::new())
    }

    /// Les mêmes, sans ce qui exige un de ces états, sur la cible ou sur le lanceur.
    pub fn atteints_sans(&self, sort: u32, etats: &BTreeSet<u32>) -> Vec<Atteint<'_>> {
        let racine = self.spells.iter().find(|s| s.id == sort);
        racine.map_or_else(Vec::new, |s| self.suivre(&s.real_effects, HashSet::new(), etats))
    }

    /// Ce qu'applique en arrivant chaque monstre que ce sort invoque : sa cible `C` est ce
    /// monstre, et l'invocateur un allié.
    pub fn arrivees(&self, sort: u32) -> Vec<Atteint<'_>> {
        let invoques: BTreeSet<(i32, i32)> = self
            .atteints(sort)
            .iter()
            .filter(|a| INVOQUE.contains(&a.effet.id))
            .filter_map(|a| Some((a.effet.dice_num?, a.effet.dice_side.filter(|g| *g > 0).unwrap_or(1))))
            .collect();
        let lances = |i: &&Invocation| invoques.contains(&(i.monster as i32, i32::from(i.grade)));
        self.summons
            .iter()
            .filter(lances)
            .filter_map(|i| self.subspells.iter().find(|s| (s.id, s.grade) == i.starting_spell))
            .flat_map(|s| self.suivre(&s.real_effects, HashSet::from([(s.id, s.grade)]), &BTreeSet::new()))
            .collect()
    }

    /// Ces effets et ceux des sous-sorts qu'ils lancent, hors ceux déjà `vus`, sans ce qui exige
    /// un de ces états.
    fn suivre<'a>(
        &'a self,
        racine: &'a [PlacedEffect],
        mut vus: HashSet<(u32, u8)>,
        etats: &BTreeSet<u32>,
    ) -> Vec<Atteint<'a>> {
        let sous: HashMap<(u32, u8), &SousSort> = self.subspells.iter().map(|s| ((s.id, s.grade), s)).collect();
        let mut out = Vec::new();
        let mut pile: Vec<(&PlacedEffect, Vec<&str>)> =
            racine.iter().rev().map(|e| (e, Vec::new())).collect();
        while let Some((effet, conditions)) = pile.pop() {
            if etats_exiges(effet).any(|e| etats.contains(&e)) {
                continue;
            }
            if let Some(cle) = sous_sort_lance(effet) {
                if vus.insert(cle) {
                    if let Some(s) = sous.get(&cle) {
                        let mut suite = conditions.clone();
                        suite.push(effet.target.as_deref().unwrap_or(""));
                        pile.extend(s.real_effects.iter().rev().map(|e| (e, suite.clone())));
                    }
                }
            }
            out.push(Atteint { effet, conditions });
        }
        out
    }
}

/// Les états que le masque d'un effet exige présents, sur la cible (`E`) ou sur le lanceur
/// (`*E`).
fn etats_exiges(effet: &PlacedEffect) -> impl Iterator<Item = u32> + '_ {
    let morceaux = effet.target.as_deref().unwrap_or("").split(',').map(str::trim);
    morceaux.filter_map(|m| m.trim_start_matches('*').strip_prefix('E')?.parse().ok())
}

/// Le sous-sort qu'un effet lance, (identifiant, grade).
pub fn sous_sort_lance(effet: &PlacedEffect) -> Option<(u32, u8)> {
    if !LANCE_UN_SOUS_SORT.contains(&effet.id) {
        return None;
    }
    let id = u32::try_from(effet.dice_num?).ok().filter(|i| *i > 0)?;
    let grade = effet.dice_side.and_then(|g| u8::try_from(g).ok()).filter(|g| *g > 0).unwrap_or(1);
    Some((id, grade))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effet(id: u32, dice_num: i32, dice_side: i32, target: &str) -> PlacedEffect {
        PlacedEffect {
            id,
            value: Some(0),
            dice_num: Some(dice_num),
            dice_side: Some(dice_side),
            duration: Some(0),
            trigger_duration: None,
            delay: Some(0),
            target: Some(target.into()),
            zone: None,
            triggers: Some("I".into()),
            client_only: false,
        }
    }

    /// Les sous-sorts se suivent de proche en proche, une fois chacun, boucle
    /// comprise, et chaque effet garde le masque des lancers qui y mènent.
    #[test]
    fn un_sort_se_deroule_jusqu_au_bout_de_ses_sous_sorts() {
        let arbre = Arbre {
            breed: 1,
            game_version: None,
            spells: vec![
                Racine {
                    id: 900,
                    grade: Some(1),
                    real_effects: vec![effet(99, 20, 24, "A"), effet(1160, 901, 1, "a,A")],
                },
                Racine { id: 910, grade: Some(1), real_effects: vec![effet(181, 50, 2, "a,A")] },
            ],
            subspells: vec![
                SousSort {
                    id: 901,
                    grade: 1,
                    name: String::new(),
                    real_effects: vec![effet(138, 30, 0, "C"), effet(792, 902, 1, "C,*E7")],
                },
                SousSort {
                    id: 902,
                    grade: 1,
                    name: String::new(),
                    real_effects: vec![effet(111, 1, 0, "C"), effet(1160, 901, 1, "C")],
                },
            ],
            summons: vec![
                Invocation { monster: 50, grade: 1, name: String::new(), starting_spell: (901, 1) },
                Invocation { monster: 50, grade: 2, name: String::new(), starting_spell: (902, 1) },
            ],
        };
        let vus: Vec<(u32, Vec<&str>)> =
            arbre.atteints(900).iter().map(|a| (a.effet.id, a.conditions.clone())).collect();
        assert_eq!(
            vus,
            vec![
                (99, vec![]),
                (1160, vec![]),
                (138, vec!["a,A"]),
                (792, vec!["a,A"]),
                (111, vec!["a,A", "C,*E7"]),
                (1160, vec!["a,A", "C,*E7"]),
            ]
        );
        assert!(arbre.atteints(999).is_empty());
        let sans = |etat: u32| arbre.atteints_sans(900, &BTreeSet::from([etat])).iter().map(|a| a.effet.id).collect::<Vec<_>>();
        assert_eq!(sans(7), [99, 1160, 138]);
        assert_eq!(sans(8).len(), vus.len());
        // Le monstre invoqué, au grade où il l'est.
        let arrive = |sort| arbre.arrivees(sort).iter().map(|a| a.effet.id).collect::<Vec<_>>();
        assert_eq!(arrive(910), [111, 1160, 138, 792]);
        assert!(arrive(900).is_empty());
    }
}
