//! Les sorts de soutien lancés sur soi : ce qu'ils donnent au lanceur, à quels tours, et ce
//! qu'ils lui retirent ensuite.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::combat::{Combat, Ennemi, Refus};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
    rs
}

/// Sans caractéristique ni critique : 100 Puissance doublent un coup, à l'arrondi près.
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

fn scenario(horizon: usize, declares: &[(&str, u8)]) -> Scenario {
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
        reach: Reach::Ranged,
    }
}

/// Un tour joué : les PA qui restent et les dégâts de chaque lancer, au point près.
type Tour = (i16, Vec<i64>);

/// Ces tours, un par ligne, chaque lancer nommé par son sort ou par son mode.
fn jouer(rs: &Ruleset, declares: &[(&str, u8)], tours: &[&[&str]]) -> Result<Vec<Tour>, String> {
    let lancers: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
    let sort = |nom: &String| {
        let vus = |s: &&dofus_ruleset::SpellDef| s.id == *nom || s.alternatives().iter().any(|a| a.name.fr == *nom);
        rs.spells.iter().find(vus).unwrap_or_else(|| panic!("aucun sort {nom}")).id.clone()
    };
    let mut deck: Vec<String> = lancers.concat().iter().map(sort).collect();
    deck.sort();
    deck.dedup();
    let deck: Vec<&str> = deck.iter().map(String::as_str).collect();
    let moteur = Engine::new(rs, build(&deck), scenario(tours.len(), declares)).unwrap_or_else(|e| panic!("{e}"));
    let tour = |t: &TurnPlan| (t.ap_left, t.casts.iter().map(|c| c.damage.round()).collect());
    Ok(moteur.replay(&lancers)?.turns.iter().map(tour).collect())
}

/// Les PA qui restent à chaque tour.
fn restes(rs: &Ruleset, tours: &[&[&str]]) -> Vec<i16> {
    jouer(rs, &[], tours).unwrap_or_else(|e| panic!("{e}")).into_iter().map(|(pa, _)| pa).collect()
}

/// Les dégâts du dernier lancer de chaque tour, rapportés à ceux du même sort au premier.
fn rapports(rs: &Ruleset, declares: &[(&str, u8)], etalon: &str, tours: &[&[&str]]) -> Vec<f64> {
    let seul = jouer(rs, &[], &[&[etalon]]).unwrap()[0].1[0] as f64;
    let joues = jouer(rs, declares, tours).unwrap_or_else(|e| panic!("{e}"));
    joues.iter().map(|(_, d)| (*d.last().unwrap() as f64 / seul * 100.0).round() / 100.0).collect()
}

/// Chaque rapport vaut ce qu'on en attend, à l'arrondi des jets près.
#[track_caller]
fn valent(joues: Vec<f64>, attendus: &[f64]) {
    let proches = joues.len() == attendus.len() && joues.iter().zip(attendus).all(|(a, b)| (a - b).abs() < 0.07);
    assert!(proches, "{joues:?} au lieu de {attendus:?}");
}

/// Cinq PA pour deux, puis trois de moins au tour suivant, et à lui seul.
#[test]
fn la_precipitation_avance_des_pa() {
    let iop = regles("iop", 8);
    assert_eq!(restes(&iop, &[&[], &["precipitation"], &[], &["precipitation"], &[], &[]]), [12, 15, 9, 15, 9, 12]);
}

/// Deux PA tout de suite et au tour suivant ; un seul Encouragement tient à la fois.
#[test]
fn un_encouragement_remplace_le_precedent() {
    let eni = regles("eniripsa", 7);
    assert_eq!(restes(&eni, &[&["mot_stimulant"], &[], &[]]), [12, 14, 12]);
    // Relancé sous ses propres PA, il ne les rend pas deux fois : seule leur durée repart.
    assert_eq!(restes(&eni, &[&["mot_stimulant"], &["mot_stimulant"], &[], &[]]), [12, 12, 14, 12]);
    // Un autre le retire : il coûte ses deux PA et ceux qu'il reprend.
    for autre in ["mot_galvanisant", "mot_vivifiant", "mot_de_jouvence"] {
        assert_eq!(restes(&eni, &[&["mot_stimulant", autre], &[]]), [8, 12], "{autre}");
        assert_eq!(restes(&eni, &[&["mot_stimulant"], &[autre], &[]]), [12, 10, 12], "{autre}");
    }
    // Et la Puissance du Galvanisant part avec le suivant.
    let mesure = |t: &[&str]| rapports(&eni, &[], "vacarme", &[t]);
    valent(mesure(&["mot_galvanisant", "vacarme"]), &[2.5]);
    for autre in ["mot_stimulant", "mot_vivifiant", "mot_de_jouvence"] {
        valent(mesure(&["mot_galvanisant", autre, "vacarme"]), &[1.0]);
    }
    valent(mesure(&["mot_stimulant", "mot_galvanisant", "vacarme"]), &[2.5]);
}

