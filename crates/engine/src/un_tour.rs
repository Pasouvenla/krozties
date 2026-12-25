//! La recherche d'un tour contre toutes ses suites de lancers, énumérées une par une.

use super::*;
use crate::vagues::tests::{chaque_deck, moteur};

/// Ajoute à `fins` celles de toutes les suites de lancers depuis ce nœud. Faux s'il y en a
/// trop pour les énumérer.
fn enumerer(
    moteur: &Engine,
    tour: &Tour,
    node: Node,
    acquis: Acquis,
    fins: &mut Map<Outcome, Acquis>,
    reste: &mut u32,
) -> bool {
    if *reste == 0 {
        return false;
    }
    *reste -= 1;
    garder(fins, moteur.fin(tour, &node), acquis);
    moteur.cherches.iter().all(|&i| {
        moteur.peut_partir(i, &node, tour.ouvert).is_none_or(|cost| {
            let Lancer { next, degats, .. } = moteur.appliquer(&Tables, i, &node, cost, tour.odd, false);
            enumerer(moteur, tour, next, (acquis.0 + degats, acquis.1 + 1), fins, reste)
        })
    })
}

/// Un PA rendu une fois par tour, un coût qui baisse, des lancers en plus, deux modes d'un même
/// sort, un interdit et une relance remise dans le tour : chacun rouvre ou ferme un sort en
/// cours de tour. Et des Mains où l'ordre des sorts dit quelle carte entre.
const CHOISIS: &[(&str, &[&str])] = &[
    ("xelor", &["gelure", "petrification", "regulateur", "rouage"]),
    ("xelor", &["compte_goutte", "engrenage", "petrification", "souvenir"]),
    ("osamodas", &["pacte_bestial", "tofu", "bouftou", "crocs_du_mulou"]),
    ("bellaphone", &["ovation", "reminiscence", "tertre_enseveli", "ziggourat"]),
    ("roublard", &["bombe_collante", "detonateur", "roublardise", "espingole"]),
    ("pandawa", &["bombance", "chamrak", "karcham", "brassage"]),
    ("iop", &["accumulation", "epee_divine", "fureur"]),
    ("steamer", &["ancrage", "harponneuse", "maree"]),
    ("feca", &["terre_brulee", "terre_battue", "vallee", "prairie"]),
    ("forgelance", &["holmgang", "javelot_foudre", "eclipse"]),
    ("ecaflip", &["topkaj", "reflexes", "yams", "pile_ou_face", "rekop"]),
    ("ecaflip", &["topkaj", "reflexes", "blakjak", "bonne_pioche", "redistribution"]),
    ("ecaflip", &["yams", "baraka", "bluff", "bonne_etoile", "tout_ou_rien"]),
    ("ecaflip", &["pile_ou_face", "topkaj", "kraps", "jass", "bluff"]),
];

/// Chaque tour rend toutes les fins possibles, chacune par sa meilleure suite, et cette suite
/// se retrouve. Il n'ouvre aucun nœud deux fois. Borné, il en ouvre tant par niveau de PA, et
/// ne trouve rien d'impossible.
#[test]
fn un_tour_trouve_ce_que_l_enumeration_trouve() {
    let (mut fautes, mut compares, mut reunis, mut bornes) = (Vec::new(), 0, 0, 0);
    chaque_deck(CHOISIS, 8, 5, |classe, rs, deck| {
        let moteur = moteur(rs, deck, true);
        // Le premier tour, puis des tours où des relances courent et où des charges volent.
        let mut etats = vec![(moteur.initial_state(), true)];
        for rang in 0..3 {
            let (etat, odd) = etats[rang];
            let (_, ouvert) = moteur.turn_start(&etat, odd);
            let fins = moteur.turn_outcomes(&ouvert, odd);
            etats.push((moteur.advance(&ouvert, &fins[fins.len() * rang / 3].1), !odd));
        }
        for (rang, (etat, odd)) in etats.into_iter().enumerate() {
            let (_, ouvert) = moteur.turn_start(&etat, odd);
            let mut depart = moteur.start_node(&ouvert);
            depart.ap = depart.ap.min(9);
            for dernier in [false, true] {
                let tour = Tour { ouvert: &ouvert, odd, dernier, noeuds: TOUS };
                let (mut attendues, mut reste) = (Map::default(), 4_000);
                if !enumerer(&moteur, &tour, depart, (Damage::ZERO, 0), &mut attendues, &mut reste) {
                    continue;
                }
                compares += 1;
                let mut ouverts = Map::default();
                let trouve = moteur.explorer(&tour, depart, (Damage::ZERO, 0), Some(&mut ouverts));
                let ou = format!("{classe} {deck:?}, tour {rang}, dernier : {dernier}");
                if trouve.fins != attendues {
                    fautes.push(format!("{ou} : {} fins pour {}", trouve.fins.len(), attendues.len()));
                    continue;
                }
                let partent = |n: &Node| moteur.cherches.iter().filter(|&&i| moteur.peut_partir(i, n, &ouvert).is_some()).count();
                let essayes: usize = ouverts.keys().map(partent).sum();
                assert_eq!(trouve.visites, essayes as u64, "{ou} : un nœud rouvert");
                reunis += usize::from(trouve.revus > 0);

                let borne = Tour { noeuds: 6, ..tour };
                let mut ouverts = Map::default();
                let trouve = moteur.explorer(&borne, depart, (Damage::ZERO, 0), Some(&mut ouverts));
                let mut niveaux: Map<usize, usize> = Map::default();
                ouverts.keys().for_each(|n| *niveaux.entry(moteur.niveau(n)).or_default() += 1);
                assert!(niveaux.values().all(|n| *n <= 6), "{ou} : {niveaux:?}");
                bornes += usize::from(niveaux.values().any(|n| *n == 6));
                let possible = |fin: &Outcome, acquis: Acquis| attendues.get(fin).is_some_and(|m| !bat(acquis, *m));
                assert!(trouve.fins.iter().all(|(fin, acquis)| possible(fin, *acquis)), "{ou}");
                for (fin, acquis) in &attendues {
                    let lancers = moteur.retrouver(&tour, depart, (Damage::ZERO, 0), fin);
                    let (node, degats, casts) = moteur.jouer(&tour, depart, &lancers).expect("la suite se joue");
                    assert!((moteur.fin(&tour, &node), (degats, casts.len() as u8)) == (*fin, *acquis), "{ou}");
                }
            }
        }
    });
    assert!(fautes.is_empty(), "{}", fautes.join("\n"));
    assert!(compares >= 300 && reunis >= 100, "{compares} tours comparés, {reunis} où deux suites se rejoignent");
    assert!(bornes >= 100, "{bornes} tours bornés seulement");
}
