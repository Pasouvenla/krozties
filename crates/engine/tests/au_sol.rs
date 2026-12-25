//! Ce qu'un sort laisse au sol en combat : un glyphe garde sa case et prend qui s'y tient,
//! un poison posé en zone reste à chacun.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Coup, Ennemi};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

const LANCEUR: Case = Case::new(-6, 0);

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let snap = Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
    rs.merge_snapshot(&snap);
    rs
}

/// Le combat au premier tour, chacun à sa place.
fn combat<'r>(rs: &'r Ruleset, deck: &[&str], ennemis: &[(i16, i16)]) -> Combat<'r> {
    let element = ElementStats { characteristic: 400, flat_damage: 20 };
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile { level: 200, elements: [element; 5], ..Default::default() },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: deck.iter().map(|d| d.to_string()).collect(),
    };
    let scenario = Scenario {
        poussees_bloquees: false,
        horizon: 5,
        etalement: 0,
        placement: None,
        pm_depenses: 0,
        etats_declares: vec![],
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: true,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    let ennemi = |&(x, y): &(i16, i16)| Ennemi { case: Case::new(x, y), resistance: Resistance::NONE, present: true };
    let mut c = Combat::new(rs, build, scenario, LANCEUR, ennemis.iter().map(ennemi).collect()).unwrap();
    c.debut_de_tour().unwrap();
    c
}

fn tour_suivant(c: &mut Combat) -> Vec<Coup> {
    c.fin_de_tour().unwrap();
    c.debut_de_tour().unwrap()
}

fn lancer(c: &mut Combat, sort: &str, (x, y): (i16, i16)) -> Vec<Coup> {
    c.lancer(sort, Case::new(x, y), &[]).unwrap_or_else(|r| panic!("{sort} en ({x}, {y}) : {r:?}")).coups
}

/// Les ennemis frappés, dans leur ordre.
fn frappes(coups: &[Coup]) -> Vec<usize> {
    let mut qui: Vec<usize> = coups.iter().map(|c| c.ennemi).collect();
    qui.sort_unstable();
    qui
}

/// Posé sur une case vide entre deux ennemis, un glyphe de début de tour les prend deux
/// fois, et laisse celui qui n'y est pas.
#[test]
fn un_glyphe_pose_sur_une_case_vide_prend_ceux_qui_s_y_tiennent() {
    let rs = regles("feca", 1);
    for (sort, dedans) in [("terre_brulee", (2, 2)), ("terre_battue", (2, 1)), ("vallee", (0, 3)), ("prairie", (2, 0))] {
        let mut c = combat(&rs, &[sort], &[(1, 0), dedans, (5, 0)]);
        assert!(lancer(&mut c, sort, (0, 0)).is_empty(), "{sort} frappe en se posant");
        let premier = tour_suivant(&mut c);
        assert_eq!(frappes(&premier), [0, 1], "{sort}");
        assert!(premier.iter().all(|c| c.source == sort && c.degats == premier[0].degats), "{sort} : {premier:?}");
        assert_eq!(tour_suivant(&mut c), premier, "{sort}, second tour");
        assert!(tour_suivant(&mut c).is_empty(), "{sort} frappe une fois de trop");
    }
}

/// Il ne suit pas l'ennemi sur qui il est posé : qui en sort n'est plus pris, qui y entre
/// l'est.
#[test]
fn un_glyphe_ne_suit_personne() {
    let rs = regles("feca", 1);
    let mut c = combat(&rs, &["terre_brulee"], &[(0, 0), (5, 0)]);
    lancer(&mut c, "terre_brulee", (0, 0));
    c.placer(0, Case::new(6, 0));
    c.placer(1, Case::new(-2, 2));
    assert_eq!(frappes(&tour_suivant(&mut c)), [1]);
    c.placer(1, Case::new(3, 0));
    assert!(tour_suivant(&mut c).is_empty());
}

