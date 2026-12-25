//! Les Tonneaux et les Bambous du Pandawa : ce que rend leur portage, ce que fait leur jet,
//! et qui prend les dégâts d'un sort qui jette.

use std::collections::HashMap;

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

const JETS: [&str; 5] = ["propulsion", "pandikulation", "eau_de_vie", "brancard", "cascade"];

fn pandawa() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/pandawa.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-12.json")).unwrap());
    rs
}

/// Douze PA, 900 dans chaque caractéristique, aucun critique.
fn banc(deck: Vec<String>) -> Build {
    let profile = DamageProfile {
        level: 200,
        elements: [ElementStats { characteristic: 900, flat_damage: 0 }; 5],
        ..Default::default()
    };
    Build { name: "banc".into(), profile, base_ap: 12, base_mp: 3, crit_bonus_percent: -100, modifiers: vec![], deck }
}

fn moteur(rs: &Ruleset, deck: Vec<String>, scenario: Scenario) -> Engine {
    Engine::new(rs, banc(deck), scenario).unwrap_or_else(|e| panic!("{e}"))
}

fn scenario(horizon: usize, cibles: u8) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        horizon: horizon as u8,
        targets: cibles,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    }
}

/// Ces tours joués, un par ligne : les PA qui restent et les dégâts de chaque lancer.
fn jouer(cibles: u8, tours: &[&[&str]]) -> Result<Vec<(i16, Vec<f64>)>, String> {
    jouer_sous(scenario(tours.len(), cibles), tours)
}

fn jouer_sous(scenario: Scenario, tours: &[&[&str]]) -> Result<Vec<(i16, Vec<f64>)>, String> {
    let rs = pandawa();
    let lancers: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let nomme = |nom: &String| {
        let vus = |s: &&dofus_ruleset::SpellDef| s.id == *nom || s.alternatives().iter().any(|a| a.name.fr == *nom);
        rs.spells.iter().find(vus).unwrap_or_else(|| panic!("aucun sort {nom}")).id.clone()
    };
    let mut deck: Vec<String> = lancers.concat().iter().map(nomme).collect();
    deck.sort();
    deck.dedup();
    let solution = moteur(&rs, deck, scenario).replay(&lancers)?;
    Ok(solution.turns.iter().map(|t| (t.ap_left, t.casts.iter().map(|c| c.damage.as_f64()).collect())).collect())
}

fn restes(tours: &[&[&str]]) -> Vec<i16> {
    jouer(1, tours).unwrap_or_else(|e| panic!("{e}")).into_iter().map(|(pa, _)| pa).collect()
}

/// Les dégâts du dernier lancer de ce tour.
fn frappe(cibles: u8, tour: &[&str]) -> f64 {
    *jouer(cibles, &[tour]).unwrap_or_else(|e| panic!("{e}"))[0].1.last().unwrap()
}

fn refuse(tours: &[&[&str]]) -> bool {
    jouer(1, tours).is_err()
}

/// Ce que `a` vaut de `b`, au centième.
fn part(a: f64, b: f64) -> f64 {
    (a / b * 100.0).round() / 100.0
}

/// Porter un ennemi coûte un PA ; porter un objet le rend, et il faut l'avoir en jeu.
#[test]
fn porter_un_objet_rend_un_pa() {
    let objets = [
        ("ivresse", "le Tonneau de l'Ivresse"),
        ("ebriete", "le Tonneau de l'Ébriété"),
        ("bambou", "le Bambou"),
        ("bambouseraie", "un Petit Bambou"),
    ];
    for sort in ["Karcham", "Chamrak"] {
        assert_eq!(restes(&[&[&format!("{sort} (un ennemi)")]]), [11]);
        for (pose, objet) in objets {
            let porter = format!("{sort} ({objet})");
            assert_eq!(restes(&[&[pose, &porter]]), [10], "{porter}");
            assert!(refuse(&[&[&porter]]), "{porter} sans rien en jeu");
            // On ne porte qu'une chose à la fois.
            assert!(refuse(&[&[pose, &format!("{sort} (un ennemi)"), &porter]]), "{porter} les bras pleins");
        }
    }
}

