//! Un réglage déclaré vaut par tour, et le sort qui l'efface l'efface vraiment.
//!
//! « Les effets sont retirés après utilisation du sort », dit la Fanfaronnade de
//! l'Ecaflip : elle monte de 6 dégâts de base par cran d'un compteur que le joueur
//! renseigne, et le vide en partant. Deux erreurs symétriques guettent :
//!
//! * sans remise à zéro, un sort qui part plusieurs fois par tour touche son bonus à
//!   chaque fois, là où le jeu ne le donne qu'au premier lancer ;
//! * avec une remise à zéro mais sans rien pour reposer le réglage, le compteur
//!   tombe à zéro pour le reste du combat.
//!
//! Un réglage déclaré décrit ce que le joueur fait dans un tour : il revient à
//! sa valeur au début de chaque tour.

use dofus_damage::{DamageProfile, ElementStats, Resistance};
use dofus_engine::*;
use dofus_ruleset::{snapshot::Snapshot, Ruleset};

fn regles(classe: &str, breed: u32) -> Ruleset {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/{classe}.yaml"))
        .unwrap_or_else(|e| panic!("{e}"));
    let snap = Snapshot::load(format!("{root}/data/snapshots/breed-{breed}.json")).unwrap();
    rs.merge_snapshot(&snap);
    rs
}

fn solve(rs: &Ruleset, sort: &str, etat: &str, valeur: u8, horizon: u8) -> Solution {
    let build = Build {
        name: sort.into(),
        profile: DamageProfile {
            power: 170,
            flat_crit_damage: 0,
            elements: [ElementStats {
                characteristic: 630,
                flat_damage: 56,
            }; 5],
            ..Default::default()
        },
        base_ap: 12,
        base_mp: 3,
        crit_bonus_percent: 0,
        modifiers: vec![],
        deck: vec![sort.to_string()],
    };
    let sc = Scenario {
        poussees_bloquees: false,
        etats_declares: vec![(etat.to_string(), valeur)],
        horizon,
        pm_depenses: 0,
        etalement: 0,
        placement: None,
        targets: 1,
        starting_turn_is_odd: true,
        resistance: Resistance::NONE,
        budgets: vec![],
        dominance: true,
        prune_spells: false,
        mode: Mode::Expected,
        reach: Reach::Ranged,
    };
    Engine::new(rs, build, sc)
        .unwrap_or_else(|e| panic!("{e}"))
        .solve()
}

/// La Fanfaronnade, qui part `lancers` fois par tour.
fn fanfaronnade(lancers: u8) -> Ruleset {
    let mut rs = regles("ecaflip", 6);
    rs.spells.iter_mut().find(|s| s.id == "fanfaronnade").unwrap().casts_per_turn = lancers;
    rs
}

/// Un seul lancer de chaque tour touche le bonus, et tous les tours le touchent : six
/// points de dégâts de base par cran, quatre crans, et le multiplicateur du build vaut
/// neuf.
#[test]
fn un_seul_lancer_par_tour_touche_le_reglage() {
    for lancers in [1u8, 3] {
        let rs = fanfaronnade(lancers);
        for tours in 1..=3u8 {
            let nu = solve(&rs, "fanfaronnade", "deplacements_forces", 0, tours);
            let avec = solve(&rs, "fanfaronnade", "deplacements_forces", 4, tours);
            let joues = nu.turns.iter().map(|t| t.casts.len()).sum::<usize>();
            assert_eq!(joues, usize::from(lancers * tours), "quatre PA le lancer, douze par tour");
            let ecart = avec.total.as_f64() - nu.total.as_f64();
            let attendu = 6.0 * 9.0 * 4.0 * f64::from(tours);
            assert!((ecart - attendu).abs() < 1.0, "{lancers} lancers, {tours} tours : {ecart:.1} pour {attendu:.0}");
        }
    }
}
