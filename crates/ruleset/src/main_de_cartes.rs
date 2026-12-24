//! La Main de l'Ecaflip : ses cartes, ses combinaisons, et ce qu'elles donnent une fois
//! jouées.

use super::*;
use std::collections::BTreeMap;

/// Les cartes sont les compteurs à un cran parmi lesquels `drawn` tire. Ce qu'une Main
/// jouée donne tient le tour même et les deux suivants.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandDef {
    /// Le compteur des cartes tirées au hasard, que la rotation ne voit pas.
    pub drawn: String,
    /// Combien de cartes elle tient, celles-là comprises.
    pub size: u8,
    /// Les états du jeu posés tant qu'une combinaison y tient.
    #[serde(default)]
    pub game_states: Vec<u32>,
    /// Le compteur où s'ajoute ce que valent les combinaisons jouées.
    pub power: String,
    /// Celui de leurs suites, un bit par couleur.
    pub suits: String,
    /// Ce que donnent les cartes de la Table, celles de la dernière Main jouée.
    pub table: Vec<TableDef>,
    /// Les combinaisons d'une Main pleine : la première qui tient l'emporte.
    pub combinations: Vec<CombinationDef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TableDef {
    pub resource: String,
    /// Ce que chaque carte y ajoute, dans l'unité du compteur.
    pub per_card: BTreeMap<String, u16>,
}

/// Une combinaison donne de la Puissance, ou la suite d'une couleur. La rejouer la
/// renouvelle ; deux différentes s'ajoutent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CombinationDef {
    pub id: String,
    pub name: Localised,
    pub all_of: Vec<ResourceIs>,
    #[serde(default)]
    pub power: u16,
    /// Le bit de sa couleur dans le compteur des suites.
    #[serde(default)]
    pub suit: Option<u8>,
}

/// Les cartes se rangent dans un masque de seize bits, les combinaisons dans un de
/// trente-deux, et les couleurs sont quatre.
const CARTES: usize = 16;
const COMBINAISONS: usize = 32;
const COULEURS: u8 = 4;

impl HandDef {
    pub fn combination(&self, id: &str) -> Option<&CombinationDef> {
        self.combinations.iter().find(|c| c.id == id)
    }
}

impl Ruleset {
    /// Les cartes de la Main.
    pub fn cartes(&self) -> &[String] {
        self.hand.as_ref().and_then(|m| self.resource(&m.drawn)).map_or(&[], |r| &r.random_among)
    }

    /// Cette ligne ne frappe-t-elle qu'avec certaines cartes en main ?
    pub fn attend_la_main(&self, ligne: &LineDef) -> bool {
        ligne.active_at.as_ref().is_some_and(|a| {
            let carte = |id: &&str| self.cartes().iter().any(|c| c == id);
            a.combination.is_some() || a.conditions().iter().any(|c| c.resources().iter().any(carte))
        })
    }

    /// Les crans qui font monter ce compteur d'autant, quand chacun n'ajoute qu'une chose.
    pub fn crans(&self, compteur: &str, valeur: u16) -> Option<u8> {
        let par_cran = match self.resource(compteur)?.modifies_damage.as_slice() {
            [DamageModifier::Characteristic { amount, critical_amount: None, element: None, per_target: false, per_mp_used: false, .. }]
            | [DamageModifier::PushDamage { amount, critical_amount: None }] => *amount.known()?,
            [DamageModifier::CriticalRate { percent, critical_percent: None }] => *percent.known()?,
            _ => return None,
        };
        let par_cran = u16::try_from(par_cran).ok().filter(|n| *n > 0 && valeur % n == 0)?;
        u8::try_from(valeur / par_cran).ok()
    }