/// Un Tonneau et un Bambou restent en jeu et se gardent en main d'un tour à l'autre ; les
/// Petits Bambous meurent au début du tour suivant, même portés.
#[test]
fn les_petits_bambous_ne_passent_pas_le_tour() {
    let (grand, petit) = ("Karcham (le Bambou)", "Karcham (un Petit Bambou)");
    assert_eq!(restes(&[&["bambou", grand, "eau_de_vie"], &[grand, "eau_de_vie"]]), [8, 10]);
    assert_eq!(restes(&[&["bambou", grand], &["eau_de_vie"]]), [10, 10]);
    assert!(refuse(&[&["bambouseraie", petit, "eau_de_vie"], &[petit]]));
    assert!(refuse(&[&["bambouseraie", petit], &["eau_de_vie"]]));
    // Le Pandawa a de nouveau les mains libres, et garde l'ennemi qu'il porte ensuite.
    let ennemi = "Karcham (un ennemi)";
    let repris = jouer(1, &[&["bambouseraie", petit], &[ennemi, "eau_de_vie"]]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((repris[1].0, repris[1].1[1]), (9, frappe(1, &[ennemi, "eau_de_vie"])));
    assert_eq!(restes(&[&["bambouseraie", petit], &[ennemi], &["eau_de_vie"]]), [10, 11, 10]);
}

/// Karcham se lance quatre fois par tour et une fois par cible : quatre Petits Bambous, mais
/// un seul Bambou, sauf sous la Varappe.
#[test]
fn chaque_objet_compte_pour_une_cible() {
    let (grand, petit) = ("Karcham (le Bambou)", "Karcham (un Petit Bambou)");
    let quatre = ["bambouseraie", petit, "eau_de_vie", petit, "propulsion", petit, "brancard", petit, "cascade"];
    assert_eq!(restes(&[&quatre]), [2]);
    assert!(refuse(&[&["bambou", grand, "eau_de_vie", grand]]));
    assert_eq!(restes(&[&["varappe", "bambou", grand, "eau_de_vie", grand]]), [6]);
    let ennemi = "Karcham (un ennemi)";
    let deux_fois: &[&[&str]] = &[&[ennemi, "eau_de_vie", ennemi]];
    assert!(jouer(1, deux_fois).is_err() && jouer(2, deux_fois).is_ok());
    // Un Tonneau se porte une fois par tour, et se jette sur une case, sans limite par cible.
    let (ivresse, ebriete) = ("Karcham (le Tonneau de l'Ivresse)", "Karcham (le Tonneau de l'Ébriété)");
    let jeter = "Karcham (jeter le Tonneau)";
    assert!(refuse(&[&["prohibition", "ivresse", ivresse, jeter, ivresse]]));
    assert_eq!(restes(&[&["prohibition", "ivresse", "ebriete", ivresse, jeter, ebriete, jeter]]), [4]);
}

/// Un Tonneau jeté rend Saoul ce tour et le suivant, et Saoul ne porte plus ; un Bambou non,
/// ni un Tonneau sous Prohibition.
#[test]
fn un_tonneau_jete_rend_saoul() {
    let ennemi: &str = "Karcham (un ennemi)";
    for (pose, objet) in [("ivresse", "le Tonneau de l'Ivresse"), ("ebriete", "le Tonneau de l'Ébriété")] {
        let porter = &format!("Karcham ({objet})");
        for jet in JETS.into_iter().chain(["Karcham (jeter le Tonneau)"]) {
            let tour = [pose, porter, jet];
            assert!(refuse(&[&tour, &[ennemi]]), "{jet} : Saoul au tour suivant");
            assert_eq!(restes(&[&tour, &[], &[ennemi]])[2], 11, "{jet} : Sobre ensuite");
        }
        let sous_prohibition = ["prohibition", pose, porter, "eau_de_vie", ennemi];
        assert!(refuse(&[&sous_prohibition[1..]]), "{objet}");
        assert_eq!(restes(&[&sous_prohibition]), [5], "{objet}");
    }
    assert_eq!(restes(&[&["bambou", "Karcham (le Bambou)", "eau_de_vie", ennemi]]), [7]);
    // Rien d'autre ne se jette par Karcham dans la rotation.
    assert!(refuse(&[&["bambou", "Karcham (le Bambou)", "Karcham (jeter le Tonneau)"]]));
    assert!(refuse(&[&[ennemi, "Karcham (jeter le Tonneau)"]]));
}

/// Porter le Tonneau de l'Ébriété : 50 Puissance ce tour et le suivant, une fois par tour,
/// et rien sous Prohibition.
#[test]
fn le_tonneau_de_l_ebriete_renforce_son_porteur() {
    let etalon = "nausee";
    let nu = frappe(1, &[etalon]);
    let mesure = |tours: &[&[&str]]| -> Vec<f64> {
        let joues = jouer(1, tours).unwrap_or_else(|e| panic!("{e}"));
        joues.iter().map(|(_, d)| part(*d.last().unwrap(), nu)).collect()
    };
    // 900 de caractéristique : 50 Puissance ajoutent un vingtième.
    let ebriete = "Karcham (le Tonneau de l'Ébriété)";
    assert_eq!(mesure(&[&["ebriete", ebriete, "eau_de_vie", etalon], &[etalon], &[etalon]]), [1.05, 1.05, 1.0]);
    assert_eq!(mesure(&[&["prohibition", "ebriete", ebriete, "eau_de_vie", etalon], &[etalon]]), [1.0, 1.0]);
    let ivresse = "Karcham (le Tonneau de l'Ivresse)";
    assert_eq!(mesure(&[&["ivresse", ivresse, "eau_de_vie", etalon]]), [1.0]);

    let deux_fois = |pose, porter| ["varappe", "prohibition", pose, porter, "eau_de_vie", porter];
    assert_eq!(restes(&[&deux_fois("ivresse", ivresse)]), [4]);
    assert!(refuse(&[&deux_fois("ebriete", ebriete)]));
    // Il se reporte au tour suivant.
    assert_eq!(restes(&[&["prohibition", "ebriete", ebriete, "eau_de_vie"], &[ebriete]]), [6, 12]);
}

/// L'ennemi jeté prend le coup à plein ; un objet jeté tient la case d'impact : une place de
/// moins, et dix pour cent de moins à côté pour les sorts dont la zone perd.
#[test]
fn un_sort_qui_jette_frappe_ce_qui_entoure_l_impact() {
    let bambou = ["bambou", "Karcham (le Bambou)"];
    for (jet, perte, au_plus) in
        [("propulsion", 0.9, 5), ("pandikulation", 0.9, 9), ("eau_de_vie", 0.9, 5), ("brancard", 1.0, 5), ("cascade", 1.0, 5)]
    {
        let un = frappe(1, &["Karcham (un ennemi)", jet]);
        assert!(un > 200.0, "{jet} : {un}");
        for cibles in [1, 3, 8] {
            let ennemi = frappe(cibles, &["Karcham (un ennemi)", jet]);
            assert_eq!(part(ennemi, un), f64::from(cibles.min(au_plus)), "{jet} sur {cibles} ennemis, l'un d'eux jeté");
            let objet = frappe(cibles, &[bambou[0], bambou[1], jet]);
            let attendu = perte * f64::from(cibles.min(au_plus - 1));
            assert!((objet / un - attendu).abs() < 0.02, "{jet} sur {cibles} ennemis, un Bambou jeté : {}", objet / un);
        }
        assert!(refuse(&[&[jet]]), "{jet} sans rien porter");
    }
}

/// Sans carte, un objet jeté repousse la cible de sa place. Un ennemi jeté tombe au centre :
/// personne ne bute.
#[test]
fn seul_un_objet_jete_repousse_la_cible() {
    for (jet, cases) in [("propulsion", 1.0), ("cascade", 4.0)] {
        let de_poussee = |tour: &[&str]| {
            let bute = Scenario { poussees_bloquees: true, ..scenario(1, 1) };
            jouer_sous(bute, &[tour]).unwrap_or_else(|e| panic!("{jet} : {e}"))[0].1.last().unwrap() - frappe(1, tour)
        };
        assert_eq!(de_poussee(&["Karcham (un ennemi)", jet]), 0.0, "{jet}");
        assert_eq!(de_poussee(&["bambou", "Karcham (le Bambou)", jet]), 33.0 * cases, "{jet}");
    }
}

/// Ennemis placés, un sort ne jette que celui qu'on lui donne à jeter.
#[test]
fn place_un_jet_ne_touche_que_si_quelqu_un_est_jete() {
    let place = |jets: HashMap<String, EnnemiJete>| {
        let ennemis = vec![Case::new(1, 0), Case::new(3, 0)];
        let pose = Placement {
            lanceur: Case::new(0, 0),
            visee: ennemis[0],
            ennemis,
            visees: HashMap::new(),
            jets,
            arrivees: HashMap::new(),
            a_portee: HashMap::new(),
            poussees: HashMap::new(),
        };
        let sous = Scenario { placement: Some(pose), ..scenario(1, 2) };
        jouer_sous(sous, &[&["Karcham (un ennemi)", "propulsion"]]).unwrap()[0].1[1]
    };
    let jete = EnnemiJete { ennemi: 0, case: Case::new(2, 0), poussees: vec![] };
    let un = frappe(1, &["Karcham (un ennemi)", "propulsion"]);
    assert_eq!(place(HashMap::new()), 0.0);
    // L'autre ennemi est à une case de l'impact.
    assert_eq!(part(place([("propulsion".to_string(), jete)].into()), un), 1.9);
}

/// Une fois l'objet jeté, par n'importe quel sort, le Pandawa a les mains vides : l'ennemi
/// qu'il porte ensuite prend le coup à plein, et reste porté d'un tour à l'autre.
#[test]
fn un_objet_jete_ne_laisse_rien_en_main() {
    let ennemi = "Karcham (un ennemi)";
    let objets = [("ivresse", "le Tonneau de l'Ivresse"), ("bambou", "le Bambou"), ("bambouseraie", "un Petit Bambou")];
    for jet in JETS.into_iter().chain(["Karcham (jeter le Tonneau)"]) {
        let suivant = if jet == "eau_de_vie" { "propulsion" } else { "eau_de_vie" };
        let plein = frappe(1, &[ennemi, suivant]);
        for (pose, objet) in &objets[..if JETS.contains(&jet) { 3 } else { 1 }] {
            let porter = format!("Karcham ({objet})");
            // Sans la Prohibition, le Tonneau rendrait Saoul.
            let tour = ["prohibition", pose, &porter, jet, ennemi, suivant];
            assert_eq!(frappe(1, &tour), plein, "{jet} puis {suivant}, {objet}");
            let deux = jouer(1, &[&tour[..5], &[suivant]]).unwrap_or_else(|e| panic!("{jet}, {objet} : {e}"));
            assert_eq!(deux[1].1, [plein], "{jet}, {objet}");
        }
    }
}

/// La Potion Magique part au jet du Tonneau de l'Ébriété, quel que soit le sort qui le jette,
/// dans le meilleur élément et sans critique : 8 à 10, comptés une fois par ennemi autour.
#[test]
fn le_tonneau_de_l_ebriete_eclate_au_jet() {
    let porter = |sort: &str, objet: &str| format!("{sort} (le Tonneau de l'{objet})");
    // 9 en moyenne, à 950 de caractéristique et de Puissance.
    let potion = (84.0 + 94.0 + 105.0) / 3.0;
    for sort in ["Karcham", "Chamrak"] {
        let jeter = format!("{sort} (jeter le Tonneau)");
        for cibles in [1, 3] {
            let recu = frappe(cibles, &["ebriete", &porter(sort, "Ébriété"), &jeter]);
            assert!((recu - potion * f64::from(cibles)).abs() < 1.0, "{recu}");
        }
        assert_eq!(frappe(1, &["ivresse", &porter(sort, "Ivresse"), &jeter]), 0.0);
    }
    for jet in JETS {
        let sans = frappe(1, &["ivresse", &porter("Karcham", "Ivresse"), jet]);
        let avec = frappe(1, &["ebriete", &porter("Karcham", "Ébriété"), jet]);
        let gagne = avec - sans * 1.05;
        assert!((gagne - potion).abs() < 2.0, "{jet} : {gagne}");
    }
    // Invoquer le Tonneau ne frappe pas.
    assert_eq!(frappe(1, &["ebriete"]), 0.0);

    // Jamais de critique, même quand celui du sort est certain.
    let rs = pandawa();
    let critique = |objet: &str, pose: &str| {
        let mut build = banc(["prohibition", pose, "karcham", "eau_de_vie"].map(String::from).to_vec());
        build.crit_bonus_percent = 100;
        build.profile.flat_crit_damage = 200;
        let tour = ["prohibition", pose, &porter("Karcham", objet), "eau_de_vie"].map(String::from).to_vec();
        let joue = Engine::new(&rs, build, scenario(1, 1)).unwrap().replay(&[tour]).unwrap();
        joue.turns[0].casts[3].damage.as_f64()
    };
    assert_eq!(critique("Ébriété", "ebriete") - critique("Ivresse", "ivresse"), 90.0);
}

/// Autour du Tonneau de l'Ébriété : à plein contre lui, un dixième de moins à deux cases, rien
/// plus loin.
#[test]
fn l_eclat_du_tonneau_perd_avec_la_distance() {
    let tour = ["ebriete", "Karcham (le Tonneau de l'Ébriété)", "Karcham (jeter le Tonneau)"];
    let plein = frappe(1, &tour);
    for (cases, taux) in [(1, 1.0), (2, 0.9), (3, 0.0)] {
        let visee = Case::new(3, 0);
        let pose = Placement {
            lanceur: Case::new(0, 0),
            visee,
            ennemis: vec![Case::new(3 + cases, 0)],
            visees: HashMap::new(),
            jets: HashMap::new(),
            arrivees: HashMap::new(),
            a_portee: HashMap::new(),
            poussees: HashMap::new(),
        };
        let joue = jouer_sous(Scenario { placement: Some(pose), ..scenario(1, 1) }, &[&tour]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(part(joue[0].1[2], plein), taux, "à {cases} cases");
    }
}

/// La table d'un sort qui jette dit l'ennemi jeté : ce que le Pandawa porte n'est pas une
/// charge.
#[test]
fn la_table_d_un_jet_n_a_qu_une_ligne() {
    let rs = pandawa();
    let m = moteur(&rs, JETS.iter().map(|s| s.to_string()).collect(), scenario(1, 1));
    for jet in JETS {
        let table = m.damage_table(jet);
        assert_eq!((table.len(), &table[0].resource), (1, &None), "{jet}");
        let (bas, haut) = table[0].normal;
        let moyenne = (bas + haut) as f64 / 2.0;
        assert!((moyenne - frappe(1, &["Karcham (un ennemi)", jet])).abs() < 1.0, "{jet}");
    }
}
