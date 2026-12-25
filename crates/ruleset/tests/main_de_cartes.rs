//! La Main de l'Ecaflip, confrontée à la donnée du jeu : ce qu'une carte ajoute aux sorts
//! qui la lisent, ce que vaut chaque combinaison jouée, ce que donne une carte posée sur la
//! Table, et ce que la Rekop frappe selon sa Main.

use dofus_damage::Element;
use dofus_ruleset::{
    arbre::{sous_sort_lance, Arbre, SousSort},
    snapshot::PlacedEffect,
    BaseBonus, DamageModifier, Effect, HandDef, Maybe, Monotone, ResourceDef, Ruleset, Scope, SpellDef,
};
use std::collections::{BTreeMap, BTreeSet};

const VALEURS: [(&str, &str); 4] = [("Valet", "valet"), ("Dame", "dame"), ("Roi", "roi"), ("As", "as")];

/// Les couleurs dans l'ordre des suites, chacune avec son élément et l'effet qui donne sa
/// caractéristique.
const COULEURS: [(&str, &str, Element, u32); 4] = [
    ("Pique", "pique", Element::Air, 119),
    ("Trèfle", "trefle", Element::Water, 123),
    ("Cœur", "coeur", Element::Fire, 126),
    ("Carreau", "carreau", Element::Earth, 118),
];

const PUISSANCE: u32 = 138;
const CRITIQUE: u32 = 115;
const DOMMAGES_POUSSEE: u32 = 414;
const MEILLEUR_ELEMENT: u32 = 2822;
const BLUFF: u32 = 29785;
const REKOP: u32 = 12853;
/// L'état que pose chaque carte en main.
const MAIN: u32 = 5601;
/// Le sous-sort qui joue la Main.
const JOUER: u32 = 29683;

fn donnees() -> (Ruleset, Arbre) {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let regles = Ruleset::load(format!("{racine}/data/rulesets/ecaflip.yaml")).unwrap();
    (regles, Arbre::load(format!("{racine}/data/arbres/breed-6.json")).unwrap())
}

fn main_de(rs: &Ruleset) -> &HandDef {
    rs.hand.as_ref().unwrap()
}

/// Le compteur de la carte de ce nom.
fn carte(nom: &str) -> Option<String> {
    let (valeur, couleur) = nom.split_once(" de ")?;
    let v = VALEURS.iter().find(|v| v.0 == valeur)?.1;
    let c = COULEURS.iter().find(|c| c.0 == couleur)?.1;
    Some(format!("carte_{v}_{c}"))
}

/// Les états qu'un masque de cible cite, présents (`E`) ou absents (`e`).
fn etats(e: &PlacedEffect, signe: char) -> Vec<u32> {
    let masque = e.target.as_deref().unwrap_or("");
    let jetons = masque.split(',').map(|j| j.trim_start_matches('*'));
    jetons.filter_map(|j| j.strip_prefix(signe)?.parse().ok()).collect()
}

fn sous_sort(arbre: &Arbre, (id, grade): (u32, u8)) -> &SousSort {
    arbre.subspells.iter().find(|s| (s.id, s.grade) == (id, grade)).unwrap()
}

/// La carte que chaque état dit en main : celle qui se pioche tant qu'il manque.
fn cartes_par_etat(arbre: &Arbre) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for s in &arbre.subspells {
        let Some(c) = carte(&s.name) else { continue };
        for e in s.real_effects.iter().filter(|e| e.id == 950) {
            let pose = e.value.unwrap() as u32;
            if etats(e, 'e').contains(&pose) {
                out.insert(pose, c.clone());
            }
        }
    }
    assert_eq!(out.len(), 16, "{out:?}");
    out
}

/// Les combinaisons du jeu, par l'état qui les porte : leur nom, et ce qu'elles donnent. Les
/// arcanes du Tarot, qui changent ce que vaut une Main, n'en sont pas.
fn combinaisons(arbre: &Arbre) -> BTreeMap<u32, (&str, Vec<&PlacedEffect>)> {
    let mut out = BTreeMap::new();
    for e in &sous_sort(arbre, (JOUER, 1)).real_effects {
        let Some(s) = sous_sort_lance(e).map(|cle| sous_sort(arbre, cle)) else { continue };
        let donne: Vec<&PlacedEffect> =
            s.real_effects.iter().filter(|e| e.id == PUISSANCE || COULEURS.iter().any(|c| c.3 == e.id)).collect();
        if let ([etat], false) = (&etats(e, 'E')[..], donne.is_empty() || s.name.contains("Tarot")) {
            out.insert(*etat, (s.name.as_str(), donne));
        }
    }
    out
}

