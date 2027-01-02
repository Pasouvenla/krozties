//! Les bonus qu'un état posé sur l'ennemi garde de son lancer.
//!
//! Un poison frappe pour ce qu'il valait quand il a été posé, bonus du lanceur compris. Ce
//! qu'ils y changent, par coup, voyage avec les compteurs, dans les octets qu'ils laissent
//! libres : un deck sans poison, ou sans bonus, n'en paie rien.

use super::*;
use std::ops::Range;

/// La place d'une valeur gardée, en octets.
const OCTETS: usize = 2;
/// Les valeurs que deux états comparent au plus : une par état qui garde, ou par cumul.
pub(super) const RANGS: usize = 12;
/// Rien ne frappe à ce rang : moins que toute valeur gardée.
const VIDE: i16 = i16::MIN;

/// À qui va une valeur gardée.
#[derive(Clone, Copy, Debug)]
enum Part {
    /// À l'état entier : une pose remplace la précédente.
    Etat,
    /// À chacun des ennemis qui le portent.
    Porteur,
    /// À chacun de ses cumuls. Leur rang dans [`Frais`].
    Cumul(usize),
}

#[derive(Debug)]
struct Garde {
    etat: usize,
    /// Une des détentes qui frappent avec ces bonus : toutes ont les mêmes lignes.
    detente: usize,
    part: Part,
    /// Les bonus du lanceur qui changent ces lignes, et le compteur dont dépend leur montant.
    lus: Vec<usize>,
    /// Ce qu'ils y ajoutent, par valeur de ces compteurs et par parité du tour.
    table: Table,
    /// Ne frappe-t-il qu'au début du tour ?
    ouvre: bool,
    /// Sa place dans `res`.
    place: usize,
    /// Ce que les tours d'avant ont posé, par tours qui restent : ses places dans `timer`, que
    /// le tour ne lit pas. `res` ne dit alors que ce que ce tour-ci pose. Vide, `res` dit tout.
    passe: Range<usize>,
    /// Le premier de ses [`RANGS`].
    rang: usize,
    /// Ce que vaut une valeur gardée de un.
    unite: i64,
}

/// Ce que gardent les états d'un deck.
#[derive(Debug)]
pub(super) struct Gardes {
    liste: Vec<Garde>,
    /// Les états qui gardent quelque chose.
    pub etats: Masque,
    /// Les % du build aux tours pairs, puis impairs, et la position du lanceur.
    ambiant: [FinalMultiplier; 2],
    lancer: CastContext,
}

impl Gardes {
    pub fn aucune(ambiant: [FinalMultiplier; 2], lancer: CastContext) -> Self {
        Gardes { liste: Vec::new(), etats: 0, ambiant, lancer }
    }
}

fn lire(octets: &[u8; MAX_RESOURCES], place: usize) -> i16 {
    let i = MAX_RESOURCES - OCTETS * (place + 1);
    i16::from_le_bytes([octets[i], octets[i + 1]])
}

fn ecrire(octets: &mut [u8; MAX_RESOURCES], place: usize, valeur: i16) {
    let i = MAX_RESOURCES - OCTETS * (place + 1);
    octets[i..i + OCTETS].copy_from_slice(&valeur.to_le_bytes());
}

/// Un bonus du lanceur, et non une faiblesse de sa cible, qui change ces lignes.
fn du_lanceur(m: &Modifier, lignes: &[Line]) -> bool {
    !matches!(m, Modifier::FinalMultiplier(_, false) | Modifier::CritResistance(_)) && m.change(lignes)
}

impl Engine {
    /// Les compteurs du lanceur dont les coups de cet état gardent les bonus ; `None` pour un
    /// état qui n'est pas sur l'ennemi, ou qui fait frapper une invocation.
    fn bonus_gardes(&self, ruleset: &Ruleset, t: &StateTrigger) -> Option<Vec<usize>> {
        let sur_l_ennemi = ruleset.resources[t.state].scope == Scope::Target;
        if !sur_l_ennemi || t.lines.is_empty() || t.lines.iter().any(|l| l.invocation.is_some()) {
            return None;
        }
        let change = |r: &Resource| r.modifiers.iter().chain(r.paliers.iter().flatten()).any(|m| du_lanceur(m, &t.lines));
        let mut lus: Vec<usize> = (0..self.resources.len())
            .filter(|&i| ruleset.resources[i].scope != Scope::Target && change(&self.resources[i]))
            .collect();
        let tire = |&i: &usize| self.resources[i].tirage_parmi.iter().any(|t| lus.contains(t));
        let tirages: Vec<usize> = (0..self.resources.len()).filter(tire).collect();
        lus.extend(tirages);
        lus.sort_unstable();
        lus.dedup();
        Some(lus)
    }

