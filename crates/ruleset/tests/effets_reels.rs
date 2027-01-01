//! Ce que le jeu applique vraiment, confronté aux règles.
//!
//! `data/arbres` porte l'arbre réel de chaque sort : ses effets et ceux des
//! sous-sorts qu'il lance, sans infobulle ni animation. Six contrôles :
//!
//! 1. Tout ce qu'un sort donne au lanceur, visé seul ou parmi ses alliés, et qui
//!    change ses dégâts ou ses PA (Puissance, dommages, dommages finaux, dégâts de
//!    base d'un sort, critique, PA, coût, lancers, relances) est compté par les
//!    règles de ce sort, ou assumé dans `data/arbres/ecarts-assumes.json` avec sa
//!    raison. De même pour ce que lui donne en arrivant un monstre qu'il invoque,
//!    compté par ces règles ou par les `dons` de `data/snapshots/invocations.json`.
//! 2. Dans l'autre sens, tout bonus que les règles donnent au lanceur existe
//!    parmi ces effets, du même montant et pour la même durée.
//! 3. Toute ligne de dégâts qui ne fait que l'infobulle retrouve ses chiffres
//!    dans les vrais effets du sort, ou y est assumée.
//! 4. Toute fourchette écrite à la main sur un état existe parmi les effets
//!    réels de la classe : un chiffre copié d'une infobulle n'en est pas un.
//! 5. Une vulnérabilité posée sur un ennemi (« dommages subis ») dure ce que dit
//!    le jeu, et celles que les règles ne comptent pas sont assumées.
//! 6. Chaque don d'une invocation existe dans le jeu, du même montant et au même palier.
//! 7. Chaque relance qu'un sort ou un piège change est celle du jeu, du même nombre de tours.
//!
//! La liste des écarts assumés ne peut que maigrir : un écart nouveau la fait
//! échouer, et une entrée qui n'est plus un écart aussi.

use std::collections::{BTreeMap, BTreeSet};

use dofus_ruleset::{
    arbre::{sous_sort_lance, Arbre},
    snapshot::{PlacedEffect, Snapshot},
    Ruleset,
};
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
        111 | 120 | 84 | 168 => "pa",
        414 => "poussee",
        781 | 782 => "jets",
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
        "push_damage" => "poussee",
        "minimum_rolls" => "jets",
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

/// Les compteurs d'une classe, par nom.
fn compteurs(regles: &Value) -> BTreeMap<&str, &Value> {
    regles["resources"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap(), r)).collect()
}

/// Les compteurs que ce sort fait monter, et ceux qu'ils nourrissent à leur tour.
fn compteurs_donnes(regles: &Value, sort: &Value) -> BTreeSet<String> {
    compteurs_des_effets(regles, &effets_du_sort(sort))
}

/// Les effets d'un sort, et ceux des façons de lancer qui veulent ce qu'il pose : un Tonneau
/// donne ses PA quand Karcham le porte.
fn effets_ouverts<'a>(regles: &'a Value, sort: &'a Value) -> Vec<&'a Value> {
    let poses = compteurs_donnes(regles, sort);
    let veut = |c: &Value| c["kind"] == "caster_has" && c["resource"].as_str().is_some_and(|r| poses.contains(r));
    let ouverte = |m: &&Value| {
        let condition = &m["requires"];
        veut(condition) || condition["all"].as_array().is_some_and(|clauses| clauses.iter().any(veut))
    };
    let modes = regles["spells"].as_array().unwrap().iter().flat_map(|s| s["modes"].as_array().into_iter().flatten());
    let portes = modes.filter(ouverte).flat_map(effets_du_sort);
    effets_du_sort(sort).into_iter().chain(portes).collect()
}

