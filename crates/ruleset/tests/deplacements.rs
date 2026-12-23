//! Ce que les sorts font des places, lu dans les fiches : tout se lit, et chaque
//! poussée que la Rotation compte est l'une de ces étapes.

use dofus_ruleset::snapshot::Snapshot;
use dofus_ruleset::{AreaDef, MoveDef, MoveKind, Ruleset};

const CLASSES: &[(&str, u32)] = &[
    ("feca", 1),
    ("osamodas", 2),
    ("enutrof", 3),
    ("sram", 4),
    ("xelor", 5),
    ("ecaflip", 6),
    ("eniripsa", 7),
    ("iop", 8),
    ("cra", 9),
    ("sadida", 10),
    ("sacrieur", 11),
    ("pandawa", 12),
    ("roublard", 13),
    ("zobal", 14),
    ("steamer", 15),
    ("eliotrope", 16),
    ("huppermage", 17),
    ("ouginak", 18),
    ("forgelance", 20),
    ("bellaphone", 21),
];

fn regles(classe: &str, breed: u32) -> Ruleset {
    regles_sur(classe, breed, |_| {})
}

/// Les règles de la classe sur une fiche retouchée.
fn regles_sur(classe: &str, breed: u32, retoucher: impl FnOnce(&mut Snapshot)) -> Ruleset {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{classe} : {e}"));
    let mut snap =
        Snapshot::load(format!("{root}/data/snapshots/breed-{breed}.json")).unwrap_or_else(|e| panic!("{classe} : {e}"));
    retoucher(&mut snap);
    let illisibles: Vec<String> =
        rs.merge_snapshot(&snap).unmatched.into_iter().filter(|u| u.contains("illisible")).collect();
    assert!(illisibles.is_empty(), "{classe} : {illisibles:#?}");
    rs
}

/// Toutes les étapes, sous-sorts compris.
fn a_plat(moves: &[MoveDef]) -> Vec<&MoveDef> {
    moves
        .iter()
        .flat_map(|m| match &m.kind {
            MoveKind::Cast { moves, .. } => a_plat(moves),
            _ => vec![m],
        })
        .collect()
}

/// La forme d'une zone. Une étape qui cherche sa cible sur toute la carte par un
/// état ne touche que celle du sort.
fn forme(zone: Option<&AreaDef>, marquee: bool) -> Option<(char, Option<u8>, u8)> {
    zone.map(|z| if marquee && z.shape == 'a' { ('P', Some(1), 0) } else { (z.shape, z.size, z.size2) })
}

#[test]
fn chaque_poussee_comptee_est_une_etape() {
    let mut poussees = 0;
    for &(classe, breed) in CLASSES {
        let rs = regles(classe, breed);
        for s in &rs.spells {
            let etapes = a_plat(&s.moves);
            for p in &s.pushes {
                poussees += 1;
                assert!(
                    etapes.iter().any(|m| m.mask.enemies
                        && matches!(m.kind, MoveKind::Push { cells, hurts: true, .. } if cells == p.cells)
                        && forme(m.zone.as_ref(), !m.mask.target_states.is_empty()) == forme(p.zone.as_ref(), false)),
                    "{classe}, {} : la poussée de {} manque aux étapes",
                    s.name.fr,
                    p.cells
                );
            }
        }
    }
    assert!(poussees > 60, "{poussees} poussées");
}

/// Une poussée que seule l'infobulle annonce ne compte pas, et celle qu'elle répète
/// ne compte qu'une fois.
#[test]
fn une_poussee_d_infobulle_ne_compte_pas() {
    let poussees = |classe: &str, breed, nom: &str| -> Vec<u8> {
        let rs = regles(classe, breed);
        let s = rs.spells.iter().find(|s| s.name.fr == nom).unwrap_or_else(|| panic!("{classe} : pas de sort {nom}"));
        s.pushes.iter().map(|p| p.cells).collect()
    };
    for (classe, breed, nom, attendues) in [
        ("osamodas", 2, "Aéropique", vec![3]),
        ("eniripsa", 7, "Mot Turbulent", vec![]),
        ("zobal", 14, "Grimace", vec![]),
        ("zobal", 14, "Comédie", vec![3]),
        ("pandawa", 12, "Cascade", vec![4]),
        ("steamer", 15, "Harmattan", vec![2]),
        ("huppermage", 17, "Répulsion Runique", vec![2]),
        ("forgelance", 20, "Parade", vec![]),
        ("forgelance", 20, "Dégagement", vec![4]),
        ("forgelance", 20, "Lance-cyclone", vec![3]),
    ] {
        assert_eq!(poussees(classe, breed, nom), attendues, "{nom}");
    }
}

/// Une infobulle qui répète mot pour mot une poussée du sort n'en ajoute pas une.
#[test]
fn une_infobulle_qui_repete_la_poussee_ne_la_double_pas() {
    let mut repetees = 0;
    let rs = regles_sur("osamodas", 2, |snap| {
        let sort = snap.spells.iter_mut().find(|s| s.name.fr == "Aéropique").expect("Aéropique");
        for niveau in &mut sort.levels {
            let faite = niveau.other_effects.iter().find(|e| e.id == 5 && !e.client_only).cloned();
            for e in niveau.other_effects.iter_mut().filter(|e| e.id == 5 && e.client_only) {
                *e = faite.clone().expect("la poussée que le sort fait");
                e.client_only = true;
                repetees += 1;
            }
        }
    });
    assert!(repetees > 0, "aucune infobulle de poussée à retoucher");
    let sort = rs.spells.iter().find(|s| s.name.fr == "Aéropique").expect("Aéropique");
    assert_eq!(sort.pushes.len(), 1);
}

/// L'aura se lit par le nom de ses compteurs et de ses sorts : un nom faux se dit.
#[test]
fn l_aura_ne_nomme_que_ce_qui_existe() {
    let mut rs = regles("bellaphone", 21);
    let de_l_aura = |rs: &Ruleset| rs.problems().into_iter().filter(|p| p.starts_with("aura")).count();
    assert_eq!(de_l_aura(&rs), 0);
    let aura = rs.aura.as_mut().expect("la Bellaura");
    aura.sizes[0].resource = "taille".into();
    aura.given_by.push("sort".into());
    aura.everywhere_after.push("autre".into());
    assert_eq!(de_l_aura(&rs), 3);
}