    /// Donne sa place à ce que garde chaque état qui frappe l'ennemi, tant que les compteurs
    /// en laissent. `toujours` : les % du build qui valent à tous les tours.
    pub(super) fn preparer_les_gardes(&mut self, ruleset: &Ruleset, atteignable: &[bool], toujours: FinalMultiplier) {
        let part = |t: &StateTrigger| match t.kind {
            TriggerKind::TurnStart => true,
            TriggerKind::Consumed(r) => atteignable[r],
            TriggerKind::Tagged(bit) => self.spells.iter().any(|s| s.tags & bit != 0),
            TriggerKind::Poussee => self.spells.iter().any(|s| !s.poussees.is_empty()),
            TriggerKind::Piege => false,
        };
        let bonus: Vec<_> = self.state_triggers.iter().map(|t| self.bonus_gardes(ruleset, t)).collect();
        self.state_triggers.iter_mut().zip(bonus).for_each(|(t, bonus)| t.bonus = bonus);
        // Deux détentes d'un état aux mêmes lignes gardent la même chose.
        let lignes = |t: &StateTrigger| format!("{} {:?} {:?}", t.state, t.crit_rate, t.lines);
        let mut groupes: Vec<(String, Vec<usize>)> = Vec::new();
        for (ti, t) in self.state_triggers.iter().enumerate() {
            if t.bonus.is_none() || !atteignable[t.state] || !t.frappe() || !part(t) {
                continue;
            }
            let siennes = lignes(t);
            match groupes.iter_mut().find(|(l, _)| *l == siennes) {
                Some((_, groupe)) => groupe.push(ti),
                None => groupes.push((siennes, vec![ti])),
            }
        }
        let libres = (MAX_RESOURCES - self.resources.len()) / OCTETS;
        let (mut passees, mut rangs) = (0, 0);
        for (_, groupe) in groupes {
            let t = &self.state_triggers[groupe[0]];
            let etat = &self.resources[t.state];
            let mut lus: Vec<usize> = t.bonus.iter().flatten().copied().filter(|&i| atteignable[i]).collect();
            if lus.is_empty() && self.gardes.ambiant[0] == self.gardes.ambiant[1] {
                continue;
            }
            lus.extend(t.palier);
            lus.sort_unstable();
            lus.dedup();

            let ouvre = groupe.iter().all(|&ti| self.state_triggers[ti].kind == TriggerKind::TurnStart);
            let tours = etat.duration.map_or(0, |(tours, _)| usize::from(tours));
            let (part, passes, siens) = match etat.cumuls {
                Some(rang) if ouvre && t.palier == Some(t.state) => (Part::Cumul(rang), tours + 1, usize::from(etat.max)),
                Some(_) => continue,
                None if !t.porteurs.is_empty() => (Part::Porteur, 0, 1),
                None => (Part::Etat, usize::from(ouvre && tours > 0), 1),
            };
            let place = self.gardes.liste.len();
            if place == libres || passees + passes > libres || rangs + siens > RANGS {
                continue;
            }
            let entrees = lus.iter().fold(2usize, |n, &d| n.saturating_mul(radix(&self.resources, d)));
            let mut garde = Garde {
                etat: t.state,
                detente: groupe[0],
                part,
                lus,
                table: Table::de(entrees),
                ouvre,
                place,
                passe: passees..passees + passes,
                rang: rangs,
                unite: 1,
            };
            (passees, rangs) = (passees + passes, rangs + siens);
            for ti in groupe {
                let t = &self.state_triggers[ti];
                let sans_bonus = |k: usize| {
                    let mut res = [0; MAX_RESOURCES];
                    if let Some(r) = t.palier {
                        res[r] = k as u8;
                    }
                    self.montant_de_detente(t, &res, toujours)
                };
                let montants: Vec<Damage> = (0..t.damage_odd.len()).map(sans_bonus).collect();
                let t = &mut self.state_triggers[ti];
                (t.damage_odd, t.damage_even) = (montants.clone(), montants);
                t.garde = Some(place);
            }
            garde.unite = self.unite(&garde);
            self.gardes.etats |= 1 << garde.etat;
            self.gardes.liste.push(garde);
        }
    }

