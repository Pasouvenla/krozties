//! Ce que des sorts rendent ou ajoutent au lanceur sans le dire dans leurs dégâts : des PA
//! remboursés ou à venir, des % qui tiennent à sa position ou à sa vie.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Ennemi};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
    rs
}

/// Sans caractéristique ni critique : un coup vaut son jet.
fn build(deck: &[&str]) -> Build {
    let nu = DamageProfile {
        level: 200,
        elements: [ElementStats { characteristic: 0, flat_damage: 0 }; 5],
        ..Default::default()
    };
    Build {
        name: "banc".into(),
        profile: nu,
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: -100,
        modifiers: vec![],
        deck: deck.iter().map(|s| s.to_string()).collect(),
    }
}

fn scenario(horizon: usize, reach: Reach, declares: &[(&str, u8)]) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: declares.iter().map(|(r, n)| (r.to_string(), *n)).collect(),
        horizon: horizon as u8,
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach,
    }
}

/// Ces tours joués : les PA qui restent et les dégâts de chaque lancer.
fn jouer(rs: &Ruleset, reach: Reach, declares: &[(&str, u8)], tours: &[&[&str]]) -> Vec<(i16, Vec<f64>)> {
    let lancers: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let mut deck = tours.concat();
    deck.sort_unstable();
    deck.dedup();
    let moteur = Engine::new(rs, build(&deck), scenario(tours.len(), reach, declares)).unwrap_or_else(|e| panic!("{e}"));
    let joues = moteur.replay(&lancers).unwrap_or_else(|e| panic!("{e}"));
    joues.turns.iter().map(|t| (t.ap_left, t.casts.iter().map(|c| c.damage.as_f64()).collect())).collect()
}

fn restes(rs: &Ruleset, tours: &[&[&str]]) -> Vec<i16> {
    jouer(rs, Reach::Ranged, &[], tours).into_iter().map(|(pa, _)| pa).collect()
}

/// Le dernier lancer de chaque tour.
fn derniers(rs: &Ruleset, reach: Reach, declares: &[(&str, u8)], tours: &[&[&str]]) -> Vec<f64> {
    jouer(rs, reach, declares, tours).iter().filter_map(|(_, d)| d.last().copied()).collect()
}

/// Le Téléfrag de la Fuite du Temps se fait au tour suivant, et ses deux PA avec lui ; au
/// premier tour, personne n'a de position précédente.
#[test]
fn la_fuite_du_temps_rend_deux_pa_au_tour_suivant() {
    let xelor = regles("xelor", 5);
    assert_eq!(restes(&xelor, &[&["fuite_du_temps"], &[], &["fuite_du_temps"], &[], &[]]), [11, 12, 11, 14, 12]);
    // Relancée à chaque tour, elle les rend à chaque tour.
    assert_eq!(restes(&xelor, &[&[], &["fuite_du_temps"], &["fuite_du_temps"], &[]]), [12, 11, 13, 14]);

    // Ses deux effets à venir s'annoncent en une fois.
    let moteur = Engine::new(&xelor, build(&["fuite_du_temps"]), scenario(3, Reach::Ranged, &[])).unwrap();
    let joues = moteur.replay(&[vec!["fuite_du_temps".into()], vec!["fuite_du_temps".into()], vec![]]).unwrap();
    let dites = |t: usize| joues.turns[t].casts[0].notes.clone();
    assert_eq!([dites(0), dites(1)], [["sans effet différé"], ["retardé d'un tour"]]);
    assert_eq!(joues.turns[2].opening, ["Fuite du Temps arrive à échéance"]);
}

/// Trois PA pour l'Étoupille, un pour le Détonateur, et seulement s'il y a une bombe à faire
/// exploser.
#[test]
fn une_bombe_qui_explose_rend_des_pa() {
    let roublard = regles("roublard", 13);
    assert_eq!(restes(&roublard, &[&["bombe_collante", "etoupille"], &["etoupille"]]), [11, 11]);
    assert_eq!(restes(&roublard, &[&["bombe_collante", "detonateur", "detonateur"]]), [8]);
}

