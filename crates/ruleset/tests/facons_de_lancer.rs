//! Les façons de lancer un sort : chacune a son nom, et un deck ne garde que celles que ses
//! sorts peuvent ouvrir.

use dofus_ruleset::{snapshot::Snapshot, Condition, Jet, Ruleset};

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
        let entier = Ruleset::load(f.unwrap().path()).unwrap_or_else(|e| panic!("{e}"));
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