fn compteurs_des_effets(regles: &Value, effets: &[&Value]) -> BTreeSet<String> {
    let ressources = compteurs(regles);
    let donne = |e: &&&Value| matches!(e["effect"].as_str(), Some("gain" | "toggle" | "schedule_gain"));
    let mut gagnees: BTreeSet<String> = effets
        .iter()
        .filter(donne)
        .filter_map(|e| e["resource"].as_str())
        .filter(|r| ressources.contains_key(r))
        .map(String::from)
        .collect();
    // Une pioche au hasard donne toutes les cartes qu'elle peut tirer, une Main jouée ce que
    // ses cartes et ses combinaisons valent, une Table reprise ses cartes.
    let noms = |v: &Value| v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>();
    let main = &regles["hand"];
    let fait = |nom: &str| effets.iter().any(|e| e["effect"].as_str() == Some(nom));
    if fait("take_back_table") {
        gagnees.extend(main["drawn"].as_str().map(String::from));
    }
    if fait("play_hand") {
        let table = main["table"].as_array().into_iter().flatten().map(|t| &t["resource"]);
        gagnees.extend(table.chain([&main["power"], &main["suits"]]).filter_map(|r| r.as_str().map(String::from)));
    }
    // Un état de la cible donne ce que ses coups font gagner.
    for r in gagnees.clone() {
        let x = ressources[r.as_str()];
        gagnees.extend(noms(&x["random_among"]));
        let coups = x["when_hit"].as_array().into_iter().flatten().flat_map(|w| w["effects"].as_array().into_iter().flatten());
        let donnes: Vec<&Value> = coups.collect();
        gagnees.extend(donnes.iter().filter(donne).filter_map(|e| e["resource"].as_str().map(String::from)));
    }
    // Une ressource gagnée qui en nourrit une autre (chaîne, total) compte
    // pour elle.
    for r in gagnees.clone() {
        let x = ressources[r.as_str()];
        for suite in [&x["shifts_into"], &x["drains"], &x["duration"]["then_gain"]] {
            gagnees.extend(suite.as_str().map(String::from));
        }
        for (id, x) in &ressources {
            if x["drains"].as_str() == Some(r.as_str()) {
                gagnees.insert((*id).into());
            }
        }
    }
    gagnees
}

/// Les familles que les règles de ce sort comptent.
fn familles_comptees(regles: &Value, sort: &Value) -> BTreeSet<String> {
    let ressources = compteurs(regles);
    let effets = effets_ouverts(regles, sort);
    let gagnees = compteurs_des_effets(regles, &effets);
    let mut fam = BTreeSet::new();
    for r in &gagnees {
        let x = ressources[r.as_str()];
        let paliers = x["paliers"].as_array().into_iter().flatten().flat_map(|p| p.as_array().into_iter().flatten());
        for m in x["modifies_damage"].as_array().into_iter().flatten().chain(paliers) {
            fam.insert(famille_du_modificateur(m["kind"].as_str().unwrap_or("")).to_string());
        }
        if x["grants_ap"].as_u64().unwrap_or(0) > 0 || x["pa_par_valeur"].as_array().is_some_and(|v| !v.is_empty()) {
            fam.insert("pa".into());
        }
        if x["duration"]["then_reset_cooldowns"].as_array().is_some_and(|a| !a.is_empty()) {
            fam.insert("relance".into());
        }
        let mut au_coup = x["when_hit"].as_array().into_iter().flatten().flat_map(|w| w["effects"].as_array().into_iter().flatten());
        if au_coup.any(|e| !e["ap_bonus"].is_null()) {
            fam.insert("pa".into());
        }
    }
    if effets.iter().any(|e| !e["ap_bonus"].is_null() || matches!(e["effect"].as_str(), Some("steal_ap" | "carry_ap"))) {
        fam.insert("pa".into());
    }
    if effets.iter().any(|e| e["effect"].as_str() == Some("cooldowns")) {
        fam.insert("relance".into());
    }
    // Les lignes, les coûts et les lancers qui lisent une ressource que ce sort donne, consomme
    // ou remet à zéro.
    let mut touchees: BTreeSet<&str> = gagnees.iter().map(String::as_str).collect();
    touchees.extend(effets.iter().filter_map(|e| e["resource"].as_str()));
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
    if touchees.iter().any(|r| lignes.contains(*r)) || a_un_bonus_de_base {
        fam.insert("base".into());
    }
    if touchees.iter().any(|r| couts.contains(*r)) {
        fam.insert("cout".into());
    }
    let rend_son_lancer = |facon: &Value| facon["refunds_cast"].as_bool() == Some(true);
    let facons = std::iter::once(sort).chain(sort["modes"].as_array().into_iter().flatten());
    if touchees.iter().any(|r| lancers.contains(*r)) || facons.into_iter().any(rend_son_lancer) {
        fam.insert("lancers".into());
    }
    fam
}

fn ecarts_assumes() -> Value {
    let chemin = format!("{}/data/arbres/ecarts-assumes.json", racine());
    serde_json::from_str(&std::fs::read_to_string(&chemin).unwrap_or_else(|e| panic!("{chemin}: {e}"))).unwrap()
}

