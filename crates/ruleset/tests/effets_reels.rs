//! Ce que le jeu applique vraiment, confronté aux règles.
//!
//! `data/arbres` porte l'arbre réel de chaque sort : ses effets et ceux des
//! sous-sorts qu'il lance, sans infobulle ni animation. Deux contrôles :
//!
//! 1. Tout ce qu'un sort donne au lanceur et qui change ses dégâts ou ses PA
//!    (Puissance, dommages, dommages finaux, dégâts de base d'un sort, critique,
//!    PA, coût, lancers, relances) est compté par les règles de ce sort, ou
//!    assumé dans `data/arbres/ecarts-assumes.json` avec sa raison.
//! 2. Toute ligne de dégâts qui ne fait que l'infobulle retrouve ses chiffres
//!    dans les vrais effets du sort, ou y est assumée.
//! 3. Toute fourchette écrite à la main sur un état existe parmi les effets
//!    réels de la classe : un chiffre copié d'une infobulle n'en est pas un.
//!
//! La liste des écarts assumés ne peut que maigrir : un écart nouveau la fait
//! échouer, et une entrée qui n'est plus un écart aussi.

use std::collections::{BTreeMap, BTreeSet};

use dofus_ruleset::{arbre::Arbre, snapshot::Snapshot, Ruleset};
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

/// La famille de chaque effet du jeu que le contrôle lit : ce qu'il change au
/// lanceur.
fn famille(effet: u32) -> Option<&'static str> {
    Some(match effet {
        138 | 118 | 119 | 123 | 126 | 186 => "caracteristique",
        112 => "dommages",
        1171 | 1172 => "finaux",
        293 => "base",
        115 => "critique",
        418 => "dommages_critiques",
        2800 | 2804 | 2812 => "domaine",
        111 | 120 | 84 => "pa",
        285 => "cout",
        290 | 291 => "lancers",
        1036 | 1045 => "relance",
        _ => return None,
    })
}

/// La famille d'un modificateur de dégâts des règles.
fn famille_du_modificateur(kind: &str) -> &str {
    match kind {
        "characteristic" => "caracteristique",
        "flat_damage" => "dommages",
        "final_multiplier" => "finaux",
        "base_damage" => "base",
        "critical_rate" => "critique",
        "critical_damage" => "dommages_critiques",
        "domain_percent" => "domaine",
        autre => autre,
    }
}

fn racine() -> &'static str {
    concat!(env!("CARGO_MANIFEST_DIR"), "/../..")
}

struct Classe {
    nom: &'static str,
    regles: Value,
    fiche: Snapshot,
    arbre: Arbre,
}

fn classes() -> Vec<Classe> {
    CLASSES
        .iter()
        .map(|&(nom, breed)| {
            let mut rs = Ruleset::load(format!("{}/data/rulesets/{nom}.yaml", racine())).unwrap_or_else(|e| panic!("{e}"));
            let fiche = Snapshot::load(format!("{}/data/snapshots/breed-{breed}.json", racine())).unwrap();
            rs.merge_snapshot(&fiche);
            let arbre = Arbre::load(format!("{}/data/arbres/breed-{breed}.json", racine())).unwrap_or_else(|e| panic!("{e}"));
            Classe { nom, regles: serde_json::to_value(&rs).unwrap(), fiche, arbre }
        })
        .collect()
}

/// Tous les effets des règles d'un sort, modes et effets imbriqués compris.
fn effets_du_sort(sort: &Value) -> Vec<&Value> {
    let mut pile: Vec<&Value> = Vec::new();
    for cle in ["effects"] {
        pile.extend(sort[cle].as_array().into_iter().flatten());
    }
    for mode in sort["modes"].as_array().into_iter().flatten() {
        pile.extend(mode["effects"].as_array().into_iter().flatten());
    }
    let mut out = Vec::new();
    while let Some(e) = pile.pop() {
        if let Some(objet) = e.as_object() {
            out.push(e);
            for v in objet.values() {
                if let Some(liste) = v.as_array() {
                    pile.extend(liste.iter().filter(|x| x.get("effect").is_some()));
                }
            }
        }
    }
    out
}

/// Chaque compteur que nomme une valeur `resource`, à toute profondeur.
fn compteurs_lus(v: &Value, lus: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), x) {
                    ("resource", Value::String(s)) => {
                        lus.insert(s.clone());
                    }
                    _ => compteurs_lus(x, lus),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| compteurs_lus(x, lus)),
        _ => {}
    }
}