/// Un PA ce tour et le suivant, que la relancer prolonge sans le doubler.
#[test]
fn la_coalition_rend_un_pa_par_tour() {
    let elio = regles("eliotrope", 16);
    assert_eq!(restes(&elio, &[&["coalition"], &[], &[]]), [11, 13, 12]);
    assert_eq!(restes(&elio, &[&["coalition"], &["coalition"], &[], &[]]), [11, 11, 13, 12]);
}

/// Dix pour cent de plus ce tour, dix de moins au suivant ; sur un ennemi, rien.
#[test]
fn la_decadence_sur_soi_se_paie_au_tour_suivant() {
    let enu = regles("enutrof", 3);
    let etalon = "lancer_de_pelle";
    let tours: [&[&str]; 3] = [&["Décadence (sur soi)", etalon], &[etalon], &[etalon]];
    let [ce_tour, suivant, apres] = rapports(&enu, &[], etalon, &tours)[..] else { panic!() };
    assert!((ce_tour - 1.1).abs() < 0.03 && (suivant - 0.9).abs() < 0.03, "{ce_tour} puis {suivant}");
    assert_eq!(apres, 1.0);
    assert_eq!(rapports(&enu, &[], etalon, &[&["Décadence (sur un ennemi)", etalon], &[etalon]]), [1.0, 1.0]);
}

/// Cent cinquante Puissance au tour qui suit, et à lui seul, si le tour finit au contact.
#[test]
fn la_ruee_vers_l_or_demande_un_contact() {
    let enu = regles("enutrof", 3);
    let etalon = "lancer_de_pelle";
    let tours: [&[&str]; 3] = [&["ruee_vers_l_or", etalon], &[etalon], &[etalon]];
    valent(rapports(&enu, &[("ennemis_au_contact", 1)], etalon, &tours), &[1.0, 2.5, 1.0]);
    valent(rapports(&enu, &[], etalon, &tours), &[1.0, 1.0, 1.0]);
}

/// Un PA sous Air ce tour et le suivant, la Puissance sous Eau, et plus aucun état après.
#[test]
fn la_contribution_change_les_etats_en_bonus() {
    let hupper = regles("huppermage", 17);
    // 12 - 2 (Ouragan) - 2 (Contribution) + 1.
    assert_eq!(restes(&hupper, &[&["ouragan", "contribution"], &[], &[]]), [9, 13, 12]);
    assert_eq!(restes(&hupper, &[&["contribution"], &[]]), [10, 12]);
    let etalon = "volcan";
    let mesure = |avant: &str| rapports(&hupper, &[], etalon, &[&[avant, "contribution", etalon], &[etalon], &[etalon]]);
    valent(mesure("stalactite")[..2].to_vec(), &[2.5, 2.5]);
    valent(mesure("breche")[..2].to_vec(), &[1.0, 1.0]);
}

/// Le PA d'un Tribut sous Air : un seul, pour deux tours, même relancé.
#[test]
fn le_tribut_sous_air_rend_un_pa() {
    let hupper = regles("huppermage", 17);
    assert_eq!(restes(&hupper, &[&["ouragan", "tribut"], &[], &[]]), [9, 13, 12]);
    assert_eq!(restes(&hupper, &[&["ouragan", "tribut"], &["tribut"], &[], &[]]), [9, 11, 13, 12]);
    assert_eq!(restes(&hupper, &[&["volcan", "tribut"], &[]]), [8, 12]);
}

fn combat<'r>(rs: &'r Ruleset, deck: &[&str], ennemis: &[Case]) -> Combat<'r> {
    let ennemi = |&case: &Case| Ennemi { case, resistance: Resistance::NONE, present: true };
    Combat::new(rs, build(deck), scenario(3, &[]), Case::new(0, 0), ennemis.iter().map(ennemi).collect())
        .unwrap_or_else(|e| panic!("{e}"))
}

