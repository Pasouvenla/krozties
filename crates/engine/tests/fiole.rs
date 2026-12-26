//! La Fiole de l'Eniripsa : ce qui la remplit, ce qu'elle rend, quand elle explose, et la
//! potion qu'elle donne une fois bue.

use dofus_damage::{DamageProfile, Element, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

const POSER: &str = "mot_alchimique";
const BOIRE: &str = "Mot Alchimique (boire la Fiole)";

fn eniripsa() -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/eniripsa.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-7.json")).unwrap());
    rs
}

/// Un lancer joué.
#[derive(Debug)]
struct Lancer {
    pa: i16,
    /// Ses dégâts, sans ceux de la Fiole.
    seul: i64,
    /// Ceux de l'explosion.
    fiole: i64,
}

/// Ce qui change d'un essai à l'autre.
struct Banc {
    ennemis: u8,
    /// Toujours critique, et 50 % de dommages aux sorts. Jamais et aucun sinon.
    bonus: bool,
    depart: Vec<(String, u8)>,
}

const BANC: Banc = Banc { ennemis: 1, bonus: false, depart: Vec::new() };

/// À 20 PA. Terre, Feu, Eau et Air à 0, 100, 200 et 300 : l'explosion y vaut 20, 40, 60 et 80.
fn moteur(rs: &Ruleset, banc: Banc, deck: Vec<String>, tours: usize) -> Engine {
    let mut elements = [ElementStats { characteristic: 0, flat_damage: 0 }; 5];
    for (element, valeur) in [(Element::Fire, 100), (Element::Water, 200), (Element::Air, 300)] {
        elements[element as usize].characteristic = valeur;
    }
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile { level: 200, elements, percent_spell: if banc.bonus { 50 } else { 0 }, ..Default::default() },
        base_ap: 20,
        base_mp: 3,
        crit_bonus_percent: if banc.bonus { 100 } else { -100 },
        modifiers: vec![],
        deck,
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: banc.depart,
        horizon: tours as u8,
        targets: banc.ennemis,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(rs, build, scenario).unwrap_or_else(|e| panic!("{e}"))
}

fn l_explosion(c: &Cast) -> i64 {
    c.procs.iter().filter(|(sort, _)| sort == POSER).map(|(_, d)| d.round()).sum()
}

fn jouer(banc: Banc, tours: &[&[&str]]) -> Result<Vec<Vec<Lancer>>, String> {
    let rs = eniripsa();
    let lancers: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let sort = |nom: &String| {
        let vus = |s: &&dofus_ruleset::SpellDef| s.id == *nom || s.alternatives().iter().any(|a| a.name.fr == *nom);
        rs.spells.iter().find(vus).unwrap_or_else(|| panic!("aucun sort {nom}")).id.clone()
    };
    let mut deck: Vec<String> = lancers.concat().iter().map(sort).collect();
    deck.sort();
    deck.dedup();
    let joues = moteur(&rs, banc, deck, tours.len()).replay(&lancers)?;
    let lancer = |c: &Cast| {
        let fiole = l_explosion(c);
        Lancer { pa: c.ap_left, seul: c.damage.round() - fiole, fiole }
    };
    Ok(joues.turns.iter().map(|t| t.casts.iter().map(lancer).collect()).collect())
}

/// Le premier tour seul.
fn tour(lancers: &[&str]) -> Vec<Lancer> {
    jouer(BANC, &[lancers]).unwrap_or_else(|e| panic!("{e}")).remove(0)
}

fn explosions(lancers: &[&str]) -> Vec<i64> {
    tour(lancers).iter().map(|l| l.fiole).collect()
}

