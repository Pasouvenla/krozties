// Le pont vers le moteur. La même interface tourne dans l'application de
// bureau, où elle parle à Tauri par `invoke`, et dans un navigateur en
// développement, où elle parle au serveur HTTP du CLI : seul le transport
// change.

const DANS_TAURI = typeof window !== 'undefined'
  && window.__TAURI__ && window.__TAURI__.core;

/// La table des équivalences : un nom d'appel, une commande Tauri, une route
/// HTTP. Écrite une fois ici plutôt qu'à chaque appel.
const ROUTES = {
  classes: { commande: 'classes', chemin: '/api/classes', methode: 'GET' },
  resoudre: { commande: 'resoudre_build', chemin: '/api/resolve', argument: 'build' },
  rotation: { commande: 'rotation', chemin: '/api/solve', argument: 'requete' },
  avancement: { commande: 'avancement', chemin: '/api/progress', methode: 'GET' },
  annuler: { commande: 'annuler', chemin: '/api/cancel' },
  zones: { commande: 'zones', chemin: '/api/zone', argument: 'requete' },
  reseau: { commande: 'reseau_de_pieges', chemin: '/api/reseau', argument: 'requete' },
  portails: { commande: 'portails_eliotrope', chemin: '/api/portails', argument: 'requete' },
  bombes: { commande: 'bombes_du_roublard', chemin: '/api/bombes', argument: 'requete' },
  invocations: { commande: 'invocations_du_build', chemin: '/api/invocations', argument: 'build' },
  conseil: { commande: 'conseil_par_tour', chemin: '/api/conseil', argument: 'demande' },
  reprise: { commande: 'reprise_du_combat', chemin: '/api/reprise', argument: 'demande' },
  combat: { commande: 'combat_joue', chemin: '/api/combat', argument: 'demande' },
  suite: { commande: 'suite_du_combat', chemin: '/api/suite', argument: 'demande' },
  cartes: { commande: 'cartes_de_boss', chemin: '/api/cartes', methode: 'GET' },
  beta: { commande: 'beta_en_cours', chemin: '/api/beta', methode: 'GET' },
  /// Toute l'application passe à la donnée de la bêta (`{ beta: true }`), ou en
  /// revient.
  donnee: { commande: 'regler_la_donnee', chemin: '/api/donnee' },
  manquantes: { commande: 'donnees_manquantes', chemin: '/api/manquantes', methode: 'GET' },
  vue: { commande: 'ligne_de_vue', chemin: '/api/vue', argument: 'requete' },
  /// Bureau seulement : elle lit un équipement par une vue invisible sur la page de
  /// DofusBook, seule origine que leur API accepte. Le serveur du CLI la refuse
  /// clairement.
  importer: { commande: 'importer_equipement', bureau_seulement: "cette lecture n'est possible que dans "
    + "l'application de bureau : un navigateur ne peut pas interroger DofusBook depuis une autre origine." },
  /// Bureau seulement : la version installée, et la page des versions ouverte
  /// dans le navigateur du système.
  version: { commande: 'version_de_l_application', bureau_seulement: "seule l'application de bureau a une version installée." },
  versions: { commande: 'ouvrir_les_versions', bureau_seulement: "seule l'application de bureau ouvre la page des versions." },
  /// Bureau seulement : le formulaire d'issue rempli par la page Retours, dans
  /// le navigateur du système. Un navigateur l'ouvre lui-même.
  retour: { commande: 'ouvrir_un_retour', bureau_seulement: "seule l'application de bureau passe par cette commande." },
  /// Bureau seulement : la liste des personnages, dans le fichier que le joueur
  /// choisit. Un navigateur la télécharge lui-même.
  exporter: { commande: 'exporter_les_personnages', bureau_seulement: "seule l'application de bureau passe par cette commande." },
  /// Bureau seulement : la mise à jour de l'application, cherchée, installée,
  /// suivie, puis le redémarrage sur la nouvelle version.
  majChercher: { commande: 'chercher_la_mise_a_jour', bureau_seulement: "seule l'application de bureau se met à jour." },
  majInstaller: { commande: 'installer_la_mise_a_jour', bureau_seulement: "seule l'application de bureau se met à jour." },
  majAvancement: { commande: 'avancement_de_la_mise_a_jour', bureau_seulement: "seule l'application de bureau se met à jour." },
  redemarrer: { commande: 'redemarrer_l_application', bureau_seulement: "seule l'application de bureau redémarre." },
  /// Bureau seulement : le compagnon de combat, sa fenêtre par-dessus le jeu, que
  /// l'on ferme, déplace et ajuste à ce qu'elle montre. Un navigateur l'ouvre
  /// dans une fenêtre à lui.
  compagnon: { commande: 'ouvrir_le_compagnon', bureau_seulement: "seule l'application de bureau ouvre le compagnon par-dessus le jeu." },
  compagnonFermer: { commande: 'fermer_le_compagnon', bureau_seulement: "seule l'application de bureau ferme le compagnon." },
  compagnonDeplacer: { commande: 'deplacer_le_compagnon', bureau_seulement: "seule l'application de bureau déplace le compagnon." },
  compagnonAjuster: { commande: 'ajuster_le_compagnon', bureau_seulement: "seule l'application de bureau ajuste le compagnon." },
  /// Bureau seulement : la lecture du combat, allumée ou coupée depuis le
  /// compagnon (`{ actif }`) ; où elle en est lui parvient ensuite.
  lecture: { commande: 'lire_le_combat', bureau_seulement: "seule l'application de bureau lit le combat." },
  /// Bureau seulement : une rotation partagée, enregistrée dans le fichier que le
  /// joueur choisit, et celle qu'un fichier ouvert ou déposé apporte. Un
  /// navigateur télécharge le fichier, et le reçoit par la page.
  enregistrerRotation: { commande: 'enregistrer_une_rotation', bureau_seulement: "seule l'application de bureau passe par cette commande." },
  rotationRecue: { commande: 'rotation_recue', bureau_seulement: "seule l'application de bureau garde une rotation reçue." },
  compagnonTouches: { commande: 'regler_les_touches_du_compagnon', bureau_seulement: "seule l'application de bureau prend des raccourcis globaux." },
};

export async function appeler(nom, charge) {
  const route = ROUTES[nom];
  if (!route) throw new Error(`appel inconnu : ${nom}`);

  if (route.bureau_seulement && !DANS_TAURI) throw new Error(route.bureau_seulement);

  if (DANS_TAURI) {
    // Le moteur rend du JSON déjà sérialisé, le même des deux côtés. Sans nom
    // d'argument déclaré, la charge est la liste des arguments.
    const args = route.argument ? { [route.argument]: charge } : (charge || {});
    // Tauri rejette avec une chaîne nue, pas avec une erreur : le texte se lit sous
    // les deux formes.
    let texte;
    try {
      texte = await window.__TAURI__.core.invoke(route.commande, args);
    } catch (e) {
      throw e instanceof Error ? e : new Error(String(e));
    }
    return JSON.parse(texte);
  }

  const options = route.methode === 'GET'
    ? {}
    : { method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(charge) };
  const r = await fetch(route.chemin, options);
  const texte = await r.text();
  if (!r.ok) {
    let message = texte;
    try { message = JSON.parse(texte).error || texte; } catch (e) { /* texte brut */ }
    throw new Error(message);
  }
  return JSON.parse(texte);
}

export const hote = DANS_TAURI ? 'bureau' : 'navigateur';