    /// L'unité la plus fine où tienne deux fois le plus grand bonus que cet état puisse garder :
    /// tout ce qui l'aide ensemble, ou tout ce qui le dessert.
    fn unite(&self, g: &Garde) -> i64 {
        let palier = self.state_triggers[g.detente].palier;
        let plein = |r: usize| if matches!(g.part, Part::Etat) { self.resources[r].max } else { 1 };
        let sous = |bonus: &[usize], impair: bool| {
            let mut res = [0; MAX_RESOURCES];
            bonus.iter().for_each(|&r| res[r] = self.resources[r].max);
            palier.into_iter().for_each(|r| res[r] = plein(r));
            self.en_plus(g, &res, impair)
        };
        let plus_grand = |impair: bool| {
            let sans = sous(&[], impair);
            let seuls = || g.lus.iter().copied().filter(|r| Some(*r) != palier);
            let (aident, desservent): (Vec<usize>, Vec<usize>) = seuls().partition(|&r| sous(&[r], impair) > sans);
            sans.abs().max(sous(&aident, impair).abs()).max(sous(&desservent, impair).abs())
        };
        2 * plus_grand(true).max(plus_grand(false)) / i64::from(i16::MAX) + 1
    }

    /// Ce qu'inflige cette détente sous ces compteurs, en une fois ou chez chacun de ses porteurs.
    fn montant_de_detente(&self, t: &StateTrigger, res: &[u8; MAX_RESOURCES], mult: FinalMultiplier) -> Damage {
        let chiffrer = |lines: &[Line], res: &[u8; MAX_RESOURCES]| {
            compute_lines(
                lines,
                t.crit_rate,
                t.crit_rate != CritRate::NEVER,
                res,
                mult,
                &self.build.profile,
                self.scenario.mode,
                &self.scenario.resistance,
                &self.resources,
                self.gardes.lancer,
            )
        };
        let Some(r) = t.palier.filter(|_| !t.porteurs.is_empty()) else { return chiffrer(&t.lines, res) };
        let mut un = *res;
        un[r] = 1;
        let chacun = t.porteurs.iter().take(usize::from(res[r])).map(|l| chiffrer(l, &un));
        chacun.fold(Damage::ZERO, |somme, d| somme + d)
    }

    /// Ce que les bonus du lanceur ajoutent à cet état, au tour où il se pose.
    fn en_plus(&self, g: &Garde, res: &[u8; MAX_RESOURCES], impair: bool) -> i64 {
        let index = encode(&g.lus, &self.resources, res);
        let lu = g.table.lire(2 * index + usize::from(impair), || {
            let t = &self.state_triggers[g.detente];
            let res = decode(index, &g.lus, &self.resources);
            Damage(self.montant_de_detente(t, &res, self.gardes.ambiant[usize::from(impair)]).0 - t.damage(&res, impair).0)
        });
        lu.0
    }

    /// Ce que vaut chaque coup de cet état, posé sous ces compteurs.
    #[cfg(test)]
    pub(super) fn coup_pose(&self, t: &StateTrigger, res: &[u8; MAX_RESOURCES], impair: bool) -> Damage {
        let plus = t.garde.map_or(0, |g| self.en_plus(&self.gardes.liste[g], res, impair));
        Damage(t.damage(res, impair).0 + plus)
    }