type Bonus = (BTreeSet<String>, u32, Option<Element>, i32);

/// Chaque carte en main, et les quatre d'une couleur ensemble, ajoutent aux sorts qui les
/// lisent ce que le jeu leur ajoute : ni plus, ni moins.
#[test]
fn chaque_carte_en_main_ajoute_ce_que_dit_le_jeu() {
    let (rs, arbre) = donnees();
    let par_etat = cartes_par_etat(&arbre);
    for (etat, c) in &par_etat {
        assert_eq!(rs.resource(c).unwrap().game_states, [*etat, MAIN], "{c}");
    }
    let couleur_du_bluff = |id: u32| {
        let nom = &arbre.subspells.iter().find(|s| s.id == id)?.name;
        let couleur = nom.strip_prefix("Bluff de ")?;
        Some(COULEURS.iter().find(|c| c.0 == couleur)?.2)
    };
    let mut du_jeu: BTreeSet<Bonus> = BTreeSet::new();
    for e in arbre.effets_de_la_classe().filter(|e| e.id == 293) {
        let lues: BTreeSet<String> =
            etats(e, 'E').iter().chain(&etats(e, 'e')).filter_map(|x| par_etat.get(x).cloned()).collect();
        if lues.is_empty() {
            continue;
        }
        let sort = e.dice_num.unwrap() as u32;
        let element = couleur_du_bluff(sort);
        du_jeu.insert((lues, if element.is_some() { BLUFF } else { sort }, element, e.value.unwrap()));
    }
    let mut des_regles: BTreeSet<Bonus> = BTreeSet::new();
    for s in &rs.spells {
        for l in &s.lines {
            for b in &l.base_bonus {
                let (cartes, montant) = match b {
                    BaseBonus::PerResource { resource, amount, .. } => (vec![resource.clone()], *amount),
                    BaseBonus::WhileAll { resources, amount } => (resources.clone(), *amount),
                    _ => continue,
                };
                if cartes.iter().all(|c| rs.cartes().contains(c)) {
                    let id = s.dofusdb_id.unwrap();
                    des_regles.insert((
                        cartes.into_iter().collect(),
                        id,
                        l.element.filter(|_| id == BLUFF),
                        montant,
                    ));
                }
            }
        }
    }
    assert_eq!(des_regles, du_jeu);
    assert_eq!(du_jeu.len(), 16 * 3 + 4 * 2);
}

/// Chaque combinaison jouée donne ce que le jeu donne, trois tours en tout.
#[test]
fn chaque_combinaison_vaut_ce_que_dit_le_jeu() {
    let (rs, arbre) = donnees();
    let main = main_de(&rs);
    let mut du_jeu: BTreeMap<&str, BTreeMap<u32, i32>> = BTreeMap::new();
    for (nom, donne) in combinaisons(&arbre).into_values() {
        assert!(donne.iter().all(|e| e.duration == Some(3)), "{nom}");
        du_jeu.insert(nom, donne.iter().map(|e| (e.id, e.dice_num.unwrap())).collect());
    }

    let DamageModifier::Characteristic { amount: Maybe::Known(cran), element: None, .. } =
        &rs.resource(&main.power).unwrap().modifies_damage[0]
    else {
        panic!("les combinaisons se comptent en Puissance")
    };
    let suite = |couleur: u8| match &rs.resource(&main.suits).unwrap().paliers[(1 << couleur) - 1][..] {
        [DamageModifier::Characteristic { amount: Maybe::Known(n), element: Some(e), .. }] => (*e, *n),
        x => panic!("{x:?}"),
    };
    let mut des_regles: BTreeMap<&str, BTreeMap<u32, i32>> = BTreeMap::new();
    for c in &main.combinations {
        let donne = match c.suit {
            Some(s) => {
                let (element, montant) = suite(s);
                BTreeMap::from([(COULEURS.iter().find(|c| c.2 == element).unwrap().3, montant)])
            }
            // Dans les quatre éléments, ou en Puissance : la donnée emploie les deux.
            None => {
                let montant = i32::from(rs.crans(&main.power, c.power).unwrap()) * cran;
                let ids: Vec<u32> = du_jeu.get(c.name.fr.as_str()).map(|d| d.keys().copied().collect()).unwrap_or_default();
                assert!(ids == [PUISSANCE] || ids == [118, 119, 123, 126], "{} : {ids:?}", c.name.fr);
                ids.into_iter().map(|i| (i, montant)).collect()
            }
        };
        des_regles.insert(&c.name.fr, donne);
    }
    assert_eq!(des_regles, du_jeu);
    assert_eq!(du_jeu.len(), 21);
}