/// Le glyphe de fin de tour de la Défiance frappe une fois, dans ses quatre éléments, qui se
/// tient sur sa croix.
#[test]
fn la_defiance_frappe_une_fois() {
    let rs = regles("feca", 1);
    let mut c = combat(&rs, &["defiance"], &[(1, 0), (1, 1)]);
    lancer(&mut c, "defiance", (0, 0));
    assert_eq!(frappes(&tour_suivant(&mut c)), [0]);
    assert!(tour_suivant(&mut c).is_empty());
}

/// La Transhumance déclenche les glyphes qui couvrent la case qu'elle vise, une fois chacun,
/// et laisse les autres.
#[test]
fn la_transhumance_ne_declenche_que_les_glyphes_de_sa_case() {
    let rs = regles("feca", 1);
    let deck = ["terre_brulee", "paturage", "defiance", "transhumance"];
    let ennemis = [(1, 0), (5, 5)];
    let mut c = combat(&rs, &deck, &ennemis);
    lancer(&mut c, "terre_brulee", (0, 0));
    let au_tour_suivant = tour_suivant(&mut c);
    // La Prairie-aura en (5, 4) ne couvre pas la case visée.
    lancer(&mut c, "paturage", (5, 4));
    let declenche = lancer(&mut c, "transhumance", (-1, 0));
    assert_eq!(frappes(&declenche), [0]);
    assert_eq!(declenche, au_tour_suivant, "le même coup qu'au début du tour");

    let mut c = combat(&rs, &deck, &ennemis);
    lancer(&mut c, "terre_brulee", (0, 0));
    tour_suivant(&mut c);
    assert!(lancer(&mut c, "transhumance", (3, 0)).is_empty(), "hors du glyphe");
    assert_eq!(frappes(&tour_suivant(&mut c)), [0], "il tient toujours");
}

/// Un glyphe-aura ne frappe que déclenché, dans le tour où il est posé.
#[test]
fn un_glyphe_aura_ne_frappe_que_declenche() {
    let rs = regles("feca", 1);
    let deck = ["paturage", "transhumance"];
    let mut c = combat(&rs, &deck, &[(1, 0), (5, 5)]);
    let au_lancer = lancer(&mut c, "paturage", (0, 0));
    assert_eq!(frappes(&au_lancer), [0]);
    c.placer(1, Case::new(0, 1));
    let declenche = lancer(&mut c, "transhumance", (-1, 0));
    assert_eq!(frappes(&declenche), [0, 1], "ceux qui s'y tiennent quand il part");
    assert!(declenche.iter().all(|c| c.source == "paturage"));
    assert!(tour_suivant(&mut c).is_empty());

    // Déclenché, il ne perd rien loin de son centre ; le coup direct, si.
    let mut c = combat(&rs, &deck, &[(0, 0), (1, 0)]);
    let au_lancer = lancer(&mut c, "paturage", (0, 0));
    assert!(au_lancer[1].normal.0 < au_lancer[0].normal.0);
    let declenche = lancer(&mut c, "transhumance", (-1, 0));
    assert_eq!(declenche[0].normal, declenche[1].normal);

    let mut c = combat(&rs, &deck, &[(1, 0)]);
    lancer(&mut c, "paturage", (0, 0));
    assert!(tour_suivant(&mut c).is_empty());
    assert!(lancer(&mut c, "transhumance", (-1, 0)).is_empty(), "le glyphe est parti avec son tour");
}

