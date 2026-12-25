//! Les frappes qui partent de la cible, ou d'où le lanceur arrive, et qui prennent les
//! autres ennemis.

use dofus_damage::{Damage, DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, AreaDef, Autour, Ruleset};

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let fiche = Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
    rs.merge_snapshot(&fiche);
    rs
}

/// Un build qui ne critique jamais : deux frappes de même fourchette valent autant.
fn build(sort: &str, pa: u8) -> Build {
    Build {
        name: sort.into(),
        profile: DamageProfile {
            power: 200,
            elements: [ElementStats { characteristic: 600, flat_damage: 50 }; 5],
            ..Default::default()
        },
        base_ap: pa,
        base_mp: 3,
        crit_bonus_percent: -200,
        modifiers: vec![],
        deck: vec![sort.to_string()],
    }
}

fn declares(cibles: u8, etalement: u8) -> Scenario {
    Scenario {
        poussees_bloquees: false,
        horizon: 2,
        etalement,
        placement: None,
        pm_depenses: 0,
        etats_declares: vec![],
        targets: cibles,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    }
}

/// Le lanceur à six cases de l'origine, qu'il vise.
fn pose(ennemis: &[(i16, i16)]) -> Placement {
    Placement {
        lanceur: Case::new(-6, 0),
        visee: Case::new(0, 0),
        ennemis: ennemis.iter().map(|&(x, y)| Case::new(x, y)).collect(),
        visees: Default::default(),
        jets: Default::default(),
        arrivees: Default::default(),
        a_portee: Default::default(),
        poussees: Default::default(),
    }
}

fn places(placement: Placement) -> Scenario {
    Scenario { targets: placement.ennemis.len() as u8, placement: Some(placement), ..declares(1, 0) }
}

/// Ce que le sort inflige : ses lancers du premier tour, puis l'ouverture du second, en
/// frappes entières d'un ennemi seul.
fn frappes(rs: &Ruleset, sort: &str, pa: u8, sc: Scenario) -> (f64, f64) {
    let moteur = |sc| Engine::new(rs, build(sort, pa), sc).unwrap_or_else(|e| panic!("{e}"));
    let (bas, haut) = moteur(declares(1, 0)).damage_table(sort)[0].normal;
    let une = (bas + haut) as f64 / 2.0;
    let tours = moteur(sc).solve().turns;
    let lancers: f64 = tours[0].casts.iter().map(|c| c.damage.as_f64()).sum();
    (lancers / une, tours[1].opening_damage.as_f64() / une)
}

/// Vrai à un arrondi près par frappe.
fn a_peu_pres(vu: (f64, f64), attendu: (f64, f64)) {
    let proche = |a: f64, b: f64| (a - b).abs() < 0.05;
    assert!(proche(vu.0, attendu.0) && proche(vu.1, attendu.1), "{vu:?} contre {attendu:?}");
}

/// La Flèche Détonante éclate sur les autres ennemis, une fois par ennemi qui la porte.
#[test]
fn l_eclat_epargne_celui_qui_le_porte() {
    let rs = regles("cra", 9);
    // Trois lancers à 6 PA, deux au plus par cible.
    a_peu_pres(frappes(&rs, "fleche_detonante", 6, declares(1, 0)), (2.0, 0.0));
    a_peu_pres(frappes(&rs, "fleche_detonante", 6, declares(2, 0)), (3.0, 2.0));
    a_peu_pres(frappes(&rs, "fleche_detonante", 6, declares(3, 0)), (3.0, 6.0));
    a_peu_pres(frappes(&rs, "fleche_detonante", 6, declares(4, 0)), (3.0, 9.0));
    // Les autres à deux et quatre cases : 90 % puis 70 %.
    a_peu_pres(frappes(&rs, "fleche_detonante", 6, declares(3, 2)), (3.0, 3.0 * 1.6));
    // Contre un ennemi seul, la recherche ne suit pas l'état : chaque tour n'a qu'une issue.
    let moteur = Engine::new(&rs, build("fleche_detonante", 6), declares(1, 0)).unwrap();
    moteur.solve();
    assert_eq!(moteur.stats().outcomes, moteur.stats().turn_searches);
}

/// La Sentence frappe plus fort autour de la cible que sur elle, et jamais elle.
#[test]
fn la_sentence_ne_frappe_sa_cible_qu_au_lancer() {
    let rs = regles("iop", 8);
    let ouverture = |cibles, etalement| frappes(&rs, "sentence", 6, declares(cibles, etalement)).1;
    assert_eq!(ouverture(1, 0), 0.0);
    let un_eclat = ouverture(2, 0) / 2.0;
    assert!(un_eclat > 1.5, "26-30 contre 13-16 au lancer : {un_eclat}");
    assert!((ouverture(3, 0) / un_eclat - 6.0).abs() < 0.05);
    // Trois porteurs, les autres à deux et quatre cases : 90 % puis 70 %.
    assert!((ouverture(3, 2) / un_eclat - 3.0 * 1.6).abs() < 0.05);
}