/// Une carte posée sur la Table donne ce que le jeu lui fait donner. Les Cœurs et les
/// Carreaux ne changent aucun dégât.
#[test]
fn chaque_carte_sur_la_table_donne_ce_que_dit_le_jeu() {
    let (rs, arbre) = donnees();
    let par_etat = cartes_par_etat(&arbre);
    let mut du_jeu: BTreeSet<(u32, String, u16)> = BTreeSet::new();
    let mut posees = 0;
    for e in &sous_sort(&arbre, (JOUER, 1)).real_effects {
        let en_main = etats(e, 'E').first().and_then(|x| par_etat.get(x));
        let (Some(c), Some(cle)) = (en_main, sous_sort_lance(e)) else { continue };
        let s = sous_sort(&arbre, cle);
        assert_eq!(carte(&s.name).as_ref(), Some(c));
        posees += 1;
        for d in s.real_effects.iter().filter(|d| [CRITIQUE, DOMMAGES_POUSSEE].contains(&d.id)) {
            assert_eq!(d.duration, Some(3));
            du_jeu.insert((d.id, c.clone(), d.dice_num.unwrap() as u16));
        }
    }
    assert_eq!(posees, 16);
    let mut des_regles = BTreeSet::new();
    for t in &main_de(&rs).table {
        let (effet, cran) = match &rs.resource(&t.resource).unwrap().modifies_damage[..] {
            [DamageModifier::CriticalRate { percent: Maybe::Known(n), .. }] => (CRITIQUE, *n),
            [DamageModifier::PushDamage { amount: Maybe::Known(n), .. }] => (DOMMAGES_POUSSEE, *n),
            x => panic!("{x:?}"),
        };
        for (c, n) in &t.per_card {
            let crans = rs.crans(&t.resource, *n).unwrap();
            des_regles.insert((effet, c.clone(), (i32::from(crans) * cran) as u16));
        }
    }
    assert_eq!(des_regles, du_jeu);
}

/// La Rekop frappe, combinaison par combinaison, les coups que le jeu lui donne.
#[test]
fn la_rekop_frappe_selon_sa_main_ce_que_dit_le_jeu() {
    let (rs, arbre) = donnees();
    let noms = combinaisons(&arbre);
    let mut du_jeu: Vec<(String, u32, i32)> = Vec::new();
    for e in &arbre.spells.iter().find(|s| s.id == REKOP).unwrap().real_effects {
        if (96..=99).contains(&e.id) || e.id == MEILLEUR_ELEMENT {
            du_jeu.push((noms[&etats(e, 'E')[0]].0.to_string(), e.id, e.dice_num.unwrap()));
        }
    }
    let rekop = rs.spells.iter().find(|s| s.dofusdb_id == Some(REKOP)).unwrap();
    let mut des_regles: Vec<(String, u32, i32)> = Vec::new();
    for l in &rekop.lines {
        let id = l.active_at.as_ref().unwrap().combination.as_ref().unwrap();
        let c = main_de(&rs).combinations.iter().find(|c| c.id == *id).unwrap();
        let effet = match l.element {
            None if l.best_element => MEILLEUR_ELEMENT,
            Some(Element::Water) => 96,
            Some(Element::Earth) => 97,
            Some(Element::Air) => 98,
            Some(Element::Fire) => 99,
            x => panic!("{x:?}"),
        };
        let Maybe::Known((bas, haut)) = l.normal else { panic!("{id}") };
        assert_eq!(bas, haut);
        des_regles.push((c.name.fr.clone(), effet, bas));
    }
    du_jeu.sort();
    des_regles.sort();
    assert_eq!(des_regles, du_jeu);
    assert_eq!(du_jeu.len(), 65);
}

/// Un tirage dont les issues ne se liraient pas se refuse au chargement.
#[test]
fn un_tirage_mal_ecrit_est_refuse() {
    let fautes: [fn(&mut ResourceDef); 5] = [
        |r| r.max = 2,
        |r| r.paliers.clear(),
        |r| r.une_issue_sur = Some(r.paliers.len() as u8 - 1),
        |r| r.modifies_damage.push(DamageModifier::MinimumRolls),
        |r| r.pa_par_valeur.push(2),
    ];
    for (i, faute) in fautes.iter().enumerate() {
        let (mut rs, _) = donnees();
        faute(rs.resources.iter_mut().find(|r| r.id == "roulette").unwrap());
        let dits = rs.problems();
        assert!(dits.iter().any(|p| p.contains("`roulette` draws an outcome")), "faute {i} : {dits:?}");
    }
}

