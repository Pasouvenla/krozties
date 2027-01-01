// Ce qu'un calcul joue : la classe, les sorts et les réglages de la Rotation pour un build, et
// la requête qui les réunit. La Rotation et le combat partent d'ici.

import { cochesParDefaut, pourLaLignee, sortsDuBuild } from './deck.js';
import { ligneeCourante, niveauDeLigneeCourant } from './personnages.js';
import { actif as placementActif, pourLaRequete as placementPourLaRequete } from './placement-rotation.js';
import { reglagesRotation } from './reglages-rotation.js';
import { versMoteur } from './resistances.js';

const ROUBLARD = 13;

/// Prépare un build pour le calcul, celui de l'application sauf mention contraire : sa classe,
/// son arme, ses sorts, les réglages de la Rotation remis à sa classe, et `requete(extra)`.
export function preparer(etat, { build, resolu } = etat) {
  const classe = ((etat.classes && etat.classes.classes) || []).find((c) => c.id === (resolu && resolu.class));
  /// L'arme du build, un sort de plus au deck, avec l'icône de l'objet.
  const arme = (resolu && resolu.arme) || null;
  /// Les sorts que des objets du build ajoutent à la barre, avec l'icône de leur objet.
  const sortsDObjets = (resolu && resolu.sorts_d_objets) || [];
  /// Les sorts du build, avec ce que ses objets de classe leur changent : leur coût en PA
  /// d'abord, que le deck affiche et classe.
  const sorts = pourLaLignee(sortsDuBuild(classe, resolu), ligneeCourante(etat), niveauDeLigneeCourant(etat));

  const reglages = reglagesRotation(etat);
  // Le deck est celui d'une classe : un build d'une autre classe repart de ses défauts.
  if (reglages.classe !== (classe && classe.id)) {
    reglages.classe = classe && classe.id;
    reglages.coches = null;
    reglages.barre = null;
    reglages.mur = null;
  }
  /// Les réglages que la classe fait déclarer, découverts dans ses règles : la vie restante du
  /// Sacrieur, la poussée du Steamer, le glyphe-aura du Féca. Chacun part de son défaut, et
  /// garde ce que le joueur y a mis.
  const declares = pourLaLignee((classe && classe.etats_declares) || [], ligneeCourante(etat));
  if (!reglages.etats) reglages.etats = {};
  for (const d of declares) {
    if (!(d.id in reglages.etats)) reglages.etats[d.id] = Number(d.defaut) || 0;
    if (d.choix && !d.choix.includes(reglages.etats[d.id])) reglages.etats[d.id] = 0;
  }
  if (!reglages.coches) reglages.coches = cochesParDefaut(sorts, resolu);

  /// Le mur de bombes que Plombage redéclenche, pour le Roublard : celui que le joueur règle
  /// dans la Rotation, sinon le premier élément dont KrozBoom a posé deux bombes, sinon deux
  /// Explobombes tout juste posées.
  const estRoublard = Boolean(classe && classe.id === ROUBLARD);
  const murDeKrozBoom = () => {
    const bombes = (etat.boom && etat.boom.bombes) || [];
    const paire = bombes.find((b) => bombes.filter((a) => a.element === b.element).length >= 2);
    if (!paire) return { element: 'feu', combos: [1, 1] };
    return {
      element: paire.element,
      combos: bombes.filter((b) => b.element === paire.element).slice(0, 3).map((b) => b.combo),
    };
  };
  const mur = () => reglages.mur || murDeKrozBoom();

  const requete = (extra) => ({
    ...build,
    // L'arme ou le sort d'objet d'un build précédent de la même classe ne
    // part pas : ce build-ci ne les porte peut-être pas.
    // Un sort hors de la liste, l'ultime d'une autre lignée, ne part pas.
    deck: [...reglages.coches].filter((id) => (id !== 'arme' || arme)
      && (!id.startsWith('sort_d_objet_') || sortsDObjets.some((s) => s.id === id))
      && sorts.some((s) => s.id === id)),
    horizon: reglages.horizon,
    pm_depenses: reglages.pmDepenses,
    maitrise_d_arme: reglages.maitrise ?? 300,
    position: reglages.position || 'libre',
    poussees_bloquees: Boolean(reglages.pousseesBloquees),
    targets: placementActif(etat) ? Math.max(1, etat.placement.ennemis.length) : reglages.cibles,
    etalement: reglages.etalement,
    exhaustif: reglages.exhaustif,
    invocations_de_classe: reglages.invocationsDeClasse !== false,
    invocations_communes: Boolean(reglages.invocationsCommunes),
    etats_declares: Object.fromEntries(declares.map((d) => [d.id, reglages.etats[d.id]])),
    lignee: ligneeCourante(etat),
    lignee_niveau: niveauDeLigneeCourant(etat),
    bonus_ecartes: etat.bonusEcartes || [],
    bonus_inclus: etat.bonusInclus || [],
    ...(estRoublard ? { mur_de_bombes: mur() } : {}),
    ...(placementActif(etat) ? { placement: placementPourLaRequete(etat) } : {}),
    ...versMoteur(reglages.resistances, Boolean(arme)),
    ...extra,
  });

  return { classe, arme, sorts, reglages, declares, estRoublard, mur, requete };
}