/// La Cryothérapie frappe aussi celui qui la perd.
#[test]
fn l_eclat_de_la_cryotherapie_prend_son_porteur() {
    let rs = regles("eniripsa", 7);
    a_peu_pres(frappes(&rs, "cryotherapie", 6, declares(1, 0)), (1.0, 1.0));
    a_peu_pres(frappes(&rs, "cryotherapie", 6, declares(2, 0)), (2.0, 4.0));
    a_peu_pres(frappes(&rs, "cryotherapie", 6, places(pose(&[(0, 0), (1, 0), (0, 2)]))), (2.0, 2.7 + 1.9));
}

/// Sur le plateau, chaque porteur éclate d'où il se tient, le mieux entouré d'abord, parmi
/// ceux à qui le sort arrive.
#[test]
fn chaque_porteur_eclate_ou_il_se_tient() {
    let rs = regles("cra", 9);
    // De l'origine, l'un est à une case et l'autre à deux ; entre eux, trois.
    let ennemis = [(0, 2), (1, 0), (0, 0)];
    let eclats = |pa, a_portee: &[(i16, i16)]| {
        let mut placement = pose(&ennemis);
        if !a_portee.is_empty() {
            let cases = a_portee.iter().map(|&(x, y)| Case::new(x, y)).collect();
            placement.a_portee.insert("fleche_detonante".into(), cases);
            placement.a_portee.insert("un_autre_sort".into(), vec![]);
        }
        frappes(&rs, "fleche_detonante", pa, places(placement)).1
    };
    let tous = &[];
    let deux = &[(0, 2), (1, 0)];
    for (pa, a_portee, attendu) in [
        (2, tous.as_slice(), 1.9),
        (4, tous, 2.9),
        (6, tous, 3.8),
        (2, deux, 1.0),
        (4, deux, 1.9),
        (6, deux, 1.9),
    ] {
        let vu = eclats(pa, a_portee);
        assert!((vu - attendu).abs() < 0.05, "{pa} PA, {a_portee:?} : {vu} contre {attendu}");
    }
}

/// L'Épidémie passe à toute la zone sans rien perdre, et chacun ne la prend qu'une fois.
#[test]
fn chacun_ne_prend_l_epidemie_qu_une_fois() {
    let rs = regles("sram", 4);
    let lancers = |pa, sc| frappes(&rs, "epidemie", pa, sc).0;
    for (cibles, etalement) in [(1, 0), (2, 0), (4, 0), (3, 2)] {
        for pa in [4, 8] {
            let vu = lancers(pa, declares(cibles, etalement));
            assert!((vu - f64::from(cibles)).abs() < 0.01, "{cibles} cibles, {pa} PA : {vu}");
        }
    }
    // Treize cases, le premier compris.
    assert!((lancers(4, declares(20, 0)) - 13.0).abs() < 0.01);
    let seuls = [(0, 0), (6, 0)];
    let deux_et_un = [(0, 0), (0, 2), (6, 0)];
    for (ennemis, pa, attendu) in
        [(seuls.as_slice(), 4, 1.0), (&seuls, 8, 2.0), (&deux_et_un, 4, 2.0), (&deux_et_un, 8, 3.0)]
    {
        let vu = lancers(pa, places(pose(ennemis)));
        assert!((vu - attendu).abs() < 0.01, "{ennemis:?}, {pa} PA : {vu} contre {attendu}");
    }
}

/// Ce que le Coupe-gorge ajoute aux dommages subis reste à son porteur : les ennemis que
/// l'Épidémie gagne n'en prennent rien.
#[test]
fn une_vulnerabilite_ne_suit_pas_l_epidemie() {
    let rs = regles("sram", 4);
    let epidemie = |cibles, avant: &[&str]| {
        let deck = ["coupe_gorge", "epidemie"].map(String::from).to_vec();
        let moteur = Engine::new(&rs, Build { deck, ..build("epidemie", 12) }, declares(cibles, 0)).unwrap();
        let tour: Vec<String> = avant.iter().chain(&["epidemie"]).map(|s| s.to_string()).collect();
        moteur.replay(&[tour]).unwrap().turns[0].casts.last().unwrap().damage.as_f64()
    };
    let (seule, frappee) = (epidemie(1, &[]), epidemie(1, &["coupe_gorge"]));
    assert!((frappee / seule - 1.1).abs() < 0.01, "{frappee} contre {seule}");
    for cibles in 2..=4 {
        let autres = f64::from(cibles - 1) * seule;
        assert_eq!(epidemie(cibles, &["coupe_gorge"]), frappee + autres, "{cibles} ennemis");
    }
}