    /// Un lancer vient de poser `combien` de cet état : ces coups-là garderont les bonus du
    /// moment.
    pub(super) fn garder_les_bonus(&self, etat: usize, combien: u8, node: &mut Node, impair: bool) {
        for g in self.gardes.liste.iter().filter(|g| g.etat == etat) {
            let total = match g.part {
                Part::Etat => 1,
                Part::Porteur => node.res[etat],
                Part::Cumul(rang) => node.frais.de(rang),
            };
            let neufs = combien.min(total);
            if neufs == 0 {
                continue;
            }
            let mut ajoute = self.en_plus(g, &node.res, impair);
            if !matches!(g.part, Part::Etat) {
                let mut sans = node.res;
                sans[etat] -= neufs;
                ajoute -= self.en_plus(g, &sans, impair);
            }
            let anciens = i64::from(total - neufs) * i64::from(lire(&node.res, g.place)) * g.unite;
            let chacun = i64::from(total) * g.unite;
            let moyenne = (ajoute + anciens + chacun / 2).div_euclid(chacun);
            let borne = i64::from(i16::MAX);
            ecrire(&mut node.res, g.place, moyenne.clamp(-borne, borne) as i16);
        }
    }

    /// Ce que ses bonus ajoutent au coup d'un état que le tour lit.
    #[inline]
    pub(super) fn bonus_du_tour(&self, t: &StateTrigger, res: &[u8; MAX_RESOURCES]) -> Damage {
        let garde = t.garde.map(|g| &self.gardes.liste[g]);
        let Some(g) = garde.filter(|g| g.passe.is_empty()) else { return Damage::ZERO };
        let fois = if matches!(g.part, Part::Porteur) { i64::from(res[g.etat]) } else { 1 };
        Damage(fois * i64::from(lire(res, g.place)) * g.unite)
    }

    /// Ce que ses bonus ajoutent au coup d'un poison posé aux tours d'avant.
    #[inline]
    pub(super) fn bonus_d_avant(
        &self,
        t: &StateTrigger,
        res: &[u8; MAX_RESOURCES],
        timer: &[u8; MAX_RESOURCES],
    ) -> Damage {
        let garde = t.garde.map(|g| &self.gardes.liste[g]);
        let Some(g) = garde.filter(|g| !g.passe.is_empty()) else { return Damage::ZERO };
        let somme = match g.part {
            Part::Cumul(_) => {
                let restent = ages(self.resources[g.etat].max, res[g.etat], timer[g.etat]);
                g.passe.clone().zip(restent).map(|(p, n)| i64::from(n) * i64::from(lire(timer, p))).sum()
            }
            _ => i64::from(lire(timer, g.passe.start)),
        };
        Damage(somme * g.unite)
    }

    /// Oublie ce que gardait un état parti, ou au dernier tour qui ne frapperait qu'au suivant.
    #[inline(always)]
    pub(super) fn oublier_les_gardes(&self, res: &mut [u8; MAX_RESOURCES], dernier: bool) {
        for g in &self.gardes.liste {
            if res[g.etat] == 0 || (dernier && g.ouvre) {
                ecrire(res, g.place, 0);
            }
        }
    }

    /// Le tour s'est ouvert : les cumuls qui partaient ont frappé leur dernier coup.
    pub(super) fn ouvrir_les_gardes(&self, ouvert: &mut State) {
        self.oublier_les_gardes(&mut ouvert.res, false);
        for g in &self.gardes.liste {
            let partis = match g.part {
                _ if ouvert.res[g.etat] == 0 => g.passe.clone(),
                Part::Cumul(_) => g.passe.start..g.passe.start + 1,
                _ => 0..0,
            };
            partis.for_each(|p| ecrire(&mut ouvert.timer, p, 0));
        }
    }

    /// Ce que ce tour a posé remplace ce que l'état gardait, ou se range parmi ses cumuls.
    pub(super) fn vieillir_les_gardes(&self, avant: &State, issue: &Outcome, apres: &mut State) {
        for g in &self.gardes.liste {
            let (porte, neuf) = (apres.res[g.etat], lire(&issue.res, g.place));
            if g.passe.is_empty() {
                ecrire(&mut apres.res, g.place, if porte > 0 { neuf } else { 0 });
                continue;
            }
            ecrire(&mut apres.res, g.place, 0);
            let restent = ages_ou_rien(g, &self.resources[g.etat], porte, apres.timer[g.etat]);
            let pose = issue.applied & (1 << g.etat) != 0;
            for (k, p) in g.passe.clone().enumerate() {
                let valeur = match g.part {
                    Part::Cumul(_) if restent[k] == 0 => 0,
                    Part::Cumul(_) if p + 1 < g.passe.end => lire(&avant.timer, p + 1),
                    Part::Cumul(_) => neuf,
                    _ if porte == 0 => 0,
                    _ if pose => neuf,
                    _ => lire(&avant.timer, p),
                };
                ecrire(&mut apres.timer, p, valeur);
            }
        }
    }

