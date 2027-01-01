//! Les frappes qui partent de la cible ou d'ailleurs et prennent les autres ennemis : ce que
//! le chargement en refuse, et ce que la donnée en dit.

use dofus_ruleset::{snapshot::Snapshot, Autour, Effect, Jet, LineDef, Ruleset, SelonAura, SpellDef, Sur};

fn charger(classe: &str, breed: u32) -> (Ruleset, Snapshot) {
    let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{racine}/data/rulesets/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let fiche = Snapshot::load(format!("{racine}/data/snapshots/breed-{breed}.json")).unwrap();
    rs.merge_snapshot(&fiche);
    (rs, fiche)
}

fn sort<'r>(rs: &'r mut Ruleset, id: &str) -> &'r mut SpellDef {
    rs.spells.iter_mut().find(|s| s.id == id).unwrap_or_else(|| panic!("aucun sort {id}"))
}

fn refuse(rs: &Ruleset, motif: &str) {
    let problemes = rs.problems();
    assert!(problemes.iter().any(|p| p.contains(motif)), "« {motif} » attendu, {problemes:?}");
}

/// Une ligne ne compte ses ennemis que d'une façon.
#[test]
fn autour_ne_se_melange_pas() {
    let (rs, _) = charger("sram", 4);
    assert_eq!(rs.problems(), Vec::<String>::new());
    let autres_facons: [fn(&mut LineDef); 5] = [
        |l| l.every_target = true,
        |l| l.in_aura = true,
        |l| l.par_porteur = true,
        |l| l.rebound_within = Some(2),
        |l| l.jette = Some(Jet::Objet),
    ];
    for change in autres_facons {
        let mut rs = rs.clone();
        change(&mut sort(&mut rs, "epidemie").lines[1]);
        refuse(&rs, "`autour` ne se combine avec aucune autre façon");
    }
}

/// Un état part de celui qui le porte, et une frappe différée ne sait plus qui le sort a pris.
#[test]
fn chaque_frappe_part_d_ou_elle_peut() {
    let (cra, _) = charger("cra", 9);
    for depart in [Autour::CaseVisee, Autour::Arrivee] {
        let mut rs = cra.clone();
        let etat = rs.resources.iter_mut().find(|r| r.id == "detonante").unwrap();
        etat.while_present[0].lines[0].autour = Some(depart);
        refuse(&rs, "ne peut pas partir de là");
    }
    let mut rs = cra;
    let differe = rs.spells.iter_mut().flat_map(|s| &mut s.effects).find_map(|e| match e {
        Effect::Schedule { payload, .. } => payload.first_mut(),
        _ => None,
    });
    differe.expect("un sort du Crâ a une frappe différée").autour = Some(Autour::Cible);
    refuse(&rs, "ne peut pas partir de là");
}

/// Lire l'aura demande d'en avoir une, et une ligne de sort qui garde sa zone.
#[test]
fn selon_l_aura_veut_une_aura() {
    let (rs, _) = charger("bellaphone", 21);
    assert_eq!(rs.problems(), Vec::<String>::new());
    let motif = "`selon_aura` veut une aura";
    let fautes: [fn(&mut Ruleset); 5] = [
        |rs| rs.aura = None,
        |rs| sort(rs, "feu_noir").lines[0].every_target = true,
        |rs| sort(rs, "feu_noir").lines[0].in_aura = true,
        |rs| sort(rs, "feu_noir").lines[0].autour = Some(Autour::Cible),
        |rs| {
            let etat = rs.resources.iter_mut().find(|r| r.id == "feu_noir").unwrap();
            etat.while_present[0].lines[0].selon_aura = Some(SelonAura::Dedans);
        },
    ];
    for faute in fautes {
        let mut rs = rs.clone();
        faute(&mut rs);
        refuse(&rs, motif);
    }
}

/// N'épargner que les porteurs d'un état demande de savoir combien ils sont, au moment du
/// lancer ; trier des ennemis ne vaut rien pour ce que porte le lanceur.
#[test]
fn seul_un_compteur_d_ennemis_s_epargne() {
    let (rs, _) = charger("sram", 4);
    let sur_un_sort = |etat: &str| {
        let mut rs = rs.clone();
        sort(&mut rs, "epidemie").lines[0].epargne = Some(etat.into());
        rs
    };
    assert_eq!(sur_un_sort("epidemie").problems(), Vec::<String>::new());
    // Un état de la cible seule, un compteur du lanceur, un nom inconnu.
    for etat in ["concentration_de_chakra", "manigance_dommages", "rien_de_tel"] {
        refuse(&sur_un_sort(etat), &format!("épargne les porteurs de `{etat}`"));
    }
    let mut dans_un_etat = rs.clone();
    let etat = dans_un_etat.resources.iter_mut().find(|r| r.id == "concentration_de_chakra").unwrap();
    etat.while_present[0].lines[0].epargne = Some("epidemie".into());
    refuse(&dans_un_etat, "seule une ligne de sort épargne des ennemis");

    let (mut rs, _) = charger("xelor", 5);
    assert_eq!(rs.problems(), Vec::<String>::new());
    for e in &mut sort(&mut rs, "refraction").effects {
        if let Effect::Gain { resource, sur, .. } = e {
            *sur = (resource == "glas_stacks").then_some(Sur::Cible).or(*sur);
        }
    }
    refuse(&rs, "`sur` trie des ennemis, et `glas_stacks` est au lanceur");
}

/// Ce qu'un état frappe autour de son porteur a la zone et la fourchette que la fiche donne
/// au sort qui le pose.
#[test]
fn un_eclat_a_la_zone_de_la_fiche() {
    let mut vus = Vec::new();
    for (classe, breed) in [("cra", 9), ("iop", 8), ("eniripsa", 7), ("sram", 4), ("xelor", 5), ("forgelance", 20)] {
        let (rs, fiche) = charger(classe, breed);
        for s in &rs.spells {
            let poses = s.effects.iter().filter_map(|e| if let Effect::Gain { resource, .. } = e { rs.resource(resource) } else { None });
            let detentes = poses.filter(|r| r.capped_by_targets).flat_map(|r| &r.while_present);
            // Un sous-sort a son propre taux de critique.
            let eclats = detentes.inspect(|w| assert_eq!(w.crit_base_percent, Some(1), "{}", s.id)).flat_map(|w| &w.lines);
            for l in s.lines.iter().filter(|l| l.autour.is_some()).chain(eclats) {
                let zone = l.area.as_ref().unwrap_or_else(|| panic!("{} : une ligne sans zone", s.id));
                let niveau = fiche.spells.iter().find(|x| Some(x.id) == s.dofusdb_id).and_then(|x| x.levels.last()).unwrap();
                let la_meme = |lignes: &[dofus_ruleset::snapshot::Line], jets: Option<&(i32, i32)>| {
                    lignes.iter().any(|x| {
                        let z = x.zone.map(|z| (z.shape, z.size, z.size2));
                        Some(&x.range) == jets && z == Some((zone.shape, zone.size, zone.size2))
                    })
                };
                assert!(la_meme(&niveau.normal_lines, l.normal.known()), "{} : {l:?}", s.id);
                let critique = l.critical.known().filter(|_| !niveau.critical_lines.is_empty());
                assert!(critique.is_none() || la_meme(&niveau.critical_lines, critique), "{} : {l:?}", s.id);
                vus.push(s.id.clone());
            }
        }
    }
    vus.sort();
    vus.dedup();
    assert_eq!(vus, ["cryotherapie", "epidemie", "fleche_detonante", "moulin_rouge", "pendule", "sentence"]);
}
