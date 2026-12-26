//! Les façons de lancer un sort : chacune a son nom, et un deck ne garde que celles que ses
//! sorts peuvent ouvrir.

use dofus_ruleset::{snapshot::Snapshot, Condition, Critere, Jet, Ruleset};

fn regles(classe: &str, breed: u32) -> Ruleset {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    rs.merge_snapshot(&Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap());
    rs
}

fn noms(rs: &Ruleset, sort: &str) -> Vec<String> {
    let def = rs.spells.iter().find(|s| s.id == sort).unwrap_or_else(|| panic!("aucun sort {sort}"));
    def.alternatives().into_iter().map(|a| a.name.fr).collect()
}

/// Deux façons du même nom se confondraient : le combat et le plateau les cherchent par lui.
#[test]
fn deux_facons_du_meme_nom_sont_refusees() {
    let mut rs = regles("pandawa", 12);
    assert_eq!(rs.problems(), Vec::<String>::new());
    let karcham = rs.spells.iter_mut().find(|s| s.id == "karcham").unwrap();
    let premier = karcham.modes[0].name.clone();
    karcham.modes[1].name = premier;
    assert!(rs.problems().iter().any(|p| p.contains("karcham") && p.contains("le Tonneau de l'Ivresse")), "{:?}", rs.problems());
    // Et celle du sort lui-même.
    let mut rs = regles("pandawa", 12);
    let chamrak = rs.spells.iter_mut().find(|s| s.id == "chamrak").unwrap();
    chamrak.modes[2].name = chamrak.mode_name.clone().unwrap();
    assert!(rs.problems().iter().any(|p| p.contains("chamrak") && p.contains("un ennemi")), "{:?}", rs.problems());
}

/// Karcham ne porte un objet, puis ne le jette, que si un sort du deck l'invoque ; seul, il
/// n'a plus qu'une façon de partir et garde son nom.
#[test]
fn un_deck_ne_garde_que_les_facons_qu_il_ouvre() {
    let avec = |autres: &[&str]| -> Vec<String> {
        let mut rs = regles("pandawa", 12);
        let deck: Vec<String> = autres.iter().chain(&["karcham"]).map(|s| s.to_string()).collect();
        rs.pour_le_deck(&deck);
        noms(&rs, "karcham")
    };
    assert_eq!(avec(&[]), ["Karcham"]);
    assert_eq!(avec(&["propulsion", "prohibition"]), ["Karcham"]);
    let jeter = "Karcham (jeter le Tonneau)";
    assert_eq!(avec(&["ivresse"]), ["Karcham (un ennemi)", "Karcham (le Tonneau de l'Ivresse)", jeter]);
    assert_eq!(avec(&["ebriete"]), ["Karcham (un ennemi)", "Karcham (le Tonneau de l'Ébriété)", jeter]);
    assert!(avec(&["bambou"]).contains(&"Karcham (le Bambou)".to_string()));
    assert_eq!(avec(&["ebriete", "ivresse", "bambou", "bambouseraie"]).len(), 6);

    // Le reste d'un sort ne change pas : ses façons ouvertes gardent leurs effets.
    let mut rs = regles("pandawa", 12);
    let entier = rs.clone();
    rs.pour_le_deck(&["karcham", "ivresse"].map(String::from));
    let effets = |rs: &Ruleset| {
        let def = rs.spells.iter().find(|s| s.id == "karcham").unwrap();
        def.alternatives().into_iter().find(|a| a.name.fr.contains("Ivresse")).unwrap().effects.len()
    };
    assert_eq!(effets(&rs), effets(&entier));
}