#[test]
fn neutral_se_rembourse() {
    assert_eq!(restes(&regles("eliotrope", 16), &[&["neutral", "neutral"]]), [12]);
}

/// 5 % de dommages en mêlée, pour le tour des Crocs et le suivant.
#[test]
fn les_crocs_du_mulou_renforcent_la_melee() {
    let osa = regles("osamodas", 2);
    let tours: &[&[&str]] =
        &[&["crocs_du_mulou"], &["crocs_du_mulou"], &[], &["crocs_du_mulou"]];
    let de_loin = derniers(&osa, Reach::Ranged, &[], tours);
    assert!(de_loin.iter().all(|d| *d == de_loin[0]), "{de_loin:?}");
    let au_contact = derniers(&osa, Reach::Melee, &[], tours);
    assert_eq!((au_contact[0], au_contact[2]), (de_loin[0], de_loin[0]));
    let gain = au_contact[1] / de_loin[1];
    assert!((1.01..1.06).contains(&gain), "{au_contact:?} contre {de_loin:?}");
}

/// Le lanceur au contact de sa Proie compte pour un allié : 55 à 59 au lieu de 35 à 39.
#[test]
fn la_depouille_frappe_plus_fort_au_contact_de_la_proie() {
    let ouginak = regles("ouginak", 18);
    let tours: &[&[&str]] = &[&["depouille"], &["proie", "depouille"]];
    assert_eq!(derniers(&ouginak, Reach::Ranged, &[], tours), [37.0, 37.0]);
    assert_eq!(derniers(&ouginak, Reach::Melee, &[], tours), [37.0, 57.0]);
    // À une case de portée, elle ne se lance qu'au contact.
    let mut courte = ouginak.clone();
    courte.spells.iter_mut().find(|s| s.id == "depouille").unwrap().range = Some((1, 1));
    assert_eq!(derniers(&courte, Reach::Ranged, &[], tours), [37.0, 57.0]);

    let coup = |case| {
        let ici = Case::new(0, 0);
        let ennemi = Ennemi { case, resistance: Resistance::NONE, present: true };
        let mut c =
            Combat::new(&ouginak, build(&["proie", "depouille"]), scenario(1, Reach::Ranged, &[]), ici, vec![ennemi])
                .unwrap_or_else(|e| panic!("{e}"));
        c.debut_de_tour().unwrap();
        c.lancer("proie", case, &[]).unwrap();
        c.lancer("depouille", case, &[]).unwrap().coups[0].normal
    };
    assert_eq!((coup(Case::new(1, 0)), coup(Case::new(2, 0))), ((55, 59), (35, 39)));
}

/// Les dommages finaux de la Souffrance, au bord de chaque palier.
#[test]
fn la_souffrance_suit_la_vie_restante() {
    let sacrieur = regles("sacrieur", 11);
    let coup = |declares: &[(&str, u8)]| {
        let mut fort = build(&["hostilite"]);
        fort.profile.elements = [ElementStats { characteristic: 9_900, flat_damage: 0 }; 5];
        let moteur = Engine::new(&sacrieur, fort, scenario(1, Reach::Ranged, declares)).unwrap_or_else(|e| panic!("{e}"));
        moteur.replay(&[vec!["hostilite".to_string()]]).unwrap().total.as_f64()
    };
    let plein = coup(&[]);
    let paliers = [(100, 0), (99, 1), (90, 1), (89, 3), (80, 3), (79, 5), (70, 5), (69, 9), (60, 9), (59, 14), (50, 14)]
        .into_iter()
        .chain([(49, 19), (40, 19), (39, 23), (30, 23), (29, 26), (20, 26), (19, 28), (10, 28), (9, 30), (1, 30)]);
    for (vie, finaux) in paliers {
        let rapport = coup(&[("vie_restante", vie)]) / plein;
        let attendu = 1.0 + f64::from(finaux) / 100.0;
        assert!((rapport - attendu).abs() < 0.001, "à {vie} % de vie : {rapport} au lieu de {attendu}");
    }
}