    /// Les états que laisse `a` gardent-ils au moins autant que ceux de `b` ? Ce que les tours
    /// d'avant ont posé ne se lit pas ici : il ne se compare qu'à lui-même.
    pub(super) fn gardent_autant(&self, a: &Outcome, b: &Outcome) -> bool {
        self.gardes.liste.iter().all(|g| {
            let porte = b.res[g.etat];
            let autant = || lire(&a.res, g.place) >= lire(&b.res, g.place);
            let pose = |o: &Outcome| o.applied & (1 << g.etat) != 0;
            match g.part {
                _ if porte == 0 => true,
                // Les cumuls d'avant sont les mêmes des deux côtés, tant qu'aucun neuf ne les chasse.
                Part::Cumul(rang) => {
                    let neufs = b.frais.de(rang);
                    let d_avant = |o: &Outcome| o.res[g.etat] - o.frais.de(rang);
                    (neufs == 0 || autant()) && (porte == neufs || d_avant(a) >= d_avant(b))
                }
                _ if g.passe.is_empty() || pose(b) => autant(),
                _ => !pose(a),
            }
        })
    }

    /// Ce que gardent les états, du cumul qui reste le plus à celui qui part le premier. Le
    /// groupe l'oublie.
    pub(super) fn situer_les_gardes(&self, etat: &State, groupe: &mut State) -> [i16; RANGS] {
        let mut valeurs = [VIDE; RANGS];
        for g in &self.gardes.liste {
            ecrire(&mut groupe.res, g.place, 0);
            g.passe.clone().for_each(|p| ecrire(&mut groupe.timer, p, 0));
            let porte = etat.res[g.etat];
            if porte == 0 {
                continue;
            }
            let restent = ages_ou_rien(g, &self.resources[g.etat], porte, etat.timer[g.etat]);
            let mut rang = g.rang;
            match g.part {
                Part::Cumul(_) => {
                    for (k, p) in g.passe.clone().enumerate().rev() {
                        let suivant = rang + usize::from(restent[k]);
                        valeurs[rang..suivant].fill(lire(&etat.timer, p));
                        rang = suivant;
                    }
                }
                _ if g.passe.is_empty() => valeurs[rang] = lire(&etat.res, g.place),
                _ => valeurs[rang] = lire(&etat.timer, g.passe.start),
            }
        }
        valeurs
    }

    /// L'inverse de [`Self::situer_les_gardes`]. Des cumuls qui partent ensemble gardent tous
    /// autant que le mieux loti d'entre eux.
    pub(super) fn remettre_les_gardes(&self, valeurs: &[i16; RANGS], etat: &mut State) {
        for g in &self.gardes.liste {
            let porte = etat.res[g.etat];
            if porte == 0 {
                continue;
            }
            let plein = |rangs: Range<usize>| valeurs[rangs].iter().copied().filter(|v| *v != VIDE).max().unwrap_or(0);
            let restent = ages_ou_rien(g, &self.resources[g.etat], porte, etat.timer[g.etat]);
            let mut rang = g.rang;
            match g.part {
                Part::Cumul(_) => {
                    for (k, p) in g.passe.clone().enumerate().rev() {
                        let suivant = rang + usize::from(restent[k]);
                        ecrire(&mut etat.timer, p, plein(rang..suivant));
                        rang = suivant;
                    }
                }
                _ if g.passe.is_empty() => ecrire(&mut etat.res, g.place, plein(rang..rang + 1)),
                _ => ecrire(&mut etat.timer, g.passe.start, plein(rang..rang + 1)),
            }
        }
    }
}