/// Cet effet atteint-il le lanceur ? `C` le nomme ; `a` vise les alliés, lui compris, sauf si
/// le masque veut un monstre précis.
fn touche_le_lanceur(masque: &str) -> bool {
    let mut morceaux = masque.split(',').map(str::trim);
    let un_monstre = |m: &str| m.trim_start_matches('*').strip_prefix('F').is_some_and(|n| n.parse::<u32>().is_ok());
    morceaux.clone().any(|m| m == "C") || (morceaux.clone().any(|m| m == "a") && !morceaux.any(un_monstre))
}

/// Cet effet, qu'un monstre applique en arrivant, atteint-il son invocateur ? Le monstre est
/// le lanceur (`C`) ; son invocateur, un joueur allié.
fn touche_l_invocateur(masque: &str) -> bool {
    let morceaux = || masque.split(',').map(str::trim);
    let un_monstre = |m: &str| m.trim_start_matches('*').strip_prefix('F').is_some_and(|n| n.parse::<u32>().is_ok());
    morceaux().any(|m| matches!(m, "a" | "g" | "h" | "l")) && !morceaux().any(un_monstre)
}

/// Chaque bonus qu'une invocation donne à son plus haut rang, avec son sort.
fn dons_releves() -> Vec<(u64, Value)> {
    let chemin = format!("{}/data/snapshots/invocations.json", racine());
    let releve: Value = serde_json::from_str(&std::fs::read_to_string(&chemin).unwrap()).unwrap();
    let mut out = Vec::new();
    for i in releve["invocations"].as_array().unwrap() {
        let haut = i["rangs"].as_array().unwrap().iter().max_by_key(|r| r["rang"].as_u64()).unwrap();
        out.extend(haut["dons"].as_array().into_iter().flatten().map(|d| (i["sort"].as_u64().unwrap(), d.clone())));
    }
    out
}

/// Ce qu'une invocation donne à son invocateur tant qu'elle est là : l'effet, son montant et
/// le palier d'une tourelle. Par sort d'invocation.
fn dons() -> BTreeMap<u64, BTreeSet<(u32, i64, Option<u64>)>> {
    let mut out: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for (sort, d) in dons_releves().into_iter().filter(|(_, d)| d["attaque"].is_null()) {
        let don = (d["effet"].as_u64().unwrap() as u32, d["montant"].as_i64().unwrap(), d["palier"].as_u64());
        out.entry(sort).or_default().insert(don);
    }
    out
}

/// Ce que donnent à leur invocateur, en arrivant, les monstres de ce sort. L'Évolution II ou III
/// d'une tourelle est un état qu'elle doit porter.
fn dons_dans_le_jeu(arbre: &Arbre, sort: u32) -> BTreeSet<(u32, i64, Option<u64>)> {
    let palier = |masque: &str| match () {
        _ if masque.contains("*E134") => Some(2),
        _ if masque.contains("*E135") => Some(3),
        _ => None,
    };
    arbre
        .arrivees(sort)
        .iter()
        .map(|a| (a.effet, a.effet.target.as_deref().unwrap_or("")))
        .filter(|(_, masque)| touche_l_invocateur(masque))
        .map(|(e, masque)| (e.id, i64::from(e.dice_num.unwrap_or(0)), palier(masque)))
        .collect()
}