/// Deux fois le même élément la font exploser dans cet élément, une seule fois : elle est
/// détruite. Un autre élément remplace le premier.
#[test]
fn deux_fois_le_meme_element_la_font_exploser() {
    for (premier, second, degats) in [
        ("cri_de_guerre", "mot_furieux", 20),
        ("mot_tapageur", "mot_turbulent", 40),
        ("lamentations", "mot_defendu", 60),
        ("mot_fleuri", "bosquet_enchante", 80),
    ] {
        assert_eq!(explosions(&[POSER, premier, second]), [0, 0, degats], "{premier}, {second}");
        assert_eq!(explosions(&[premier, second]), [0, 0], "sans Fiole : {premier}, {second}");
    }
    assert_eq!(explosions(&[POSER, "mot_tapageur", "cri_de_guerre", "mot_tapageur"]), [0; 4]);
    assert_eq!(explosions(&[POSER, "mot_tapageur", "mot_tapageur", "mot_turbulent"]), [0, 0, 40, 0]);
    // Reposée, elle repart vide.
    let deux = [POSER, "mot_tapageur", "mot_tapageur", POSER, "mot_turbulent"];
    assert_eq!(explosions(&deux), [0, 0, 40, 0, 0]);
    // Tant qu'elle est là, une autre ne se pose pas.
    assert!(jouer(BANC, &[&[POSER, POSER]]).is_err());
    // Son contenu passe d'un tour à l'autre.
    let tours = jouer(BANC, &[&[POSER, "mot_tapageur"], &["mot_tapageur"]]).unwrap();
    assert_eq!(tours[1][0].fiole, 40);
    // Et elle atteint chaque ennemi.
    assert_eq!(jouer(Banc { ennemis: 3, ..BANC }, &[&[POSER, "mot_tapageur", "mot_tapageur"]]).unwrap()[0][2].fiole, 120);
}

/// Ni la potion bue, ni le critique, ni les % de dommages ne montent l'explosion.
#[test]
fn l_explosion_part_des_caracteristiques_au_repos() {
    assert_eq!(explosions(&[POSER, "mot_tapageur", BOIRE, "mot_tapageur", "mot_turbulent"]), [0, 0, 0, 0, 40]);
    let lancers = [POSER, "mot_tapageur", "mot_turbulent"].map(String::from).to_vec();
    let rs = eniripsa();
    let joues = moteur(&rs, Banc { bonus: true, ..BANC }, lancers.clone(), 1).replay(&[lancers]).unwrap();
    assert_eq!(l_explosion(&joues.turns[0].casts[2]), 40);
}

/// Un PA au premier remplissage du tour, quel que soit le sort, et rien sans la Fiole.
#[test]
fn le_premier_remplissage_du_tour_rend_un_pa() {
    let restes = |l: &[Lancer]| l.iter().map(|l| l.pa).collect::<Vec<_>>();
    let tours = jouer(BANC, &[&[POSER, "mot_tapageur", "cri_de_guerre"], &["cri_de_guerre", "mot_tapageur"]]).unwrap();
    assert_eq!(restes(&tours[0]), [18, 16, 12]);
    assert_eq!(restes(&tours[1]), [17, 14]);
    assert_eq!(restes(&tour(&["mot_tapageur", "cri_de_guerre"])), [17, 13]);
}

/// Chaque sort qui remplit la Fiole y verse l'élément dans lequel il frappe, quoi qu'elle
/// contienne d'autre, à moins qu'il la boive aussitôt. Déjà pleine de cet élément, elle explose.
#[test]
fn un_sort_remplit_la_fiole_de_son_element() {
    let rs = eniripsa();
    let mut vus = 0;
    for s in rs.spells.iter().filter(|s| s.id != POSER) {
        let (premier, second, autre, contenu) = match s.lines.first().and_then(|l| l.element) {
            Some(Element::Earth) => ("cri_de_guerre", "mot_furieux", "mot_tapageur", 1),
            Some(Element::Fire) => ("mot_tapageur", "mot_turbulent", "cri_de_guerre", 2),
            Some(Element::Water) => ("lamentations", "mot_defendu", "cri_de_guerre", 3),
            Some(Element::Air) => ("mot_fleuri", "bosquet_enchante", "cri_de_guerre", 4),
            _ => continue,
        };
        let premier = if s.id == premier { second } else { premier };
        for facon in s.alternatives() {
            let touche = |quoi: &str| facon.effects.iter().any(|e| e.resources().iter().any(|r| r.starts_with(quoi)));
            if !touche("fiole_pleine") {
                continue;
            }
            let nom = if s.modes.is_empty() { s.id.as_str() } else { facon.name.fr.as_str() };
            // Peint au tour d'avant : le Pinceau Tribal ne se propage que d'une cible peinte.
            let tour = |lancers: &[&str]| jouer(BANC, &[&["pinceau_tribal"], lancers]).map(|mut t| t.remove(1));
            let (boit, degats) = (touche("potion_"), 20 * contenu as i64);
            let vide = tour(&[POSER, nom, premier]).unwrap();
            assert_eq!(vide[1].pa, 20 - 2 - s.ap_cost.base as i16 + 1, "{nom}");
            assert_eq!(vide[2].fiole, if boit { 0 } else { degats }, "{nom}");
            // Détruite, elle laisse la place d'en poser une autre.
            assert_eq!(tour(&[POSER, premier, nom, POSER]).unwrap()[2].fiole, degats, "{nom}");
            if boit {
                assert!(tour(&[POSER, autre, nom, BOIRE]).is_err(), "{nom} : la Fiole est vide");
            } else {
                assert_eq!(tour(&[POSER, autre, nom, premier]).unwrap()[3].fiole, degats, "{nom}");
            }
            // Vidée par le joueur, elle a oublié ce qu'elle contenait.
            let depart = vec![(POSER.into(), 1), ("fiole_contenu".into(), contenu)];
            let tours = jouer(Banc { depart, ..BANC }, &[&["pinceau_tribal"], &[nom]]).unwrap();
            assert_eq!(tours[1][0].fiole, 0, "{nom}");
            vus += 1;
        }
    }
    assert_eq!(vus, 25);
}