/// Un glyphe-aura donne son armure et son bonus à qui s'y tient quand il se pose ou y entre
/// ensuite, et jusqu'à la fin du tour même s'il en ressort.
#[test]
fn un_glyphe_aura_donne_a_qui_y_est() {
    let rs = regles("feca", 1);
    let deck = ["paturage", "typhon"];
    let porte = |c: &Combat| -> Vec<String> { c.du_lanceur().iter().map(|p| p.id.clone()).collect() };
    let dons = ["hypoglyphe", "aura_paturage", "armure_venteuse"];
    let coup = |c: &mut Combat| lancer(c, "typhon", (0, 0))[0].normal.0;

    let mut dehors = combat(&rs, &deck, &[(0, 0)]);
    let nu = coup(&mut dehors);
    lancer(&mut dehors, "paturage", (0, 0));
    assert_eq!(porte(&dehors), ["hypoglyphe"]);
    assert_eq!(coup(&mut dehors), nu);

    let mut dedans = combat(&rs, &deck, &[(0, 0)]);
    dedans.placer_le_lanceur(Case::new(-1, 0));
    lancer(&mut dedans, "paturage", (0, 0));
    assert_eq!(porte(&dedans), dons);
    assert_eq!(coup(&mut dedans), nu * 110 / 100);

    let mut entre = combat(&rs, &deck, &[(0, 0)]);
    lancer(&mut entre, "paturage", (0, 0));
    entre.placer_le_lanceur(Case::new(0, 1));
    assert_eq!(porte(&entre), dons);
    entre.placer_le_lanceur(LANCEUR);
    assert_eq!(coup(&mut entre), nu * 110 / 100, "il en est ressorti");
    tour_suivant(&mut entre);
    entre.placer_le_lanceur(Case::new(0, 1));
    assert!(porte(&entre).is_empty(), "le glyphe est parti avec son tour");
    assert_eq!(coup(&mut entre), nu);

    let mut d_un_autre = combat(&rs, &["paturage", "terre_brulee"], &[(0, 0)]);
    lancer(&mut d_un_autre, "terre_brulee", (-5, 0));
    assert_eq!(porte(&d_un_autre), ["hypoglyphe"]);
}

/// La Vigie se pose sous le lanceur quand elle vise un ennemi, sur sa case sinon, et prend à
/// deux cases ceux qui s'y tiennent quand elle est déclenchée.
#[test]
fn la_vigie_se_pose_sous_le_lanceur() {
    let rs = regles("feca", 1);
    let deck = ["vigie", "transhumance"];
    let armure = |c: &Combat| c.du_lanceur().iter().any(|p| p.id == "armure_incandescente");
    // Un ennemi à deux cases du lanceur, un loin, un près de lui.
    let ennemis = [(-4, 0), (0, 0), (0, 1)];
    let mut c = combat(&rs, &deck, &ennemis);
    assert_eq!(frappes(&lancer(&mut c, "vigie", (0, 0))), [1, 2]);
    assert_eq!(c.restes()[0].case, LANCEUR);
    assert!(armure(&c));
    assert_eq!(frappes(&lancer(&mut c, "transhumance", (-5, 0))), [0]);

    let mut c = combat(&rs, &deck, &ennemis);
    assert_eq!(frappes(&lancer(&mut c, "vigie", (1, 0))), [1, 2]);
    assert_eq!(c.restes()[0].case, Case::new(1, 0));
    assert!(!armure(&c), "le glyphe est loin de lui");
    let declenche = lancer(&mut c, "transhumance", (2, 0));
    assert_eq!(frappes(&declenche), [1, 2]);
    assert_eq!(declenche[0].normal, declenche[1].normal, "à une et deux cases");
}

/// Mise en Garde déclenche les glyphes de la case du lanceur, qu'il l'ait déclaré ou non, et
/// partage avec la Transhumance leur unique déclenchement du tour.
#[test]
fn mise_en_garde_declenche_les_glyphes_sous_le_lanceur() {
    let rs = regles("feca", 1);
    let deck = ["terre_brulee", "mise_en_garde", "transhumance"];
    let pose = || {
        let mut c = combat(&rs, &deck, &[(1, 0), (5, 5)]);
        lancer(&mut c, "terre_brulee", (0, 0));
        tour_suivant(&mut c);
        c
    };
    let mut c = pose();
    assert!(lancer(&mut c, "mise_en_garde", (-6, 0)).is_empty(), "il est loin de son glyphe");
    assert_eq!(frappes(&lancer(&mut c, "transhumance", (0, 1))), [0]);

    let mut c = pose();
    c.placer_le_lanceur(Case::new(0, 1));
    assert_eq!(frappes(&lancer(&mut c, "mise_en_garde", (0, 1))), [0]);
    assert!(lancer(&mut c, "transhumance", (0, 0)).is_empty(), "déjà déclenché ce tour");
}