/// Le Pendule frappe sa cible, puis les autres autour de la case où il téléporte le
/// lanceur ; l'ennemi qui s'y tenait a pris la place du lanceur.
#[test]
fn le_pendule_frappe_ou_il_arrive() {
    let rs = regles("xelor", 5);
    let au_tour_deux = |distance: i16, ennemis: &[(i16, i16)]| {
        let mut placement = pose(ennemis);
        placement.lanceur = Case::new(-distance, 0);
        placement.arrivees.insert("pendule".into(), Case::new(distance, 0));
        placement.arrivees.insert("un_autre_sort".into(), Case::new(-9, 0));
        // Il ne part qu'au deuxième tour.
        let moteur = Engine::new(&rs, build("pendule", 4), places(placement)).unwrap();
        let (bas, haut) = moteur.damage_table("pendule")[0].normal;
        moteur.solve().turns[1].casts[0].damage.as_f64() * 2.0 / (bas + haut) as f64
    };
    for (distance, ennemis, attendu) in [
        (2, &[(0, 0)][..], 1.0),
        // À une case de l'arrivée, puis à deux, puis près du départ.
        (2, &[(0, 0), (2, 1)], 2.0),
        (2, &[(0, 0), (4, 0)], 1.9),
        (2, &[(0, 0), (-3, 0)], 1.0),
        // Sur la case d'arrivée : renvoyé au départ, à quatre cases de là, puis à deux.
        (2, &[(0, 0), (2, 0)], 1.0),
        (1, &[(0, 0), (1, 0)], 1.9),
    ] {
        let vu = au_tour_deux(distance, ennemis);
        assert!((vu - attendu).abs() < 0.01, "{distance} {ennemis:?} : {vu} contre {attendu}");
    }
}

/// La Réfraction prend le Téléfrag de sa cible et le donne aux autres : il en faut un neuf
/// pour la relancer sur elle.
#[test]
fn ce_qui_va_aux_autres_ne_revient_pas_a_la_cible() {
    let rs = regles("xelor", 5);
    let mut build = build("pendule", 8);
    build.deck.push("refraction".into());
    let sorts = |cibles| -> Vec<String> {
        let moteur = Engine::new(&rs, build.clone(), declares(cibles, 0)).unwrap();
        moteur.solve().turns[1].casts.iter().map(|c| c.id.clone()).collect()
    };
    assert_eq!(sorts(1), ["pendule", "refraction"]);
    assert_eq!(sorts(3).iter().filter(|s| *s == "refraction").count(), 1);
}

/// Un état posé une fois n'éclate qu'une fois.
#[test]
fn un_eclat_par_pose() {
    for (classe, breed, sort) in [("cra", 9, "fleche_detonante"), ("iop", 8, "sentence"), ("eniripsa", 7, "cryotherapie")] {
        let sc = Scenario { horizon: 3, ..declares(2, 0) };
        let moteur = Engine::new(&regles(classe, breed), build(sort, 4), sc).unwrap();
        let s = moteur.replay(&[vec![sort.into()], vec![], vec![]]).unwrap();
        let ouvertures: Vec<bool> = s.turns.iter().map(|t| t.opening_damage > Damage::ZERO).collect();
        assert_eq!(ouvertures, [false, true, false], "{sort}");
    }
}

/// Saoul, l'Éviction prend aussi ceux qui entourent sa cible.
#[test]
fn l_eviction_s_etend_sous_saoul() {
    let rs = regles("pandawa", 12);
    let mut build = build("eviction", 12);
    build.deck.push("picole".into());
    let degats = |cibles, tour: &[&str]| {
        let moteur = Engine::new(&rs, build.clone(), declares(cibles, 0)).unwrap();
        let s = moteur.replay(&[tour.iter().map(|s| s.to_string()).collect(), vec![]]).unwrap();
        s.turns[0].casts.last().unwrap().damage.as_f64()
    };
    let une = degats(1, &["eviction"]);
    for (cibles, tour, frappes) in [(3, &["eviction"][..], 1.0), (1, &["picole", "eviction"], 1.0), (3, &["picole", "eviction"], 3.0)] {
        assert!((degats(cibles, tour) / une - frappes).abs() < 0.01, "{tour:?} sur {cibles}");
    }
}

/// Celui dont part une frappe ne la prend pas, même au centre d'une zone pleine.
#[test]
fn une_frappe_autour_epargne_celui_dont_elle_part() {
    let pleine =
        AreaDef { shape: 'C', size: Some(2), size2: 0, max_targets: None, falloff_percent: 0, falloff_steps: 0 };
    let ennemis = [Case::new(0, 0), Case::new(1, 0)];
    let depart = Depart { lanceur: Case::new(-3, 0), visee: ennemis[0], arrivee: None };
    let touches = |autour| touches_autour(autour, &pleine, depart, &ennemis, |_| false).unwrap();
    assert_eq!(touches(Autour::Cible), [(1, 100)]);
    assert_eq!(touches(Autour::CaseVisee), [(0, 100), (1, 100)]);
}

/// La fourchette d'un sort dit ce que prend sa cible ; celle des autres se lit à part.
#[test]
fn la_table_d_un_sort_dit_sa_cible() {
    let rs = regles("xelor", 5);
    let moteur = Engine::new(&rs, build("pendule", 4), declares(3, 0)).unwrap();
    let table = moteur.damage_table("pendule");
    assert_eq!(table.len(), 1);
    assert_eq!(moteur.damage_around("pendule"), Some((table[0].normal, table[0].critical)));
    let rs = regles("cra", 9);
    let moteur = Engine::new(&rs, build("fleche_detonante", 4), declares(3, 0)).unwrap();
    assert_eq!(moteur.damage_around("fleche_detonante"), None);
}