/// La potion bue vaut pour ce tour et les deux suivants, dans l'élément de la Fiole seulement.
/// Une seconde n'ajoute rien à la première.
#[test]
fn la_potion_dure_trois_tours() {
    let frappes = ["juron", "vacarme", "cryotherapie", "murmure"];
    let nus: Vec<f64> = tour(&frappes).iter().map(|l| l.seul as f64).collect();
    // 0, 100, 200 et 300 dans l'élément, puis 150 de plus.
    let rapports = [2.5, 1.75, 1.5, 1.375];
    for (debut, i) in [
        (&["cri_de_guerre", BOIRE, "mot_furieux", BOIRE][..], 0),
        (&["mot_tapageur", BOIRE, "mot_turbulent", BOIRE], 1),
        (&["lamentations", BOIRE, "mot_defendu", BOIRE], 2),
        (&["mot_fleuri", BOIRE, "bosquet_enchante", BOIRE], 3),
        (&["Cri Assourdissant (sur la Fiole)"], 1),
        (&["Sanglots (sur la Fiole)"], 2),
        (&["Mot Espiègle (sur la Fiole)"], 3),
        (&["Mot Malicieux (sur la Fiole)"], 3),
    ] {
        let premier = [&[POSER], debut, &frappes[i..=i]].concat();
        let tours = jouer(BANC, &[&premier, &frappes, &frappes, &frappes]).unwrap_or_else(|e| panic!("{e}"));
        let monte = |l: &Lancer, k: usize, attendu: f64| (l.seul as f64 - nus[k] * attendu).abs() < 2.0;
        assert!(monte(tours[0].last().unwrap(), i, rapports[i]), "{debut:?} : {:?} contre {nus:?}", tours[0]);
        for (t, tour) in tours.iter().enumerate().skip(1) {
            for (k, l) in tour.iter().enumerate() {
                let attendu = if k == i && t < 3 { rapports[i] } else { 1.0 };
                assert!(monte(l, k, attendu), "{debut:?}, tour {} : {tour:?} contre {nus:?}", t + 1);
            }
        }
    }
}

/// Bue, la Fiole reste là, vide, et rend le lancer : trois lancers de Mot Alchimique dans le
/// tour là où il en a deux.
#[test]
fn bue_la_fiole_se_vide_et_rend_le_lancer() {
    let deux_fois = [POSER, "mot_tapageur", BOIRE, "mot_tapageur", BOIRE];
    assert_eq!(explosions(&deux_fois), [0; 5]);
    assert!(jouer(BANC, &[&[POSER, "mot_tapageur", BOIRE, BOIRE]]).is_err(), "une Fiole vide ne se boit pas");
    // Il faut encore un lancer du tour pour la boire.
    let epuise = [POSER, "mot_tapageur", "mot_tapageur", POSER, "mot_turbulent", BOIRE];
    assert!(jouer(BANC, &[&epuise[..5]]).is_ok() && jouer(BANC, &[&epuise]).is_err());
}

