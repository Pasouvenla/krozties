//! La recherche d'un tour contre toutes ses suites de lancers, énumérées une par une.

use super::*;
use crate::coups_d_etat::banc;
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

/// Tout ce que la recherche trouve depuis ce nœud, et les nœuds qu'elle ouvre.
fn explorer(moteur: &Engine, tour: &Tour, depart: Node) -> (Exploration, Map<Node, Acquis>) {
    let mut ouverts = Map::default();
    let trouve = moteur.explorer(tour, depart, (Damage::ZERO, 0), Some(&mut ouverts));
    (trouve.expect("rien ne l'abandonne"), ouverts)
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
    ("ecaflip", &["roulette", "topkaj", "pile_ou_face", "odorat"]),
];

/// Chaque tour rend toutes les fins possibles, chacune par sa meilleure suite, et cette suite
/// se retrouve ; un sort gratuit part avant les coups qu'il renforce, et seules manquent des
/// fins qu'une autre vaut partout. Il n'ouvre aucun nœud deux fois. Borné, il en ouvre tant
/// par niveau de PA, et ne trouve rien d'impossible.
#[test]
fn un_tour_trouve_ce_que_l_enumeration_trouve() {
    let (mut fautes, mut compares, mut reunis, mut bornes, mut gratuits) = (Vec::new(), 0, 0, 0, 0);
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
                let tour = Tour { ouvert: &ouvert, odd, dernier, noeuds: TOUS, abandon: None };
                let (mut attendues, mut reste) = (Map::default(), 4_000);
                if !enumerer(&moteur, &tour, depart, (Damage::ZERO, 0), &mut attendues, &mut reste) {
                    continue;
                }
                compares += 1;
                let (trouve, ouverts) = explorer(&moteur, &tour, depart);
                let ou = format!("{classe} {deck:?}, tour {rang}, dernier : {dernier}");
                let gardees = |fins: &Map<Outcome, Acquis>| {
                    moteur.retenir(Exploration { fins: fins.clone(), ..Exploration::default() }).0
                };
                gratuits += usize::from(trouve.fins.len() < attendues.len());
                let vues = !moteur.gratuits.is_empty() && gardees(&trouve.fins) == gardees(&attendues);
                if trouve.fins != attendues && !vues {
                    fautes.push(format!("{ou} : {} fins pour {}", trouve.fins.len(), attendues.len()));
                    continue;
                }
                let essayes = |ouverts: &Map<Node, Acquis>| -> u64 {
                    ouverts.keys().map(|n| moteur.a_essayer(n, &ouvert).count() as u64).sum()
                };
                assert_eq!(trouve.visites, essayes(&ouverts), "{ou} : un nœud rouvert");
                reunis += usize::from(trouve.revus > 0);

                let borne = Tour { noeuds: 6, ..tour };
                let (choisies, ouverts) = explorer(&moteur, &borne, depart);
                let mut niveaux: Map<usize, usize> = Map::default();
                ouverts.keys().for_each(|n| *niveaux.entry(moteur.niveau(n)).or_default() += 1);
                assert!(niveaux.values().all(|n| *n <= 6), "{ou} : {niveaux:?}");
                // Classer un niveau trop large compte aussi comme du travail.
                bornes += usize::from(choisies.visites > essayes(&ouverts));
                let possible = |fin: &Outcome, acquis: Acquis| attendues.get(fin).is_some_and(|m| !bat(acquis, *m));
                assert!(choisies.fins.iter().all(|(fin, acquis)| possible(fin, *acquis)), "{ou}");
                for (fin, acquis) in &trouve.fins {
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
    assert!(gratuits >= 4, "{gratuits} tours où un sort gratuit part d'abord");
}

/// Un niveau trop large garde ceux qui promettent le plus, ceux qui ont le plus frappé, et
/// autant d'états des compteurs que le reste des places le permet.
#[test]
fn un_niveau_trop_large_garde_de_tout() {
    let mut larges = 0;
    chaque_deck(CHOISIS, 2, 8, |classe, rs, deck| {
        let moteur = moteur(rs, deck, true);
        let (_, ouvert) = moteur.turn_start(&moteur.initial_state(), true);
        let tour = Tour { ouvert: &ouvert, odd: true, dernier: false, noeuds: TOUS, abandon: None };
        let mut depart = moteur.start_node(&ouvert);
        depart.ap = depart.ap.min(9);
        let mut niveaux: Map<usize, Vec<(Node, Acquis)>> = Map::default();
        for (node, acquis) in explorer(&moteur, &tour, depart).1 {
            niveaux.entry(moteur.niveau(&node)).or_default().push((node, acquis));
        }
        for tous in niveaux.values().filter(|n| n.len() > 12) {
            larges += 1;
            let mut gardes = tous.clone();
            moteur.restreindre(&Tour { noeuds: 12, ..tour }, &mut gardes);
            assert_eq!(gardes.len(), 12, "{classe} {deck:?}");
            let promis = |(node, (degats, _)): &(Node, Acquis)| *degats + moteur.promesse(&tour, node);
            for (quoi, vaut) in [("promis", &promis as &dyn Fn(&(Node, Acquis)) -> Damage), ("faits", &|n| n.1.0)] {
                let mut valeurs: Vec<Damage> = tous.iter().map(vaut).collect();
                valeurs.sort_unstable();
                let quatrieme = valeurs[tous.len() - 4];
                let premiers = gardes.iter().filter(|n| vaut(n) >= quatrieme).count();
                assert!(premiers >= 4, "{classe} {deck:?}, dégâts {quoi} : {premiers} des quatre premiers");
            }
            let etats = |n: &[(Node, Acquis)]| n.iter().map(|(n, _)| (n.res, ())).collect::<Map<_, _>>().len();
            assert!(etats(&gardes) >= etats(tous).min(5), "{classe} {deck:?} : {} états", etats(&gardes));
        }
    });
    assert!(larges >= 30, "{larges} niveaux seulement");
}

/// Une promesse dépense les PA au meilleur rendement, dans la limite des lancers que le tour
/// peut donner, avec ce que l'état atteint ajoute aux coups. Un sort gratuit s'en tient aux
/// lancers qu'il a.
#[test]
fn une_promesse_depense_les_pa_qui_restent() {
    let un_de_plus = "extra_casts: { resource: elan, per_stack: 1, cap: 1 }";
    let sorts = [
        ("offert", 0, 1, 7, un_de_plus),
        ("faible", 1, 2, 5, ""),
        ("fort", 3, 1, 80, un_de_plus),
        ("moyen", 4, 9, 60, ""),
    ];
    let mut regles = ELAN.replace(", ap_bonus: { amount: 1 }", "");
    for (id, cout, lancers, degats, de_plus) in sorts {
        regles += &format!(
            "  - id: {id}\n    name: {{ fr: \"{id}\", en: \"{id}\" }}\n    ap_cost: {{ base: {cout} }}\n    casts_per_turn: {lancers}
    {de_plus}
    crit: {{ base_rate: 0, can_crit: false }}\n    lines:\n      - {{ element: water, normal: [{degats}, {degats}], critical: [{degats}, {degats}] }}
    effects:\n      - {{ effect: damage }}\n"
        );
    }
    let regles = Ruleset::from_yaml(&regles).unwrap_or_else(|e| panic!("{e}"));
    let deck = ["elan", "offert", "faible", "fort", "moyen"].map(String::from);
    let moteur = banc(&regles, &deck, 1, true).unwrap_or_else(|e| panic!("{e}"));
    let (_, ouvert) = moteur.turn_start(&moteur.initial_state(), true);
    let tour = Tour { ouvert: &ouvert, odd: true, dernier: true, noeuds: TOUS, abandon: None };
    let coup = |id: &str, node: &Node| {
        let i = moteur.spells.iter().position(|s| s.id == id).unwrap();
        (i, moteur.line_damage(&moteur.spells[i], &node.res, true).0)
    };
    let jouer = |ids: &[&str]| {
        let suite: Vec<usize> = ids.iter().map(|id| coup(id, &moteur.start_node(&ouvert)).0).collect();
        moteur.jouer(&tour, moteur.start_node(&ouvert), &suite).unwrap_or_else(|i| panic!("{}", ids[i])).0
    };
    // Douze PA : les deux « fort » que l'élan permettrait, un « moyen », deux « faible ».
    // L'élan met les « faible » devant.
    for (joues, forts, moyens, faibles, offerts) in [
        (&[][..], 2, 1, 2, 1),
        (&["offert"], 2, 1, 2, 0),
        (&["fort"], 0, 2, 1, 1),
        (&["moyen", "faible"], 2, 0, 1, 1),
        (&["elan"], 2, 0, 2, 2),
        (&["elan", "fort"], 1, 0, 2, 2),
    ] {
        let node = jouer(joues);
        let part = |id: &str, fois: i64| coup(id, &node).1 * fois;
        let attendu = part("fort", forts) + part("moyen", moyens) + part("faible", faibles) + part("offert", offerts);
        assert_eq!(moteur.promesse(&tour, &node), Damage(attendu), "{joues:?}");
    }
    assert!(coup("fort", &jouer(&["elan"])).1 > coup("fort", &jouer(&[])).1);
}

/// Un élan qui renforce les coups de son tour et rend le PA qu'il coûte ; un PA de plus par
/// tour, trois au second.
const ELAN: &str = r#"
schema_version: 1
game_version: "3.6.12"
class: test
name: { fr: "Test", en: "Test" }
resources:
  - id: elan
    scope: caster
    max: 1
    default: 0
    monotone: increasing
    duration: { turns: 0, refresh: on_apply, on_expire: reset_to_default }
    modifies_damage: [{ kind: flat_damage, amount: 50 }]
  - id: entrain
    scope: caster
    max: 2
    default: 0
    monotone: increasing
    gain_per_turn: 1
    pa_par_valeur: [0, 3]
spells:
  - id: elan
    name: { fr: "Élan", en: "Momentum" }
    ap_cost: { base: 1 }
    casts_per_turn: 2
    crit: { base_rate: 0, can_crit: false }
    lines: []
    effects:
      - { effect: gain, resource: elan, ap_bonus: { amount: 1 } }
  - id: frappe
    name: { fr: "Frappe", en: "Strike" }
    ap_cost: { base: 3 }
    casts_per_turn: 9
    crit: { base_rate: 0, can_crit: false }
    lines:
      - { element: water, normal: [10, 10], critical: [10, 10] }
    effects:
      - { effect: damage }
"#;

/// Les PA qu'un sort rend, à chaque lancer ou une fois par tour, en ouvrent un trop cher, et
/// pas plus cher que ce qu'ils permettent.
#[test]
fn des_pa_rendus_ouvrent_un_sort_trop_cher() {
    for (rendu, de_plus) in [
        ("amount: 3", 4),
        ("amount: 3, once_per_spell_per_turn: true", 2),
        ("amount: 1, once_per_spell_per_turn: true } }\n      - { effect: gain, resource: elan, ap_bonus: { amount: 3, once_per_spell_per_turn: true", 0),
    ] {
        for (en_trop, part) in [(0, true), (1, false)] {
            let cout = 12 + de_plus + en_trop;
            let regles = ELAN.replace("amount: 1", rendu).replace("base: 3", &format!("base: {cout}"));
            let regles = Ruleset::from_yaml(&regles).unwrap_or_else(|e| panic!("{rendu} : {e}"));
            let moteur = banc(&regles, &["elan", "frappe"].map(String::from), 1, true).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(moteur.solve().total.as_f64() > 0.0, part, "{rendu}, {cout} PA");
        }
    }
}

/// Un sort n'est gratuit que s'il rend tout ce qu'il coûte, à chaque lancer, et que rien ne
/// vaut mieux l'attendre. Gratuit ou non, la rotation est celle de la recherche complète.
#[test]
fn un_sort_gratuit_rend_tout_ce_qu_il_coute() {
    type Changements<'a> = &'a [(&'a str, &'a str)];
    let cas: [(&str, Changements, bool); 7] = [
        ("il rend son PA", &[], true),
        ("il coûte un PA de plus", &[("base: 1", "base: 2")], false),
        (
            "il ne rend son PA qu'une fois par tour",
            &[("max: 1", "max: 2"), ("amount: 1 }", "amount: 1, once_per_spell_per_turn: true }")],
            false,
        ),
        ("il attend sa relance", &[("casts_per_turn: 2", "casts_per_turn: 1\n    cooldown_turns: 2")], false),
        (
            "un autre le fait attendre",
            &[("{ effect: damage }", "{ effect: damage }\n      - { effect: cooldowns, set: { elan: 2 } }")],
            false,
        ),
        ("il dure", &[("turns: 0", "turns: 1")], false),
        ("il affaiblit", &[("increasing\n    duration", "decreasing\n    duration"), ("amount: 50", "amount: -5")], false),
    ];
    for (quoi, changements, gratuit) in cas {
        let regles = changements.iter().fold(ELAN.to_string(), |regles, (avant, apres)| {
            assert_eq!(regles.matches(avant).count(), 1, "{quoi} : {avant}");
            regles.replace(avant, apres)
        });
        let regles = Ruleset::from_yaml(&regles).unwrap_or_else(|e| panic!("{quoi} : {e}"));
        let deck = ["elan", "frappe"].map(String::from);
        let [moteur, complet] =
            [true, false].map(|dominance| banc(&regles, &deck, 2, dominance).unwrap_or_else(|e| panic!("{quoi} : {e}")));
        assert_eq!(!moteur.gratuits.is_empty(), gratuit, "{quoi}");
        let trouvee = moteur.solve();
        assert_eq!(trouvee.total, complet.solve().total, "{quoi}");
        // Au plafond de son compteur, un second lancer ne donnerait rien.
        let elans = |t: &TurnPlan| t.casts.iter().filter(|c| c.id == "elan").count();
        assert!(!gratuit || trouvee.turns.iter().all(|t| elans(t) == 1), "{quoi}");
    }
}