/// Les cumuls de cet état par tours qui leur restent, s'il en a qui ont chacun leur durée.
fn ages_ou_rien(g: &Garde, etat: &Resource, porte: u8, minuteur: u8) -> Ages {
    match g.part {
        Part::Cumul(_) => ages(etat.max, porte, minuteur),
        _ => Ages::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coups_d_etat::CLASSES;
    use crate::vagues::tests::{moteur, regles, sommet};
    use serde_json::Value;

    /// Un état posé sur l'ennemi garde les bonus du lanceur, pas les faiblesses de sa cible ; un
    /// état du lanceur ne garde rien.
    #[test]
    fn seul_un_etat_de_l_ennemi_garde_des_bonus() {
        let deck = ["feu_noir", "piliers_de_la_terre", "feu_sacre", "cite_engloutie", "royaume_des_ombres"];
        let moteur = moteur(&regles("bellaphone"), &deck, true);
        let garde = |etat: &str| -> Option<Vec<&str>> {
            let t = moteur.state_triggers.iter().find(|t| moteur.resources[t.state].label == etat).unwrap();
            t.bonus.as_ref().map(|b| b.iter().map(|&r| moteur.resources[r].label.as_str()).collect())
        };
        assert_eq!(garde("piliers"), None);
        let gardes = garde("feu_noir").unwrap();
        assert!(["feu_sacre_puissance", "bellaura_turquoise"].iter().all(|b| gardes.contains(b)), "{gardes:?}");
        assert!(moteur.resources.iter().any(|r| r.label == "bellaura_ebene") && !gardes.contains(&"bellaura_ebene"));
    }

    /// Une fin de tour n'en vaut une autre que si ses poisons gardent autant : ceux qu'elle a
    /// posés, et ceux d'avant tant qu'elle ne les remplace ni ne les chasse.
    #[test]
    fn une_fin_de_tour_se_compare_par_ce_que_gardent_ses_poisons() {
        // Le total porté, dont les neufs, et ce qu'ils gardent.
        type Fin = (u8, u8, i16);
        let cas: [(&str, &[&str], Fin, Fin, bool); 9] = [
            ("ouginak", &["battue", "vertebre"], (2, 1, 5), (2, 1, 3), true),
            ("ouginak", &["battue", "vertebre"], (2, 1, 3), (2, 1, 5), false),
            ("ouginak", &["battue", "vertebre"], (2, 1, 0), (1, 0, 0), true),
            ("ouginak", &["battue", "vertebre"], (2, 2, 9), (2, 1, 9), false),
            ("ouginak", &["battue", "vertebre"], (2, 2, 9), (1, 1, 9), true),
            ("cra", &["fleche_harcelante", "tirs_puissants"], (1, 1, 5), (1, 1, 3), true),
            ("cra", &["fleche_harcelante", "tirs_puissants"], (1, 1, 3), (1, 1, 5), false),
            ("cra", &["fleche_harcelante", "tirs_puissants"], (1, 1, 9), (1, 0, 0), false),
            ("cra", &["fleche_harcelante", "tirs_puissants"], (1, 1, -9), (0, 0, 0), true),
        ];
        for (classe, deck, a, b, attendu) in cas {
            let moteur = moteur(&regles(classe), deck, true);
            let [g] = &moteur.gardes.liste[..] else { panic!("{classe} : {:?}", moteur.gardes.liste) };
            let fin = |(total, neufs, garde): Fin| {
                let mut fin = moteur.issue(&moteur.start_node(&moteur.initial_state()));
                fin.res[g.etat] = total;
                fin.applied |= Masque::from(neufs > 0) << g.etat;
                if let Part::Cumul(rang) = g.part {
                    fin.frais.poser(rang, neufs);
                }
                ecrire(&mut fin.res, g.place, garde);
                fin
            };
            assert_eq!(moteur.state_dominates(&fin(a), &fin(b)), attendu, "{classe}, {a:?} contre {b:?}");
        }
    }

    /// Réunis, deux états gardent à chaque ouverture au moins autant que chacun.
    #[test]
    fn le_sommet_garde_autant_que_chacun() {
        let moteur = moteur(&regles("bellaphone"), &["feu_noir", "feu_sacre"], true);
        let [g] = &moteur.gardes.liste[..] else { panic!("{:?}", moteur.gardes.liste) };
        let max = moteur.resources[g.etat].max;
        // Ceux qui partent, ceux qui restent un tour, et ce qu'ils gardent.
        let etat = |(partent, restent, gardent): (u8, u8, [i16; 2])| {
            let mut etat = moteur.initial_state();
            etat.res[g.etat] = partent + restent;
            etat.timer[g.etat] = minuteur(max, &[partent, restent, 0, 0]);
            etat.expiring |= Masque::from(partent > 0) << g.etat;
            g.passe.clone().zip(gardent).for_each(|(p, v)| ecrire(&mut etat.timer, p, v));
            etat
        };
        let coups = |etat: &State| {
            let restent = ages(max, etat.res[g.etat], etat.timer[g.etat]);
            let valeur = |k: usize| i64::from(restent[k]) * i64::from(lire(&etat.timer, g.passe.start + k));
            [valeur(0) + valeur(1), valeur(1)]
        };
        let (a, b) = (etat((0, 2, [0, 10])), etat((3, 1, [5, 30])));
        let reunis = coups(&sommet(&moteur, &[a, b]));
        for etat in [a, b] {
            assert!(reunis.iter().zip(coups(&etat)).all(|(s, c)| *s >= c), "{reunis:?} pour {:?}", coups(&etat));
            assert_eq!(sommet(&moteur, &[etat]), etat, "seul, chacun se retrouve");
        }
    }

    /// Les compteurs que gagne un effet, où qu'il soit écrit.
    fn gagnes(v: &Value, vus: &mut Vec<String>) {
        if v["effect"] == "gain" {
            vus.extend(v["resource"].as_str().map(String::from));
        }
        let dedans: Vec<&Value> = match v {
            Value::Array(l) => l.iter().collect(),
            Value::Object(o) => o.values().collect(),
            _ => Vec::new(),
        };
        dedans.into_iter().for_each(|v| gagnes(v, vus));
    }

    /// Seuls un lancer et un piège posent un état qui garde des bonus. Ses cumuls ne frappent
    /// qu'au début du tour, et celui que plusieurs ennemis portent part au tour suivant. Aucun
    /// compteur ne mêle un bonus du lanceur à une faiblesse de sa cible.
    #[test]
    fn la_donnee_tient_ce_que_la_garde_suppose() {
        let (mut fautes, mut vus) = (Vec::new(), 0);
        for (classe, _) in CLASSES {
            let racine = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/rulesets");
            let rs = Ruleset::load(format!("{racine}/{classe}.yaml")).unwrap_or_else(|e| panic!("{e}"));
            let mut d_un_compteur = Vec::new();
            gagnes(&serde_json::to_value(&rs.resources).unwrap(), &mut d_un_compteur);
            for r in &rs.resources {
                let de_la_cible = |m: &DamageModifier| {
                    matches!(m, DamageModifier::FinalMultiplier { finaux: false, .. } | DamageModifier::CriticalResistance { .. })
                };
                let bonus: Vec<bool> = r.modifies_damage.iter().chain(r.paliers.iter().flatten()).map(de_la_cible).collect();
                if r.scope != Scope::Target {
                    if bonus.iter().any(|b| *b != bonus[0]) {
                        fautes.push(format!("{classe}, {} mêle les deux", r.id));
                    }
                    continue;
                }
                let mut frappes = r.while_present.iter().filter(|w| !w.lines.is_empty()).peekable();
                if frappes.peek().is_none() {
                    continue;
                }
                vus += 1;
                let duree = r.duration.as_ref().unwrap();
                let par_cumul = duree.refresh == Refresh::PerStack;
                let d_ouverture = |w: &dofus_ruleset::StateEffect| {
                    let repetees = w.lines.iter().all(|l| l.repeats_per.contains(&r.id));
                    matches!(w.trigger, StateTriggerDef::TurnStart) && repetees
                };
                if par_cumul && !frappes.all(d_ouverture) {
                    fautes.push(format!("{classe}, {} : un cumul frappe autrement", r.id));
                }
                if r.capped_by_targets && duree.turns > 0 {
                    fautes.push(format!("{classe}, {} dure au-delà d'un tour", r.id));
                }
                if d_un_compteur.contains(&r.id) {
                    fautes.push(format!("{classe}, {} ne vient pas d'un sort", r.id));
                }
            }
        }
        assert!(fautes.is_empty(), "{}", fautes.join("\n"));
        assert!(vus >= 35, "{vus} états seulement");
    }
}