/// En combat, la Ruée se juge à la fin du tour, là où l'on s'est arrêté.
#[test]
fn en_combat_la_ruee_se_juge_a_la_fin_du_tour() {
    let enu = regles("enutrof", 3);
    let (soi, loin) = (Case::new(0, 0), Case::new(3, 0));
    let suivant = |contact_au_lancer: u8, contact_a_la_fin: u8| {
        let mut c = combat(&enu, &["ruee_vers_l_or", "lancer_de_pelle"], &[loin]);
        c.debut_de_tour().unwrap();
        c.donner("ennemis_au_contact", contact_au_lancer);
        c.lancer("ruee_vers_l_or", soi, &[]).unwrap();
        c.donner("ennemis_au_contact", contact_a_la_fin);
        c.fin_de_tour().unwrap();
        c.debut_de_tour().unwrap();
        c.lancer("lancer_de_pelle", loin, &[]).unwrap().coups[0].degats.round()
    };
    let nu = suivant(0, 0);
    assert_eq!(suivant(1, 0), nu);
    assert!(suivant(0, 1) as f64 > 2.4 * nu as f64, "{} contre {nu}", suivant(0, 1));
}

/// Ce que le lanceur porte de ce compteur.
fn porte(c: &Combat, compteur: &str) -> u8 {
    c.du_lanceur().iter().find(|p| p.id == compteur).map_or(0, |p| p.valeur)
}

/// Contre plusieurs ennemis, la Contribution lit l'état de chacun, du plus proche au plus
/// lointain.
#[test]
fn en_combat_la_contribution_lit_chaque_ennemi() {
    let hupper = regles("huppermage", 17);
    let (soi, un, deux, trois) = (Case::new(0, 0), Case::new(3, 0), Case::new(0, 2), Case::new(-1, 0));
    let mut c = combat(&hupper, &["ouragan", "stalactite", "volcan", "contribution", "runification"], &[un, deux, trois]);
    c.debut_de_tour().unwrap();
    let nu = c.lancer("volcan", trois, &[]).unwrap().coups[0].degats;
    c.fin_de_tour().unwrap();
    c.debut_de_tour().unwrap();
    c.lancer("ouragan", un, &[]).unwrap();
    c.lancer("stalactite", deux, &[]).unwrap();
    // 12 - 4 pour les deux états, puis -2 + 1 : l'Air de l'un, l'Eau de l'autre.
    assert_eq!(c.lancer("contribution", soi, &[]).unwrap().pa, 7);
    assert_eq!(porte(&c, "derniere_rune"), 4);
    for ennemi in 0..2 {
        let portes: Vec<String> = c.de_l_ennemi(ennemi).into_iter().map(|p| p.id).collect();
        assert!(portes.iter().all(|p| !p.starts_with("etat_")), "ennemi {ennemi} : {portes:?}");
        assert!(portes.contains(&"rune".to_string()), "ennemi {ennemi} : {portes:?}");
    }
    let apres = c.lancer("volcan", trois, &[]).unwrap().coups[0].degats;
    assert!(apres.0 as f64 > 2.4 * nu.0 as f64, "{apres:?} contre {nu:?}");
    c.fin_de_tour().unwrap();
    c.debut_de_tour().unwrap();
    assert_eq!(c.pa(), 13);
}

/// Deux ennemis sous le même état donnent deux fois son bonus, un troisième rien de plus.
#[test]
fn en_combat_la_contribution_se_cumule_deux_fois() {
    let hupper = regles("huppermage", 17);
    let (soi, un, deux, trois) = (Case::new(0, 0), Case::new(3, 0), Case::new(0, 3), Case::new(-3, 0));
    // Ce qu'elle laisse de PA, puis de quoi s'ouvre le tour suivant, sous Air ; et ses bonus sous Eau.
    for (combien, pa, suivant) in [(1, 9, 13), (2, 8, 14), (3, 6, 14)] {
        let jouer = |sort: &str| {
            let mut c = combat(&hupper, &[sort, "contribution"], &[un, deux, trois]);
            c.debut_de_tour().unwrap();
            for case in [un, deux, trois].into_iter().take(combien) {
                c.lancer(sort, case, &[]).unwrap();
            }
            c.lancer("contribution", soi, &[]).unwrap();
            c
        };
        let mut c = jouer("ouragan");
        assert_eq!(c.pa(), pa, "{combien} ennemis");
        c.fin_de_tour().unwrap();
        c.debut_de_tour().unwrap();
        assert_eq!(c.pa(), suivant, "{combien} ennemis");
        assert_eq!(usize::from(porte(&jouer("stalactite"), "contribution_puissance")), combien.min(2));
    }
    // Un ennemi parti ne compte plus.
    let mut c = combat(&hupper, &["ouragan", "contribution"], &[un, deux]);
    c.debut_de_tour().unwrap();
    c.lancer("ouragan", un, &[]).unwrap();
    c.retirer(0);
    c.lancer("contribution", soi, &[]).unwrap();
    assert_eq!(porte(&c, "contribution_pa"), 0);
}

