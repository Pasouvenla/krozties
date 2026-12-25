//! La Main de l'Ecaflip, jouée lancer par lancer : ce qu'elle donne, pour combien de tours,
//! et où vont ses cartes.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn ecaflip() -> Ruleset {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/ecaflip.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{root}/data/snapshots/breed-6.json")).unwrap());
    rs
}

/// Ce que le personnage porte : Puissance, taux de critique et Dommages Poussée.
#[derive(Clone, Copy, Default)]
struct Porte {
    puissance: i32,
    critique: i32,
    poussee: i32,
}

/// Aucun lancer n'est critique : chaque coup vaut la moyenne de sa fourchette.
const SANS_CRITIQUE: Porte = Porte { puissance: 0, critique: -100, poussee: 0 };

fn avec(critique: i32, puissance: i32) -> Porte {
    Porte { puissance, critique, poussee: 0 }
}

/// Les dégâts de chaque lancer de ces tours.
fn jouer<T: AsRef<[&'static str]>>(porte: Porte, tours: &[T]) -> Result<Vec<Vec<f64>>, String> {
    let lancers: Vec<Vec<String>> =
        tours.iter().map(|t| t.as_ref().iter().map(|s| s.to_string()).collect()).collect();
    let mut deck = lancers.concat();
    deck.sort();
    deck.dedup();
    let build = Build {
        name: "banc".into(),
        profile: DamageProfile {
            power: porte.puissance,
            push_damage: porte.poussee,
            level: 200,
            elements: [ElementStats { characteristic: 0, flat_damage: 0 }; 5],
            ..Default::default()
        },
        base_ap: 60,
        base_mp: 3,
        crit_bonus_percent: porte.critique,
        modifiers: vec![],
        deck,
    };
    let scenario = Scenario {
        poussees_bloquees: porte.poussee > 0,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        etats_declares: vec![],
        horizon: tours.len() as u8,
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    let moteur = Engine::new(&ecaflip(), build, scenario).unwrap_or_else(|e| panic!("{e}"));
    let degats = |t: &TurnPlan| t.casts.iter().map(|c| c.damage.0 as f64 / 10_000.0).collect();
    Ok(moteur.replay(&lancers)?.turns.iter().map(degats).collect())
}

/// Les dégâts du dernier lancer de chaque tour.
fn derniers<T: AsRef<[&'static str]>>(porte: Porte, tours: &[T]) -> Vec<f64> {
    let joues = jouer(porte, tours).unwrap_or_else(|e| panic!("{e}"));
    joues.iter().map(|t| *t.last().unwrap()).collect()
}

/// Ce sort lancé après ceux-là, dans le même tour.
fn apres(porte: Porte, avant: &[&'static str], sort: &'static str) -> f64 {
    derniers(porte, &[suite(avant, &[sort])])[0]
}

fn suite(debut: &[&'static str], fin: &[&'static str]) -> Vec<&'static str> {
    [debut, fin].concat()
}

/// Ils piochent chacun leur Roi ou leur Pique, sans rien renforcer d'autre.
const ROIS: [&str; 4] = ["coussinets", "felintion", "langue_rapeuse", "lapement"];
const PIQUES: [&str; 4] = ["reflexes", "griffe_de_ceangal", "coussinets", "toupet"];

/// Il ne lit pas la Main et pousse sa cible. Le Roi de Pique qu'il pioche ouvre la suivante.
const TEMOIN: &str = "coussinets";

/// Ce que frappe le témoin quand le personnage porte cela.
fn temoin(porte: Porte) -> f64 {
    apres(porte, &[], TEMOIN)
}

/// Une combinaison donne sa Puissance au tour où elle est jouée et aux deux suivants.
#[test]
fn une_combinaison_compte_ce_tour_et_les_deux_suivants() {
    assert_eq!(apres(avec(0, 0), &ROIS, TEMOIN), temoin(avec(0, 0)), "pas avant d'être jouée");
    // Quatre Rois : 160, et 8 % de Critique pour celui de Trèfle, sur la Table.
    let tours = [suite(&ROIS, &["odorat", TEMOIN]), vec![TEMOIN], vec![TEMOIN], vec![TEMOIN]];
    assert_eq!(derniers(avec(0, 0), &tours), [avec(8, 160), avec(8, 160), avec(8, 160), avec(0, 0)].map(temoin));
    // La Suite Royale de Pique : 140 en Air.
    let tours = [suite(&PIQUES, &["odorat", TEMOIN]), vec![TEMOIN], vec![TEMOIN], vec![TEMOIN]];
    assert_eq!(derniers(avec(0, 0), &tours), [avec(0, 140), avec(0, 140), avec(0, 140), avec(0, 0)].map(temoin));
}

/// Rejouée, elle ne s'ajoute pas mais repart pour trois tours ; une autre s'ajoute.
#[test]
fn la_meme_combinaison_se_renouvelle_et_une_autre_s_ajoute() {
    let deux_fois = suite(&suite(&ROIS, &["odorat"]), &suite(&ROIS, &["chateau_de_cartes"]));
    assert_eq!(apres(avec(0, 0), &deux_fois, "peril"), apres(avec(8, 160), &[], "peril"));

    let puis = |main: &[&'static str]| {
        let premiere = suite(&ROIS, &["odorat", TEMOIN]);
        let seconde = suite(main, &["chateau_de_cartes", TEMOIN]);
        derniers(avec(0, 0), &[premiere, seconde, vec![TEMOIN], vec![TEMOIN], vec![TEMOIN]])
    };
    let quatre_tours = [avec(8, 160), avec(8, 160), avec(8, 160), avec(8, 160), avec(0, 0)];
    assert_eq!(puis(&ROIS), quatre_tours.map(temoin));
    // Deux Rois et deux As : 180, et les deux Trèfles sur la Table.
    let les_deux = [avec(8, 160), avec(18, 340), avec(18, 340), avec(18, 180), avec(0, 0)];
    assert_eq!(puis(&["felintion", "infortune", "peril"]), les_deux.map(temoin));
}

/// Bonne Pioche et Tromperie ne jouent qu'une Main pleine.
#[test]
fn une_main_incomplete_attend() {
    for sort in ["bonne_pioche", "tromperie"] {
        let joue = |main: &[&'static str]| apres(avec(0, 0), &suite(main, &[sort]), TEMOIN);
        assert_eq!(joue(&ROIS[..3]), temoin(avec(0, 0)), "{sort}");
        assert_eq!(joue(&ROIS), temoin(avec(8, 160)), "{sort}");
    }
}

/// Sur la Table, les Trèfles donnent du Critique et les Piques des Dommages Poussée, trois
/// tours ou jusqu'à la Table suivante.
#[test]
fn la_table_donne_du_critique_et_de_la_poussee() {
    let porte = Porte { poussee: 50, ..avec(0, 0) };
    let table = |critique, poussee, puissance| temoin(Porte { poussee: 50 + poussee, ..avec(critique, puissance) });
    // Le Roi et l'As de Trèfle, puis ceux de Pique : une double paire.
    let paires = suite(&["felintion", "infortune", "coussinets", "toupet"], &["odorat", TEMOIN]);
    let pleine = table(8 + 10, 30 + 40, 180);
    let joues = derniers(porte, &[paires.clone(), vec![TEMOIN], vec![TEMOIN], vec![TEMOIN]]);
    assert_eq!(joues, [pleine, pleine, pleine, table(0, 0, 0)]);
    // Les quatre Rois prennent leur place.
    let joues = derniers(porte, &[paires, suite(&ROIS, &["chateau_de_cartes", TEMOIN])]);
    assert_eq!(joues, [pleine, table(8, 30, 180 + 160)]);
}

/// Un sort de couleur frappe avec les cartes de sa couleur en main, puis pioche la Dame et
/// joue avec elle toutes ces cartes, s'il y en avait une.
#[test]
fn un_sort_de_couleur_joue_les_cartes_de_sa_couleur() {
    // Jass frappe de 26 à 29.
    let jass = |avant: &[&'static str]| apres(SANS_CRITIQUE, avant, "jass");
    let sans_dame = ["reflexes", "coussinets", "toupet"];
    assert_eq!(jass(&[]), 27.5);
    assert_eq!(jass(&sans_dame), 27.5 + 2.0 + 4.0 + 5.0);
    assert_eq!(jass(&PIQUES), 27.5 + 2.0 + 3.0 + 4.0 + 5.0 + 6.0, "les quatre ensemble en ajoutent 6");
    assert_eq!(jass(&["infortune", "peril"]), 27.5, "ce ne sont pas des Piques");

    // Seule, la Dame reste en main ; le Jass suivant frappe avec elle et la joue.
    let joues = jouer(SANS_CRITIQUE, &[vec!["jass", "jass"], vec!["jass"]]).unwrap();
    assert_eq!(joues, [vec![27.5, 27.5 + 3.0], vec![27.5]]);

    // Les quatre font la Suite Royale de Pique : 140 en Air, rien en Feu.
    let suite_royale = suite(&sans_dame, &["jass"]);
    assert_eq!(apres(SANS_CRITIQUE, &suite_royale, TEMOIN), temoin(Porte { puissance: 140, ..SANS_CRITIQUE }));
    assert_eq!(apres(SANS_CRITIQUE, &suite_royale, "langue_rapeuse"), apres(SANS_CRITIQUE, &[], "langue_rapeuse"));

    // Main pleine, la Dame ne se pioche pas : trois Piques ne la font pas.
    assert_eq!(apres(SANS_CRITIQUE, &suite(&sans_dame, &["peril", "jass"]), TEMOIN), temoin(SANS_CRITIQUE));

    // Les cartes des autres couleurs restent en main : trois Rois, que complète un quatrième.
    let tours = [vec!["reflexes", "felintion", "langue_rapeuse", "lapement", "jass"], vec!["coussinets", "rekop"]];
    assert_eq!(derniers(SANS_CRITIQUE, &tours)[1], apres(SANS_CRITIQUE, &ROIS, "rekop"));
}

/// « Récupère la Table au tour suivant » : ses cartes remplacent la Main et ne donnent plus
/// rien, mais la combinaison jouée compte encore. Une Table vide laisse la Main.
#[test]
fn la_table_revient_en_main_au_tour_suivant() {
    // La Roue rend aussi critiques tous les coups de son tour ; un carré n'a pas de jet.
    for (sort, critique) in [("roue_de_la_fortune", 100), ("seconde_chance", 8)] {
        let tours = [suite(&ROIS, &[sort, TEMOIN]), vec!["rekop"], vec![TEMOIN]];
        let carre = apres(avec(0, 160), &ROIS, "rekop");
        assert_eq!(derniers(avec(0, 0), &tours), [temoin(avec(critique, 160)), carre, temoin(avec(0, 160))], "{sort}");
        let sans_table = [suite(&[sort], &ROIS), vec!["rekop"]];
        assert_eq!(derniers(avec(0, 0), &sans_table)[1], apres(avec(0, 0), &ROIS, "rekop"), "{sort}");
    }
}

/// Tout ou Rien frappe avec toutes les cartes en main, les défausse et reprend la Table.
#[test]
fn tout_ou_rien_reprend_la_table() {
    // De 16 à 18, et 8 par Roi.
    assert_eq!(apres(SANS_CRITIQUE, &[], "tout_ou_rien"), 17.0);
    assert_eq!(apres(SANS_CRITIQUE, &ROIS, "tout_ou_rien"), 17.0 + 4.0 * 8.0);
    assert!(jouer(SANS_CRITIQUE, &[suite(&ROIS, &["tout_ou_rien", "rekop"])]).is_err(), "la Main est partie");

    let tours = [suite(&ROIS, &["odorat"]), vec!["peril", "tout_ou_rien", "rekop"]];
    let joues = jouer(avec(0, 0), &tours).unwrap();
    assert_eq!(joues[1][1], apres(avec(8, 160), &["peril"], "tout_ou_rien"));
    assert_eq!(joues[1][2], apres(avec(0, 160), &ROIS, "rekop"));
}

/// Le Bluff frappe dans la couleur de chaque carte en main, et plus fort si les quatre sont
/// de la même.
#[test]
fn le_bluff_frappe_dans_chaque_couleur_en_main() {
    let bluff = |avant: &[&'static str]| apres(SANS_CRITIQUE, avant, "bluff");
    assert_eq!(bluff(&["coussinets"]), 8.0);
    assert_eq!(bluff(&["coussinets", "baraka", "topkaj"]), 8.0 + 6.0 + 4.0);
    assert_eq!(bluff(&PIQUES), 4.0 + 6.0 + 8.0 + 10.0 + 28.0);
}

/// Une cinquième carte ne se pioche pas.
#[test]
fn la_main_tient_quatre_cartes() {
    let cinq = suite(&ROIS, &["peril"]);
    assert_eq!(apres(SANS_CRITIQUE, &cinq, "tout_ou_rien"), 17.0 + 4.0 * 8.0);
    assert_eq!(apres(SANS_CRITIQUE, &cinq, "rekop"), apres(SANS_CRITIQUE, &ROIS, "rekop"));
}

/// Trois Rois ne font un Brelan qu'avec une quatrième carte.
#[test]
fn un_brelan_demande_une_quatrieme_carte() {
    let trois = ["coussinets", "langue_rapeuse", "lapement"];
    let quatre = suite(&trois, &["peril"]);
    let rekop = |main: &[&'static str]| jouer(SANS_CRITIQUE, &[suite(main, &["rekop"])]);
    assert!(rekop(&trois).is_err());
    assert!(rekop(&quatre).is_ok());
    let joue = |main: &[&'static str]| apres(avec(0, 0), &suite(main, &["odorat"]), TEMOIN);
    assert_eq!(joue(&trois), temoin(avec(0, 0)));
    assert_eq!(joue(&quatre), temoin(avec(0, 140)));
}

/// Des cartes tirées au hasard donnent la moyenne de toutes les Mains qu'elles peuvent
/// faire, et de toutes les Tables, au cran près.
#[test]
fn une_main_tiree_au_hasard_vaut_sa_moyenne() {
    let rs = ecaflip();
    let main = rs.hand.as_ref().unwrap();
    let cartes = rs.cartes();
    // Chaque tirage des quatre cartes, une par une : celle qu'on a déjà est perdue.
    let (mut puissance, mut critique) = (0u32, 0u32);
    for n in 0..1usize << 16 {
        let tirees = [n & 15, n >> 4 & 15, n >> 8 & 15, n >> 12];
        let tenues: Vec<&String> = (0..cartes.len()).filter(|c| tirees.contains(c)).map(|c| &cartes[c]).collect();
        let tenue = |id: &str| tenues.iter().any(|c| *c == id);
        let combien = |x: &dofus_ruleset::ResourceIs| x.resources().iter().filter(|id| tenue(id)).count();
        let tient = |c: &&dofus_ruleset::CombinationDef| {
            tenues.len() == 4 && c.all_of.iter().all(|x| x.exactly.map(usize::from) == Some(combien(x)))
        };
        puissance += main.combinations.iter().find(tient).map_or(0, |c| u32::from(c.power));
        critique += tenues.iter().filter_map(|c| main.table[0].per_card.get(*c)).map(|n| u32::from(*n)).sum::<u32>();
    }
    let au_cran = |somme: u32, cran: f64| ((f64::from(somme) / f64::from(1 << 16) / cran).round() * cran) as i32;
    let moyenne = avec(au_cran(critique, 2.0), au_cran(puissance, 5.0));

    let tours = [vec!["redistribution"], vec!["odorat", TEMOIN], vec![TEMOIN], vec![TEMOIN], vec![TEMOIN]];
    let joues = derniers(avec(0, 0), &tours);
    assert_eq!(joues[1..], [moyenne, moyenne, moyenne, avec(0, 0)].map(temoin), "{puissance} {critique}");
}
