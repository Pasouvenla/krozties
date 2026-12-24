//! Le bouton « Annuler » pendant une demande qui sort de son budget : aucune des recherches
//! qui devaient suivre ne part.
//!
//! Seul test de ce fichier : l'arrêt vaut pour tout le processus.

use dofus_app::solve::{avancement_json, demander_arret, run, Request, ANNULE};

#[test]
fn une_demande_annulee_ne_passe_pas_a_la_recherche_suivante() {
    let demande: Request = serde_json::from_value(serde_json::json!({
        "class": 17, "level": 200, "horizon": 7, "targets": 2,
        "invested": { "strength": 300, "agility": 300, "intelligence": 200, "chance": 200 },
        "ajout": { "stat": "pa", "montant": 5 },
        "deck": [
            "lame_astrale", "onde_sismique", "stalagmite", "bouclier_elementaire", "avalanche", "traversee",
            "drain_elementaire", "tribut", "volcan", "glacier", "lance_solaire", "breche",
            "courant_quadramental", "polarite", "ouragan", "orage", "propagation", "empreinte",
            "torrent_arcanique", "trait_ardent", "contribution", "deluge", "ether", "gardien_elementaire",
        ],
    }))
    .unwrap();
    let recherche = std::thread::spawn(move || run(&demande).map(|o| o.solution.total));
    // Une recherche oublie l'arrêt demandé avant elle : il faut l'attendre.
    let cherche = || serde_json::from_str::<serde_json::Value>(&avancement_json()).unwrap()["running"] == true;
    while !cherche() {
        assert!(!recherche.is_finished(), "la recherche a fini avant qu'on l'arrête");
        std::thread::yield_now();
    }
    demander_arret();
    assert_eq!(recherche.join().unwrap().unwrap_err(), ANNULE);
}