/// Sans Mot Alchimique, aucun sort de l'Eniripsa ne se lance sur la Fiole : chacun garde son
/// nom seul.
#[test]
fn sans_la_fiole_un_sort_garde_son_nom() {
    let entier = regles("eniripsa", 7);
    let avec = |deck: &[&str]| -> Vec<String> {
        let mut rs = entier.clone();
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        noms(&rs, deck[0])
    };
    let mut vus = 0;
    for s in &entier.spells {
        let (sans, tous) = (avec(&[&s.id]), avec(&[&s.id, "mot_alchimique"]));
        for m in s.modes.iter().filter(|m| m.name.fr.starts_with("sur la Fiole")) {
            if s.id != "pinceau_tribal" {
                assert_eq!(sans, [s.name.fr.clone()]);
            }
            let sur_elle = format!("{} ({})", s.name.fr, m.name.fr);
            assert!(!sans.contains(&sur_elle) && tous.contains(&sur_elle), "{sur_elle}");
            vus += 1;
        }
    }
    assert_eq!(vus, 14);
    // Et sans rien pour la remplir, elle ne se boit pas.
    assert_eq!(avec(&["mot_alchimique", "scalpel"]), ["Mot Alchimique"]);
}

/// Un deck chargé perd d'abord les façons dont il se passe le mieux, les plus chères en tête,
/// puis toutes celles qui ne tiendraient plus : il n'a jamais plus de façons qu'un moteur n'en
/// prend du seul fait de la Fiole.
#[test]
fn un_deck_charge_perd_ses_facons_facultatives() {
    let entier = regles("eniripsa", 7);
    let sorts = ["mot_alchimique", "murmure", "vacarme", "sanglots"];
    // Des sorts que ces règles n'ont pas, comme ceux des objets, prennent aussi leur place.
    let facons = |autres: usize| -> [usize; 4] {
        let mut rs = entier.clone();
        let deck = sorts.iter().map(|s| s.to_string()).chain((0..autres).map(|i| format!("objet_{i}")));
        rs.pour_le_deck(&deck.collect::<Vec<_>>());
        sorts.map(|s| noms(&rs, s).len())
    };
    assert_eq!(facons(0), [2, 2, 2, 2]);
    assert_eq!(facons(16), [2, 2, 2, 2]);
    assert_eq!(facons(17), [2, 2, 1, 2]);
    assert_eq!(facons(18), [2, 1, 1, 2]);
    assert_eq!(facons(26), [2, 1, 1, 2]);
    assert_eq!(facons(27), [2, 1, 1, 1]);
    assert_eq!(facons(28), [1, 1, 1, 1]);
}

/// Une façon ne se ferme que si elle exige un compteur que seul un sort absent monterait.
#[test]
fn seul_un_compteur_hors_d_atteinte_ferme_une_facon() {
    let reste = |condition: &str, deck: &[&str], changer: &dyn Fn(&mut Ruleset)| -> bool {
        let mut rs = regles("pandawa", 12);
        changer(&mut rs);
        let condition: Condition = serde_json::from_str(condition).unwrap();
        rs.spells.iter_mut().find(|s| s.id == "karcham").unwrap().modes[0].requires = Some(condition);
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        noms(&rs, "karcham").contains(&"Karcham (le Tonneau de l'Ivresse)".to_string())
    };
    let tel_quel = |_: &mut Ruleset| ();
    let exige = r#"{"kind": "caster_has", "resource": "bambou"}"#;
    assert!(!reste(exige, &["karcham"], &tel_quel));
    assert!(reste(exige, &["karcham", "bambou"], &tel_quel));
    // Le vouloir à zéro, ou au plus à deux, n'exige rien.
    for libre in [
        r#"{"kind": "exactly", "resource": "bambou", "amount": 0}"#,
        r#"{"kind": "at_least", "scope": "caster", "resource": "bambou", "amount": 0}"#,
        r#"{"kind": "at_most", "resource": "bambou", "amount": 2}"#,
    ] {
        assert!(reste(libre, &["karcham"], &tel_quel), "{libre}");
    }
    // Le joueur le déclare, ou aucun sort de la classe ne le monte : la Rotation s'en charge.
    let declare = |rs: &mut Ruleset| rs.resources.iter_mut().find(|r| r.id == "bambou").unwrap().declared_by_player = true;
    assert!(reste(exige, &["karcham"], &declare));
    let sans_sort = |rs: &mut Ruleset| rs.spells.iter_mut().find(|s| s.id == "bambou").unwrap().effects.clear();
    assert!(reste(exige, &["karcham"], &sans_sort));
    // Le citer dans la condition d'un gain ne le monte pas.
    let prohibition = r#"{"kind": "caster_has", "resource": "prohibition"}"#;
    assert!(!reste(prohibition, &["karcham", "ebriete"], &tel_quel));
}

