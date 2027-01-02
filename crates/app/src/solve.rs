//! Everything between a request and a rotation, shared by the command line and
//! the local web front end.

use std::collections::BTreeMap;

use dofus_build::{resolve_with_class_spells, BuildInput, Catalogue, Resolved};
use dofus_damage::Resistance;
use dofus_engine::{
    Build, BuildModifier, Case, Engine, Mode, Placement, Reach, Scenario, Solution, When,
};
use dofus_ruleset::{snapshot::Snapshot, Ruleset};
use serde::Deserialize;

/// Les 20 classes, par identifiant de classe : en ajouter une, c'est une ligne
/// ici et un fichier YAML.
pub const CLASSES: &[(u32, &str, &str)] = &[
    (1, "feca", "Féca"),
    (2, "osamodas", "Osamodas"),
    (3, "enutrof", "Enutrof"),
    (4, "sram", "Sram"),
    (5, "xelor", "Xélor"),
    (6, "ecaflip", "Ecaflip"),
    (7, "eniripsa", "Eniripsa"),
    (8, "iop", "Iop"),
    (9, "cra", "Crâ"),
    (10, "sadida", "Sadida"),
    (11, "sacrieur", "Sacrieur"),
    (12, "pandawa", "Pandawa"),
    (13, "roublard", "Roublard"),
    (14, "zobal", "Zobal"),
    (15, "steamer", "Steamer"),
    (16, "eliotrope", "Eliotrope"),
    (17, "huppermage", "Huppermage"),
    (18, "ouginak", "Ouginak"),
    (20, "forgelance", "Forgelance"),
    (21, "bellaphone", "Bellaphone"),
];

/// Le placement tel que la page l'envoie : des paires de coordonnées dans le
/// repère de `dofus-grid`, où les quatre directions du jeu font varier l'un des
/// deux entiers de un, et où la distance est la somme des écarts absolus.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct PlacementInput {
    pub lanceur: (i16, i16),
    pub visee: (i16, i16),
    pub ennemis: Vec<(i16, i16)>,
    /// La carte de boss où tout ce monde se tient, par son identifiant de relevé ;
    /// absente, le damier vide. Seul l'aperçu des zones la lit : ses murs coupent la
    /// vue, et son sol borne les cases où viser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carte: Option<u16>,
    /// Le côté du damier vide, sans carte : quinze cases par défaut, vingt au
    /// plus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damier: Option<u8>,
}

impl PlacementInput {
    /// Le plafond s'applique ici aussi, pas seulement dans la page : un appelant qui
    /// poste directement cinquante ennemis obtiendrait un total que le champ
    /// « Ennemis touchés » n'aurait jamais laissé saisir. Les ennemis en trop sont
    /// les derniers posés, ce que la page annonce avant de les refuser.
    pub fn en_placement(&self) -> Placement {
        Placement {
            lanceur: Case::new(self.lanceur.0, self.lanceur.1),
            visee: Case::new(self.visee.0, self.visee.1),
            ennemis: self
                .ennemis
                .iter()
                .take(usize::from(MAX_ENNEMIS))
                .map(|&(x, y)| Case::new(x, y))
                .collect(),
            visees: std::collections::HashMap::new(),
            jets: std::collections::HashMap::new(),
            arrivees: std::collections::HashMap::new(),
            a_portee: std::collections::HashMap::new(),
            poussees: std::collections::HashMap::new(),
        }
    }
}

/// Une caractéristique et le montant ajouté au build résolu.
#[derive(Clone, Debug, Deserialize)]
pub struct Ajout {
    /// `pa`, `puissance`, `force`, `intelligence`, `chance`, `agilite`,
    /// `dommages`, `dommages_<élément>`, `critique`, `dommages_critiques`,
    /// `distance`, `melee`, `sorts`, `armes`, `poussee`.
    pub stat: String,
    pub montant: i32,
}

/// Le cran sur le build résolu, là où le calcul le lit : la Force monte aussi
/// le Neutre, les Dommages montent les cinq éléments.
fn appliquer_l_ajout(r: &mut Resolved, a: &Ajout) -> Result<(), String> {
    use dofus_damage::Element::{Air, Earth, Fire, Neutral, Water};
    let n = a.montant;
    let p = &mut r.profile;
    let element = |nom: &str| match nom {
        "terre" => Some(Earth),
        "feu" => Some(Fire),
        "eau" => Some(Water),
        "air" => Some(Air),
        "neutre" => Some(Neutral),
        _ => None,
    };
    match a.stat.as_str() {
        "pa" => r.base_ap = u8::try_from(i32::from(r.base_ap) + n).map_err(|_| "PA hors limites".to_string())?,
        "puissance" => p.power += n,
        "force" => {
            p.elements[Earth.index()].characteristic += n;
            p.elements[Neutral.index()].characteristic += n;
        }
        "intelligence" => p.elements[Fire.index()].characteristic += n,
        "chance" => p.elements[Water.index()].characteristic += n,
        "agilite" => p.elements[Air.index()].characteristic += n,
        "dommages" => p.elements.iter_mut().for_each(|e| e.flat_damage += n),
        "critique" => r.crit_bonus_percent += n,
        "dommages_critiques" => p.flat_crit_damage += n,
        "distance" => p.percent_ranged += n,
        "melee" => p.percent_melee += n,
        "sorts" => p.percent_spell += n,
        "armes" => p.percent_weapon += n,
        "poussee" => p.push_damage += n,
        autre => match autre.strip_prefix("dommages_").and_then(element) {
            Some(e) => p.elements[e.index()].flat_damage += n,
            None => return Err(format!("caractéristique inconnue : {autre}")),
        },
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
pub struct Request {
    #[serde(flatten)]
    pub build: BuildInput,
    /// Spell ids from the ruleset. DofusBook stores no spell selection, so this
    /// cannot be imported and has to be chosen.
    pub deck: Vec<String>,
    /// Boosts that only apply on odd turns. No source carries this: DofusBook
    /// gives a Dofus bonus's magnitude, never its condition.
    #[serde(default)]
    pub odd_turns_only: Vec<String>,
    /// Les bonus de Dofus conditionnels que le joueur écarte du calcul, par
    /// leur nom : le Rouge Vermeil du Vulbis s'il est tapé entre deux tours.
    #[serde(default)]
    pub bonus_ecartes: Vec<String>,
    /// Ceux que le joueur ajoute, leur case décochée d'office : l'Œil du
    /// Cauchemar, quand un ennemi le désenvoûte ou l'entrave.
    #[serde(default)]
    pub bonus_inclus: Vec<String>,
    /// Le mur de bombes du Roublard que Plombage redéclenche : l'élément de
    /// ses bombes et leurs combos. Absent, deux Explobombes tout juste posées.
    #[serde(default)]
    pub mur_de_bombes: Option<crate::bombes::MurDeBombes>,
    /// Les mécaniques coûteuses à compter, par leur identifiant dans le bloc
    /// `costly` de la classe. Absente, elles comptent toutes ; une liste les
    /// restreint, ce qui permet aux tests de mesurer ce que chacune rapporte.
    #[serde(default)]
    pub mecaniques: Option<Vec<String>>,
    /// Chercher la rotation exhaustivement avec les mécaniques cochées, quoi qu'il
    /// en coûte. Faux par défaut : au-delà d'un budget d'une seconde environ, une bonne
    /// rotation remplace la meilleure.
    #[serde(default)]
    pub exhaustif: bool,
    /// Les invocations de la classe jouent-elles ? Faux, leurs sorts sortent du
    /// deck : jouées, elles frappent à chaque tour jusqu'au dernier, sans jamais
    /// mourir. Absent, elles jouent.
    #[serde(default = "oui")]
    pub invocations_de_classe: bool,
    /// Les invocations communes à toutes les classes (Arakne, Chaferfu, Cawotte),
    /// de même. Absent, elles jouent.
    #[serde(default = "oui")]
    pub invocations_communes: bool,
    #[serde(default = "default_horizon")]
    pub horizon: u8,
    /// Combien d'ennemis le joueur suppose toucher. Absent vaut un.
    #[serde(default)]
    pub targets: Option<u8>,
    /// Combien de PM le joueur compte dépenser dans le tour, zéro par défaut. Une
    /// déclaration, pas une simulation : le solveur ne sait pas où se tiennent les
    /// entités.
    #[serde(default)]
    pub pm_depenses: Option<u8>,
    /// Les poussées de la rotation butent contre un obstacle : chaque sort qui
    /// repousse ajoute ses dommages de poussée. Déclaration du joueur.
    #[serde(default)]
    pub poussees_bloquees: bool,
    /// Un cran de plus sur une caractéristique du build : la même demande,
    /// recalculée, dit ce que ce cran rapporte.
    #[serde(default)]
    pub ajout: Option<Ajout>,
    /// Combien de cases séparent deux ennemis touchés par une même zone. Absent ou
    /// nul : tout le monde est collé à l'impact, et le total est un plafond.
    #[serde(default)]
    pub etalement: Option<u8>,
    /// Où se tiennent le lanceur et les ennemis, quand le joueur les a posés sur la
    /// grille. Présent, il l'emporte sur `targets` et `etalement` pour toute ligne
    /// dont la zone se dessine ; les autres retombent sur les réglages déclarés, et
    /// la réponse les nomme.
    #[serde(default)]
    pub placement: Option<PlacementInput>,
    /// Les compteurs que le joueur renseigne lui-même, par identifiant : toute
    /// ressource du ruleset marquée `declared_by_player`, que la page affiche en
    /// champs, et les limites par tour qu'elle propose.
    #[serde(default)]
    pub etats_declares: BTreeMap<String, u8>,
    /// La lignée choisie avant le combat, par son identifiant du jeu (11 à 16) :
    /// celle du Bellaphone. Absente, aucune n'est comptée.
    #[serde(default)]
    pub lignee: Option<u8>,
    /// Le niveau du sort ultime de la lignée, de 1 à 5 : son coût et sa relance
    /// baissent d'un niveau à l'autre. Absent, le niveau 5, celui qu'un personnage
    /// gagne à force d'expérience.
    #[serde(default)]
    pub lignee_niveau: Option<u8>,
    /// Jusqu'à combien d'ennemis balayer, pour tracer la courbe ; absent, aucun
    /// balayage. Chaque valeur demande une résolution complète : la rotation optimale
    /// à deux ennemis n'est pas celle à un.
    #[serde(default)]
    pub targets_sweep: Option<u8>,
    #[serde(default)]
    pub budgets: BTreeMap<String, u8>,
    #[serde(default)]
    pub resistance_percent: Option<[i32; 5]>,
    #[serde(default)]
    pub resistance_flat: Option<[i32; 5]>,
    /// Target's critical damage resistance. Push resistance has no place here:
    /// push damage is not modelled at all, so declaring a resistance to it
    /// would suggest a precision that does not exist.
    #[serde(default)]
    pub resistance_critical: Option<i32>,
    /// Where the player fights, for the spells whose own range does not settle
    /// it. Only matters on a build carrying `% Dommages mêlée` or `% Dommages
    /// distance`; on any other build it changes nothing at all.
    #[serde(default)]
    pub reach: Option<String>,
    /// Où le joueur se tient : `"distance"` écarte du deck ce qui ne frappe
    /// qu'au contact, `"melee"` ce qui exige deux cases ou plus, et chacun
    /// règle aussi `reach`. Absent ou `"libre"`, chaque sort se lance là où sa
    /// portée le permet. Voir [`ecartes_par_la_position`].
    #[serde(default)]
    pub position: Option<String>,
    /// Target-side domain resistances, the mirror of the attacker's four.
    #[serde(default)]
    pub resistance_spell: Option<i32>,
    #[serde(default)]
    pub resistance_weapon: Option<i32>,
    #[serde(default)]
    pub resistance_melee: Option<i32>,
    #[serde(default)]
    pub resistance_ranged: Option<i32>,
    /// La Maîtrise d'arme, en Puissance sur les coups d'arme : 0, 300 (la
    /// normale, par défaut) ou 360 (la critique).
    #[serde(default)]
    pub maitrise_d_arme: Option<u16>,
    /// Les règles se préparent pour un combat joué geste par geste : ce qui se
    /// déclare pour une rotation (PM dépensés, poussées, contacts) s'y lit sur le
    /// plateau. Voir `crate::combat`.
    #[serde(skip)]
    pub geste_par_geste: bool,
}

fn default_horizon() -> u8 {
    7
}

fn oui() -> bool {
    true
}

impl Request {
    /// La requête que le moteur joue : sans les sorts d'invocation que le joueur
    /// écarte, de sa classe ou communs. Retirés du deck avant tout, ils ne laissent
    /// ni attaque à greffer ni compteur à suivre.
    pub fn telle_que_jouee(&self) -> Result<std::borrow::Cow<'_, Request>, String> {
        if self.invocations_de_classe && self.invocations_communes {
            return Ok(std::borrow::Cow::Borrowed(self));
        }
        // La classe 0 du relevé désigne les invocations communes.
        let invoquent: std::collections::BTreeSet<u32> = crate::invocations::releve()
            .invocations
            .iter()
            .filter(|i| if i.classe == 0 { !self.invocations_communes } else { !self.invocations_de_classe })
            .map(|i| i.sort)
            .collect();
        let mut regles = load_ruleset(self.build.normalise().class)?;
        regles.spells.extend(sorts_communs().iter().cloned());
        let ecartes: Vec<&str> = regles
            .spells
            .iter()
            .filter(|s| s.dofusdb_id.is_some_and(|id| invoquent.contains(&id)))
            .map(|s| s.id.as_str())
            .collect();
        let mut sans = self.clone();
        sans.deck.retain(|s| !ecartes.contains(&s.as_str()));
        Ok(std::borrow::Cow::Owned(sans))
    }
}

pub fn ruleset_for(class: u32) -> Option<(&'static str, u32)> {
    CLASSES
        .iter()
        .find(|(id, _, _)| *id == class)
        .map(|(id, name, _)| (*name, *id))
}

/// A class's name in French, read from its embedded snapshot rather than from a
/// hard-coded table that would have to be kept in step. `None` only when no
/// snapshot exists for the id.
pub fn class_name(class: u32) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(crate::donnees::instantane(class)?).ok()?;
    value["breed"]["name"].as_str().map(str::to_string)
}

/// The classes a rotation can actually be computed for, by name.
pub fn supported_class_names() -> Vec<String> {
    CLASSES
        .iter()
        .map(|(_, _, label)| label.to_string())
        .collect()
}

/// Why this class cannot be solved, phrased for the person reading it: a
/// consequence, not an internal id.
pub fn unsupported_class_message(class: u32) -> String {
    let nom = class_name(class).unwrap_or_else(|| format!("la classe {class}"));
    let dispo = supported_class_names();
    let liste = match dispo.len() {
        0 => "aucune pour le moment".to_string(),
        1 => dispo[0].clone(),
        _ => format!(
            "{} et {}",
            dispo[..dispo.len() - 1].join(", "),
            dispo[dispo.len() - 1]
        ),
    };
    format!(
        "{nom} n'est pas encore modélisé. Les classes disponibles aujourd'hui sont : {liste}. \
         Votre équipement a bien été lu, il n'y a que les sorts qui manquent."
    )
}

/// L'instantané du jeu pour cette classe.
pub fn snapshot_for(class: u32) -> Result<Snapshot, String> {
    let (_, breed) = ruleset_for(class).ok_or_else(|| unsupported_class_message(class))?;
    Snapshot::from_json(crate::donnees::instantane(breed).ok_or_else(|| unsupported_class_message(class))?)
}

pub fn load_ruleset(class: u32) -> Result<Ruleset, String> {
    let (name, _) = ruleset_for(class).ok_or_else(|| unsupported_class_message(class))?;
    let mut ruleset =
        Ruleset::from_yaml(crate::donnees::regles(name).ok_or_else(|| unsupported_class_message(class))?)
            .map_err(|e| e.to_string())?;
    let snapshot = snapshot_for(class)?;
    let merge = ruleset.merge_snapshot(&snapshot);
    if !merge.conflicts.is_empty() {
        return Err(format!(
            "mécaniques et instantané en désaccord : {:#?}",
            merge.conflicts
        ));
    }
    Ok(ruleset)
}

/// Les sorts communs qui invoquent (`data/communs.yaml`), au deck de chaque
/// classe : l'Arakne et le Chaferfu, et leurs variantes.
pub fn sorts_communs() -> &'static [dofus_ruleset::SpellDef] {
    static COMMUNS: std::sync::OnceLock<Vec<dofus_ruleset::SpellDef>> = std::sync::OnceLock::new();
    COMMUNS.get_or_init(|| {
        Ruleset::from_yaml(crate::donnees::COMMUNS).expect("les sorts communs doivent se lire").spells
    })
}

/// Les paires de variantes des sorts communs, une seule de chaque au deck
/// (`spell-variants` 491 et 492).
const VARIANTES_COMMUNES: [(u32, u32); 4] = [(370, 491), (24027, 491), (373, 492), (24028, 492)];

pub fn resolve_build(input: &BuildInput) -> Result<Resolved, String> {
    let catalogue = Catalogue::from_json(crate::donnees::OBJETS)?;
    // Le ruleset dit quels bonus de classe le solveur sait produire. Sans lui,
    // la resolution les ecarte TOUS en promettant que le solveur s'en chargera,
    // et ceux dont la mecanique manque disparaissent des deux cotes.
    let ruleset = load_ruleset(input.class).ok();
    let modelles = ruleset.as_ref().map(bonus_modelises);
    // Un bonus de classe sans son sort se rattache par son nom (l'import de
    // l'application de bureau perd `effectId`) : sinon ses chiffres
    // compteraient en permanence, quand la rotation doit proposer le sort.
    let mut input = input.clone();
    if let Some(rs) = &ruleset {
        for boost in &mut input.boosts {
            if boost.class_id.is_none() || boost.spell_id().is_some() {
                continue;
            }
            let meme = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
            if let Some(id) = rs
                .spells
                .iter()
                .find(|s| meme(&s.name.fr, &boost.name))
                .and_then(|s| s.dofusdb_id)
            {
                boost.effect_id = Some(id.to_string());
            }
        }
    }
    let mut resolu = resolve_with_class_spells(&input, &catalogue, modelles.as_ref());
    // Les effets d'objet qui dépendent du combat ont leur case, comme les
    // bonus de Dofus.
    resolu.bonus_conditionnels.extend(crate::effets_d_objets::bonus_conditionnels(&input.normalise()));
    Ok(resolu)
}

/// Les couples (sort, statistique) qu'un bonus de classe n'a pas besoin de
/// porter, le solveur les produisant lui-même en lançant le sort.
///
/// DofusBook nomme `pu` la Puissance, `deg` un multiplicateur final et `dmg` des
/// dommages plats, les trois formes qu'un état peut prendre ici. Un sort n'est
/// retenu que pour les statistiques qu'il produit vraiment : le Prélude au Fer,
/// sans Puissance au fichier du Forgelance, n'est dans aucun couple, et son bonus
/// se compte.
fn bonus_modelises(ruleset: &dofus_ruleset::Ruleset) -> std::collections::BTreeSet<(u32, String)> {
    use dofus_ruleset::{DamageModifier as D, Effect};
    let mut out = std::collections::BTreeSet::new();
    for spell in &ruleset.spells {
        let Some(id) = spell.dofusdb_id else { continue };
        for effect in &spell.effects {
            let resource = match effect {
                Effect::Gain { resource, .. } => Some(resource),
                Effect::PlayHand { .. } => ruleset.hand.as_ref().map(|main| &main.power),
                _ => None,
            };
            let Some(res) = resource.and_then(|r| ruleset.resource(r)) else {
                continue;
            };
            for m in &res.modifies_damage {
                match m {
                    // La Puissance ne connait pas d'element ; avec un element
                    // c'est un vol de caracteristique, que DofusBook n'offre
                    // pas en bonus.
                    D::Characteristic { element: None, .. } => {
                        out.insert((id, "pu".to_string()));
                    }
                    D::FinalMultiplier { .. } => {
                        out.insert((id, "deg".to_string()));
                    }
                    D::FlatDamage { .. } => {
                        out.insert((id, "dmg".to_string()));
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

pub fn to_engine_build(request: &Request, resolved: &Resolved) -> Build {
    let ecarte = |n: &String| request.bonus_ecartes.contains(n);
    // La Puissance du Sylvestre et du Cauchemar n'est pas ici : elle se joue
    // dans le tour, voir `avec_les_effets_de_dofus`. Le Jaune Ocre et le Rouge
    // Vermeil non plus : ils ne jouent qu'à partir du deuxième tour.
    let de_chaque_tour = |n: &String| !ecarte(n) && !dofus_build::des_le_deuxieme_tour(n);
    Build {
        name: format!("classe {}", request.build.class),
        profile: resolved.profile,
        // Les PA d'un effet de Dofus s'ajoutent ici : la fiche les tient à part
        // pour rester comparable à celle de DofusBook. Un bonus que le joueur a
        // écarté dans l'onglet Rotation ne compte pas.
        base_ap: resolved
            .pa_des_dofus
            .iter()
            .filter(|(n, _)| de_chaque_tour(n))
            .fold(resolved.base_ap, |pa, (_, n)| pa.saturating_add(*n)),
        // Les PM des Dofus, et ceux d'un bonus écarté qui en donne à la place :
        // l'Abyssal sans ennemi au contact.
        base_mp: resolved
            .pm_des_dofus
            .iter()
            .filter(|(n, _)| !ecarte(n))
            .chain(resolved.pm_si_ecarte.iter().filter(|(n, _)| ecarte(n)))
            .fold(resolved.base_mp, |pm, (_, n)| pm.saturating_add(*n)),
        crit_bonus_percent: resolved.crit_bonus_percent,
        modifiers: resolved
            .damage_multipliers
            .iter()
            .filter(|(name, _)| de_chaque_tour(name))
            .map(|(name, percent)| BuildModifier {
                id: name.clone(),
                percent: *percent,
                when: match resolved.tours.get(name) {
                    Some(dofus_build::Tours::Impairs) => When::OddTurns,
                    Some(dofus_build::Tours::Pairs) => When::EvenTurns,
                    None if request.odd_turns_only.iter().any(|o| o == name) => When::OddTurns,
                    None => When::Always,
                },
            })
            .collect(),
        deck: request.deck.clone(),
    }
}

/// Le compteur que la lignée choisie allume, tout le combat, pour une classe
/// qui en a. Une lignée que la classe ne connaît pas n'allume rien.
pub(crate) fn compteur_de_lignee(request: &Request, ruleset: &dofus_ruleset::Ruleset) -> Option<(String, u8)> {
    let id = request.lignee?;
    let lignee = ruleset.lineages.iter().find(|l| l.id == id)?;
    Some((lignee.resource.clone()?, 1))
}

/// Les sorts qu'une lignée seule ouvre, ses sorts ultimes, au niveau `niveau` :
/// leur coût et leur relance sont ceux de ce niveau dans la fiche du jeu.
fn ultimes_au_niveau(ruleset: &mut dofus_ruleset::Ruleset, fiche: &Snapshot, niveau: u8) {
    let ouvertures: Vec<String> = ruleset.lineages.iter().filter_map(|l| l.resource.clone()).collect();
    for sort in &mut ruleset.spells {
        let ultime = matches!(&sort.requires,
            Some(dofus_ruleset::Condition::CasterHas { resource }) if ouvertures.contains(resource));
        let niveau_du_jeu = sort
            .dofusdb_id
            .and_then(|id| fiche.spells.iter().find(|s| s.id == id))
            .and_then(|s| s.levels.iter().find(|l| l.grade == Some(niveau)));
        if let (true, Some(l)) = (ultime, niveau_du_jeu) {
            if let Some(pa) = l.ap_cost {
                sort.ap_cost.base = pa;
            }
            if let Some(relance) = l.min_cast_interval {
                sort.cooldown_turns = relance;
            }
        }
    }
}

/// Combien d'ennemis un scénario admet au plus, déclarés ou posés. Le nombre vit
/// ici seul, et l'interface le lit au lieu de le recopier. Trente : un cercle de
/// rayon 6 couvre quatre-vingt-cinq cases.
pub const MAX_ENNEMIS: u8 = 30;

pub struct Outcome {
    pub resolved: Resolved,
    pub solution: Solution,
    /// Les sorts que le moteur a sortis du deck, avec leur raison : un sort écarté
    /// ne disparaît pas de la rotation sans un mot.
    pub ecartes: Vec<(String, String)>,
    /// Les remarques du calcul lui-même (voir `preparer`), que l'onglet Rotation
    /// affiche ; les hypothèses de l'équipement restent à l'onglet Équipement.
    pub remarques: Vec<String>,
    /// Ce que chaque remarque concerne, dans le même ordre : « Invocations »,
    /// « Équipement », « Arme »…
    pub sujets_des_remarques: Vec<String>,
    /// Les sorts de la rotation dont la zone n'a pas de capacité connue : leur forme
    /// n'est pas décodée, et ils suivent le nombre d'ennemis annoncé sans plafond.
    /// Vide en duel. Forcer une cible serait faux à coup sûr sur un sort « en
    /// zone » : le joueur qui lit un total de zone doit le savoir.
    pub zones_sans_plafond: Vec<String>,
    /// Les sorts joues dont les degats de zone decroissent avec la distance,
    /// ce que ce calculateur n'applique pas. Vide en duel.
    pub zones_degressives: Vec<String>,
    /// Les sorts dont la zone ne se dessine pas, laissés au régime déclaré : un
    /// joueur qui a posé ses ennemis doit savoir lesquels l'ignorent.
    pub placement_ignore: Vec<String>,
    /// Ce que le placement donne, sort par sort, pour la page : la case visée,
    /// la zone et les ennemis touchés, puis ceux qu'aucune zone n'atteint.
    pub placement: Option<serde_json::Value>,
    /// La rotation qui se répète, indépendante de l'horizon demandé.
    pub steady: dofus_engine::SteadyState,
    /// Ce que joue chaque invocation du deck, par sort (« Brise Automnale ×1, un
    /// tour sur 2 ») :
    /// la frise l'écrit sur sa ligne de début de tour.
    pub jeu_des_invocations: BTreeMap<String, String>,
    /// Les sorts du deck, par leur nom, que la position du joueur a écartés.
    pub hors_position: Vec<String>,
    pub seconds: f64,
}

/// Ce que rend une résolution interrompue : la page le compare au message, un
/// arrêt demandé n'étant pas une panne.
pub const ANNULE: &str = "calcul annulé";

/// Demander l'arrêt de la résolution en cours.
///
/// Sans effet s'il n'y en a pas : chaque résolution oublie les arrêts demandés
/// avant elle en démarrant.
pub fn demander_arret() {
    dofus_engine::ARRET.demander();
}

/// Le travail, compté comme [`Engine::sous_budget`], sous lequel une demande dont une
/// mécanique coûteuse est cochée se résout exactement, et une boucle aussi : deux secondes sur
/// un seul cœur.
const BUDGET_EXACT: u64 = 40_000_000;
/// Celui d'une bonne rotation, quand la meilleure en demande plus. Chaque passe de sa finition
/// en reprend la moitié.
const TRAVAIL: u64 = 6 * BUDGET_EXACT;

/// La meilleure rotation si elle tient dans le budget de ce moteur, sinon une bonne, trouvée
/// dans ce travail ; et si c'est la meilleure. Le budget est levé ensuite.
fn exacte_ou_approchee(moteur: &Engine, travail: u64) -> Result<(Solution, bool), String> {
    let exacte = moteur.solve_annulable();
    // Un arrêt demandé s'oublie au départ de la recherche suivante.
    if exacte.is_none() && dofus_engine::ARRET.demande() {
        return Err(ANNULE.to_string());
    }
    moteur.sans_budget();
    let tenait = exacte.is_some();
    let trouvee = exacte.or_else(|| moteur.solve_approchee(travail)).ok_or(ANNULE)?;
    Ok((trouvee, tenait))
}

/// La même recherche sur les seuls sorts que cette rotation joue, puis sur ceux que joue la
/// nouvelle, tant qu'il en tombe : une bonne rotation d'un deck trop large se joue mal par
/// endroits. La meilleure de toutes reste.
fn finir(
    deck: &[String],
    bonne: Solution,
    chercher: impl Fn(&[String]) -> Result<Solution, String>,
) -> Result<Solution, String> {
    let mut deck = deck.to_vec();
    let mut joues = sorts_joues(&bonne);
    let mut meilleure = bonne;
    while deck.iter().any(|s| !joues.contains(s)) {
        deck.retain(|s| joues.contains(s));
        let finie = chercher(&deck)?;
        joues = sorts_joues(&finie);
        if finie.total > meilleure.total {
            meilleure = finie;
        }
    }
    Ok(meilleure)
}

/// Les sorts que cette rotation joue, par leur identifiant.
fn sorts_joues(rotation: &Solution) -> std::collections::BTreeSet<String> {
    rotation.turns.iter().flat_map(|t| t.casts.iter()).map(|c| c.id.clone()).collect()
}

/// Les effets de Dofus qui se jouent dans le tour, greffés aux règles de la
/// classe le temps d'une rotation : la fiche du build ne sait porter qu'une
/// Puissance fixe, eux demandent un état.
///
/// * L'Éternel Cauchemar (Dofus du Cauchemar) : +100 Puissance pour un tour
///   quand le porteur inflige des dommages de poussée, « uniquement sur les
///   coups qui suivent la poussée ». Chaque sort qui pousse le donne, les tours
///   où les poussées butent contre un obstacle ; le coup qui pousse ne le prend
///   pas.
/// * L'Œil du Cauchemar, le même Dofus : +10 % de dommages finaux pour le
///   reste du tour, « si le porteur déclenche les 2 effets dans le même tour »,
///   la poussée et le fait d'être « désenvoûté ou entravé ». Un ennemi qui
///   entrave, le joueur le déclare par sa case ; les sorts du porteur qui
///   l'entravent (`entravants`, lus dans la donnée), la rotation les joue, et
///   l'Œil part au second des deux déclencheurs, dans un ordre ou dans l'autre.
/// * Le Garde Champêtre (Dofus Sylvestre) : +8 Puissance par PM utilisé, pour
///   deux tours, donc ceux du tour précédent compris ; deux crans au plus, la
///   limite de cumul du jeu n'étant pas connue.
///
/// Un état ne se greffe que s'il reste de la place sous le plafond de
/// compteurs du moteur ; sinon la rotation s'en passe, et le dit.
fn avec_les_effets_de_dofus(
    mut ruleset: Ruleset,
    request: &Request,
    resolved: &Resolved,
    entravants: &[u32],
) -> Result<(Ruleset, Vec<String>, Option<String>), String> {
    let mut notes = Vec::new();
    if request.poussees_bloquees && resolved.puissance_si_poussee > 0 {
        let declare = request.bonus_inclus.iter().any(|b| b == dofus_build::OEIL_DU_CAUCHEMAR);
        let entrave_son_lanceur = |s: &dofus_ruleset::SpellDef| s.dofusdb_id.is_some_and(|id| entravants.contains(&id));
        // Déclaré, l'Œil ne dépend plus que de la poussée : l'entrave de la
        // classe n'ajoute rien.
        let par_ses_sorts: Vec<String> =
            if declare { Vec::new() } else { ruleset.spells.iter().filter(|s| entrave_son_lanceur(s)).map(|s| s.name.fr.clone()).collect() };
        let pour_un_tour = serde_json::json!({ "turns": 0, "refresh": "on_apply", "on_expire": "reset_to_default" });
        let etat = |id: &str, effets: serde_json::Value| {
            serde_json::json!({
                "id": id, "scope": "caster", "max": 1, "default": 0, "monotone": "increasing",
                "duration": pour_un_tour, "modifies_damage": effets,
            })
        };
        let mut etats = vec![etat(
            "eternel_cauchemar",
            serde_json::json!([{ "kind": "characteristic", "amount": resolved.puissance_si_poussee }]),
        )];
        let oeil = declare || !par_ses_sorts.is_empty();
        if oeil {
            etats.push(etat(
                "oeil_du_cauchemar",
                serde_json::json!([{ "kind": "final_multiplier", "percent": 110, "finaux": true }]),
            ));
        }
        if !par_ses_sorts.is_empty() {
            etats.push(etat("bouclier_bontarien", serde_json::json!([])));
        }
        // Tout ou rien : un Œil sans l'état qu'il attend ne se déclencherait
        // jamais, ou toujours.
        if ruleset.resources.len() + etats.len() > dofus_engine::MAX_RESOURCES {
            notes.push(
                "les états du Dofus Cauchemar n'ont pas trouvé de place sous le plafond de compteurs \
                 du moteur : la rotation s'en passe"
                    .to_string(),
            );
        } else {
            for e in etats {
                ruleset.resources.push(serde_json::from_value(e).map_err(|e| e.to_string())?);
            }
            let gain = |resource: &str, bute: bool, si_le_lanceur_a: Option<&str>| -> Result<dofus_ruleset::Effect, String> {
                let mut g = serde_json::json!({ "effect": "gain", "resource": resource, "on_push_damage": bute });
                if let Some(r) = si_le_lanceur_a {
                    g["requires"] = serde_json::json!({ "kind": "caster_has", "resource": r });
                }
                serde_json::from_value(g).map_err(|e| e.to_string())
            };
            for sort in ruleset.spells.iter_mut() {
                let pousse = !sort.pushes.is_empty();
                let entrave = !par_ses_sorts.is_empty() && entrave_son_lanceur(sort);
                let mut gains = Vec::new();
                if pousse {
                    gains.push(gain("eternel_cauchemar", true, None)?);
                }
                if entrave {
                    gains.push(gain("bouclier_bontarien", false, None)?);
                }
                // L'Œil part avec le second déclencheur du tour.
                match (pousse, entrave) {
                    (true, _) if declare => gains.push(gain("oeil_du_cauchemar", true, None)?),
                    (true, true) => {
                        gains.push(gain("oeil_du_cauchemar", true, None)?);
                        gains.push(gain("oeil_du_cauchemar", false, Some("eternel_cauchemar"))?);
                    }
                    (true, false) if oeil => {
                        gains.push(gain("oeil_du_cauchemar", true, Some("bouclier_bontarien"))?)
                    }
                    (false, true) => gains.push(gain("oeil_du_cauchemar", false, Some("eternel_cauchemar"))?),
                    _ => {}
                }
                sort.effects.extend(gains.iter().cloned());
                for mode in &mut sort.modes {
                    mode.effects.extend(gains.iter().cloned());
                }
            }
            if !par_ses_sorts.is_empty() {
                notes.push(format!(
                    "Œil du Cauchemar : {} vous entrave (retrait de PA, de PM ou de Portée sur vous-même, \
                     d'après la donnée du jeu) ; avec une poussée dans le même tour, +10 % de dommages \
                     finaux pour le reste du tour",
                    par_ses_sorts.join(", ")
                ));
            }
        }
    }
    let mut greffer = |ruleset: &mut Ruleset, etat: serde_json::Value| -> Result<bool, String> {
        if ruleset.resources.len() >= dofus_engine::MAX_RESOURCES {
            notes.push(format!(
                "l'état `{}` n'a pas trouvé de place sous le plafond de compteurs du moteur : \
                 la rotation s'en passe",
                etat["id"]
            ));
            return Ok(false);
        }
        ruleset.resources.push(serde_json::from_value(etat).map_err(|e| e.to_string())?);
        Ok(true)
    };
    let pm = request.pm_depenses.unwrap_or(0).min(resolved.base_mp);
    if resolved.puissance_par_pm > 0 && request.geste_par_geste {
        // Un cran par PM du tour et du précédent.
        greffer(&mut ruleset, serde_json::json!({
            "id": "garde_champetre",
            "scope": "caster",
            "max": 2 * to_engine_build(request, resolved).base_mp,
            "default": 0,
            "monotone": "increasing",
            "modifies_damage": [{ "kind": "characteristic", "amount": resolved.puissance_par_pm }],
        }))?;
    } else if resolved.puissance_par_pm > 0 && pm > 0 {
        greffer(&mut ruleset, serde_json::json!({
            "id": "garde_champetre",
            "scope": "caster",
            "max": 2,
            "default": 0,
            "monotone": "increasing",
            "gain_per_turn": 1,
            "modifies_damage": [{ "kind": "characteristic", "amount": resolved.puissance_par_pm * i32::from(pm) }],
        }))?;
    }
    // Le Jaune Ocre et le Rouge Vermeil, « à chaque début de tour, s'il n'a
    // subi aucune attaque ennemie depuis son précédent tour de jeu » : la cible
    // passive l'assure, mais le premier tour n'a pas de tour précédent. L'état
    // s'acquiert à la fin du premier tour.
    let garde = |n: &String| dofus_build::des_le_deuxieme_tour(n) && !request.bonus_ecartes.contains(n);
    let identifiant = |nom: &str| nom.to_lowercase().replace(' ', "_");
    let mut des_le_deuxieme = Vec::new();
    for (nom, pa) in resolved.pa_des_dofus.iter().filter(|(n, _)| garde(n)) {
        let etat = serde_json::json!({
            "id": identifiant(nom), "scope": "caster", "max": 1, "default": 0, "monotone": "increasing",
            "gain_at_turn_end": 1, "grants_ap": pa,
        });
        if greffer(&mut ruleset, etat)? {
            des_le_deuxieme.push(format!("{nom} (+{pa} PA)"));
        }
    }
    for (nom, pourcent) in resolved.damage_multipliers.iter().filter(|(n, _)| garde(n)) {
        let etat = serde_json::json!({
            "id": identifiant(nom), "scope": "caster", "max": 1, "default": 0, "monotone": "increasing",
            "gain_at_turn_end": 1,
            "modifies_damage": [{ "kind": "final_multiplier", "percent": pourcent, "finaux": true }],
        });
        if greffer(&mut ruleset, etat)? {
            des_le_deuxieme.push(format!("{nom} (+{} % de dommages finaux)", pourcent.saturating_sub(100)));
        }
    }
    // À part : l'interface la place sous le tour 1, qu'elle explique.
    let au_tour_1 = (!des_le_deuxieme.is_empty()).then(|| {
        format!("{} : à partir du deuxième tour, le premier n'ayant pas de tour précédent", des_le_deuxieme.join(", "))
    });
    Ok((ruleset, notes, au_tour_1))
}

/// Plombage, lancé sur une bombe, redéclenche le mur de bombes où se tient la
/// cible, deux fois par tour au plus (ses deux lancers) : un mode « sur une
/// bombe », qui partage les lancers du sort, ouvert dès que deux bombes sont
/// placées. La Rotation ne pose pas de bombes sur un plateau : le mur est celui
/// que le joueur déclare.
///
/// Le mur frappe aussi de lui-même la cible qui s'y tient : au début de chacun
/// de ses tours, à la base hors du tour du lanceur ; quand il se forme sur elle
/// (la pose qui porte les bombes à deux) et, si le joueur le déclare, quand un
/// sort la déplace dans le mur, à la base du tour du lanceur.
fn avec_le_mur_de_bombes(
    mut ruleset: Ruleset,
    request: &Request,
    niveau: u32,
    classe: u32,
) -> Result<(Ruleset, Vec<String>), String> {
    // Un deck sans bombe ne tend aucun mur.
    if ruleset.resource("bombes_en_portee").is_none() {
        return Ok((ruleset, Vec::new()));
    }
    let mur = request.mur_de_bombes.clone().unwrap_or_default();
    let mode: dofus_ruleset::ModeDef = serde_json::from_value(serde_json::json!({
        "name": { "fr": "sur une bombe", "en": "on a bomb" },
        "requires": { "kind": "at_least", "scope": "caster", "resource": "bombes_en_portee", "amount": 2 },
        "lines": [mur.ligne_de_plombage(niveau)?],
        "effects": [{ "effect": "damage" }],
    }))
    .map_err(|e| e.to_string())?;
    let plombage = ruleset
        .spells
        .iter_mut()
        .find(|s| s.id == "plombage")
        .ok_or("le Roublard n'a plus de Plombage dans ses règles")?;
    plombage.mode_name = Some(dofus_ruleset::Localised { fr: "sur un ennemi".into(), en: "on an enemy".into() });
    plombage.modes.push(mode);

    // Les sorts qui déplacent l'ennemi : poussée, attirance, échange de place,
    // lus dans la donnée (effets 5, 6, 8, 1021, 1041 à 1043 sur une cible « A »).
    const DEPLACEMENTS: [u32; 7] = [5, 6, 8, 1021, 1041, 1042, 1043];
    let deplacent: Vec<u32> = snapshot_for(classe)?
        .spells
        .iter()
        .filter(|s| {
            s.levels.iter().max_by_key(|l| l.grade).is_some_and(|l| {
                l.other_effects
                    .iter()
                    .any(|e| DEPLACEMENTS.contains(&e.id) && e.target.as_deref().unwrap_or("").contains('A'))
            })
        })
        .map(|s| s.id)
        .collect();
    let declare = ruleset.resources.iter().any(|r| r.id == "cible_bougee_dans_le_mur");
    let mut deplaceurs = Vec::new();
    for sort in &mut ruleset.spells {
        let pose = sort
            .effects
            .iter()
            .any(|e| matches!(e, dofus_ruleset::Effect::Gain { resource, .. } if resource == "bombes_en_portee"));
        if pose {
            sort.tags.push("pose_de_bombe".into());
        }
        if declare && sort.dofusdb_id.is_some_and(|id| deplacent.contains(&id)) {
            sort.tags.push("deplace_la_cible".into());
            deplaceurs.push(sort.name.fr.clone());
        }
    }
    let effet = |e: serde_json::Value| -> Result<dofus_ruleset::StateEffect, String> {
        serde_json::from_value(e).map_err(|e| e.to_string())
    };
    let deux_bombes = serde_json::json!({ "kind": "at_least", "scope": "caster", "resource": "bombes_en_portee", "amount": 2 });
    let mut detentes = vec![
        effet(serde_json::json!({
            "trigger": "turn_start", "requires": deux_bombes, "lines": [mur.ligne_du_mur(niveau, false)?],
        }))?,
        effet(serde_json::json!({
            "trigger": "spell_tagged", "tag": "pose_de_bombe", "spends": 0,
            "requires": { "kind": "exactly", "resource": "bombes_en_portee", "amount": 2 },
            "lines": [mur.ligne_du_mur(niveau, true)?],
        }))?,
    ];
    if declare {
        detentes.push(effet(serde_json::json!({
            "trigger": "spell_tagged", "tag": "deplace_la_cible", "spends": 0,
            "requires": { "kind": "all", "all": [deux_bombes, { "kind": "caster_has", "resource": "cible_bougee_dans_le_mur" }] },
            "lines": [mur.ligne_du_mur(niveau, true)?],
        }))?);
    }
    ruleset
        .resources
        .iter_mut()
        .find(|r| r.id == "bombes_en_portee")
        .ok_or("le Roublard n'a plus de bombes dans ses règles")?
        .while_present
        .extend(detentes);
    let mut notes = vec![
        format!(
            "Plombage sur une bombe : il redéclenche le mur de {}, chaque bombe montée d'un cran, \
             dès que deux bombes sont bien placées ; sans critique, comme toute bombe",
            mur.en_clair()
        ),
        "Votre mur de bombes frappe aussi la cible au début de chacun de ses tours, à la base hors de votre \
         tour, et quand il se forme sur elle, à la base de votre tour"
            .to_string(),
    ];
    if request.etats_declares.get("cible_bougee_dans_le_mur").is_some_and(|v| *v > 0) {
        notes.push(format!(
            "Vos déplacements gardent la cible dans le mur : il la frappe à chacun ({})",
            deplaceurs.join(", ")
        ));
    }
    Ok((ruleset, notes))
}

/// Ce qui retire cette invocation rend aussi ses places.
fn rendre_la_place(effets: &mut Vec<dofus_ruleset::Effect>, invoquee: &str, places: u8) {
    use dofus_ruleset::Effect::{Consume, Reset};
    for k in (0..effets.len()).rev() {
        if let Reset { resource, requires } = &effets[k] {
            if resource == invoquee {
                let (resource, requires) = ("invocations_en_jeu".to_string(), requires.clone());
                effets.insert(k, Consume { resource, amount: places, requires, sur: None });
            }
        }
    }
}

/// Les % de dommages finaux que les réglages du joueur donnent à l'invocation de ce sort.
fn finaux_d_une_invocation(ruleset: &Ruleset, sort: &str, declares: &BTreeMap<String, u8>) -> u32 {
    let du_sort = |r: &&dofus_ruleset::ResourceDef| r.finaux_des_invocations.iter().any(|s| s == sort);
    let donnes = |r: &dofus_ruleset::ResourceDef| r.finaux(declares.get(&r.id).copied().unwrap_or(r.default));
    ruleset.resources.iter().filter(du_sort).map(donnes).sum()
}

/// Les invocations jouent leur tour dans la rotation : une fois invoquée,
/// chacune joue à chaque tour la meilleure combinaison de ses attaques que ses PA
/// permettent, dès le tour qui suit son invocation, à la part des
/// caractéristiques de l'invocateur qu'elle reçoit, sans aucun % ni dommage
/// critique.
///
/// Un compteur par invocation du deck frappe en début de tour autant de fois
/// qu'il y a d'invocations de ce type en jeu ; un compteur partagé ferme les
/// sorts d'invocation au plafond du build (le total « Invocations » de la fiche,
/// ou 1 sans équipement importé).
///
/// Les invocations communes (`data/communs.yaml`) aussi : l'Arakne, le Chaferfu
/// et leurs variantes, chacune tirant un monstre à 80 % et l'autre de sa paire
/// à 20 %. Le Pacte Bestial ne les sacrifie pas, Cortège Sauvage ne les tue
/// pas, et Piqûre Motivante ne se donne qu'aux invocations de l'Osamodas.
///
/// Les sorts de l'Osamodas qui s'en servent : le Pacte Bestial les sacrifie,
/// Piqûre Motivante donne 2 PA à l'une d'elles pendant trois tours, le Martinet
/// les fait attaquer à 50 %.
fn avec_les_invocations(
    mut ruleset: Ruleset,
    request: &Request,
    build: &dofus_build::BuildInput,
    resolved: &Resolved,
) -> Result<(Ruleset, Vec<String>), String> {
    use crate::invocations::{dons_en_clair, pa_de, tour_de_l_invocation, AttaqueJouee, LigneJouee};
    let mut notes = Vec::new();
    let releve = crate::invocations::releve();
    // Une attaque d'invocation, au taux propre de l'attaque plus le critique du
    // build, frappant une fois par invocation de ce type en jeu.
    let ligne = |l: &LigneJouee, taux_de_base: u8, facteur: i64, compteur: Option<&str>, reduction: Option<u32>| {
        let taux = dofus_engine::taux_critique(i32::from(taux_de_base), resolved.crit_bonus_percent).permille() / 10;
        let mut l = serde_json::json!({
            "element": l.element,
            "normal": [l.normal.0, l.normal.1],
            "critical": [l.critique.0, l.critique.1],
            "invocation": facteur,
            "taux_critique": taux,
        });
        if let Some(c) = compteur {
            l["repeats_per"] = serde_json::json!([c]);
        }
        if let Some(r) = reduction {
            l["facteur"] = serde_json::json!(r);
        }
        l
    };
    // Un lancer d'attaque : toutes ses lignes, au taux de l'attaque.
    let lignes_d_attaque = |a: &AttaqueJouee, facteur: i64, compteur: Option<&str>, reduction: Option<u32>| {
        a.lignes.iter().map(|l| ligne(l, a.taux_critique, facteur, compteur, reduction)).collect::<Vec<_>>()
    };
    // Une attaque à relance ne part pas à chaque tour : chaque tour en porte sa
    // part (voir `invocations::part_par_tour`).
    let lignes_du_tour =
        |tour: &[AttaqueJouee], facteur: i64, compteur: Option<&str>, vie: Option<u8>| -> Vec<serde_json::Value> {
            tour.iter()
                .flat_map(|a| {
                    let part = (a.relance >= 2).then(|| crate::invocations::part_par_tour(a.relance, vie));
                    (0..a.coups).flat_map(|_| lignes_d_attaque(a, facteur, compteur, part)).collect::<Vec<_>>()
                })
                .collect()
        };
    let en_clair = crate::invocations::en_clair;

    // Les créatures de l'Osamodas, que le Pacte Bestial sacrifie : les
    // monstres 8070 à 8081, visés par famille aux rangs 1 et 4 de son
    // sous-sort 32557. Les Esprits n'en sont pas, et n'ont pas d'attaque
    // relevée.
    const CREATURES_OSAMODAS: std::ops::RangeInclusive<u32> = 8070..=8081;
    /// Une invocation du deck, et ce qu'elle joue.
    struct Jouee {
        i: usize,
        nom: String,
        rang: &'static crate::invocations::Rang,
        facteur: i64,
        tour: Vec<AttaqueJouee>,
        /// Le palier d'une créature de l'Osamodas, que le Pacte sacrifie.
        palier: Option<u8>,
        /// Une invocation commune à toutes les classes.
        commune: bool,
        /// L'autre monstre qu'un sort commun invoque : sa chance, son nom, sa
        /// part des caractéristiques et son tour.
        autre: Option<(u8, String, i64, Vec<AttaqueJouee>)>,
        /// Les tours qu'elle joue avant que le sort ne la retire, quand il le
        /// fait : voir [`duree_de_vie`].
        vie: Option<u8>,
        /// Son coût en points d'invocation : les places qu'elle prend, 3 pour
        /// le Craquolosse, aucune pour une invocation statique.
        pi: u8,
    }
    let instantane = snapshot_for(build.class).ok();
    let mut jouees: Vec<Jouee> = Vec::new();
    // Les invocations sans attaque à jouer (coût en PA inconnu ou PA
    // insuffisants) : une seule remarque les nomme toutes.
    let mut sans_attaque: Vec<String> = Vec::new();
    // Celles que les règles comptent sans attaque, et les places qu'elles prennent.
    let mut statiques: Vec<(usize, u8)> = Vec::new();
    for (i, sort) in ruleset.spells.iter().enumerate() {
        if !request.deck.contains(&sort.id) {
            continue;
        }
        let Some(invocation) = sort.dofusdb_id.and_then(|id| {
            releve.invocations.iter().find(|v| v.sort == id && (v.classe == build.class || v.classe == 0))
        }) else {
            continue;
        };
        // Les tourelles du Steamer ont leur propre modèle, à paliers.
        if invocation.monstre.is_some_and(|m| TOURELLES_DU_STEAMER.contains(&m)) {
            continue;
        }
        let Some(rang) = crate::invocations::rang_au_niveau(invocation, build.level) else { continue };
        let facteur = crate::invocations::facteur(invocation.classe, rang.pi);
        let tour = tour_de_l_invocation(rang, &resolved.profile, facteur, pa_de(rang), &[]);
        if tour.is_empty() {
            // Celle qui ne fait que donner un bonus l'a dans les règles, sous son nom.
            if ruleset.resource(&sort.id).is_none() {
                sans_attaque.push(sort.name.fr.clone());
            } else if let Some(pi) = rang.pi.filter(|pi| *pi > 0) {
                statiques.push((i, pi));
            }
            continue;
        }
        let nom = rang.nom.clone().unwrap_or_else(|| invocation.nom.clone());
        // Le palier d'une créature, qui fixe ce que son sacrifice rapporte.
        let palier = rang.pi.filter(|_| invocation.monstre.is_some_and(|m| CREATURES_OSAMODAS.contains(&m)));
        let autre = invocation.autre.and_then(|a| {
            let entree = releve.invocations.iter().find(|v| v.classe == 0 && v.monstre == Some(a.monstre))?;
            let rang = crate::invocations::rang_au_niveau(entree, build.level)?;
            let facteur = crate::invocations::facteur(entree.classe, rang.pi);
            let tour = tour_de_l_invocation(rang, &resolved.profile, facteur, pa_de(rang), &[]);
            Some((a.chance, rang.nom.clone().unwrap_or_else(|| entree.nom.clone()), facteur, tour))
        });
        // Une attaque qui la sacrifie la retire dès son premier tour.
        let vie = if tour.iter().any(|a| a.sacrifie) {
            Some(1)
        } else {
            sort.dofusdb_id.zip(invocation.monstre).and_then(|(id, monstre)| duree_de_vie(instantane.as_ref()?, id, monstre))
        };
        let pi = rang.pi.unwrap_or(1);
        jouees.push(Jouee { i, nom, rang, facteur, tour, palier, commune: invocation.classe == 0, autre, vie, pi });
    }
    if let Some((dernier, debut)) = sans_attaque.split_last() {
        let noms = if debut.is_empty() { dernier.clone() } else { format!("{} et {dernier}", debut.join(", ")) };
        let frappe = if debut.is_empty() { "ne frappe" } else { "ne frappent" };
        notes.push(format!("{frappe} pas, faute d'attaque à jouer : {noms}"));
    }
    if jouees.is_empty() {
        return Ok((ruleset, notes));
    }
    let plafond = plafond_d_invocations(resolved);
    let osamodas = build.class == 2;
    let dans_le_deck = |id: &str| request.deck.iter().any(|s| s == id);
    let piqure = osamodas && ruleset.spells.iter().any(|s| s.id == "piqure_motivante");
    // Le Pacte Bestial et Cortège Sauvage, quand le deck les porte : voir
    // `bestial` et `cortege_sauvage` dans les règles de l'Osamodas.
    let pacte = osamodas && dans_le_deck("pacte_bestial") && ruleset.resources.iter().any(|r| r.id == "bestial");
    let cortege = osamodas
        && dans_le_deck("cortege_sauvage")
        && ruleset.resources.iter().any(|r| r.id == "cortege_sauvage_morts");
    // Cortège Sauvage donne 3 Invocations de plus, deux tours durant.
    let en_jeu_au_plus = plafond + if cortege { 3 } else { 0 };
    // Les places : un compteur partagé, un par invocation, un pour Piqûre
    // Motivante, un pour les places de Cortège Sauvage ; une détente par
    // invocation, une pour Piqûre Motivante.
    let detentes: usize = ruleset.resources.iter().map(|r| r.while_present.len()).sum();
    let en_plus = usize::from(piqure);
    // Une attaque donne un bonus aux alliés de sa zone : au joueur de dire s'il s'y tient.
    let dans_le_souffle = request.etats_declares.get("souffle_du_dragonnet").is_some_and(|v| *v > 0);
    let don_d_attaque = |rang, tour: &[AttaqueJouee]| {
        crate::invocations::don_d_attaque(rang, tour).filter(|_| dans_le_souffle)
    };
    let souffles = jouees.iter().filter(|j| don_d_attaque(j.rang, &j.tour).is_some()).count();
    // Les places que rendent les invocations parties : un compteur de plus.
    let rendues = usize::from(jouees.iter().any(|j| j.vie.is_some()));
    let place = dofus_engine::MAX_RESOURCES
        .saturating_sub(ruleset.resources.len() + 1 + usize::from(cortege) + en_plus + rendues + souffles)
        .min(dofus_engine::MAX_STATE_TRIGGERS.saturating_sub(detentes + en_plus));
    if jouees.len() > place {
        notes.push(format!(
            "{} invocations du deck n'ont pas trouvé de place sous les plafonds du moteur : la rotation s'en passe",
            jouees.len() - place
        ));
        jouees.truncate(place);
    }
    if jouees.is_empty() {
        return Ok((ruleset, notes));
    }
    let effet = |e: serde_json::Value| -> Result<dofus_ruleset::Effect, String> {
        serde_json::from_value(e).map_err(|e| e.to_string())
    };
    // Sous Cortège Sauvage, « toutes les invocations Osamodas meurent au début
    // du tour du lanceur » : après avoir joué le leur.
    let mortel = |mut r: serde_json::Value| {
        if cortege {
            r["reset_at_turn_start_while"] = serde_json::json!("cortege_sauvage_morts");
        }
        r
    };
    // Moins il y en a, mieux c'est : une place prise peut manquer à une meilleure invocation.
    // Sans ordre quand Piqûre Motivante en demande une.
    let mut en_jeu = serde_json::json!({
        "id": "invocations_en_jeu", "scope": "caster", "max": en_jeu_au_plus, "default": 0,
        "monotone": if piqure { "none" } else { "decreasing" },
    });
    // Une invocation que son sort retire rend sa place au début du tour qui
    // suit son dernier : une place par invocation partie.
    if jouees.iter().any(|j| j.vie.is_some()) {
        en_jeu["lose_at_turn_start_while"] = serde_json::json!(PLACES_RENDUES);
        ruleset.resources.push(
            serde_json::from_value(serde_json::json!({
                "id": PLACES_RENDUES, "scope": "caster", "max": en_jeu_au_plus, "default": 0,
                "duration": { "turns": 0, "refresh": "on_apply", "on_expire": "reset_to_default" },
            }))
            .map_err(|e| e.to_string())?,
        );
    }
    ruleset.resources.push(serde_json::from_value(mortel(en_jeu)).map_err(|e| e.to_string())?);
    if cortege {
        ruleset.resources.push(
            serde_json::from_value(serde_json::json!({
                "id": "places_d_invocation", "scope": "caster", "max": en_jeu_au_plus, "default": plafond,
                "monotone": "increasing",
                "duration": { "turns": 1, "refresh": "on_apply", "on_expire": "reset_to_default" },
            }))
            .map_err(|e| e.to_string())?,
        );
        if let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == "cortege_sauvage") {
            sort.effects.push(effet(serde_json::json!({
                "effect": "gain", "resource": "places_d_invocation", "amount": 3,
            }))?);
        }
    }
    // Le Pacte Bestial « sacrifie toutes ses présentes et futures invocations
    // Osamodas » : son lancer les retire, et tant qu'il tient, une invocation
    // lancée est sacrifiée aussitôt. Chaque sacrifice rend 3 % de dommages
    // finaux par palier de PI pour trois tours, et relance l'état et ses PA
    // pour trois tours.
    let hors_bestial = serde_json::json!({ "kind": "exactly", "resource": "bestial", "amount": 0 });
    let sous_bestial = serde_json::json!({ "kind": "caster_has", "resource": "bestial" });
    // Les charges différées des règles : le moteur en tient `MAX_SCHEDULES`.
    let mut charges = ruleset
        .spells
        .iter()
        .flat_map(|s| &s.effects)
        .filter(|e| matches!(e, dofus_ruleset::Effect::Schedule { .. } | dofus_ruleset::Effect::ScheduleGain { .. }))
        .count();
    for j in &jouees {
        let id = format!("invocation_{}", ruleset.spells[j.i].id);
        // Une attaque à relance, sur une invocation qui vit un nombre connu de
        // tours, part à ses tours de lancer : au premier, puis tous les
        // `relance` tours, chacun une charge différée posée au lancer du sort.
        // Faute de place pour ces charges, chaque tour porte sa part.
        let lancers_differes: Vec<(&AttaqueJouee, u8)> = match (j.vie, &j.autre) {
            (Some(v), None) if !(pacte && !j.commune) => j
                .tour
                .iter()
                .filter(|a| a.relance >= 2)
                .flat_map(|a| (0..v.div_ceil(a.relance)).map(move |k| (a, 1 + k * a.relance)))
                .collect(),
            _ => Vec::new(),
        };
        let differes =
            !lancers_differes.is_empty() && charges + lancers_differes.len() <= dofus_engine::MAX_SCHEDULES;
        let a_chaque_tour: Vec<AttaqueJouee> =
            j.tour.iter().filter(|a| !differes || a.relance < 2).cloned().collect();
        // Un sort commun tire l'un de deux monstres : le tour de chacun, en
        // tirage, à sa chance.
        let mut lignes = match &j.autre {
            None => lignes_du_tour(&a_chaque_tour, j.facteur, Some(&id), j.vie),
            Some((chance, _, facteur_autre, tour_autre)) => {
                let issues = [(0, 100 - *chance, &j.tour, j.facteur), (1, *chance, tour_autre, *facteur_autre)];
                let mut lignes = Vec::new();
                for (issue, chance, tour, facteur) in issues {
                    for mut l in lignes_du_tour(tour, facteur, Some(&id), j.vie) {
                        l["tirage"] = serde_json::json!(id);
                        l["issue"] = serde_json::json!(issue);
                        l["chance"] = serde_json::json!(chance);
                        lignes.push(l);
                    }
                }
                lignes
            }
        };
        // Les % de dommages finaux d'un réglage, pour celles qui les prennent aussi.
        let finaux = finaux_d_une_invocation(&ruleset, &ruleset.spells[j.i].id, &request.etats_declares);
        for l in lignes.iter_mut().filter(|_| finaux > 0) {
            l["facteur"] = serde_json::json!(l["facteur"].as_u64().unwrap_or(100) * u64::from(100 + finaux) / 100);
        }
        // Ce qu'elle joue, que la frise écrit sur sa ligne de début de tour :
        // sans cela, ses frappes s'y lisent comme un poison.
        let joue = match &j.autre {
            None => en_clair(&j.tour),
            Some((_, _, _, tour_autre)) => format!("{} ou {}", en_clair(&j.tour), en_clair(tour_autre)),
        };
        // Celle que son sort retire empêche jusque-là de la relancer : sans ordre.
        let mut compteur = serde_json::json!({
            "id": id, "scope": "caster", "max": en_jeu_au_plus, "default": 0,
            "monotone": if j.vie.is_some() { "none" } else { "increasing" },
            "while_present": if lignes.is_empty() {
                serde_json::json!([])
            } else {
                serde_json::json!([{ "trigger": "turn_start", "lines": lignes }])
            },
            "note": joue,
        });
        // Elle joue `vie` tours, au début de ceux qui suivent son invocation,
        // puis le sort la retire et sa place se libère (voir `DurationDef::turns`
        // pour l'écriture `vie - 1`).
        if let Some(vie) = j.vie {
            compteur["duration"] = serde_json::json!({
                "turns": vie - 1, "refresh": "on_apply", "on_expire": "reset_to_default", "then_gain": PLACES_RENDUES,
            });
        }
        // Ce que toutes celles en jeu donnent ensemble à leur invocateur.
        let presents = || j.rang.dons.iter().filter(|d| d.attaque.is_none());
        if let Some(don) = presents().next() {
            compteur["paliers"] = (1..=en_jeu_au_plus)
                .map(|n| presents().filter_map(|d| d.modificateur(n)).collect::<Vec<_>>())
                .collect();
            notes.push(format!(
                "{} : {} tant que l'invocation est en jeu{}",
                j.nom,
                dons_en_clair(presents()),
                don.cumuls.map(|c| format!(", {c} fois au plus")).unwrap_or_default(),
            ));
        }
        let ordre = compteur["monotone"].clone();
        ruleset.resources.push(
            serde_json::from_value(if j.commune { compteur } else { mortel(compteur) }).map_err(|e| e.to_string())?,
        );
        // Le Roquet, au contact de la Proie, la mord une fois par sort de dégâts et par coup de
        // Vertèbre. Sans sort qui la désigne, il ne mord pas.
        let proie = ruleset.resource("proie").is_some();
        if let Some((force, attaque)) = j.rang.replique.filter(|_| proie).zip(j.tour.first()) {
            let moitie = |(a, b): (i32, i32)| (a / 2, b / 2);
            let morsures = |fois: &str| -> Vec<serde_json::Value> {
                let morsure = |l: &crate::invocations::LigneJouee| {
                    serde_json::json!({
                        "element": l.element, "normal": moitie(l.normal), "critical": moitie(l.critique),
                        "taux_critique": attaque.taux_critique, "invocation": 0, "puissance_propre": force,
                        "repeats_per": [fois],
                    })
                };
                attaque.lignes.iter().map(morsure).collect()
            };
            let mut au_lancer = Vec::new();
            for mut l in morsures(&id) {
                l["active_at"] = serde_json::json!({ "resource": "proie", "exactly": 1 });
                au_lancer.push(serde_json::from_value::<dofus_ruleset::LineDef>(l).map_err(|e| e.to_string())?);
            }
            for s in ruleset.spells.iter_mut().filter(|s| s.tags.iter().any(|t| t == "accrocs")) {
                s.lines.extend(au_lancer.iter().cloned());
            }
            let au_poison = serde_json::from_value(serde_json::json!({
                "trigger": "turn_start", "lines": morsures("vertebre"),
                "requires": { "kind": "all", "all": [
                    { "kind": "target_has", "resource": "proie" }, { "kind": "caster_has", "resource": id },
                ] },
            }))
            .map_err(|e| e.to_string())?;
            if let Some(r) = ruleset.resources.iter_mut().find(|r| r.id == "vertebre") {
                r.while_present.push(au_poison);
            }
            notes.push(format!("{} : supposé au contact de la Proie, il la mord une fois par sort de dégâts", j.nom));
        }
        // Elle joue après son invocateur : ce que son attaque lui donne sert dès son tour suivant.
        if let Some((don, attaque)) = don_d_attaque(j.rang, &j.tour) {
            let duree = don.duree.unwrap_or(1);
            ruleset.resources.push(
                serde_json::from_value(serde_json::json!({
                    "id": format!("don_{}", ruleset.spells[j.i].id), "name": { "fr": attaque, "en": attaque },
                    "scope": "caster", "max": 1, "default": 0, "monotone": ordre,
                    "duration": { "turns": duree - 1, "refresh": "on_apply", "on_expire": "reset_to_default" },
                    "copies_at_turn_end": id,
                    "modifies_damage": don.modificateur(1).into_iter().collect::<Vec<_>>(),
                }))
                .map_err(|e| e.to_string())?,
            );
            notes.push(format!(
                "{} : {} pour vos {duree} tours suivants, à chaque {attaque}",
                j.nom,
                don.en_clair()
            ));
        }
        let sort = &mut ruleset.spells[j.i];
        // Une seule à la fois : relancée pendant qu'elle joue encore, la durée
        // repartirait pour toutes celles de ce type.
        if j.vie.is_some() {
            sort.blocked_by.get_or_insert_with(|| id.clone());
        }
        if differes {
            for (n, (a, delai)) in lancers_differes.iter().enumerate() {
                let payload: Vec<_> = (0..a.coups).flat_map(|_| lignes_d_attaque(a, j.facteur, None, None)).collect();
                sort.effects.push(effet(serde_json::json!({
                    "effect": "schedule", "id": format!("{id}_lancer_{n}"), "delay": delai, "payload": payload,
                }))?);
            }
            charges += lancers_differes.len();
        }
        // Elle prend autant de places que son coût en points d'invocation.
        for (r, n) in [(id.as_str(), 1), ("invocations_en_jeu", j.pi)] {
            if n == 0 {
                continue;
            }
            let mut g = serde_json::json!({ "effect": "gain", "resource": r, "amount": n });
            if pacte && !j.commune {
                g["requires"] = hors_bestial.clone();
            }
            sort.effects.push(effet(g)?);
        }
        sort.places = j.pi;
        if let (true, Some(p)) = (pacte, j.palier) {
            for (r, n) in [
                ("pacte_bestial_finaux", p),
                ("pacte_bestial_sacrifices", p),
                ("bestial", 1),
                ("pacte_bestial_pa", 1),
            ] {
                sort.effects.push(effet(serde_json::json!({
                    "effect": "gain", "resource": r, "amount": n, "requires": sous_bestial,
                }))?);
            }
        }
        // Une invocation statique ne prend pas de place.
        if j.pi > 0 && cortege {
            sort.requires_more_than = Some(dofus_ruleset::Surplus {
                resource: "places_d_invocation".into(),
                than: "invocations_en_jeu".into(),
            });
        } else if j.pi > 0 && sort.blocked_at_max.is_none() {
            sort.blocked_at_max = Some("invocations_en_jeu".into());
        }
        // Ce que l'invocation joue par tour, l'encart Invocations le dit : voir
        // `invocations::invocations_du_profil`.
    }
    // Un Bambou occupe une place comme une autre invocation. Sa condition lit son propre
    // compteur, que le sort monte ensuite : relancé, il remplace le premier.
    for (i, pi) in statiques {
        let invoquee = ruleset.spells[i].id.clone();
        for s in &mut ruleset.spells {
            rendre_la_place(&mut s.effects, &invoquee, pi);
            s.modes.iter_mut().for_each(|m| rendre_la_place(&mut m.effects, &invoquee, pi));
        }
        let d_eux_memes = ruleset.resources.iter_mut().filter_map(|r| r.at_turn_start.as_mut());
        d_eux_memes.for_each(|a| rendre_la_place(&mut a.effects, &invoquee, pi));
        let sort = &mut ruleset.spells[i];
        let place = effet(serde_json::json!({
            "effect": "gain", "resource": "invocations_en_jeu", "amount": pi,
            "requires": { "kind": "exactly", "resource": sort.id, "amount": 0 },
        }))?;
        sort.effects.insert(0, place);
        sort.blocked_at_max.get_or_insert_with(|| "invocations_en_jeu".into());
        sort.places = pi;
    }
    if pacte {
        // Les créatures en jeu au lancer : un gain par créature de chaque
        // type, avant que les compteurs ne retombent. Lus avant la bascule de
        // l'état, que les règles placent en dernier.
        let creatures: Vec<(String, u8)> = jouees
            .iter()
            .filter_map(|j| j.palier.map(|p| (format!("invocation_{}", ruleset.spells[j.i].id), p)))
            .collect();
        let mut sacrifice = Vec::new();
        for (id, p) in &creatures {
            for k in 1..=en_jeu_au_plus {
                for r in ["pacte_bestial_finaux", "pacte_bestial_sacrifices"] {
                    sacrifice.push(effet(serde_json::json!({
                        "effect": "gain", "resource": r, "amount": p,
                        "requires": { "kind": "at_least", "scope": "caster", "resource": id, "amount": k },
                    }))?);
                }
            }
        }
        // Toutes les invocations de l'Osamodas relevées sont des créatures :
        // le compteur partagé retombe avec elles.
        for id in creatures.iter().map(|(id, _)| id.as_str()).chain(["invocations_en_jeu"]) {
            sacrifice.push(effet(serde_json::json!({ "effect": "reset", "resource": id }))?);
        }
        // Les plafonds : au plus toutes les places en créatures du palier 3,
        // plus une invocation de chaque type lancée sous l'état dans le tour.
        let par_tour = (3 * u32::from(en_jeu_au_plus) + creatures.iter().map(|(_, p)| u32::from(*p)).sum::<u32>())
            .min(u32::from(u8::MAX) / 3) as u8;
        for r in &mut ruleset.resources {
            match r.id.as_str() {
                "pacte_bestial_sacrifices" | "pacte_bestial_sacrifices_1" | "pacte_bestial_sacrifices_2" => {
                    r.max = par_tour
                }
                "pacte_bestial_finaux" => r.max = 3 * par_tour,
                _ => {}
            }
        }
        let sort = ruleset
            .spells
            .iter_mut()
            .find(|s| s.id == "pacte_bestial")
            .ok_or("l'Osamodas n'a plus de Pacte Bestial dans ses règles")?;
        let bascule = sort
            .effects
            .iter()
            .position(|e| matches!(e, dofus_ruleset::Effect::Toggle { resource } if resource == "bestial"))
            .ok_or("le Pacte Bestial ne bascule plus l'état Bestial")?;
        sort.effects.splice(bascule..bascule, sacrifice);
        notes.push(
            "Pacte Bestial : il sacrifie vos invocations en jeu, et celles que vous lancez tant qu'il tient, \
             contre 3 % de dommages finaux par palier de PI pendant trois tours ; chaque invocation lancée \
             sous l'état le prolonge, lui et ses PA ; relancé, il retire tout"
                .to_string(),
        );
    }
    if cortege {
        notes.push(
            "Cortège Sauvage : vos sorts d'invocation coûtent 1 PA de moins et 3 invocations de plus tiennent \
             en jeu, deux tours durant ; vos invocations meurent au début des deux tours qui suivent, après \
             avoir joué"
                .to_string(),
        );
    }
    // Piqûre Motivante : « augmente les PA et les PM de la cible. Les effets
    // sont plus importants sur les invocations » : +2 PA pendant trois tours
    // (effet 111, cible « j,J »). La rotation la donne à l'invocation que ces
    // PA servent le plus, qui joue en plus ce qu'ils paient dans les limites
    // qui lui restent ; trois tours de jeu (durée 3, écrite 2).
    if piqure {
        let meilleure = jouees
            .iter()
            .filter(|j| !j.commune)
            .map(|j| {
                let (i, nom, rang, facteur, tour) = (&j.i, &j.nom, j.rang, &j.facteur, &j.tour);
                let plus = tour_de_l_invocation(rang, &resolved.profile, *facteur, 2, tour);
                let valeur: f64 = plus
                    .iter()
                    .flat_map(|a| a.lignes.iter().map(move |l| (a.coups, l)))
                    .map(|(coups, l)| {
                        let m = |(lo, hi): (i32, i32)| {
                            (crate::invocations::coup(lo, l.element, &resolved.profile, *facteur)
                                + crate::invocations::coup(hi, l.element, &resolved.profile, *facteur)) as f64
                        };
                        f64::from(coups) * m(l.normal)
                    })
                    .sum();
                (valeur, *i, nom.clone(), *facteur, plus)
            })
            .filter(|(_, _, _, _, plus)| !plus.is_empty())
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, i, nom, facteur, plus)) = meilleure {
            let compteur = format!("invocation_{}", ruleset.spells[i].id);
            ruleset.resources.push(
                serde_json::from_value(serde_json::json!({
                    "id": "piqure_motivante_invocation", "scope": "caster", "max": 1, "default": 0,
                    "monotone": "increasing",
                    "duration": { "turns": 2, "refresh": "on_apply", "on_expire": "reset_to_default" },
                    "while_present": [{
                        "trigger": "turn_start",
                        "requires": { "kind": "caster_has", "resource": compteur },
                        "lines": lignes_du_tour(&plus, facteur, None, None),
                    }],
                }))
                .map_err(|e| e.to_string())?,
            );
            let mode: dofus_ruleset::ModeDef = serde_json::from_value(serde_json::json!({
                "name": { "fr": "sur une invocation", "en": "on a summon" },
                "requires": { "kind": "caster_has", "resource": "invocations_en_jeu" },
                "effects": [{ "effect": "gain", "resource": "piqure_motivante_invocation" }],
            }))
            .map_err(|e| e.to_string())?;
            if let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == "piqure_motivante") {
                sort.mode_name = Some(dofus_ruleset::Localised { fr: "sur un allié".into(), en: "on an ally".into() });
                sort.modes.push(mode);
            }
            if request.deck.iter().any(|s| s == "piqure_motivante") {
                notes.push(format!(
                    "Piqûre Motivante sur une invocation : +2 PA pendant trois tours à votre {nom}, qui joue en plus {}",
                    en_clair(&plus)
                ));
            }
        }
    }
    // Le Martinet : « les invocations Osamodas attaquent également [...] Les
    // dommages et soins des invocations sont réduits de 50 % pendant
    // l'utilisation du sort », chacune avec l'attaque que son texte désigne
    // (« Tofu : Bisou Béco »). Une ligne par invocation de ce type en jeu.
    if osamodas {
        let snapshot = snapshot_for(build.class)?;
        let texte = ruleset
            .spells
            .iter()
            .find(|s| s.id == "martinet")
            .and_then(|s| s.dofusdb_id)
            .and_then(|id| snapshot.spells.iter().find(|s| s.id == id))
            .and_then(|s| s.description_fr.clone())
            .unwrap_or_default();
        let designees: Vec<(String, String)> = texte
            .lines()
            .filter_map(|l| l.trim().strip_prefix('•'))
            .filter_map(|l| l.split_once(':'))
            .map(|(qui, quoi)| (qui.trim().to_string(), quoi.trim().to_string()))
            .collect();
        let mut lignes = Vec::new();
        let mut souffles = Vec::new();
        let mut qui_attaque = Vec::new();
        for j in &jouees {
            let (i, nom, rang, facteur) = (&j.i, &j.nom, j.rang, &j.facteur);
            let Some((_, attaque)) = designees.iter().find(|(qui, _)| qui.eq_ignore_ascii_case(nom)) else { continue };
            let Some(a) = crate::invocations::attaque_nommee(rang, &resolved.profile, *facteur, attaque) else { continue };
            let compteur = format!("invocation_{}", ruleset.spells[*i].id);
            lignes.extend(lignes_d_attaque(&a, *facteur, Some(&compteur), Some(50)));
            if don_d_attaque(rang, std::slice::from_ref(&a)).is_some() {
                souffles.push(effet(serde_json::json!({
                    "effect": "gain", "resource": format!("don_{}", ruleset.spells[*i].id),
                    "requires": { "kind": "caster_has", "resource": compteur },
                }))?);
            }
            qui_attaque.push(format!("{nom} : {}", a.nom));
        }
        if !lignes.is_empty() {
            if let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == "martinet") {
                for l in lignes {
                    sort.lines.push(serde_json::from_value(l).map_err(|e| e.to_string())?);
                }
                sort.effects.extend(souffles);
                if request.deck.iter().any(|s| s == "martinet") {
                    notes.push(format!(
                        "Martinet : chacune de vos invocations en jeu attaque aussi, à 50 % ({})",
                        qui_attaque.join(", ")
                    ));
                }
            }
        }
    }
    notes.push(format!(
        "{plafond} point{} d'invocation au plus, d'après l'équipement",
        if plafond > 1 { "s" } else { "" }
    ));
    Ok((ruleset, notes))
}

/// Les pièges et les glyphes que la cible déclenche, N par tour selon le joueur
/// (`pieges_declenches`) : chaque piège posé compte ses dégâts sur la cible
/// debout sur son centre, dans cette limite, par une réserve (`pieges_du_tour`)
/// pleine à chaque début de tour, que chaque pose consomme. Les pièges du Sram,
/// Vendetta du Crâ, la Barrière du Féca : un sort sans ligne ni effet dans les
/// règles, qui pose des dégâts au sol.
///
/// La Concentration de Chakra frappe à chaque piège déclenché tant qu'elle tient ; un
/// poison de piège tombe au début du tour suivant. Ce que chaque piège parti renforce
/// monte d'autant au début de chaque tour, qu'un piège soit au deck ou non. Les chaînes
/// de plusieurs pièges restent à KrozTrap.
///
/// Un combat pose ses pièges sur le plateau et compte ceux qui partent : il n'attend
/// d'ici que leurs poisons.
fn avec_les_pieges(
    mut ruleset: Ruleset,
    request: &Request,
    build: &dofus_build::BuildInput,
) -> Result<(Ruleset, Vec<String>), String> {
    let mut notes = Vec::new();
    let Some(compteur) = ruleset.resource("pieges_declenches") else {
        return Ok((ruleset, notes));
    };
    let sur_le_plateau = request.geste_par_geste && ruleset.resources.iter().any(|r| r.gain_per_trap.is_some());
    let n = request.etats_declares.get("pieges_declenches").copied().unwrap_or(0).min(compteur.max);
    // La Rotation ne joue aucun piège : ce qui leur répond devient des lignes de ceux que le
    // joueur déclare, ou un gain au début de chaque tour.
    let mut repondent = Vec::new();
    for r in ruleset.resources.iter_mut().filter(|_| !sur_le_plateau) {
        if let Some(par_piege) = r.gain_per_trap.filter(|_| n > 0 && !r.declared_by_player) {
            r.gain_per_turn = Some(par_piege.saturating_mul(n));
        }
        let mut restent = Vec::new();
        for w in std::mem::take(&mut r.while_present) {
            let dofus_ruleset::StateTrigger::TrapDamage { gains } = w.trigger else {
                restent.push(w);
                continue;
            };
            if gains > 0 && n > 0 {
                r.gain_per_turn = Some(if w.once_per_turn { gains } else { gains.saturating_mul(n) });
                r.gain_per_turn_while = Some(r.id.clone());
                r.duration = None;
            }
            repondent.extend(w.lines.into_iter().map(|l| (r.id.clone(), l)));
        }
        r.while_present = restent;
    }
    if n == 0 && !sur_le_plateau {
        return Ok((ruleset, notes));
    }
    let snapshot = snapshot_for(build.class)?;
    let ligne = |element: dofus_damage::Element, (lo, hi): (i64, i64)| {
        serde_json::json!({
            "element": element, "normal": [lo, hi], "critical": [lo, hi], "sans_critique": true,
        })
    };
    let lire = |v: serde_json::Value| -> Result<dofus_ruleset::LineDef, String> {
        serde_json::from_value(v).map_err(|e| e.to_string())
    };
    // Les ennemis autour de la cible renforcent certains pièges : ceux du placement, sinon les
    // déclarés, tant que la zone a de la place.
    let placement = request.placement.as_ref().map(PlacementInput::en_placement);
    let autres = usize::from(request.targets.unwrap_or(1).clamp(1, MAX_ENNEMIS)) - 1;
    let renfort = |id: u32| -> i64 {
        let centre = placement.as_ref().map_or(Case::new(0, 0), |p| p.visee);
        let Some((base, cases)) = crate::reseau::renfort_au_centre(&snapshot, id, centre) else { return 0 };
        let voisins = placement
            .as_ref()
            .map_or(autres.min(cases.len()), |p| p.ennemis.iter().filter(|e| cases.contains(e)).count());
        i64::from(base) * voisins as i64
    };
    let mut pieges = Vec::new();
    for (i, sort) in ruleset.spells.iter().enumerate() {
        if !request.deck.contains(&sort.id) || !sort.lines.is_empty() || !sort.effects.is_empty() {
            continue;
        }
        let (lignes, poisons) = if !sort.trap_lines.is_empty() {
            (sort.trap_lines.clone(), Vec::new())
        } else {
            let Some(id) = sort.dofusdb_id else { continue };
            let Some((frappent, poisons)) = crate::reseau::lignes_au_centre(&snapshot, id) else { continue };
            let en_plus = renfort(id);
            let renforcee = |(e, (lo, hi))| lire(ligne(e, (lo + en_plus, hi + en_plus)));
            (
                frappent.into_iter().map(renforcee).collect::<Result<Vec<_>, _>>()?,
                poisons.into_iter().map(|(e, r)| lire(ligne(e, r))).collect::<Result<Vec<_>, _>>()?,
            )
        };
        if lignes.is_empty() {
            continue;
        }
        pieges.push((i, lignes, poisons));
    }
    if pieges.is_empty() {
        return Ok((ruleset, notes));
    }
    let effet = |e: serde_json::Value| -> Result<dofus_ruleset::Effect, String> {
        serde_json::from_value(e).map_err(|e| e.to_string())
    };
    for (i, _, poisons) in pieges.iter().filter(|(_, _, poisons)| !poisons.is_empty()) {
        let poison = format!("poison_{}", ruleset.spells[*i].id);
        ruleset.resources.push(
            serde_json::from_value(serde_json::json!({
                "id": poison, "scope": "target", "max": 1, "default": 0, "monotone": "increasing",
                "duration": { "turns": 0, "refresh": "on_apply", "on_expire": "reset_to_default" },
                "while_present": [{ "trigger": "turn_start", "lines": poisons }],
            }))
            .map_err(|e| e.to_string())?,
        );
        ruleset.spells[*i].trap_effects.push(effet(serde_json::json!({ "effect": "gain", "resource": poison }))?);
    }
    if sur_le_plateau {
        return Ok((ruleset, notes));
    }
    let repondent = repondent
        .into_iter()
        .map(|(etat, l)| {
            let tenu = serde_json::json!({ "resource": etat, "exactly": 1 });
            let tenu = serde_json::from_value(tenu).map_err(|e| e.to_string())?;
            Ok(dofus_ruleset::LineDef { active_at: Some(tenu), ..l })
        })
        .collect::<Result<Vec<_>, String>>()?;
    ruleset.resources.push(
        serde_json::from_value(serde_json::json!({
            "id": "pieges_du_tour", "scope": "caster", "max": n, "default": n, "gain_per_turn": n,
            "monotone": "increasing",
        }))
        .map_err(|e| e.to_string())?,
    );
    let reserve = serde_json::json!({ "kind": "at_least", "scope": "caster", "resource": "pieges_du_tour", "amount": 1 });
    let suivent = ruleset.spells.iter().filter(|s| s.cooldown_per_trap > 0);
    let avances: BTreeMap<&str, u8> = suivent.map(|s| (s.id.as_str(), s.cooldown_per_trap)).collect();
    let avances = effet(serde_json::json!({ "effect": "cooldowns", "shorten": avances }))?;
    let mut noms = Vec::new();
    for (i, mut lignes, _) in pieges {
        lignes.extend(repondent.iter().cloned());
        let mut effets = vec![
            effet(serde_json::json!({ "effect": "damage" }))?,
            effet(serde_json::json!({ "effect": "consume", "resource": "pieges_du_tour" }))?,
            avances.clone(),
        ];
        let sort = &mut ruleset.spells[i];
        // Ce que le piège pose en partant : son poison, et la vulnérabilité de Vendetta.
        effets.extend(sort.trap_effects.iter().cloned());
        sort.lines = lignes;
        sort.effects = effets;
        sort.requires = Some(
            serde_json::from_value(match sort.requires.take() {
                Some(c) => serde_json::json!({ "kind": "all", "all": [serde_json::to_value(c).map_err(|e| e.to_string())?, reserve] }),
                None => reserve.clone(),
            })
            .map_err(|e| e.to_string())?,
        );
        noms.push(sort.name.fr.clone());
    }
    notes.push(format!(
        "{} : {n} par tour déclenché{} par la cible, comptés quand vous les posez, la cible debout sur leur centre ; \
         les chaînes de plusieurs pièges se calculent dans KrozTrap",
        noms.join(", "),
        if n > 1 { "s" } else { "" },
    ));
    Ok((ruleset, notes))
}

/// Le Steamer.
const STEAMER: u32 = 15;

/// Les monstres des tourelles du Steamer : Bathyscaphe 5831, Chalutier 5832,
/// Foreuse 5833, Gardienne 5835, Harponneuse 5836, Tactirelle 5837, que
/// l'Évolution vise ensemble (« F5831 » à « F5837 » de sa cible).
pub(crate) const TOURELLES_DU_STEAMER: [u32; 6] = [5831, 5832, 5833, 5835, 5836, 5837];

/// Un sort spécial : le monstre de la tourelle, le nom du sort, sa fourchette
/// à chaque rang de la tourelle.
type SortSpecial = (u32, &'static str, &'static [(i32, i32)]);

/// Les sorts spéciaux des tourelles offensives, qu'Embuscade et Sonar font
/// lancer sur la cible par chaque tourelle à l'Évolution III (« Activation
/// Steamer », sous-sort 23872, cible « E135 ») : Armada pour la Harponneuse
/// (sous-sort 13893), Excavation pour la Foreuse (13888). Au grade du rang de
/// la tourelle (états 3495 à 3497), dans le meilleur élément, sans critique.
const SPECIAUX_DES_TOURELLES: [SortSpecial; 2] = [
    (5836, "Armada", &[(20, 23), (27, 30), (34, 39)]),
    (5833, "Excavation", &[(30, 34), (34, 39)]),
];

/// Les tourelles du Steamer dans la rotation, une de chaque type au plus.
///
/// Un compteur par tourelle du deck dit si elle est en jeu et à quel palier :
/// 0 absente, 1 à 3 pour l'Évolution I à III. Une tourelle offensive
/// (Harponneuse, Foreuse) joue au début de chaque tour la meilleure
/// combinaison des attaques de son palier. À l'Évolution II ou III, une tourelle
/// donne aussi un bonus au Steamer : elle joue juste après lui, donc pour son
/// tour suivant, au palier où il l'a laissée. Celles dont le palier ne change
/// rien comptent seulement pour les sorts qui exigent une tourelle.
///
/// * Évolution et Surtension visent une tourelle : un mode par tourelle dont le
///   palier compte. L'Évolution la monte d'un palier, la Surtension à l'Évolution
///   III, puis elle redescend d'un palier après avoir joué son tour suivant
///   (« -1 Évolution », délai 1). Une tourelle n'évolue qu'une fois par tour
///   (« Évolution bloquée », 6094).
/// * Court-circuit frappe autour d'une tourelle, qu'il fait évoluer : sans
///   tourelle en jeu, il ne part pas.
/// * Au contact de la cible, que le joueur déclare : Vapor et Turbine font
///   évoluer les tourelles, le Sabotage frappe plus fort par tourelle évoluée
///   puis les rétrograde, Ancrage et Gouvernail rendent 1 PA.
/// * Embuscade et Sonar font lancer leur sort spécial aux tourelles
///   offensives à l'Évolution III.
fn avec_les_tourelles(
    mut ruleset: Ruleset,
    request: &Request,
    build: &dofus_build::BuildInput,
    resolved: &Resolved,
) -> Result<(Ruleset, Vec<String>), String> {
    use crate::invocations::{dons_en_clair, pa_de, paliers, tour_au_palier, AttaqueJouee, Don, DOMMAGES_POUSSEE, PM};
    let mut notes = Vec::new();
    if build.class != STEAMER {
        return Ok((ruleset, notes));
    }
    let releve = crate::invocations::releve();
    let dans_le_deck = |id: &str| request.deck.iter().any(|s| s == id);
    struct Tourelle {
        indice: usize,
        id: String,
        nom: String,
        /// Les attaques de chaque palier, et la part transmise.
        offensive: Option<(Vec<Vec<AttaqueJouee>>, i64)>,
        special: Option<(&'static str, (i32, i32))>,
        /// Ce qu'elle donne au Steamer à l'Évolution II, puis à la III.
        dons: [Vec<&'static Don>; 2],
        /// Son palier change quelque chose au calcul.
        evolue: bool,
    }
    let au_contact = request.etats_declares.get("tourelles_au_contact").is_some_and(|v| *v > 0);
    let sabotage = au_contact && dans_le_deck("sabotage");
    let mut tourelles = Vec::new();
    for (i, sort) in ruleset.spells.iter().enumerate() {
        if !dans_le_deck(&sort.id) {
            continue;
        }
        let Some(invocation) = sort
            .dofusdb_id
            .and_then(|id| releve.invocations.iter().find(|v| v.sort == id && v.classe == build.class))
        else {
            continue;
        };
        let Some(monstre) = invocation.monstre.filter(|m| TOURELLES_DU_STEAMER.contains(m)) else { continue };
        let Some(rang) = crate::invocations::rang_au_niveau(invocation, build.level) else { continue };
        let facteur = crate::invocations::facteur(invocation.classe, rang.pi);
        let tours: Vec<Vec<AttaqueJouee>> =
            (1..=3).map(|k| tour_au_palier(rang, &resolved.profile, facteur, pa_de(rang), &[], k)).collect();
        let offensive = (paliers(rang) == 3 && tours.iter().all(|t| !t.is_empty())).then_some((tours, facteur));
        let special = SPECIAUX_DES_TOURELLES
            .iter()
            .find(|(m, _, _)| *m == monstre)
            .and_then(|(_, nom, grades)| grades.get(usize::from(rang.rang).saturating_sub(1)).map(|g| (*nom, *g)));
        let sert = |d: &&Don| match d.effet {
            DOMMAGES_POUSSEE => request.poussees_bloquees || request.geste_par_geste,
            PM => request.geste_par_geste,
            _ => true,
        };
        let au_palier = |k: u8| rang.dons.iter().filter(|d| d.palier == Some(k)).filter(sert).collect();
        let dons: [Vec<&'static Don>; 2] = [au_palier(2), au_palier(3)];
        tourelles.push(Tourelle {
            indice: i,
            id: sort.id.clone(),
            nom: rang.nom.clone().unwrap_or_else(|| invocation.nom.clone()),
            evolue: offensive.is_some() || sabotage || dons.iter().any(|d| !d.is_empty()),
            offensive,
            special,
            dons,
        });
    }
    let court_circuit = dans_le_deck("court_circuit");
    if tourelles.is_empty() && !court_circuit {
        return Ok((ruleset, notes));
    }
    let ancrage = au_contact && (dans_le_deck("ancrage") || dans_le_deck("gouvernail"));
    let donne = |t: &Tourelle| t.dons.iter().any(|d| !d.is_empty());
    let combien = |f: &dyn Fn(&Tourelle) -> bool| tourelles.iter().filter(|t| f(t)).count();
    let offensives = combien(&|t| t.offensive.is_some());
    let detentes: usize = ruleset.resources.iter().map(|r| r.while_present.len()).sum();
    let ajoutees = 1 + tourelles.len() + 2 * combien(&|t| t.evolue) + combien(&donne) + usize::from(ancrage);
    if ruleset.resources.len() + ajoutees > dofus_engine::MAX_RESOURCES
        || detentes + offensives > dofus_engine::MAX_STATE_TRIGGERS
    {
        notes.push("les tourelles n'ont pas trouvé de place sous les plafonds du moteur : la rotation s'en passe".into());
        return Ok((ruleset, notes));
    }
    let effet = |e: serde_json::Value| -> Result<dofus_ruleset::Effect, String> {
        serde_json::from_value(e).map_err(|e| e.to_string())
    };
    let condition = |c: serde_json::Value| -> Result<dofus_ruleset::Condition, String> {
        serde_json::from_value(c).map_err(|e| e.to_string())
    };
    let pousser = |ruleset: &mut Ruleset, r: serde_json::Value| -> Result<(), String> {
        ruleset.resources.push(serde_json::from_value(r).map_err(|e| e.to_string())?);
        Ok(())
    };
    // Une attaque de tourelle : la part transmise de vos caractéristiques, au
    // taux propre de l'attaque plus le critique du build, à son palier.
    let lignes_du_palier = |tour: &[AttaqueJouee], facteur: i64, compteur: &str, palier: usize| {
        tour.iter()
            .flat_map(|a| {
                let taux =
                    dofus_engine::taux_critique(i32::from(a.taux_critique), resolved.crit_bonus_percent).permille() / 10;
                (0..a.coups).flat_map(move |_| {
                    a.lignes.iter().map(move |l| {
                        serde_json::json!({
                            "element": l.element,
                            "normal": [l.normal.0, l.normal.1],
                            "critical": [l.critique.0, l.critique.1],
                            "invocation": facteur,
                            "taux_critique": taux,
                            "active_at": { "resource": compteur, "exactly": palier },
                        })
                    })
                })
            })
            .collect::<Vec<_>>()
    };
    // Les tourelles en jeu : elles ne sont pas des invocations, ne prennent
    // aucune place et ne suivent pas le total « Invocations » du build.
    pousser(
        &mut ruleset,
        serde_json::json!({
            "id": "tourelles_en_jeu", "scope": "caster", "max": tourelles.len(), "default": 0, "monotone": "increasing",
        }),
    )?;
    let en_clair = crate::invocations::en_clair;
    for t in &tourelles {
        let compteur = format!("tourelle_{}", t.id);
        let mut etat = serde_json::json!({
            "id": compteur, "scope": "caster", "max": if t.evolue { 3 } else { 1 }, "default": 0,
            "monotone": "increasing", "dofusdb_source": ruleset.spells[t.indice].dofusdb_id,
        });
        if let Some((tours, facteur)) = &t.offensive {
            let lignes: Vec<serde_json::Value> = tours
                .iter()
                .enumerate()
                .flat_map(|(k, tour)| lignes_du_palier(tour, *facteur, &compteur, k + 1))
                .collect();
            etat["while_present"] = serde_json::json!([{ "trigger": "turn_start", "lines": lignes }]);
            notes.push(format!(
                "{} : {} par tour à l'Évolution I, {} à la II, {} à la III, à {facteur} % de vos \
                 caractéristiques, dès le tour qui suit sa pose ; ni vos % de dommages ni vos dommages critiques",
                t.nom,
                en_clair(&tours[0]),
                en_clair(&tours[1]),
                en_clair(&tours[2]),
            ));
        }
        if t.evolue {
            etat["lose_at_turn_start_while"] = serde_json::json!(format!("surtension_{}", t.id));
        }
        pousser(&mut ruleset, etat)?;
        if t.evolue {
            for (quoi, tours) in [("evolution_bloquee", 0), ("surtension", 1)] {
                pousser(
                    &mut ruleset,
                    serde_json::json!({
                        "id": format!("{quoi}_{}", t.id), "scope": "caster", "max": 1, "default": 0,
                        "duration": { "turns": tours, "refresh": "on_apply", "on_expire": "reset_to_default" },
                    }),
                )?;
            }
        }
        if donne(t) {
            let bonus = |d: &Vec<&'static Don>| d.iter().filter_map(|x| x.modificateur(1)).collect::<Vec<_>>();
            let pa = |d: &Vec<&'static Don>| d.iter().map(|x| x.pa()).sum::<i8>();
            let pm = |d: &Vec<&'static Don>| d.iter().map(|x| x.pm()).sum::<i8>();
            pousser(
                &mut ruleset,
                serde_json::json!({
                    "id": format!("don_{}", t.id), "scope": "caster", "max": 3, "default": 0, "monotone": "increasing",
                    "copies_at_turn_end": compteur,
                    "paliers": [[], bonus(&t.dons[0]), bonus(&t.dons[1])],
                    "pa_par_valeur": [0, pa(&t.dons[0]), pa(&t.dons[1])],
                    "pm_par_valeur": [0, pm(&t.dons[0]), pm(&t.dons[1])],
                }),
            )?;
            let a_quel_palier: Vec<String> = ["à l'Évolution II", "à la III"]
                .iter()
                .zip(&t.dons)
                .filter(|(_, d)| !d.is_empty())
                .map(|(ou, d)| format!("{} {ou}", dons_en_clair(d.iter().copied())))
                .collect();
            notes.push(format!(
                "{} : {}, pour votre tour suivant, à 7 cases au plus et en vue",
                t.nom,
                a_quel_palier.join(", "),
            ));
        }
        // Une tourelle de chaque type, posée à l'Évolution I.
        let sort = &mut ruleset.spells[t.indice];
        sort.effects.push(effet(serde_json::json!({ "effect": "gain", "resource": compteur }))?);
        sort.effects.push(effet(serde_json::json!({ "effect": "gain", "resource": "tourelles_en_jeu" }))?);
        sort.blocked_by.get_or_insert_with(|| compteur.clone());
    }
    if ancrage {
        pousser(
            &mut ruleset,
            serde_json::json!({
                "id": "tourelle_dans_la_zone", "scope": "caster", "max": 1, "default": 0,
                "duration": { "turns": 0, "refresh": "on_apply", "on_expire": "reset_to_default" },
            }),
        )?;
    }
    let evoluent: Vec<&Tourelle> = tourelles.iter().filter(|t| t.evolue).collect();
    let masculin = |t: &Tourelle| matches!(t.id.as_str(), "bathyscaphe" | "chalutier");
    // Faire évoluer une tourelle : un palier de plus (deux pour la
    // Surtension, plafonnés à l'Évolution III), une fois par tour.
    let evoluer = |t: &Tourelle, paliers: u8, condition: Option<serde_json::Value>| -> Result<Vec<dofus_ruleset::Effect>, String> {
        let mut g = serde_json::json!({
            "effect": "gain", "resource": format!("tourelle_{}", t.id), "amount": paliers, "at_cap": "skip",
        });
        if let Some(c) = condition {
            g["requires"] = c;
        }
        Ok(vec![
            effet(g)?,
            effet(serde_json::json!({
                "effect": "gain", "resource": format!("evolution_bloquee_{}", t.id),
                "requires": { "kind": "at_least", "scope": "caster", "resource": format!("tourelle_{}", t.id), "amount": 1 },
            }))?,
        ])
    };
    // Une tourelle en jeu, pas à l'Évolution III, pas encore évoluée ce tour.
    let evoluable = |t: &Tourelle| {
        serde_json::json!({ "kind": "all", "all": [
            { "kind": "at_least", "scope": "caster", "resource": format!("tourelle_{}", t.id), "amount": 1 },
            { "kind": "at_most", "resource": format!("tourelle_{}", t.id), "amount": 2 },
            { "kind": "exactly", "resource": format!("evolution_bloquee_{}", t.id), "amount": 0 },
        ]})
    };
    let mode = |nom: String, requires: serde_json::Value, lines: Vec<dofus_ruleset::LineDef>, effects: Vec<dofus_ruleset::Effect>| {
        let mut m: dofus_ruleset::ModeDef = serde_json::from_value(serde_json::json!({
            "name": { "fr": nom, "en": nom }, "requires": requires, "lines": [], "effects": [],
        }))
        .map_err(|e| e.to_string())?;
        m.lines = lines;
        m.effects = effects;
        Ok::<_, String>(m)
    };
    // Évolution et Surtension : un mode par tourelle dont le palier compte, le sort
    // lui-même visant la première.
    for (sort_id, paliers) in [("evolution", 1u8), ("surtension", 2)] {
        let Some(i) = ruleset.spells.iter().position(|s| s.id == sort_id) else { continue };
        for (k, t) in evoluent.iter().enumerate() {
            let mut effets = evoluer(t, paliers, None)?;
            if sort_id == "surtension" {
                effets.push(effet(serde_json::json!({ "effect": "gain", "resource": format!("surtension_{}", t.id) }))?);
            }
            let nom = format!("sur {} {}", if masculin(t) { "le" } else { "la" }, t.nom);
            if k == 0 {
                let sort = &mut ruleset.spells[i];
                sort.requires = Some(condition(evoluable(t))?);
                sort.effects = effets;
                if evoluent.len() > 1 {
                    sort.mode_name = Some(dofus_ruleset::Localised { fr: nom.clone(), en: nom });
                }
            } else {
                let m = mode(nom, evoluable(t), Vec::new(), effets)?;
                ruleset.spells[i].modes.push(m);
            }
        }
    }
    // Court-circuit frappe autour d'une tourelle et la fait évoluer.
    if let Some(i) = ruleset.spells.iter().position(|s| s.id == "court_circuit") {
        let lignes = ruleset.spells[i].lines.clone();
        let degats = effet(serde_json::json!({ "effect": "damage" }))?;
        let mut alternatives = Vec::new();
        for t in &evoluent {
            let mut effets = vec![degats.clone()];
            effets.extend(evoluer(
                t,
                1,
                Some(serde_json::json!({ "kind": "exactly", "resource": format!("evolution_bloquee_{}", t.id), "amount": 0 })),
            )?);
            alternatives.push((
                format!("autour {} {}", if masculin(t) { "du" } else { "de la" }, t.nom),
                serde_json::json!({ "kind": "at_least", "scope": "caster", "resource": format!("tourelle_{}", t.id), "amount": 1 }),
                effets,
            ));
        }
        // Une autre tourelle, ou aucune : sans tourelle en jeu, il ne part pas.
        if evoluent.len() < tourelles.len() || evoluent.is_empty() {
            alternatives.push((
                "autour d'une tourelle".to_string(),
                serde_json::json!({ "kind": "at_least", "scope": "caster", "resource": "tourelles_en_jeu", "amount": 1 }),
                vec![degats.clone()],
            ));
        }
        let plusieurs = alternatives.len() > 1;
        for (k, (nom, requires, effets)) in alternatives.into_iter().enumerate() {
            if k == 0 {
                let sort = &mut ruleset.spells[i];
                sort.requires = Some(condition(requires)?);
                sort.effects = effets;
                if plusieurs {
                    sort.mode_name = Some(dofus_ruleset::Localised { fr: nom.clone(), en: nom });
                }
            } else {
                let m = mode(nom, requires, lignes.clone(), effets)?;
                ruleset.spells[i].modes.push(m);
            }
        }
        if tourelles.is_empty() {
            notes.push("Court-circuit : il frappe autour d'une tourelle, et aucune n'est au deck".to_string());
        }
    }
    if au_contact {
        // Vapor et Turbine font évoluer les tourelles de leur zone.
        for sort_id in ["vapor", "turbine"] {
            let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == sort_id) else { continue };
            for t in &evoluent {
                let c = serde_json::json!({ "kind": "all", "all": [
                    { "kind": "at_least", "scope": "caster", "resource": format!("tourelle_{}", t.id), "amount": 1 },
                    { "kind": "exactly", "resource": format!("evolution_bloquee_{}", t.id), "amount": 0 },
                ]});
                sort.effects.extend(evoluer(t, 1, Some(c))?);
            }
        }
        // Le Sabotage : +9 de base par tourelle évoluée, lus avant ses
        // effets, puis chacune perd un palier.
        if let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == "sabotage") {
            for t in &evoluent {
                let compteur = format!("tourelle_{}", t.id);
                for l in &mut sort.lines {
                    l.base_bonus.push(dofus_ruleset::BaseBonus::Steps { resource: compteur.clone(), steps: vec![0, 9, 0] });
                }
                sort.effects.push(effet(serde_json::json!({
                    "effect": "consume", "resource": compteur,
                    "requires": { "kind": "at_least", "scope": "caster", "resource": compteur, "amount": 2 },
                }))?);
            }
        }
        // Ancrage et Gouvernail rendent 1 PA quand une tourelle est dans
        // leur zone.
        if ancrage {
            for sort_id in ["ancrage", "gouvernail"] {
                let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == sort_id) else { continue };
                sort.effects.push(effet(serde_json::json!({
                    "effect": "gain", "resource": "tourelle_dans_la_zone", "ap_bonus": { "amount": 1 },
                    "requires": { "kind": "at_least", "scope": "caster", "resource": "tourelles_en_jeu", "amount": 1 },
                }))?);
            }
        }
        if !tourelles.is_empty() {
            notes.push(
                "Vos tourelles au contact de la cible : Vapor et Turbine les font évoluer, le Sabotage frappe \
                 plus fort pour chacune qui a évolué puis la rétrograde, Ancrage et Gouvernail vous rendent 1 PA"
                    .to_string(),
            );
        }
    }
    // Embuscade et Sonar : le sort spécial de chaque tourelle offensive à
    // l'Évolution III, sur la cible.
    let speciaux: Vec<(String, &'static str, (i32, i32), i64)> = tourelles
        .iter()
        .filter_map(|t| Some((format!("tourelle_{}", t.id), t.special?.0, t.special?.1, t.offensive.as_ref()?.1)))
        .collect();
    for sort_id in ["embuscade", "sonar"] {
        let Some(sort) = ruleset.spells.iter_mut().find(|s| s.id == sort_id) else { continue };
        for (compteur, _, (lo, hi), facteur) in &speciaux {
            sort.lines.push(
                serde_json::from_value(serde_json::json!({
                    "best_element": true, "normal": [lo, hi], "critical": [lo, hi],
                    "invocation": facteur, "taux_critique": 0,
                    "active_at": { "resource": compteur, "exactly": 3 },
                }))
                .map_err(|e| e.to_string())?,
            );
        }
    }
    if !speciaux.is_empty() && (dans_le_deck("embuscade") || dans_le_deck("sonar")) {
        notes.push(format!(
            "Embuscade et Sonar : chaque tourelle offensive à l'Évolution III lance aussi son sort spécial sur la \
             cible ({})",
            speciaux.iter().map(|(_, nom, (lo, hi), _)| format!("{nom} {lo} à {hi}")).collect::<Vec<_>>().join(", ")
        ));
    }
    if !tourelles.is_empty() {
        notes.push("une tourelle de chaque type, sans prendre de place d'invocation".to_string());
    }
    Ok((ruleset, notes))
}

/// Combien d'invocations le build tient en jeu : une de base, plus celles que
/// donnent ses objets et ses panoplies. Lu sur l'équipement résolu, et non sur
/// la fiche DofusBook, que l'interface ne joint pas au calcul.
fn plafond_d_invocations(resolved: &Resolved) -> u8 {
    (1 + resolved.totals.get("summons").copied().unwrap_or(0)).clamp(1, 20) as u8
}

/// L'état que posent les invocations qui partent, une place chacune, pour le
/// tour qui s'ouvre : le compteur partagé en perd autant.
const PLACES_RENDUES: &str = "places_d_invocation_rendues";

/// Les tours que joue l'invocation d'un sort qui la retire lui-même : un effet
/// du sort qui la tue (141) ou la remplace (405) au bout de `delay` tours, sur
/// la cible « F<monstre> ». Les poupées Transmutées du Sadida redeviennent
/// ainsi des Arbres trois tours après leur invocation ; le Pavois et l'Égide du
/// Féca disparaissent de même.
pub(crate) fn duree_de_vie(instantane: &Snapshot, sort: u32, monstre: u32) -> Option<u8> {
    const FIN: [u32; 2] = [141, 405];
    let niveau = instantane.spells.iter().find(|s| s.id == sort)?.levels.iter().max_by_key(|l| l.grade)?;
    let vise = |cible: &str| {
        cible.split(',').any(|m| m.trim().strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) == Some(monstre))
    };
    niveau
        .other_effects
        .iter()
        .filter(|e| FIN.contains(&e.id) && e.target.as_deref().is_some_and(vise))
        .filter_map(|e| u8::try_from(e.delay?).ok().filter(|d| *d > 0))
        .min()
}

/// Les limites par tour de la demande, avec celles que le joueur a choisies ; 0, aucune. Un
/// combat joué n'en a pas : les places y décident.
fn limites_par_tour(request: &Request, ruleset: &Ruleset) -> Vec<(String, u8)> {
    if request.geste_par_geste {
        return Vec::new();
    }
    let est_une_limite = |id: &str| ruleset.budgets.iter().any(|b| b.id == id);
    let choisies = request.etats_declares.iter().filter(|(id, n)| **n > 0 && est_une_limite(id));
    request.budgets.iter().chain(choisies).map(|(id, n)| (id.clone(), *n)).collect()
}

/// Ce que la Rotation et le rejeu partagent : le build résolu, les règles de la
/// classe greffées de tout ce que le build et le deck y ajoutent (Dofus,
/// invocations, mur de bombes), le scénario, et les remarques du calcul
/// (invocations, pièges, tourelles, arme, Dofus) que l'onglet Rotation affiche,
/// jointes aux hypothèses du build après celles de l'équipement, chacune avec
/// ce qu'elle concerne : l'onglet les range par sujet.
pub(crate) fn preparer(
    request: &Request,
) -> Result<(dofus_build::BuildInput, Resolved, Ruleset, Scenario, Vec<(&'static str, String)>), String> {
    let build = request.build.normalise();
    let mut resolved = resolve_build(&build)?;
    if let Some(a) = &request.ajout {
        appliquer_l_ajout(&mut resolved, a)?;
    }
    let depart = resolved.assumptions.len();
    let mut sujets: Vec<&'static str> = Vec::new();
    let mut noter = |hypotheses: &mut Vec<String>, sujet: &'static str, notes: Vec<String>| {
        sujets.extend(std::iter::repeat_n(sujet, notes.len()));
        hypotheses.extend(notes);
    };
    // Les objets que la dernière note de sortie change, pas encore relevés :
    // les remarques du calcul le disent aussi.
    let a_relever = crate::donnees::objets_a_relever(&build.items).into_iter().collect();
    noter(&mut resolved.assumptions, "Équipement", a_relever);
    let mut ruleset = load_ruleset(build.class)?;
    if request.geste_par_geste {
        ruleset.pour_le_combat();
    } else {
        ruleset.pour_la_rotation();
    }
    crate::objets_de_classe::sur_les_regles(&mut ruleset, &resolved);
    let mut ruleset = if ruleset.costly.is_empty() {
        ruleset
    } else {
        ruleset.avec_mecaniques(&request.mecaniques_de(&ruleset))
    };
    ruleset.spells.extend(sorts_communs().iter().cloned());
    if !ruleset.lineages.is_empty() {
        ultimes_au_niveau(&mut ruleset, &snapshot_for(build.class)?, request.lignee_niveau.unwrap_or(5).clamp(1, 5));
    }
    let limites = limites_par_tour(request, &ruleset);
    if !request.geste_par_geste {
        noter(&mut resolved.assumptions, "Compteurs", ruleset.player_notes(&request.deck, &limites));
    }
    ruleset.pour_le_deck(&request.deck);
    // Sur la carte, ce que « Inclure les dommages de poussée » déclarait se lit :
    // l'Œil du Cauchemar suit les poussées des sorts qui butent, les Bottes du
    // Cul Botté celles de leurs deux cases sur l'ennemi au contact.
    let sur_la_carte;
    let (request, bottes_butent) = match &request.placement {
        Some(p) => {
            let bonus_portee = resolved.totals.get("range").copied().unwrap_or(0);
            let pose = crate::grille::placer(p, &ruleset, &request.deck, bonus_portee)?;
            let butent = !pose.poussees.is_empty() || pose.jets.values().any(|j| !j.poussees.is_empty());
            sur_la_carte = Request { poussees_bloquees: butent, ..request.clone() };
            (&sur_la_carte, crate::grille::bute_au_contact(p, 2)?)
        }
        None => (request, request.poussees_bloquees),
    };
    let entravants = if request.poussees_bloquees && resolved.puissance_si_poussee > 0 {
        snapshot_for(build.class)?.sorts_qui_entravent_le_lanceur()
    } else {
        Vec::new()
    };
    let (ruleset, places_manquees, au_tour_1) = avec_les_effets_de_dofus(ruleset, request, &resolved, &entravants)?;
    noter(&mut resolved.assumptions, "Équipement", places_manquees);
    noter(&mut resolved.assumptions, "Tour 1", au_tour_1.into_iter().collect());
    let (ruleset, notes_des_invocations) = avec_les_invocations(ruleset, request, &build, &resolved)?;
    noter(&mut resolved.assumptions, "Invocations", notes_des_invocations);
    if ruleset.resource("mot_alchimique").is_some() && request.deck.iter().any(|s| s == "mot_alchimique") {
        let ou = if request.placement.is_some() {
            "votre Fiole sur la case libre d'où son explosion touche le plus d'ennemis : vos sorts de zone la \
             remplissent en frappant"
        } else {
            "votre Fiole au contact de la cible : vos sorts de zone la remplissent en frappant, et son \
             explosion touche la cible et les ennemis à 2 cases"
        };
        noter(&mut resolved.assumptions, "Fiole", vec![ou.to_string()]);
    }
    let (ruleset, notes_des_tourelles) = avec_les_tourelles(ruleset, request, &build, &resolved)?;
    noter(&mut resolved.assumptions, "Tourelles", notes_des_tourelles);
    let (ruleset, notes_des_pieges) = avec_les_pieges(ruleset, request, &build)?;
    noter(&mut resolved.assumptions, "Pièges", notes_des_pieges);
    let mut ruleset = if build.class == crate::bombes::ROUBLARD {
        let (ruleset, notes) = avec_le_mur_de_bombes(ruleset, request, build.level, build.class)?;
        noter(&mut resolved.assumptions, "Bombes", notes);
        ruleset
    } else {
        ruleset
    };
    let reach = match request.position.as_deref().or(request.reach.as_deref()) {
        Some("melee") => Reach::Melee,
        _ => Reach::Ranged,
    };
    // L'arme du build, un sort de plus que le joueur met au deck ou non.
    let maitrise = request.maitrise_d_arme.map_or(crate::armes::MAITRISE_PAR_DEFAUT, i32::from);
    if let Some(arme) = crate::armes::sort(&resolved, maitrise, reach) {
        if request.deck.iter().any(|d| d == crate::armes::ID) && !hors_de_la_position(request, &arme) {
            let hypotheses = crate::armes::hypotheses(&resolved, reach);
            noter(&mut resolved.assumptions, "Arme", hypotheses);
        }
        ruleset.spells.push(arme);
    }
    // Les sorts temporaires des objets portés, que le joueur met au deck ou non.
    let notes = crate::sorts_d_objets::greffer(&mut ruleset, &resolved);
    noter(&mut resolved.assumptions, "Équipement", notes);
    // Les effets spéciaux des objets portés : tour par tour, et en réponse à
    // ce que font les sorts.
    let combat = crate::effets_d_objets::Combat {
        ennemis: request.targets.unwrap_or(1).clamp(1, MAX_ENNEMIS),
        poussees_bloquees: bottes_butent,
        sur_la_carte: request.placement.is_some(),
        pm_depenses: if request.geste_par_geste {
            to_engine_build(request, &resolved).base_mp
        } else {
            request.pm_depenses.unwrap_or(0).min(resolved.base_mp)
        },
        geste_par_geste: request.geste_par_geste,
    };
    let lectures = if crate::effets_d_objets::lit_la_donnee(&build) {
        crate::effets_d_objets::Lectures::depuis(&snapshot_for(build.class)?)
    } else {
        crate::effets_d_objets::Lectures::default()
    };
    let greffes =
        crate::effets_d_objets::greffer(&mut ruleset, &build, &request.bonus_ecartes, &combat, &lectures);
    noter(&mut resolved.assumptions, "Équipement", greffes.remarques);
    let mut scenario = Scenario {
        // Sur la carte, seules les poussées des objets le lisent : celles des
        // sorts viennent du placement.
        poussees_bloquees: bottes_butent,
        horizon: request.horizon.clamp(1, 20),
        // Une cible par défaut : c'est le combat que décrit le reste de la
        // page, et un joueur qui ne demande rien ne doit pas se voir servir
        // des chiffres de zone.
        targets: request.targets.unwrap_or(1).clamp(1, MAX_ENNEMIS),
        // Borne au nombre de PM que le build porte : on ne depense pas ce
        // qu'on n'a pas.
        pm_depenses: request.pm_depenses.unwrap_or(0).min(resolved.base_mp),
        // Trois cases d'écart épuisent la dégressivité de tous les sorts du
        // parc, qui retirent au plus quatre crans : la borne évite de laisser
        // croire qu'au-delà le réglage change quelque chose.
        etalement: request.etalement.unwrap_or(0).min(4),
        // Chaque sort vise sa meilleure case depuis la position du joueur.
        placement: match &request.placement {
            Some(p) => {
                let bonus_portee = resolved.totals.get("range").copied().unwrap_or(0);
                Some(crate::grille::placer(p, &ruleset, &request.deck, bonus_portee)?)
            }
            None => None,
        },
        etats_declares: request
            .etats_declares
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .chain(compteur_de_lignee(request, &ruleset))
            .collect(),
        reach,
        starting_turn_is_odd: true,
        resistance: Resistance {
            percent: request.resistance_percent.unwrap_or([0; 5]),
            flat: request.resistance_flat.unwrap_or([0; 5]),
            critical: request.resistance_critical.unwrap_or(0),
            percent_spell: request.resistance_spell.unwrap_or(0),
            percent_weapon: request.resistance_weapon.unwrap_or(0),
            percent_melee: request.resistance_melee.unwrap_or(0),
            percent_ranged: request.resistance_ranged.unwrap_or(0),
        },
        budgets: limites,
        dominance: true,
        mode: Mode::Expected,
        prune_spells: true,
    };
    // Les Bottes du Cul Botté poussent la cible à chaque tour : ce que le
    // réglage « La cible subit des dommages de poussée à chaque tour » déclare,
    // pour les classes qui l'ont.
    if greffes.poussee_subie && ruleset.resource("poussee_subie").is_some() {
        scenario.etats_declares.retain(|(id, _)| id != "poussee_subie");
        scenario.etats_declares.push(("poussee_subie".to_string(), 1));
        let bottes = "Bottes du Cul Botté : « La cible subit des dommages de poussée à chaque tour » compté coché";
        noter(&mut resolved.assumptions, "Équipement", vec![bottes.to_string()]);
    }
    if request.geste_par_geste {
        scenario.etats_declares.retain(|(id, _)| id != "poussee_subie");
    }
    // Sur la carte, ce que le calcul suppose des déplacements et des poussées.
    if scenario.placement.is_some() {
        let mut notes = vec!["Personne ne bouge d'un lancer à l'autre, pas même un ennemi poussé".to_string()];
        let poussent = ruleset
            .spells
            .iter()
            .filter(|s| request.deck.contains(&s.id))
            .any(crate::grille::pousse);
        if poussent {
            notes.push(
                "Poussées : un ennemi s'éloigne de la case visée (celui qui s'y tient, de vous), en diagonale à écarts \
                 égaux, sinon le long du plus grand ; d'un même lancer, le plus éloigné part le premier"
                    .to_string(),
            );
            notes.push(
                "Poussées en diagonale : deux cases de poussée par pas, et un seul angle occupé arrête l'ennemi"
                    .to_string(),
            );
            notes.push(
                "Poussées : un mur, un trou ou le bord de la carte arrêtent l'ennemi comme une entité ; le premier \
                 ennemi percuté prend la moitié des dommages, celui collé derrière lui le quart, et ainsi de suite"
                    .to_string(),
            );
        }
        noter(&mut resolved.assumptions, "Placement", notes);
    }
    let remarques: Vec<(&'static str, String)> =
        sujets.into_iter().zip(resolved.assumptions[depart..].iter().cloned()).collect();
    Ok((build, resolved, ruleset, scenario, remarques))
}

/// Les distances auxquelles un sort frappe : sa portée, ou, lancé sur soi, de
/// une case au rayon de sa zone. `None` pour un sort qui ne frappe pas, ou dont
/// la portée ou la zone ne se lisent pas : la position ne l'écarte jamais.
fn atteinte(sort: &dofus_ruleset::SpellDef) -> Option<(u8, u8)> {
    let mut lignes = sort.lines.iter().chain(sort.modes.iter().flat_map(|m| m.lines.iter())).peekable();
    lignes.peek()?;
    let (min, max) = sort.range?;
    if max > 0 {
        return Some((min, max));
    }
    let rayon = lignes.map(|l| l.area.and_then(|a| a.size)).collect::<Option<Vec<u8>>>()?;
    Some((1, rayon.into_iter().max().unwrap_or(0).max(1)))
}

/// Les sorts du deck, arme comprise, que la position du joueur écarte, avec
/// leur nom : à distance, ceux qui ne frappent qu'au contact ; en mêlée, ceux
/// qui exigent deux cases ou plus. Un sort lancé sur soi dont la zone porte à
/// deux cases (Glacier, Cri de Guerre) frappe encore à distance.
pub fn ecartes_par_la_position(request: &Request, ruleset: &Ruleset) -> Vec<(String, String)> {
    ruleset
        .spells
        .iter()
        .filter(|s| request.deck.contains(&s.id) && hors_de_la_position(request, s))
        .map(|s| (s.id.clone(), s.name.fr.clone()))
        .collect()
}

/// Le sort ne peut pas frapper depuis la position du joueur.
fn hors_de_la_position(request: &Request, sort: &dofus_ruleset::SpellDef) -> bool {
    atteinte(sort).is_some_and(|(min, max)| match request.position.as_deref() {
        Some("distance") => max <= 1,
        Some("melee") => min >= 2,
        _ => false,
    })
}

/// Rejoue une rotation donnée, tour par tour, sur le build et le deck de la
/// requête : voir [`Engine::replay`]. Rien n'est élagué, un sort que la
/// recherche aurait écarté se rejoue comme un autre.
pub fn rejouer(request: &Request, tours: &[Vec<String>]) -> Result<dofus_engine::Solution, String> {
    let request = &*request.telle_que_jouee()?;
    let (build, resolved, ruleset, mut scenario, _) = preparer(request)?;
    scenario.prune_spells = false;
    let mut engine_build = to_engine_build(request, &resolved);
    engine_build.name = format!("classe {}", build.class);
    let hors = ecartes_par_la_position(request, &ruleset);
    engine_build.deck.retain(|s| !hors.iter().any(|(id, _)| id == s));
    Engine::new(&ruleset, engine_build, scenario).map_err(|e| e.to_string())?.replay(tours)
}

/// Une demande de conseil : la requête de la rotation affichée, ses lancers
/// tour par tour (par le nom que la rotation leur donne), et le lancer dont on
/// veut les remplaçants.
#[derive(Debug, Deserialize)]
pub struct DemandeDeConseil {
    pub requete: Request,
    pub tours: Vec<Vec<String>>,
    pub tour: usize,
    pub lancer: usize,
}

/// Ce que chaque sort du deck vaudrait à la place d'un lancer de la rotation,
/// à cet instant : voir [`Engine::remplacants`].
pub fn conseil_json(demande: &DemandeDeConseil) -> Result<String, String> {
    let requete = &*demande.requete.telle_que_jouee()?;
    let (build, resolved, ruleset, mut scenario, _) = preparer(requete)?;
    scenario.prune_spells = false;
    let mut engine_build = to_engine_build(requete, &resolved);
    engine_build.name = format!("classe {}", build.class);
    let hors = ecartes_par_la_position(requete, &ruleset);
    engine_build.deck.retain(|s| !hors.iter().any(|(id, _)| id == s));
    let engine = Engine::new(&ruleset, engine_build, scenario).map_err(|e| e.to_string())?;
    let remplacants = engine.remplacants(&demande.tours, demande.tour, demande.lancer)?;
    let icones: BTreeMap<&str, Option<u32>> = ruleset.spells.iter().map(|s| (s.id.as_str(), s.dofusdb_id)).collect();
    let joue = demande.tours[demande.tour][demande.lancer].clone();
    Ok(serde_json::json!({
        "joue": joue,
        "remplacants": remplacants.iter().map(|c| serde_json::json!({
            "id": c.id,
            "name": c.spell,
            "ap": c.ap_cost,
            "damage": c.damage.as_f64(),
            "dofusdb_id": icones.get(c.id.as_str()).copied().flatten(),
            "icone_objet": if c.id == crate::armes::ID {
                crate::armes::icone(&resolved)
            } else {
                crate::sorts_d_objets::icone(&resolved, &c.id)
            },
        })).collect::<Vec<_>>(),
    })
    .to_string())
}

/// Une reprise : la requête de la rotation suivie, les tours joués, les
/// lancers déjà faits ce tour (par le nom que la rotation leur donne, ou par
/// l'identifiant du sort), et ce qui a changé. En aperçu, rien ne se calcule :
/// la fiche de l'écart reçoit les compteurs nommés à cet instant et les sorts
/// du deck.
#[derive(Debug, Deserialize)]
pub struct DemandeDeReprise {
    pub requete: Request,
    pub tours: Vec<Vec<String>>,
    pub ce_tour: Vec<String>,
    #[serde(default)]
    pub pa_en_moins: i16,
    #[serde(default)]
    pub ennemis: Option<u8>,
    #[serde(default)]
    pub compteurs: BTreeMap<String, u8>,
    #[serde(default)]
    pub apercu: bool,
}

/// Le combat repris là où il en est : voir [`Engine::reprendre`]. Les tours
/// se rendent comme ceux de la Rotation, réduits à ce que le compagnon montre.
pub fn reprise_json(demande: &DemandeDeReprise) -> Result<String, String> {
    let mut requete = demande.requete.telle_que_jouee()?.into_owned();
    if let Some(ennemis) = demande.ennemis {
        requete.targets = Some(ennemis.max(1));
    }
    let (build, resolved, ruleset, mut scenario, _) = preparer(&requete)?;
    scenario.prune_spells = false;
    let mut engine_build = to_engine_build(&requete, &resolved);
    engine_build.name = format!("classe {}", build.class);
    let hors = ecartes_par_la_position(&requete, &ruleset);
    engine_build.deck.retain(|s| !hors.iter().any(|(id, _)| id == s));
    let deck = engine_build.deck.clone();
    let engine = Engine::new(&ruleset, engine_build, scenario).map_err(|e| e.to_string())?;
    let icones: BTreeMap<&str, Option<u32>> = ruleset.spells.iter().map(|s| (s.id.as_str(), s.dofusdb_id)).collect();
    let icone_objet = |id: &str| {
        if id == crate::armes::ID {
            crate::armes::icone(&resolved)
        } else {
            crate::sorts_d_objets::icone(&resolved, id)
        }
    };
    if demande.apercu {
        let valeurs = engine.compteurs_a_la_reprise(&demande.tours, &demande.ce_tour)?;
        let compteurs: Vec<_> = ruleset
            .resources
            .iter()
            .filter_map(|r| {
                let nom = r.name.as_ref()?;
                let valeur = valeurs.iter().find(|(id, _)| id == &r.id)?.1;
                Some(serde_json::json!({ "id": r.id, "nom": nom.fr, "valeur": valeur, "max": r.max }))
            })
            .collect();
        let sorts: Vec<_> = deck
            .iter()
            .filter_map(|id| ruleset.spells.iter().find(|s| &s.id == id))
            .map(|s| {
                serde_json::json!({
                    "id": s.id, "nom": s.name.fr, "dofusdb_id": s.dofusdb_id, "icone_objet": icone_objet(&s.id),
                })
            })
            .collect();
        return Ok(serde_json::json!({ "compteurs": compteurs, "sorts": sorts }).to_string());
    }
    let compteurs: Vec<(String, u8)> = demande.compteurs.iter().map(|(id, v)| (id.clone(), *v)).collect();
    let solution = engine.reprendre(&demande.tours, &demande.ce_tour, demande.pa_en_moins, &compteurs)?;
    let noms = noms_des_notes(&ruleset);
    let turns: Vec<_> = solution
        .turns
        .iter()
        .map(|t| {
            serde_json::json!({
                "turn": t.turn,
                "damage": (t.opening_damage + t.damage).as_f64(),
                "ap_left": t.ap_left,
                "casts": t.casts.iter().map(|c| serde_json::json!({
                    "id": c.id,
                    "name": c.spell,
                    "ap": c.ap_cost,
                    "apart": c.apart,
                    "damage": c.damage.as_f64(),
                    "dofusdb_id": icones.get(c.id.as_str()).copied().flatten(),
                    "icone_objet": icone_objet(&c.id),
                    "indications": indications(&c.notes, &noms),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(serde_json::json!({
        "total": solution.total.as_f64(),
        "turns": turns,
        "targets": requete.targets.unwrap_or(1),
    })
    .to_string())
}

impl Request {
    /// Les mécaniques coûteuses comptées : toutes celles de la classe, sauf
    /// liste donnée.
    fn mecaniques_de(&self, ruleset: &Ruleset) -> Vec<String> {
        self.mecaniques
            .clone()
            .unwrap_or_else(|| ruleset.costly.iter().map(|c| c.id.clone()).collect())
    }
}

pub fn run(request: &Request) -> Result<Outcome, String> {
    run_sous(request, BUDGET_EXACT, TRAVAIL)
}

/// [`run`], sous ce budget de la recherche exacte, un budget nul forçant l'approchée, et ce
/// travail de l'approchée.
fn run_sous(request: &Request, budget: u64, travail: u64) -> Result<Outcome, String> {
    let request = &*request.telle_que_jouee()?;
    let (build, resolved, ruleset, scenario, remarques) = preparer(request)?;
    let hors_position = ecartes_par_la_position(request, &ruleset);
    let dans_la_position = |s: &String| !hors_position.iter().any(|(id, _)| id == s);
    let mecaniques = request.mecaniques_de(&ruleset);
    let mut engine_build = to_engine_build(request, &resolved);
    engine_build.name = format!("classe {}", build.class);
    engine_build.deck.retain(dans_la_position);
    // Deux rotations se valent souvent, et une recherche approchée ne garde pas tout : c'est
    // l'ordre des sorts qui départage. Celui des règles, pas celui où le joueur les a cochés.
    engine_build.deck.sort_by_key(|id| ruleset.spells.iter().position(|s| s.id == *id));
    let cibles = scenario.targets;
    // Le moteur les consomme : la finition les reprend, et le placement se relit dans le
    // scénario pour dire ce qu'il a ignoré.
    let (build_joue, scenario_joue) = (engine_build.clone(), scenario.clone());
    let started = std::time::Instant::now();
    // ⚠️ LE CHEMIN ANNULABLE, et pas `solve()` : un calcul exhaustif peut durer des
    // minutes, et le joueur doit pouvoir reprendre la main par le bouton qui
    // appelle `demander_arret`.
    let engine = Engine::new(&ruleset, engine_build, scenario).map_err(|e| e.to_string())?;
    let (engine, solution, exacte) = if mecaniques.is_empty() || request.exhaustif {
        let solution = engine.solve_annulable().ok_or(ANNULE)?;
        (engine, solution, true)
    } else {
        let engine = engine.sous_budget(budget);
        let (solution, exacte) = exacte_ou_approchee(&engine, travail)?;
        if exacte {
            (engine, solution, true)
        } else {
            let finie = finir(&build_joue.deck, solution, |deck| {
                let build = Build { deck: deck.to_vec(), ..build_joue.clone() };
                let moteur = Engine::new(&ruleset, build, scenario_joue.clone()).map_err(|e| e.to_string())?;
                moteur.solve_approchee(travail / 2).ok_or(ANNULE.to_string())
            })?;
            (engine, finie, false)
        }
    };
    let joues = sorts_joues(&solution);
    // La boucle se cherche sur le même moteur : le graphe entre tours tient le
    // plus souvent en une centaine d'états.
    let limite = if request.exhaustif { u64::MAX } else { BUDGET_EXACT };
    let entiere = exacte.then(|| engine.steady_state_sous(limite)).filter(|b| b.gave_up.is_none());
    let steady = entiere.unwrap_or_else(|| engine.boucle_approchee(BUDGET_EXACT));
    let zones = zones_sans_plafond(&ruleset, &solution, cibles);
    let degressives = zones_degressives(&ruleset, &solution, cibles);
    // Restreint aux sorts que la rotation joue vraiment : lister la forme non
    // dessinée d'un sort qui n'est pas dans le deck serait du bruit.
    let ignores: Vec<String> = dofus_engine::Cibles::depuis(&scenario_joue)
        .placement_ignore(&ruleset)
        .into_iter()
        .filter(|libelle| {
            ruleset
                .spells
                .iter()
                .any(|s| joues.contains(s.id.as_str()) && libelle.starts_with(&s.name.fr))
        })
        .collect();
    // Calculé sur les règles que le moteur a lues : ce que la page montre est
    // ce qu'il a compté.
    let placement = match &request.placement {
        Some(p) => Some(crate::grille::placement_json(
            p,
            &ruleset,
            &request.deck,
            resolved.totals.get("range").copied().unwrap_or(0),
        )?),
        None => None,
    };
    Ok(Outcome {
        resolved,
        sujets_des_remarques: remarques.iter().map(|(s, _)| (*s).to_string()).collect(),
        remarques: remarques.into_iter().map(|(_, t)| t).collect(),
        steady,
        solution,
        ecartes: engine
            .pruned()
            .iter()
            .map(|(s, r)| (s.clone(), r.clone()))
            .collect(),
        zones_sans_plafond: zones,
        zones_degressives: degressives,
        placement_ignore: ignores,
        placement,
        // Les compteurs « invocation_<sort> » sont ceux de la greffe, qui
        // portent ce que joue l'invocation.
        jeu_des_invocations: ruleset
            .resources
            .iter()
            .filter_map(|r| Some((r.id.strip_prefix("invocation_")?.to_string(), r.note.clone()?)))
            .collect(),
        hors_position: hors_position.into_iter().map(|(_, nom)| nom).collect(),
        seconds: started.elapsed().as_secs_f64(),
    })
}

/// Les sorts joués dont les dégâts de zone décroissent avec la distance
/// (`falloff_percent` par cran d'éloignement, au plus `falloff_steps` fois),
/// pour que le joueur sache quels totaux de zone en dépendent ; vide sur une
/// seule cible. Un sort dont le texte dit ses dommages de zone non dégressifs est
/// écarté : le texte prime sur la donnée.
fn zones_degressives(
    ruleset: &dofus_ruleset::Ruleset,
    solution: &dofus_engine::Solution,
    cibles: u8,
) -> Vec<String> {
    if cibles <= 1 {
        return Vec::new();
    }
    let joues: std::collections::BTreeSet<&str> = solution
        .turns
        .iter()
        .flat_map(|t| t.casts.iter())
        .map(|c| c.id.as_str())
        .collect();
    let mut out: Vec<String> = ruleset
        .spells
        .iter()
        .filter(|s| joues.contains(s.id.as_str()))
        .filter(|s| {
            // Le texte du sort prime sur la donnee.
            let dit_non = s.note.as_deref().is_some_and(|n| {
                let n = n.to_lowercase();
                n.contains("ne sont pas dégressif") || n.contains("non dégressif")
            });
            !dit_non
                && s.lines.iter().any(|l| {
                    l.area.as_ref().is_some_and(|a| {
                        a.shape != 'P' && a.falloff_percent > 0 && a.falloff_steps > 0
                    })
                })
        })
        .map(|s| s.name.fr.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn zones_sans_plafond(
    ruleset: &dofus_ruleset::Ruleset,
    solution: &dofus_engine::Solution,
    cibles: u8,
) -> Vec<String> {
    if cibles <= 1 {
        return Vec::new();
    }
    let joues: std::collections::BTreeSet<&str> = solution
        .turns
        .iter()
        .flat_map(|t| t.casts.iter())
        .map(|c| c.id.as_str())
        .collect();
    let mut out: Vec<String> = ruleset
        .spells
        .iter()
        .filter(|s| joues.contains(s.id.as_str()))
        .filter(|s| {
            s.lines.iter().any(|l| {
                l.area
                    .as_ref()
                    .is_some_and(|a| a.max_targets.is_none() && a.shape != 'P')
            })
        })
        .map(|s| s.name.fr.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The spell list a chooser needs, since no import can supply it.
pub fn classes_json() -> Result<String, String> {
    let mut classes = Vec::new();
    for (id, _, label) in CLASSES {
        let mut ruleset = load_ruleset(*id)?;
        ruleset.pour_la_rotation();
        let snapshot = snapshot_for(*id)?;
        let variants: BTreeMap<u32, Option<u32>> = snapshot
            .spells
            .iter()
            .map(|s| (s.id, s.variant_group))
            .collect();
        // Ce que le sort fait, dans les mots du jeu. Le ruleset dit comment il
        // se comporte pour le solveur ; cette phrase-là dit au joueur ce qu'il
        // lit en jeu, et c'est celle qui lui parle.
        let descriptions: BTreeMap<u32, String> = snapshot
            .spells
            .iter()
            .filter_map(|s| s.description_fr.clone().map(|d| (s.id, d)))
            .collect();
        // La lignée qu'un sort exige : le sort ultime de chacune.
        let lignee_du_sort = |s: &dofus_ruleset::SpellDef| match &s.requires {
            Some(dofus_ruleset::Condition::CasterHas { resource }) => {
                ruleset.lineages.iter().find(|l| l.resource.as_ref() == Some(resource)).map(|l| l.id)
            }
            _ => None,
        };
        let spells: Vec<_> = ruleset
            .spells
            .iter()
            .chain(sorts_communs())
            .map(|s| {
                // Les effets dont la magnitude change sur un coup critique : le
                // joueur doit savoir lequel des deux chiffres s'applique à son
                // build, le solveur n'en retenant qu'un.
                let mut critical_effects: Vec<serde_json::Value> = Vec::new();
                for effect in &s.effects {
                    if let dofus_ruleset::Effect::Gain { resource, .. } = effect {
                        if let Some(r) = ruleset.resource(resource) {
                            for m in &r.modifies_damage {
                                use dofus_ruleset::DamageModifier as D;
                                let (label, normal, crit) = match m {
                                    // Sans élément c'est de la Puissance, avec
                                    // c'est un vol de la caractéristique de cet
                                    // élément : le libellé doit le dire.
                                    D::Characteristic {
                                        amount,
                                        critical_amount,
                                        element,
                                        // Le libelle du bonus ne dit pas le
                                        // nombre de cibles ni les PM depenses :
                                        // c'est le moteur qui les applique, pas
                                        // cette liste.
                                        per_target: _,
                                        per_mp_used: _,
                                        per_target_cap: _,
                                    } => (
                                        match element {
                                            None => "Puissance",
                                            Some(dofus_damage::Element::Fire) => "Intelligence",
                                            Some(dofus_damage::Element::Earth) => "Force",
                                            Some(dofus_damage::Element::Air) => "Agilité",
                                            Some(dofus_damage::Element::Water) => "Chance",
                                            Some(dofus_damage::Element::Neutral) => "Force",
                                        },
                                        amount.known().copied(),
                                        *critical_amount,
                                    ),
                                    D::BaseDamage {
                                        amount,
                                        critical_amount,
                                    } => (
                                        "dégâts de base",
                                        amount.known().copied(),
                                        *critical_amount,
                                    ),
                                    D::FlatDamage {
                                        amount,
                                        critical_amount,
                                    } => ("Dommages", amount.known().copied(), *critical_amount),
                                    D::FinalMultiplier {
                                        percent,
                                        critical_percent,
                                        finaux,
                                        in_aura: _,
                                    } => (
                                        // Deux statistiques s'écrivent ainsi :
                                        // les % finaux du lanceur, et les
                                        // dommages subis par la cible.
                                        if *finaux { "% dommages finaux" } else { "Dommages subis" },
                                        percent.known().copied().map(|p| p as i32),
                                        critical_percent.map(|p| p as i32),
                                    ),
                                    D::CriticalRate {
                                        percent,
                                        critical_percent,
                                    } => (
                                        "% de coup critique",
                                        percent.known().copied(),
                                        *critical_percent,
                                    ),
                                    D::CriticalDamage {
                                        amount,
                                        critical_amount,
                                    } => (
                                        "Dommages Critiques",
                                        amount.known().copied(),
                                        *critical_amount,
                                    ),
                                    D::CriticalResistance {
                                        amount,
                                        critical_amount,
                                    } => (
                                        "Résistance Critique retirée",
                                        amount.known().copied(),
                                        *critical_amount,
                                    ),
                                    D::PushDamage {
                                        amount,
                                        critical_amount,
                                    } => (
                                        "Dommages Poussée",
                                        amount.known().copied(),
                                        *critical_amount,
                                    ),
                                    // Sans valeur critique : la liste ne le
                                    // montre pas.
                                    D::DomainPercent { percent, .. } => ("% de dommages", Some(*percent), None),
                                    D::MinimumRolls => continue,
                                };
                                if let (Some(n), Some(c)) = (normal, crit) {
                                    critical_effects.push(serde_json::json!({
                                        "label": label, "normal": n, "critical": c,
                                    }));
                                }
                            }
                        }
                    }
                }
                // Le nom d'une ressource tel que la bulle l'écrit : celui du
                // jeu, sinon son identifiant en clair.
                let nom = |id: &str| {
                    ruleset
                        .resource(id)
                        .and_then(|r| r.name.as_ref())
                        .map_or_else(
                            || {
                                let clair = id.replace('_', " ");
                                let mut lettres = clair.chars();
                                lettres
                                    .next()
                                    .map(|p| p.to_uppercase().collect::<String>() + lettres.as_str())
                                    .unwrap_or_default()
                            },
                            |n| n.fr.clone(),
                        )
                };
                for line in &s.lines {
                    for b in &line.base_bonus {
                        use dofus_ruleset::BaseBonus as B;
                        // Ce qui multiplie le bonus se dit :
                        // « Dégâts de base 15 » seul laisserait
                        // deviner s'il compte par PM, par cible ou
                        // sous un état.
                        let suite = match b {
                            B::PerResource { resource, .. } | B::PerResourceGated { resource, .. } => {
                                format!("par {}", nom(resource))
                            }
                            B::WhileResource { resource, melee, .. } => {
                                format!("avec {}{}", nom(resource), if *melee { ", au contact" } else { "" })
                            }
                            B::PerMpUsed { .. } => "par PM utilisé".to_string(),
                            B::PerExtraTarget { .. } => "par cible en plus".to_string(),
                            B::PerTarget { .. } => "par cible".to_string(),
                            B::PerTargetWhile { resource, .. } => {
                                format!("par cible avec {}", nom(resource))
                            }
                            B::Steps { .. } | B::WhileAll { .. } => String::new(),
                        };
                        let (n, c) = match b {
                            B::PerResource {
                                amount,
                                critical_amount,
                                ..
                            }
                            | B::WhileResource {
                                amount,
                                critical_amount,
                                ..
                            }
                            | B::PerExtraTarget {
                                amount,
                                critical_amount,
                                ..
                            }
                            | B::PerTarget {
                                amount,
                                critical_amount,
                                ..
                            }
                            | B::PerMpUsed {
                                amount,
                                critical_amount,
                                ..
                            }
                            | B::PerTargetWhile {
                                amount,
                                critical_amount,
                                ..
                            }
                            | B::PerResourceGated {
                                amount,
                                critical_amount,
                                ..
                            } => (*amount, *critical_amount),
                            // Les paliers portent leurs valeurs dans la liste,
                            // pas un couple normal/critique.
                            B::Steps { .. } | B::WhileAll { .. } => (0, None),
                        };
                        if let Some(c) = c {
                            critical_effects.push(serde_json::json!({
                                "label": "dégâts de base", "normal": n, "critical": c, "suite": suite,
                            }));
                        }
                    }
                }

                // L'élément, pas son `Option` : `format!("{:?}", l.element)`
                // rendrait « Some(Fire) » et « None », que la page compare
                // à « Feu ».
                let nom = |l: &dofus_ruleset::LineDef| l.element.map(|e| format!("{e:?}"));
                let mut elements: Vec<String> = s.lines.iter().filter_map(nom).collect();
                for effect in &s.effects {
                    match effect {
                        dofus_ruleset::Effect::Schedule { payload, .. } => {
                            elements.extend(payload.iter().filter_map(nom))
                        }
                        dofus_ruleset::Effect::Gain { resource, .. } => {
                            if let Some(r) = ruleset.resource(resource) {
                                elements.extend(
                                    r.while_present
                                        .iter()
                                        .flat_map(|e| e.lines.iter())
                                        .filter_map(nom),
                                );
                            }
                        }
                        _ => {}
                    }
                }
                elements.sort();
                elements.dedup();

                // Ce que lit « Limiter à l'orientation » : les éléments où le
                // sort frappe vraiment, pièges et invocations compris, s'il
                // frappe dans le meilleur élément du lanceur, et s'il agit dans
                // le modèle. Les pièges n'ont pas de ligne dans les règles et
                // les invocations frappent par leur relevé : sans eux, ils
                // passeraient le filtre comme des sorts sans élément.
                let gagnees: Vec<&dofus_ruleset::LineDef> = s
                    .effects
                    .iter()
                    .filter_map(|e| match e {
                        dofus_ruleset::Effect::Gain { resource, .. } => ruleset.resource(resource),
                        _ => None,
                    })
                    .flat_map(|r| r.while_present.iter().flat_map(|e| e.lines.iter()))
                    .collect();
                let toutes: Vec<&dofus_ruleset::LineDef> = s
                    .lines
                    .iter()
                    .chain(&s.trap_lines)
                    .chain(s.modes.iter().flat_map(|m| m.lines.iter()))
                    .chain(s.effects.iter().flat_map(|e| match e {
                        dofus_ruleset::Effect::Schedule { payload, .. } => payload.iter().collect::<Vec<_>>(),
                        _ => Vec::new(),
                    }))
                    .chain(gagnees)
                    .filter(|l| l.du_sort())
                    .collect();
                let mut degats: Vec<String> = toutes.iter().filter_map(|l| nom(l)).collect();
                let mut meilleur = toutes.iter().any(|l| l.best_element);
                let piege = (s.lines.is_empty() && s.effects.is_empty())
                    .then(|| s.dofusdb_id.and_then(|d| crate::reseau::lignes_au_centre(&snapshot, d)))
                    .flatten();
                if let Some((frappent, poisons)) = &piege {
                    degats.extend(frappent.iter().chain(poisons).map(|(e, _)| format!("{e:?}")));
                }
                let releve = crate::invocations::releve();
                let invocation = s.dofusdb_id.and_then(|d| {
                    releve.invocations.iter().find(|v| v.sort == d && (v.classe == *id || v.classe == 0))
                });
                if let Some(inv) = invocation {
                    let autre = inv
                        .autre
                        .and_then(|a| releve.invocations.iter().find(|v| v.classe == 0 && v.monstre == Some(a.monstre)));
                    for v in std::iter::once(inv).chain(autre) {
                        let (es, m) = crate::invocations::elements_de(v, 200);
                        degats.extend(es.iter().map(|e| format!("{e:?}")));
                        meilleur |= m;
                    }
                }
                degats.sort();
                degats.dedup();
                let agit = !s.lines.is_empty()
                    || !s.effects.is_empty()
                    || !s.trap_lines.is_empty()
                    || !s.modes.is_empty()
                    || piege.is_some()
                    || invocation.is_some();
                serde_json::json!({
                    "id": s.id,
                    "dofusdb_id": s.dofusdb_id,
                    "orientation": { "elements": degats, "meilleur": meilleur, "agit": agit },
                    // Le sort a une zone de dégâts à dessiner : KrozZone et
                    // KrozPortal ne proposent que ceux-là.
                    "zone": crate::grille::ligne_dessinee(&ruleset, s).is_some(),
                    "variant_group": s.dofusdb_id.and_then(|d| {
                        variants.get(&d).copied().flatten().or_else(|| {
                            VARIANTES_COMMUNES.iter().find(|(id, _)| *id == d).map(|(_, g)| *g)
                        })
                    }),
                    "name": s.name.fr,
                    // La lignée que le sort exige, pour le sort ultime de chacune :
                    // la page ne montre que celui de la lignée du personnage.
                    "lignee": lignee_du_sort(s),
                    // Le coût et la relance de l'ultime à chaque niveau de lignée,
                    // que la page affiche selon le niveau choisi.
                    "niveaux": lignee_du_sort(s).and(s.dofusdb_id).and_then(|d| snapshot.spells.iter().find(|x| x.id == d))
                        .map(|x| x.levels.iter().map(|l| serde_json::json!({
                            "ap": l.ap_cost, "relance": l.min_cast_interval,
                        })).collect::<Vec<_>>()),
                    "ap": s.ap_cost.base,
                    "casts_per_turn": s.casts_per_turn,
                    "cooldown": s.cooldown_turns,
                    "elements": elements,
                    "open_questions": s.open_questions,
                    "assumptions": s.assumptions,
                    // De quoi bâtir l'infobulle côté page. Le taux de critique
                    // est donné en base : le taux appliqué dépend du bonus
                    // critique du build importé, que la page connaît. Un sort
                    // commun n'est pas dans l'instantané de la classe : sa note
                    // dit ce qu'il invoque.
                    "description": s.dofusdb_id.and_then(|d| descriptions.get(&d)).cloned().or_else(|| {
                        sorts_communs().iter().any(|c| c.id == s.id).then(|| s.note.clone()).flatten()
                    }),
                    "critical_effects": critical_effects,
                    "crit_base": s.crit.base_rate.known().copied(),
                    "can_crit": s.crit.can_crit,
                    "range": s.range,
                    "cast": s.cast,
                    "casts_per_target": s.casts_per_target,
                    // Toutes ses lignes attendent des cartes : il n'a pas de jet de base.
                    "selon_la_main": !s.lines.is_empty() && s.lines.iter().all(|l| ruleset.attend_la_main(l)),
                    "lines": s.lines.iter().filter(|l| l.du_sort() && !ruleset.attend_la_main(l)).map(|l| serde_json::json!({
                        // `Fire`, ou l'élément que le build désigne : un
                        // `Some(Fire)` s'affichait tel quel dans la fiche.
                        "element": match l.element {
                            Some(e) => format!("{e:?}"),
                            None if l.worst_element => "worst".into(),
                            None => "best".into(),
                        },
                        "normal": l.normal.known().copied(),
                        "critical": l.critical.known().copied(),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();

        let budgets: Vec<_> = ruleset
            .budgets
            .iter()
            .map(|b| {
                serde_json::json!({
                    "id": b.id, "name": b.name.fr, "default": b.default,
                    "max": b.max, "note": b.note,
                })
            })
            .collect();

        // Combien de cette classe est réellement modélisé, mesuré contre
        // l'instantané à chaque appel : une classe à moitié faite est
        // annoncée, pas cachée.
        let coverage = snapshot.coverage(&ruleset);
        classes.push(serde_json::json!({
            "id": id, "label": label, "spells": spells, "budgets": budgets,
            // Les compteurs que le joueur renseigne lui-même sur cette classe.
            // La page en fait un champ chacun : elle ne les connaît pas
            // d'avance, elle les DÉCOUVRE ici.
            "etats_declares": ruleset
                .resources
                .iter()
                .filter(|r| r.declared_by_player)
                .map(|r| serde_json::json!({
                    "id": r.id,
                    "label": r.player_label.clone().unwrap_or_else(|| r.id.clone()),
                    "max": r.max,
                    // La valeur de départ du champ : « Vie restante (%) » part
                    // de 100, pas de zéro.
                    "defaut": r.default,
                    "aide": r.note.clone().unwrap_or_default(),
                    "lignee": r.lineage,
                }))
                // Une limite par tour se choisit dans une liste ; 0, aucune.
                .chain(ruleset.budgets.iter().filter_map(|b| b.player.as_ref().map(|p| serde_json::json!({
                    "id": b.id,
                    "label": p.label,
                    "max": p.choices.iter().max(),
                    "defaut": 0,
                    "aide": p.help,
                    "choix": p.choices,
                }))))
                .collect::<Vec<_>>(),
            // Les lignées que la classe choisit avant le combat : la barre du
            // personnage en fait une liste. Vide pour les autres classes.
            "lignees": ruleset
                .lineages
                .iter()
                .map(|l| serde_json::json!({ "id": l.id, "nom": l.name.fr, "effet": l.summary.fr }))
                .collect::<Vec<_>>(),
            // Les mécaniques coûteuses de cette classe, comptées d'office : la
            // page n'en tire que la case du calcul exhaustif. Vide pour la
            // plupart des classes.
            "couteuses": ruleset
                .costly
                .iter()
                .map(|c| serde_json::json!({
                    "id": c.id,
                    "label": c.name.fr,
                    "aide": c.note,
                    "defaut": c.default_on,
                }))
                .collect::<Vec<_>>(),
            "coverage": {
                "complete": coverage.is_complete(),
                // `modelled` dit que les chiffres sont là ; `fully_modelled`
                // que le sort est compris. Le premier seul annoncerait 100 %
                // pour une classe dont aucun sort n'est complet.
                "modelled": coverage.modelled,
                "fully_modelled": coverage.fully_modelled,
                "damaging": coverage.damaging,
                "percent": coverage.percent(),
                "percent_complete": coverage.percent_complete(),
                "missing": coverage.missing,
                "partial": coverage.partial.iter().map(|(nom, n)| serde_json::json!({
                    "name": nom, "gaps": n,
                })).collect::<Vec<_>>(),
            },
        }));
    }
    // Les limites partent avec le catalogue, chargé une fois au
    // démarrage : l'interface les lit au lieu de les recopier.
    Ok(serde_json::json!({
        "classes": classes,
        "limites": {
            "ennemis": MAX_ENNEMIS,
            "critique_certain": dofus_engine::CRITIQUE_CERTAIN,
        },
    })
    .to_string())
}

// ---------------------------------------------------------------------------
// La fiche du build
// ---------------------------------------------------------------------------
//
// Quatre encarts de chiffres, chacun en deux colonnes, dans l'ordre de la page
// d'équipement de DofusBook. « PP » et « PI » s'écrivent en entier : sans
// l'icône de leur page, ils ne se lisent pas.

type Colonne = &'static [(&'static str, &'static str)];

const ENCART_IDENTITE: [Colonne; 2] = [
    &[("pv", "PdV"), ("pp", "Prospection"), ("pa", "PA"), ("pm", "PM"), ("po", "PO")],
    &[("ii", "Initiative"), ("cc", "Critique"), ("ic", "Invocations"), ("so", "Soin")],
];
const ENCART_MOBILITE: [Colonne; 2] = [
    &[("fu", "Fuite"), ("epa", "Esq. PA"), ("epm", "Esq. PM"), ("pd", "Pods")],
    &[("ta", "Tacle"), ("rpa", "Ret. PA"), ("rpm", "Ret. PM")],
];
const ENCART_DOMMAGES: [Colonne; 2] = [
    &[
        ("dnf", "Do Neutre"), ("dtf", "Do Terre"), ("dff", "Do Feu"),
        ("def", "Do Eau"), ("daf", "Do Air"), ("dmg", "Dommages"),
    ],
    &[
        ("dc", "Do Critique"), ("dp", "Do Poussée"), ("dw", "% Do Armes"),
        ("ds", "% Do Sorts"), ("dm", "% Do Mêlée"), ("dd", "% Do Dist"),
    ],
];
const ENCART_RESISTANCES: [Colonne; 2] = [
    &[
        ("rn", "Ré Neutre"), ("rt", "Ré Terre"), ("rf", "Ré Feu"), ("re", "Ré Eau"),
        ("ra", "Ré Air"), ("rc", "Ré Critique"), ("rm", "% Ré Mêlée"), ("rw", "% Ré Armes"),
    ],
    &[
        ("rnp", "% Ré Neutre"), ("rtp", "% Ré Terre"), ("rfp", "% Ré Feu"),
        ("rep", "% Ré Eau"), ("rap", "% Ré Air"), ("rp", "Ré Poussée"), ("rd", "% Ré Dist"),
    ],
];

/// Les caractéristiques : code DofusBook, libellé, et si la Puissance s'y
/// ajoute pour les dégâts (la colonne « + Puissance » : la Force à 1060
/// frappe comme 1170 avec 110 de Puissance).
const CARACTERISTIQUES: [(&str, &str, bool); 6] = [
    ("vi", "Vitalité", false),
    ("sa", "Sagesse", false),
    ("fo", "Force", true),
    ("in", "Intelligence", true),
    ("ch", "Chance", true),
    ("ag", "Agilité", true),
];

/// Compose la fiche à partir de ce que DofusBook a calculé.
fn fiche_dofusbook(input: &BuildInput, dofusbook: &serde_json::Value) -> serde_json::Value {
    let stats = &dofusbook["stats"];
    let details = &dofusbook["details"];
    // Une statistique absente vaut zéro : DofusBook affiche « 0 Soin », pas un
    // trou. Le calcul n'écrit pas les totaux nuls, l'affichage les rétablit.
    let valeur = |code: &str| Some(stats[code].as_f64().unwrap_or(0.0));
    let ligne = |code: &str, label: &str| {
        serde_json::json!({
            "label": label,
            "value": valeur(code),
            // La provenance, telle que DofusBook la détaille : « Capital 300,
            // Parchemin 100, Corne de Torkélonia 70 ».
            "detail": details[code].clone(),
        })
    };
    let encart = |colonnes: &[Colonne; 2]| -> serde_json::Value {
        colonnes
            .iter()
            .map(|c| c.iter().map(|(code, label)| ligne(code, label)).collect::<Vec<_>>())
            .collect::<Vec<_>>()
            .into()
    };

    // Le capital et le parchemin viennent de la charge d'origine, ni du
    // détail ni de la charge normalisée : `normalise` replie `carac` dans
    // `invested` puis le vide, pour que le résolveur ne compte pas deux fois
    // les mêmes points.
    let carac = if input.carac.is_empty() {
        input.raw_stuff.as_ref().map(|r| &r.stuff_carac).unwrap_or(&input.carac)
    } else {
        &input.carac
    };
    let puissance = valeur("pu").unwrap_or(0.0);
    let caracteristiques: Vec<_> = CARACTERISTIQUES
        .iter()
        .map(|(code, label, avec_puissance)| {
            let total = valeur(code);
            serde_json::json!({
                "label": label,
                "value": total,
                "puissance": if *avec_puissance { total.map(|t| t + puissance) } else { None },
                "base": carac.get(&format!("base_{code}")),
                "parcho": carac.get(&format!("scroll_{code}")),
                "detail": details[*code].clone(),
            })
        })
        .collect();

    serde_json::json!({
        "identite": encart(&ENCART_IDENTITE),
        "caracteristiques": caracteristiques,
        "puissance": ligne("pu", "Puissance"),
        "mobilite": encart(&ENCART_MOBILITE),
        "dommages": encart(&ENCART_DOMMAGES),
        "resistances": encart(&ENCART_RESISTANCES),
        "dommages_finaux": valeur("deg"),
    })
}

/// Les chiffres où notre calcul et celui de DofusBook divergent : si notre
/// catalogue a vieilli sur un objet de ce build, le joueur le lit sur sa fiche
/// plutôt que sur un total faux. Seules les lignes qui entrent dans un calcul de
/// dégâts sont comparées.
fn ecarts_avec_dofusbook(
    r: &Resolved,
    dofusbook: &serde_json::Value,
    fiche: &crate::fiche::Fiche,
) -> Vec<serde_json::Value> {
    let stats = &dofusbook["stats"];
    // Les dommages d'un Dofus porté sans son bonus dans DofusBook se retirent :
    // l'Harmonie de Pandala du Tacheté est comptée ici, pas dans leur fiche, et
    // la fiche le dit déjà dans ce qui est supposé.
    let dommages = |i: usize| f64::from(r.profile.elements[i].flat_damage - r.dommages_des_dofus_portes);
    // Indices du profil : Feu, Terre, Air, Eau, Neutre.
    let paires: [(&str, &str, f64); 14] = [
        ("fo", "Force", f64::from(r.profile.elements[1].characteristic)),
        ("in", "Intelligence", f64::from(r.profile.elements[0].characteristic)),
        ("ag", "Agilité", f64::from(r.profile.elements[2].characteristic)),
        ("ch", "Chance", f64::from(r.profile.elements[3].characteristic)),
        ("dtf", "Do Terre", dommages(1)),
        ("dff", "Do Feu", dommages(0)),
        ("daf", "Do Air", dommages(2)),
        ("def", "Do Eau", dommages(3)),
        ("dnf", "Do Neutre", dommages(4)),
        ("dc", "Do Critique", f64::from(r.profile.flat_crit_damage)),
        ("cc", "Critique", f64::from(r.crit_bonus_percent)),
        ("pu", "Puissance", f64::from(r.profile.power)),
        ("pa", "PA", f64::from(r.base_ap)),
        ("pm", "PM", f64::from(r.base_mp)),
    ];
    paires
        .iter()
        .filter_map(|(code, label, nous)| {
            // Une ligne touchée par un sort de classe ne se compare pas :
            // DofusBook compte le Prélude au Fer du Forgelance dans la
            // Puissance, notre moteur le lance lui-même. L'écart ne dirait
            // rien d'un catalogue vieilli, seule chose que ce contrôle cherche.
            if fiche.touchees_par_un_sort.iter().any(|c| c == code) {
                return None;
            }
            let eux = stats[*code].as_f64()?;
            ((eux - nous).abs() > 0.5).then(|| {
                serde_json::json!({ "label": label, "dofusbook": eux, "krozties": nous })
            })
        })
        .collect()
}

/// The build alone, with the elemental orientation it implies: a player picks
/// the orientation first and tunes a rotation around it, so the equipment
/// resolves before any spell is chosen.
pub fn resolve_json(input: &BuildInput) -> Result<String, String> {
    // La page ne doit rien interpréter de la charge : elle change de forme au
    // gré de DofusBook, et une page qui la lit se casse en silence à chaque
    // fois. Tout ce qu'elle affiche vient d'ici.
    let normalise = input.normalise();
    let mut r = resolve_build(&normalise)?;
    // Les objets que la dernière note de sortie change, pas encore relevés.
    r.assumptions.extend(crate::donnees::objets_a_relever(&normalise.items));
    let names = ["Feu", "Terre", "Air", "Eau", "Neutre"];
    let elements: Vec<_> = (0..5)
        .map(|i| {
            serde_json::json!({
                "name": names[i],
                "characteristic": r.profile.elements[i].characteristic,
                "flat_damage": r.profile.elements[i].flat_damage,
            })
        })
        .collect();

    // Whatever carries at least half of the highest characteristic counts as
    // part of the build's orientation. A tri-element build keeps three, a mono
    // keeps one, and nothing has to be declared by hand.
    let top = (0..5)
        .map(|i| r.profile.elements[i].characteristic)
        .max()
        .unwrap_or(0);
    let dominant: Vec<&str> = (0..5)
        .filter(|i| top > 0 && r.profile.elements[*i].characteristic * 2 >= top)
        .map(|i| names[i])
        .collect();

    // La fiche : ce que DofusBook montre, relu depuis NOTRE catalogue. Le
    // relire coûte quelques millisecondes sur quatre mille cinq cents objets,
    // et c'est le prix de n'avoir qu'une source pour les chiffres.
    let catalogue = Catalogue::from_json(crate::donnees::OBJETS)?;
    let par_id: BTreeMap<u32, &dofus_build::Item> =
        catalogue.items.iter().map(|i| (i.id, i)).collect();
    // La table des icônes est à côté du catalogue, pas dedans : son
    // absence dégrade l'affichage et ne casse rien.
    let icones: BTreeMap<String, u32> =
        serde_json::from_str(crate::donnees::ICONES_D_OBJETS).unwrap_or_default();
    let fiche: Vec<_> = BuildInput::SLOTS
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            let id = normalise.items.get(i).copied().unwrap_or(0);
            let objet = par_id.get(&id);
            let forgemagie: Vec<_> = normalise
                .forgemagic
                .get(*slot)
                .map(|m| {
                    m.iter()
                        .map(|(code, valeur)| {
                            let (label, compte) = dofus_build::libelle_forgemagie(code);
                            serde_json::json!({
                                "label": label, "amount": valeur, "compte": compte,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let (rang, section) = dofus_build::section_emplacement(slot);
            serde_json::json!({
                "slot": slot,
                "label": dofus_build::libelle_emplacement(slot),
                "section": section,
                "rang": rang,
                "icon": icones.get(&id.to_string()),
                "id": id,
                "name": objet.map(|o| o.name.clone()),
                "level": objet.map(|o| o.level),
                "set": objet.and_then(|o| o.set_id).and_then(|s| {
                    catalogue.sets.iter().find(|x| x.id == s).map(|x| x.name.clone())
                }),
                "stats": objet
                    .map(|o| {
                        o.stats
                            .iter()
                            .map(|(nom, [min, max])| {
                                serde_json::json!({
                                    "label": dofus_build::libelle_stat(nom),
                                    "min": min, "max": max,
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                "forgemagie": forgemagie,
                // ⚠️ UN OBJET INCONNU N'EST PAS UN EMPLACEMENT VIDE. Le premier
                // est une lacune du catalogue dont les statistiques manquent au
                // total ; le second est un choix du joueur.
                "inconnu": id != 0 && objet.is_none(),
                "non_interprete": objet.is_some_and(|o| !o.unmapped_effect_ids.is_empty()),
                // Ce que l'objet fait hors du combat, et ses sorts : la fiche
                // de l'objet au survol.
                "infos": objet.map(|o| o.infos.clone()).unwrap_or_default(),
                "effets": objet.map(|o| crate::sorts_d_objets::sur_la_fiche(o, &normalise.items)).unwrap_or_default(),
                // « Lapement : +35 % Critique », comme l'objet l'écrit en jeu.
                "sorts": objet.map(|o| o.spell_modifiers.iter().map(|m| {
                    let sort = crate::objets_de_classe::nom_du_sort(m.spell)
                        .map_or_else(|| format!("sort {}", m.spell), str::to_string);
                    format!("{sort} : {}", m.libelle())
                }).collect::<Vec<_>>()).unwrap_or_default(),
            })
        })
        .collect();

    // « Exo / Over des items » chez DofusBook : la forgemagie de tous les
    // emplacements, sommée par ligne.
    let mut forgemagie_totale: BTreeMap<String, (i32, bool)> = BTreeMap::new();
    for champ in normalise.forgemagic.values() {
        for (code, valeur) in champ {
            let (label, compte) = dofus_build::libelle_forgemagie(code);
            let entree = forgemagie_totale.entry(label.to_string()).or_insert((0, compte));
            entree.0 += valeur;
        }
    }
    let forgemagie_totale: Vec<_> = forgemagie_totale
        .into_iter()
        .filter(|(_, (v, _))| *v != 0)
        .map(|(label, (valeur, compte))| {
            serde_json::json!({ "label": label, "value": valeur, "compte": compte })
        })
        .collect();

    let investies: Vec<_> = normalise
        .invested
        .iter()
        .filter(|(_, v)| **v != 0)
        .map(|(nom, v)| serde_json::json!({ "label": dofus_build::libelle_stat(nom), "value": v }))
        .collect();
    // Groupées par famille et dans l'ordre du jeu : vingt-huit lignes d'affilée
    // obligent à tout parcourir pour trouver une résistance.
    let mut totaux: Vec<_> = r
        .totals
        .iter()
        .filter(|(_, v)| **v != 0)
        .map(|(nom, v)| {
            let (rang, famille) = dofus_build::famille_stat(nom);
            (rang, dofus_build::libelle_stat(nom).to_string(), famille, *v)
        })
        .collect();
    totaux.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let totaux: Vec<_> = totaux
        .into_iter()
        .map(|(rang, label, famille, valeur)| {
            serde_json::json!({ "label": label, "value": valeur, "famille": famille, "rang": rang })
        })
        .collect();

    // La fiche calculée comme DofusBook la calcule, depuis ses variables.
    let calculee = input.dofusbook.as_ref().map(|variables| {
        let fiche = crate::fiche::calculer(variables, &input.boosts);
        let json = fiche.en_json();
        (fiche, json)
    });

    // La classe se juge ICI, pas au moment de résoudre la rotation : l'équipement
    // vient d'être lu, le joueur est à l'étape 2, et lui dire non maintenant lui
    // épargne de choisir des sorts et de décrire une cible pour rien.
    let supported = ruleset_for(normalise.class).is_some();

    // Les dégâts que chaque sort inflige réellement sur ce build, palier par
    // palier, et non le jet de base, que le joueur ne voit jamais.
    let tables = if supported {
        table_de_degats(&normalise, &r).unwrap_or_default()
    } else {
        serde_json::Map::new()
    };

    // Ce que les objets de classe changent aux sorts, pour que les infobulles
    // montrent le sort tel que le build le lance.
    let sorts_modifies = if supported { sorts_modifies(normalise.class, &r) } else { serde_json::Map::new() };

    Ok(serde_json::json!({
        "damage_tables": tables,
        "sorts_modifies": sorts_modifies,
        // L'arme du build, avec les champs d'un sort du catalogue : le deck de
        // la Rotation et l'infobulle la lisent comme les autres.
        "arme": if supported { crate::armes::fiche(&r) } else { None },
        // Les sorts temporaires des objets, de même.
        "sorts_d_objets": if supported { crate::sorts_d_objets::fiches(&r) } else { Vec::new() },
        // Ce que le calcul lit du build, que le lien de partage emporte.
        "partage": normalise.essentiel(),
        "class": normalise.class,
        "class_name": class_name(normalise.class),
        "class_supported": supported,
        "class_message": if supported { serde_json::Value::Null }
            else { serde_json::json!(unsupported_class_message(normalise.class)) },
        "level": normalise.level,
        // Les emplacements POURVUS, et parmi eux ceux que le catalogue n'a pas
        // su résoudre. Compter les seconds avec les premiers annonce un stuff
        // complet là où la résolution s'est faite sur un personnage nu.
        "items_equipped": normalise.items.iter().filter(|i| **i != 0).count(),
        "items_missing": r.items_missing.len(),
        // La liste, pas seulement le compte : elle dit quel objet manque à
        // un import.
        "items_missing_ids": r.items_missing,
        "ap": r.base_ap,
        "mp": r.base_mp,
        "crit": r.crit_bonus_percent,
        "power": r.profile.power,
        "crit_damage": r.profile.flat_crit_damage,
        "percent_spell": r.profile.percent_spell,
        "percent_weapon": r.profile.percent_weapon,
        "percent_melee": r.profile.percent_melee,
        "percent_ranged": r.profile.percent_ranged,
        "elements": elements,
        "dominant": dominant,
        "multipliers": r.damage_multipliers.iter().map(|(n, p)| {
            serde_json::json!({ "name": n, "percent": p })
        }).collect::<Vec<_>>(),
        // Les bonus de Dofus qui dépendent du combat, ceux des Dofus portés :
        // l'onglet Rotation leur donne une case pour les écarter du calcul.
        "bonus_conditionnels": r.bonus_conditionnels.iter().map(|b| {
            serde_json::json!({ "nom": b.nom, "effet": b.effet, "condition": b.condition, "coche": b.coche })
        }).collect::<Vec<_>>(),
        "sets": r.sets_active.iter().map(|(n, c)| {
            serde_json::json!({ "name": n, "pieces": c })
        }).collect::<Vec<_>>(),
        "assumptions": r.assumptions,
        "uninterpreted": r.uninterpreted,
        // La fiche du build, emplacement par emplacement : son objet, son
        // niveau, ses lignes et sa forgemagie.
        "stuff": fiche,
        "forgemagie_totale": forgemagie_totale,
        "invested": investies,
        "totals": totaux,
        // Présentes seulement quand l'import a transmis les variables de
        // DofusBook : une charge écrite à la main n'en porte pas.
        "fiche_dofusbook": calculee.as_ref().map(|(_, json)| fiche_dofusbook(input, json)),
        "ecarts": calculee.as_ref().map(|(fiche, json)| ecarts_avec_dofusbook(&r, json, fiche)),
    })
    .to_string())
}

/// Les dégâts par tour pour un ennemi, deux, trois, jusqu'à `jusqu_a`. Une
/// résolution complète par valeur : la rotation change avec le nombre
/// d'ennemis, et multiplier le total ne donnerait qu'une règle de trois.
fn balayage_cibles(request: &Request, jusqu_a: u8) -> Vec<serde_json::Value> {
    (1..=jusqu_a.clamp(1, MAX_ENNEMIS))
        .map(|cibles| {
            let mut r = request.clone();
            r.targets = Some(cibles);
            r.targets_sweep = None;
            match run(&r) {
                Ok(o) => serde_json::json!({
                    "targets": cibles,
                    "per_turn": o.steady.per_turn_value(),
                    "total": o.solution.total.as_f64(),
                    // La rotation elle-même, en identifiants : c'est ce qui
                    // permet de dire au joueur QUOI change, et pas seulement
                    // que le chiffre monte.
                    "cycle": o.steady.cycle.iter()
                        .flat_map(|t| t.casts.iter().map(|c| c.id.clone()))
                        .collect::<Vec<_>>(),
                }),
                // Un point qui échoue se dit, il ne disparaît pas : une courbe
                // à trous ressemblerait à un plateau.
                Err(e) => serde_json::json!({ "targets": cibles, "error": e }),
            }
        })
        .collect()
}

pub fn solve_json(request: &Request) -> Result<String, String> {
    let outcome = run(request)?;
    let balayage = request.targets_sweep.map(|n| balayage_cibles(request, n));
    // Spell id to `dofusdb_id`, so the timeline can show an icon per cast;
    // common spells included, for their name and icon.
    let mut ruleset = load_ruleset(request.build.normalise().class)?;
    ruleset.spells.extend(sorts_communs().iter().cloned());
    // L'arme, pour son nom ; son icône est celle de l'objet.
    ruleset.spells.extend(crate::armes::sort(&outcome.resolved, crate::armes::MAITRISE_PAR_DEFAUT, Reach::Ranged));
    // Les sorts d'objet aussi, l'icône de leur objet.
    ruleset.spells.extend(crate::sorts_d_objets::sorts(&outcome.resolved));
    let icone_arme = crate::armes::icone(&outcome.resolved);
    // Les dégâts qu'un objet inflige de lui-même (Crocobur, Bottes du Cul
    // Botté) portent l'icône de l'objet.
    let icones_d_objets: BTreeMap<String, u32> =
        serde_json::from_str(crate::donnees::ICONES_D_OBJETS).unwrap_or_default();
    let icone_objet = |id: &str| {
        if id == crate::armes::ID {
            icone_arme
        } else if let Some((_, objet)) = crate::effets_d_objets::source(id) {
            icones_d_objets.get(&objet.to_string()).copied()
        } else {
            crate::sorts_d_objets::icone(&outcome.resolved, id)
        }
    };
    let icons: BTreeMap<&str, Option<u32>> = ruleset
        .spells
        .iter()
        .map(|s| (s.id.as_str(), s.dofusdb_id))
        .collect();
    // Les effets de chaque sort autres que ses dégâts, que la frise écrit sous
    // son nom : depuis l'instantané de la classe, ou le relevé des sorts
    // d'objet.
    let instantane = snapshot_for(request.build.normalise().class).ok();
    let du_releve = |id: u32| {
        instantane
            .as_ref()
            .and_then(|i| i.spells.iter().find(|x| x.id == id))
            .or_else(|| crate::sorts_d_objets::sort_du_releve(id))
    };
    let nom_du_releve = |id: u32| du_releve(id).map(|x| x.name.fr.clone());
    // Les remarques rangées par sujet, dans l'ordre où chaque sujet apparaît :
    // un encart chacun.
    let mut groupes: Vec<(&str, Vec<&str>)> = Vec::new();
    for (sujet, texte) in outcome.sujets_des_remarques.iter().zip(&outcome.remarques) {
        match groupes.iter_mut().find(|(s, _)| s == sujet) {
            Some((_, lignes)) => lignes.push(texte),
            None => groupes.push((sujet, vec![texte])),
        }
    }
    let remarques_par_sujet: Vec<serde_json::Value> = groupes
        .into_iter()
        .map(|(sujet, lignes)| serde_json::json!({ "sujet": sujet, "lignes": lignes }))
        .collect();
    let effets: BTreeMap<&str, Vec<String>> = ruleset
        .spells
        .iter()
        .filter_map(|s| {
            let phrases = crate::effets_secondaires::du_sort(du_releve(s.dofusdb_id?)?, &nom_du_releve).phrases;
            (!phrases.is_empty()).then_some((s.id.as_str(), phrases))
        })
        .collect();
    let nom_de_sort = |id: &str| -> String {
        ruleset.spells.iter().find(|s| s.id == id).map_or_else(
            || crate::effets_d_objets::source(id).map_or_else(|| id.to_string(), |(nom, _)| nom.to_string()),
            |s| s.name.fr.clone(),
        )
    };
    // Le nom en jeu des compteurs qui ouvrent ou ferment des sorts : la Lance
    // du Forgelance, le Téléfrag du Xélor.
    let noms = noms_des_notes(&ruleset);
    let rendre = |tours: &[dofus_engine::TurnPlan]| -> Vec<serde_json::Value> {
        tours
            .iter()
            .map(|t| {
                serde_json::json!({
                    "turn": t.turn,
                    "odd": t.odd,
                    "damage": (t.opening_damage + t.damage).as_f64(),
                    "ap_left": t.ap_left,
                    "opening": t.opening,
                    // Ce qui tombe en début de tour, poisons et effets à
                    // retardement : la frise en fait une ligne, avec l'icône
                    // du sort qui l'a posé.
                    "opening_sources": t.opening_sources.iter().map(|(source, d)| {
                        serde_json::json!({
                            "id": source, "name": nom_de_sort(source), "damage": d.as_f64(),
                            "dofusdb_id": icons.get(source.as_str()).copied().flatten(),
                            "icone_objet": icone_objet(source),
                            // Le tour d'une invocation : ce qu'elle a joué.
                            "detail": outcome.jeu_des_invocations.get(source.as_str()),
                        })
                    }).collect::<Vec<_>>(),
                    "casts": t.casts.iter().map(|c| {
                        // Deux lignes de dégâts, pas une somme : ce que le sort
                        // inflige lui-même, et ce qu'il fait tomber d'un état
                        // qu'un autre sort a posé. Les additionner cache que la
                        // Réfraction doit une part de ses chiffres à l'Aiguille.
                        let des_procs: f64 = c.procs.iter().map(|(_, d)| d.as_f64()).sum();
                        serde_json::json!({
                            "id": c.id, "name": c.spell, "ap": c.ap_cost, "ap_left": c.ap_left, "apart": c.apart,
                            "dofusdb_id": icons.get(c.id.as_str()).copied().flatten(),
                            "icone_objet": icone_objet(&c.id),
                            "damage": c.damage.as_f64(),
                            "own": c.damage.as_f64() - des_procs,
                            "procs": c.procs.iter().map(|(source, d)| serde_json::json!({
                                "id": source,
                                "name": nom_de_sort(source),
                                "damage": d.as_f64(),
                            })).collect::<Vec<_>>(),
                            "notes": c.notes,
                            "indications": indications(&c.notes, &noms),
                            // Sous quel nom `placement.sorts` range ce lancer.
                            "vise": outcome.placement.as_ref().and_then(|p| crate::grille::vise(p, c)),
                        })
                    }).collect::<Vec<_>>(),
                })
            })
            .collect()
    };
    // Répartition des dégâts par sort, procs rendus à leur source. Sans ça
    // l'Aiguille ressort à 0 %, alors qu'elle pose l'état dont un autre sort
    // récolte les dégâts en le consommant.
    let mut par_sort: BTreeMap<String, f64> = BTreeMap::new();
    for tour in &outcome.solution.turns {
        for (source, degats) in &tour.opening_sources {
            *par_sort.entry(source.clone()).or_default() += degats.as_f64();
        }
        for lancer in &tour.casts {
            let des_procs: f64 = lancer.procs.iter().map(|(_, d)| d.as_f64()).sum();
            *par_sort.entry(lancer.id.clone()).or_default() += lancer.damage.as_f64() - des_procs;
            for (source, degats) in &lancer.procs {
                *par_sort.entry(source.clone()).or_default() += degats.as_f64();
            }
        }
    }
    let total_reparti: f64 = par_sort.values().sum();
    let mut repartition: Vec<_> = par_sort
        .into_iter()
        .map(|(id, degats)| {
            let nom = nom_de_sort(&id);
            serde_json::json!({
                "id": id,
                "name": nom,
                "damage": degats,
                "share": if total_reparti > 0.0 { degats / total_reparti } else { 0.0 },
                "dofusdb_id": icons.get(id.as_str()).copied().flatten(),
                "icone_objet": icone_objet(&id),
            })
        })
        .collect();
    repartition.sort_by(|a, b| {
        b["damage"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["damage"].as_f64().unwrap_or(0.0))
    });

    let turns = rendre(&outcome.solution.turns);
    let opener = rendre(&outcome.steady.opener);
    let cycle = rendre(&outcome.steady.cycle);

    // Built outside the macro: `json!` reads a bracketed expression as a JSON
    // array rather than as Rust.
    let elements: Vec<_> = ["Feu", "Terre", "Air", "Eau"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            serde_json::json!({
                "name": name,
                "characteristic": outcome.resolved.profile.elements[i].characteristic,
                "flat_damage": outcome.resolved.profile.elements[i].flat_damage,
            })
        })
        .collect();

    Ok(serde_json::json!({
        "build": {
            // Les PA que la rotation joue au premier tour : ceux de la fiche,
            // plus ceux d'un Dofus que le joueur n'a pas écarté. Le Jaune Ocre
            // n'en est pas : il s'ajoute à partir du deuxième tour.
            "ap": to_engine_build(request, &outcome.resolved).base_ap,
            "mp": outcome.resolved.base_mp,
            "crit": outcome.resolved.crit_bonus_percent,
            "power": outcome.resolved.profile.power,
            "crit_damage": outcome.resolved.profile.flat_crit_damage,
            "percent_spell": outcome.resolved.profile.percent_spell,
            "percent_weapon": outcome.resolved.profile.percent_weapon,
            "percent_melee": outcome.resolved.profile.percent_melee,
            "percent_ranged": outcome.resolved.profile.percent_ranged,
            "elements": elements,
            "multipliers": outcome.resolved.damage_multipliers.iter().map(|(n, p)| {
                serde_json::json!({
                    "name": n, "percent": p,
                    "odd_only": request.odd_turns_only.iter().any(|o| o == n),
                })
            }).collect::<Vec<_>>(),
            "sets": outcome.resolved.sets_active.iter().map(|(n, c)| {
                serde_json::json!({ "name": n, "pieces": c })
            }).collect::<Vec<_>>(),
            "assumptions": outcome.resolved.assumptions,
            "uninterpreted": outcome.resolved.uninterpreted,
        },
        "rotation": {
            "remarques": outcome.remarques,
            "remarques_par_sujet": remarques_par_sujet,
            "effets": effets,
            "total": outcome.solution.total.as_f64(),
            "per_turn": outcome.solution.total.as_f64() / f64::from(request.horizon.max(1)),
            "ap_wasted": outcome.solution.turns.iter().map(|t| i32::from(t.ap_left)).sum::<i32>(),
            "states": outcome.solution.inter_turn_states,
            "seconds": outcome.seconds,
            "turns": turns,
            "repartition": repartition,
            "targets": request.targets.unwrap_or(1),
            "targets_sweep": balayage,
            "zones_sans_plafond": outcome.zones_sans_plafond,
            "zones_degressives": outcome.zones_degressives,
            "placement_ignore": outcome.placement_ignore,
            "placement": outcome.placement,
            "ecartes": outcome.ecartes.iter().map(|(s, r)| {
                serde_json::json!({ "sort": s, "raison": r })
            }).collect::<Vec<_>>(),
            "hors_position": outcome.hors_position,
            // L'opener et la boucle : la vraie réponse à « qu'est-ce que je
            // joue », l'horizon n'étant qu'une fenêtre arbitraire.
            "steady": {
                "opener": opener,
                "cycle": cycle,
                "per_turn": outcome.steady.per_turn_value(),
                "cycle_length": outcome.steady.cycle.len(),
                "states": outcome.steady.states,
                "edges": outcome.steady.edges,
                // Une boucle absente parce que le graphe est trop grand n'est
                // pas une absence de boucle : le dire, et dire laquelle des
                // deux bornes a cédé.
                "gave_up": match outcome.steady.gave_up {
                    Some(dofus_engine::GaveUp::TooManyStates) => Some("states"),
                    Some(dofus_engine::GaveUp::TooMuchWork) => Some("work"),
                    Some(dofus_engine::GaveUp::NotConverged) => Some("convergence"),
                    None => None,
                },
                "too_large": outcome.steady.gave_up.is_some(),
                // Les plafonds de Howard, qui cherche la boucle au-delà de ceux
                // de Karp : ce sont eux qui font renoncer.
                "max_states": dofus_engine::Engine::MAX_CYCLE_STATES,
                "max_edges": dofus_engine::Engine::MAX_CYCLE_EDGES,
            },
        },
    })
    .to_string())
}

/// Les noms en jeu de ce que citent les notes du moteur : états et combinaisons.
fn noms_des_notes(ruleset: &Ruleset) -> BTreeMap<&str, &str> {
    let etats = ruleset.resources.iter().filter_map(|r| Some((r.id.as_str(), r.name.as_ref()?.fr.as_str())));
    let combinaisons = ruleset.hand.iter().flat_map(|main| &main.combinations);
    etats.chain(combinaisons.map(|c| (c.id.as_str(), c.name.fr.as_str()))).collect()
}

/// Ce qu'un lancer ouvre, exige ou ferme, pour la page : « Pose Lance »,
/// « Exige Téléfrag », « Joue Carré d'As », « +1 PA », « Termine le tour ». Un
/// compteur sans nom en jeu ne se cite pas ; les autres notes du moteur restent
/// dans `notes`.
fn indications(notes: &[String], noms: &BTreeMap<&str, &str>) -> Vec<String> {
    notes
        .iter()
        .filter_map(|n| {
            for (verbe, dit) in [("pose ", "Pose"), ("exige ", "Exige"), ("retire ", "Retire")] {
                if let Some(id) = n.strip_prefix(verbe) {
                    return noms.get(id).map(|nom| format!("{dit} {nom}"));
                }
            }
            if let Some(quoi) = n.strip_prefix("joue ") {
                let sans_nom = if quoi == "sa couleur" { "sa Couleur" } else { "la Main" };
                return Some(format!("Joue {}", noms.get(quoi).unwrap_or(&sans_nom)));
            }
            if n.starts_with('+') && n.ends_with(" PA") {
                return Some(n.clone());
            }
            (n == "termine le tour").then(|| "Termine le tour".to_string())
        })
        .collect()
}

/// Les sorts que les objets portés modifient, par identifiant de sort des
/// règles : leurs limites et règles de lancer modifiées, le critique ajouté à
/// leur taux de base, et d'où ça vient.
fn sorts_modifies(classe: u32, resolu: &Resolved) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    let Ok(mut regles) = load_ruleset(classe) else { return out };
    crate::objets_de_classe::sur_les_regles(&mut regles, resolu);
    for s in &regles.spells {
        let Some(id) = s.dofusdb_id else { continue };
        let sources = crate::objets_de_classe::sources(resolu, id);
        if sources.is_empty() {
            continue;
        }
        out.insert(
            s.id.clone(),
            serde_json::json!({
                "ap": s.ap_cost.base,
                "range": s.range,
                "cast": s.cast,
                "cooldown": s.cooldown_turns,
                "casts_per_turn": s.casts_per_turn,
                "casts_per_target": s.casts_per_target,
                "crit_objets": crate::objets_de_classe::critique_des_objets(resolu, id),
                "sources": sources,
            }),
        );
    }
    out
}

/// Les fourchettes de dégâts de chaque sort, pour ce build, palier par palier,
/// par un moteur au deck complet de la classe : les mêmes chiffres que la
/// rotation, sans seconde implémentation côté page.
fn table_de_degats(
    build: &BuildInput,
    resolved: &Resolved,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    tables_par_lots(build, resolved, dofus_engine::MAX_SPELLS)
}

/// Ce que compte une charge de cette ligne : « Pilier ». `None`, la page dit
/// « charge ».
pub(crate) fn unite_des_charges<'a>(
    ruleset: &'a dofus_ruleset::Ruleset,
    ligne: &dofus_engine::DamageRow,
) -> Option<&'a str> {
    let compteur = ruleset.resource(ligne.resource.as_deref()?)?;
    compteur.unit.as_ref().map(|u| u.fr.as_str())
}

/// La même chose, en lots d'au plus `places_max` places de moteur : un seul
/// sort par moteur à `1`, la référence du test qui vérifie que le découpage ne
/// perd aucune table.
fn tables_par_lots(
    build: &BuildInput,
    resolved: &Resolved,
    places_max: usize,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let mut ruleset = load_ruleset(build.class).ok()?;
    crate::objets_de_classe::sur_les_regles(&mut ruleset, resolved);
    // L'arme aussi, à la Maîtrise par défaut et à distance, comme le reste de
    // la table : son infobulle le dit.
    ruleset.spells.extend(crate::armes::sort(resolved, crate::armes::MAITRISE_PAR_DEFAUT, Reach::Ranged));
    // Les sorts d'objet, avec le compteur de leur renfort s'ils en posent un.
    crate::sorts_d_objets::greffer(&mut ruleset, resolved);
    let mut out = serde_json::Map::new();
    // Par lots qui tiennent dans le moteur : il plafonne à 32 places (ses
    // masques sont des u32), et un sort à modes de lancer en prend une par mode
    // en plus de la sienne. Chaque lot est un moteur à part, sans coût ici
    // puisqu'aucune rotation n'est cherchée. Un lot que le moteur refuse encore
    // se reprend sort par sort.
    let mut lots: Vec<Vec<&dofus_ruleset::SpellDef>> = Vec::new();
    let mut places = 0;
    for s in &ruleset.spells {
        let prend = 1 + s.modes.len();
        if lots.is_empty() || places + prend > places_max {
            lots.push(Vec::new());
            places = 0;
        }
        if let Some(lot) = lots.last_mut() {
            lot.push(s);
        }
        places += prend;
    }
    let moteur_pour = |lot: &[&dofus_ruleset::SpellDef]| {
        let deck: Vec<String> = lot.iter().map(|s| s.id.clone()).collect();
        Engine::new(
            &ruleset,
            Build {
                name: String::new(),
                profile: resolved.profile,
                base_ap: resolved.base_ap,
                base_mp: 3,
                crit_bonus_percent: resolved.crit_bonus_percent,
                // Les bonus multiplicatifs du build, Dofus compris : sans
                // eux, l'infobulle contredirait la rotation affichée juste
                // en dessous. En `Always`, sauf ceux que le jeu décrit tour
                // par tour : la table lisant un tour impair, l'infobulle
                // montre le Rêve Nébuleux à +20 %, comme la rotation ses
                // tours impairs.
                modifiers: resolved
                    .damage_multipliers
                    .iter()
                    .map(|(name, percent)| BuildModifier {
                        id: name.clone(),
                        percent: *percent,
                        when: match resolved.tours.get(name) {
                            Some(dofus_build::Tours::Impairs) => When::OddTurns,
                            Some(dofus_build::Tours::Pairs) => When::EvenTurns,
                            None => When::Always,
                        },
                    })
                    .collect(),
                deck,
            },
            Scenario {
                poussees_bloquees: false,
                horizon: 1,
                pm_depenses: 0,
                etalement: 0,
                placement: None,
                etats_declares: vec![],
                // L'infobulle d'un sort dit ce qu'il fait SUR UNE CIBLE. Le
                // multi-cibles se lit sur le graphique, pas ici : une
                // fourchette qui changerait avec un réglage fait ailleurs sur
                // la page serait illisible.
                targets: 1,
                starting_turn_is_odd: true,
                resistance: Resistance::NONE,
                prune_spells: false,
                budgets: Vec::new(),
                dominance: true,
                mode: Mode::Expected,
                reach: Reach::Ranged,
            },
        )
    };
    let par_element = |lignes: &[dofus_engine::ElementRow]| -> Vec<serde_json::Value> {
        let une = |e: &dofus_engine::ElementRow| {
            serde_json::json!({
                "element": format!("{:?}", e.element),
                "normal": [e.normal.0, e.normal.1],
                "critical": e.critical.map(|(a, b)| vec![a, b]),
            })
        };
        lignes.iter().map(une).collect()
    };
    // Le coup de ce que le sort invoque : la Fiole qui explose.
    let d_une_invocation = |r: &dofus_engine::StateDamageRow| {
        let coup = ruleset.resource(&r.state).and_then(|e| e.while_present.get(r.effect));
        coup.is_some_and(|c| c.lines.iter().any(|l| l.invocation.is_some()))
    };
    let mut lire = |moteur: &Engine, lot: &[&dofus_ruleset::SpellDef]| {
        for spell in lot {
            let mut lignes: Vec<serde_json::Value> = moteur
                .damage_table(&spell.id)
                .into_iter()
                .map(|r| {
                    serde_json::json!({
                        "charges": r.charges,
                        "unite": unite_des_charges(&ruleset, &r),
                        "normal": [r.normal.0, r.normal.1],
                        "critical": r.critical.map(|(a, b)| vec![a, b]),
                        "by_element": par_element(&r.by_element),
                    })
                })
                .collect();
            if lignes.is_empty() {
                let coups = moteur.state_damage_table(&spell.id).into_iter().filter(d_une_invocation);
                lignes.extend(coups.map(|r| {
                    serde_json::json!({
                        "charges": 0,
                        "unite": null,
                        "normal": [r.normal.0, r.normal.1],
                        "critical": r.critical.map(|(a, b)| vec![a, b]),
                        "by_element": par_element(&r.by_element),
                    })
                }));
            }
            if !lignes.is_empty() {
                out.insert(spell.id.clone(), serde_json::Value::Array(lignes));
            }
        }
    };
    for lot in &lots {
        match moteur_pour(lot) {
            Ok(moteur) => lire(&moteur, lot),
            Err(_) => {
                for spell in lot {
                    if let Ok(moteur) = moteur_pour(&[*spell]) {
                        lire(&moteur, &[*spell]);
                    }
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {

    /// Le Prélude au Fer renseigné dans le build importé ne compte pas dans les
    /// caractéristiques : c'est à la rotation de le proposer dans ses cycles. Son
    /// nom suffit à le rattacher quand l'import perd l'identifiant du sort.
    #[test]
    fn un_bonus_de_classe_sans_identifiant_de_sort_reste_au_solveur() {
        let charge = |effect_id: Option<&str>| -> dofus_build::BuildInput {
            let mut boost = serde_json::json!({
                "name": "Prélude au Fer", "stat": "pu", "percent": 150, "class_id": 20,
            });
            if let Some(e) = effect_id {
                boost["effect_id"] = e.into();
            }
            serde_json::from_value(serde_json::json!({
                "class": 20, "level": 200, "items": [], "boosts": [boost],
            }))
            .unwrap()
        };
        let nu: dofus_build::BuildInput = serde_json::from_value(serde_json::json!({
            "class": 20, "level": 200, "items": [],
        }))
        .unwrap();
        let sans = super::resolve_build(&nu).unwrap().profile.power;
        for e in [None, Some("23841-1-3-1560-0")] {
            let r = super::resolve_build(&charge(e)).unwrap();
            assert_eq!(r.profile.power, sans, "{e:?} : {:#?}", r.assumptions);
            assert!(
                r.assumptions.iter().any(|a| a.contains("non compté ici")),
                "{e:?} : {:#?}",
                r.assumptions
            );
        }
    }

    /// La Puissance d'une Main est au solveur dès qu'un sort la joue.
    #[test]
    fn la_puissance_d_une_main_reste_au_solveur() {
        let modelises = super::bonus_modelises(&load_ruleset(6).unwrap());
        let puissance: Vec<u32> = modelises.iter().filter(|(_, stat)| stat == "pu").map(|(id, _)| *id).collect();
        assert_eq!(puissance, [12842, 12843, 12845, 12848, 12854, 12863, 12864, 12866, 12870, 12877, 12881, 29785]);
    }

    /// Noa frappe à la pose, puis ne repart que sur des dommages de poussée
    /// infligés après lui : un sort du Forgelance qui pousse contre un obstacle le
    /// redéclenche dans le tour ; sans poussée bloquée, rien ; et jamais de
    /// lui-même au début d'un tour.
    #[test]
    fn noa_ne_repart_que_sur_une_poussee() {
        // L'ancienne case « La cible subit des dommages de poussée à chaque tour »,
        // cochée, ne le relance pas non plus.
        let rejoue = |bloquees: bool| {
            let requete: Request = serde_json::from_value(serde_json::json!({
                "class": 20, "level": 200,
                "items": [17573, 14169, 17574, 14092, 14162, 14093, 14161, 18718, 27644, 13673, 0, 13344, 7043, 739, 694, 7754, 6980],
                "deck": ["fer_rouge", "noa", "kyrja", "estoc_brulant"], "horizon": 3, "position": "libre",
                "poussees_bloquees": bloquees, "etats_declares": { "poussee_subie": 1 },
            }))
            .unwrap();
            let tours = [vec!["fer_rouge".to_string()], vec!["noa".into(), "kyrja".into(), "estoc_brulant".into()], vec![]];
            rejouer(&requete, &tours).unwrap()
        };
        let procs = |s: &dofus_engine::Solution| -> Vec<String> {
            s.turns[1].casts.iter().flat_map(|c| c.procs.iter().map(|(n, _)| n.clone())).collect()
        };
        let bloquee = rejoue(true);
        assert_eq!(procs(&bloquee), ["noa"]);
        let libre = rejoue(false);
        assert!(procs(&libre).is_empty(), "{:?}", procs(&libre));
        for s in [&bloquee, &libre] {
            assert!(s.turns.iter().all(|t| t.opening_sources.iter().all(|(n, _)| n != "noa")));
        }
    }

    /// Les dégâts d'un lancer rejoué : le sort `sort` du tour `tour`, dans la
    /// rotation `tours` d'un personnage de niveau 200 sans équipement. Mille
    /// points dans chaque élément : à quelques dizaines de dégâts, l'arrondi de
    /// chaque jet mangerait une part d'un bonus en pourcentage.
    fn degats_rejoues(classe: u32, reglages: serde_json::Value, tours: &[&[&str]], tour: usize, sort: &str) -> f64 {
        let deck: Vec<&str> = tours.iter().flat_map(|t| t.iter().copied()).collect();
        let mut r = serde_json::json!({
            "class": classe, "level": 200, "deck": deck, "horizon": tours.len(),
            "invested": { "strength": 1000, "agility": 1000, "intelligence": 1000, "chance": 1000 },
        });
        r.as_object_mut().unwrap().extend(reglages.as_object().unwrap().clone());
        let requete: Request = serde_json::from_value(r).unwrap();
        let tours: Vec<Vec<String>> = tours.iter().map(|t| t.iter().map(|s| s.to_string()).collect()).collect();
        let s = rejouer(&requete, &tours).unwrap();
        s.turns[tour].casts.iter().find(|c| c.id == sort).map(|c| c.damage.as_f64()).unwrap_or_else(|| panic!("{sort} absent : {s:?}"))
    }

    fn rapport(a: f64, b: f64, attendu: f64) {
        assert!((a / b - attendu).abs() < 0.005, "{a} / {b} = {}, attendu {attendu}", a / b);
    }

    /// Le Masque du Psychopathe donne 10 % de dommages en mêlée, que l'Hystérique,
    /// qui pose le même état, ne donne pas ; un autre masque les retire.
    #[test]
    fn le_psychopathe_donne_dix_pour_cent_en_melee() {
        let melee = serde_json::json!({ "position": "melee" });
        let psy = degats_rejoues(14, melee.clone(), &[&["masque_du_psychopathe", "boliche"]], 0, "boliche");
        let hys = degats_rejoues(14, melee.clone(), &[&["masque_de_l_hysterique", "boliche"]], 0, "boliche");
        rapport(psy, hys, 1.10);
        let quitte = degats_rejoues(14, melee.clone(), &[&["masque_du_psychopathe"], &["masque_de_l_intrepide", "boliche"]], 1, "boliche");
        let intrepide = degats_rejoues(14, melee, &[&["masque_de_l_intrepide", "boliche"]], 0, "boliche");
        rapport(quitte, intrepide, 1.0);
    }

    /// Le Masque du Couard donne 10 % de dommages à distance, que le Pleutre,
    /// qui pose le même état, ne donne pas.
    #[test]
    fn le_couard_donne_dix_pour_cent_a_distance() {
        let rien = serde_json::json!({});
        let couard = degats_rejoues(14, rien.clone(), &[&["masque_du_couard", "distance"]], 0, "distance");
        let pleutre = degats_rejoues(14, rien, &[&["masque_du_pleutre", "distance"]], 0, "distance");
        rapport(couard, pleutre, 1.10);
    }

    /// Berserk donne 10 % de dommages aux sorts ; le relancer les retire.
    #[test]
    fn berserk_donne_dix_pour_cent_aux_sorts_jusqu_a_sa_relance() {
        let rien = serde_json::json!({});
        let berserk = degats_rejoues(11, rien.clone(), &[&["berserk", "supplice"]], 0, "supplice");
        let seul = degats_rejoues(11, rien.clone(), &[&["supplice"]], 0, "supplice");
        rapport(berserk, seul, 1.10);
        let relance = degats_rejoues(11, rien, &[&["berserk"], &[], &["berserk", "supplice"]], 2, "supplice");
        rapport(relance, seul, 1.0);
    }

    /// Manigance : 20 Dommages par cran, deux crans, trois tours.
    #[test]
    fn manigance_donne_vingt_dommages_par_cran() {
        let rien = serde_json::json!({});
        let seul = degats_rejoues(4, rien.clone(), &[&["arnaque"]], 0, "arnaque");
        let un = degats_rejoues(4, rien.clone(), &[&["manigance", "arnaque"]], 0, "arnaque");
        assert!((un - seul - 20.0).abs() < 0.5, "{un} - {seul}");
        let deux = degats_rejoues(4, rien.clone(), &[&["manigance"], &["manigance", "arnaque"]], 1, "arnaque");
        assert!((deux - seul - 40.0).abs() < 0.5, "{deux} - {seul}");
        let troisieme = degats_rejoues(4, rien.clone(), &[&["manigance"], &[], &["arnaque"]], 2, "arnaque");
        assert!((troisieme - seul - 20.0).abs() < 0.5, "{troisieme} - {seul}");
        let quatrieme = degats_rejoues(4, rien, &[&["manigance"], &[], &[], &["arnaque"]], 3, "arnaque");
        assert!((quatrieme - seul).abs() < 0.5, "{quatrieme} - {seul}");
    }

    /// La Sentinelle : 20 % de dommages à distance, moins 2 % par PM dépensé,
    /// les PM du personnage au plus (trois sans équipement).
    #[test]
    fn la_sentinelle_perd_deux_pour_cent_par_pm() {
        let tours: &[&[&str]] = &[&[], &["sentinelle", "fleche_cinglante"]];
        let sans: &[&[&str]] = &[&[], &["fleche_cinglante"]];
        let immobile = serde_json::json!({ "pm_depenses": 0 });
        let trois = serde_json::json!({ "pm_depenses": 3 });
        let base = degats_rejoues(9, immobile.clone(), sans, 1, "fleche_cinglante");
        rapport(degats_rejoues(9, immobile, tours, 1, "fleche_cinglante"), base, 1.20);
        let base3 = degats_rejoues(9, trois.clone(), sans, 1, "fleche_cinglante");
        rapport(degats_rejoues(9, trois, tours, 1, "fleche_cinglante"), base3, 1.14);
    }

    /// Les invocations écartées sortent du deck, celles de la classe et les
    /// communes chacune de son côté ; les autres sorts restent. Absents, les deux
    /// réglages gardent tout.
    #[test]
    fn les_invocations_ecartees_sortent_du_deck() {
        let deck = ["tofu", "invocation_de_l_arakne", "fouet", "invocation_de_chaferfu"];
        let jouee = |reglages: serde_json::Value| -> Vec<String> {
            let mut r = serde_json::json!({ "class": 2, "level": 200, "deck": deck });
            r.as_object_mut().unwrap().extend(reglages.as_object().unwrap().clone());
            let requete: Request = serde_json::from_value(r).unwrap();
            requete.telle_que_jouee().unwrap().deck.clone()
        };
        let reglages = |classe: bool, communes: bool| {
            serde_json::json!({ "invocations_de_classe": classe, "invocations_communes": communes })
        };
        assert_eq!(jouee(reglages(true, false)), ["tofu", "fouet"]);
        assert_eq!(jouee(reglages(false, true)), ["invocation_de_l_arakne", "fouet", "invocation_de_chaferfu"]);
        assert_eq!(jouee(reglages(false, false)), ["fouet"]);
        assert_eq!(jouee(reglages(true, true)), deck);
        assert_eq!(jouee(serde_json::json!({})), deck);
    }

    /// La recherche approchée joue les sorts qui ne valent que par la mécanique.
    ///
    /// Sram, quatorze sorts, quatre tours, trois cibles : sans les vols, aucun des
    /// voleurs ne part, battus par les sorts de dégâts purs. Avec, ils remontent le
    /// total de moitié.
    #[test]
    fn l_approchee_joue_les_sorts_que_la_mecanique_fait_vivre() {
        let requete = |mecaniques: &[&str]| -> Request {
            serde_json::from_value(serde_json::json!({
                "class": 4,
                "level": 200,
                "items": [],
                "invested": { "strength": 250, "intelligence": 250,
                              "chance": 250, "agility": 250 },
                // Douze PA, comme un personnage équipé : à six, les voleurs
                // passent faute de mieux et le test ne dit plus rien.
                "forgemagic": { "a1": {"pa": 1}, "a2": {"pa": 1}, "am": {"pa": 1},
                                "ar": {"pa": 1}, "bo": {"pa": 1} },
                "deck": ["truanderie", "sournoiserie", "fourberie", "arsenic",
                         "fourvoiement", "arnaque", "attaque_mortelle", "cruaute",
                         "poisse", "chausse_trappe", "toxines", "pillage",
                         "coupe_gorge", "larcin"],
                "horizon": 4,
                "targets": 3,
                "mecaniques": mecaniques,
            }))
            .expect("requete valide")
        };
        let joue = |r: Request| -> (f64, usize) {
            let out = run_sous(&r, 0, TRAVAIL).unwrap_or_else(|e| panic!("{e}"));
            let voleurs = out
                .solution
                .turns
                .iter()
                .flat_map(|t| t.casts.iter())
                .filter(|c| {
                    matches!(c.id.as_str(), "fourberie" | "arnaque" | "pillage" | "truanderie")
                })
                .count();
            (out.solution.total.as_f64(), voleurs)
        };
        let (eteint, sans_voleurs) = joue(requete(&[]));
        let (compte, avec_voleurs) = joue(requete(&["vols_de_caracteristique"]));

        assert_eq!(
            sans_voleurs, 0,
            "sans les vols, les voleurs ne valent pas leur place : {eteint:.1}"
        );
        assert!(
            avec_voleurs > 0,
            "la recherche doit les lancer, elle en a joué {avec_voleurs}"
        );
        assert!(
            compte > eteint * 1.3,
            "les vols valent la moitié du total du Sram : {compte:.1} contre {eteint:.1}"
        );
    }

    /// Sans liste, toutes les mécaniques comptent : la requête de la page rend
    /// le total vols compris.
    #[test]
    fn sans_liste_toutes_les_mecaniques_comptent() {
        let requete = |mecaniques: Option<&[&str]>| -> Request {
            let mut v = serde_json::json!({
                "class": 4,
                "level": 200,
                "items": [],
                "invested": { "strength": 250, "intelligence": 250,
                              "chance": 250, "agility": 250 },
                "forgemagic": { "a1": {"pa": 1}, "a2": {"pa": 1}, "am": {"pa": 1},
                                "ar": {"pa": 1}, "bo": {"pa": 1} },
                "deck": ["truanderie", "sournoiserie", "fourberie", "arsenic",
                         "fourvoiement", "arnaque", "attaque_mortelle", "cruaute",
                         "poisse", "chausse_trappe", "toxines", "pillage",
                         "coupe_gorge", "larcin"],
                "horizon": 4,
                "targets": 3,
            });
            if let Some(m) = mecaniques {
                v["mecaniques"] = serde_json::json!(m);
            }
            serde_json::from_value(v).expect("requete valide")
        };
        let total = |r: Request| run(&r).unwrap_or_else(|e| panic!("{e}")).solution.total.as_f64();
        let defaut = total(requete(None));
        assert_eq!(defaut, total(requete(Some(&["vols_de_caracteristique"]))));
        let sans = total(requete(Some(&[])));
        assert!(defaut > sans * 1.3, "les vols comptent d'office : {defaut:.1} contre {sans:.1}");
    }

    /// Sous le budget, la rotation rendue d'office est la meilleure.
    #[test]
    fn sous_le_budget_la_rotation_est_la_meilleure() {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 5, "level": 200, "horizon": 4, "targets": 2,
            "invested": { "strength": 400, "intelligence": 400, "chance": 400, "agility": 400 },
            "deck": ["gelure", "ralentissement", "compte_goutte", "permutation", "petrification",
                     "clepsydre", "glas", "souvenir", "engrenage", "poussiere"],
        }))
        .unwrap();
        let (_, resolved, ruleset, scenario, _) = preparer(&r).unwrap_or_else(|e| panic!("{e}"));
        let trouver = |budget: u64| {
            let moteur = Engine::new(&ruleset, to_engine_build(&r, &resolved), scenario.clone()).unwrap();
            let (solution, exacte) = exacte_ou_approchee(&moteur.sous_budget(budget), TRAVAIL).unwrap();
            (solution.total, exacte)
        };
        let exhaustif = Request { exhaustif: true, ..r.clone() };
        let meilleure = run(&exhaustif).unwrap_or_else(|e| panic!("{e}")).solution.total;
        assert_eq!(trouver(BUDGET_EXACT), (meilleure, true));
        assert!(!trouver(0).1);
    }

    /// La finition joue au mieux les sorts d'une rotation, et eux seuls, et garde celle qu'elle
    /// ne bat pas.
    #[test]
    fn la_finition_joue_au_mieux_les_sorts_de_la_rotation() {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 5, "level": 200, "horizon": 3, "targets": 1, "invested": { "intelligence": 400 },
            "deck": ["gelure", "petrification", "glas", "engrenage"],
        }))
        .unwrap();
        let (_, resolved, ruleset, scenario, _) = preparer(&r).unwrap_or_else(|e| panic!("{e}"));
        let build = to_engine_build(&r, &resolved);
        let moteur = |deck: &[&str]| {
            let build = Build { deck: deck.iter().map(|s| s.to_string()).collect(), ..build.clone() };
            Engine::new(&ruleset, build, scenario.clone()).unwrap()
        };
        let mal_jouee = moteur(&["gelure", "petrification"])
            .replay(&tours(&[&["gelure"], &["gelure", "petrification"], &["gelure"]]))
            .unwrap();
        let chercher = |deck: &[String]| {
            let deck: Vec<&str> = deck.iter().map(String::as_str).collect();
            Ok(moteur(&deck).solve_approchee(TRAVAIL).unwrap())
        };
        let finir = |bonne: &Solution| finir(&build.deck, bonne.clone(), chercher).unwrap().total;
        let des_deux_sorts = moteur(&["gelure", "petrification"]).solve();
        assert!(des_deux_sorts.total > mal_jouee.total);
        assert!(moteur(&["gelure", "petrification", "glas", "engrenage"]).solve().total > des_deux_sorts.total);
        assert_eq!(finir(&mal_jouee), des_deux_sorts.total);
        let imbattable = Solution { total: des_deux_sorts.total + des_deux_sorts.total, ..des_deux_sorts };
        assert_eq!(finir(&imbattable), imbattable.total);
    }

    /// Elle recommence sur les sorts qui restent tant qu'il en tombe, même sans mieux trouver, et
    /// rend la meilleure de toutes.
    #[test]
    fn la_finition_recommence_tant_que_des_sorts_tombent() {
        use dofus_damage::Damage;
        use dofus_engine::{Cast, TurnPlan};
        let rotation = |total: i64, joues: &str| {
            let lancer = |sort: char| Cast {
                id: sort.to_string(),
                spell: String::new(),
                ap_cost: 0,
                ap_left: 0,
                damage: Damage::ZERO,
                procs: vec![],
                notes: vec![],
                apart: false,
            };
            let tour = TurnPlan {
                turn: 1,
                odd: true,
                opening_damage: Damage::ZERO,
                opening_sources: vec![],
                opening: vec![],
                damage: Damage(total),
                casts: joues.chars().map(lancer).collect(),
                ap_left: 0,
            };
            Solution { total: Damage(total), turns: vec![tour], inter_turn_states: 0 }
        };
        let deck = ["a", "b", "c", "d", "e"].map(String::from);
        let cherches = std::cell::RefCell::new(Vec::new());
        let finie = finir(&deck, rotation(6, "abcd"), |deck| {
            cherches.borrow_mut().push(deck.concat());
            Ok(match cherches.borrow().len() {
                1 => rotation(5, "abc"),
                2 => rotation(9, "ab"),
                _ => rotation(7, "ba"),
            })
        });
        assert_eq!(finie.unwrap().total, Damage(9));
        assert_eq!(*cherches.borrow(), ["abcd", "abc", "ab"]);
        let tout_joue = finir(&deck, rotation(3, "edcba"), |_| panic!("rien n'est tombé"));
        assert_eq!(tout_joue.unwrap().total, Damage(3));
    }

    #[test]
    fn hors_budget_la_rotation_a_sa_finition() {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 6, "level": 200, "horizon": 7, "targets": 1, "invested": { "intelligence": 300, "chance": 100 },
            "deck": ["belote", "griffe_de_ceangal", "feulement", "seconde_chance", "destin_d_ecaflip", "topkaj",
                     "griffe_joueuse", "felintion"],
        }))
        .unwrap();
        let (_, resolved, ruleset, scenario, _) = preparer(&r).unwrap_or_else(|e| panic!("{e}"));
        let moteur = Engine::new(&ruleset, to_engine_build(&r, &resolved), scenario).unwrap().sous_budget(0);
        let (sans, exacte) = exacte_ou_approchee(&moteur, 1).unwrap();
        assert!(!exacte);
        assert!(run_sous(&r, 0, 1).unwrap_or_else(|e| panic!("{e}")).solution.total > sans.total);
    }

    /// Le même deck coché dans un autre ordre donne la même rotation.
    #[test]
    fn l_ordre_du_deck_ne_change_pas_la_rotation() {
        let joues = |deck: &[&str]| -> Vec<Vec<String>> {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 4, "level": 200, "horizon": 3, "targets": 1, "invested": { "strength": 400 }, "deck": deck,
            }))
            .unwrap();
            let rotation = run(&r).unwrap_or_else(|e| panic!("{e}")).solution;
            rotation.turns.iter().map(|t| t.casts.iter().map(|c| c.id.clone()).collect()).collect()
        };
        let mut deck = ["fourberie", "arnaque", "pillage", "sournoiserie", "attaque_mortelle", "coupe_gorge"];
        let attendus = joues(&deck);
        deck.reverse();
        assert_eq!(joues(&deck), attendus);
        deck.swap(1, 4);
        assert_eq!(joues(&deck), attendus);
    }

    /// Les règles que le moteur reçoit, avec les compteurs des invocations et des tourelles,
    /// passent le contrôle du chargement.
    #[test]
    fn les_regles_completees_se_tiennent() {
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        for c in v["classes"].as_array().unwrap() {
            let sorts: Vec<&str> = c["spells"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
            for deck in sorts.chunks(16) {
                let r: Request = serde_json::from_value(serde_json::json!({
                    "class": c["id"], "level": 200, "horizon": 2, "targets": 2, "deck": deck,
                }))
                .unwrap();
                let (_, _, mut ruleset, _, _) = preparer(&r.telle_que_jouee().unwrap()).unwrap_or_else(|e| panic!("{e}"));
                // Le moteur ne lit pas ces groupes, ni des sorts hors du deck autre chose que
                // leur nom.
                ruleset.costly.clear();
                let hors_du_deck: Vec<String> =
                    sorts.iter().filter(|s| !deck.contains(s)).map(|s| format!("spell `{s}` ")).collect();
                let mut problemes = ruleset.problems();
                problemes.retain(|p| !hors_du_deck.iter().any(|s| p.starts_with(s)));
                assert_eq!(problemes, Vec::<String>::new(), "{} {deck:?}", c["id"]);
            }
        }
    }

    /// Une invocation prend la place d'une autre : la recherche garde l'état d'où la meilleure
    /// peut encore venir.
    #[test]
    fn une_place_libre_n_est_jamais_ecartee() {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 2, "level": 200, "horizon": 4, "targets": 1, "invested": { "strength": 400 },
            "deck": ["martinet", "invocation_de_chaferfu_lancier", "tofu"],
        }))
        .unwrap();
        let r = &*r.telle_que_jouee().unwrap();
        let (_, resolved, ruleset, scenario, _) = preparer(r).unwrap_or_else(|e| panic!("{e}"));
        let total = |dominance: bool| {
            let scenario = dofus_engine::Scenario { dominance, ..scenario.clone() };
            Engine::new(&ruleset, to_engine_build(r, &resolved), scenario).unwrap().solve().total
        };
        assert_eq!(total(true), total(false));
    }

    /// Hors budget, la demande rend quand même une rotation, à un centième au plus de la
    /// meilleure, sans la dépasser.
    #[test]
    fn hors_budget_la_rotation_reste_bonne() {
        let huppermage = ["runification", "empreinte", "stalagmite", "volcan", "lance_solaire", "lame_astrale"];
        let sram = ["fourberie", "arnaque", "pillage", "sournoiserie", "attaque_mortelle", "coupe_gorge"];
        let ecaflip = ["topkaj", "reflexes", "yams", "bluff", "rekop", "tout_ou_rien"];
        let eniripsa = ["mot_alchimique", "mot_tapageur", "mot_turbulent", "lamentations", "cri_de_guerre", "juron"];
        for (classe, deck) in [(17, huppermage), (4, sram), (6, ecaflip), (7, eniripsa)] {
            let total = |exhaustif: bool| {
                let r: Request = serde_json::from_value(serde_json::json!({
                    "class": classe, "level": 200, "horizon": 5, "targets": 2,
                    "invested": { "strength": 400, "intelligence": 400, "chance": 400, "agility": 400 },
                    "deck": deck, "exhaustif": exhaustif,
                }))
                .unwrap();
                run_sous(&r, 0, TRAVAIL).unwrap_or_else(|e| panic!("{e}")).solution.total.as_f64()
            };
            let (trouvee, meilleure) = (total(false), total(true));
            assert!(trouvee <= meilleure + 0.01, "{trouvee:.1} contre {meilleure:.1}");
            assert!(trouvee >= meilleure * 0.99, "{trouvee:.1} contre {meilleure:.1}");
        }
    }

    /// Au-delà de son budget, la recherche exacte renonce sans rendre de
    /// rotation ; en deçà, elle rend celle de la recherche sans limite.
    #[test]
    fn la_recherche_exacte_renonce_au_dela_de_son_budget() {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 5, "level": 200, "horizon": 3, "targets": 1,
            "invested": { "intelligence": 400 },
            "deck": ["gelure", "petrification", "glas", "engrenage"],
        }))
        .unwrap();
        let r = &*r.telle_que_jouee().unwrap();
        let (_, resolved, ruleset, scenario, _) = preparer(r).unwrap_or_else(|e| panic!("{e}"));
        let moteur = || Engine::new(&ruleset, to_engine_build(r, &resolved), scenario.clone()).unwrap();
        let sans_limite = moteur().solve().total;
        assert!(moteur().sous_budget(0).solve_annulable().is_none(), "aucune recherche ne tient dans zéro nœud");
        assert_eq!(moteur().sous_budget(u64::MAX).solve_annulable().map(|s| s.total), Some(sans_limite));
    }

    /// Un deck dont la boucle a trop d'états en garde une bonne, où comptent aussi les sorts
    /// que la rotation ne joue pas.
    #[test]
    fn un_deck_trop_large_garde_sa_moyenne_sur_la_duree() {
        let joue = |classe: u32, deck: &[String], horizon: u8| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": classe, "level": 200, "horizon": horizon, "targets": 1,
                "invested": { "strength": 400, "intelligence": 400, "chance": 400, "agility": 400 },
                "deck": deck,
            }))
            .unwrap();
            let out = run(&r).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(out.steady.gave_up, None);
            out
        };
        let cra = [
            "fleche_d_expiation", "fleche_de_barrage", "fleche_devorante", "fleche_punitive", "tirs_eloignes",
            "tirs_puissants", "acuite_absolue", "invocation_de_l_arakne", "invocation_de_chaferfu", "sentinelle",
        ];
        let huppermage = [
            "runification", "bouclier_elementaire", "torrent_arcanique", "empreinte", "stalagmite",
            "onde_sismique", "volcan", "lance_solaire", "lame_astrale", "asteroide",
        ];
        for (classe, deck) in [(9, cra), (17, huppermage)] {
            let large = joue(classe, &deck.map(String::from), 1);
            assert_eq!(large.steady.edges, 0, "la meilleure boucle tient, l'essai ne prouve rien");
            let joues: Vec<String> = sorts_joues(&large.solution).into_iter().collect();
            let des_joues = joue(classe, &joues, 1);
            let (large, des_joues) = (large.steady.per_turn_value(), des_joues.steady.per_turn_value());
            assert!(large > des_joues * 1.05, "{large:.1} contre {des_joues:.1}");
        }
    }

    /// A refusal shown to a player names the class and never leaks internal
    /// vocabulary, such as an id or an implementation detail.
    #[test]
    fn the_refusal_names_the_class_and_avoids_jargon() {
        let m = unsupported_class_message(14);
        assert!(m.starts_with("Zobal"), "must open with the class name: {m}");
        for jargon in [
            "fichier de mécaniques",
            "ruleset",
            "snapshot",
            "classe 14",
            "breed",
            "None",
            "Err",
        ] {
            assert!(
                !m.contains(jargon),
                "leaks internal vocabulary {jargon:?}: {m}"
            );
        }
        // It has to say what IS possible, not only what is not.
        assert!(m.contains("Xélor"), "must list what works: {m}");
        // And say the import itself succeeded, so the player does not think
        // their equipment was lost.
        assert!(m.contains("équipement"), "must say the stuff was read: {m}");
    }

    /// L'élément d'une ligne de dégâts arrive à la page en clair : `Earth`,
    /// ou `best` pour une ligne dans le meilleur élément du lanceur, jamais
    /// `Some(Fire)`.
    #[test]
    fn le_catalogue_nomme_l_element_des_lignes() {
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let elements: Vec<String> = v["classes"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["spells"].as_array().unwrap().clone())
            .flat_map(|s| s["lines"].as_array().unwrap().clone())
            .map(|l| l["element"].as_str().unwrap_or("absent").to_string())
            .collect();
        assert!(!elements.is_empty());
        let permis = ["Fire", "Earth", "Air", "Water", "Neutral", "best", "worst"];
        let hors: Vec<&String> = elements.iter().filter(|e| !permis.contains(&e.as_str())).collect();
        assert!(hors.is_empty(), "{hors:?}");
        assert!(elements.iter().any(|e| e == "best"), "aucune ligne en meilleur élément");
    }

    /// Un sort qui ne frappe qu'avec des cartes en main n'a pas de jet de base à montrer.
    #[test]
    fn le_catalogue_ne_donne_pas_de_jet_selon_la_main() {
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let sorts = v["classes"].as_array().unwrap().iter().flat_map(|c| c["spells"].as_array().unwrap());
        let selon_la_main: Vec<(&str, usize)> = sorts
            .filter(|s| s["selon_la_main"] == true)
            .map(|s| (s["id"].as_str().unwrap(), s["lines"].as_array().unwrap().len()))
            .collect();
        assert_eq!(selon_la_main, [("rekop", 0), ("bluff", 0)]);
    }

    /// Un sort qui jette se montre par sa propre frappe, une fois : ni celle de l'objet jeté
    /// ni la Potion Magique du Tonneau, qui ne lui donnent pas non plus un élément.
    #[test]
    fn le_catalogue_montre_un_jet_une_fois() {
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let pandawa = v["classes"].as_array().unwrap().iter().find(|c| c["id"] == 12).unwrap();
        let dit = |id: &str| {
            let s = pandawa["spells"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap();
            (s["lines"].as_array().unwrap().len(), s["orientation"]["elements"].clone(), s["orientation"]["meilleur"] == true)
        };
        for (sort, element) in
            [("propulsion", "Air"), ("pandikulation", "Fire"), ("eau_de_vie", "Water"), ("brancard", "Earth"), ("cascade", "Water")]
        {
            assert_eq!(dit(sort), (1, serde_json::json!([element]), false), "{sort}");
        }
        for porte in ["karcham", "chamrak", "ivresse", "bambou"] {
            assert_eq!(dit(porte), (0, serde_json::json!([]), false), "{porte}");
        }
        // Le Tonneau de l'Ébriété, lui, frappe dans le meilleur élément.
        assert_eq!(dit("ebriete"), (0, serde_json::json!([]), true));
    }

    #[test]
    fn every_class_can_be_named() {
        let sans_nom: Vec<u32> = (1..=21)
            .filter(|id| *id != 19)
            .filter(|id| class_name(*id).is_none())
            .collect();
        assert!(sans_nom.is_empty(), "no snapshot to name: {sans_nom:?}");
    }
    use super::*;

    /// The exact payload the bookmarklet sends, in DofusBook's own shapes. The
    /// command line never exercises them: it feeds a hand-written file with
    /// `class` at the top level, normalised once.
    const CHARGE: &str = r#"{
      "v": 2, "src": "dofusbook",
      "stuff": {"id": 1, "short_url": "XXXXX", "name": "T",
                "character_class": 5, "character_level": 200,
                "stuffItem": {"ch":6988,"am":6597,"a1":6742,"a2":5118,"ce":6598,"bo":3572,
                              "ca":6990,"br":6744,"ar":6989,"fa":2654,"mo":null,
                              "d1":3330,"d2":2829,"d3":1040,"d4":258,"d5":1241,"d6":3992},
                "stuffCarac": {"base_ch": 398}},
      "items_table": [{"id":6988,"official":34330},{"id":6597,"official":31761},
                      {"id":6742,"official":32234},{"id":5118,"official":24035},
                      {"id":6598,"official":31762},{"id":3572,"official":17575},
                      {"id":6990,"official":34332},{"id":6744,"official":32236},
                      {"id":6989,"official":34331},{"id":2654,"official":13673},
                      {"id":3330,"official":8698},{"id":2829,"official":7043},
                      {"id":1040,"official":6980},{"id":258,"official":739},
                      {"id":1241,"official":7754},{"id":3992,"official":7115}],
      "fmItems": {"a1":{"pa":1},"a2":{"cc":5},"am":{"cc":8},"ar":{"cc":6},"bo":{"cc":6},
                  "br":{"dc":8},"ca":{"cc":7},"ce":{"cc":6},"ch":{"cc":6}},
      "fmGlobal": {"pa":1,"pm":1,"po":1},
      "boosts": [{"active":true,"boostName":"Rêve Nébuleux","effectName":"deg",
                  "effectValue":20,"count":1,"classId":null},
                 {"active":true,"boostName":"Bleu Turquoise","effectName":"deg",
                  "effectValue":1,"count":10,"classId":null}],
      "deck": ["gelure","ralentissement","compte_goutte","permutation","petrification",
               "clepsydre","glas"],
      "budgets": {"telefrag_per_turn": 3},
      "mecaniques": ["remise_petrification"],
      "odd_turns_only": ["Rêve Nébuleux"],
      "horizon": 7
    }"#;

    /// L'infobulle annonce les mêmes dégâts que la rotation, bonus
    /// multiplicatifs du build compris : un Rêve Nébuleux à +20 % et un Bleu
    /// Turquoise à +10 % font 1,32. Elle compte aussi le Rouge Vermeil, qui ne
    /// joue qu'à partir du deuxième tour : la comparaison se fait au troisième,
    /// impair comme le Rêve Nébuleux le veut.
    #[test]
    fn the_tooltip_agrees_with_the_rotation() {
        let request: Request = serde_json::from_str(CHARGE).expect("charge lisible");
        let resolu: serde_json::Value =
            serde_json::from_str(&resolve_json(&request.build).expect("résolution")).unwrap();
        let rotation: serde_json::Value =
            serde_json::from_str(&solve_json(&request).expect("résolution")).unwrap();

        let table = &resolu["damage_tables"]["gelure"][0];
        let (lo, hi) = (
            table["critical"][0].as_f64().unwrap(),
            table["critical"][1].as_f64().unwrap(),
        );
        // Ce build est à 100 % de critique une fois plafonné, donc chaque
        // lancer critique et la rotation doit tomber au milieu de la fourchette.
        let milieu = (lo + hi) / 2.0;

        let joue = rotation["rotation"]["turns"][2]["casts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "gelure")
            .map(|c| c["damage"].as_f64().unwrap())
            .expect("Gelure doit être jouée au troisième tour");

        assert!(
            (joue - milieu).abs() <= 1.0,
            "l'infobulle annonce {milieu} pour Gelure, la rotation en joue {joue}"
        );
        // Et la valeur nue, sans les bonus, ne doit plus apparaître.
        assert!(
            lo > 500.0,
            "les bonus du build ne sont pas appliqués : {lo}-{hi}"
        );
    }

    #[test]
    fn resolving_reports_what_the_page_displays() {
        let input: BuildInput = serde_json::from_str(CHARGE).expect("charge lisible");
        let json = resolve_json(&input).expect("résolution");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(v["class"], 5);
        assert_eq!(v["level"], 200);
        assert_eq!(v["items_equipped"], 16);
        assert_eq!(v["ap"], 11);
        assert_eq!(v["crit"], 127);
        assert_eq!(v["dominant"][0], "Eau");
        // Chance, which the double normalisation used to inflate to 1516.
        assert_eq!(v["elements"][3]["characteristic"], 1118);
    }

    #[test]
    fn solving_from_the_bookmarklets_payload() {
        let request: Request = serde_json::from_str(CHARGE).expect("charge lisible");
        let json = solve_json(&request).expect("résolution");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(v["build"]["elements"][3]["characteristic"], 1118);
        assert_eq!(v["rotation"]["turns"].as_array().unwrap().len(), 7);
        assert_eq!(v["rotation"]["ap_wasted"], 0);

        // Turn one cannot generate a Telefrag from nothing: only Permutation
        // teleports unconditionally in this deck, so it is cast before anything
        // that reads a Telefrag can pay off. Its rank among the casts is not
        // asserted: with the AP steal assumed to fail (see AP_THEFT_LANDS), either
        // order is optimal.
        let premier = &v["rotation"]["turns"][0]["casts"];
        let ids: Vec<&str> = premier
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert!(
            ids.contains(&"permutation"),
            "le premier tour doit poser un Telefrag : {ids:?}"
        );
        // And every cast reports the AP left once it resolved.
        assert!(premier[0]["ap_left"].as_i64().unwrap() >= 0);
    }

    /// Un total de zone repose sur une capacité que la donnée ne donne pas
    /// toujours : le taire laisserait lire comme exact un chiffre trop haut.
    mod zones_sans_plafond {
        use super::super::*;

        fn requete(cibles: u8) -> Request {
            // `Request` se deserialise, donc on passe par du JSON plutot que
            // d'exiger un `Default` que rien d'autre n'utiliserait.
            let brut = serde_json::json!({
                "class": 9,
                "level": 200,
                "invested": { "strength": 400 },
                "deck": ["fleche_ralentissante", "carreaux_destructeurs"],
                "horizon": 3,
                "targets": cibles,
            });
            serde_json::from_value(brut).expect("requete valide")
        }

        /// En duel, la question ne se pose pas : rien n'est signalé.
        #[test]
        fn le_duel_ne_signale_rien() {
            let out = run(&requete(1)).unwrap_or_else(|e| panic!("{e}"));
            assert!(
                out.zones_sans_plafond.is_empty(),
                "sans zone, pas d'avertissement : {:?}",
                out.zones_sans_plafond
            );
        }

        /// En zone non plus, depuis que la fourche est décodée : les Carreaux
        /// Destructeurs portaient la dernière forme sans compte.
        #[test]
        fn la_fourche_des_carreaux_a_son_plafond() {
            let out = run(&requete(4)).unwrap_or_else(|e| panic!("{e}"));
            assert!(
                out.zones_sans_plafond.is_empty(),
                "plus aucune forme sans compte : {:?}",
                out.zones_sans_plafond
            );
        }

        /// La dégressivité se dit aussi. Le Forgelance est l'exception : ses sorts de
        /// zone disent presque tous « les dommages de zone ne sont pas dégressifs », et
        /// le test le vérifie des deux côtés, pour que l'avertissement ne devienne pas
        /// un bruit de fond.
        #[test]
        fn la_degressivite_se_dit_quand_elle_existe() {
            // Forgelance : ses sorts de zone annoncent ne pas être dégressifs.
            let out = run(&requete(4)).unwrap_or_else(|e| panic!("{e}"));
            assert!(
                out.zones_degressives.is_empty(),
                "les sorts de zone du Forgelance ne sont pas dégressifs : {:?}",
                out.zones_degressives
            );

            // Xélor : le Glas l'est, et le dit.
            let brut = serde_json::json!({
                "class": 5,
                "level": 200,
                "invested": { "chance": 398 },
                "deck": ["glas", "gelure", "petrification"],
                "horizon": 4,
                "targets": 3,
                // ⚠️ LE PALIER DES CUMULS DE GLAS, sinon le sort ne vaut plus
                // la peine d'être lancé et la rotation ne le joue pas : la
                // liste des zones dégressives ne parle que des sorts joués.
                "mecaniques": ["cumuls_de_glas"],
            });
            let xelor: Request = serde_json::from_value(brut).expect("requete valide");
            let out = run(&xelor).unwrap_or_else(|e| panic!("{e}"));
            assert!(
                !out.zones_degressives.is_empty(),
                "le Glas du Xélor perd 10 % par case et doit être signalé"
            );
        }

        /// En duel, la dégressivité ne se pose pas non plus.
        #[test]
        fn le_duel_ne_dit_rien_de_la_degressivite() {
            let out = run(&requete(1)).unwrap_or_else(|e| panic!("{e}"));
            assert!(
                out.zones_degressives.is_empty(),
                "{:?}",
                out.zones_degressives
            );
        }

        /// Seuls les sorts réellement joués sont nommés : une liste qui nommerait tout
        /// le fichier passerait le test précédent sans rien apprendre au joueur.
        #[test]
        fn seuls_les_sorts_joues_sont_nommes() {
            let out = run(&requete(4)).unwrap_or_else(|e| panic!("{e}"));
            let joues: std::collections::BTreeSet<String> = out
                .solution
                .turns
                .iter()
                .flat_map(|t| t.casts.iter())
                .map(|c| c.spell.clone())
                .collect();
            for nom in &out.zones_sans_plafond {
                assert!(
                    joues.contains(nom),
                    "{nom} est signalé sans avoir été joué : {joues:?}"
                );
            }
        }
    }

    /// Le Rêve Nébuleux arrive au moteur en deux modificateurs, +20 % les tours
    /// impairs et −10 % les tours pairs, comme le décrit le sort du jeu (5454).
    #[test]
    fn le_reve_nebuleux_vaut_un_tour_sur_deux() {
        let request: Request = serde_json::from_str(CHARGE).expect("charge lisible");
        let resolved = resolve_build(&request.build.normalise()).expect("résolution");
        let build = to_engine_build(&request, &resolved);
        let de = |id: &str| build.modifiers.iter().find(|m| m.id == id).map(|m| (m.percent, m.when));
        assert_eq!(de("Rêve Nébuleux, tours impairs"), Some((120, When::OddTurns)));
        assert_eq!(de("Rêve Nébuleux, tours pairs"), Some((90, When::EvenTurns)));
        assert_eq!(de("Bleu Turquoise"), Some((110, When::Always)));
    }

    /// Un bonus de Dofus écarté dans l'onglet Rotation sort du calcul : ce
    /// Xélor porte le Vulbis et l'Ocre, qui donnent +10 % et +1 PA contre une
    /// cible passive, en deux états acquis à la fin du premier tour, hors des
    /// PA et des multiplicateurs de chaque tour ; écartés, ni l'un ni l'autre.
    #[test]
    fn un_bonus_de_dofus_ecarte_sort_du_calcul() {
        let request: Request = serde_json::from_str(CHARGE).expect("charge lisible");
        let resolved = resolve_build(&request.build.normalise()).expect("résolution");
        let garde = to_engine_build(&request, &resolved);
        assert_eq!(garde.base_ap, resolved.base_ap, "le Jaune Ocre n'est pas un PA de chaque tour");
        assert!(!garde.modifiers.iter().any(|m| m.id == "Rouge Vermeil"));
        let etats = |r: &Request| {
            let (regles, _, _) = avec_les_effets_de_dofus(load_ruleset(5).unwrap(), r, &resolved, &[]).unwrap();
            regles
                .resources
                .iter()
                .filter(|x| ["jaune_ocre", "rouge_vermeil"].contains(&x.id.as_str()))
                .map(|x| (x.id.clone(), x.gain_at_turn_end, x.grants_ap))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            etats(&request),
            [("jaune_ocre".to_string(), Some(1), Some(1)), ("rouge_vermeil".to_string(), Some(1), None)]
        );
        // Ses 10 % rejoignent la somme des dommages finaux, comme avant.
        let (regles, _, _) = avec_les_effets_de_dofus(load_ruleset(5).unwrap(), &request, &resolved, &[]).unwrap();
        let vermeil = regles.resources.iter().find(|x| x.id == "rouge_vermeil").unwrap();
        assert!(matches!(
            vermeil.modifies_damage.as_slice(),
            [dofus_ruleset::DamageModifier::FinalMultiplier { percent: dofus_ruleset::Maybe::Known(110), finaux: true, .. }]
        ));
        let mut ecarte = request.clone();
        ecarte.bonus_ecartes = vec!["Rouge Vermeil".into(), "Jaune Ocre".into()];
        assert!(etats(&ecarte).is_empty());
        let sans = to_engine_build(&ecarte, &resolved);
        assert_eq!((sans.base_ap, sans.modifiers.len()), (garde.base_ap, garde.modifiers.len()));
    }

    /// L'Ocre et le Vulbis ne jouent pas au premier tour, qui n'a pas de tour
    /// précédent : un PA de plus et 10 % de dommages finaux à partir du
    /// deuxième. Un Xélor qui ne porte qu'eux, sur un deck d'un sort ; chacun se
    /// mesure seul, l'autre écarté.
    #[test]
    fn l_ocre_et_le_vulbis_partent_du_deuxieme_tour() {
        let jouer = |ecartes: &[&str]| -> Vec<(f64, i64)> {
            let mut items = vec![0u32; 17];
            (items[11], items[12]) = (6980, 7754);
            let request: Request = serde_json::from_value(serde_json::json!({
                "class": 5, "level": 200, "items": items, "invested": { "chance": 390 }, "deck": ["gelure"], "horizon": 3,
                "bonus_ecartes": ecartes,
            }))
            .unwrap();
            let v: serde_json::Value = serde_json::from_str(&solve_json(&request).unwrap()).unwrap();
            v["rotation"]["turns"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    let depense: i64 = t["casts"].as_array().unwrap().iter().map(|c| c["ap"].as_i64().unwrap()).sum();
                    (t["damage"].as_f64().unwrap(), depense + t["ap_left"].as_i64().unwrap().max(0))
                })
                .collect()
        };
        // Les PA du tour, Ocre ou non : un Xélor en regagne aussi par ses sorts.
        let ocre = jouer(&["Rouge Vermeil"]);
        let sans_ocre = jouer(&["Rouge Vermeil", "Jaune Ocre"]);
        let ecart: Vec<i64> = ocre.iter().zip(&sans_ocre).map(|(a, b)| a.1 - b.1).collect();
        assert_eq!(ecart, [0, 1, 1], "{ocre:?} {sans_ocre:?}");
        let vulbis = jouer(&["Jaune Ocre"]);
        let sans_vulbis = jouer(&["Jaune Ocre", "Rouge Vermeil"]);
        // Le Vulbis : rien au premier tour, puis le même gain à chaque tour.
        assert!((vulbis[0].0 - sans_vulbis[0].0).abs() < 0.5, "{vulbis:?} {sans_vulbis:?}");
        assert!(vulbis[1].0 > sans_vulbis[1].0 + 5.0, "{vulbis:?} {sans_vulbis:?}");
        assert!((vulbis[2].0 - vulbis[1].0).abs() < 0.5 && (sans_vulbis[2].0 - sans_vulbis[1].0).abs() < 0.5);
    }

    /// L'Abyssal, le Sylvestre et le Cauchemar, portés par un Roublard : +1 PA
    /// (ou +1 PM, sa case décochée), +8 Puissance par PM dépensé, +100
    /// Puissance les tours où les poussées butent contre un obstacle.
    #[test]
    fn les_autres_dofus_passent_au_moteur() {
        let mut objets = vec![0u32; 17];
        objets[11] = 18043;
        objets[12] = 29136;
        objets[13] = 26066;
        let requete = |extra: serde_json::Value| -> Request {
            let mut v = serde_json::json!({
                "class": 13, "level": 200, "items": objets, "deck": [], "horizon": 1,
                "pm_depenses": 3, "poussees_bloquees": true,
            });
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value(v).expect("requête lisible")
        };
        let base = requete(serde_json::json!({}));
        let resolved = resolve_build(&base.build.normalise()).expect("résolution");
        let b = to_engine_build(&base, &resolved);
        // La Puissance du Sylvestre et du Cauchemar ne passe pas par la fiche.
        assert_eq!(b.profile.power, resolved.profile.power);
        assert_eq!((b.base_ap, b.base_mp), (resolved.base_ap + 1, resolved.base_mp));
        let sans_contact = requete(serde_json::json!({ "bonus_ecartes": ["Descente aux Abysses"] }));
        let b = to_engine_build(&sans_contact, &resolved);
        assert_eq!((b.base_ap, b.base_mp), (resolved.base_ap, resolved.base_mp + 1));
        // Elle se greffe en états : le Cauchemar gagné par les sorts qui
        // poussent, le Sylvestre à 3 × 8 par cran, deux crans au plus.
        let entravants = snapshot_for(13).unwrap().sorts_qui_entravent_le_lanceur();
        assert!(entravants.is_empty(), "aucun sort du Roublard ne l'entrave : {entravants:?}");
        let (regles, notes, _) =
            avec_les_effets_de_dofus(load_ruleset(13).unwrap(), &base, &resolved, &entravants).expect("greffe");
        assert!(notes.is_empty(), "{notes:?}");
        let etat = |id: &str| regles.resources.iter().find(|r| r.id == id).expect(id);
        assert_eq!((etat("garde_champetre").max, etat("garde_champetre").gain_per_turn), (2, Some(1)));
        assert_eq!(etat("eternel_cauchemar").max, 1);
        let gagne = |s: &str| {
            regles.spells.iter().find(|x| x.id == s).unwrap().effects.iter().any(|e| {
                matches!(e, dofus_ruleset::Effect::Gain { resource, .. } if resource == "eternel_cauchemar")
            })
        };
        assert!(gagne("espingole") && !gagne("dagues_boomerang"));
        // L'Œil du Cauchemar : sans entrave, ni de ses sorts ni déclarée, pas
        // d'Œil. Sa case cochée (un ennemi entrave), il part avec la poussée :
        // +10 % finaux sur les mêmes coups que les 100 Puissance.
        let oeil = |r: &Ruleset| r.resources.iter().find(|x| x.id == "oeil_du_cauchemar").cloned();
        assert!(oeil(&regles).is_none());
        let avec_oeil = requete(serde_json::json!({ "bonus_inclus": ["Œil du Cauchemar"] }));
        let (regles, _, _) =
            avec_les_effets_de_dofus(load_ruleset(13).unwrap(), &avec_oeil, &resolved, &entravants).expect("greffe");
        assert!(oeil(&regles).expect("l'Œil déclaré").modifies_damage.iter().any(|m| matches!(
            m,
            dofus_ruleset::DamageModifier::FinalMultiplier { percent: dofus_ruleset::Maybe::Known(110), finaux: true, .. }
        )));
        assert_eq!(
            gains_du_cauchemar(&regles, "espingole"),
            [("eternel_cauchemar".to_string(), None), ("oeil_du_cauchemar".to_string(), None)]
        );
        assert!(resolved.bonus_conditionnels.iter().any(|b| b.nom == "Œil du Cauchemar" && !b.coche));
    }

    /// Les états du Cauchemar qu'un sort donne, et celui qu'il faut déjà
    /// porter pour chacun.
    fn gains_du_cauchemar(regles: &Ruleset, sort: &str) -> Vec<(String, Option<String>)> {
        regles
            .spells
            .iter()
            .find(|x| x.id == sort)
            .unwrap()
            .effects
            .iter()
            .filter_map(|e| match e {
                dofus_ruleset::Effect::Gain { resource, requires, .. }
                    if ["eternel_cauchemar", "bouclier_bontarien", "oeil_du_cauchemar"].contains(&resource.as_str()) =>
                {
                    let apres = match requires {
                        Some(dofus_ruleset::Condition::CasterHas { resource }) => Some(resource.clone()),
                        _ => None,
                    };
                    Some((resource.clone(), apres))
                }
                _ => None,
            })
            .collect()
    }

    /// Le Crâ se donne l'Œil du Cauchemar seul : Sentinelle lui retire 1 de
    /// Portée, une entrave, et une poussée dans le même tour fait le reste. La
    /// donnée le dit, sort par sort ; l'Œil part avec le second des deux
    /// déclencheurs, quel qu'il soit. Tirs Puissants, qui reporte son retrait au
    /// tour suivant depuis la 3.7, ne compte pas.
    #[test]
    fn le_cra_s_entrave_lui_meme() {
        let entravants = snapshot_for(9).unwrap().sorts_qui_entravent_le_lanceur();
        let mut objets = vec![0u32; 17];
        objets[11] = 26066;
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 9, "level": 200, "items": objets, "deck": [], "horizon": 1, "poussees_bloquees": true,
        }))
        .unwrap();
        let resolved = resolve_build(&requete.build.normalise()).expect("résolution");
        let (regles, notes, _) =
            avec_les_effets_de_dofus(load_ruleset(9).unwrap(), &requete, &resolved, &entravants).expect("greffe");
        assert!(notes.iter().any(|n| n.contains(": Sentinelle vous entrave")), "{notes:?}");
        let de = |s: &str| Some(s.to_string());
        assert_eq!(
            gains_du_cauchemar(&regles, "sentinelle"),
            [("bouclier_bontarien".to_string(), None), ("oeil_du_cauchemar".to_string(), de("eternel_cauchemar"))]
        );
        assert!(gains_du_cauchemar(&regles, "tirs_puissants").is_empty());
        assert_eq!(
            gains_du_cauchemar(&regles, "fleche_de_recul"),
            [("eternel_cauchemar".to_string(), None), ("oeil_du_cauchemar".to_string(), de("bouclier_bontarien"))]
        );
        // Un sort qui ne pousse ni n'entrave ne touche à rien.
        assert!(gains_du_cauchemar(&regles, "fleche_d_abolition").is_empty());
    }

    /// Et les chiffres suivent : Sentinelle (qui ne part pas avant le tour 2),
    /// une Flèche de Recul qui bute, puis une Flèche Cinglante. La flèche qui
    /// pousse ne prend rien ; la Cinglante frappe exactement comme avec l'Œil
    /// déclaré, au-dessus de la même flèche armée des seules 100 Puissance.
    #[test]
    fn l_oeil_du_cra_monte_les_coups_qui_suivent() {
        let joue = |objets: Vec<u32>, puissance: i32, inclus: &[&str]| -> Vec<(String, f64)> {
            let requete: Request = serde_json::from_value(serde_json::json!({
                "class": 9, "level": 200, "items": objets,
                "deck": ["sentinelle", "fleche_de_recul", "fleche_cinglante"],
                "horizon": 2, "poussees_bloquees": true, "invested": { "agility": 100, "power": puissance },
                "bonus_inclus": inclus,
            }))
            .unwrap();
            let tours = vec![
                vec![],
                vec!["sentinelle".to_string(), "fleche_de_recul".to_string(), "fleche_cinglante".to_string()],
            ];
            rejouer(&requete, &tours).expect("rotation").turns[1]
                .casts
                .iter()
                .map(|c| (c.id.clone(), c.damage.as_f64()))
                .collect()
        };
        let mut cauchemar = vec![0u32; 17];
        cauchemar[11] = 26066;
        let seul = joue(cauchemar.clone(), 0, &[]);
        let declare = joue(cauchemar, 0, &["Œil du Cauchemar"]);
        let nu = joue(vec![0u32; 17], 0, &[]);
        let arme = joue(vec![0u32; 17], 100, &[]);
        let ordre: Vec<&str> = seul.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(ordre, ["sentinelle", "fleche_de_recul", "fleche_cinglante"], "{seul:?}");
        for (a, b) in seul.iter().zip(&declare) {
            assert!((a.1 - b.1).abs() < 0.01, "comme l'Œil déclaré : {seul:?} / {declare:?}");
        }
        assert!((seul[1].1 - nu[1].1).abs() < 0.01, "la flèche qui pousse ne prend rien : {seul:?} / {nu:?}");
        // La Sentinelle monte les deux Cinglantes de 20 % : à une soixantaine de
        // dégâts, l'arrondi de chaque jet laisse un demi-pour-cent de jeu.
        assert!(
            seul[2].1 > arme[2].1 * 1.01 && seul[2].1 <= arme[2].1 * 1.10 * 1.005,
            "+10 % au plus au-dessus des 100 Puissance : {seul:?} / {arme:?}"
        );
    }

    /// Plombage, lancé sur une bombe, redéclenche le mur : un mode greffé au
    /// sort, à la base du mur au tour du lanceur, le combo monté d'un cran en
    /// facteur, sans critique, ouvert à deux bombes bien placées.
    #[test]
    fn plombage_sur_une_bombe_redeclenche_le_mur() {
        let greffe = |mur: serde_json::Value| {
            let requete: Request = serde_json::from_value(serde_json::json!({
                "class": 13, "level": 200, "items": vec![0u32; 17], "deck": [], "horizon": 1,
                "mur_de_bombes": mur,
            }))
            .unwrap();
            avec_le_mur_de_bombes(load_ruleset(13).unwrap(), &requete, 200, 13).expect("greffe")
        };
        let (regles, notes) = greffe(serde_json::json!({ "element": "feu", "combos": [3, 2] }));
        let note = notes.join(" ");
        let plombage = regles.spells.iter().find(|s| s.id == "plombage").unwrap();
        assert!(plombage.lines.iter().all(|l| l.repeats_per.is_empty()), "plus de refrappe par bombe");
        let mode = plombage.modes.last().unwrap();
        let ligne = &mode.lines[0];
        assert_eq!(ligne.element, Some(dofus_damage::Element::Fire));
        assert!(matches!(ligne.normal, dofus_ruleset::Maybe::Known((30, 33))), "{:?}", ligne.normal);
        assert!(matches!(ligne.critical, dofus_ruleset::Maybe::Known((30, 33))));
        // Combos IV et III une fois Plombage passé : (60 + 40) / 2, 50 %.
        assert_eq!((ligne.facteur, ligne.sans_critique), (Some(150), true));
        assert!(matches!(
            &mode.requires,
            Some(dofus_ruleset::Condition::AtLeast { resource, amount: 2, .. }) if resource == "bombes_en_portee"
        ));
        assert!(note.contains("Explobombes aux combos III et II"), "{note}");
        // Un mur de Tornabombes frappe en Air, sur la base des murs Air.
        let (regles, _) = greffe(serde_json::json!({ "element": "air", "combos": [15, 15] }));
        let ligne = &regles.spells.iter().find(|s| s.id == "plombage").unwrap().modes.last().unwrap().lines[0];
        assert_eq!(ligne.element, Some(dofus_damage::Element::Air));
        assert!(matches!(ligne.normal, dofus_ruleset::Maybe::Known((24, 27))), "{:?}", ligne.normal);
        assert_eq!(ligne.facteur, Some(460), "XV plafonne : 360 %");
    }

    /// Et le chiffre est celui de KrozBoom : un Roublard nu pose ses deux
    /// Explobombes au fil des tours, puis chaque Plombage sur une bombe vaut, en
    /// moyenne sur le jet, le mur au tour du lanceur de KrozBoom aux combos montés
    /// d'un cran. Sur trois tours, poser les bombes ne paie pas encore, et le
    /// solveur s'en tient à Plombage sur l'ennemi.
    #[test]
    fn le_mur_de_la_rotation_est_celui_de_krozboom() {
        let v = serde_json::json!({
            "class": 13, "level": 200, "items": vec![0u32; 17], "deck": ["explobombe", "plombage"],
            "horizon": 6, "mur_de_bombes": { "element": "feu", "combos": [3, 2] },
        });
        let r: serde_json::Value =
            serde_json::from_str(&solve_json(&serde_json::from_value(v).unwrap()).expect("rotation")).unwrap();
        let sur_une_bombe: Vec<f64> = r["rotation"]["turns"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|t| t["casts"].as_array().unwrap().iter())
            .filter(|c| c["name"].as_str().unwrap_or("").contains("sur une bombe"))
            .map(|c| c["damage"].as_f64().unwrap())
            .collect();
        assert!(!sur_une_bombe.is_empty(), "le solveur doit lancer Plombage sur une bombe : {r}");
        let attendu = (30..=33)
            .map(|b| crate::bombes::mur(b, 0, 0, 0, 50, dofus_damage::FinalMultiplier::NEUTRAL) as f64)
            .sum::<f64>()
            / 4.0;
        for d in &sur_une_bombe {
            assert!((d - attendu).abs() < 0.01, "{d} contre {attendu} : {sur_une_bombe:?}");
        }
    }

    /// Les invocations jouent leur tour. Un Osamodas à 100 d'Agilité invoque son
    /// Tofu ; dès le tour suivant, le Tofu remplit ses 4 PA : un Béco-béco (21-23
    /// d'Air, 25-28 en critique à 5 %) et un Bisou Béco (22-25, 26-30 à 10 %, une
    /// fois par cible), à la moitié de cette Agilité, sans dommages critiques. Une
    /// seule invocation sans équipement importé.
    #[test]
    fn le_tofu_joue_son_tour() {
        let v = serde_json::json!({
            "class": 2, "level": 200, "items": vec![0u32; 17], "deck": ["tofu"], "horizon": 3,
            "invested": { "agility": 100 },
        });
        let requete: Request = serde_json::from_value(v).unwrap();
        let r: serde_json::Value = serde_json::from_str(&solve_json(&requete).expect("rotation")).unwrap();
        let profil = resolve_build(&requete.build.normalise()).unwrap().profile;
        let moyenne = |bornes: std::ops::RangeInclusive<i32>| {
            let n = bornes.clone().count() as f64;
            bornes.map(|b| crate::invocations::coup(b, dofus_damage::Element::Air, &profil, 50) as f64).sum::<f64>() / n
        };
        let par_tour = (0.95 * moyenne(21..=23) + 0.05 * moyenne(25..=28))
            + (0.90 * moyenne(22..=25) + 0.10 * moyenne(26..=30));
        let tours = r["rotation"]["turns"].as_array().unwrap();
        let degats: Vec<f64> = tours.iter().map(|t| t["damage"].as_f64().unwrap()).collect();
        assert!(degats[0].abs() < 0.01, "le tour de l'invocation ne frappe pas : {degats:?}");
        for d in &degats[1..] {
            assert!((d - par_tour).abs() < 0.01, "{d} contre {par_tour} : {degats:?}");
        }
        let invocations = tours
            .iter()
            .flat_map(|t| t["casts"].as_array().unwrap())
            .filter(|c| c["id"] == "tofu")
            .count();
        assert_eq!(invocations, 1, "{r}");
        let notes = r["build"]["assumptions"].to_string();
        assert!(notes.contains("1 point d'invocation au plus"), "{notes}");
        // Ce que le Tofu joue par tour, l'encart Invocations le dit, et plus les
        // remarques du calcul.
        let encart = crate::invocations::invocations_du_profil(2, 200, &profil);
        let tofu = encart.as_array().unwrap().iter().find(|i| i["nom"] == "Tofu").expect("le Tofu");
        assert_eq!(
            (&tofu["jeu"], &tofu["pa_depenses"], &tofu["facteur"]),
            (&serde_json::json!("Béco-béco ×1 et Bisou Béco ×1"), &serde_json::json!(4), &serde_json::json!(50))
        );
        assert!(!notes.contains("par tour (4 PA sur 4)"), "{notes}");
    }

    /// Les invocations communes, à toutes les classes : un Iop à 100 de Force lance
    /// l'Invocation de l'Arakne au tour 2, son délai initial passé. Dès le tour
    /// suivant, l'Arakne (80 %) joue une Frapperie (16-20 de Terre, 26-30 en
    /// critique à 10 %) et l'Arakne Majeure (20 %) un Coude boule (11-15, 16-20 à
    /// 15 %), à toute sa Force.
    #[test]
    fn l_arakne_joue_son_tour() {
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 8, "level": 200, "items": vec![0u32; 17], "deck": ["invocation_de_l_arakne"],
            "horizon": 4, "invested": { "strength": 100 },
        }))
        .unwrap();
        let r: serde_json::Value = serde_json::from_str(&solve_json(&requete).expect("rotation")).unwrap();
        let profil = resolve_build(&requete.build.normalise()).unwrap().profile;
        let moyenne = |bornes: std::ops::RangeInclusive<i32>| {
            let n = bornes.clone().count() as f64;
            bornes.map(|b| crate::invocations::coup(b, dofus_damage::Element::Earth, &profil, 100) as f64).sum::<f64>() / n
        };
        let par_tour = 0.8 * (0.90 * moyenne(16..=20) + 0.10 * moyenne(26..=30))
            + 0.2 * (0.85 * moyenne(11..=15) + 0.15 * moyenne(16..=20));
        let tours = r["rotation"]["turns"].as_array().unwrap();
        let degats: Vec<f64> = tours.iter().map(|t| t["damage"].as_f64().unwrap()).collect();
        assert_eq!(degats.len(), 4, "{r}");
        assert!(degats[0].abs() < 0.01 && degats[1].abs() < 0.01, "{degats:?}");
        for d in &degats[2..] {
            assert!((d - par_tour).abs() < 0.01, "{d} contre {par_tour} : {degats:?}");
        }
        assert_eq!(tours[1]["casts"][0]["id"], "invocation_de_l_arakne", "{r}");
        // La répartition le nomme, avec son icône.
        let part = &r["rotation"]["repartition"][0];
        assert_eq!((&part["name"], &part["dofusdb_id"]), (&serde_json::json!("Invocation de l'Arakne"), &serde_json::json!(370)), "{r}");
        // L'encart Invocations dit ce qu'elle joue et l'autre monstre que son
        // sort peut tirer.
        let encart = crate::invocations::invocations_du_profil(8, 200, &profil);
        let arakne = encart.as_array().unwrap().iter().find(|i| i["nom"] == "Invocation de l'Arakne").expect("l'Arakne");
        assert_eq!(
            (&arakne["jeu"], &arakne["pa_depenses"], &arakne["autre"]),
            (
                &serde_json::json!("Frapperie ×1"),
                &serde_json::json!(5),
                &serde_json::json!({ "chance": 20, "invocation": "Arakne Majeure" })
            )
        );
    }

    /// L'encart Invocations dit ce que chacune joue par tour et combien de tours
    /// elle vit : la Gonflable Transmutée, une Brise Automnale un tour sur deux,
    /// sa relance, malgré ses six PA, trois tours. Les tourelles du Steamer n'ont pas de ligne, elles jouent
    /// selon leur palier d'Évolution.
    #[test]
    fn l_encart_dit_ce_que_joue_chaque_invocation() {
        let build = dofus_build::BuildInput { class: 10, level: 200, items: vec![0; 17], ..Default::default() };
        let profil = resolve_build(&build).unwrap().profile;
        let sadida = crate::invocations::invocations_du_profil(10, 200, &profil);
        let gonflable =
            sadida.as_array().unwrap().iter().find(|i| i["nom"] == "La Gonflable Transmutée").expect("la Gonflable");
        assert_eq!(
            (&gonflable["jeu"], &gonflable["pa_depenses"], &gonflable["pa"], &gonflable["vie"]),
            (&serde_json::json!("Brise Automnale ×1, un tour sur 2"), &serde_json::json!(2), &serde_json::json!(6), &serde_json::json!(3))
        );
        let steamer = crate::invocations::invocations_du_profil(15, 200, &profil);
        let tourelles: Vec<&serde_json::Value> =
            steamer.as_array().unwrap().iter().filter(|i| i["commune"] == false).collect();
        assert!(!tourelles.is_empty() && tourelles.iter().all(|i| i["jeu"].is_null()), "{steamer}");
    }

    /// Le Tacheté porté ne fait pas un écart avec DofusBook : son Harmonie de
    /// Pandala, +20 Dommages, est comptée ici même inactive dans les bonus du build
    /// importé, que leur fiche ne compte pas. La comparaison retire ces 20, et un
    /// vrai écart reste signalé.
    #[test]
    fn le_tachete_porte_ne_fait_pas_un_ecart_avec_dofusbook() {
        let build: BuildInput =
            serde_json::from_value(serde_json::json!({ "class": 4, "level": 200, "items": [7112] })).unwrap();
        let r = resolve_build(&build.normalise()).unwrap();
        assert_eq!(r.dommages_des_dofus_portes, 20);
        // La fiche de DofusBook : les dommages d'avant le bonus, sur les cinq
        // éléments, et une Puissance qui diffère vraiment.
        let mut stats = serde_json::Map::new();
        for (code, i) in [("dff", 0), ("dtf", 1), ("daf", 2), ("def", 3), ("dnf", 4)] {
            stats.insert(code.into(), serde_json::json!(r.profile.elements[i].flat_damage - 20));
        }
        stats.insert("pu".into(), serde_json::json!(r.profile.power + 40));
        let ecarts = ecarts_avec_dofusbook(&r, &serde_json::json!({ "stats": stats }), &crate::fiche::Fiche::default());
        let labels: Vec<&str> = ecarts.iter().filter_map(|e| e["label"].as_str()).collect();
        assert_eq!(labels, ["Puissance"], "{ecarts:?}");
    }

    /// Le découpage en lots ne perd aucune table de dégâts : pour l'Iop et le Sram,
    /// les tables en lots sont exactement celles d'un moteur par sort (toutes
    /// les classes prendraient une minute hors release).
    #[test]
    fn le_decoupage_en_lots_ne_perd_aucune_table() {
        for classe in [8u32, 4] {
            let build: BuildInput = serde_json::from_value(
                serde_json::json!({ "class": classe, "level": 200, "invested": { "strength": 400 } }),
            )
            .unwrap();
            let r = resolve_build(&build).unwrap();
            let en_lots = table_de_degats(&build, &r).unwrap();
            let un_par_un = tables_par_lots(&build, &r, 1).unwrap();
            assert!(!un_par_un.is_empty(), "classe {classe} : aucune table");
            assert_eq!(en_lots, un_par_un, "classe {classe}");
        }
    }

    /// Un sort sans coup direct dont l'invocation explose montre cette explosion, dans
    /// l'élément où elle frappe le plus ; un glyphe ou un poison reste sans table.
    #[test]
    fn l_explosion_de_la_fiole_a_sa_table() {
        let tables = |classe: u32, invested: serde_json::Value| -> serde_json::Value {
            let build = serde_json::json!({ "class": classe, "level": 200, "invested": invested });
            let r = resolve_json(&serde_json::from_value(build).unwrap()).unwrap();
            serde_json::from_str::<serde_json::Value>(&r).unwrap()["damage_tables"].take()
        };
        // 100 investis en Feu : une base de 20 y vaut 40.
        let fiole = &tables(7, serde_json::json!({ "intelligence": 100 }))["mot_alchimique"];
        assert_eq!(fiole.as_array().unwrap().len(), 1, "{fiole}");
        assert_eq!((&fiole[0]["normal"], &fiole[0]["critical"]), (&serde_json::json!([40, 40]), &serde_json::Value::Null));
        assert_eq!(fiole[0]["by_element"][0]["element"], "Fire");
        let feca = tables(1, serde_json::json!({ "intelligence": 100 }));
        assert!(feca["terre_brulee"].is_null() && feca.as_object().unwrap().len() > 20);
    }

    /// L'orientation lit les vrais éléments de dégâts : ceux des pièges, que les
    /// règles n'écrivent pas, et ceux des invocations ; le meilleur élément ; et si
    /// le sort agit seulement.
    #[test]
    fn l_orientation_lit_les_vrais_elements_de_degats() {
        let catalogue: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let classe = |id: u32| catalogue["classes"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap();
        let de = |classe: &serde_json::Value, id: &str| {
            classe["spells"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("{id}"))
                ["orientation"]
                .clone()
        };
        let o = |id: &str| de(classe(4), id);
        assert_eq!(o("piege_sournois")["elements"], serde_json::json!(["Fire"]));
        assert_eq!(o("piege_scelerat")["elements"], serde_json::json!(["Water"]));
        assert_eq!(o("calamite")["elements"], serde_json::json!(["Water"]));
        assert_eq!(o("guet_apens")["elements"], serde_json::json!(["Water"]));
        assert_eq!(o("invocation_de_l_arakne")["elements"], serde_json::json!(["Earth"]));
        assert_eq!(o("comploteur")["meilleur"], true);
        assert_eq!(o("concentration_de_chakra")["meilleur"], true);
        assert_eq!(o("peur")["agit"], false, "Peur ne fait rien dans le modèle");
        assert_eq!(o("pillage")["agit"], true);
        assert_eq!(de(classe(21), "ouroboros")["agit"], false, "ce qu'un combat suit seul");
    }

    /// Les quatre sorts communs sont au deck de chaque classe, par paires de
    /// variantes : l'Arakne ou l'Arakne Majeure, le Chaferfu ou le Chaferfu
    /// Lancier.
    #[test]
    fn les_sorts_communs_sont_au_deck_de_chaque_classe() {
        let catalogue: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        for classe in catalogue["classes"].as_array().unwrap() {
            let groupe = |id: &str| {
                classe["spells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["id"] == id)
                    .unwrap_or_else(|| panic!("{} : pas de {id}", classe["label"]))["variant_group"]
                    .clone()
            };
            assert_eq!(groupe("invocation_de_l_arakne"), groupe("invocation_de_l_arakne_majeure"));
            assert_eq!(groupe("invocation_de_chaferfu"), groupe("invocation_de_chaferfu_lancier"));
            assert_ne!(groupe("invocation_de_l_arakne"), groupe("invocation_de_chaferfu"));
        }
    }

    /// La greffe elle-même : un compteur par invocation du deck, qui frappe en
    /// début de tour une fois par invocation en jeu (`repeats_per`) et par
    /// coup, à la part transmise ; un compteur partagé au plafond, qui ferme le
    /// sort d'invocation. Hors du deck, rien.
    #[test]
    fn la_greffe_des_invocations() {
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 2, "level": 200, "items": vec![0u32; 17], "deck": ["tofu", "dragoune"], "horizon": 1,
        }))
        .unwrap();
        let build = requete.build.normalise();
        let resolved = resolve_build(&build).unwrap();
        let (regles, _) = avec_les_invocations(load_ruleset(2).unwrap(), &requete, &build, &resolved).expect("greffe");
        let etat = |id: &str| regles.resources.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(etat("invocations_en_jeu").max, 1);
        let tofu = etat("invocation_tofu");
        let lignes = &tofu.while_present[0].lines;
        assert_eq!(lignes.len(), 2, "un Béco-béco et un Bisou Béco par tour");
        assert!(lignes.iter().all(|l| l.invocation == Some(50) && l.repeats_per == ["invocation_tofu"]));
        let taux: Vec<Option<u8>> = lignes.iter().map(|l| l.taux_critique).collect();
        assert_eq!(taux, [Some(5), Some(10)], "le taux propre de chaque attaque");
        assert!(regles.resources.iter().any(|r| r.id == "invocation_dragoune"));
        assert!(!regles.resources.iter().any(|r| r.id == "invocation_bouftou"), "hors du deck");
        let sort = regles.spells.iter().find(|s| s.id == "tofu").unwrap();
        assert_eq!(sort.blocked_at_max.as_deref(), Some("invocations_en_jeu"));
        // Sans Pacte Bestial ni Cortège Sauvage au deck, une invocation reste
        // en jeu sans condition, et rien ne la fait mourir.
        assert!(sort.effects.iter().all(|e| !matches!(e, dofus_ruleset::Effect::Gain { requires: Some(_), .. })));
        assert!(tofu.reset_at_turn_start_while.is_none());
        let pacte = regles.spells.iter().find(|s| s.id == "pacte_bestial").unwrap();
        assert!(!pacte.effects.iter().any(|e| matches!(e, dofus_ruleset::Effect::Reset { resource, .. } if resource == "invocation_tofu")));
        // Le Martinet fait attaquer chaque invocation en jeu à 50 %, avec
        // l'attaque que son texte lui donne : Bisou Béco pour le Tofu,
        // Dracorage pour la Dragoune.
        let martinet = regles.spells.iter().find(|s| s.id == "martinet").unwrap();
        let des_invocations: Vec<_> = martinet.lines.iter().filter(|l| l.invocation.is_some()).collect();
        assert_eq!(des_invocations.len(), 2, "{des_invocations:?}");
        assert!(des_invocations.iter().all(|l| l.facteur == Some(50)));
        assert!(des_invocations.iter().any(|l| l.repeats_per == ["invocation_tofu"]
            && matches!(l.normal, dofus_ruleset::Maybe::Known((22, 25)))));
        // Piqûre Motivante : un mode sur une invocation, +2 PA pendant trois
        // tours (durée 2) à celle qu'ils servent le plus, tant qu'elle est là.
        let piqure = regles.spells.iter().find(|s| s.id == "piqure_motivante").unwrap();
        assert!(piqure.modes.iter().any(|m| m.name.fr == "sur une invocation"));
        let boost = etat("piqure_motivante_invocation");
        assert_eq!(boost.duration.as_ref().map(|d| d.turns), Some(2));
        assert!(matches!(
            &boost.while_present[0].requires,
            Some(dofus_ruleset::Condition::CasterHas { resource }) if resource.starts_with("invocation_")
        ));
        assert!(!boost.while_present[0].lines.is_empty());
    }

    /// La durée de vie se lit dans la donnée, pour toutes les classes : les
    /// cinq poupées Transmutées du Sadida jouent trois tours, le Pavois un et
    /// l'Égide deux, et aucune autre invocation n'est retirée par son sort.
    #[test]
    fn la_duree_de_vie_des_invocations_se_lit_dans_la_donnee() {
        let mut lues: Vec<(u32, u8)> = Vec::new();
        for v in crate::invocations::releve().invocations.iter().filter(|v| v.classe != 0) {
            let instantane = snapshot_for(v.classe).unwrap_or_else(|e| panic!("{} : {e}", v.nom));
            if let Some(vie) = v.monstre.and_then(|m| duree_de_vie(&instantane, v.sort, m)) {
                lues.push((v.sort, vie));
            }
        }
        lues.sort_unstable();
        assert_eq!(lues, [(13016, 1), (13018, 2), (13515, 3), (13520, 3), (13522, 3), (13523, 3), (13526, 3)]);
    }

    /// Le plafond se lit sur l'équipement, sans la fiche DofusBook, que la
    /// requête de l'interface ne porte pas : la Boucle d'oreille de Kongoku et
    /// l'Anneau Lunaire donnent chacun une invocation de plus.
    #[test]
    fn le_plafond_d_invocations_se_lit_sur_l_equipement() {
        let mut items = vec![0u32; 17];
        (items[0], items[2]) = (17107, 21228);
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 10, "level": 200, "items": items, "deck": ["la_gonflable_transmutee"], "horizon": 1,
        }))
        .unwrap();
        let build = requete.build.normalise();
        assert!(build.dofusbook.is_none());
        let resolved = resolve_build(&build).unwrap();
        let (regles, notes) =
            avec_les_invocations(load_ruleset(10).unwrap(), &requete, &build, &resolved).expect("greffe");
        let en_jeu = regles.resources.iter().find(|r| r.id == "invocations_en_jeu").unwrap();
        assert_eq!(en_jeu.max, 3);
        assert!(notes.iter().any(|n| n == "3 points d'invocation au plus, d'après l'équipement"), "{notes:#?}");
    }

    /// Un Bambou prend une place d'invocation, comme le Chaferfu ; un Tonneau et les Petits
    /// Bambous, aucune.
    #[test]
    fn un_bambou_prend_une_place_d_invocation() {
        let chaferfu = "invocation_de_chaferfu";
        let deck = ["bambou", "bambouseraie", "ivresse", "ebriete", chaferfu];
        let part = |places: usize, tour: &[&str]| {
            let mut items = vec![0u32; 17];
            // Chacun donne une invocation de plus.
            items[..places - 1].copy_from_slice(&[17107, 31789][..places - 1]);
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 12, "level": 200, "items": items, "deck": deck, "horizon": 2,
                "ajout": { "stat": "pa", "montant": 5 },
            }))
            .unwrap();
            // Le Chaferfu ne part pas au premier tour.
            rejouer(&r, &tours(&[&[], tour])).is_ok()
        };
        assert!(part(1, &["bambou"]) && part(1, &[chaferfu]));
        assert!(!part(1, &["bambou", chaferfu]) && !part(1, &[chaferfu, "bambou"]));
        assert!(part(2, &["bambou", chaferfu]) && part(2, &[chaferfu, "bambou"]));
        assert!(part(1, &["ivresse", "ebriete", chaferfu]) && part(1, &["bambouseraie", chaferfu]));
    }

    /// La Fiole prend une place d'invocation tant qu'elle est en jeu : bue, elle la garde ;
    /// détruite, elle la rend.
    #[test]
    fn la_fiole_rend_sa_place_en_explosant() {
        let chaferfu = "invocation_de_chaferfu";
        let (poser, boire) = ("mot_alchimique", "Mot Alchimique (boire la Fiole)");
        let peindre = "Peinture de Guerre (sur la Fiole)";
        let part_apres = |places: usize, veille: &[&str], tour: &[&str]| {
            let mut items = vec![0u32; 17];
            // Chacun donne une invocation de plus.
            items[..places - 1].copy_from_slice(&[17107, 31789][..places - 1]);
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 7, "level": 200, "items": items, "horizon": 2, "ajout": { "stat": "pa", "montant": 8 },
                "deck": [poser, "mot_tapageur", "peinture_de_guerre", chaferfu],
            }))
            .unwrap();
            rejouer(&r, &tours(&[veille, tour])).is_ok()
        };
        // Le Chaferfu ne part pas au premier tour.
        let part = |places: usize, tour: &[&str]| part_apres(places, &[], tour);
        assert!(part(1, &[poser]) && part(1, &[chaferfu]));
        assert!(!part(1, &[poser, chaferfu]) && !part(1, &[chaferfu, poser]));
        assert!(part(2, &[poser, chaferfu]) && part(2, &[chaferfu, poser]));
        assert!(!part(1, &[poser, "mot_tapageur", chaferfu]));
        assert!(!part(1, &[poser, "mot_tapageur", boire, chaferfu]));
        assert!(part(1, &[poser, "mot_tapageur", "mot_tapageur", chaferfu]));
        // Peinte, elle explose entre les deux tours.
        assert!(part_apres(1, &[poser, peindre], &[chaferfu]) && !part_apres(1, &[poser, peindre], &[poser, chaferfu]));
        assert!(!part_apres(1, &[poser, peindre, boire], &[chaferfu]));
    }

    /// La Rotation dit où elle suppose la Fiole ; un combat, où elle ne compte pas, n'en dit rien.
    #[test]
    fn la_place_supposee_de_la_fiole_se_dit() {
        let dites = |deck: &[&str], geste_par_geste: bool| -> Vec<String> {
            let mut r: Request = serde_json::from_value(serde_json::json!({
                "class": 7, "level": 200, "items": vec![0; 17], "horizon": 2, "deck": deck,
            }))
            .unwrap();
            r.geste_par_geste = geste_par_geste;
            let (.., remarques) = preparer(&r).unwrap();
            remarques.into_iter().filter(|(sujet, _)| *sujet == "Fiole").map(|(_, texte)| texte).collect()
        };
        let avec = dites(&["mot_alchimique", "mot_tapageur"], false);
        assert!(avec.len() == 1 && avec[0].contains("au contact de la cible"), "{avec:?}");
        assert_eq!(dites(&["mot_tapageur"], false), [""; 0]);
        assert_eq!(dites(&["mot_alchimique", "mot_tapageur"], true), [""; 0]);
    }

    /// La Rotation dit une fois ce qu'elle suppose des sorts du deck, et d'eux seuls ; un combat,
    /// qui ne le suppose pas, n'en dit rien.
    #[test]
    fn ce_que_la_rotation_suppose_du_xelor_se_dit() {
        let dites = |deck: &[&str], geste_par_geste: bool| -> Vec<String> {
            let mut r = classe_nue(5, deck, serde_json::json!({}));
            r.geste_par_geste = geste_par_geste;
            let (.., remarques) = preparer(&r).unwrap();
            remarques.into_iter().filter(|(sujet, _)| *sujet == "Compteurs").map(|(_, texte)| texte).collect()
        };
        for sort in ["permutation", "fuite_du_temps", "premonition", "remanence", "espace_temps", "instabilite"] {
            let notes = dites(&[sort, "raulebaque"], false);
            assert!(notes.len() == 1 && notes[0].contains("échanges de place"), "{sort} : {notes:?}");
            assert_eq!(dites(&[sort], false), notes, "{sort}");
        }
        for (sort, dit) in [
            ("synchro", &["un sort différent la renforce"] as &[&str]),
            ("complice", &["75 %"]),
            ("cadran_de_xelor", &["à 4 cases", "75 %"]),
            ("dessechement", &[]),
        ] {
            let notes = dites(&[sort], false);
            assert!(notes.len() == dit.len() && notes.iter().zip(dit).all(|(n, d)| n.contains(d)), "{sort} : {notes:?}");
        }
        assert_eq!(dites(&["permutation", "synchro", "cadran_de_xelor"], true), [""; 0]);
    }

    /// Le Xélor seul propose une limite par tour. 0, aucune ; celle qui est choisie vaut le
    /// budget des règles et se dit sous le résultat.
    #[test]
    fn la_limite_de_telefrags_se_choisit() {
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let proposees: Vec<_> = v["classes"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["etats_declares"].as_array().unwrap().iter().map(move |e| (c["id"].clone(), e.clone())))
            .filter(|(_, e)| !e["choix"].is_null())
            .collect();
        let attendue = serde_json::json!({
            "id": "telefrag_per_turn", "label": "Téléfrags par tour", "max": 3, "defaut": 0, "choix": [1, 2, 3],
            "aide": "Ceux préparés au tour d'avant s'y ajoutent.",
        });
        assert_eq!(proposees, [(serde_json::json!(5), attendue)]);

        let demande = |etats: serde_json::Value, budgets: serde_json::Value| -> Request {
            let mut r = classe_nue(5, &["permutation", "raulebaque", "rembobinage", "astrolabe", "synchro"], etats);
            r.horizon = 2;
            r.budgets = serde_json::from_value(budgets).unwrap();
            r
        };
        let reste = |r: &Request| -> i16 {
            let joues = rejouer(r, &tours(&[&["permutation"], &["raulebaque", "rembobinage", "astrolabe"]]));
            joues.unwrap_or_else(|e| panic!("{e}")).turns[1].casts[2].ap_left
        };
        let phrases = |r: &Request| -> Vec<String> {
            let remarques = preparer(r).unwrap().4.into_iter();
            remarques.filter(|(sujet, _)| *sujet == "Compteurs").map(|(_, texte)| texte).collect()
        };
        let sans = demande(serde_json::json!({}), serde_json::json!({}));
        let [echanges, synchro] = &phrases(&sans)[..] else { panic!("{:?}", phrases(&sans)) };
        for n in 0..=3u8 {
            let choisie = demande(serde_json::json!({ "telefrag_per_turn": n }), serde_json::json!({}));
            let poses = if n == 0 { 3 } else { i16::from(n) };
            assert_eq!(reste(&choisie), reste(&sans) - 2 * (3 - poses), "{n}");
            if n == 0 {
                assert_eq!(phrases(&choisie), phrases(&sans));
                continue;
            }
            assert_eq!(phrases(&choisie), [format!("{echanges}, jusqu'à {n} par tour"), synchro.clone()]);
            let du_budget = demande(serde_json::json!({}), serde_json::json!({ "telefrag_per_turn": n }));
            assert_eq!((reste(&du_budget), phrases(&du_budget)), (reste(&choisie), phrases(&choisie)), "{n}");
            assert_eq!(preparer(&choisie).unwrap().3.budgets, [("telefrag_per_turn".to_string(), n)]);
            assert_eq!(preparer(&Request { geste_par_geste: true, ..choisie }).unwrap().3.budgets, []);
        }
    }

    /// Un deck complet de l'Ecaflip, quatre Dofus à effet et deux invocations : tout tient sous
    /// le plafond de compteurs du moteur, que ses cartes remplissent plus qu'à moitié.
    #[test]
    fn les_dofus_et_les_invocations_d_un_ecaflip_ont_leur_place() {
        let mut items = vec![0u32; 17];
        items[11..15].copy_from_slice(&[7754, 6980, 26066, 29136]);
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 6, "level": 200, "items": items, "horizon": 1, "pm_depenses": 3, "poussees_bloquees": true,
            "deck": [
                "bond_du_felin", "destin_d_ecaflip", "langue_rapeuse", "feulement", "tout_ou_rien", "griffe_invocatrice",
                "mesaventure", "topkaj", "coussinets", "griffe_de_ceangal", "lapement", "redistribution", "baraka",
                "invocation_de_chaferfu_lancier", "entrechat", "tarot_d_ecaflip", "rekop", "bonne_etoile", "jass",
                "odorat", "felintion", "peril", "roulette",
            ],
        }))
        .unwrap();
        let (_, _, regles, _, remarques) = preparer(&requete).unwrap();
        assert!(remarques.iter().all(|(_, r)| !r.contains("trouvé de place")), "{remarques:#?}");
        for id in [
            "jaune_ocre", "rouge_vermeil", "eternel_cauchemar", "garde_champetre", "invocation_griffe_invocatrice",
            "invocation_invocation_de_chaferfu_lancier",
        ] {
            assert!(regles.resource(id).is_some(), "{id}");
        }
    }

    /// Les tours où un sort est lancé, ceux où son invocation frappe au début
    /// du tour, numérotés depuis 1, et ce que la frise écrit sur ces lignes.
    fn lancers_et_frappes(requete: serde_json::Value, sort: &str) -> (Vec<usize>, Vec<usize>, Vec<String>) {
        let requete: Request = serde_json::from_value(requete).unwrap();
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        let tours = v["rotation"]["turns"].as_array().unwrap();
        let ou = |cle: &str| -> Vec<usize> {
            tours
                .iter()
                .enumerate()
                .filter(|(_, t)| t[cle].as_array().unwrap().iter().any(|c| c["id"] == sort))
                .map(|(k, _)| k + 1)
                .collect()
        };
        let mut details: Vec<String> = tours
            .iter()
            .flat_map(|t| t["opening_sources"].as_array().unwrap())
            .filter(|o| o["id"] == sort)
            .filter_map(|o| o["detail"].as_str().map(str::to_string))
            .collect();
        details.dedup();
        (ou("casts"), ou("opening_sources"), details)
    }

    /// La Gonflable Transmutée « est remplacée par un Arbre 3 tours après son
    /// invocation » : elle joue trois débuts de tour, puis rend sa place, et se
    /// relance au terme de ses 4 tours de relance. Brise Automnale, à relance 2,
    /// ne part qu'à son premier et à son troisième tour. Une seule place
    /// d'invocation : la relance prouve que la place s'est libérée.
    #[test]
    fn une_poupee_transmutee_joue_trois_tours_puis_rend_sa_place() {
        let (lancers, frappes, details) = lancers_et_frappes(
            serde_json::json!({
                "class": 10, "level": 200, "items": vec![0u32; 17], "deck": ["la_gonflable_transmutee"], "horizon": 8,
            }),
            "la_gonflable_transmutee",
        );
        assert_eq!(lancers, [1, 5]);
        assert_eq!(frappes, [2, 4, 6, 8]);
        // Sa ligne de début de tour dit ce qu'elle a joué.
        assert_eq!(details, ["Brise Automnale ×1, un tour sur 2"]);
    }

    /// Deux poupées invoquées au même tour partent au même tour et rendent
    /// leurs deux places : la Gonflable et la Surpuissante reviennent toutes
    /// deux au terme de leur relance. Une seule place rendue n'en laisserait
    /// revenir qu'une. La Sacrifiée, elle, se sacrifie à son premier tour et
    /// revient dès sa relance permise.
    #[test]
    fn deux_poupees_parties_au_meme_tour_rendent_deux_places() {
        let mut items = vec![0u32; 17];
        items[2] = 21228;
        let requete = serde_json::json!({
            "class": 10, "level": 200, "items": items, "horizon": 7,
            "deck": ["la_gonflable_transmutee", "la_surpuissante_transmutee"],
        });
        let (gonflable, _, _) = lancers_et_frappes(requete.clone(), "la_gonflable_transmutee");
        let (surpuissante, _, _) = lancers_et_frappes(requete, "la_surpuissante_transmutee");
        assert_eq!((gonflable.as_slice(), surpuissante.as_slice()), ([1, 5].as_slice(), [1, 5].as_slice()));
        let requete = serde_json::json!({
            "class": 10, "level": 200, "items": vec![0u32; 17], "horizon": 7, "deck": ["la_sacrifiee_transmutee"],
        });
        let (sacrifiee, frappes, _) = lancers_et_frappes(requete, "la_sacrifiee_transmutee");
        assert_eq!((sacrifiee.as_slice(), frappes.as_slice()), ([1, 3, 5].as_slice(), [2, 4, 6].as_slice()));
    }

    /// La rotation d'un Cra qui porte l'Épée de Boisaille, à une position
    /// donnée.
    fn rotation_a(position: &str, deck: &[&str]) -> serde_json::Value {
        let mut items = vec![0u32; 17];
        items[8] = 44;
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 9, "level": 200, "items": items, "deck": deck, "horizon": 2, "position": position,
        }))
        .unwrap();
        serde_json::from_str(&solve_json(&requete).unwrap()).unwrap()
    }

    fn lance(v: &serde_json::Value, sort: &str) -> bool {
        v["rotation"]["turns"].as_array().unwrap().iter().any(|t| t["casts"].as_array().unwrap().iter().any(|c| c["id"] == sort))
    }

    /// À distance, une arme qui ne frappe qu'au contact sort du deck, et le
    /// résultat la nomme ; au choix, elle se lance.
    #[test]
    fn a_distance_l_arme_de_melee_sort_du_deck() {
        let parle_de_l_epee = |v: &serde_json::Value| {
            v["rotation"]["remarques"].as_array().unwrap().iter().any(|r| r.as_str().unwrap().contains("Épée de Boisaille"))
        };
        let libre = rotation_a("libre", &["arme"]);
        assert!(lance(&libre, "arme"));
        assert_eq!(libre["rotation"]["hors_position"], serde_json::json!([]));
        // La Maîtrise d'arme ne se redit pas dans les remarques : le joueur la règle.
        assert!(!parle_de_l_epee(&libre));
        let distance = rotation_a("distance", &["arme"]);
        assert!(!lance(&distance, "arme"));
        assert_eq!(distance["rotation"]["hors_position"], serde_json::json!(["Épée de Boisaille"]));
        // Écartée, l'épée ne laisse pas de remarque sur ses coups.
        assert!(!parle_de_l_epee(&distance));
    }

    /// En mêlée, ce qui exige deux cases ou plus sort du deck : la Flèche
    /// Perforante porte de 3 à 9 cases. L'épée, elle, reste.
    #[test]
    fn en_melee_les_sorts_a_distance_sortent_du_deck() {
        let melee = rotation_a("melee", &["arme", "fleche_perforante"]);
        assert!(lance(&melee, "arme"));
        assert!(!lance(&melee, "fleche_perforante"));
        assert_eq!(melee["rotation"]["hors_position"], serde_json::json!(["Flèche Perforante"]));
    }

    /// Lancé sur soi, un sort frappe aussi loin que sa zone : les huit sorts de
    /// dégâts lancés sur soi dont la zone porte à deux cases ou plus restent au
    /// deck à distance comme en mêlée.
    #[test]
    fn un_sort_sur_soi_a_grande_zone_reste_a_toute_position() {
        for (classe, id) in [
            (1u32, "regroupement"), (11, "afflux"), (17, "glacier"), (18, "tibia"),
            (2, "toison_d_or"), (20, "ydra"), (20, "degagement"), (7, "cri_de_guerre"),
        ] {
            let regles = load_ruleset(classe).unwrap();
            let sort = regles.spells.iter().find(|s| s.id == id).unwrap();
            assert!(atteinte(sort).is_some_and(|(min, max)| min == 1 && max >= 2), "{id}");
            for position in ["distance", "melee"] {
                let requete: Request = serde_json::from_value(serde_json::json!({
                    "class": classe, "level": 200, "items": vec![0u32; 17], "deck": [id], "position": position,
                }))
                .unwrap();
                assert!(ecartes_par_la_position(&requete, &regles).is_empty(), "{id} {position}");
            }
        }
    }

    /// Le Pacte Bestial et Cortège Sauvage dans la greffe : le sacrifice des
    /// créatures en jeu au lancer du Pacte, avant sa bascule, à 3 % par palier
    /// de PI ; une créature lancée sous Bestial, sacrifiée aussitôt ; trois
    /// places de plus sous Cortège, et des invocations qui meurent au début
    /// du tour tant qu'il tient.
    #[test]
    fn le_pacte_et_le_cortege_dans_la_greffe() {
        use dofus_ruleset::{Condition, Effect};
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 2, "level": 200, "items": vec![0u32; 17], "horizon": 1,
            "deck": ["tofu", "craquolosse", "pacte_bestial", "cortege_sauvage"],
        }))
        .unwrap();
        let build = requete.build.normalise();
        let resolved = resolve_build(&build).unwrap();
        let (regles, notes) =
            avec_les_invocations(load_ruleset(2).unwrap(), &requete, &build, &resolved).expect("greffe");
        let etat = |id: &str| regles.resources.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id}"));
        // Une place sans équipement, trois de plus sous Cortège Sauvage.
        assert_eq!(etat("invocations_en_jeu").max, 4);
        let places = etat("places_d_invocation");
        assert_eq!((places.default, places.max), (1, 4));
        assert_eq!(places.duration.as_ref().map(|d| d.turns), Some(1));
        for id in ["invocations_en_jeu", "invocation_tofu", "invocation_craquolosse"] {
            assert_eq!(etat(id).max, 4, "{id}");
            assert_eq!(etat(id).reset_at_turn_start_while.as_deref(), Some("cortege_sauvage_morts"), "{id}");
        }
        let cortege = regles.spells.iter().find(|s| s.id == "cortege_sauvage").unwrap();
        assert!(cortege.effects.iter().any(|e| matches!(
            e,
            Effect::Gain { resource, amount: 3, .. } if resource == "places_d_invocation"
        )));
        // Un sort d'invocation : au plafond des places, et en jeu hors de
        // Bestial seulement ; sous Bestial, son palier en dommages finaux, et
        // l'état et ses PA relancés.
        let gains = |sort: &str| -> Vec<(String, u8, Option<Condition>)> {
            regles
                .spells
                .iter()
                .find(|s| s.id == sort)
                .unwrap()
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Gain { resource, amount, requires, .. } => Some((resource.clone(), *amount, requires.clone())),
                    _ => None,
                })
                .collect()
        };
        let craquolosse = regles.spells.iter().find(|s| s.id == "craquolosse").unwrap();
        let surplus = craquolosse.requires_more_than.as_ref().expect("plafond des places");
        assert_eq!((surplus.resource.as_str(), surplus.than.as_str()), ("places_d_invocation", "invocations_en_jeu"));
        assert!(craquolosse.blocked_at_max.is_none());
        let hors = |r: &Option<Condition>| {
            matches!(r, Some(Condition::Exactly { resource, amount: 0 }) if resource == "bestial")
        };
        let sous = |r: &Option<Condition>| matches!(r, Some(Condition::CasterHas { resource }) if resource == "bestial");
        let g = gains("craquolosse");
        assert!(g.iter().any(|(r, _, c)| r == "invocation_craquolosse" && hors(c)));
        assert!(g.iter().any(|(r, _, c)| r == "invocations_en_jeu" && hors(c)));
        for (r, n) in [("pacte_bestial_finaux", 3), ("pacte_bestial_sacrifices", 3), ("bestial", 1), ("pacte_bestial_pa", 1)] {
            assert!(g.iter().any(|(x, m, c)| x == r && *m == n && sous(c)), "{r} : {g:?}");
        }
        assert!(gains("tofu").iter().any(|(x, m, c)| x == "pacte_bestial_finaux" && *m == 1 && sous(c)));
        // Le Pacte : les gains du sacrifice, une par créature en jeu, puis les
        // compteurs qui retombent, le tout juste avant la bascule de l'état.
        let pacte = regles.spells.iter().find(|s| s.id == "pacte_bestial").unwrap();
        let bascule = pacte
            .effects
            .iter()
            .position(|e| matches!(e, Effect::Toggle { resource } if resource == "bestial"))
            .unwrap();
        assert_eq!(bascule, pacte.effects.len() - 1, "la bascule reste en dernier");
        let avant: Vec<&Effect> = pacte.effects[..bascule].iter().collect();
        for k in 1..=4u8 {
            assert!(avant.iter().any(|e| matches!(
                e,
                Effect::Gain { resource, amount: 3, requires: Some(Condition::AtLeast { resource: c, amount, .. }), .. }
                    if resource == "pacte_bestial_finaux" && c == "invocation_craquolosse" && *amount == k
            )), "le Craquolosse n°{k}");
        }
        let derniers: Vec<&str> = avant
            .iter()
            .rev()
            .take(3)
            .filter_map(|e| match e {
                Effect::Reset { resource, requires: None } => Some(resource.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(derniers, ["invocations_en_jeu", "invocation_craquolosse", "invocation_tofu"]);
        // Les plafonds de la chaîne : quatre places au palier 3, plus un Tofu
        // et un Craquolosse lancés sous l'état, 16 crans par tour au plus.
        assert_eq!(etat("pacte_bestial_sacrifices").max, 16);
        assert_eq!(etat("pacte_bestial_sacrifices_2").max, 16);
        assert_eq!(etat("pacte_bestial_finaux").max, 48);
        assert!(notes.iter().any(|n| n.starts_with("Pacte Bestial :")));
        assert!(notes.iter().any(|n| n.starts_with("Cortège Sauvage :")));
    }

    /// Un Osamodas à cinq points d'invocation : la Boucle d'oreille de Kongoku,
    /// le Collier de Gargandyas et l'Anneau Lunaire en donnent quatre de plus,
    /// de quoi tenir un Craquolosse (3) et un Tofu (1).
    fn osamodas(deck: &[&str]) -> Request {
        let mut items = vec![0u32; 17];
        (items[0], items[1], items[2]) = (17107, 31789, 21228);
        serde_json::from_value(serde_json::json!({
            "class": 2, "level": 200, "items": items, "horizon": 1, "deck": deck,
            "invested": { "strength": 100, "intelligence": 100, "chance": 100, "agility": 100 },
        }))
        .unwrap()
    }

    fn tours(t: &[&[&str]]) -> Vec<Vec<String>> {
        t.iter().map(|l| l.iter().map(|s| s.to_string()).collect()).collect()
    }

    /// Le Roquet mord la Proie une fois par sort de dégâts, sur un ennemi ou sur trois : 12-13
    /// Neutre, 13-14 en critique à 20 %, avec ses 300 de Force et rien de son maître. Chaque
    /// coup de Vertèbre le fait mordre aussi.
    #[test]
    fn le_roquet_mord_a_chaque_sort_de_degats() {
        let joue = |cibles: usize, lancers: &[&[&str]]| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 18, "level": 200, "items": vec![0; 17], "targets": cibles, "horizon": lancers.len(),
                "deck": ["proie", "lance_roquet", "dogue", "tibia", "vertebre"],
                "invested": { "strength": 1000, "chance": 1000 }, "ajout": { "stat": "pa", "montant": 5 },
            }))
            .unwrap();
            rejouer(&r, &tours(lancers)).unwrap_or_else(|e| panic!("{e}"))
        };
        let du_tour_1 = |cibles, lancers: &[&str]| joue(cibles, &[lancers]).turns[0].damage.as_f64();
        // (48 + 52) / 2 et (52 + 56) / 2.
        let morsure = 50.0 * 0.8 + 54.0 * 0.2;
        for cibles in [1, 3] {
            for sort in ["dogue", "tibia"] {
                let seul = du_tour_1(cibles, &["proie", sort]);
                let ecart = du_tour_1(cibles, &["proie", "lance_roquet", sort]) - seul;
                assert!((ecart - morsure).abs() < 0.01, "{sort} sur {cibles} : {ecart}");
                assert_eq!(du_tour_1(cibles, &["lance_roquet", sort]), du_tour_1(cibles, &[sort]), "sans Proie");
            }
        }
        let ouverture = |premier: &[&str]| {
            let s = joue(1, &[premier, &[]]);
            s.turns[1].opening_sources.iter().map(|(_, d)| d.as_f64()).sum::<f64>()
        };
        let du_roquet = ouverture(&["proie", "lance_roquet"]);
        let du_poison = ouverture(&["proie", "vertebre"]);
        let ensemble = ouverture(&["proie", "lance_roquet", "vertebre"]);
        assert!((ensemble - du_roquet - du_poison - morsure).abs() < 0.01, "{ensemble}, {du_roquet}, {du_poison}");
    }

    /// Dans un deck où rien ne pose la Proie, le Roquet ne mord pas, ni au sort ni au poison.
    #[test]
    fn sans_proie_le_roquet_ne_mord_pas() {
        let joue = |deck: &[&str]| {
            let r = classe_nue(18, deck, serde_json::json!({}));
            let (_, resolu, ..) = preparer(&r).unwrap();
            assert!(!resolu.assumptions.iter().any(|a| format!("{a:?}").contains("Proie")), "{deck:?}");
            let s = rejouer(&r, &tours(&[deck, &[]])).unwrap_or_else(|e| panic!("{e}"));
            s.turns.iter().map(|t| t.damage.as_f64() + t.opening_damage.as_f64()).sum::<f64>()
        };
        let du_roquet = joue(&["lance_roquet"]);
        for sort in ["dogue", "vertebre"] {
            let ecart = joue(&["lance_roquet", sort]) - du_roquet - joue(&[sort]);
            assert!(du_roquet > 0.0 && ecart.abs() < 0.01, "{sort} : {ecart}");
        }
    }

    /// Les dégâts du Fouet à chaque tour où il part, et qui frappe en début de
    /// tour.
    fn fouets_et_ouvertures(s: &dofus_engine::Solution) -> (Vec<f64>, Vec<Vec<String>>) {
        (
            s.turns
                .iter()
                .map(|t| t.casts.iter().filter(|c| c.id == "fouet").map(|c| c.damage.as_f64()).sum())
                .collect(),
            s.turns.iter().map(|t| t.opening_sources.iter().map(|(id, _)| id.clone()).collect()).collect(),
        )
    }

    /// Le Pacte Bestial rejoué : un Craquolosse (palier 3) sacrifié au lancer,
    /// +9 % ; un Tofu (palier 1) lancé sous l'état, sacrifié aussitôt, +3 % ;
    /// chacun pour trois tours. Chaque invocation lancée sous l'état le
    /// prolonge de trois tours : le second Tofu, cinquième tour, est encore
    /// sacrifié. Les invocations sacrifiées ne frappent plus.
    #[test]
    fn le_pacte_sacrifie_et_rend_ses_dommages_finaux() {
        let r = osamodas(&["tofu", "craquolosse", "pacte_bestial", "fouet"]);
        let s = rejouer(
            &r,
            &tours(&[
                &["craquolosse", "fouet"],
                &["pacte_bestial", "fouet"],
                &["tofu", "fouet"],
                &["fouet"],
                &["tofu", "fouet"],
                &["fouet"],
                &["fouet"],
                &["fouet"],
            ]),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let (f, ouvertures) = fouets_et_ouvertures(&s);
        // Le Craquolosse frappe au deuxième tour, avant le Pacte ; plus
        // personne ensuite.
        assert!(ouvertures[1].iter().any(|o| o == "craquolosse"), "{ouvertures:?}");
        assert!(ouvertures[2..].iter().all(|o| o.is_empty()), "{ouvertures:?}");
        // Les bonus, tour par tour : 0, 9, 12, 12, 6, 3, 3, 0 %. Les planchers
        // de chaque coup mangent un demi-point sur des coups d'une trentaine.
        assert_eq!(f[0], f[7], "{f:?}");
        assert_eq!(f[2], f[3], "{f:?}");
        assert_eq!(f[5], f[6], "{f:?}");
        let part = |x: f64| x / f[0];
        assert!((1.06..1.10).contains(&part(f[1])), "+9 % : {f:?}");
        assert!((1.09..1.13).contains(&part(f[2])), "+12 % : {f:?}");
        assert!((1.03..1.07).contains(&part(f[4])) && f[4] < f[1], "+6 % : {f:?}");
        assert!((1.00..1.04).contains(&part(f[5])) && f[5] > f[0] && f[5] < f[4], "+3 % : {f:?}");
    }

    /// Relancé sous l'état, le Pacte retire tout : le Fouet qui suit frappe
    /// sans bonus. Et il remet la relance des invocations : le Craquolosse,
    /// sacrifié au tour d'avant et encore en relance, repart dans le tour et
    /// reste en jeu.
    #[test]
    fn le_pacte_relance_retire_tout_et_rend_les_invocations() {
        let r = osamodas(&["craquolosse", "pacte_bestial", "fouet"]);
        let s = rejouer(
            &r,
            &tours(&[
                &["fouet"],
                &["pacte_bestial", "fouet"],
                &["craquolosse", "fouet"],
                &["pacte_bestial", "fouet", "craquolosse"],
                &[],
            ]),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let (f, ouvertures) = fouets_et_ouvertures(&s);
        // Rien à sacrifier au premier lancer ; le Craquolosse lancé sous
        // l'état, +9 %.
        assert_eq!(f[1], f[0], "{f:?}");
        assert!(f[2] > f[0], "{f:?}");
        assert_eq!(f[3], f[0], "plus aucun bonus après la relance : {f:?}");
        assert!(ouvertures[4].iter().any(|o| o == "craquolosse"), "{ouvertures:?}");
        // Sans la relance du Pacte, le Craquolosse reste en relance.
        let e = rejouer(&r, &tours(&[&["fouet"], &["pacte_bestial"], &["craquolosse"], &["craquolosse"]])).unwrap_err();
        assert!(e.starts_with("tour 4, lancer 1"), "{e}");
    }

    /// Cortège Sauvage rejoué : trois places de plus et des invocations à 1 PA
    /// de moins ; elles jouent leur tour au début du suivant, puis meurent,
    /// celles d'avant le Cortège comprises. Le Martinet n'a plus personne à
    /// faire attaquer.
    #[test]
    fn cortege_sauvage_fait_mourir_les_invocations_apres_leur_tour() {
        let r = osamodas(&["tofu", "dragoune", "craquolosse", "cortege_sauvage", "fouet", "martinet"]);
        // Sans équipement ni Cortège, un seul point d'invocation : le
        // Craquolosse, qui en coûte trois, ne part pas, et un Tofu le prend.
        let mut nu = r.clone();
        nu.build.items = vec![0; 17];
        let e = rejouer(&nu, &tours(&[&["craquolosse"]])).unwrap_err();
        assert!(e.starts_with("tour 1, lancer 1"), "{e}");
        let e = rejouer(&nu, &tours(&[&["tofu"], &["dragoune"]])).unwrap_err();
        assert!(e.starts_with("tour 2, lancer 1"), "{e}");
        let s = rejouer(
            &r,
            &tours(&[
                &["craquolosse", "fouet"],
                &["cortege_sauvage", "tofu", "dragoune"],
                &["martinet", "tofu"],
                &["fouet"],
                &["fouet"],
            ]),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let couts: Vec<u8> = s.turns[1].casts.iter().map(|c| c.ap_cost).collect();
        assert_eq!(couts, [2, 2, 2], "le Cortège, puis le Tofu et la Dragoune à 2 PA au lieu de 3");
        let (_, ouvertures) = fouets_et_ouvertures(&s);
        let mut au_troisieme = ouvertures[2].clone();
        au_troisieme.sort();
        assert_eq!(au_troisieme, ["craquolosse", "dragoune", "tofu"]);
        // Le second tour du Cortège : un Tofu encore à 2 PA, qui joue au
        // début du quatrième et meurt à son tour.
        assert_eq!(s.turns[2].casts[1].ap_cost, 2);
        assert_eq!(ouvertures[3], ["tofu"]);
        assert!(ouvertures[4].is_empty(), "toutes mortes : {ouvertures:?}");
        // Le Martinet du troisième tour vaut celui d'un tour sans invocation.
        let seul = rejouer(&r, &tours(&[&["martinet"]])).unwrap_or_else(|e| panic!("{e}"));
        let martinet = |s: &dofus_engine::Solution, t: usize| {
            s.turns[t].casts.iter().find(|c| c.id == "martinet").map(|c| c.damage.as_f64()).unwrap()
        };
        assert_eq!(martinet(&s, 2), martinet(&seul, 0));
    }

    /// Une requête de Steamer sans équipement, tourelles au contact de la cible
    /// ou non.
    fn steamer(deck: &[&str], au_contact: bool) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": 15, "level": 200, "items": vec![0u32; 17], "horizon": 1, "deck": deck,
            "invested": { "strength": 100, "intelligence": 100, "chance": 100, "agility": 100 },
            "etats_declares": { "tourelles_au_contact": u8::from(au_contact) },
        }))
        .unwrap()
    }

    /// La réponse porte, sort par sort, les effets autres que ses dégâts que la
    /// frise écrit sous son nom.
    #[test]
    fn la_reponse_porte_les_effets_des_sorts() {
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 10, "level": 200, "items": vec![0u32; 17], "deck": ["herbes_folles"], "horizon": 1,
        }))
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        assert_eq!(
            v["rotation"]["effets"]["herbes_folles"],
            serde_json::json!(["Retire 3 PM aux ennemis en zone, pendant 1 tour"])
        );
    }

    /// Un cran sur une caractéristique se recalcule : +100 Puissance et +1 PA
    /// montent le total (deux sorts à 2 PA : à 7 PA, un PA reste perdu), +100
    /// Force ne change rien à un Crâ qui ne frappe qu'en Air, et une
    /// caractéristique inconnue est refusée.
    #[test]
    fn un_cran_de_caracteristique_se_recalcule() {
        let total = |ajout: serde_json::Value| -> Result<f64, String> {
            let requete: Request = serde_json::from_value(serde_json::json!({
                "class": 9, "level": 200, "deck": ["fleche_cinglante", "fleche_d_immobilisation"], "horizon": 2,
                "invested": { "agility": 400 }, "ajout": ajout,
            }))
            .unwrap();
            let v: serde_json::Value = serde_json::from_str(&solve_json(&requete)?).unwrap();
            Ok(v["rotation"]["total"].as_f64().unwrap())
        };
        let base = total(serde_json::Value::Null).unwrap();
        let puissance = total(serde_json::json!({ "stat": "puissance", "montant": 100 })).unwrap();
        let force = total(serde_json::json!({ "stat": "force", "montant": 100 })).unwrap();
        let pa = total(serde_json::json!({ "stat": "pa", "montant": 1 })).unwrap();
        assert!(puissance > base * 1.1, "{puissance} / {base}");
        assert!((force - base).abs() < 0.01, "{force} / {base}");
        assert!(pa > base, "{pa} / {base}");
        assert!(total(serde_json::json!({ "stat": "sagesse", "montant": 10 })).unwrap_err().contains("sagesse"));
    }

    /// Chaque lancer dit ce qu'il ouvre, exige ou ferme, sous le nom du jeu :
    /// le Fer Rouge pose la Lance, l'Ydra l'exige puis la retire.
    #[test]
    fn les_lancers_disent_ce_qu_ils_posent_et_exigent() {
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 20, "level": 200, "deck": ["fer_rouge", "ydra"], "horizon": 1,
            "invested": { "strength": 400, "intelligence": 400 },
        }))
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        let lancers: Vec<(String, serde_json::Value)> = v["rotation"]["turns"][0]["casts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["id"].as_str().unwrap().to_string(), c["indications"].clone()))
            .collect();
        assert_eq!(
            lancers,
            [
                ("fer_rouge".to_string(), serde_json::json!(["Pose Lance"])),
                ("ydra".to_string(), serde_json::json!(["Exige Lance", "Retire Lance"])),
            ]
        );
    }

    /// La Fiole se pose, se remplit et rend un PA, puis se boit : chaque lancer le dit.
    #[test]
    fn les_lancers_disent_ou_en_est_la_fiole() {
        let tour = ["mot_alchimique", "mot_tapageur", "Mot Alchimique (boire la Fiole)"];
        let requete = classe_nue(7, &tour[..2], serde_json::json!({}));
        let s = rejouer(&requete, &tours(&[&tour])).unwrap_or_else(|e| panic!("{e}"));
        let eniripsa = load_ruleset(7).unwrap();
        let dites: Vec<Vec<String>> =
            s.turns[0].casts.iter().map(|c| indications(&c.notes, &noms_des_notes(&eniripsa))).collect();
        assert_eq!(dites, [&["Pose Fiole Alchimique"][..], &["+1 PA", "Pose Fiole pleine"], &["Exige Fiole pleine"]]);
    }

    /// Une Main jouée porte le nom de sa combinaison, ou aucun quand elle n'en tient pas ou
    /// tient des cartes tirées au hasard ; un sort de couleur ne joue que la sienne.
    #[test]
    fn un_lancer_nomme_la_main_qu_il_joue() {
        let deck = ["pile_ou_face", "destin_d_ecaflip", "esprit_felin", "lapement", "belote", "bonne_pioche", "redistribution"];
        let ecaflip = load_ruleset(6).unwrap();
        let joue = |t: &[&[&str]]| {
            let s = rejouer(&classe_nue(6, &deck, serde_json::json!({})), &tours(t)).unwrap_or_else(|e| panic!("{e}"));
            indications(&s.turns.last().unwrap().casts.last().unwrap().notes, &noms_des_notes(&ecaflip))
        };
        assert_eq!(
            joue(&[&["pile_ou_face", "destin_d_ecaflip"], &["esprit_felin", "lapement"], &["belote"]]),
            ["Joue Suite Royale de Carreau"]
        );
        assert_eq!(joue(&[&["pile_ou_face", "belote"]]), ["Joue sa Couleur"]);
        assert_eq!(joue(&[&["pile_ou_face", "redistribution"]]), ["Joue la Main", "+1 PA"]);
        assert_eq!(joue(&[&["redistribution", "bonne_pioche"]]), ["Joue la Main", "+1 PA"]);
        assert_eq!(joue(&[&["belote"]]), [""; 0]);
    }

    /// Un Forgelance dont la rotation est exacte : sa suite est la meilleure depuis
    /// chaque état, comme celle d'une reprise.
    fn forgelance_a_reprendre(horizon: u8) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": 20, "level": 200, "deck": ["fer_rouge", "ydra"], "horizon": horizon,
            "invested": { "strength": 400, "intelligence": 400 }, "exhaustif": true,
        }))
        .unwrap()
    }

    fn lancers_par_tour(tours: &serde_json::Value) -> Vec<Vec<String>> {
        tours
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["casts"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect())
            .collect()
    }

    fn reprise(
        requete: &Request,
        tours: &[Vec<String>],
        ce_tour: &[String],
        pa_en_moins: i16,
        compteurs: &[(&str, u8)],
        apercu: bool,
    ) -> serde_json::Value {
        let demande = DemandeDeReprise {
            requete: requete.clone(),
            tours: tours.to_vec(),
            ce_tour: ce_tour.to_vec(),
            pa_en_moins,
            ennemis: None,
            compteurs: compteurs.iter().map(|(id, v)| (id.to_string(), *v)).collect(),
            apercu,
        };
        serde_json::from_str(&reprise_json(&demande).unwrap()).unwrap()
    }

    /// Une reprise sans écart retrouve la rotation : les tours passés et les
    /// lancers déjà faits tels quels, puis le même total.
    #[test]
    fn une_reprise_sans_ecart_retrouve_la_rotation() {
        let requete = forgelance_a_reprendre(4);
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        let tours = lancers_par_tour(&v["rotation"]["turns"]);
        let r = reprise(&requete, &tours[..2], &tours[2][..1], 0, &[], false);
        assert_eq!(r["total"], v["rotation"]["total"], "{r}");
        let repris = lancers_par_tour(&r["turns"]);
        assert_eq!(repris.len(), 4);
        assert_eq!(repris[..2], tours[..2]);
        assert_eq!(repris[2][..1], tours[2][..1]);
    }

    /// Les lancers déjà faits restent ceux du tour repris, quels qu'ils soient :
    /// la suite part d'eux, même quand la rotation aurait commencé autrement.
    /// Chaque sort du deck, imposé en premier lancer du tour 2.
    #[test]
    fn une_reprise_part_des_lancers_faits() {
        let requete: Request = serde_json::from_value(serde_json::json!({
            "class": 20, "level": 200, "horizon": 2, "targets": 4, "position": "distance",
            "invested": { "strength": 400, "intelligence": 400 },
            "deck": ["ydra", "fer_rouge", "vajra", "charge_heroique", "estoc_brulant", "lance_pierre",
                     "moulin_rouge", "maelstrom", "lance_a_incendie", "eclipse", "poincon", "prelude_au_fer"],
        }))
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        let tours = lancers_par_tour(&v["rotation"]["turns"]);
        let apercu = reprise(&requete, &tours[..1], &[], 0, &[], true);
        assert!(apercu["sorts"].as_array().unwrap().len() >= 8, "{apercu}");
        let mut essayes = 0;
        for sort in apercu["sorts"].as_array().unwrap() {
            let id = sort["id"].as_str().unwrap().to_string();
            let demande = DemandeDeReprise {
                requete: requete.clone(),
                tours: tours[..1].to_vec(),
                ce_tour: vec![id.clone()],
                pa_en_moins: 0,
                ennemis: None,
                compteurs: BTreeMap::new(),
                apercu: false,
            };
            // Un sort qui ne peut pas partir en premier : la reprise le dit.
            let Ok(json) = reprise_json(&demande) else {
                continue;
            };
            let r: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(r["turns"][1]["casts"][0]["id"], id, "{r}");
            essayes += 1;
        }
        assert!(essayes >= 3, "{essayes} sorts seulement ont pu partir en premier");
    }

    /// Des PA perdus au dernier tour, qui dépensait tous les siens : il ne
    /// dépense plus que ce qui reste, et aucun tour suivant ne rattrape la
    /// perte. Plus tôt, la rotation peut décaler l'Ydra et garder son total.
    #[test]
    fn une_reprise_compte_les_pa_perdus() {
        let requete = forgelance_a_reprendre(1);
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        let pa = v["build"]["ap"].as_i64().unwrap();
        assert_eq!(v["rotation"]["turns"][0]["ap_left"], 0, "{v}");
        let r = reprise(&requete, &[], &[], 3, &[], false);
        let depenses: i64 = r["turns"][0]["casts"].as_array().unwrap().iter().map(|c| c["ap"].as_i64().unwrap()).sum();
        assert!(depenses <= pa - 3, "{depenses} PA dépensés sur {pa} moins 3 : {r}");
        assert!(r["total"].as_f64().unwrap() < v["rotation"]["total"].as_f64().unwrap(), "{r}");
    }

    /// La Lance posée par le Fer Rouge se lit à la reprise ; retirée par le
    /// joueur, l'Ydra qui l'exige ne suit plus.
    #[test]
    fn une_reprise_corrige_un_compteur() {
        let requete = forgelance_a_reprendre(1);
        let v: serde_json::Value = serde_json::from_str(&solve_json(&requete).unwrap()).unwrap();
        let tours = lancers_par_tour(&v["rotation"]["turns"]);
        let fer_rouge = &tours[0][..1];
        let apercu = reprise(&requete, &[], fer_rouge, 0, &[], true);
        assert_eq!(
            apercu["compteurs"],
            serde_json::json!([{ "id": "lance", "nom": "Lance", "valeur": 1, "max": 1 }]),
            "{apercu}"
        );
        assert_eq!(
            apercu["sorts"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect::<Vec<_>>(),
            ["fer_rouge", "ydra"]
        );
        let telle_quelle = lancers_par_tour(&reprise(&requete, &[], fer_rouge, 0, &[], false)["turns"]);
        assert_eq!(telle_quelle[0], tours[0]);
        let sans_lance = lancers_par_tour(&reprise(&requete, &[], fer_rouge, 0, &[("lance", 0)], false)["turns"]);
        assert_eq!(sans_lance[0][..1], tours[0][..1]);
        assert_ne!(sans_lance[0].get(1), tours[0].get(1), "{sans_lance:?}");
    }

    /// Les tourelles ne sont pas des invocations : sans aucun bonus
    /// d'Invocations, le Steamer pose ses trois tourelles, une de chaque type,
    /// et pas deux du même.
    #[test]
    fn les_tourelles_ne_prennent_pas_de_place_d_invocation() {
        let r = steamer(&["harponneuse", "gardienne", "tactirelle"], false);
        assert!(rejouer(&r, &tours(&[&["harponneuse"], &["gardienne"], &["tactirelle"]])).is_ok());
        let e = rejouer(&r, &tours(&[&["harponneuse"], &["harponneuse"]])).unwrap_err();
        assert!(e.starts_with("tour 2, lancer 1"), "{e}");
    }

    /// Ce que la tourelle frappe au début de chaque tour.
    fn tourelle_par_tour(s: &dofus_engine::Solution) -> Vec<f64> {
        s.turns.iter().map(|t| t.opening_damage.as_f64()).collect()
    }

    /// Les dégâts d'un sort à chaque tour où il part.
    fn sort_par_tour(s: &dofus_engine::Solution, id: &str) -> Vec<f64> {
        s.turns.iter().map(|t| t.casts.iter().filter(|c| c.id == id).map(|c| c.damage.as_f64()).sum()).collect()
    }

    /// La Harponneuse rejouée : posée, elle frappe au palier I ; chaque
    /// Évolution la monte d'un palier, une fois par tour ; à l'Évolution III,
    /// Embuscade lui fait lancer son Armada sur la cible.
    #[test]
    fn la_harponneuse_evolue_et_lance_son_armada() {
        let r = steamer(&["harponneuse", "evolution", "embuscade"], false);
        let s = rejouer(
            &r,
            &tours(&[
                &["embuscade"],
                &["harponneuse"],
                &["evolution", "embuscade"],
                &["evolution", "embuscade"],
                &["embuscade"],
            ]),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        // Posée au deuxième tour, elle joue dès le début du troisième un
        // Espadon par tour : palier I, II, puis III. Au rang 3, 18-20 puis
        // 23-27 puis 30-34 (21-24, 28-32, 36-41 en critique, 15 %), doublés
        // par les 100 de caractéristique : 39,05, 51,5, 65,95.
        assert_eq!(tourelle_par_tour(&s), [0.0, 0.0, 39.05, 51.5, 65.95]);
        let e = sort_par_tour(&s, "embuscade");
        // L'Armada ne part qu'à l'Évolution III, atteinte au quatrième tour : 34 à 39,
        // doublés par les 100 de caractéristique. Les quatre lignes du sort prennent les
        // Dommages que la tourelle donne, 20 puis 25, l'Armada non.
        assert_eq!(e[0], e[2], "{e:?}");
        assert_eq!(e[3], e[0] + 73.0 + 4.0 * 20.0, "{e:?}");
        assert!(e[4] > e[3] + 4.0 * 5.0, "et son critique : {e:?}");
        // Une seule évolution par tour et par tourelle : montée par
        // Court-circuit, elle ne peut plus évoluer dans le tour.
        let r = steamer(&["harponneuse", "evolution", "court_circuit"], false);
        assert!(rejouer(&r, &tours(&[&["harponneuse"], &["evolution"]])).is_ok());
        let err = rejouer(&r, &tours(&[&["harponneuse"], &["court_circuit", "evolution"]])).unwrap_err();
        assert!(err.starts_with("tour 2, lancer 2"), "{err}");
        // Une Harponneuse à la fois.
        let (_, _, regles, _, _) = preparer(&r).unwrap();
        let sort = regles.spells.iter().find(|s| s.id == "harponneuse").unwrap();
        assert_eq!(sort.blocked_by.as_deref(), Some("tourelle_harponneuse"));
    }

    /// La Surtension porte la tourelle à l'Évolution III d'un coup ; elle
    /// joue son tour à ce palier, puis redescend à l'Évolution II. Une
    /// tourelle surtensée ne peut plus évoluer dans le tour.
    #[test]
    fn la_surtension_puis_le_cran_perdu() {
        let r = steamer(&["harponneuse", "evolution", "surtension"], false);
        let s = rejouer(&r, &tours(&[&["harponneuse"], &["surtension"], &[], &[]])).unwrap_or_else(|e| panic!("{e}"));
        let t = tourelle_par_tour(&s);
        let palier = |k: usize| {
            let p = rejouer(&r, &tours(&[&["harponneuse"], &["evolution"], &["evolution"], &[]])).unwrap();
            tourelle_par_tour(&p)[k]
        };
        // Palier I au deuxième tour ; III au troisième ; II au quatrième.
        assert_eq!(t[2], palier(3), "le palier III : {t:?}");
        assert_eq!(t[3], palier(2), "redescendue au palier II : {t:?}");
        assert!(t[2] > t[3] && t[3] > t[1], "{t:?}");
        let err = rejouer(&r, &tours(&[&["harponneuse"], &["surtension", "evolution"]])).unwrap_err();
        assert!(err.starts_with("tour 2, lancer 2"), "{err}");
    }

    /// Une tourelle évoluée joue juste après le Steamer : ce qu'elle lui donne vaut pour son
    /// tour suivant, au palier où il l'a laissée, puis part avec elle d'un palier.
    #[test]
    fn une_tourelle_evoluee_sert_au_tour_suivant() {
        let jouer = |tourelle: &str, sort: &str, monte: &str, butent: bool| {
            let mut r = steamer(&["evolution", "surtension", tourelle, sort], false);
            r.poussees_bloquees = butent;
            let encore = if monte == "evolution" { &[monte, sort][..] } else { &[sort][..] };
            rejouer(&r, &tours(&[&[tourelle, sort], &[monte, sort], encore, &[sort]])).unwrap_or_else(|e| panic!("{e}"))
        };
        // Ce que le sort, à une ligne, gagne à chaque tour sur le premier.
        let gains = |s: &dofus_engine::Solution, sort: &str| -> Vec<f64> {
            let e = sort_par_tour(s, sort);
            e.iter().map(|d| ((d - e[0]) * 100.0).round() / 100.0).collect()
        };
        // Foreuse : 150 puis 200 Puissance, l'effet d'autant de caractéristique.
        let g = gains(&jouer("foreuse", "longue_vue", "evolution", false), "longue_vue");
        assert_eq!(g[1], 0.0, "elle évolue ce tour-ci, elle donne au suivant : {g:?}");
        assert!(g[2] > 0.0 && (g[3] / g[2] - 200.0 / 150.0).abs() < 0.02, "{g:?}");
        // Surtensée, elle donne le palier III, puis le II une fois redescendue.
        assert_eq!(gains(&jouer("foreuse", "longue_vue", "surtension", false), "longue_vue"), [0.0, 0.0, g[3], g[2]]);
        // Harponneuse : 20 Dommages, puis 25 et 15 % de critique.
        let g = gains(&jouer("harponneuse", "longue_vue", "evolution", false), "longue_vue");
        assert!(g[2] == 20.0 && g[3] > 25.0 && g[3] < 30.0, "{g:?}");
        // Tactirelle : 40 puis 50 Dommages Poussée, quand les poussées butent. La Torpille
        // pousse de trois cases, un quart par case.
        let g = gains(&jouer("tactirelle", "torpille", "evolution", true), "torpille");
        assert_eq!((g[2], g[3]), (30.0, 37.0), "{g:?}");
        assert_eq!(gains(&jouer("tactirelle", "torpille", "surtension", true), "torpille"), [0.0, 0.0, 37.0, 30.0]);
        // Bathyscaphe : 1 PA à l'Évolution III seulement.
        let pa = |monte| -> Vec<i16> {
            let s = jouer("bathyscaphe", "longue_vue", monte, false);
            s.turns.iter().map(|t| t.ap_left).collect()
        };
        assert_eq!((pa("evolution"), pa("surtension")), (vec![2, 3, 3, 5], vec![2, 2, 5, 4]));
        // Sa frappe reste la sienne, quel que soit le sort qui la fait évoluer.
        for monte in ["evolution", "surtension"] {
            let s = jouer("foreuse", "longue_vue", monte, false);
            let sources: Vec<&str> = s.turns.iter().flat_map(|t| &t.opening_sources).map(|(id, _)| id.as_str()).collect();
            assert_eq!(sources, ["foreuse"; 3], "{monte}");
        }
    }

    /// La Puissance dont profite `sort` à chaque tour de cette suite, parmi celles qu'on essaie :
    /// celle qu'il faut porter pour frapper autant, seul.
    fn puissance_par_tour(r: &Request, sort: &str, suite: &[&[&str]], essais: &[i32]) -> Vec<i32> {
        let s = rejouer(r, &tours(suite)).unwrap_or_else(|e| panic!("{e}"));
        let valent: Vec<(i32, f64)> = essais
            .iter()
            .map(|&montant| {
                let avec = Request { ajout: Some(Ajout { stat: "puissance".into(), montant }), ..r.clone() };
                (montant, degats_du_sort(&rejouer(&avec, &tours(&[&[sort]])).unwrap(), 0, sort))
            })
            .collect();
        (0..suite.len())
            .map(|t| {
                let vaut = degats_du_sort(&s, t, sort);
                valent.iter().find(|(_, d)| *d == vaut).unwrap_or_else(|| panic!("tour {t} : {vaut} parmi {valent:?}")).0
            })
            .collect()
    }

    /// Un Chaton donne 90 Puissance à l'Ecaflip dès qu'il arrive, 60 à son rang précédent, et
    /// tant qu'il vit : trois comptent, le quatrième non.
    #[test]
    fn un_chaton_donne_sa_puissance() {
        let mut items = vec![0u32; 17];
        (items[0], items[1], items[2]) = (17107, 31789, 21228);
        let ecaflip = |niveau: u32| -> Request {
            serde_json::from_value(serde_json::json!({
                "class": 6, "level": niveau, "items": items, "horizon": 1, "deck": ["griffe_invocatrice", "pelotage"],
            }))
            .unwrap()
        };
        let les_deux: &[&str] = &["griffe_invocatrice", "pelotage"];
        let suite: Vec<&[&str]> = (0..14).map(|t| if t % 4 == 0 { les_deux } else { &les_deux[1..] }).collect();
        let recus = |niveau, suite| puissance_par_tour(&ecaflip(niveau), "pelotage", suite, &[0, 60, 90, 180, 270, 360]);
        assert_eq!(recus(200, &suite), [90, 90, 90, 90, 180, 180, 180, 180, 270, 270, 270, 270, 270, 270]);
        assert_eq!(recus(193, &suite[..2]), [60, 60]);
    }

    /// Une Pelle de Fortune donne 40 Puissance au tour où elle arrive, 80 au suivant, puis
    /// disparaît avec ses bonus ; relancée à chaque tour, deux se tiennent compagnie.
    #[test]
    fn une_pelle_de_fortune_donne_deux_tours() {
        let r = classe_nue(3, &["pelle_de_fortune", "abattement"], serde_json::json!({}));
        let recus = |suite: &[&[&str]]| puissance_par_tour(&r, "abattement", suite, &[0, 40, 80, 120, 160]);
        let (posee, seul): (&[&str], &[&str]) = (&["pelle_de_fortune", "abattement"], &["abattement"]);
        assert_eq!(recus(&[posee, seul, seul, seul, posee, seul]), [40, 80, 0, 0, 40, 80]);
        assert_eq!(recus(&[posee; 4]), [40, 120, 120, 120]);
        let remarques = preparer(&r).unwrap().4;
        assert!(!remarques.iter().any(|(_, n)| n.contains("faute d'attaque")), "{remarques:?}");
    }

    /// Le Dragonnet souffle à chacun de ses tours : l'Osamodas qui s'y tient a 125 Puissance
    /// aux deux suivants, 75 à son rang précédent, même s'il meurt entre-temps. Le Martinet le
    /// fait souffler aussitôt. Sans le dire, rien ne compte.
    #[test]
    fn le_souffle_du_dragonnet_renforce_qui_s_y_tient() {
        let deck = ["dragonnet", "martinet", "cortege_sauvage", "toison_d_or"];
        let recus = |niveau: u32, y_est: u8, suite: &[&[&str]]| {
            let mut r = osamodas(&deck);
            r.build.level = niveau;
            r.ajout = Some(Ajout { stat: "pa".into(), montant: 5 });
            r.etats_declares = std::collections::BTreeMap::from([("souffle_du_dragonnet".to_string(), y_est)]);
            puissance_par_tour(&r, "toison_d_or", suite, &[0, 75, 125, 250])
        };
        let (pose, seul): (&[&str], &[&str]) = (&["dragonnet", "toison_d_or"], &["toison_d_or"]);
        assert_eq!(recus(200, 1, &[pose, seul, seul, seul]), [0, 125, 125, 125]);
        assert_eq!(recus(151, 1, &[pose, seul]), [0, 75]);
        assert_eq!(recus(200, 0, &[pose, seul]), [0, 0]);
        assert_eq!(recus(200, 1, &[&["dragonnet", "martinet", "toison_d_or"], seul]), [125, 125]);
        assert_eq!(recus(200, 1, &[&["martinet", "toison_d_or"], pose, seul]), [0, 0, 125]);
        let cortege: &[&str] = &["cortege_sauvage", "dragonnet", "toison_d_or"];
        assert_eq!(recus(200, 1, &[seul, cortege, seul, seul, seul]), [0, 0, 125, 125, 0]);
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let classe = v["classes"].as_array().unwrap().iter().find(|c| c["id"] == 2).unwrap();
        assert_eq!(classe["etats_declares"][0]["id"], "souffle_du_dragonnet", "le joueur peut le dire");
    }

    /// Sans rien qui bute, l'Évolution d'une Tactirelle ne change rien : le sort ne la vise pas.
    #[test]
    fn une_tourelle_sans_effet_ne_se_fait_pas_evoluer() {
        let vises = |tourelle: &str, butent: bool| {
            let mut r = steamer(&[tourelle, "evolution"], false);
            r.poussees_bloquees = butent;
            let (_, _, regles, _, _) = preparer(&r).unwrap();
            regles.spells.iter().find(|s| s.id == "evolution").unwrap().requires.is_some()
        };
        assert_eq!((vises("tactirelle", false), vises("tactirelle", true)), (false, true));
        assert_eq!((vises("chalutier", true), vises("bathyscaphe", false)), (false, true));
        let (_, _, regles, _, _) = preparer(&steamer(&["bathyscaphe", "foreuse", "evolution"], false)).unwrap();
        let evolution = regles.spells.iter().find(|s| s.id == "evolution").unwrap();
        let mut noms: Vec<&str> = evolution.mode_name.iter().chain(evolution.modes.iter().map(|m| &m.name)).map(|n| n.fr.as_str()).collect();
        noms.sort();
        assert_eq!(noms, ["sur la Foreuse", "sur le Bathyscaphe"]);
    }

    /// Court-circuit frappe autour d'une tourelle : sans elle, il ne part pas ;
    /// avec elle, il la fait évoluer.
    #[test]
    fn court_circuit_exige_une_tourelle_et_la_fait_evoluer() {
        let r = steamer(&["harponneuse", "court_circuit"], false);
        let err = rejouer(&r, &tours(&[&["court_circuit"]])).unwrap_err();
        assert!(err.starts_with("tour 1, lancer 1"), "{err}");
        let s = rejouer(&r, &tours(&[&["harponneuse", "court_circuit"], &[]])).unwrap_or_else(|e| panic!("{e}"));
        let avec = tourelle_par_tour(&s)[1];
        let sans = tourelle_par_tour(&rejouer(&r, &tours(&[&["harponneuse"], &[]])).unwrap())[1];
        assert!(avec > sans, "palier II contre palier I : {avec} / {sans}");
    }

    /// Au contact de la cible : Vapor fait évoluer la tourelle, le Sabotage
    /// frappe plus fort pour elle une fois évoluée puis la rétrograde, Ancrage
    /// rend 1 PA. Sans le contact déclaré, rien de tout cela.
    #[test]
    fn les_tourelles_au_contact_de_la_cible() {
        let deck = ["harponneuse", "vapor", "sabotage", "ancrage"];
        let jouer = |au_contact: bool, t: &[&[&str]]| rejouer(&steamer(&deck, au_contact), &tours(t)).unwrap();
        let s = jouer(true, &[&["harponneuse", "vapor"], &[]]);
        let n = jouer(false, &[&["harponneuse", "vapor"], &[]]);
        assert!(tourelle_par_tour(&s)[1] > tourelle_par_tour(&n)[1], "Vapor fait évoluer");
        // Le Sabotage : +9 de base par tourelle évoluée.
        let s = jouer(true, &[&["harponneuse", "vapor"], &["sabotage"], &[]]);
        let n = jouer(true, &[&["harponneuse"], &["sabotage"], &[]]);
        let (evoluee, nue) = (sort_par_tour(&s, "sabotage")[1], sort_par_tour(&n, "sabotage")[1]);
        assert!(evoluee > nue + 9.0, "{evoluee} / {nue}");
        // Puis la rétrograde : le tour suivant, elle frappe au palier I.
        assert_eq!(tourelle_par_tour(&s)[2], tourelle_par_tour(&n)[2]);
        // Ancrage rend 1 PA quand une tourelle est dans sa zone.
        let pa = |au_contact: bool, t: &[&[&str]]| jouer(au_contact, t).turns.last().unwrap().ap_left;
        assert_eq!(pa(true, &[&["harponneuse", "ancrage"]]), pa(true, &[&["ancrage"]]) - 2 + 1);
        assert_eq!(pa(false, &[&["harponneuse", "ancrage"]]), pa(false, &[&["ancrage"]]) - 2);
        // Toute tourelle évoluée compte pour le Sabotage, celle qui ne frappe pas aussi.
        let sabotage = |t: &[&str]| {
            let r = steamer(&["gardienne", "evolution", "sabotage"], true);
            sort_par_tour(&rejouer(&r, &tours(&[&["gardienne"], t])).unwrap(), "sabotage")[1]
        };
        assert!(sabotage(&["evolution", "sabotage"]) > sabotage(&["sabotage"]) + 9.0);
    }

    /// Le conseil d'un lancer, depuis la page : la rotation rejouée jusqu'à
    /// lui, chaque sort essayé à sa place.
    #[test]
    fn le_conseil_d_un_lancer() {
        let r = osamodas(&["fouet", "cri_du_corbac", "pics_du_prespic"]);
        let d = DemandeDeConseil {
            requete: r,
            tours: tours(&[&["fouet", "cri_du_corbac"], &["fouet"]]),
            tour: 0,
            lancer: 1,
        };
        let v: serde_json::Value = serde_json::from_str(&conseil_json(&d).unwrap()).unwrap();
        assert_eq!(v["joue"], "cri_du_corbac");
        let noms: Vec<&str> = v["remplacants"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert!(noms.contains(&"Cri du Corbac") && noms.contains(&"Pics du Prespic"), "{v}");
        assert!(v["remplacants"][0]["dofusdb_id"].is_u64(), "{v}");
    }

    /// Une requête de Roublard sans équipement, son mur déclaré : deux
    /// Explobombes aux combos III et II, deux bombes bien placées par tour.
    fn roublard(deck: &[&str], deplace: bool) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": 13, "level": 200, "items": vec![0u32; 17], "horizon": 1, "deck": deck,
            "mur_de_bombes": { "element": "feu", "combos": [3, 2] },
            "budgets": { "bombes_par_tour": 2 },
            "etats_declares": { "cible_bougee_dans_le_mur": u8::from(deplace) },
        }))
        .unwrap()
    }

    /// Le mur frappe de lui-même la cible qui s'y tient : quand il se forme sur
    /// elle, à la base du tour du lanceur, 30 à 33 au rang 3, à 30 % de combos, 39
    /// à 42 (40,5 en moyenne, sans critique) ; puis au début de chacun de ses tours,
    /// hors du tour du lanceur, 15 à 17, soit 19, 20 ou 22 (61/3 en moyenne). Les
    /// fourchettes de KrozBoom.
    #[test]
    fn le_mur_frappe_de_lui_meme() {
        let hors_tour = 61.0 / 3.0;
        let proche = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01);
        let r = roublard(&["explobombe", "tornabombe"], false);
        let s = rejouer(&r, &tours(&[&["explobombe"], &["explobombe"], &[], &[]])).unwrap_or_else(|e| panic!("{e}"));
        let ouvertures: Vec<f64> = s.turns.iter().map(|t| t.opening_damage.as_f64()).collect();
        // Une bombe : pas de mur. La seconde le forme sur la cible.
        assert_eq!(ouvertures[1], 0.0, "{ouvertures:?}");
        assert_eq!(s.turns[0].casts[0].damage.as_f64(), 0.0);
        assert_eq!(s.turns[1].casts[0].damage.as_f64(), 40.5);
        assert!(proche(&ouvertures[2..], &[hors_tour, hors_tour]), "{ouvertures:?}");
        // Deux poses dans le même tour : le mur se forme une fois.
        let s = rejouer(&r, &tours(&[&["explobombe", "tornabombe"], &[]])).unwrap_or_else(|e| panic!("{e}"));
        let poses: Vec<f64> = s.turns[0].casts.iter().map(|c| c.damage.as_f64()).collect();
        assert_eq!(poses, [0.0, 40.5]);
        assert!(proche(&[s.turns[1].opening_damage.as_f64()], &[hors_tour]));
        // Une troisième bombe ne le reforme pas : la cible s'y tenait déjà.
        let s = rejouer(&r, &tours(&[&["explobombe", "tornabombe"], &["explobombe"]])).unwrap();
        assert_eq!(s.turns[1].casts[0].damage.as_f64(), 0.0);
    }

    /// Sans bombe au deck, aucun mur : Plombage ne vise que l'ennemi, et rien n'en parle.
    #[test]
    fn un_deck_sans_bombe_n_a_pas_de_mur() {
        let plombage = |deck: &[&str]| {
            let (_, _, regles, _, remarques) = preparer(&roublard(deck, false)).unwrap();
            let sort = regles.spells.iter().find(|s| s.id == "plombage").unwrap();
            (sort.modes.len(), remarques.iter().any(|(sujet, _)| *sujet == "Bombes"))
        };
        assert_eq!(plombage(&["plombage"]), (0, false));
        assert_eq!(plombage(&["plombage", "explobombe"]), (1, true));
    }

    /// Déclaré, un sort qui déplace la cible dans le mur le redéclenche à la
    /// base de votre tour ; sans le réglage, ou sans mur, rien.
    #[test]
    fn le_mur_frappe_la_cible_qu_on_y_deplace() {
        let pulsar = |deplace: bool, t: &[&[&str]]| {
            let s = rejouer(&roublard(&["explobombe", "tornabombe", "pulsar"], deplace), &tours(t))
                .unwrap_or_else(|e| panic!("{e}"));
            s.turns.last().unwrap().casts.iter().filter(|c| c.id == "pulsar").map(|c| c.damage.as_f64()).sum::<f64>()
        };
        let avec_mur = &[&["explobombe", "tornabombe"][..], &["pulsar"][..]];
        assert_eq!(pulsar(true, avec_mur), pulsar(false, avec_mur) + 40.5);
        let sans_mur = &[&["explobombe"][..], &["pulsar"][..]];
        assert_eq!(pulsar(true, sans_mur), pulsar(false, sans_mur));
    }

    /// Une requête de niveau 200 sans équipement, ses réglages déclarés.
    fn classe_nue(classe: u32, deck: &[&str], etats: serde_json::Value) -> Request {
        serde_json::from_value(serde_json::json!({
            "class": classe, "level": 200, "items": vec![0u32; 17], "horizon": 1, "deck": deck,
            "invested": { "agility": 300, "strength": 300, "intelligence": 200, "chance": 200 },
            "etats_declares": etats,
        }))
        .unwrap()
    }

    fn degats_du_sort(s: &dofus_engine::Solution, tour: usize, id: &str) -> f64 {
        s.turns[tour].casts.iter().filter(|c| c.id == id).map(|c| c.damage.as_f64()).sum()
    }

    /// La Souffrance augmente les coups du Sacrieur et ceux de ses Épées, pas ceux d'une
    /// invocation commune.
    #[test]
    fn la_souffrance_vaut_aussi_pour_les_epees() {
        let au_tour_2 = |invocation: &str, vie: u8| {
            let r = classe_nue(11, &[invocation], serde_json::json!({ "vie_restante": vie }));
            let s = rejouer(&r, &tours(&[&[invocation], &[]])).unwrap_or_else(|e| panic!("{e}"));
            s.turns[1].opening_damage.as_f64()
        };
        for (invocation, gain) in [("epee_vorace", 1.30), ("epee_dansante", 1.30)] {
            let (pleine, basse) = (au_tour_2(invocation, 100), au_tour_2(invocation, 5));
            assert!(pleine > 0.0 && (basse / pleine - gain).abs() < 0.02, "{invocation} : {pleine} puis {basse}");
        }
        let r = |vie: u8| classe_nue(11, &["invocation_de_l_arakne"], serde_json::json!({ "vie_restante": vie }));
        let joue = |r: &Request| {
            let t = tours(&[&[], &["invocation_de_l_arakne"], &[]]);
            rejouer(r, &t).unwrap_or_else(|e| panic!("{e}")).turns[2].opening_damage
        };
        assert!(joue(&r(100)).as_f64() > 0.0);
        assert_eq!(joue(&r(100)), joue(&r(5)));
    }

    /// Les pièges du Sram que la cible déclenche : deux par tour déclarés, deux
    /// poses comptées, la troisième refusée ; une réserve pleine au tour suivant.
    /// Le Piège Fangeux vaut ce que KrozTrap lui donne, la cible entrée sur sa
    /// case.
    #[test]
    fn les_pieges_que_la_cible_declenche() {
        let deck = ["piege_fangeux", "piege_sournois", "piege_mortel"];
        let r = classe_nue(4, &deck, serde_json::json!({ "pieges_declenches": 2 }));
        let s = rejouer(&r, &tours(&[&["piege_fangeux", "piege_sournois"], &["piege_mortel"]]))
            .unwrap_or_else(|e| panic!("{e}"));
        let fangeux = degats_du_sort(&s, 0, "piege_fangeux");
        assert!(fangeux > 0.0 && degats_du_sort(&s, 0, "piege_sournois") > 0.0 && degats_du_sort(&s, 1, "piege_mortel") > 0.0);
        // Trois pièges à 2 PA tiennent dans les PA du tour : c'est la réserve
        // de deux qui refuse le troisième.
        let legers = classe_nue(4, &["piege_sournois", "piege_repulsif", "piege_insidieux"], serde_json::json!({ "pieges_declenches": 2 }));
        let err = rejouer(&legers, &tours(&[&["piege_sournois", "piege_repulsif", "piege_insidieux"]])).unwrap_err();
        assert!(err.starts_with("tour 1, lancer 3"), "{err}");
        let trois = classe_nue(4, &["piege_sournois", "piege_repulsif", "piege_insidieux"], serde_json::json!({ "pieges_declenches": 3 }));
        assert!(rejouer(&trois, &tours(&[&["piege_sournois", "piege_repulsif", "piege_insidieux"]])).is_ok());
        // Sans réglage, un piège posé ne compte rien.
        let nu = rejouer(&classe_nue(4, &deck, serde_json::json!({})), &tours(&[&["piege_fangeux"]])).unwrap();
        assert_eq!(degats_du_sort(&nu, 0, "piege_fangeux"), 0.0);
        // KrozTrap : le même build, le Sram à trois cases, la cible sur le piège.
        // Le Fangeux, et le Piège à Fragmentation, dont les trois anneaux
        // épargnent la cible debout sur son centre ; le Funeste, que renforcent
        // les ennemis à une ou deux cases de lui, déclarés ou placés, douze au plus.
        let carre = (-2..=2).flat_map(|x| (-2..=2).map(move |y| (x, y)));
        let pres = |&(x, y): &(i16, i16)| (1..=2).contains(&(x.abs() + y.abs()));
        let serres: Vec<(i16, i16)> = carre.filter(pres).map(|(x, y)| (3 + x, y)).chain([(9, 9)]).collect();
        let essais: [(&str, &[(i16, i16)], bool); 7] = [
            ("piege_fangeux", &[], false),
            ("piege_a_fragmentation", &[], false),
            ("piege_funeste", &[], false),
            ("piege_funeste", &[(3, 1), (5, 0)], false),
            ("piege_funeste", &[(3, 1), (5, 0)], true),
            ("piege_funeste", &[(3, 1), (6, 0)], true),
            ("piege_funeste", &serres, false),
        ];
        for (sort, autres, places) in essais {
            let kroz: crate::reseau::RequeteReseau = serde_json::from_value(serde_json::json!({
                "class": 4, "level": 200,
                "invested": { "agility": 300, "strength": 300, "intelligence": 200, "chance": 200 },
                "lanceur": [0, 0], "poses": [{ "sort": sort, "case": [3, 0] }], "entree": [3, 0],
                "ennemis": autres,
            }))
            .unwrap();
            let v: serde_json::Value = serde_json::from_str(&crate::reseau::reseau_json(&kroz).unwrap()).unwrap();
            let (lo, hi) = (v["chaine"]["total"][0].as_f64().unwrap(), v["chaine"]["total"][1].as_f64().unwrap());
            let mut r = classe_nue(4, &[sort], serde_json::json!({ "pieges_declenches": 1 }));
            r.targets = Some(1 + autres.len() as u8);
            r.placement = places.then(|| PlacementInput {
                lanceur: (0, 0),
                visee: (3, 0),
                ennemis: std::iter::once((3, 0)).chain(autres.iter().copied()).collect(),
                carte: None,
                damier: None,
            });
            let rotation = degats_du_sort(&rejouer(&r, &tours(&[&[sort]])).unwrap(), 0, sort);
            assert!(
                lo <= rotation && rotation <= hi && (rotation - (lo + hi) / 2.0).abs() <= 1.0,
                "{sort}, {autres:?} : {rotation} hors de {lo}-{hi}"
            );
        }
    }

    /// La Concentration de Chakra vole à chaque piège déclenché tant qu'elle
    /// tient ; le poison du Piège Insidieux tombe au début du tour suivant.
    #[test]
    fn la_chakra_et_le_poison_des_pieges() {
        let deck = ["concentration_de_chakra", "piege_sournois", "piege_insidieux"];
        let r = classe_nue(4, &deck, serde_json::json!({ "pieges_declenches": 2 }));
        let avec = rejouer(&r, &tours(&[&[], &["concentration_de_chakra", "piege_sournois"]])).unwrap_or_else(|e| panic!("{e}"));
        let sans = rejouer(&r, &tours(&[&[], &["piege_sournois"]])).unwrap();
        let vol = degats_du_sort(&avec, 1, "piege_sournois") - degats_du_sort(&sans, 1, "piege_sournois");
        assert!(vol >= 12.0, "12 de base montés par le build, mesuré {vol}");
        let p = rejouer(&r, &tours(&[&["piege_insidieux"], &[]])).unwrap();
        assert!(p.turns[1].opening_damage.as_f64() > 0.0, "le poison du piège");
    }

    /// Ce que renforcent les pièges déclarés, qu'il y en ait un au deck ou non : ils
    /// s'ajoutent d'un tour à l'autre, jusqu'au plafond de chaque sort et jusqu'au lancer
    /// qui les retire.
    #[test]
    fn les_pieges_declares_renforcent_quatre_sorts() {
        let joue = |deck: &[&str], n: u8, t: &[&[&str]]| {
            let mut r = classe_nue(4, deck, serde_json::json!({ "pieges_declenches": n }));
            r.ajout = serde_json::from_value(serde_json::json!({ "stat": "pa", "montant": 5 })).unwrap();
            rejouer(&r, &tours(t)).unwrap_or_else(|e| panic!("{n} pièges : {e}"))
        };

        // La Perfidie coûte un PA de moins par piège, quatre au plus, sur douze.
        let p: &[&str] = &["perfidie"];
        let reste = |n: u8, t: &[&[&str]]| joue(p, n, t).turns.last().unwrap().ap_left;
        assert_eq!([0, 1, 2, 4, 5].map(|n| reste(n, &[p])), [6, 7, 8, 10, 10]);
        assert_eq!([reste(1, &[&[], &[], p]), reste(1, &[&[], p, p]), reste(2, &[&["perfidie", "perfidie"]])], [9, 7, 2]);

        // La Chausse-trappe prend 8 de base par piège, cinq au plus.
        let c: &[&str] = &["chausse_trappe"];
        let chausse = |n: u8, t: &[&[&str]]| degats_du_sort(&joue(c, n, t), t.len() - 1, "chausse_trappe");
        let (nue, un) = (chausse(0, &[c]), chausse(1, &[c]));
        let piege = un - nue;
        assert!(piege > 8.0);
        let vus = [chausse(5, &[c]), chausse(1, &[&[], &[], c]), chausse(3, &[&[], c]), chausse(2, &[&["chausse_trappe", "chausse_trappe"]])];
        for (vu, attendu) in vus.into_iter().zip([nue + 5.0 * piege, nue + 3.0 * piege, nue + 5.0 * piege, 2.0 * nue + 2.0 * piege]) {
            assert!((vu - attendu).abs() < 1.0, "{vu} pour {attendu}");
        }

        // La Marque Mortuaire monte d'un palier par piège, quatre au plus.
        let m: &[&str] = &["marque_mortuaire", "sournoiserie"];
        let marque = |n: u8, t: &[&[&str]]| degats_du_sort(&joue(m, n, t), t.len() - 1, "sournoiserie");
        let seule = marque(0, &[&["sournoiserie"]]);
        for (vu, facteur) in [(marque(0, &[m]), 1.02), (marque(2, &[m]), 1.06), (marque(2, &[&[], &[], m]), 1.10)] {
            // Chaque borne s'arrondit à l'entier inférieur.
            assert!((vu - seule * facteur).abs() < 1.5, "{vu} pour {seule} x {facteur}");
        }

        // Les Toxines montent d'un palier par tour, combien qu'il parte de pièges, et ne
        // s'éteignent plus.
        let tics = |n: u8| -> Vec<f64> {
            let s = joue(&["toxines"], n, &[&["toxines"], &[], &[], &[], &[], &[], &[]]);
            s.turns.iter().map(|t| t.opening_damage.as_f64()).collect()
        };
        let sans = tics(0);
        assert!(sans[1] > 0.0 && sans[1] == sans[2] && sans[3..].iter().all(|&d| d == 0.0), "{sans:?}");
        let avec = tics(1);
        assert!(avec[0] == 0.0 && avec[1] > sans[1] && avec[1..6].windows(2).all(|d| d[0] < d[1]) && avec[5] == avec[6], "{avec:?}");
        assert_eq!(tics(3), avec);
    }

    /// Chaque piège posé que la cible déclenche avance l'Injection Toxique d'un tour, et
    /// seulement après son lancer.
    #[test]
    fn un_piege_pose_avance_l_injection_toxique() {
        let (i, p, q) = ("injection_toxique", "piege_sournois", "piege_repulsif");
        let part = |n: u8, t: &[&[&str]]| {
            let mut r = classe_nue(4, &[i, p, q], serde_json::json!({ "pieges_declenches": n }));
            r.ajout = serde_json::from_value(serde_json::json!({ "stat": "pa", "montant": 5 })).unwrap();
            rejouer(&r, &tours(t)).is_ok()
        };
        assert!(part(0, &[&[i], &[], &[], &[], &[], &[i]]) && !part(0, &[&[i], &[], &[], &[], &[i]]));
        assert!(part(1, &[&[i, p], &[], &[], &[], &[i]]) && !part(1, &[&[i, p], &[], &[], &[i]]));
        assert!(!part(1, &[&[p, i], &[], &[], &[], &[i]]));
        assert!(part(2, &[&[i, p, q], &[p, q, i]]) && !part(2, &[&[i, p, q], &[p, i]]));
    }

    /// Un combat pose ses pièges sur le plateau : aucun ne frappe au lancer, même déclaré,
    /// et lui seul garde l'état qui attend un piège.
    #[test]
    fn un_combat_pose_ses_pieges() {
        for (classe, piege) in [(4, "piege_sournois"), (9, "vendetta")] {
            for (combat, declares) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
                let deck = [piege, "concentration_de_chakra"];
                let mut r = classe_nue(classe, &deck, serde_json::json!({ "pieges_declenches": declares }));
                r.geste_par_geste = combat;
                let regles = preparer(&r).unwrap().2;
                let frappe = regles.spells.iter().any(|s| s.id == piege && !s.lines.is_empty());
                assert_eq!(frappe, !combat && declares > 0, "{piege}, {declares}");
                let attend =
                    |w: &dofus_ruleset::StateEffect| matches!(w.trigger, dofus_ruleset::StateTrigger::TrapDamage { .. });
                assert_eq!(regles.resources.iter().flat_map(|r| &r.while_present).any(attend), combat && classe == 4);
            }
        }
    }

    /// Les limites de lancer des règles sont celles de la donnée, pour tous les
    /// sorts de toutes les classes. Deux écritures seulement s'en écartent, et
    /// elles disent la même chose : « sans limite » s'écrit 1 par tour pour un sort
    /// qui a une relance, et 6 ou plus pour un autre, que les PA bornent.
    #[test]
    fn les_limites_de_lancer_suivent_la_donnee() {
        let mut ecarts = Vec::new();
        let mut vus = 0;
        for (classe, _, _) in CLASSES {
            let regles = load_ruleset(*classe).unwrap();
            let snap = snapshot_for(*classe).unwrap();
            for s in &regles.spells {
                let Some(niveau) = s
                    .dofusdb_id
                    .and_then(|id| snap.spells.iter().find(|x| x.id == id))
                    .and_then(|x| x.levels.iter().max_by_key(|l| l.grade))
                else {
                    continue;
                };
                vus += 1;
                let (tour, cible, relance) = (
                    niveau.max_cast_per_turn.unwrap_or(0),
                    niveau.max_cast_per_target.unwrap_or(0),
                    niveau.min_cast_interval.unwrap_or(0),
                );
                let tour_ok = match tour {
                    0 if relance > 0 => s.casts_per_turn == 1,
                    0 => s.casts_per_turn >= 6,
                    n => s.casts_per_turn == n,
                };
                if !tour_ok || s.casts_per_target.unwrap_or(0) != cible {
                    ecarts.push(format!(
                        "{} : règles {}/{:?}, donnée {tour}/{cible}",
                        s.id, s.casts_per_turn, s.casts_per_target
                    ));
                }
            }
        }
        assert!(vus > 800, "{vus}");
        assert!(ecarts.is_empty(), "{ecarts:#?}");
    }

    /// Vendetta du Crâ et la Barrière du Féca, déclarées déclenchées : leurs
    /// dégâts tombent à la pose ; sans le réglage, rien.
    #[test]
    fn vendetta_et_la_barriere() {
        for (classe, sort) in [(9, "vendetta"), (1, "barriere")] {
            let compte = |n: u8| {
                let r = classe_nue(classe, &[sort], serde_json::json!({ "pieges_declenches": n }));
                degats_du_sort(&rejouer(&r, &tours(&[&[sort]])).unwrap_or_else(|e| panic!("{sort} : {e}")), 0, sort)
            };
            assert!(compte(1) > 0.0, "{sort}");
            assert_eq!(compte(0), 0.0, "{sort}");
        }
    }

    /// Vendetta en 3.7 : son piège, en partant, pose ×110 % de dommages subis pour
    /// le tour. La Flèche Perforante qui suit frappe 10 % plus fort ; sans le piège
    /// déclenché, pareil qu'à nu.
    #[test]
    fn le_piege_de_vendetta_monte_les_coups_qui_suivent() {
        let perforante = |pieges: u8, tour: &[&str]| {
            let r = classe_nue(9, &["vendetta", "fleche_perforante"], serde_json::json!({ "pieges_declenches": pieges }));
            degats_du_sort(&rejouer(&r, &tours(&[tour])).unwrap(), 0, "fleche_perforante")
        };
        let nue = perforante(1, &["fleche_perforante"]);
        let apres = perforante(1, &["vendetta", "fleche_perforante"]);
        assert!((apres / nue - 1.10).abs() < 0.01, "{nue} {apres}");
        assert_eq!(perforante(0, &["vendetta", "fleche_perforante"]), nue);
    }

    /// Tout sort que les règles laissent sans ligne ni effet, dans une classe
    /// qui déclare des pièges, et qui frappe au sol dans la donnée ou porte
    /// `trap_lines`, reçoit ses lignes quand la cible le déclenche. C'est
    /// l'autre moitié de l'excuse que `classes_completes_verifiees` lui fait :
    /// aucun ne reste compté à zéro.
    #[test]
    fn tout_piege_declare_recoit_ses_lignes() {
        let mut vus = 0;
        for (classe, _, _) in CLASSES {
            let regles = load_ruleset(*classe).unwrap();
            let Some(max) = regles.resources.iter().find(|r| r.id == "pieges_declenches").map(|r| r.max) else {
                continue;
            };
            let snap = snapshot_for(*classe).unwrap();
            let au_sol = |id: Option<u32>| {
                id.and_then(|id| snap.spells.iter().find(|s| s.id == id)).is_some_and(|s| {
                    s.levels.iter().any(|l| !l.placed_lines.is_empty() || !l.placed_critical_lines.is_empty())
                })
            };
            let pieges: Vec<&str> = regles
                .spells
                .iter()
                .filter(|s| s.lines.is_empty() && s.effects.is_empty() && (!s.trap_lines.is_empty() || au_sol(s.dofusdb_id)))
                .map(|s| s.id.as_str())
                .collect();
            let (_, _, greffees, _, _) =
                preparer(&classe_nue(*classe, &pieges, serde_json::json!({ "pieges_declenches": max }))).unwrap();
            for id in &pieges {
                let s = greffees.spells.iter().find(|s| s.id == *id).unwrap();
                assert!(!s.lines.is_empty(), "classe {classe} : {id} reste sans ligne");
                vus += 1;
            }
        }
        // Les onze pièges du Sram, Vendetta du Crâ, la Barrière du Féca.
        assert_eq!(vus, 13);
    }

    /// Les pioches au hasard de l'Ecaflip nourrissent la Rekop : Redistribution, qui
    /// n'a pas de dégâts à elle, part d'abord, et la Rekop frappe la moyenne de
    /// quatre cartes tirées. Deux Bonnes Pioches gratuites avant elle, et leurs cartes
    /// passent sur la Table, où un Trèfle donne du critique ; une troisième n'y ajoute
    /// rien. Sans la Main de poker cochée, rien.
    #[test]
    fn les_pioches_au_hasard_nourrissent_la_rekop() {
        let joue = |mecaniques: &[&str]| -> (f64, Vec<String>) {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 6, "level": 200, "items": vec![0u32; 17], "horizon": 1,
                "deck": ["rekop", "bonne_pioche", "redistribution"],
                "invested": { "agility": 300, "strength": 300, "intelligence": 200, "chance": 200 },
                "mecaniques": mecaniques,
            }))
            .unwrap();
            let v: serde_json::Value = serde_json::from_str(&solve_json(&r).expect("rotation")).unwrap();
            let casts = v["rotation"]["turns"][0]["casts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["id"].as_str().unwrap().to_string())
                .collect();
            (v["rotation"]["total"].as_f64().unwrap(), casts)
        };
        let (total, casts) = joue(&["main_de_poker"]);
        assert!(total > 0.0);
        assert_eq!(casts, ["bonne_pioche", "bonne_pioche", "redistribution", "rekop"]);
        assert_eq!(joue(&[]).0, 0.0);
    }

    /// Le Holmgang du Forgelance : son aura frappe une fois au début du tour
    /// suivant, si la cible la traverse ; il termine le tour. La Parade riposte
    /// une fois si la cible frappe au contact.
    #[test]
    fn le_holmgang_et_la_parade() {
        let ouverture = |sort: &str, etats: serde_json::Value| {
            let r = classe_nue(20, &[sort], etats);
            rejouer(&r, &tours(&[&[sort], &[]])).unwrap_or_else(|e| panic!("{sort} : {e}")).turns[1].opening_damage.as_f64()
        };
        assert!(ouverture("holmgang", serde_json::json!({ "pieges_declenches": 1 })) > 0.0);
        assert_eq!(ouverture("holmgang", serde_json::json!({})), 0.0);
        assert!(ouverture("parade", serde_json::json!({ "coups_de_melee_subis": 1 })) > 0.0);
        assert_eq!(ouverture("parade", serde_json::json!({})), 0.0);
        // Rien ne part après le Holmgang.
        let r = classe_nue(20, &["holmgang", "parade"], serde_json::json!({}));
        let s = rejouer(&r, &tours(&[&["holmgang"]])).unwrap();
        assert_eq!(s.turns[0].ap_left, 0);
        assert!(rejouer(&r, &tours(&[&["holmgang", "parade"]])).unwrap_err().starts_with("tour 1, lancer 2"));
    }

    /// Le Cauchemar ne donne ses +100 Puissance qu'aux coups qui suivent la
    /// poussée : sur un tour de deux Espingoles, la première, qui pousse, frappe
    /// comme sans le Dofus, et la seconde exactement comme avec 100 Puissance de
    /// plus.
    #[test]
    fn le_cauchemar_arme_les_coups_qui_suivent_la_poussee() {
        let joue = |objets: Vec<u32>, puissance: i32| -> Vec<f64> {
            let v = serde_json::json!({
                "class": 13, "level": 200, "items": objets, "deck": ["espingole"], "horizon": 1,
                "poussees_bloquees": true, "invested": { "agility": 100, "power": puissance },
            });
            let r: serde_json::Value =
                serde_json::from_str(&solve_json(&serde_json::from_value(v).unwrap()).expect("rotation")).unwrap();
            r["rotation"]["turns"][0]["casts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["damage"].as_f64().unwrap())
                .collect()
        };
        let mut cauchemar = vec![0u32; 17];
        cauchemar[11] = 26066;
        let avec = joue(cauchemar, 0);
        let sans = joue(vec![0u32; 17], 0);
        let armee = joue(vec![0u32; 17], 100);
        assert_eq!(avec.len(), 2, "deux Espingoles : {avec:?}");
        assert!((avec[0] - sans[0]).abs() < 0.01, "la première sans bonus : {avec:?} / {sans:?}");
        assert!((avec[1] - armee[1]).abs() < 0.01, "la seconde à +100 : {avec:?} / {armee:?}");
        assert!(avec[1] > avec[0] + 1.0, "{avec:?}");
    }

    /// Un Bellaphone sans équipement, sa lignée choisie ou non, sur trois tours.
    fn bellaphone(lignee: Option<u8>) -> Outcome {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": 3,
            "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
            "deck": ["reminiscence", "barkhane", "chant_des_sirenes", "zephyr", "plongeon"],
            "lignee": lignee,
        }))
        .unwrap();
        run(&r).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Les PA du premier tour : ceux dépensés et ceux qui restent.
    fn pa_du_premier_tour(o: &Outcome) -> i32 {
        let t = &o.solution.turns[0];
        t.casts.iter().map(|c| i32::from(c.ap_cost)).sum::<i32>() + i32::from(t.ap_left)
    }

    /// Chaque lignée change ce que dit sa Bellaura, et rien d'autre : Ébène
    /// multiplie tout par 1,07, Pourpre ajoute de la Puissance, Ocre un PA,
    /// Turquoise du critique. Ivoire, Émeraude et une lignée inconnue ne
    /// changent rien.
    #[test]
    fn la_lignee_choisie_allume_sa_bellaura() {
        let sans = bellaphone(None);
        let total = |o: &Outcome| o.solution.total.as_f64();
        let ebene = bellaphone(Some(11));
        let lancers = |o: &Outcome| -> Vec<(String, f64)> {
            o.solution.turns.iter().flat_map(|t| t.casts.iter().map(|c| (c.spell.clone(), c.damage.as_f64()))).collect()
        };
        // La même rotation, chaque coup multiplié par 1,07 puis arrondi vers le
        // bas, comme en jeu : un point de moins au plus.
        let (avant, apres) = (lancers(&sans), lancers(&ebene));
        assert_eq!(avant.iter().map(|l| &l.0).collect::<Vec<_>>(), apres.iter().map(|l| &l.0).collect::<Vec<_>>());
        for ((sort, x), (_, y)) in avant.iter().zip(&apres) {
            assert!(*y <= x * 1.07 + 1e-9 && *y > x * 1.07 - 1.0, "Ébène, {sort} : {x} puis {y}");
        }
        assert!(total(&bellaphone(Some(14))) > total(&sans), "Pourpre");
        assert!(total(&bellaphone(Some(15))) > total(&sans), "Turquoise");
        assert_eq!(pa_du_premier_tour(&bellaphone(Some(16))), pa_du_premier_tour(&sans) + 1, "Ocre");
        for neutre in [12, 13, 99] {
            assert_eq!(total(&bellaphone(Some(neutre))), total(&sans), "lignée {neutre}");
        }
    }

    /// L'ultime de la lignée se joue, celui d'une autre jamais : Creuset Écarlate
    /// pour Pourpre, rien pour Ébène ni sans lignée. Le catalogue dit la lignée
    /// de chacun des six, et d'aucun autre sort.
    #[test]
    fn l_ultime_de_la_lignee_se_joue() {
        let joue = |lignee: Option<u8>| -> bool {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": 3, "targets": 3,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["creuset_ecarlate", "barkhane", "plongeon"],
                "lignee": lignee,
            }))
            .unwrap();
            let o = run(&r).unwrap_or_else(|e| panic!("{e}"));
            o.solution.turns.iter().flat_map(|t| &t.casts).any(|c| c.id == "creuset_ecarlate")
        };
        assert!(joue(Some(14)), "Pourpre");
        assert!(!joue(Some(11)), "Ébène");
        assert!(!joue(None), "sans lignée");

        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        let bellaphone = v["classes"].as_array().unwrap().iter().find(|c| c["id"] == 21).unwrap();
        let mut ultimes: Vec<(String, u64)> = bellaphone["spells"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| Some((s["id"].as_str()?.to_string(), s["lignee"].as_u64()?)))
            .collect();
        ultimes.sort();
        assert_eq!(
            ultimes,
            [
                ("cite_engloutie", 15), ("creuset_ecarlate", 14), ("pic_des_tempetes", 13),
                ("piliers_de_la_terre", 16), ("royaume_des_ombres", 11), ("tour_d_ivoire", 12),
            ]
            .map(|(s, l)| (s.to_string(), l))
            .to_vec()
        );
    }

    /// La taille de la Bellaura, lue tour par tour : Pyrolyse frappe plus fort
    /// après Recueillement (taille 1), moins après Expiration (taille 3), comme
    /// d'habitude au tour suivant ; Ziggourat coûte 2, 3 ou 4 PA ; deux Inspiration de suite se
    /// cumulent.
    #[test]
    fn la_taille_de_la_bellaura_se_lit_tour_par_tour() {
        let rejoue = |joues: &[&[&str]]| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(),
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["pyrolyse", "brasier", "recueillement", "expiration", "ziggourat", "inspiration", "barkhane"],
            }))
            .unwrap();
            rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"))
        };
        let degats = |s: &dofus_engine::Solution, tour: usize, sort: &str| -> f64 {
            s.turns[tour].casts.iter().filter(|c| c.id == sort).map(|c| c.damage.as_f64()).sum()
        };
        let cout = |s: &dofus_engine::Solution, sort: &str| -> u8 {
            s.turns[0].casts.iter().find(|c| c.id == sort).map(|c| c.ap_cost).unwrap()
        };
        let seule = degats(&rejoue(&[&["pyrolyse"]]), 0, "pyrolyse");
        let rapetissee = rejoue(&[&["recueillement", "pyrolyse"], &["pyrolyse"]]);
        assert!(degats(&rapetissee, 0, "pyrolyse") > seule, "taille 1");
        assert_eq!(degats(&rapetissee, 1, "pyrolyse"), seule, "taille 2 au tour suivant");
        assert!(degats(&rejoue(&[&["expiration", "pyrolyse"]]), 0, "pyrolyse") < seule, "taille 3");
        assert_eq!(cout(&rejoue(&[&["ziggourat"]]), "ziggourat"), 3);
        assert_eq!(cout(&rejoue(&[&["expiration", "ziggourat"]]), "ziggourat"), 4);
        assert_eq!(cout(&rejoue(&[&["brasier", "ziggourat"]]), "ziggourat"), 2);
        let inspirees = rejoue(&[&["inspiration", "barkhane"], &["inspiration", "barkhane"]]);
        let sans = degats(&rejoue(&[&["barkhane"]]), 0, "barkhane");
        assert!(degats(&inspirees, 0, "barkhane") > sans, "une Inspiration");
        assert!(degats(&inspirees, 1, "barkhane") > degats(&inspirees, 0, "barkhane"), "deux cumulées");
    }

    /// Brasier donne 30 Puissance par entité dans la Bellaura, le lanceur compris,
    /// pour ce tour et le suivant : 90 à deux ennemis. Deux lancers de suite se
    /// cumulent, dix cumuls au plus ; au plafond, les nouveaux remplacent les plus
    /// anciens. Les cumuls d'un lancer comptent déjà pour ses propres dommages.
    #[test]
    fn brasier_donne_sa_puissance_par_entite() {
        let rejoue = |cibles: u8, puissance: i32, etats: serde_json::Value, joues: &[&[&str]]| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(), "targets": cibles,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["brasier", "plongeon"],
                "ajout": { "stat": "puissance", "montant": puissance },
                "etats_declares": etats,
            }))
            .unwrap();
            rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"))
        };
        let degats = |s: &dofus_engine::Solution, tour: usize, sort: &str| -> f64 {
            s.turns[tour].casts.iter().filter(|c| c.id == sort).map(|c| c.damage.as_f64()).sum()
        };
        let aucun = serde_json::json!({});
        // Plongeon seul, avec cette Puissance en plus.
        let plongeon = |cibles: u8, puissance: i32| {
            degats(&rejoue(cibles, puissance, aucun.clone(), &[&["plongeon"]]), 0, "plongeon")
        };

        let un = rejoue(2, 0, aucun.clone(), &[&["brasier", "plongeon"], &["plongeon"], &["plongeon"]]);
        assert_eq!(degats(&un, 0, "plongeon"), plongeon(2, 90), "le lanceur et deux ennemis");
        assert_eq!(degats(&un, 1, "plongeon"), plongeon(2, 90), "au tour suivant");
        assert_eq!(degats(&un, 2, "plongeon"), plongeon(2, 0), "partie");

        let deux = rejoue(2, 0, aucun.clone(), &[&["brasier"], &["brasier", "plongeon"], &["plongeon"]]);
        assert_eq!(degats(&deux, 1, "plongeon"), plongeon(2, 180), "deux lancers");
        assert_eq!(degats(&deux, 2, "plongeon"), plongeon(2, 90), "le premier parti");

        // Cinq ennemis : six cumuls par lancer, dont le second chasse deux du premier.
        let plein = rejoue(
            5,
            0,
            aucun.clone(),
            &[&["brasier"], &["brasier", "plongeon"], &["plongeon", "brasier"], &["plongeon"]],
        );
        assert_eq!(degats(&plein, 1, "plongeon"), plongeon(5, 300), "dix cumuls au plus");
        assert_eq!(degats(&plein, 2, "plongeon"), plongeon(5, 180), "le second garde ses six");
        assert_eq!(degats(&plein, 3, "plongeon"), plongeon(5, 180), "le troisième aussi");

        // À huit cumuls déjà posés, le lancer atteint le plafond avant de frapper.
        let brasier = |deja: u8| {
            degats(&rejoue(1, 0, serde_json::json!({ "brasier_puissance": deja }), &[&["brasier"]]), 0, "brasier")
        };
        assert_eq!(brasier(8), brasier(10), "ses propres cumuls avant ses dommages");
    }

    /// La même demande résolue avec l'élagage, puis sans.
    fn avec_et_sans_elagage(r: &Request) -> [dofus_engine::Solution; 2] {
        let r = &*r.telle_que_jouee().unwrap();
        let (_, resolved, ruleset, scenario, _) = preparer(r).unwrap_or_else(|e| panic!("{e}"));
        let build = to_engine_build(r, &resolved);
        [true, false].map(|dominance| {
            let scenario = Scenario { dominance, prune_spells: false, ..scenario.clone() };
            Engine::new(&ruleset, build.clone(), scenario).unwrap_or_else(|e| panic!("{e}")).solve()
        })
    }

    fn lancers(s: &dofus_engine::Solution) -> usize {
        s.turns.iter().map(|t| t.casts.len()).sum()
    }

    /// Une fin de tour moins forte se garde quand le tour suivant y gagne : la glyphe que
    /// le Gousset arme, l'Épée du Jugement encore libre, le mur de bombes qui frappera en
    /// se formant. Et à dégâts égaux, aucun lancer de trop : la bombe que rien ne fera
    /// frapper d'ici la fin du combat, le Rouage de plus.
    #[test]
    fn l_elagage_garde_la_meilleure_suite_et_la_plus_courte() {
        let cas: [(u32, &[&str], &str, u8, u32, i32); 6] = [
            (5, &["permutation", "gousset"], "strength", 2, 1, 0),
            (8, &["couperet", "sentence", "epee_du_jugement"], "chance", 2, 1, 3),
            (13, &["explobombe", "tromblon"], "intelligence", 2, 3, 0),
            (13, &["sismobombe", "extraction"], "intelligence", 2, 2, 1),
            (13, &["tornabombe", "espingole"], "chance", 1, 2, 1),
            (5, &["fuite_du_temps", "rouage"], "strength", 1, 1, 0),
        ];
        let mut fautes = Vec::new();
        for (classe, deck, element, tours, cibles, pa) in cas {
            let r = serde_json::from_value(serde_json::json!({
                "class": classe, "level": 200, "items": [], "invested": { element: 400 }, "deck": deck,
                "horizon": tours, "targets": cibles, "ajout": { "stat": "pa", "montant": pa },
            }))
            .unwrap();
            let [avec, sans] = avec_et_sans_elagage(&r).map(|s| (s.total.as_f64(), lancers(&s)));
            if avec != sans {
                fautes.push(format!("{deck:?} : {avec:?} avec l'élagage, {sans:?} sans"));
            }
        }
        assert!(fautes.is_empty(), "{}", fautes.join("\n"));
    }

    /// L'élagage ne change ni le total ni le nombre de lancers. Il repose sur
    /// les compteurs déclarés croissants ou décroissants : une déclaration fausse
    /// lui ferait écarter la meilleure fin de tour. Pour chaque compteur déclaré
    /// de chaque classe, un deck réunit des sorts qui le modifient, des sorts qui
    /// le lisent et deux sorts qui frappent, résolu avec et sans l'élagage.
    #[test]
    fn l_elagage_ne_change_aucun_total_sur_les_vingt_classes() {
        use serde_json::Value;
        fn cite(v: &Value, id: &str) -> bool {
            match v {
                Value::String(s) => s == id,
                Value::Array(a) => a.iter().any(|x| cite(x, id)),
                Value::Object(o) => o.values().any(|x| cite(x, id)),
                _ => false,
            }
        }
        // Les effets d'un sort, modes compris, et tout le reste du sort.
        fn partager(sort: &Value) -> (Vec<Value>, Value) {
            let mut reste = sort.clone();
            let mut effets = Vec::new();
            if let Some(e) = reste.as_object_mut().and_then(|o| o.remove("effects")) {
                effets.push(e);
            }
            for m in reste["modes"].as_array_mut().into_iter().flatten() {
                if let Some(e) = m.as_object_mut().and_then(|o| o.remove("effects")) {
                    effets.push(e);
                }
            }
            (effets, reste)
        }
        let classes: [u32; 20] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 21];
        let mut fautes = Vec::new();
        let mut resolus = 0;
        for classe in classes {
            let regles = serde_json::to_value(load_ruleset(classe).unwrap_or_else(|e| panic!("{e}"))).unwrap();
            let sorts: Vec<(&str, Vec<Value>, Value)> = regles["spells"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| s["outside_rotation"].is_null())
                .map(|s| {
                    let (effets, reste) = partager(s);
                    (s["id"].as_str().unwrap(), effets, reste)
                })
                .collect();
            let frappent: Vec<&str> = sorts
                .iter()
                .filter(|(_, _, reste)| reste["lines"].as_array().is_some_and(|l| !l.is_empty()) && reste["requires"].is_null())
                .map(|(id, _, _)| *id)
                .take(2)
                .collect();
            let mut vus = std::collections::BTreeSet::new();
            for r in regles["resources"].as_array().unwrap() {
                if r["monotone"] == "none" {
                    continue;
                }
                let id = r["id"].as_str().unwrap();
                let modifient = sorts.iter().filter(|(_, e, _)| e.iter().any(|e| cite(e, id))).take(3);
                let lisent = sorts.iter().filter(|(_, e, reste)| !e.iter().any(|e| cite(e, id)) && cite(reste, id)).take(3);
                let mut deck: Vec<&str> = modifient.chain(lisent).map(|(s, _, _)| *s).collect();
                if deck.is_empty() {
                    continue;
                }
                for f in &frappent {
                    if !deck.contains(f) {
                        deck.push(f);
                    }
                }
                deck.sort_unstable();
                if !vus.insert(deck.clone()) {
                    continue;
                }
                let r: Request = serde_json::from_value(serde_json::json!({
                    "class": classe, "level": 200, "items": vec![0u32; 17], "horizon": 3, "targets": 2,
                    "invested": { "strength": 200, "intelligence": 200, "chance": 200, "agility": 200 },
                    "deck": deck,
                }))
                .unwrap();
                let [avec, sans] = avec_et_sans_elagage(&r).map(|s| (s.total.as_f64(), lancers(&s)));
                resolus += 1;
                if avec != sans {
                    fautes.push(format!("classe {classe}, compteur {id}, deck {deck:?} : {avec:?} avec l'élagage, {sans:?} sans"));
                }
            }
        }
        assert!(resolus >= 100, "seulement {resolus} decks résolus : le test ne contrôle plus rien");
        assert!(fautes.is_empty(), "{}", fautes.join("\n"));
    }

    /// Une vulnérabilité posée sur une seule cible ne relève, dans un coup de
    /// zone, que la cible qui la porte : le surplus du Massacre sur l'Épée
    /// Céleste est le même à un ennemi qu'à trois.
    #[test]
    fn une_vulnerabilite_sur_une_cible_ne_releve_que_sa_cible() {
        let degats = |cibles: u8, joues: &[&str]| -> f64 {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 8, "level": 200, "items": vec![0u32; 17], "horizon": 1, "targets": cibles,
                "invested": { "strength": 400 },
                "deck": ["massacre", "epee_celeste"],
            }))
            .unwrap();
            let s = rejouer(&r, &tours(&[joues])).unwrap_or_else(|e| panic!("{e}"));
            s.turns[0].casts.iter().filter(|c| c.id == "epee_celeste").map(|c| c.damage.as_f64()).sum()
        };
        let surplus = |cibles: u8| degats(cibles, &["massacre", "epee_celeste"]) - degats(cibles, &["epee_celeste"]);
        assert!(surplus(1) > 0.0, "le Massacre relève sa cible");
        assert!(degats(3, &["epee_celeste"]) > degats(1, &["epee_celeste"]) * 2.0, "l'Épée frappe les trois");
        assert!((surplus(3) - surplus(1)).abs() <= 1.0, "{} à trois, {} à un", surplus(3), surplus(1));
    }

    /// Feu Sacré sur une cible dans la Bellaura donne 70 Puissance au lanceur
    /// pour ce tour et le suivant, deux cumuls au plus, APRÈS ses propres
    /// dommages : le second lancer profite du premier, pas de lui-même.
    #[test]
    fn feu_sacre_donne_sa_puissance_apres_ses_degats() {
        let rejoue = |puissance: i32, joues: &[&[&str]]| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(), "targets": 1,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["feu_sacre", "plongeon"],
                "ajout": { "stat": "puissance", "montant": puissance },
            }))
            .unwrap();
            rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"))
        };
        let lancers = |s: &dofus_engine::Solution, tour: usize, sort: &str| -> Vec<f64> {
            s.turns[tour].casts.iter().filter(|c| c.id == sort).map(|c| c.damage.as_f64()).collect()
        };
        let seul = |sort: &str, puissance: i32| lancers(&rejoue(puissance, &[&[sort]]), 0, sort)[0];

        let un = rejoue(0, &[&["feu_sacre", "plongeon"], &["plongeon"], &["plongeon"]]);
        assert_eq!(lancers(&un, 0, "feu_sacre"), vec![seul("feu_sacre", 0)], "pas de sa propre Puissance");
        assert_eq!(lancers(&un, 0, "plongeon"), vec![seul("plongeon", 70)]);
        assert_eq!(lancers(&un, 1, "plongeon"), vec![seul("plongeon", 70)], "au tour suivant");
        assert_eq!(lancers(&un, 2, "plongeon"), vec![seul("plongeon", 0)], "partie");

        let deux = rejoue(0, &[&["feu_sacre", "feu_sacre"], &["feu_sacre", "plongeon"], &["plongeon"]]);
        assert_eq!(lancers(&deux, 0, "feu_sacre"), vec![seul("feu_sacre", 0), seul("feu_sacre", 70)]);
        assert_eq!(lancers(&deux, 1, "plongeon"), vec![seul("plongeon", 140)], "deux cumuls au plus");
        assert_eq!(lancers(&deux, 2, "plongeon"), vec![seul("plongeon", 70)], "le troisième a chassé un des premiers");
    }

    /// Réminiscence sur une cible dans la Bellaura donne 1 PA au lanceur pour ce
    /// tour et le suivant, sans cumul : un second lancer n'en donne pas d'autre.
    #[test]
    fn reminiscence_donne_un_pa_pour_deux_tours() {
        let rejoue = |joues: &[&[&str]]| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(), "targets": 1,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["reminiscence", "plongeon", "feu_sacre"],
            }))
            .unwrap();
            rejouer(&r, &tours(joues))
        };
        // Sept PA nus : 3 + 3 + 2 n'en demandent huit.
        assert!(rejoue(&[&["plongeon", "plongeon", "feu_sacre"]]).is_err(), "sept PA sans Réminiscence");
        assert!(rejoue(&[&["reminiscence", "plongeon", "feu_sacre"]]).is_ok(), "le PA dès le tour du lancer");
        assert!(
            rejoue(&[&["reminiscence"], &["plongeon", "plongeon", "feu_sacre"]]).is_ok(),
            "et au tour suivant"
        );
        assert!(
            rejoue(&[&["reminiscence"], &["plongeon"], &["plongeon", "plongeon", "feu_sacre"]]).is_err(),
            "pas au troisième"
        );
        assert!(
            rejoue(&[&["reminiscence"], &["reminiscence"], &["plongeon", "plongeon", "feu_sacre"]]).is_ok(),
            "au troisième, relancée au deuxième"
        );
        assert!(rejoue(&[&["reminiscence", "reminiscence", "feu_sacre"]]).is_ok());
        assert!(rejoue(&[&["reminiscence", "reminiscence", "plongeon"]]).is_err(), "un seul PA pour deux lancers");
    }

    /// Le Détonateur rend 1 PA quand il fait exploser une Bombe Collante : il ne
    /// coûte alors rien. Sans bombe à faire exploser, il coûte son PA.
    #[test]
    fn le_detonateur_rend_son_pa_sur_une_bombe_collante() {
        let reste = |bombe: u8| -> i16 {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 13, "level": 200, "items": vec![0u32; 17], "horizon": 1, "targets": 1,
                "invested": { "agility": 300 },
                "deck": ["detonateur"],
                "etats_declares": { "bombe_collante_posee": bombe },
            }))
            .unwrap();
            let s = rejouer(&r, &tours(&[&["detonateur"]])).unwrap_or_else(|e| panic!("{e}"));
            s.turns[0].casts[0].ap_left
        };
        assert_eq!(reste(1), reste(0) + 1);
    }

    /// Nouvelle Lune fait passer l'Ouginak en Forme Bestiale : 20 % de dommages
    /// finaux pour ce tour et le suivant.
    #[test]
    fn nouvelle_lune_passe_en_forme_bestiale() {
        let rejoue = |joues: &[&[&str]]| {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 18, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(), "targets": 1,
                "invested": { "strength": 400 },
                "deck": ["nouvelle_lune", "dogue"],
            }))
            .unwrap();
            rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"))
        };
        let dogue = |s: &dofus_engine::Solution, tour: usize| -> f64 {
            s.turns[tour].casts.iter().filter(|c| c.id == "dogue").map(|c| c.damage.as_f64()).sum()
        };
        let nu = dogue(&rejoue(&[&["dogue"]]), 0);
        let s = rejoue(&[&["nouvelle_lune", "dogue"], &["dogue"], &["dogue"]]);
        let rapport = dogue(&s, 0) / nu;
        assert!((rapport - 1.2).abs() < 0.01, "{} contre {nu} : {rapport:.3}", dogue(&s, 0));
        assert_eq!(dogue(&s, 1), dogue(&s, 0), "au tour suivant");
        assert_eq!(dogue(&s, 2), nu, "partie");
    }

    /// Le niveau du sort ultime : au niveau 1, Creuset Écarlate coûte 6 PA et ne
    /// part qu'une fois par combat ; au niveau 5, 4 PA et une relance de 6 tours,
    /// donc deux fois en huit tours.
    #[test]
    fn le_niveau_de_l_ultime_change_son_cout_et_sa_relance() {
        let lancers = |niveau: u8| -> Vec<u8> {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": 8, "targets": 3,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["creuset_ecarlate", "barkhane", "plongeon"],
                "lignee": 14, "lignee_niveau": niveau,
            }))
            .unwrap();
            let o = run(&r).unwrap_or_else(|e| panic!("{e}"));
            o.solution.turns.iter().flat_map(|t| &t.casts).filter(|c| c.id == "creuset_ecarlate").map(|c| c.ap_cost).collect()
        };
        assert_eq!(lancers(1), vec![6], "une fois par combat, 6 PA");
        assert_eq!(lancers(5), vec![4, 4], "tous les 6 tours, 4 PA");
    }

    /// Un Bellaphone de lignée choisie face à `cibles` ennemis, qui rejoue `joues`.
    fn bellaphone_rejoue(lignee: Option<u8>, cibles: u8, joues: &[&[&str]]) -> dofus_engine::Solution {
        let r: Request = serde_json::from_value(serde_json::json!({
            "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(), "targets": cibles,
            "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
            "deck": ["ovation", "barkhane", "plongeon"],
            "lignee": lignee,
        }))
        .unwrap();
        rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Ovation redonne le bonus de la lignée une fois par ennemi dans la Bellaura,
    /// quatre au plus, pour ce tour et le suivant : Ocre, à deux ennemis, deux PA ;
    /// à six, quatre. Pourpre, à deux ennemis, donne deux fois 80 Puissance à la
    /// Barkhane qui suit, Turquoise la fait aussi frapper plus fort ; sans lignée,
    /// ou avec Ébène, rien ne change.
    #[test]
    fn ovation_redonne_la_lignee_par_ennemi() {
        let pa = |s: &dofus_engine::Solution, i: usize| -> i32 {
            s.turns[i].casts.iter().map(|c| i32::from(c.ap_cost)).sum::<i32>() + i32::from(s.turns[i].ap_left)
        };
        let base = bellaphone_rejoue(Some(16), 2, &[&[], &[], &[]]);
        let a_deux = bellaphone_rejoue(Some(16), 2, &[&["ovation"], &[], &[]]);
        assert_eq!(
            [pa(&a_deux, 0), pa(&a_deux, 1), pa(&a_deux, 2)],
            [pa(&base, 0) + 2, pa(&base, 1) + 2, pa(&base, 2)]
        );
        let a_six = bellaphone_rejoue(Some(16), 6, &[&["ovation"]]);
        assert_eq!(pa(&a_six, 0), pa(&base, 0) + 4, "quatre cumuls au plus");
        let pourpre = |puissance: i32, joues: &[&[&str]]| -> f64 {
            let r: Request = serde_json::from_value(serde_json::json!({
                "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(), "targets": 2,
                "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
                "deck": ["ovation", "barkhane", "plongeon"],
                "lignee": 14,
                "ajout": { "stat": "puissance", "montant": puissance },
            }))
            .unwrap();
            let s = rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"));
            s.turns[0].casts.iter().filter(|c| c.id == "barkhane").map(|c| c.damage.as_f64()).sum()
        };
        assert_eq!(pourpre(0, &[&["ovation", "barkhane"]]), pourpre(160, &[&["barkhane"]]), "Pourpre, deux fois 80");
        let apres = |lignee| bellaphone_rejoue(lignee, 2, &[&["ovation", "barkhane"]]).turns[0].casts[1].damage.as_f64();
        let seule = |lignee| bellaphone_rejoue(lignee, 2, &[&["barkhane"]]).turns[0].casts[0].damage.as_f64();
        assert!(apres(Some(14)) > seule(Some(14)), "Pourpre");
        assert!(apres(Some(15)) > seule(Some(15)), "Turquoise");
        assert_eq!(apres(None), seule(None), "sans lignée");
        assert_eq!(apres(Some(11)), seule(Some(11)), "Ébène");
    }

    /// Un Bellaphone Ocre au niveau 200, 300 dans chaque élément, qui rejoue
    /// `joues` ; `extra` complète la requête.
    fn bellaphone_ocre(joues: &[&[&str]], extra: serde_json::Value) -> dofus_engine::Solution {
        let mut r = serde_json::json!({
            "class": 21, "level": 200, "items": vec![0u32; 17], "horizon": joues.len(),
            "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
            "deck": ["piliers_de_la_terre", "choeur_cristallin", "brasier", "ovation"],
            "lignee": 16,
        });
        for (cle, v) in extra.as_object().unwrap() {
            r[cle] = v.clone();
        }
        let r: Request = serde_json::from_value(r).unwrap();
        rejouer(&r, &tours(joues)).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Les dégâts du lancer de ce sort, au tour `i`.
    fn coup(s: &dofus_engine::Solution, i: usize, sort: &str) -> f64 {
        s.turns[i].casts.iter().find(|c| c.id == sort).unwrap_or_else(|| panic!("{sort} au tour {i}")).damage.as_f64()
    }

    /// Chœur Cristallin gagne 6 de base par allié dans la Bellaura : le Bellaphone
    /// lui-même, et ses quatre Piliers de la Terre s'il vient de les poser. À 300
    /// d'élément, chaque point de base en vaut quatre : 35 à 39 (41 à 46 en
    /// critique, 20 % du temps) font 153,2, et 59 à 63 en font 96 de plus. Deux
    /// tours plus tard, les Piliers ne sont plus là.
    #[test]
    fn choeur_cristallin_compte_le_bellaphone_et_ses_piliers() {
        let rien = serde_json::json!({});
        let seul = bellaphone_ocre(&[&["choeur_cristallin"]], rien.clone());
        assert_eq!(coup(&seul, 0, "choeur_cristallin"), 153.2);
        let apres = bellaphone_ocre(&[&["piliers_de_la_terre", "choeur_cristallin"], &[], &["choeur_cristallin"]], rien.clone());
        assert_eq!(coup(&apres, 0, "choeur_cristallin"), 153.2 + 96.0);
        assert_eq!(coup(&apres, 2, "choeur_cristallin"), 153.2);
        let avant = bellaphone_ocre(&[&["choeur_cristallin", "piliers_de_la_terre"]], rien);
        assert_eq!(coup(&avant, 0, "choeur_cristallin"), 153.2, "les Piliers posés après ne comptent pas");
    }

    /// Brasier donne 30 Puissance par entité dans la Bellaura, Piliers compris :
    /// posés le même tour, les quatre valent 120 Puissance de plus au build.
    #[test]
    fn brasier_compte_les_piliers() {
        let puissance = |p: i32| serde_json::json!({ "ajout": { "stat": "puissance", "montant": p } });
        let avec = bellaphone_ocre(&[&["piliers_de_la_terre", "brasier"]], puissance(0));
        let sans = |p| coup(&bellaphone_ocre(&[&["brasier"]], puissance(p)), 0, "brasier");
        assert_eq!(coup(&avec, 0, "brasier"), sans(120));
        assert!(sans(120) > sans(0));
    }

    /// À 300 d'élément, chaque point de base en vaut quatre. Toutes les cibles sont dans la
    /// Bellaura : Funérailles frappe de 61 à 65 un ennemi seul, de 39 à 43 au milieu
    /// d'autres ; Lance Azur ajoute ses 8 à 10 Eau ; Feu Noir vole 11 à 13 tout de suite,
    /// puis à la fin des deux tours suivants, une fois par lancer.
    #[test]
    fn la_bellaura_donne_leur_second_coup_a_trois_sorts() {
        let joue = |joues: &[&[&str]], cibles: u8| {
            let deck = ["funerailles", "lance_azur", "feu_noir"];
            bellaphone_ocre(joues, serde_json::json!({ "deck": deck, "targets": cibles, "etalement": 2 }))
        };
        assert_eq!(coup(&joue(&[&["funerailles"]], 1), 0, "funerailles"), 262.0);
        assert_eq!(coup(&joue(&[&["funerailles"]], 2), 0, "funerailles"), 170.8);
        assert_eq!(coup(&joue(&[&["lance_azur"]], 1), 0, "lance_azur"), 112.2 + 37.2);
        let ouvertures = |lancers: &[&[&str]], cibles: u8| -> Vec<f64> {
            joue(lancers, cibles).turns.iter().map(|t| t.opening_damage.as_f64()).collect()
        };
        let (un, trois) = (["feu_noir"], ["feu_noir"; 3]);
        assert_eq!(coup(&joue(&[&un], 1), 0, "feu_noir"), 48.6);
        assert_eq!(ouvertures(&[&un, &un, &[], &[], &[]], 1), [0.0, 48.6, 97.2, 48.6, 0.0]);
        assert_eq!(ouvertures(&[&trois, &[], &[], &[]], 3), [0.0, 145.8, 145.8, 0.0]);
    }

    /// Ovation redonne le PA de la Bellaura Ocre par entité, quatre fois au plus :
    /// une seule face à un ennemi, les quatre dès que les Piliers sont là, ce
    /// tour-ci et le suivant. Jamais plus de quatre, quel que soit le nombre
    /// d'ennemis.
    #[test]
    fn ovation_compte_les_piliers() {
        let pa = |s: &dofus_engine::Solution, i: usize| -> i32 {
            s.turns[i].casts.iter().map(|c| i32::from(c.ap_cost)).sum::<i32>() + i32::from(s.turns[i].ap_left)
        };
        let gagnes = |joues: &[&str], cibles: u8| -> [i32; 3] {
            let s = bellaphone_ocre(&[joues, &[], &[]], serde_json::json!({ "targets": cibles }));
            let base = bellaphone_ocre(&[&[], &[], &[]], serde_json::json!({ "targets": cibles }));
            [0, 1, 2].map(|i| pa(&s, i) - pa(&base, i))
        };
        assert_eq!(gagnes(&["ovation"], 1), [1, 1, 0]);
        assert_eq!(gagnes(&["piliers_de_la_terre", "ovation"], 1), [4, 4, 0]);
        assert_eq!(gagnes(&["piliers_de_la_terre", "ovation"], 6), [4, 4, 0]);
        assert_eq!(gagnes(&["ovation", "piliers_de_la_terre"], 1), [1, 1, 0], "posés après");
    }

    /// Au début du tour suivant, chaque Pilier resté intact au contact d'un ennemi
    /// lui inflige sa vie en Terre : 50 % des 1 050 points de vie de base du niveau
    /// 200, dont une case retire 10 %, soit 472. Ni la Force ni la Vitalité n'y
    /// changent rien, la résistance Terre si. Sans Pilier déclaré, rien.
    #[test]
    fn les_piliers_intacts_frappent_au_tour_suivant() {
        let ouverture = |extra: serde_json::Value| -> Vec<f64> {
            let s = bellaphone_ocre(&[&["piliers_de_la_terre"], &[], &[]], extra);
            s.turns.iter().map(|t| t.opening_damage.as_f64()).collect()
        };
        let intacts = |n: u8| serde_json::json!({ "piliers_intacts": n });
        assert_eq!(ouverture(serde_json::json!({})), [0.0, 0.0, 0.0], "rien de déclaré");
        assert_eq!(ouverture(serde_json::json!({ "etats_declares": intacts(1) })), [0.0, 472.0, 0.0]);
        assert_eq!(ouverture(serde_json::json!({ "etats_declares": intacts(4) })), [0.0, 4.0 * 472.0, 0.0]);
        assert_eq!(
            ouverture(serde_json::json!({ "etats_declares": intacts(4), "targets": 6, "etalement": 2 })),
            [0.0, 6.0 * 4.0 * 472.0, 0.0],
            "autour de chaque ennemi, si loin qu'il soit des autres"
        );
        let force = serde_json::json!({ "strength": 900, "vitality": 2000 });
        assert_eq!(ouverture(serde_json::json!({ "etats_declares": intacts(4), "invested": force })), [0.0, 4.0 * 472.0, 0.0]);
        // Feu, Terre, Air, Eau, Neutre.
        let resiste = |r: [i32; 5]| serde_json::json!({ "etats_declares": intacts(4), "resistance_percent": r });
        assert_eq!(ouverture(resiste([0, 50, 0, 0, 0])), [0.0, 4.0 * 236.0, 0.0]);
        assert_eq!(ouverture(resiste([50, 0, 50, 50, 50])), [0.0, 4.0 * 472.0, 0.0]);
        let s = bellaphone_ocre(&[&["piliers_de_la_terre"], &[]], serde_json::json!({ "etats_declares": intacts(4) }));
        assert_eq!(s.turns[1].opening_sources[0].0, "piliers_de_la_terre", "au compte du sort");
    }

    /// L'infobulle de Chœur Cristallin compte le Bellaphone, et détaille ses
    /// dégâts Pilier par Pilier ; les autres sorts à charges disent « charge ».
    #[test]
    fn l_infobulle_detaille_les_piliers() {
        let b: dofus_build::BuildInput = serde_json::from_value(serde_json::json!({
            "class": 21, "level": 200, "items": [],
            "invested": { "strength": 300, "intelligence": 300, "chance": 300, "agility": 300 },
        }))
        .unwrap();
        let tables = super::table_de_degats(&b, &super::resolve_build(&b).unwrap()).unwrap();
        let lignes: Vec<(u64, &str, i64, i64)> = tables["choeur_cristallin"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                (l["charges"].as_u64().unwrap(), l["unite"].as_str().unwrap(),
                 l["normal"][0].as_i64().unwrap(), l["critical"][1].as_i64().unwrap())
            })
            .collect();
        assert_eq!(
            lignes,
            [(0, "Pilier", 140, 184), (1, "Pilier", 164, 208), (2, "Pilier", 188, 232), (3, "Pilier", 212, 256), (4, "Pilier", 236, 280)]
        );
        let glas: dofus_build::BuildInput =
            serde_json::from_value(serde_json::json!({ "class": 5, "level": 200, "items": [] })).unwrap();
        let tables = super::table_de_degats(&glas, &super::resolve_build(&glas).unwrap()).unwrap();
        assert!(tables["glas"].as_array().unwrap().iter().all(|l| l["unite"].is_null()), "{:?}", tables["glas"]);
    }

    /// Le réglage des Piliers appartient à la lignée Ocre ; ceux des autres
    /// classes, à aucune.
    #[test]
    fn le_reglage_des_piliers_suit_la_lignee_ocre() {
        let v: serde_json::Value = serde_json::from_str(&classes_json().unwrap()).unwrap();
        for c in v["classes"].as_array().unwrap() {
            for e in c["etats_declares"].as_array().unwrap() {
                let attendu = if e["id"] == "piliers_intacts" { serde_json::json!(16) } else { serde_json::Value::Null };
                assert_eq!(e["lignee"], attendu, "{} : {}", c["label"], e["id"]);
            }
        }
    }
}

/// Où en est la recherche en cours, pour la barre de l'interface.
///
/// Lecture seule et sans verrou : la page l'interroge pendant que le calcul
/// tourne, sur un autre fil que celui qui résout.
pub fn avancement_json() -> String {
    let (tour, tours, fraction, etats, en_cours) = dofus_engine::AVANCEMENT.lire();
    serde_json::json!({
        "turn": tour,
        "turns": tours,
        "fraction": fraction,
        "states": etats,
        "running": en_cours,
    })
    .to_string()
}