    /// Ce qui rend une Main injouable, ou un sort qui la joue.
    pub(super) fn defauts_de_la_main(&self) -> Vec<String> {
        let mut out = Vec::new();
        let sorts: Vec<SpellDef> = self.spells.iter().flat_map(SpellDef::alternatives).collect();
        let Some(main) = &self.hand else {
            for s in &sorts {
                let la_lit = |l: &LineDef| l.active_at.as_ref().is_some_and(|a| a.combination.is_some());
                if s.lines.iter().any(la_lit) || s.effects.iter().any(Effect::touche_la_main) {
                    out.push(format!("spell `{}` needs a `hand`, which the ruleset does not have", s.id));
                }
            }
            return out;
        };
        let cartes = self.cartes();
        let est_carte = |id: &String| cartes.contains(id);
        if cartes.is_empty() || cartes.len() > CARTES {
            out.push(format!("hand: `{}` draws among {} cards, from 1 to {CARTES} expected", main.drawn, cartes.len()));
        }
        for r in cartes.iter().filter_map(|c| self.resource(c)) {
            if r.max != 1 || r.default != 0 || r.scope != Scope::Caster || r.duration.is_some() || r.monotone != Monotone::None {
                out.push(format!("hand: card `{}` must be an unordered caster counter, from 0 to 1, without a duration", r.id));
            }
        }
        let au_plus = self.resource(&main.drawn).map_or(0, |r| r.max);
        if main.size == 0 || au_plus != main.size {
            out.push(format!("hand: `{}` holds up to {au_plus} cards, not {}", main.drawn, main.size));
        }

        // Le moteur seul écrit ces compteurs.
        let donnes = main.table.iter().map(|t| &t.resource).chain([&main.power, &main.suits]);
        for id in donnes {
            let Some(r) = self.resource(id) else {
                out.push(format!("hand refers to unknown resource `{id}`"));
                continue;
            };
            if r.scope != Scope::Caster || r.default != 0 || r.duration.is_some() || r.shifts_into.is_some() {
                out.push(format!("hand: `{id}` must be a caster counter that starts at 0 and has no duration"));
            }
            if sorts.iter().flat_map(|s| &s.effects).any(|e| e.resources().contains(&id.as_str())) {
                out.push(format!("hand: `{id}` is written by a spell"));
            }
        }
        if self.resource(&main.power).is_some_and(|r| r.monotone != Monotone::Increasing) {
            out.push(format!("hand: `{}` must be declared increasing", main.power));
        }
        for t in &main.table {
            for (carte, valeur) in &t.per_card {
                if !est_carte(carte) {
                    out.push(format!("hand: `{carte}` is not one of its cards"));
                }
                if self.crans(&t.resource, *valeur).is_none() {
                    out.push(format!("hand: {valeur} is not a number of steps of `{}`", t.resource));
                }
            }
        }

        if main.combinations.len() > COMBINAISONS {
            out.push(format!("hand has more than {COMBINAISONS} combinations"));
        }
        let mut vues = BTreeSet::new();
        for c in &main.combinations {
            if !vues.insert(&c.id) {
                out.push(format!("duplicate combination id `{}`", c.id));
            }
            if c.all_of.is_empty() || c.all_of.iter().any(|x| x.resources().is_empty() || !x.is_bounded()) {
                out.push(format!("combination `{}` does not say which cards it takes", c.id));
            }
            for r in c.all_of.iter().flat_map(ResourceIs::resources) {
                if !est_carte(&r.to_string()) {
                    out.push(format!("combination `{}` reads `{r}`, which is not a card", c.id));
                }
            }
            match c.suit {
                None if c.power > 0 && self.crans(&main.power, c.power).is_some() => {}
                Some(couleur) if c.power == 0 && couleur < COULEURS => {
                    if self.resource(&main.suits).is_some_and(|r| r.max >> couleur == 0) {
                        out.push(format!("hand: `{}` has no room for suit {couleur}", main.suits));
                    }
                }
                _ => out.push(format!("combination `{}` gives either steps of `{}` or a suit", c.id, main.power)),
            }
        }

        for s in &sorts {
            for l in &s.lines {
                let Some(id) = l.active_at.as_ref().and_then(|a| a.combination.as_ref()) else { continue };
                if main.combination(id).is_none() {
                    out.push(format!("spell `{}` strikes on unknown combination `{id}`", s.id));
                }
                // Tirée au hasard, une combinaison ne dit pas ses cartes.
                let conditions = l.active_at.iter().flat_map(|a| a.conditions()).collect::<Vec<_>>();
                let lues = conditions.iter().flat_map(ResourceIs::resources);
                if lues.chain(l.base_bonus.iter().flat_map(BaseBonus::resources)).any(|r| est_carte(&r.to_string())) {
                    out.push(format!("spell `{}` reads both a combination and its cards", s.id));
                }
            }
            for e in &s.effects {
                let Effect::PlayHand { cards, drawing, .. } = e else { continue };
                if cards.iter().any(|c| !est_carte(c)) || drawing.as_ref().is_some_and(|d| !cards.contains(d)) {
                    out.push(format!("spell `{}` plays something else than its cards", s.id));
                }
            }
        }
        out
    }
}