/// Un sort d'une case lancé sur la Fiole la remplit sans frapper personne ; certains la boivent
/// du même coup.
#[test]
fn un_sort_d_une_case_se_lance_sur_la_fiole() {
    let remplit = tour(&[POSER, "Vacarme (sur la Fiole)", "mot_tapageur"]);
    assert_eq!((remplit[1].pa, remplit[1].seul, remplit[1].fiole), (16, 0, 0));
    assert_eq!(remplit[2].fiole, 40);
    assert!(jouer(BANC, &[&["Vacarme (sur la Fiole)"]]).is_err(), "aucune Fiole");

    let nu = tour(&["cryotherapie"])[0].seul as f64;
    let boit = tour(&[POSER, "Sanglots (sur la Fiole)", "cryotherapie", "lamentations"]);
    assert_eq!((boit[1].seul, boit[1].fiole, boit[3].fiole), (0, 0, 0));
    // 200 en Eau, puis 350 : quatre fois et demie la base au lieu de trois.
    assert!((boit[2].seul as f64 / nu - 1.5).abs() < 0.03, "{boit:?} contre {nu}");
    assert!(jouer(BANC, &[&[POSER, "Sanglots (sur la Fiole)", BOIRE]]).is_err(), "déjà bue");
    // Déjà pleine d'Eau, elle explose et ne donne rien.
    let explose = tour(&[POSER, "lamentations", "Sanglots (sur la Fiole)", "cryotherapie"]);
    assert_eq!(explose[2].fiole, 60);
    assert_eq!(explose[3].seul as f64, nu);
}

/// Ce que le compagnon montre de la Fiole : posée, pleine, ou rien quand elle n'est pas là.
#[test]
fn les_compteurs_suivent_la_fiole() {
    let rs = eniripsa();
    let moteur = moteur(&rs, BANC, vec![POSER.into(), "mot_tapageur".into()], 1);
    for (lancers, fiole, pleine) in [
        (&["mot_tapageur"][..], 0, 0),
        (&[POSER], 1, 0),
        (&[POSER, "mot_tapageur"], 1, 1),
        (&[POSER, "mot_tapageur", BOIRE], 1, 0),
        (&[POSER, "mot_tapageur", "mot_tapageur"], 0, 0),
    ] {
        let lancers: Vec<String> = lancers.iter().map(|s| s.to_string()).collect();
        let compteurs = moteur.compteurs_a_la_reprise(&[], &lancers).unwrap();
        let valeur = |id: &str| compteurs.iter().find(|(c, _)| c == id).map(|(_, v)| *v);
        assert_eq!((valeur(POSER), valeur("fiole_pleine")), (Some(fiole), Some(pleine)), "{lancers:?}");
    }
}

/// Le joueur dit que sa Fiole est vide, ou détruite : la suite repart d'une Fiole sans élément,
/// ou de rien.
#[test]
fn la_suite_repart_de_la_fiole_que_le_joueur_corrige() {
    let rs = eniripsa();
    let moteur = moteur(&rs, BANC, vec![POSER.into(), "mot_tapageur".into()], 2);
    let passe = [vec![POSER.to_string(), "mot_tapageur".to_string()]];
    let suite = |corrections: &[(&str, u8)]| -> Vec<(String, i64)> {
        let corrections: Vec<_> = corrections.iter().map(|(id, v)| (id.to_string(), *v)).collect();
        let suite = moteur.reprendre(&passe, &[], 0, &corrections).unwrap();
        suite.turns[1].casts.iter().map(|c| (c.spell.clone(), l_explosion(c))).collect()
    };
    let de = |s: &str, d| (s.to_string(), d);
    let (poser, tapageur) = ("Mot Alchimique (poser la Fiole)", "Mot Tapageur");
    // Pleine, elle se boit ; vide, elle n'explose qu'au second remplissage.
    assert_eq!(suite(&[])[0], de(BOIRE, 0));
    assert_eq!(suite(&[("fiole_pleine", 0)]), [de(tapageur, 0), de(tapageur, 40)]);
    // Détruite, elle se repose, et ne garde rien de la première.
    for detruite in [&[("mot_alchimique", 0)][..], &[("mot_alchimique", 0), ("fiole_pleine", 0)]] {
        assert_eq!(suite(detruite), [de(poser, 0), de(tapageur, 0), de(tapageur, 40)]);
    }
}