/// Lancée sur soi, la Runification part dès qu'un ennemi a une rune sous lui, et déclenche
/// chacune : le bonus de chaque élément, et un seul coup par ennemi.
#[test]
fn en_combat_la_runification_sur_soi_declenche_chaque_rune() {
    let hupper = regles("huppermage", 17);
    let (soi, un, deux, trois) = (Case::new(0, 0), Case::new(3, 0), Case::new(0, 3), Case::new(-3, 0));
    let mut c = combat(&hupper, &["ouragan", "stalactite", "runification"], &[un, deux, trois]);
    c.debut_de_tour().unwrap();
    assert!(c.lancer("Runification (sur soi)", soi, &[]).is_err());
    c.lancer("ouragan", deux, &[]).unwrap();
    c.lancer("stalactite", trois, &[]).unwrap();
    let pa = c.pa();
    let cout = c.permis("Runification (sur soi)", soi).unwrap();
    let bilan = c.lancer("Runification (sur soi)", soi, &[]).unwrap();
    assert_eq!(bilan.pa, pa - i16::from(cout));
    let mut touches: Vec<usize> = bilan.coups.iter().map(|c| c.ennemi).collect();
    touches.sort();
    assert_eq!(touches, [1, 2]);
    assert_eq!((porte(&c, "bonus_agilite"), porte(&c, "bonus_chance")), (1, 1));
    assert_eq!(c.permis("Runification (sur soi)", soi), Err(Refus::Condition));
    // Un seul lancer est parti : il en reste un pour une rune neuve.
    c.lancer("stalactite", un, &[]).unwrap();
    c.lancer("Runification (sur soi)", soi, &[]).unwrap();
    assert_eq!(c.permis("Runification (sur soi)", soi), Err(Refus::ParTour(2)));
}

/// Le Pinceau Tribal sur soi frappe chaque ennemi peint, d'autant plus qu'ils sont nombreux.
#[test]
fn en_combat_le_pinceau_sur_soi_compte_les_ennemis_peints() {
    let eni = regles("eniripsa", 7);
    let (soi, un, deux) = (Case::new(0, 0), Case::new(3, 0), Case::new(0, 3));
    let coups = |peints: &[Case]| {
        let mut c = combat(&eni, &["pinceau_tribal"], &[un, deux]);
        c.debut_de_tour().unwrap();
        for &case in peints {
            c.lancer("Pinceau Tribal (sur une cible non peinte)", case, &[]).unwrap();
        }
        c.fin_de_tour().unwrap();
        c.debut_de_tour().unwrap();
        let bilan = c.lancer("Pinceau Tribal (sur soi)", soi, &[]).unwrap();
        bilan.coups.iter().map(|c| (c.ennemi, c.normal)).collect::<Vec<_>>()
    };
    assert_eq!(coups(&[un]), [(0, (27, 30))]);
    assert_eq!(coups(&[un, deux]), [(0, (35, 38)), (1, (35, 38))]);
}

/// La rune d'un autre ennemi ne permet pas un sort qui en vise une.
#[test]
fn en_combat_un_sort_vise_ne_lit_que_sa_case() {
    let hupper = regles("huppermage", 17);
    let (un, deux, vide) = (Case::new(3, 0), Case::new(0, 3), Case::new(-3, 0));
    let mut c = combat(&hupper, &["ouragan", "manifestation"], &[un, deux]);
    c.debut_de_tour().unwrap();
    c.lancer("ouragan", un, &[]).unwrap();
    for case in [deux, vide] {
        assert_eq!(c.permis("manifestation", case), Err(Refus::Condition), "{case:?}");
    }
    assert!(c.permis("manifestation", un).is_ok());
}