/// Les familles que les règles de ce sort comptent.
fn familles_comptees(regles: &Value, sort: &Value) -> BTreeSet<String> {
    let ressources: BTreeMap<&str, &Value> = regles["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["id"].as_str().unwrap(), r))
        .collect();
    let effets = effets_du_sort(sort);
    let mut gagnees: BTreeSet<String> = effets
        .iter()
        .filter_map(|e| e["resource"].as_str())
        .filter(|r| ressources.contains_key(r))
        .map(String::from)
        .collect();
    // Une ressource gagnée qui en nourrit une autre (chaîne, total) compte
    // pour elle.
    for r in gagnees.clone() {
        for cle in ["shifts_into", "drains"] {
            if let Some(x) = ressources[r.as_str()][cle].as_str() {
                gagnees.insert(x.into());
            }
        }
        for (id, x) in &ressources {
            if x["ages_in"].as_str() == Some(r.as_str()) || x["drains"].as_str() == Some(r.as_str()) {
                gagnees.insert((*id).into());
            }
        }
    }
    let mut fam = BTreeSet::new();
    for r in &gagnees {
        let x = ressources[r.as_str()];
        let paliers = x["paliers"].as_array().into_iter().flatten().flat_map(|p| p.as_array().into_iter().flatten());
        for m in x["modifies_damage"].as_array().into_iter().flatten().chain(paliers) {
            fam.insert(famille_du_modificateur(m["kind"].as_str().unwrap_or("")).to_string());
        }
        if x["grants_ap"].as_u64().unwrap_or(0) > 0 {
            fam.insert("pa".into());
        }
        if x["duration"]["then_reset_cooldowns"].as_array().is_some_and(|a| !a.is_empty()) {
            fam.insert("relance".into());
        }
    }
    if effets.iter().any(|e| !e["ap_bonus"].is_null() || matches!(e["effect"].as_str(), Some("steal_ap" | "carry_ap"))) {
        fam.insert("pa".into());
    }
    if effets.iter().any(|e| e["effect"].as_str() == Some("reset_cooldowns")) {
        fam.insert("relance".into());
    }
    // Les lignes, les coûts et les lancers qui lisent une ressource gagnée.
    let (mut lignes, mut couts, mut lancers) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for s in regles["spells"].as_array().unwrap() {
        compteurs_lus(&s["lines"], &mut lignes);
        for m in s["modes"].as_array().into_iter().flatten() {
            compteurs_lus(&m["lines"], &mut lignes);
        }
        compteurs_lus(&s["ap_cost"]["reduced_by"], &mut couts);
        compteurs_lus(&s["extra_casts"], &mut lancers);
    }
    let a_un_bonus_de_base = sort["lines"].as_array().into_iter().flatten().any(|l| {
        l["base_bonus"].as_array().is_some_and(|b| !b.is_empty())
    });
    if gagnees.iter().any(|r| lignes.contains(r)) || a_un_bonus_de_base {
        fam.insert("base".into());
    }
    if gagnees.iter().any(|r| couts.contains(r)) {
        fam.insert("cout".into());
    }
    if gagnees.iter().any(|r| lancers.contains(r)) {
        fam.insert("lancers".into());
    }
    fam
}

fn ecarts_assumes() -> Value {
    let chemin = format!("{}/data/arbres/ecarts-assumes.json", racine());
    serde_json::from_str(&std::fs::read_to_string(&chemin).unwrap_or_else(|e| panic!("{chemin}: {e}"))).unwrap()
}

/// Les effets que chaque sort donne au lanceur sans que ses règles les
/// comptent, par « classe/sort ».
fn effets_non_comptes(classes: &[Classe]) -> BTreeMap<String, BTreeSet<u32>> {
    let mut out: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    for c in classes {
        for sort in c.regles["spells"].as_array().unwrap() {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let comptees = familles_comptees(&c.regles, sort);
            for a in c.arbre.atteints(id as u32) {
                let Some(f) = famille(a.effet.id) else { continue };
                let au_lanceur = a.effet.target.as_deref().unwrap_or("").split(',').any(|j| j.trim() == "C");
                if au_lanceur && !comptees.contains(f) {
                    out.entry(format!("{}/{}", c.nom, sort["id"].as_str().unwrap())).or_default().insert(a.effet.id);
                }
            }
        }
    }
    out
}

#[test]
fn chaque_effet_donne_au_lanceur_est_compte_ou_assume() {
    let classes = classes();
    let trouves = effets_non_comptes(&classes);
    let assumes = ecarts_assumes();
    let assumes: BTreeMap<String, BTreeSet<u32>> = assumes["effets_non_comptes"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v["effets"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect()))
        .collect();
    let mut fautes = Vec::new();
    for (cle, effets) in &trouves {
        let vu = assumes.get(cle).cloned().unwrap_or_default();
        let nouveaux: Vec<_> = effets.difference(&vu).collect();
        if !nouveaux.is_empty() {
            fautes.push(format!("{cle} : effets {nouveaux:?} donnés au lanceur, ni comptés ni assumés"));
        }
    }
    for (cle, effets) in &assumes {
        let vu = trouves.get(cle).cloned().unwrap_or_default();
        let perimes: Vec<_> = effets.difference(&vu).collect();
        if !perimes.is_empty() {
            fautes.push(format!("{cle} : effets {perimes:?} assumés, mais comptés ou absents : retirer l'entrée"));
        }
    }
    assert!(fautes.is_empty(), "{} écart(s) :\n{}\n\nTout ce qui est trouvé :\n{}", fautes.len(), fautes.join("\n"),
        serde_json::to_string(&trouves).unwrap());
}

/// L'effet de dégâts du jeu d'une ligne de fiche.
fn effet_de_la_ligne(element: &str, vol: bool) -> u32 {
    let base = match element {
        "water" => 91,
        "earth" => 92,
        "air" => 93,
        "fire" => 94,
        _ => 95,
    };
    if vol {
        base
    } else {
        base + 5
    }
}

#[test]
fn chaque_ligne_d_infobulle_retrouve_ses_chiffres_dans_le_jeu() {
    let classes = classes();
    let assumes = ecarts_assumes();
    let assumes: BTreeSet<String> = assumes["infobulles"].as_object().unwrap().keys().cloned().collect();
    let mut orphelines: BTreeSet<String> = BTreeSet::new();
    let mut lues = 0;
    for c in &classes {
        let sorts_des_regles: BTreeMap<u64, &str> = c.regles["spells"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| Some((s["dofusdb_id"].as_u64()?, s["id"].as_str()?)))
            .collect();
        for s in &c.fiche.spells {
            let Some(haut) = s.levels.iter().max_by_key(|l| l.grade.unwrap_or(0)) else { continue };
            let reels = c.arbre.atteints(s.id);
            for ligne in haut.normal_lines.iter().filter(|l| l.client_only) {
                lues += 1;
                let vol = ligne.kind.as_deref() == Some("life_steal");
                let id = effet_de_la_ligne(&ligne.element, vol);
                let trouvee = reels.iter().any(|a| {
                    a.effet.id == id
                        && a.effet.dice_num == Some(ligne.range.0)
                        && a.effet.dice_side.filter(|d| *d != 0).or(a.effet.dice_num) == Some(ligne.range.1)
                });
                if !trouvee {
                    let nom = sorts_des_regles.get(&u64::from(s.id)).copied().map_or(s.id.to_string(), String::from);
                    orphelines.insert(format!("{}/{nom}", c.nom));
                }
            }
        }
    }
    assert!(lues > 40, "seulement {lues} lignes d'infobulle lues : le contrôle ne lit plus rien");
    let nouvelles: Vec<_> = orphelines.difference(&assumes).collect();
    let perimees: Vec<_> = assumes.difference(&orphelines).collect();
    assert!(
        nouvelles.is_empty() && perimees.is_empty(),
        "lignes d'infobulle sans leurs chiffres dans le jeu, ni assumées : {nouvelles:?}\n\
         assumées mais retrouvées ou absentes, à retirer : {perimees:?}"
    );
}

/// Une fourchette d'état écrite à la main existe parmi les vrais effets de sa
/// classe. L'état Noa du Forgelance portait les 26-29 de l'infobulle de son
/// sort, quand le jeu frappe pour 28-31 à la poussée.
#[test]
fn chaque_fourchette_d_etat_ecrite_existe_dans_le_jeu() {
    let classes = classes();
    let assumes: BTreeSet<String> = ecarts_assumes()["etats"].as_object().unwrap().keys().cloned().collect();
    let mut absentes: BTreeSet<String> = BTreeSet::new();
    let mut lues = 0;
    for c in &classes {
        let reels: BTreeSet<(u32, i32, i32)> = c
            .arbre
            .effets_de_la_classe()
            .filter_map(|e| {
                let bas = e.dice_num?;
                Some((e.id, bas, e.dice_side.filter(|d| *d != 0).unwrap_or(bas)))
            })
            .collect();
        for r in c.regles["resources"].as_array().unwrap() {
            for w in r["while_present"].as_array().into_iter().flatten() {
                for l in w["lines"].as_array().into_iter().flatten() {
                    let (Some(bas), Some(haut)) = (l["normal"][0].as_i64(), l["normal"][1].as_i64()) else { continue };
                    let Some(element) = l["element"].as_str() else { continue };
                    if l["best_element"].as_bool() == Some(true) || l["worst_element"].as_bool() == Some(true) {
                        continue;
                    }
                    lues += 1;
                    let (bas, haut) = (bas as i32, haut as i32);
                    let trouvee = [effet_de_la_ligne(element, true), effet_de_la_ligne(element, false)]
                        .iter()
                        .any(|id| reels.contains(&(*id, bas, haut)));
                    if !trouvee {
                        absentes.insert(format!("{}/{}", c.nom, r["id"].as_str().unwrap()));
                    }
                }
            }
        }
    }
    assert!(lues > 30, "seulement {lues} fourchettes d'état lues : le contrôle ne lit plus rien");
    let nouvelles: Vec<_> = absentes.difference(&assumes).collect();
    let perimees: Vec<_> = assumes.difference(&absentes).collect();
    assert!(
        nouvelles.is_empty() && perimees.is_empty(),
        "fourchettes d'état absentes des effets réels du jeu, ni assumées : {nouvelles:?}\n\
         assumées mais retrouvées, à retirer : {perimees:?}"
    );
}