/// Chaque glyphe ne se déclenche qu'une fois par tour, par l'une ou par l'autre, et chaque
/// glyphe-aura donne son armure au lanceur qui s'y tient.
#[test]
fn chaque_glyphe_part_une_fois_et_donne_son_armure() {
    let rs = regles("feca", 1);
    let armures = [
        ("paturage", "armure_venteuse"),
        ("refuge", "armure_terrestre"),
        ("verglas", "armure_aqueuse"),
        ("vigie", "armure_incandescente"),
    ];
    for sort in ["terre_brulee", "terre_battue", "vallee", "prairie", "paturage", "refuge", "verglas", "vigie"] {
        let mut c = combat(&rs, &[sort, "transhumance", "mise_en_garde"], &[(-5, 0)]);
        tour_suivant(&mut c);
        lancer(&mut c, sort, (-5, 0));
        for (aura, armure) in armures {
            assert_eq!(c.du_lanceur().iter().any(|p| p.id == armure), aura == sort, "{sort} : {armure}");
        }
        assert_eq!(frappes(&lancer(&mut c, "mise_en_garde", (-6, 0))), [0], "{sort}");
        assert!(lancer(&mut c, "transhumance", (-5, 1)).is_empty(), "{sort} part deux fois");
    }
}

/// Un sort qui atteint plusieurs ennemis ne déclenche un glyphe qu'une fois.
#[test]
fn un_glyphe_ne_part_qu_une_fois_par_geste() {
    let mut rs = regles("feca", 1);
    let sort = rs.spells.iter_mut().find(|s| s.id == "regroupement").unwrap();
    sort.tags.push("triggers_glyphs".into());
    let mut c = combat(&rs, &["terre_brulee", "regroupement"], &[(-5, 0), (-5, 1)]);
    lancer(&mut c, "terre_brulee", (-5, 0));
    tour_suivant(&mut c);
    let (du_glyphe, du_sort): (Vec<Coup>, Vec<Coup>) =
        lancer(&mut c, "regroupement", (-6, 0)).into_iter().partition(|c| c.source == "terre_brulee");
    assert_eq!((frappes(&du_glyphe), frappes(&du_sort)), (vec![0, 1], vec![0, 1]));
}

/// Ce qui est au sol se lit : la case, la zone, et les tours qui restent.
#[test]
fn ce_qui_est_au_sol_se_lit() {
    let rs = regles("feca", 1);
    let mut c = combat(&rs, &["terre_brulee", "defiance"], &[(1, 0)]);
    assert!(c.restes().is_empty());
    lancer(&mut c, "terre_brulee", (0, 0));
    lancer(&mut c, "defiance", (4, 0));
    let lu = |c: &Combat| -> Vec<(String, Case, usize, u8, bool)> {
        c.restes().into_iter().map(|r| (r.source, r.case, r.zone.len(), r.tours, r.differe)).collect()
    };
    let brulee = |tours| ("terre_brulee".to_string(), Case::new(0, 0), 25, tours, false);
    assert_eq!(lu(&c), [brulee(1), ("defiance".to_string(), Case::new(4, 0), 5, 0, false)]);
    assert!(c.du_lanceur().iter().all(|p| !p.id.starts_with("glyphe_")), "le lanceur ne le porte pas");
    assert!(c.de_l_ennemi(0).is_empty(), "l'ennemi non plus");
    tour_suivant(&mut c);
    assert_eq!(lu(&c), [brulee(0)]);
    tour_suivant(&mut c);
    assert!(c.restes().is_empty());

    // Une frappe différée au sol, de même.
    let rs = regles("cra", 9);
    let mut c = combat(&rs, &["pluie_de_fleches"], &[(1, 0)]);
    lancer(&mut c, "pluie_de_fleches", (0, 0));
    let restes = c.restes();
    assert_eq!(restes.len(), 1, "{restes:?}");
    assert_eq!((restes[0].case, restes[0].differe), (Case::new(0, 0), true));
    assert!(restes[0].zone.contains(&Case::new(1, 0)) && restes[0].tours > 0, "{restes:?}");
}

