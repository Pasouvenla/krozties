//! Les sorts qui frappent hors de la rotation.
//!
//! La rotation suppose une cible immobile. Ce qui ne frappe que si l'adversaire
//! bouge ou frappe (pièges du Sram, Barrière du Féca, Vendetta du Crâ, Holmgang,
//! Parade du Forgelance) compte sous un réglage que le joueur déclare (« la cible
//! déclenche N pièges par tour », « la cible vous frappe en mêlée N fois par
//! tour »), et rien sans lui. Un sort hors rotation sort du dénominateur et reste
//! nommé, jamais en silence.

use dofus_ruleset::{snapshot::Snapshot, Effect, Ruleset};

fn couverture(nom: &str, breed: u32) -> dofus_ruleset::snapshot::Coverage {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut rs = Ruleset::load(format!("{root}/data/rulesets/{nom}.yaml"))
        .unwrap_or_else(|e| panic!("{nom}: {e}"));
    let snap = Snapshot::load(format!("{root}/data/snapshots/breed-{breed}.json"))
        .unwrap_or_else(|e| panic!("breed-{breed}: {e}"));
    rs.merge_snapshot(&snap);
    snap.coverage(&rs)
}

/// Les onze pièges et la Concentration de Chakra du Sram comptent : 36 sorts
/// qui frappent, tous au dénominateur, aucun manquant.
#[test]
fn les_pieges_du_sram_comptent() {
    let c = couverture("sram", 4);
    assert!(c.outside_rotation.is_empty(), "{:?}", c.outside_rotation);
    assert_eq!(c.damaging, 36);
    for nom in ["Piège Sournois", "Calamité", "Concentration de Chakra"] {
        assert!(!c.missing.iter().any(|n| n == nom), "{nom} : {:?}", c.missing);
    }
}

/// La Barrière du Féca aussi.
#[test]
fn la_barriere_du_feca_compte() {
    let c = couverture("feca", 1);
    assert!(c.outside_rotation.is_empty(), "{:?}", c.outside_rotation);
    assert_eq!(c.damaging, 30);
}

/// Et Vendetta du Crâ, le Holmgang et la Parade du Forgelance.
#[test]
fn ce_qui_attend_un_geste_de_l_adversaire_compte_aussi() {
    for (nom, breed) in [("cra", 9), ("forgelance", 20)] {
        let c = couverture(nom, breed);
        assert!(c.outside_rotation.is_empty(), "{nom} : {:?}", c.outside_rotation);
        assert!(c.missing.is_empty(), "{nom} : {:?}", c.missing);
    }
}

