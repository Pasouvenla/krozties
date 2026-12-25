//! Une vulnérabilité de cible ne vaut que pour la cible qui la porte.
//!
//! `une_cible` dit qu'un état de cible n'est posé que sur une cible à la fois :
//! dans un coup de zone, la première cible le porte, pas les autres. La donnée le
//! tranche : l'effet 1163 (« dommages subis ») de même pourcentage, chez les sorts
//! qui posent l'état, couvre une seule case. L'indicateur vaut vrai si, et
//! seulement si, toutes ces zones font une case.

use std::collections::BTreeSet;

use dofus_ruleset::{snapshot::Snapshot, Ruleset};
use serde_json::Value;

const CLASSES: &[(&str, u32)] = &[
    ("feca", 1),
    ("osamodas", 2),
    ("enutrof", 3),
    ("sram", 4),
    ("xelor", 5),
    ("ecaflip", 6),
    ("eniripsa", 7),
    ("iop", 8),
    ("cra", 9),
    ("sadida", 10),
    ("sacrieur", 11),
    ("pandawa", 12),
    ("roublard", 13),
    ("zobal", 14),
    ("steamer", 15),
    ("eliotrope", 16),
    ("huppermage", 17),
    ("ouginak", 18),
    ("forgelance", 20),
    ("bellaphone", 21),
];

/// Les compteurs qu'un sort gagne, effets imbriqués et modes compris.
fn gagnes(sort: &Value) -> BTreeSet<String> {
    let mut pile: Vec<&Value> = sort["effects"].as_array().into_iter().flatten().collect();
    for m in sort["modes"].as_array().into_iter().flatten() {
        pile.extend(m["effects"].as_array().into_iter().flatten());
    }
    let mut out = BTreeSet::new();
    while let Some(e) = pile.pop() {
        if let Some(o) = e.as_object() {
            if let Some(r) = o.get("resource").and_then(Value::as_str) {
                out.insert(r.to_string());
            }
            for v in o.values() {
                pile.extend(v.as_array().into_iter().flatten().filter(|x| x.is_object()));
            }
        }
    }
    out
}

#[test]
fn une_vulnerabilite_sur_une_case_ne_vaut_que_pour_sa_cible() {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut fautes = Vec::new();
    let mut prouves = 0;
    for (classe, breed) in CLASSES {
        let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
        let fiche = Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
        rs.merge_snapshot(&fiche);
        let regles = serde_json::to_value(&rs).unwrap();
        for r in regles["resources"].as_array().unwrap() {
            let une_cible = r["une_cible"].as_bool().unwrap_or(false);
            let paliers = r["paliers"].as_array().into_iter().flatten().filter_map(Value::as_array).flatten();
            let pourcentages: Vec<i64> = r["modifies_damage"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(paliers)
                .filter(|m| m["kind"] == "final_multiplier")
                .filter_map(|m| m["percent"].as_i64())
                .collect();
            if r["scope"] != "target" || pourcentages.is_empty() {
                // Un état qui ne fait que répondre à un coup se pose aussi sur une seule cible.
                let repond = r["when_hit"].as_array().is_some_and(|w| !w.is_empty());
                assert!(!une_cible || repond, "{classe}: {} porte une_cible sans raison", r["id"]);
                continue;
            }
            let id = r["id"].as_str().unwrap();
            // Ce qu'un autre compteur a pris au tour précédent vient des mêmes sorts.
            let pose = regles["resources"].as_array().unwrap().iter().find(|x| x["shifts_into"] == id);
            let pose = pose.map_or(id, |x| x["id"].as_str().unwrap());
            let mut cases = Vec::new();
            for sort in regles["spells"].as_array().unwrap() {
                let Some(numero) = sort["dofusdb_id"].as_u64() else { continue };
                if !gagnes(sort).contains(pose) {
                    continue;
                }
                let Some(haut) = fiche
                    .spells
                    .iter()
                    .find(|s| u64::from(s.id) == numero)
                    .and_then(|s| s.levels.iter().max_by_key(|l| l.grade.unwrap_or(0)))
                else {
                    continue;
                };
                for e in &haut.other_effects {
                    if e.id == 1163 && e.dice_num.is_some_and(|p| pourcentages.contains(&i64::from(p))) {
                        cases.push(e.zone.and_then(|z| z.cells));
                    }
                }
            }
            let attendu = !cases.is_empty() && cases.iter().all(|c| *c == Some(1));
            if attendu {
                prouves += 1;
            }
            if une_cible != attendu {
                fautes.push(format!(
                    "{classe}: {id} porte une_cible: {une_cible}, mais l'effet 1163 de ses poseurs couvre {cases:?} case(s)"
                ));
            }
        }
    }
    assert!(prouves >= 7, "seulement {prouves} vulnérabilités sur une case : le contrôle ne lit plus rien");
    assert!(fautes.is_empty(), "{}", fautes.join("\n"));
}