/// Une Main que le moteur jouerait de travers se refuse au chargement.
#[test]
fn une_main_mal_ecrite_est_refusee() {
    fn main(rs: &mut Ruleset) -> &mut HandDef {
        rs.hand.as_mut().unwrap()
    }
    fn compteur<'a>(rs: &'a mut Ruleset, id: &str) -> &'a mut ResourceDef {
        rs.resources.iter_mut().find(|r| r.id == id).unwrap()
    }
    fn sort<'a>(rs: &'a mut Ruleset, id: &str) -> &'a mut SpellDef {
        rs.spells.iter_mut().find(|s| s.id == id).unwrap()
    }
    let jouer = |cards: &[&str], drawing: &str| Effect::PlayHand {
        only_full: false,
        cards: cards.iter().map(|c| c.to_string()).collect(),
        drawing: Some(drawing.to_string()),
    };
    let fautes: Vec<(&str, Box<dyn Fn(&mut Ruleset)>)> = vec![
        ("needs a `hand`", Box::new(|rs| rs.hand = None)),
        ("card `carte_as_pique` must be", Box::new(|rs| compteur(rs, "carte_as_pique").max = 2)),
        ("card `carte_as_pique` must be", Box::new(|rs| compteur(rs, "carte_as_pique").monotone = Monotone::Increasing)),
        ("draws among 17 cards", Box::new(|rs| {
            compteur(rs, "cartes_aleatoires").random_among.push("kraps_critique".into())
        })),
        ("holds up to 4 cards, not 3", Box::new(|rs| main(rs).size = 3)),
        ("unknown resource `rien`", Box::new(|rs| main(rs).power = "rien".into())),
        ("`main_critique` must be a caster counter", Box::new(|rs| compteur(rs, "main_critique").scope = Scope::Target)),
        ("`main_critique` is written by a spell", Box::new(|rs| {
            sort(rs, "yams").effects.push(Effect::Reset { resource: "main_critique".into(), requires: None })
        })),
        ("must be declared increasing", Box::new(|rs| compteur(rs, "main_puissance").monotone = Monotone::None)),
        ("`rien` is not one of its cards", Box::new(|rs| {
            main(rs).table[0].per_card.insert("rien".into(), 4);
        })),
        ("5 is not a number of steps of `main_critique`", Box::new(|rs| {
            main(rs).table[0].per_card.insert("carte_as_pique".into(), 5);
        })),
        ("more than 32 combinations", Box::new(|rs| {
            let une = main(rs).combinations[0].clone();
            main(rs).combinations.extend(vec![une; 12]);
        })),
        ("duplicate combination id `carre_as`", Box::new(|rs| main(rs).combinations[1].id = "carre_as".into())),
        ("does not say which cards", Box::new(|rs| main(rs).combinations[0].all_of.clear())),
        ("reads `yams_critique`, which is not a card", Box::new(|rs| {
            main(rs).combinations[0].all_of[0].sum_of.push("yams_critique".into())
        })),
        ("no room for suit 3", Box::new(|rs| compteur(rs, "main_suites").max = 7)),
        ("gives either steps", Box::new(|rs| main(rs).combinations[0].suit = Some(0))),
        ("gives either steps", Box::new(|rs| main(rs).combinations[0].power = 201)),
        ("unknown combination `carre_as`", Box::new(|rs| main(rs).combinations[0].id = "autre".into())),
        ("reads both a combination and its cards", Box::new(|rs| {
            let resource = "carte_as_pique".to_string();
            sort(rs, "rekop").lines[0].base_bonus.push(BaseBonus::PerResource { resource, amount: 1, critical_amount: None })
        })),
        ("plays something else than its cards", Box::new(move |rs| {
            sort(rs, "yams").effects.push(jouer(&["carte_as_pique"], "carte_roi_pique"))
        })),
    ];
    let (rs, _) = donnees();
    assert_eq!(rs.problems(), Vec::<String>::new());
    for (attendu, faute) in fautes {
        let mut rs = rs.clone();
        faute(&mut rs);
        let dits = rs.problems();
        assert!(dits.iter().any(|p| p.contains(attendu)), "{attendu} : {dits:?}");
    }
}