/// Les sorts étiquetés sont ceux qui font mordre le Roquet dans le jeu, Vertèbre à chaque coup
/// de son poison, et il mord alors pour la moitié de son attaque.
#[test]
fn les_sorts_qui_font_mordre_le_roquet_sont_ceux_du_jeu() {
    const MORSURE: u32 = 24004;
    let ouginak = classes().into_iter().find(|c| c.nom == "ouginak").unwrap();
    let morsures = || ouginak.arbre.subspells.iter().filter(|s| s.id == MORSURE);
    let mord = |sort: u32| {
        let atteints = ouginak.arbre.atteints(sort);
        morsures().flat_map(|m| &m.real_effects).any(|e| atteints.iter().any(|a| std::ptr::eq(a.effet, e)))
    };
    let mut mordent = 0;
    for s in ouginak.regles["spells"].as_array().unwrap() {
        let dit = s["id"] == "vertebre" || s["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == "accrocs"));
        assert_eq!(dit, mord(s["dofusdb_id"].as_u64().unwrap() as u32), "{}", s["id"]);
        mordent += usize::from(dit);
    }
    assert!(mordent > 20, "seulement {mordent} sorts lus");

    let chemin = format!("{}/data/snapshots/invocations.json", racine());
    let releve: Value = serde_json::from_str(&std::fs::read_to_string(&chemin).unwrap()).unwrap();
    let roquet = releve["invocations"].as_array().unwrap().iter().find(|i| i["nom"] == "Lance-roquet").unwrap();
    for (rang, morsure) in roquet["rangs"].as_array().unwrap().iter().zip(morsures()) {
        let attaque = &rang["attaques"][0]["effets"][0];
        let moitie = |k: usize| attaque[k].as_i64().map(|n| n as i32 / 2);
        let sur_un_monstre = &morsure.real_effects[0];
        assert_eq!((rang["rang"].as_u64(), moitie(2)), (Some(u64::from(morsure.grade)), sur_un_monstre.dice_num));
        assert_eq!(moitie(3), sur_un_monstre.dice_side);
        assert!(rang["replique"].as_i64().is_some_and(|force| force > 0), "{rang}");
    }
}

/// Les états que le lanceur ne porte pas dans ce calcul.
fn etats_ecartes() -> BTreeSet<u32> {
    let assumes = ecarts_assumes();
    let etats = assumes["etats_ecartes"].as_array().unwrap().iter().flat_map(|e| e["etats"].as_array().unwrap());
    etats.map(|e| e.as_u64().unwrap() as u32).collect()
}

/// Les effets que chaque sort donne au lanceur sans que ses règles les
/// comptent, par « classe/sort ».
fn effets_non_comptes(classes: &[Classe]) -> BTreeMap<String, BTreeSet<u32>> {
    let ecartes = etats_ecartes();
    let dons = dons();
    let mut out: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    for c in classes {
        for sort in c.regles["spells"].as_array().unwrap() {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let comptees = familles_comptees(&c.regles, sort);
            for a in c.arbre.atteints_sans(id as u32, &ecartes) {
                let Some(f) = famille(a.effet.id) else { continue };
                let masque = a.effet.target.as_deref().unwrap_or("");
                if touche_le_lanceur(masque) && !comptees.contains(f) {
                    out.entry(format!("{}/{}", c.nom, sort["id"].as_str().unwrap())).or_default().insert(a.effet.id);
                }
            }
            for don in dons_dans_le_jeu(&c.arbre, id as u32) {
                let Some(famille) = famille(don.0) else { continue };
                let compte = dons.get(&id).is_some_and(|d| d.contains(&don)) || comptees.contains(famille);
                if !compte {
                    out.entry(format!("{}/{}", c.nom, sort["id"].as_str().unwrap())).or_default().insert(don.0);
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

/// Ce que le relevé des invocations dit qu'elles donnent, le jeu le leur fait donner.
#[test]
fn chaque_don_d_une_invocation_existe_dans_le_jeu() {
    let arbres: Vec<Arbre> = classes().into_iter().map(|c| c.arbre).collect();
    let mut lus = 0;
    for (sort, dons) in dons() {
        let reels: BTreeSet<_> = arbres.iter().flat_map(|a| dons_dans_le_jeu(a, sort as u32)).collect();
        lus += dons.len();
        let absents: Vec<_> = dons.difference(&reels).collect();
        assert!(absents.is_empty(), "sort {sort} : {absents:?} absents du jeu, qui donne {reels:?}");
    }
    assert!(lus > 8, "seulement {lus} dons lus : le contrôle ne lit plus rien");
}

/// Le bonus qu'une attaque d'invocation donne aux alliés de sa zone est un effet de cette
/// attaque, du même montant et pour la même durée.
#[test]
fn chaque_don_d_une_attaque_existe_dans_le_jeu() {
    let sous_sorts: Vec<_> = classes().into_iter().flat_map(|c| c.arbre.subspells).collect();
    let dons: Vec<Value> = dons_releves().into_iter().map(|(_, d)| d).filter(|d| !d["attaque"].is_null()).collect();
    assert!(!dons.is_empty(), "plus aucune attaque lue");
    for d in dons {
        let siens = sous_sorts.iter().filter(|s| d["attaque"] == s.id).flat_map(|s| &s.real_effects);
        let allies: Vec<_> = siens.filter(|e| touche_l_invocateur(e.target.as_deref().unwrap_or(""))).collect();
        let existe = allies.iter().any(|e| {
            d["effet"] == e.id && d["montant"] == e.dice_num.unwrap_or(0) && d["duree"] == e.duration.unwrap_or(0)
        });
        assert!(existe, "{d} absent du jeu, où l'attaque donne {allies:?}");
    }
}

/// Ce que ce modificateur vaut dans le jeu : les effets qui peuvent le dire, et leur montant.
fn dans_le_jeu(m: &Value) -> Vec<(&'static [u32], i64)> {
    let montant = |cle: &str| m[cle].as_i64().filter(|x| *x != 0);
    // Donnée, ou volée à la cible.
    let caracteristique: &[u32] = match m["element"].as_str() {
        Some("earth" | "neutral") => &[118, 271],
        Some("fire") => &[126, 269],
        Some("water") => &[123, 266],
        Some("air") => &[119, 268],
        _ => &[138, 186],
    };
    let un = |effets: &'static [u32], cle: &str| montant(cle).map(|x| (effets, x.abs())).into_iter().collect();
    match m["kind"].as_str().unwrap_or("") {
        "characteristic" => montant("amount").map(|x| (caracteristique, x.abs())).into_iter().collect(),
        "flat_damage" => un(&[112], "amount"),
        "critical_damage" => un(&[418], "amount"),
        "push_damage" => un(&[414], "amount"),
        "critical_rate" => un(&[115], "percent"),
        "domain_percent" => un(&[2800, 2804, 2812], "percent"),
        "base_damage" => un(&[293], "amount"),
        "final_multiplier" => montant("percent").map(|x| (&[1171, 1172][..], (x - 100).abs())).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Un bonus que les règles donnent au lanceur existe dans le jeu, du même montant et pour la même
/// durée, parmi ce que fait le sort qui le donne : une ligne d'infobulle n'en est pas un.
#[test]
fn chaque_bonus_ecrit_existe_dans_le_jeu() {
    let classes = classes();
    let assumes: BTreeSet<String> =
        ecarts_assumes()["bonus_ecrits"].as_object().unwrap().keys().cloned().collect();
    let mut absents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut lus = 0;
    for c in &classes {
        let compteurs = compteurs(&c.regles);
        for sort in c.regles["spells"].as_array().unwrap() {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let siens = montants_et_durees(effets_de(&c.arbre, id as u32));
            let donnes = compteurs_donnes(&c.regles, sort);
            for r in donnes.iter().map(|r| compteurs[r.as_str()]).filter(|r| r["scope"] == "caster") {
                let tours = tours_de(r, &c.regles);
                // Ce que donne un objet porté est de lui, et non du sort qui le porte.
                let nomme = c.arbre.subspells.iter().filter(|s| r["dofusdb_source"] == s.id);
                let reels = &siens | &montants_et_durees(nomme.flat_map(|s| &s.real_effects));
                let mut attendus: Vec<(&[u32], i64)> = modificateurs(r).flat_map(dans_le_jeu).collect();
                attendus.extend(r["grants_ap"].as_i64().filter(|n| *n > 0).map(|n| (&[111, 120][..], n)));
                for (effets, montant) in attendus {
                    lus += 1;
                    if !effets.iter().any(|e| reels.contains(&(*e, montant, tours))) {
                        let faute = format!("{} : {montant}, turns {tours:?}", sort["id"].as_str().unwrap());
                        absents.entry(format!("{}/{}", c.nom, r["id"].as_str().unwrap())).or_default().insert(faute);
                    }
                }
            }
        }
    }
    assert!(lus > 500, "seulement {lus} bonus lus : le contrôle ne lit plus rien");
    let nouveaux: Vec<_> = absents.iter().filter(|(k, _)| !assumes.contains(*k)).collect();
    let perimes: Vec<_> = assumes.iter().filter(|k| !absents.contains_key(*k)).collect();
    assert!(
        nouveaux.is_empty() && perimes.is_empty(),
        "bonus du lanceur absents des effets réels du jeu, ni assumés : {nouveaux:?}\n\
         assumés mais retrouvés, à retirer : {perimes:?}"
    );
}

/// Leur zone, de deux ou trois cases, couvre le lanceur à toute leur portée.
const COUVRENT_LE_LANCEUR: &[&str] =
    &["ecaflip/odorat", "ecaflip/roue_de_la_fortune", "forgelance/prelude_au_fer", "xelor/flou_temporel"];

/// Un sort sans dégâts dont le bonus ne va qu'à l'allié visé se lance sur soi : visé ailleurs, il
/// ne donne rien au lanceur.
#[test]
fn un_bonus_pour_l_allie_vise_se_lance_sur_soi() {
    let nomme = |masque: &str| masque.split(',').any(|m| matches!(m.trim(), "C" | "c"));
    let mut fautes = Vec::new();
    let mut lus = 0;
    for c in &classes() {
        for sort in c.regles["spells"].as_array().unwrap() {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let portee = c.fiche.spells.iter().find(|s| u64::from(s.id) == id).and_then(|s| s.levels.last()?.range);
            let sans_ligne = sort["lines"].as_array().is_none_or(Vec::is_empty);
            if !sans_ligne || portee.is_none_or(|[_, max]| max == Some(0)) || compteurs_donnes(&c.regles, sort).is_empty() {
                continue;
            }
            let au_vise = c.arbre.atteints(id as u32).iter().any(|a| {
                let masque = a.effet.target.as_deref().unwrap_or("");
                famille(a.effet.id).is_some()
                    && a.conditions.iter().chain([&masque]).all(|m| touche_le_lanceur(m) && !nomme(m))
            });
            let sur_soi = |v: &Value| v["on_self"].as_bool() == Some(true);
            if au_vise {
                lus += 1;
                let cle = format!("{}/{}", c.nom, sort["id"].as_str().unwrap());
                let dit = sur_soi(sort) || sort["modes"].as_array().into_iter().flatten().any(sur_soi);
                if dit == COUVRENT_LE_LANCEUR.contains(&cle.as_str()) {
                    fautes.push(cle);
                }
            }
        }
    }
    assert!(lus >= 10, "seulement {lus} sorts contrôlés : le contrôle ne lit plus rien");
    assert!(fautes.is_empty(), "sans `on_self`, ou avec alors que sa zone suffit : {fautes:?}");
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

/// Tout ce qu'un sort finit par faire, sous-sorts lancés, pièges et glyphes compris.
fn effets_de(arbre: &Arbre, sort: u32) -> Vec<&PlacedEffect> {
    let mut pile: Vec<&PlacedEffect> =
        arbre.spells.iter().filter(|s| s.id == sort).flat_map(|s| &s.real_effects).collect();
    let (mut vus, mut out) = (BTreeSet::new(), Vec::new());
    while let Some(e) = pile.pop() {
        out.push(e);
        let pose = matches!(e.id, 400 | 401 | 402 | 1091 | 1165)
            .then(|| (e.dice_num.unwrap_or(0) as u32, e.dice_side.map_or(1, |g| g.max(1)) as u8));
        let Some(cle) = sous_sort_lance(e).or(pose).filter(|c| vus.insert(*c)) else { continue };
        pile.extend(arbre.subspells.iter().filter(|s| (s.id, s.grade) == cle).flat_map(|s| &s.real_effects));
    }
    out
}

/// Ces effets, leur montant et les tours qu'ils tiennent après celui de la pose. Le jeu range le
/// montant en `dice_num` ou en `value`, et une fourchette compte aussi pour sa moyenne. Un effet
/// différé tient aussi jusqu'au tour où il part.
fn montants_et_durees<'a>(
    effets: impl IntoIterator<Item = &'a PlacedEffect>,
) -> BTreeSet<(u32, i64, Option<i64>)> {
    let apres = |tours: i64| (0..63).contains(&tours).then_some((tours - 1).max(0));
    let mut out = BTreeSet::new();
    for e in effets {
        let [bas, haut, valeur] = [e.dice_num, e.dice_side, e.value].map(|m| i64::from(m.unwrap_or(0)));
        let [duree, attente] = [e.duration, e.delay].map(|t| i64::from(t.unwrap_or(0)));
        for montant in [bas, valeur, (bas + haut) / 2] {
            out.extend([apres(duree), apres(duree + attente)].map(|tours| (e.id, montant, tours)));
        }
    }
    out
}

/// Les vulnérabilités qu'un sort pose sur un ennemi, pièges et glyphes compris :
/// `(pourcentage, tours)`, 63 tours valant sans limite.
fn vulnerabilites(arbre: &Arbre, sort: u32) -> BTreeSet<(i64, i64)> {
    let ennemis = |e: &&PlacedEffect| e.target.as_deref().unwrap_or("").split(',').any(|j| j.trim() == "A");
    let reels = effets_de(arbre, sort).into_iter().filter(|e| e.id == 1163 && e.dice_num > Some(100)).filter(ennemis);
    reels.map(|e| (i64::from(e.dice_num.unwrap()), i64::from(e.trigger_duration.unwrap_or(0)))).collect()
}

/// Ce qu'un compteur change aux dégâts, à chacun de ses paliers.
fn modificateurs(r: &Value) -> impl Iterator<Item = &Value> {
    let paliers = r["paliers"].as_array().into_iter().flatten().flat_map(|p| p.as_array().into_iter().flatten());
    r["modifies_damage"].as_array().into_iter().flatten().chain(paliers)
}

/// Combien de tours ce compteur tient après celui de la pose, en passant s'il le faut
/// d'un compteur à l'autre : `None`, sans fin.
fn tours_de(r: &Value, regles: &Value) -> Option<i64> {
    let suivant = |r: &Value| {
        let id = r["shifts_into"].as_str()?;
        regles["resources"].as_array()?.iter().find(|x| x["id"] == id)
    };
    match suivant(r) {
        Some(s) => Some(std::iter::successors(Some(s), |r| suivant(r)).count() as i64),
        None => r["duration"]["turns"].as_i64(),
    }
}

/// Les compteurs que ce sort donne, son piège compris.
fn gagnes_par(sort: &Value) -> impl Iterator<Item = &str> {
    effets_du_sort(sort)
        .into_iter()
        .chain(sort["trap_effects"].as_array().into_iter().flatten())
        .filter_map(|e| e["resource"].as_str())
}

/// La Combinaison Élémentaire de l'Huppermage mène à l'Éruption depuis tous ses
/// sorts : un compteur que donne un autre sort de la classe suffit, au même
/// pourcentage et de la même durée.
#[test]
fn chaque_vulnerabilite_dure_ce_que_dit_le_jeu() {
    let classes = classes();
    let assumees: BTreeMap<String, BTreeSet<i64>> = ecarts_assumes()["vulnerabilites"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v["pourcentages"].as_array().unwrap().iter().filter_map(Value::as_i64).collect()))
        .collect();
    let mut absentes: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    let mut fautes = Vec::new();
    let mut controlees = BTreeSet::new();
    for c in &classes {
        let sorts = c.regles["spells"].as_array().unwrap();
        let donnes: BTreeSet<&str> = sorts.iter().flat_map(gagnes_par).collect();
        // Les compteurs de cible qui multiplient ses dommages : nom, pourcentage,
        // tours après celui de la pose (`None`, sans fin).
        let comptees: Vec<(&str, i64, Option<i64>)> = c.regles["resources"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["scope"] == "target" && donnes.contains(r["id"].as_str().unwrap()))
            .flat_map(|r| modificateurs(r).map(move |m| (r, m)))
            .filter(|(_, m)| m["kind"] == "final_multiplier")
            .filter_map(|(r, m)| Some((r["id"].as_str()?, m["percent"].as_i64()?, tours_de(r, &c.regles))))
            .collect();
        for sort in sorts {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let gagnes: BTreeSet<&str> = gagnes_par(sort).collect();
            for (pourcentage, tours) in vulnerabilites(&c.arbre, id as u32) {
                let attendu = (tours < 63).then_some(tours - 1);
                let siennes: Vec<_> =
                    comptees.iter().filter(|(r, p, _)| *p == pourcentage && gagnes.contains(r)).collect();
                for (r, _, duree) in &siennes {
                    controlees.insert(format!("{}/{r}", c.nom));
                    if *duree != attendu {
                        fautes.push(format!("{}/{r} : turns {duree:?}, le jeu dit {attendu:?}", c.nom));
                    }
                }
                if siennes.is_empty() && !comptees.iter().any(|(_, p, d)| (*p, *d) == (pourcentage, attendu)) {
                    let cle = format!("{}/{}", c.nom, sort["id"].as_str().unwrap());
                    absentes.entry(cle).or_default().insert(pourcentage);
                }
            }
        }
    }
    assert!(controlees.len() >= 12, "seulement {} vulnérabilités contrôlées : {controlees:?}", controlees.len());
    assert!(fautes.is_empty(), "{}", fautes.join("\n"));
    assert_eq!(absentes, assumees, "vulnérabilités du jeu que les règles ne comptent pas, contre celles assumées");
}

/// Les relances que chaque sort fixe ou avance au lancer, et celles qu'avance un piège qui
/// part.
#[test]
fn chaque_relance_changee_existe_dans_le_jeu() {
    let assumes = ecarts_assumes();
    let mut controlees = 0;
    for c in classes() {
        let sorts = c.regles["spells"].as_array().unwrap();
        let nom = |id: i32| sorts.iter().find(|s| s["dofusdb_id"] == id).and_then(|s| s["id"].as_str());
        // Le sort visé, s'il est dans les règles, l'effet et ses tours.
        let lue = |e: &PlacedEffect| Some((nom(e.dice_num?)?.to_string(), e.id, i64::from(e.value.unwrap_or(0))));
        let mut par_piege = BTreeSet::new();
        for sort in sorts {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let cle = format!("{}/{}", c.nom, sort["id"].as_str().unwrap());
            let assume = |effet: u32| {
                let effets = &assumes["effets_non_comptes"][&cle]["effets"];
                effets.as_array().is_some_and(|e| e.iter().any(|x| x == effet))
            };
            let change = |e: &&PlacedEffect| {
                matches!(e.id, 1036 | 1045) && touche_le_lanceur(e.target.as_deref().unwrap_or("")) && !assume(e.id)
            };
            let au_lancer: Vec<&PlacedEffect> = c.arbre.atteints(id as u32).iter().map(|a| a.effet).collect();
            let du_jeu: BTreeSet<_> = au_lancer.iter().copied().filter(change).filter_map(lue).collect();
            let ecrites: BTreeSet<_> = effets_du_sort(sort)
                .into_iter()
                .filter(|e| e["effect"] == "cooldowns")
                .flat_map(|e| [(1045, &e["set"]), (1036, &e["shorten"])])
                .flat_map(|(effet, tours)| tours.as_object().into_iter().flatten().map(move |(s, n)| (s, effet, n)))
                .map(|(s, effet, n)| (s.clone(), effet, n.as_i64().unwrap()))
                .collect();
            assert_eq!(ecrites, du_jeu, "{cle}");
            controlees += ecrites.len();
            let plus_tard = effets_de(&c.arbre, id as u32).into_iter().filter(|e| e.id == 1036);
            par_piege.extend(plus_tard.filter(change).filter_map(lue).filter(|x| !du_jeu.contains(x)));
        }
        let ecrites: BTreeSet<_> = sorts
            .iter()
            .filter_map(|s| Some((s["id"].as_str()?.to_string(), 1036, s["cooldown_per_trap"].as_i64().filter(|n| *n > 0)?)))
            .collect();
        assert_eq!(ecrites, par_piege, "{}, à chaque piège parti", c.nom);
        controlees += ecrites.len();
    }
    assert!(controlees > 40, "seulement {controlees} relances contrôlées");
}

/// Les résistances de mêlée et de distance qu'un sort retire à un ennemi, du même montant et
/// de la même durée.
#[test]
fn chaque_resistance_retiree_dure_ce_que_dit_le_jeu() {
    let mut controlees = Vec::new();
    for c in classes() {
        let ressources = compteurs(&c.regles);
        for sort in c.regles["spells"].as_array().unwrap() {
            let Some(id) = sort["dofusdb_id"].as_u64() else { continue };
            let du_jeu: BTreeSet<(&str, i64, i64)> = effets_de(&c.arbre, id as u32)
                .into_iter()
                .filter(|e| e.target.as_deref().unwrap_or("").split(',').any(|m| m == "A"))
                .filter_map(|e| {
                    let portee = match e.id {
                        2802 => "melee",
                        2806 => "ranged",
                        _ => return None,
                    };
                    Some((portee, i64::from(e.dice_num?), i64::from(e.duration?) - 1))
                })
                .collect();
            let ecrites: BTreeSet<(&str, i64, i64)> = gagnes_par(sort)
                .map(|r| ressources[r])
                .filter(|r| r["scope"] == "target")
                .flat_map(|r| modificateurs(r).map(move |m| (r, m)))
                .filter(|(_, m)| m["kind"] == "domain_percent")
                .filter_map(|(r, m)| Some((m["reach"].as_str()?, m["percent"].as_i64()?, tours_de(r, &c.regles)?)))
                .collect();
            let cle = format!("{}/{}", c.nom, sort["id"].as_str().unwrap());
            if !du_jeu.is_empty() {
                assert_eq!(ecrites, du_jeu, "{cle}");
                controlees.push(cle);
            }
        }
    }
    assert_eq!(controlees, ["zobal/transfiguration"]);
}