/// Le poison des Miasmes va à chaque ennemi de la zone, au taux de sa place, et ne quitte
/// plus celui qui l'a reçu.
#[test]
fn un_poison_pose_en_zone_reste_a_chacun() {
    let rs = regles("sadida", 10);
    let mut c = combat(&rs, &["miasmes"], &[(-5, 0), (-6, 2), (0, 0)]);
    assert!(lancer(&mut c, "miasmes", (-6, 0)).is_empty());
    let (pres, loin) = (0, 1);
    c.placer(pres, Case::new(3, 3));
    c.placer(loin, Case::new(3, 4));
    let premier = tour_suivant(&mut c);
    assert_eq!(frappes(&premier), [pres, loin], "un poison par porteur : {premier:?}");
    let recu = |e: usize| premier.iter().find(|c| c.ennemi == e).unwrap().degats;
    assert_eq!(recu(loin).0, recu(pres).0 * 90 / 100, "une case plus loin");
    assert_eq!(tour_suivant(&mut c), premier);
    assert!(tour_suivant(&mut c).is_empty());

    // Relancé au contact, il se reçoit plein.
    let mut c = combat(&rs, &["miasmes"], &[(-6, 2)]);
    lancer(&mut c, "miasmes", (-6, 0));
    let lance = c.moment();
    let amorti = tour_suivant(&mut c)[0].degats;
    c.placer(0, Case::new(-5, 0));
    lancer(&mut c, "miasmes", (-6, 0));
    assert!(tour_suivant(&mut c)[0].degats > amorti);
    // Revenir en arrière le lui rend comme il l'avait reçu.
    c.revenir(&lance);
    assert_eq!(tour_suivant(&mut c)[0].degats, amorti);
}

/// Le Bond augmente ce que subissent les voisins de sa case d'arrivée, et eux seuls.
#[test]
fn le_bond_fragilise_les_voisins_de_son_arrivee() {
    let rs = regles("iop", 8);
    let coup = |bond: bool, vers: (i16, i16)| {
        let mut c = combat(&rs, &["bond", "pression"], &[(1, 0), (0, 1), (2, 0)]);
        if bond {
            lancer(&mut c, "bond", (0, 0));
        }
        lancer(&mut c, "pression", vers)[0].normal
    };
    let (bas, haut) = coup(false, (1, 0));
    for voisin in [(1, 0), (0, 1)] {
        assert_eq!(coup(true, voisin), (bas * 115 / 100, haut * 115 / 100), "{voisin:?}");
    }
    assert_eq!(coup(true, (2, 0)), (bas, haut));
}

/// Il ne les fragilise que pour ce tour.
#[test]
fn le_bond_ne_fragilise_que_ce_tour() {
    let rs = regles("iop", 8);
    let mut c = combat(&rs, &["bond", "pression"], &[(1, 0)]);
    let nu = lancer(&mut c, "pression", (1, 0))[0].normal;
    lancer(&mut c, "bond", (0, 0));
    assert_eq!(c.de_l_ennemi(0).len(), 1);
    tour_suivant(&mut c);
    assert!(c.de_l_ennemi(0).is_empty());
    assert_eq!(lancer(&mut c, "pression", (1, 0))[0].normal, nu);
}
