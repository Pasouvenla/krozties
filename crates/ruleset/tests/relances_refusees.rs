//! Ce que le chargement refuse des relances que change un sort.

use dofus_ruleset::{Effect, Ruleset, SpellDef, RELANCE_MAX};

#[test]
fn une_relance_vise_un_sort_connu_et_reste_courte() {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let rs = Ruleset::load(format!("{racine}/data/rulesets/osamodas.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let refuse = |motif: &str, faute: fn(&mut SpellDef)| {
        let mut rs = rs.clone();
        faute(rs.spells.iter_mut().find(|s| s.id == "pacte_bestial").unwrap());
        let problemes = rs.problems();
        assert!(problemes.iter().any(|p| p.contains(motif)), "« {motif} » attendu, {problemes:?}");
    };
    fn relances(s: &mut SpellDef) -> [&mut std::collections::BTreeMap<String, u8>; 2] {
        let mut vues = s.effects.iter_mut().filter_map(|e| match e {
            Effect::Cooldowns { set, shorten, .. } => Some([set, shorten]),
            _ => None,
        });
        vues.next().unwrap()
    }
    refuse("names unknown spell `tofou`", |s| _ = relances(s)[0].insert("tofou".into(), 0));
    refuse("names unknown spell `tofou`", |s| _ = relances(s)[1].insert("tofou".into(), 1));
    refuse("sets more than 15 turns", |s| _ = relances(s)[0].insert("tofu".into(), RELANCE_MAX + 1));
    refuse("waits more than 15 turns", |s| s.cooldown_turns = RELANCE_MAX + 1);
    refuse("waits more than 15 turns", |s| s.initial_cooldown = RELANCE_MAX + 1);
}