/// Hors combat, Marée n'a plus qu'une façon de partir, et rien ne lit un compteur que
/// seul un combat suit.
#[test]
fn la_rotation_ignore_ce_que_seul_un_combat_suit() {
    let dossier = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets");
    let mut classes = 0;
    for f in std::fs::read_dir(dossier).unwrap() {
        let mut rs = Ruleset::load(f.unwrap().path()).unwrap_or_else(|e| panic!("{e}"));
        rs.pour_la_rotation();
        assert_eq!(rs.problems(), Vec::<String>::new(), "{}", rs.class);
        assert!(rs.resources.iter().all(|r| !r.fight_only));
        classes += 1;
    }
    assert_eq!(classes, 20);
    let mut rs = Ruleset::load(format!("{dossier}/steamer.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let maree = |rs: &Ruleset| rs.spells.iter().find(|s| s.id == "maree").unwrap().alternatives();
    let noms: Vec<String> = maree(&rs).into_iter().map(|s| s.name.fr).collect();
    assert_eq!(noms, ["Marée (sur une cible)", "Marée (sur soi)"]);
    rs.pour_la_rotation();
    let seule = maree(&rs);
    assert_eq!(seule.len(), 1);
    assert_eq!((seule[0].name.fr.as_str(), seule[0].effects.len()), ("Marée", 1));
    assert!(seule[0].extra_casts.is_none() && seule[0].blocked_by.is_none());
}

/// Un combat ignore l'inverse, ce que la Rotation suppose : la Fiole n'y fait rien, et ce qui
/// la remplit ne fait que frapper.
#[test]
fn un_combat_ignore_ce_que_seule_la_rotation_suppose() {
    let dossier = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets");
    for f in std::fs::read_dir(dossier).unwrap() {
        let entier = Ruleset::load(f.unwrap().path()).unwrap_or_else(|e| panic!("{e}"));
        let mut rs = entier.clone();
        rs.pour_le_combat();
        assert_eq!(rs.problems(), Vec::<String>::new(), "{}", rs.class);
        assert!(rs.resources.iter().all(|r| !r.rotation_only));
        let combat = |rs: &Ruleset| rs.resources.iter().filter(|r| r.fight_only).count();
        assert_eq!(combat(&rs), combat(&entier), "{}", rs.class);
    }
    let entier = Ruleset::load(format!("{dossier}/eniripsa.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let (mut rs, mut rotation) = (entier.clone(), entier.clone());
    rs.pour_le_combat();
    rotation.pour_la_rotation();
    assert!(rotation.resource("mot_alchimique").is_some() && rs.resource("mot_alchimique").is_none());
    let facons = |sort: &str| rs.spells.iter().find(|s| s.id == sort).unwrap().alternatives();
    for (sort, effets) in [("mot_alchimique", 0), ("mot_tapageur", 1), ("sanglots", 1)] {
        let [seule] = &facons(sort)[..] else { panic!("{sort}") };
        assert_eq!((seule.effects.len(), &seule.blocked_by), (effets, &None), "{sort}");
    }
}

/// Un deck ne garde que les compteurs qui peuvent y servir : ses sorts n'en nomment aucun
/// autre, et ceux qui vivent sans eux restent.
#[test]
fn un_deck_ne_garde_que_ses_compteurs() {
    let dossier = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets");
    for f in std::fs::read_dir(dossier).unwrap() {
        let toutes = Ruleset::load(f.unwrap().path()).unwrap_or_else(|e| panic!("{e}"));
        for s in &toutes.spells {
            let mut rs = toutes.clone();
            rs.pour_le_deck(std::slice::from_ref(&s.id));
            for r in toutes.resources.iter().filter(|r| rs.resource(&r.id).is_none()) {
                let gains = [r.gain_per_turn, r.gain_at_turn_end, r.gain_per_trap];
                let immobile = r.default == 0 && !r.declared_by_player && gains == [None; 3];
                assert!(immobile && r.game_states_when_zero.is_empty(), "{} : {}", s.id, r.id);
            }
            rs.spells.retain(|autre| autre.id == s.id);
            rs.costly.clear();
            rs.budgets.clear();
            // Un état ou une aura peut citer des sorts hors du deck.
            let mut manquent = rs.problems();
            manquent.retain(|p| !p.contains("unknown spell") && !p.starts_with("aura : sort"));
            assert!(manquent.is_empty(), "{} : {} : {manquent:?}", rs.class, s.id);
        }
    }

    let ecaflip = Ruleset::load(format!("{dossier}/ecaflip.yaml")).unwrap_or_else(|e| panic!("{e}"));
    let partis = |mut rs: Ruleset, sort: &str| -> Vec<&str> {
        rs.pour_le_deck(&[sort.to_string()]);
        ecaflip.resources.iter().map(|r| r.id.as_str()).filter(|r| rs.resource(r).is_none()).collect()
    };
    let bonus = [
        "kraps_critique", "griffe_joueuse_resistance", "yams_critique", "infortune", "roue_critique", "roue_minimum",
        "roulette", "odorat_en_cours", "odorat_pa", "face", "pile",
    ];
    assert_eq!(partis(ecaflip.clone(), "coussinets"), bonus);
    assert_eq!(partis(ecaflip.clone(), "kraps"), bonus[1..]);
    assert_eq!(partis(ecaflip.clone(), "pile_ou_face"), bonus[..9]);
    // Un compteur qui ne part pas de zéro, ou dont l'absence est un état, reste aussi.
    let mut autre = ecaflip.clone();
    autre.resources[0].default = 1;
    autre.resources[1].game_states_when_zero = vec![1];
    assert_eq!(partis(autre, "coussinets"), bonus[2..]);
}

/// Un compteur que seul un sort hors du deck lirait n'y sert à rien, ni les effets qui le
/// changent. Il reste s'il agit de lui-même, ou si aucune règle ne le lit nulle part.
#[test]
fn un_deck_ne_suit_pas_ce_que_seul_un_autre_sort_lirait() {
    let chemin = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets/huppermage.yaml");
    let regles = Ruleset::load(chemin).unwrap_or_else(|e| panic!("{e}"));
    let des_runes = ["combinaisons_generees", "derniere_rune", "rune", "runes_ce_tour", "runes_tour_1"];
    let partis = |mut rs: Ruleset, deck: &[&str]| -> Vec<&str> {
        rs.pour_le_deck(&deck.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        for s in rs.spells.iter().filter(|s| deck.contains(&s.id.as_str())) {
            let change = |id: &str| s.effects.iter().any(|e| e.resources().contains(&id));
            assert!(!des_runes.iter().any(|r| change(r) && rs.resource(r).is_none()), "{}", s.id);
        }
        des_runes.into_iter().filter(|r| rs.resource(r).is_none()).collect()
    };
    let seul = |deck: &[&str]| partis(regles.clone(), deck);
    assert_eq!(seul(&["ether"]), des_runes);
    assert_eq!(seul(&["ether", "torrent_arcanique"]), des_runes[1..]);
    assert_eq!(seul(&["ether", "surcharge_runique"]), ["combinaisons_generees", "rune"]);
    // Ce qui ne ferait que retirer une rune ne les lit pas ; déclencher celle de la cible, si.
    assert_eq!(seul(&["ether", "manifestation"]), des_runes.iter().filter(|r| **r != "rune").copied().collect::<Vec<_>>());

    // Ce qui agit sans qu'un sort le lise reste.
    let agit: [&str; 14] = [
        r#""game_states": [1]"#,
        r#""modifies_damage": [{"kind": "characteristic", "amount": 50}]"#,
        r#""paliers": [[{"kind": "characteristic", "amount": 50}]]"#,
        r#""while_present": [{"trigger": "turn_start", "lines": []}]"#,
        r#""at_turn_start": {"effects": [{"effect": "reset", "resource": "derniere_rune"}]}"#,
        r#""pa_par_valeur": [1]"#,
        r#""pm_par_valeur": [1]"#,
        r#""grants_ap": 1"#,
        r#""grants_mp": 1"#,
        r#""poussees_par_tour": [1]"#,
        r#""lineage": 1"#,
        r#""prevents_spell_cast": true"#,
        r#""prevents_weapon": true"#,
        r#""duration": {"turns": 1, "refresh": "on_apply", "on_expire": "reset_to_default", "then_reset_cooldowns": ["ether"]}"#,
    ];
    for champ in agit {
        let mut rs = regles.clone();
        let sujet = rs.resources.iter_mut().find(|r| r.id == "derniere_rune").unwrap();
        *sujet = serde_json::from_str(&format!(r#"{{"id": "derniere_rune", "scope": "caster", "max": 4, {champ}}}"#)).unwrap();
        assert!(!partis(rs, &["ether"]).contains(&"derniere_rune"), "{champ}");
    }

    // Une façon de lancer se lit comme un sort, et un effet ne part qu'avec ses compteurs.
    let partis_si = |changer: &dyn Fn(&mut Vec<Effect>)| {
        let mut rs = regles.clone();
        let ether = rs.spells.iter_mut().find(|s| s.id == "ether").unwrap();
        changer(&mut ether.effects);
        let effets = std::mem::take(&mut ether.effects);
        ether.modes = vec![serde_json::from_str(r#"{"name": {"fr": "", "en": ""}, "effects": []}"#).unwrap()];
        ether.modes[0].effects = effets.clone();
        let deck = ["ether".to_string()];
        let mut seul = rs.clone();
        seul.pour_le_deck(&deck);
        let gardes = &seul.spells.iter().find(|s| s.id == "ether").unwrap().modes[0].effects;
        let existe = |e: &&Effect| e.resources().iter().all(|r| seul.resource(r).is_some());
        assert_eq!(gardes.len(), effets.iter().filter(existe).count());
        assert!(matches!(gardes[0], Effect::Damage));
        partis(rs, &["ether"])
    };
    assert_eq!(partis_si(&|_| ()), des_runes);
    // Un gain qui rend des PA, ou qui prend dans un budget, ne sert pas qu'à son compteur.
    let sauf = |r: &str| des_runes.iter().filter(|x| **x != r).copied().collect::<Vec<_>>();
    let gain = |r: &str, suite: &str| -> Effect {
        serde_json::from_str(&format!(r#"{{"effect": "gain", "resource": "{r}", {suite}}}"#)).unwrap()
    };
    assert_eq!(partis_si(&|e| e.push(gain("derniere_rune", r#""ap_bonus": {"amount": 1}"#))), sauf("derniere_rune"));
    assert_eq!(partis_si(&|e| e.push(gain("derniere_rune", r#""budget": "echos""#))), sauf("derniere_rune"));
    // La condition d'un gain se lit quand son compteur se lit.
    let sous = r#""requires": {"kind": "caster_has", "resource": "derniere_rune"}"#;
    assert_eq!(partis_si(&|e| e.push(gain("comb_eruption", sous))), sauf("derniere_rune"));
    assert_eq!(partis_si(&|e| e.push(gain("combinaisons_generees", sous))), des_runes);

    // Ce que l'aura du lanceur lit reste, sans qu'un sort le lise.
    let mut sous_une_aura = regles.clone();
    let taille = r#"{"size": 2, "sizes": [{"resource": "derniere_rune", "size": 1}]}"#;
    sous_une_aura.aura = Some(serde_json::from_str(taille).unwrap());
    assert_eq!(partis(sous_une_aura, &["ether"]), sauf("derniere_rune"));

    // Ce qu'aucune règle ne lit reste : la Rotation s'en sert ensuite.
    let osamodas = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets/osamodas.yaml");
    let mut osamodas = Ruleset::load(osamodas).unwrap_or_else(|e| panic!("{e}"));
    osamodas.pour_le_deck(&["cortege_sauvage".to_string()]);
    assert!(osamodas.resource("cortege_sauvage_morts").is_some());
}