/// Avec tous les sorts d'une classe, aucune façon ne se ferme ; seul, un sort dont les façons
/// ne demandent rien les garde toutes.
#[test]
fn une_facon_ouverte_reste() {
    let dossier = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets");
    let mut facons = 0;
    for f in std::fs::read_dir(dossier).unwrap() {
        let mut entier = Ruleset::load(f.unwrap().path()).unwrap_or_else(|e| panic!("{e}"));
        entier.spells.iter_mut().flat_map(|s| &mut s.modes).for_each(|m| m.if_room = None);
        let mut complet = entier.clone();
        complet.pour_le_deck(&entier.spells.iter().map(|s| s.id.clone()).collect::<Vec<_>>());
        for s in entier.spells.iter().filter(|s| !s.modes.is_empty()) {
            assert_eq!(noms(&complet, &s.id), noms(&entier, &s.id), "{}", entier.class);
            facons += s.modes.len();
            if s.alternatives().iter().all(|a| a.requires.is_none()) {
                let mut seul = entier.clone();
                seul.pour_le_deck(std::slice::from_ref(&s.id));
                assert_eq!(noms(&seul, &s.id), noms(&entier, &s.id), "{} seul", entier.class);
            }
        }
    }
    assert!(facons >= 17, "{facons}");
}

/// Les deux lignes d'un sort qui jette, l'ennemi ou l'objet, lisent la même ligne de la
/// fiche : celle de la zone d'impact. La fiche du sort n'en montre qu'une.
#[test]
fn les_deux_lignes_d_un_jet_se_lisent_dans_la_zone() {
    let rs = regles("pandawa", 12);
    let mut jets = 0;
    for s in rs.spells.iter().filter(|s| s.lines.iter().any(|l| l.jette.is_some())) {
        let [cible, objet, potion] = &s.lines[..] else { panic!("{}", s.id) };
        assert_eq!((cible.jette, objet.jette, potion.jette), (Some(Jet::Cible), Some(Jet::Objet), None), "{}", s.id);
        assert_eq!((cible.normal.known(), cible.critical.known()), (objet.normal.known(), objet.critical.known()));
        assert!(cible.normal.known().is_some(), "{}", s.id);
        for l in [cible, objet] {
            let zone = l.area.as_ref().unwrap_or_else(|| panic!("{} sans zone", s.id));
            assert!(zone.max_targets.is_some_and(|n| n > 1), "{} : {zone:?}", s.id);
        }
        assert_eq!([cible, objet, potion].map(|l| l.du_sort()), [true, false, false], "{}", s.id);
        jets += 1;
    }
    assert_eq!(jets, 5);
}

/// Une suite du sort ne se paie pas et n'attend rien : elle part une fois, quand sa condition
/// tient.
#[test]
fn une_suite_ne_prend_rien_au_sort() {
    let mut rs = regles("xelor", 5);
    let synchro = rs.spells.iter_mut().find(|s| s.id == "synchro").unwrap();
    synchro.initial_cooldown = 1;
    synchro.casts_per_target = Some(1);
    synchro.cast_criterion = Some(Critere::Etat { etat: 251, present: true });
    synchro.extra_casts = serde_json::from_str(r#"{"resource": "synchro"}"#).ok();
    let facons = synchro.alternatives();
    let limites = |nom: &str| {
        let a = facons.iter().find(|a| a.name.fr == nom).unwrap_or_else(|| panic!("aucune façon {nom}"));
        let par_tour = (a.casts_per_turn, a.casts_per_target, a.extra_casts.is_some());
        (a.ap_cost.base, par_tour, a.cooldown_turns, a.initial_cooldown, a.cast_criterion.is_some())
    };
    assert_eq!(limites("Synchro (explosion, puis réinvocation)"), (2, (1, Some(1), true), 3, 1, true));
    assert_eq!(limites("Synchro (explosion)"), (0, (1, None, false), 0, 0, false));
}
