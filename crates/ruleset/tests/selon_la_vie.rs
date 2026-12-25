//! Les dommages finaux qu'un réglage du joueur donne sous un seuil : ce que le chargement en
//! refuse, et ce que la donnée en dit.

use std::collections::BTreeSet;

use dofus_ruleset::{
    arbre::{sous_sort_lance, Arbre},
    ResourceDef, Ruleset,
};

const RACINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn charger(classe: &str) -> Ruleset {
    Ruleset::load(format!("{RACINE}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"))
}

/// Seul un réglage du joueur vaut autant tout le combat ; ses seuils se lisent du plus haut
/// au plus bas.
#[test]
fn les_seuils_se_declarent_et_se_suivent() {
    let rs = charger("sacrieur");
    assert_eq!(rs.problems(), Vec::<String>::new());
    let refuse = |motif: &str, faute: fn(&mut ResourceDef)| {
        let mut rs = rs.clone();
        faute(rs.resources.iter_mut().find(|r| r.id == "vie_restante").unwrap());
        let problemes = rs.problems();
        assert!(problemes.iter().any(|p| p.contains(motif)), "« {motif} » attendu, {problemes:?}");
    };
    refuse("the player must declare it", |r| r.declared_by_player = false);
    refuse("from the highest down", |r| r.finaux_sous.swap(0, 1));
    refuse("from the highest down", |r| r.finaux_sous[1].0 = 100);
    refuse("the summon of unknown spell `epee`", |r| r.finaux_des_invocations.push("epee".into()));
}

/// Les paliers de Souffrance du jeu, et les monstres qu'ils renforcent avec le lanceur.
#[test]
fn la_souffrance_est_celle_du_jeu() {
    let arbre = Arbre::load(format!("{RACINE}/data/arbres/breed-11.json")).unwrap_or_else(|e| panic!("{e}"));
    let effets = || arbre.subspells.iter().flat_map(|s| s.real_effects.iter().map(move |e| ((s.id, s.grade), e)));
    let nombres = |masque: &str, lettre: char| -> Vec<u32> {
        masque.split(',').filter_map(|m| m.strip_prefix(lettre)?.parse().ok()).collect()
    };
    let (mut paliers, mut monstres) = (BTreeSet::new(), BTreeSet::new());
    for (_, e) in effets() {
        // « V90 » : sous 90 % de vie.
        let (sous, palier) = (nombres(e.target.as_deref().unwrap_or(""), 'V'), sous_sort_lance(e));
        for (_, f) in effets().filter(|(s, f)| Some(*s) == palier && f.id == 1171) {
            paliers.extend(sous.iter().map(|v| (*v as u8, f.dice_num.unwrap_or(0) as u32)));
            monstres.extend(nombres(f.target.as_deref().unwrap_or(""), 'F'));
        }
    }
    let rs = charger("sacrieur");
    let vie = rs.resource("vie_restante").unwrap();
    assert_eq!(vie.finaux_sous.iter().copied().collect::<BTreeSet<_>>(), paliers);
    assert_eq!(paliers.len(), 10);

    let releve = std::fs::read_to_string(format!("{RACINE}/data/snapshots/invocations.json")).unwrap();
    let releve: serde_json::Value = serde_json::from_str(&releve).unwrap();
    let du_monstre = |m: &u32| {
        releve["invocations"].as_array().unwrap().iter().find(|i| i["monstre"] == *m).map(|i| i["sort"].as_u64())
    };
    let renforces = rs.spells.iter().filter(|s| vie.finaux_des_invocations.contains(&s.id));
    let renforces: BTreeSet<_> = renforces.map(|s| s.dofusdb_id.map(u64::from)).collect();
    assert_eq!(renforces, monstres.iter().filter_map(du_monstre).collect());
}
