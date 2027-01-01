// La page de test de l'interface : chaque outil et chaque onglet de KrozTools
// s'affichent, et le générateur de KrozTrap va jusqu'au bout.
//
// Chargée par `crates/cli/tests/interface.rs` dans Chrome sans fenêtre, à côté
// de `app.js`. Elle n'écrit que dans la page : le test relit le résultat dans
// le document que Chrome rend.

const erreurs = [];
addEventListener('error', (e) => erreurs.push(`${e.message} (${e.filename}:${e.lineno})`));
addEventListener('unhandledrejection', (e) => {
  erreurs.push(`promesse rejetée : ${(e.reason && e.reason.message) || e.reason}`);
});

const pause = (ms) => new Promise((r) => setTimeout(r, ms));
const texte = (sel) => {
  const e = document.querySelector(sel);
  return e ? e.innerText.replace(/\s+/g, ' ').trim() : null;
};
// Le temps de la page est virtuel et ne s'arrête que pour une requête au serveur.
// Un aller-retour à chaque pas laisse le temps réel à ce qui n'en est pas une,
// comme la lecture d'un fichier déposé.
async function attendre(condition, max) {
  for (let t = 0; t < max; t += 100) {
    if (condition()) return true;
    await pause(100);
    await fetch('/fumee.js', { cache: 'no-store' });
  }
  return false;
}

// La barre de sorts de la Rotation : ses places, et un deck choisi dans sa fenêtre, un clic par
// sort.
const places = () => [...document.querySelectorAll('#barreSorts .place')].map((p) => p.dataset.id || null);
const fenetreDesSorts = (sel) => document.querySelector(`.fenetre-sorts ${sel}`);
function basculer(...sorts) {
  document.getElementById('choisirSorts').click();
  sorts.forEach((id) => fenetreDesSorts(`.choix-sort[data-id="${id}"]`).click());
  fenetreDesSorts('[data-fait=fermer]').click();
}
function choisir(sorts) {
  document.getElementById('viderSorts').click();
  basculer(...sorts);
}
const place = (i) => document.querySelector(`#barreSorts [data-place="${i}"]`);
// Ouvre le menu d'une place, y choisit la ligne qui commence par `debut`, et les rend toutes.
function auMenu(i, debut) {
  place(i).click();
  const choix = [...document.querySelectorAll('.menu-sort [role=menuitem]')];
  choix.find((b) => b.textContent.startsWith(debut)).click();
  return choix.map((b) => b.textContent);
}

const resultat = { outils: {}, onglets: {}, reseau: {}, portail: {}, carte: {}, erreurs };
try {
  const app = await import('/app.js');
  const { appeler } = await import('/pont.js');

  // La mini fenêtre de mise à jour : la comparaison des numéros, puis son texte.
  const maj = await import('/commun/mise-a-jour.js');
  resultat.majComparee = [['0.10.0', '0.9.9'], ['0.1.0', '0.1.0'], ['1.0', '0.12.3'], ['0.1.0', '0.2.0']]
    .map(([a, b]) => maj.plusRecente(a, b));
  const fenetre = maj.afficher('0.2.0', '0.1.0');
  resultat.majTexte = fenetre.innerText.replace(/\s+/g, ' ').trim();
  fenetre.remove();

  // La mise à jour dans l'application : « Mettre à jour », puis la nouvelle
  // version prête avec le choix du redémarrage, ou l'échec et ses deux sorties.
  const lireFenetre = (f) => f.innerText.replace(/\s+/g, ' ').trim();
  // Chaque bouton tient sur une ligne, sans sortir de la fenêtre.
  const surUneLigne = (f) => [...f.querySelectorAll('.actions button')].every((b) => {
    const r = document.createRange();
    r.selectNodeContents(b);
    return r.getClientRects().length === 1 && b.getBoundingClientRect().right <= f.getBoundingClientRect().right;
  });
  const fenAuto = maj.afficher('0.10.0', '0.9.0', true);
  resultat.majAuto = { annonce: lireFenetre(fenAuto) };
  const uneLigne = { annonce: surUneLigne(fenAuto) };
  maj.pret(fenAuto, '0.10.0', true);
  resultat.majAuto.pret = lireFenetre(fenAuto);
  uneLigne.pret = surUneLigne(fenAuto);
  maj.pret(fenAuto, '0.10.0', false);
  resultat.majAuto.pretWindows = lireFenetre(fenAuto);
  maj.echec(fenAuto, '0.10.0', "le téléchargement s'est interrompu");
  resultat.majAuto.echec = lireFenetre(fenAuto);
  uneLigne.echec = surUneLigne(fenAuto);
  resultat.majAuto.uneLigne = uneLigne;
  fenAuto.remove();

  // La vérification part à chaque ouverture, et sans réseau le numéro déjà
  // lu reste. GitHub est simulé ; la version installée, que seule
  // l'application de bureau connaît, arrête ensuite chaque passage, ce qui ne
  // change rien à ce qu'il a retenu.
  const CLE_MAJ = 'krozties.mise-a-jour';
  const vraiFetch = window.fetch;
  const demandes = [];
  let horsLigne = false;
  localStorage.removeItem(CLE_MAJ);
  window.fetch = async (url, options) => {
    if (!String(url).includes('api.github.com')) return vraiFetch(url, options);
    if (horsLigne) throw new TypeError('hors ligne');
    demandes.push(String(url));
    return new Response(JSON.stringify({ tag_name: 'v9.9.9' }), { status: 200 });
  };
  try {
    await maj.verifier().catch(() => {});
    await maj.verifier().catch(() => {});
    horsLigne = true;
    await maj.verifier().catch(() => {});
    resultat.majVerifiee = {
      demandes: demandes.length,
      derniere: JSON.parse(localStorage.getItem(CLE_MAJ) || '{}').derniere ?? null,
    };
  } finally {
    window.fetch = vraiFetch;
    localStorage.removeItem(CLE_MAJ);
  }

  // Le message pour Discord : les tours identiques qui se suivent réunis, la
  // répartition et les liens, masqués.
  const discord = await import('/commun/discord.js');
  resultat.discord = discord.rotation({
    r: {
      total: 900,
      per_turn: 300,
      steady: { per_turn: 310 },
      turns: [
        { damage: 300, casts: [{ name: 'Arnaque' }, { name: 'Arnaque' }, { name: 'Épidémie' }] },
        { damage: 300, casts: [{ name: 'Arnaque' }, { name: 'Arnaque' }, { name: 'Épidémie' }] },
        { damage: 300, casts: [{ name: 'Injection Toxique' }] },
      ],
      repartition: [{ id: 'a', name: 'Arnaque', share: 0.6, damage: 540 }, { id: 'e', name: 'Épidémie', share: 0.4, damage: 360 }],
    },
    demande: { horizon: 3, targets: 1, position: 'distance', resistance_percent: [20, 20, 20, 20, 20] },
    build: 'Sram 200 · Agilité',
    version: '0.8.0',
    lien: 'https://d-bk.net/fr/d/XXXX',
    partage: 'https://pasouvenla.github.io/krozties/r/#AQID',
  }).split('\n');
  // Trop long pour Discord : le tableau se coupe, les liens restent.
  const long = discord.rotation({
    r: {
      total: 9000,
      per_turn: 300,
      turns: [...Array(30).keys()].map((i) => ({
        damage: 300 + i, casts: [{ name: `Sort au nom assez long ${i}` }, { name: `Autre sort ${i}` }],
      })),
    },
    demande: { horizon: 30 },
    build: 'Sram 200',
    lien: 'https://d-bk.net/fr/d/XXXX',
    partage: `https://pasouvenla.github.io/krozties/r/#${'A'.repeat(400)}`,
  });
  const lignesLongues = long.split('\n');
  resultat.discordLong = {
    tient: long.length <= 2000,
    coupe: lignesLongues.includes('…'),
    pied: lignesLongues[lignesLongues.length - 1].startsWith('-# [Ouvrir dans Krozties](<https://pasouvenla.github.io/'),
  };

  // Les notes de mise à jour : les versions à présenter après une mise à jour,
  // la fenêtre, puis la page, une ligne par version, la plus récente ouverte,
  // sans la documentation.
  const nouveautes = await import('/commun/nouveautes.js');
  const versionsLues = await nouveautes.charger();
  const fenNotes = nouveautes.fenetre(versionsLues.slice(0, 2), { fermer: () => {}, toutes: () => {} });
  resultat.nouveautes = {
    depuis040: nouveautes.entre(versionsLues, '0.4.0', '0.5.0').map((v) => v.version),
    aJour: nouveautes.entre(versionsLues, '0.5.0', '0.5.0').length,
    fenetre: fenNotes.innerText.startsWith(`Mise à jour ${versionsLues[0].version}`),
    boutons: [...fenNotes.querySelectorAll('button')].map((b) => b.textContent),
  };
  fenNotes.remove();
  await app.afficher('notes');
  const lignesDeVersion = document.querySelectorAll('#contenu details.version');
  resultat.nouveautes.page = {
    uneParVersion: versionsLues.length > 10 && lignesDeVersion.length === versionsLues.length,
    premiereOuverte: lignesDeVersion[0].open && !lignesDeVersion[1].open,
    premiere: texte('#contenu details.version summary b') === `Mise à jour ${versionsLues[0].version}`,
    sansDocumentation: !document.getElementById('contenu').innerText.includes('README'),
  };

  // Un Sram de niveau 200, comme les tests du moteur : la Rotation exige un
  // équipement pour s'ouvrir.
  const build = {
    class: 4,
    level: 200,
    invested: { agility: 300, strength: 300, intelligence: 200, chance: 200 },
  };
  app.etat.build = build;
  app.etat.resolu = await appeler('resoudre', build);
  app.majIdentite();

  // Les données manquantes : la classe du personnage en tête, un point déplié
  // en formulaire, l'envoi vide refusé, puis l'adresse du formulaire GitHub.
  await app.afficher('manquantes');
  await attendre(() => document.querySelector('#contenu [data-onglet]'), 5000);
  const ouvertes = [];
  const vraiOpen = window.open;
  window.open = (u) => { ouvertes.push(u); return null; };
  try {
    // Le Sram n'a plus rien à relever : la page le dit. On passe au Crâ.
    const votreClasse = texte('#contenu .manquantes > p.aide');
    document.querySelector('#contenu [data-onglet="classe-9"]').click();
    const carte = [...document.querySelectorAll('#contenu .carte-manquante')]
      .find((c) => c.querySelector('.dm-sort-nom').innerText.trim() === 'Flèches Amoureuses');
    const point = carte.querySelector('.point-manquant');
    point.querySelector('[data-repondre]').click();
    const formulaire = !point.querySelector('.formulaire-point').hidden;
    point.querySelector('[data-envoyer]').click();
    await pause(50);
    const refus = point.querySelector('[id^=etat-]').innerText.trim();
    point.querySelector('[id^=vu-]').value = '10 % de dommages en plus';
    point.querySelector('[data-envoyer]').click();
    await pause(50);
    const adresse = new URL(ouvertes[0]);
    resultat.manquantes = {
      votreClasse,
      onglet: texte('#contenu [data-onglet][aria-pressed=true]').split(' ')[0],
      formulaire,
      refus,
      adresse: Object.fromEntries(['template', 'classe', 'sort', 'observation', 'reference']
        .map((k) => [k, adresse.searchParams.get(k)])),
    };
  } finally {
    window.open = vraiOpen;
  }

  for (const outil of ['equipement', 'rotation', 'beta', 'kroztools']) {
    await app.afficher(outil);
    await pause(300);
    resultat.outils[outil] = {
      titre: texte('#contenu h2'),
      sous: texte('#contenu .sous'),
      elements: document.querySelectorAll('#contenu *').length,
    };
  }

  // Chaque onglet de KrozTools qui s'ouvre, par un clic comme le joueur.
  for (const onglet of ['zone', 'trap', 'boom', 'portal', 'vue', 'combat']) {
    document.getElementById(`onglet-${onglet}`).click();
    await pause(600);
    resultat.onglets[onglet] = {
      choisi: document.getElementById(`onglet-${onglet}`).getAttribute('aria-selected'),
      elements: document.querySelectorAll('#panneauKroz *').length,
    };
  }
  // L'aperçu de pose suit le curseur dans chaque outil à damier : survolée,
  // une case montre ce qu'un clic y poserait.
  resultat.apercus = {};
  for (const onglet of ['zone', 'trap', 'boom', 'portal', 'vue']) {
    document.getElementById(`onglet-${onglet}`).click();
    await pause(600);
    const cases = document.querySelectorAll('#panneauKroz polygon.case');
    cases[Math.floor(cases.length / 3)].dispatchEvent(new MouseEvent('mouseenter'));
    const couche = document.querySelector('#panneauKroz g.apercu-pose');
    resultat.apercus[onglet] = Boolean(couche && couche.innerHTML);
  }

  // KrozPortal s'ouvre sur son exemple : deux portails à huit cases d'écart.
  // La classe du lanceur s'y choisit, pour les sorts d'un allié.
  document.getElementById('onglet-portal').click();
  await pause(600);
  resultat.portail.bonus = texte('#bonusPortail dd');
  resultat.portail.classes = document.querySelectorAll('#classePortail option').length;

  // KrozBoom s'ouvre sur son exemple : deux Explobombes, combos III et II,
  // un mur entre elles et un ennemi dedans.
  document.getElementById('onglet-boom').click();
  await pause(1500);
  const ligneBoom = document.querySelector('#detailBoom tbody tr');
  resultat.boom = {
    explosion: ligneBoom && ligneBoom.children[1].textContent,
    mur: ligneBoom && ligneBoom.children[2].textContent,
    murs: document.querySelectorAll('#plateauBoom .mur-bombe').length,
  };
  // Deux Plombages sur une bombe : le mur repart deux fois, ses bombes
  // montées d'un cran (IV et III).
  document.querySelector('input[name=plombageBoom][value="2"]').click();
  await pause(800);
  const ligneBoomPlombage = document.querySelector('#detailBoom tbody tr');
  resultat.boom.plombage = ligneBoomPlombage && ligneBoomPlombage.children[4]
    && ligneBoomPlombage.children[4].textContent;

  // KrozZone chiffre les poisons : le Vent Empoisonné du Sadida frappe deux
  // fois, et la carte le dit sur l'ennemi posé d'office sur la visée.
  document.getElementById('onglet-zone').click();
  await pause(600);
  const classeZone = document.getElementById('classeZone');
  classeZone.value = '10';
  classeZone.dispatchEvent(new Event('change'));
  await pause(600);
  const sortZone = document.getElementById('sortChoisi');
  sortZone.value = 'vent_empoisonne';
  sortZone.dispatchEvent(new Event('change'));
  await pause(1500);
  resultat.poison = {
    etiquettes: [...document.querySelectorAll('#plateauZone text')]
      .map((t) => t.textContent).filter((t) => t.includes('×')),
    quand: texte('#detailZone p.aide'),
  };
  // L'Épidémie part de sa cible : sur une case vide, elle ne prend personne.
  classeZone.value = '4';
  classeZone.dispatchEvent(new Event('change'));
  await pause(600);
  sortZone.value = 'epidemie';
  sortZone.dispatchEvent(new Event('change'));
  document.querySelector('input[name=outilZone][value=visee]').click();
  const viserZone = async (x, y) => {
    document.querySelector(`#plateauZone polygon.case[data-x="${x}"][data-y="${y}"]`)
      .dispatchEvent(new MouseEvent('click', { bubbles: true }));
    await pause(1000);
    return [texte('#etatZone'), texte('#detailZone')];
  };
  resultat.sansCible = { vide: await viserZone(-1, 0), pleine: await viserZone(0, 0) };
  // Un état qui frappe à côté : le plafond du coup ne se dit pas pour lui.
  sortZone.value = 'sournoiserie';
  sortZone.dispatchEvent(new Event('change'));
  resultat.sansCible.sansZone = await viserZone(-1, 0);
  // La Fiole se pose à côté de l'ennemi que son explosion prend.
  classeZone.value = '7';
  classeZone.dispatchEvent(new Event('change'));
  await pause(600);
  sortZone.value = 'mot_alchimique';
  sortZone.dispatchEvent(new Event('change'));
  resultat.sansCible.fiole = await viserZone(-1, 0);
  classeZone.value = '8';
  classeZone.dispatchEvent(new Event('change'));
  await pause(600);
  sortZone.value = 'sentence';
  sortZone.dispatchEvent(new Event('change'));
  resultat.sansCible.sentence = await viserZone(0, 0);

  // Chaque fiche de sort se compose, pour toutes les classes, avec et
  // sans build : une constante disparue y laisserait une erreur sur toute fiche
  // à effet critique. On y vérifie aussi qu'aucune ligne ne commence par une
  // minuscule.
  const { ficheDeSort } = await import('/commun/infobulle.js');
  const fiches = document.createElement('div');
  document.body.appendChild(fiches);
  resultat.fiches = { composees: 0, erreurs: [], minuscules: [] };
  for (const c of app.etat.classes.classes) {
    for (const s of c.spells || []) {
      // Sans build, puis sous et au-dessus du seuil du critique sûr : les
      // trois branches de la phrase des effets critiques.
      for (const opts of [{}, ...[40, 90].map((critique) => (
        { critique, tables: app.etat.resolu.damage_tables, certain: 78 }))]) {
        try {
          fiches.innerHTML = ficheDeSort(s, opts);
          resultat.fiches.composees += 1;
        } catch (e) {
          resultat.fiches.erreurs.push(`${c.label} / ${s.name} : ${e.message}`);
          continue;
        }
        fiches.querySelectorAll('h4, div, p, dt, dd').forEach((el) => {
          const premier = [...el.childNodes].find((n) => (n.textContent || '').trim());
          const t = premier ? premier.textContent.trim() : '';
          if (/^[a-zàâäçéèêëîïôöùûüœ]/.test(t)) resultat.fiches.minuscules.push(`${s.name} : ${t.slice(0, 40)}`);
        });
      }
    }
  }
  // Un sort qui ne frappe qu'avec des cartes en main le dit.
  fiches.innerHTML = ficheDeSort(app.etat.classes.classes.find((c) => c.id === 6).spells.find((s) => s.id === 'bluff'), {});
  resultat.fiches.main = [...fiches.querySelectorAll('dt.pleine')].map((e) => e.textContent);
  fiches.remove();

  // Les objets de classe d'un Crâ : la fiche de l'objet dit ce qu'il change
  // aux sorts, et l'infobulle du sort le montre.
  const cra = await appeler('resoudre', {
    class: 9, level: 200, items: [8636, 0, 0, 0, 8660], invested: { intelligence: 300 },
  });
  const ficheCra = document.createElement('div');
  document.body.appendChild(ficheCra);
  const rangee = (titre) => {
    const dt = [...ficheCra.querySelectorAll('dt')].find((d) => d.textContent === titre);
    return dt && dt.nextElementSibling ? dt.nextElementSibling.innerText.replace(/\s+/g, ' ').trim() : null;
  };
  const sortCra = (id) => app.etat.classes.classes.find((c) => c.id === 9).spells.find((s) => s.id === id);
  const avecCra = { critique: 30, tables: cra.damage_tables, certain: 78, modifs: cra.sorts_modifies };
  ficheCra.innerHTML = ficheDeSort(sortCra('fleche_ralentissante'), avecCra);
  resultat.objetsDeClasse = { equipement: rangee('Équipement') };
  ficheCra.innerHTML = ficheDeSort(sortCra('pluie_de_fleches'), avecCra);
  resultat.objetsDeClasse.critique = rangee('Coup critique');
  resultat.objetsDeClasse.fiche = (cra.stuff.find((e) => e.slot === 'ch') || {}).sorts;
  ficheCra.remove();

  // Une carte de boss choisie dans KrozSight : son sol et ses murs se
  // dessinent, et ce que la case ne voit pas s'ombre.
  document.getElementById('onglet-vue').click();
  await pause(600);
  const choix = document.getElementById('choixPlateauVue');
  choix.value = 'carte:62';
  choix.dispatchEvent(new Event('change'));
  await attendre(() => document.querySelectorAll('#plateauVue g.bloc').length > 0, 5000);
  await pause(300);
  resultat.carte = {
    sol: document.querySelectorAll('#plateauVue polygon.case').length,
    murs: document.querySelectorAll('#plateauVue g.bloc').length,
    ombre: document.querySelectorAll('#plateauVue .case.cachee').length,
    choisie: choix.options[choix.selectedIndex].textContent,
  };
  resultat.onglets.fermes = [...document.querySelectorAll('.onglets [role=tab][disabled]')]
    .map((b) => b.dataset.onglet);
  // L'outil et l'onglet de KrozTools ouverts se retiennent pour le lancement
  // suivant.
  resultat.ouverture = JSON.parse(localStorage.getItem('krozties.ouverture'));

  // Le générateur, à la main : une entrée, quatre PA, une proposition, un
  // tour posé.
  app.etat.reseau = {
    mode: 'main', lanceur: [0, 0], poses: [], entree: [3, 0], obstacles: [], choisi: null,
    chakra: false, allies: [], ennemis: [], pa: 4,
  };
  app.etat.kroztool = 'trap';
  await app.afficher('kroztools');
  await pause(300);
  document.getElementById('proposerTour').click();
  await attendre(() => !document.getElementById('propositionReseau').hidden, 60000);
  resultat.reseau.proposition = texte('#propositionReseau');
  const poser = document.querySelector('#propositionReseau button[data-action=poser]');
  if (poser) poser.click();
  await attendre(() => texte('#tourCourant') === 'Tour 2', 20000);
  resultat.reseau.apres = { tour: texte('#tourCourant'), etat: texte('#etatReseau') };

  // « Limiter à l'orientation » sur un Sram Eau : ses sorts et ses pièges
  // Eau, pas les autres.
  const eau = { class: 4, level: 200, invested: { chance: 390 } };
  app.etat.build = eau;
  app.etat.resolu = await appeler('resoudre', eau);
  await app.afficher('rotation');
  await pause(300);
  document.getElementById('viderSorts').click();
  document.getElementById('choisirSorts').click();
  fenetreDesSorts('[data-fait=orientation]').click();
  fenetreDesSorts('[data-fait=fermer]').click();
  resultat.orientation = [...app.etat.rotation.coches].sort();

  // La barre de sorts, geste par geste : une seule variante par paire, des places qu'on range
  // au menu, à la souris ou au clavier, et le calcul fermé quand elle est vide.
  {
    const compteur = () => document.getElementById('compteurSorts').textContent;
    const rangee = () => places().map((id) => id || '.').join(' ').replace(/( \.)+$/, '');
    const touche = (el, key) => el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
    const pointeur = (el, type, cible) => {
      const c = cible.getBoundingClientRect();
      el.dispatchEvent(new PointerEvent(type, { bubbles: true, button: 0, pointerType: 'mouse',
        clientX: c.x + c.width / 2, clientY: c.y + c.height / 2 }));
    };
    const barre = {};
    choisir(['truanderie', 'sournoiserie']);
    barre.choisis = [rangee(), compteur()];
    document.getElementById('choisirSorts').click();
    const aMettre = (id) => fenetreDesSorts(`.choix-sort[data-id="${id}"]`);
    aMettre('chausse_trappe').click();
    barre.remplace = [rangee(), aMettre('chausse_trappe').getAttribute('aria-pressed'), aMettre('truanderie').getAttribute('aria-pressed')];
    aMettre('sournoiserie').focus();
    barre.fiche = texte('.fenetre-sorts .fiche-sort h4');
    aMettre('sournoiserie').click();
    barre.retire = rangee();
    aMettre('sournoiserie').click();
    fenetreDesSorts('[data-fait=fermer]').click();
    barre.menu = auMenu(0, 'Remplacer');
    barre.remplaceAuMenu = rangee();
    auMenu(0, 'Déplacer');
    barre.consigne = compteur();
    place(3).click();
    barre.deplace = rangee();
    auMenu(3, 'Remplacer');
    barre.remplaceSurPlace = rangee();
    auMenu(3, 'Remplacer');
    auMenu(3, 'Déplacer');
    touche(place(3), 'Escape');
    place(5).click();
    barre.renonce = [rangee(), Boolean(fenetreDesSorts('.paires'))];
    fenetreDesSorts('[data-fait=fermer]').click();
    const glisser = (de, vers) => {
      pointeur(place(de), 'pointerdown', place(de));
      pointeur(window, 'pointermove', place(vers));
      pointeur(window, 'pointerup', place(vers));
      return rangee();
    };
    barre.glisse = [glisser(3, 1), glisser(3, 1), glisser(3, 0)];
    place(0).focus();
    touche(place(0), 'ArrowRight');
    const aDroite = document.activeElement.dataset.place;
    touche(document.activeElement, 'ArrowDown');
    const dessous = document.activeElement;
    barre.fleches = [aDroite, dessous.getBoundingClientRect().top > place(1).getBoundingClientRect().top,
      dessous.getBoundingClientRect().left === place(1).getBoundingClientRect().left,
      document.querySelectorAll('#barreSorts [tabindex="0"]').length];
    auMenu(1, 'Retirer');
    barre.retireAuMenu = rangee();
    document.getElementById('viderSorts').click();
    barre.vide = [rangee(), document.getElementById('calculer').disabled, texte('#etatCalcul')];
    // Un deck reçu avec deux variantes d'une paire, un sort inconnu et un rang troué.
    app.etat.rotation.coches = new Set(['truanderie', 'chausse_trappe', 'sournoiserie', 'inconnu']);
    app.etat.rotation.barre = [null, 'chausse_trappe', 'inconnu', 7];
    await app.afficher('rotation');
    barre.recue = [rangee(), app.etat.rotation.coches.has('truanderie'), compteur()];
    resultat.barre = barre;
  }
  // De ses deux variantes, un Eniripsa Feu a d'office la Fiole, qui explose en Feu.
  const { cochesParDefaut } = await import('/commun/deck.js');
  const eniripsa = await appeler('resoudre', { class: 7, level: 200, invested: { intelligence: 390 } });
  resultat.eniripsa = [...cochesParDefaut(app.etat.classes.classes.find((c) => c.id === 7).spells, eniripsa)];

  // Les invocations : celles de la classe jouent d'office, les communes non ; la
  // case de la classe n'apparaît que chez une classe qui en a (nul sinon).
  const casesInvocations = () => ({
    classe: document.getElementById('caseInvocationsDeClasse').hidden
      ? null : document.getElementById('invocationsDeClasse').checked,
    communes: document.getElementById('invocationsCommunes').checked,
  });
  resultat.invocationsCochees = { sram: casesInvocations() };
  const invocateur = { class: 2, level: 200 };
  app.etat.build = invocateur;
  app.etat.resolu = await appeler('resoudre', invocateur);
  await app.afficher('rotation');
  await pause(300);
  resultat.invocationsCochees.osamodas = casesInvocations();
  app.etat.build = eau;
  app.etat.resolu = await appeler('resoudre', eau);
  await app.afficher('rotation');
  await pause(300);

  // Votre position : trois boutons, et « Distance » dit ce qui sort de la
  // rotation et passe dans le réglage.
  const positions = [...document.querySelectorAll('input[name="position"]')];
  const aDistance = positions.find((p) => p.value === 'distance');
  aDistance.click();
  resultat.position = {
    choix: positions.map((p) => p.parentElement.innerText.trim()),
    aide: texte('#aidePosition'),
    reglage: app.etat.rotation.position,
  };
  positions.find((p) => p.value === 'libre').click();

  // Le concepteur : un réseau entier sur le damier, en deux tours de quatre
  // PA, qu'on parcourt dans les deux sens jusqu'au déclenchement et ses
  // entrées. Le joueur ne donne pas d'entrée.
  app.etat.reseau.mode = 'concevoir';
  app.etat.kroztool = 'trap';
  await app.afficher('kroztools');
  await pause(300);
  document.getElementById('toursReseau').value = '2';
  document.getElementById('toursReseau').dispatchEvent(new Event('change'));
  document.getElementById('concevoirReseau').click();
  await attendre(() => !document.getElementById('concevoirReseau').disabled
    && document.querySelector('#planReseau button[data-pas]'), 120000);
  const pas = () => texte('#planReseau button[aria-pressed=true]');
  const avancer = (sens) => document.querySelector(`#planReseau button[data-aller="${sens}"]`).click();
  resultat.reseau.plan = {
    etapes: [...document.querySelectorAll('#planReseau button[data-pas]')].map((b) => b.textContent),
    pas: pas(),
    resume: texte('#planReseau .bandeau'),
    panneau: texte('#panneauPlan'),
    numeros: document.querySelectorAll('#plateauReseau .piege-groupe.du-tour').length,
  };
  avancer(1);
  await attendre(() => pas() === 'Tour 2', 20000);
  resultat.reseau.plan.suivant = texte('#panneauPlan');
  avancer(1);
  await attendre(() => pas() === 'Déclenchement', 20000);
  await attendre(() => document.querySelector('#panneauPlan .pile.entrees'), 20000);
  resultat.reseau.plan.fin = texte('#panneauPlan');
  resultat.reseau.plan.entrees = document.querySelectorAll('#plateauReseau .entree-contour').length;
  avancer(-1);
  await attendre(() => pas() === 'Tour 2', 20000);
  resultat.reseau.plan.retour = pas();

  // Les bonus de Dofus qui dépendent du combat ont leur case dans la Rotation,
  // pour les Dofus du build chargé : le Pandawa en porte quatre
  // (Vulbis, Ocre, Turquoise, Pourpre). Décocher une case l'écarte du calcul.
  // En dernier : ce build remplace le Sram des étapes précédentes.
  const pandawa = {"v": 1, "src": "dofusbook", "id": 2, "short": "XXXXX", "class": 12, "level": 200, "items": [18590, 17103, 32234, 24035, 17104, 17105, 18591, 32236, 32235, 13673, 0, 7043, 6980, 739, 7754, 694, 8698], "carac": {"scroll_vi": 100, "scroll_sa": 100, "scroll_fo": 100, "scroll_in": 100, "scroll_ch": 100, "scroll_ag": 100, "base_vi": 0, "base_sa": 0, "base_fo": 0, "base_in": 0, "base_ch": 266, "base_ag": 265}, "fm": {"a1": {"dc": 8}, "a2": {"pa": 1}, "am": {"cc": 2}, "ar": {"dc": 8}, "bo": {"dc": 8}, "br": {"dc": 8}, "ca": {"pm": 1}, "ce": {"cc": 2}, "ch": {"dd": 1}, "d1": {}, "d2": {}, "d3": {"deg": 10}, "d4": {}, "d5": {"deg": 5}, "d6": {"deg": 20}, "fa": {}, "mo": {}}, "fmGlobal": {}, "boosts": [{"name": "Harmonie de Pandala", "stat": "dmg", "percent": 20, "class_id": null, "effect_id": "18888-1-1-1600-0"}, {"name": "Rêve Nébuleux", "stat": "deg", "percent": 20, "class_id": null, "effect_id": "5454-1-1-1630-0"}, {"name": "Bleu Turquoise", "stat": "deg", "percent": 10, "class_id": null, "effect_id": "5952-1-1-1630-0"}]};
  app.etat.build = pandawa;
  app.etat.resolu = await appeler('resoudre', pandawa);
  await app.afficher('rotation');
  await pause(400);
  const casesDofus = [...document.querySelectorAll('#contenu input[data-bonus]')];
  resultat.bonusDofus = {
    noms: casesDofus.map((c) => c.dataset.bonus),
    cochees: casesDofus.filter((c) => c.checked).length,
  };
  if (casesDofus[0]) {
    casesDofus[0].click();
    resultat.bonusDofus.ecartes = app.etat.bonusEcartes || [];
  }

  // Le Roublard règle le mur que Plombage redéclenche, repris de KrozBoom :
  // son exemple a posé deux Explobombes aux combos III et II.
  const roublard = { class: 13, level: 200 };
  app.etat.build = roublard;
  app.etat.resolu = await appeler('resoudre', roublard);
  await app.afficher('rotation');
  await pause(400);
  const murElement = document.getElementById('murElement');
  resultat.murDeBombes = {
    element: murElement && murElement.value,
    combos: [...document.querySelectorAll('#contenu select[data-mur-combo]')].map((s) => s.value),
  };

  // L'Osamodas voit les dégâts de ses invocations : le Tofu, rang 3, à 50 %
  // de ses caractéristiques ; nu, Béco-béco garde sa base.
  const osamodas = { class: 2, level: 200 };
  app.etat.build = osamodas;
  app.etat.resolu = await appeler('resoudre', osamodas);
  await app.afficher('rotation');
  await attendre(() => !document.getElementById('carteInvocations').hidden, 5000);
  const ligneBeco = [...document.querySelectorAll('#carteInvocations tbody tr')]
    .find((tr) => tr.children[0].textContent.startsWith('Béco-béco'));
  resultat.invocations = {
    titre: `${texte('#carteInvocations .encart > h4')} | ${texte('#carteInvocations .encart .sort-source')}`,
    beco: ligneBeco && [...ligneBeco.children].slice(1).map((td) => td.textContent),
  };
  // Une commune ne s'affiche que dans la barre : l'Arakne, retirée puis remise.
  const arakne = () => [...document.querySelectorAll('#carteInvocations .encart > h4')]
    .filter((h) => h.firstChild.textContent.trim() === 'Arakne').length;
  if (places().includes('invocation_de_l_arakne')) basculer('invocation_de_l_arakne');
  const sansArakne = arakne();
  basculer('invocation_de_l_arakne');
  resultat.invocations.arakne = [sansArakne, arakne()];

  // Les conseils par tour : une rotation de deux tours sur quatre sorts, un
  // par paire de variantes (le jeu n'en laisse équiper qu'une), puis un clic
  // sur son premier lancer, qui ouvre ce que les autres sorts vaudraient à sa
  // place.
  const horizon = document.getElementById('horizon');
  horizon.value = '2';
  horizon.dispatchEvent(new Event('input', { bubbles: true }));
  document.getElementById('choisirSorts').click();
  const quatrePaires = [...document.querySelectorAll('.fenetre-sorts .paire')].slice(0, 4);
  fenetreDesSorts('[data-fait=fermer]').click();
  choisir(quatrePaires.map((p) => p.querySelector('button').dataset.id));
  document.getElementById('calculer').click();
  await attendre(() => document.querySelector('#detailRotation .lancer[data-tour]'), 60000);
  // Le détail commence en haut de la page. Ranger la barre ne périme pas le résultat, en
  // retirer un sort, si.
  const contenu = document.getElementById('contenu');
  const perime = () => document.getElementById('panneau').classList.contains('perime');
  resultat.apresCalcul = {
    haut: Math.round(document.getElementById('detailRotation').getBoundingClientRect().top
      - contenu.getBoundingClientRect().top + contenu.scrollTop),
    // Douze places par rang, six quand la largeur manque.
    parRang: ['600px', '500px', ''].map((largeur) => {
      document.getElementById('barreSorts').closest('.carte').style.width = largeur;
      return [...document.querySelectorAll('#barreSorts [data-place]')]
        .filter((e, i, tous) => e.offsetTop === tous[0].offsetTop).length;
    }),
  };
  auMenu(0, 'Déplacer');
  place(9).click();
  resultat.apresCalcul.range = [places().indexOf(quatrePaires[0].querySelector('button').dataset.id), perime()];
  // Les graphiques du résultat : le rythme et ses trois repères, les dégâts par
  // PA, une tige et une icône par sort classé.
  const figurePA = (document.querySelector('#graphiques .g-tige') || document.body).closest('figure');
  const pointsPA = figurePA ? figurePA.querySelectorAll('circle.g-pt-1').length : 0;
  resultat.graphiques = {
    reperes: document.querySelectorAll('#graphiques .tuile-rythme').length,
    parPA: pointsPA > 0 && figurePA.querySelectorAll('.g-tige').length === pointsPA
      && figurePA.querySelectorAll('image').length === pointsPA,
  };
  // Le libellé de la case des dommages de poussée.
  resultat.poussees = document.querySelector('label[for=pousseesBloquees] span').textContent;
  // Ce que vaut chaque caractéristique : la mesure, cran par cran, puis ses
  // trois conseils et son taux de change.
  document.getElementById('mesurerValeurs').click();
  await attendre(() => document.querySelector('#blocValeurs .tuiles-valeurs, #blocValeurs .alerte'), 60000);
  resultat.valeurs = {
    tuiles: [...document.querySelectorAll('#blocValeurs .tuile-valeur small')].map((s) => s.textContent),
    lignes: document.querySelectorAll('#blocValeurs table.valeurs tr').length,
    erreur: texte('#blocValeurs .alerte'),
  };
  document.querySelector('#detailRotation .lancer[data-tour]').click();
  await attendre(() => document.querySelector('#detailRotation .conseil table'), 20000);
  resultat.conseil = {
    lignes: document.querySelectorAll('#detailRotation .conseil tbody tr').length,
    joue: document.querySelectorAll('#detailRotation .conseil tr.joue').length,
  };
  // Les touches du compagnon, sous son bouton : une lettre seule refusée, Maj+F9
  // gardée pour le tour, puis refusée pour un autre geste.
  const CLES_COMPAGNON = ['krozties.compagnon.position', 'krozties.compagnon.disposition',
    'krozties.compagnon.touches'];
  CLES_COMPAGNON.forEach((cle) => localStorage.removeItem(cle));
  const reglage = document.getElementById('touchesCompagnon');
  reglage.open = true;
  const appuyer = async (key, code, shiftKey) => {
    document.dispatchEvent(new KeyboardEvent('keydown', { key, code, shiftKey, bubbles: true }));
    await pause(50);
  };
  const capuchon = (geste) => reglage.querySelector(`.capuchon[data-geste=${geste}]`);
  capuchon('tour').click();
  await pause(50);
  const ecoute = capuchon('tour').textContent;
  await appuyer('a', 'KeyA', false);
  const refus = texte('#touchesCompagnon .refus-touche') || '';
  await appuyer('F9', 'F9', true);
  const choisie = capuchon('tour').textContent;
  capuchon('suivant').click();
  await pause(50);
  await appuyer('F9', 'F9', true);
  const doublon = texte('#touchesCompagnon .refus-touche');
  await appuyer('Escape', 'Escape', false);
  resultat.touches = {
    ecoute,
    refus: refus.startsWith("« A » seule n'arriverait plus au jeu"),
    choisie,
    gardee: JSON.parse(localStorage.getItem('krozties.compagnon.touches') || '{}').tour ?? null,
    doublon,
    resume: reglage.querySelector('summary').textContent,
  };
  // Le compagnon de combat reprend la rotation dans sa page : la barre du tour
  // 1, F8 vers le sort suivant, Maj+F9 vers le tour 2, puis la liste et ses
  // touches.
  const suivi = JSON.parse(localStorage.getItem('krozties.compagnon') || 'null');
  // Deux longues étiquettes au tour 2 : la liste les passe sous le nom.
  if (suivi && suivi.tours[1]) {
    suivi.tours[1].lancers[0].indications = ['Joue Suite Royale de Carreau', '+1 PA'];
    localStorage.setItem('krozties.compagnon', JSON.stringify(suivi));
  }
  const cadre = document.createElement('iframe');
  cadre.src = 'compagnon.html';
  document.body.append(cadre);
  await attendre(() => cadre.contentDocument && cadre.contentDocument.querySelector('.cp'), 10000);
  const cp = cadre.contentDocument;
  const touche = (key, shiftKey) => cp.dispatchEvent(
    new cadre.contentWindow.KeyboardEvent('keydown', { key, code: key, shiftKey, bubbles: true }));
  const cases = cp.querySelectorAll('.cp-case').length;
  touche('F8', false);
  const apresF8 = cp.querySelector('.cp-case.prochain')?.dataset.lancer ?? null;
  touche('F9', true);
  const tour = cp.querySelector('.cp-tour')?.textContent ?? null;
  cp.querySelector('[data-action=disposition]')?.click();
  resultat.compagnon = {
    tours: suivi ? suivi.tours.length : 0,
    cases: Boolean(suivi) && cases === suivi.tours[0].lancers.length,
    apresF8,
    tour,
    liste: Boolean(suivi && suivi.tours[1])
      && cp.querySelectorAll('.cp-liste li').length === suivi.tours[1].lancers.length,
    etiquettes: cp.querySelectorAll('.cp-liste li:first-child .cp-etiquette').length,
    deborde: [...cp.querySelectorAll('.cp-liste li')].some((li) => li.scrollWidth > li.clientWidth),
    pied: [...cp.querySelectorAll('.cp-pied kbd')].map((k) => k.textContent),
  };
  // La fiche de l'écart, au tour 2 : remplie d'après le curseur, la bande des
  // sorts du deck, puis la suite recalculée depuis là.
  cp.querySelector('[data-action=recaler]').click();
  await attendre(() => cp.querySelector('.cp-fiche .cp-jeton[data-jeton]'), 5000);
  const jetons = cp.querySelectorAll('.cp-fiche .cp-jeton[data-jeton]').length;
  cp.querySelector('[data-action=ajouter]').click();
  await attendre(() => cp.querySelector('.cp-sorts [data-sort]'), 5000);
  const sortsDuDeck = cp.querySelectorAll('.cp-sorts [data-sort]').length;
  cp.querySelector('[data-action=recalculer]').click();
  await attendre(() => !cp.querySelector('.cp-fiche') || cp.querySelector('.cp-erreur'), 20000);
  resultat.recaler = {
    jetons: Boolean(suivi && suivi.tours[1]) && jetons === suivi.tours[1].lancers.length,
    sorts: sortsDuDeck > 0,
    ferme: !cp.querySelector('.cp-fiche'),
    erreur: cp.querySelector('.cp-erreur')?.textContent ?? null,
    badge: cp.querySelector('.cp-recale')?.textContent ?? null,
    recale: JSON.parse(localStorage.getItem('krozties.compagnon') || '{}').recale ?? null,
  };
  cadre.remove();
  // Les touches d'origine, rétablies.
  reglage.querySelector('[data-action=origine]').click();
  await pause(50);
  resultat.touches.retablie = JSON.parse(localStorage.getItem('krozties.compagnon.touches') || '{}').tour ?? null;
  CLES_COMPAGNON.forEach((cle) => localStorage.removeItem(cle));

  // Partager : le fichier du bouton « Enregistrer le fichier », déposé sur la
  // page pendant qu'un autre build est chargé, puis ouvert : le même build,
  // les mêmes réglages, le même total.
  let telecharge = null;
  const cliquerUnLien = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function () {
    if (this.download) telecharge = { href: this.href, nom: this.download };
    else cliquerUnLien.call(this);
  };
  document.getElementById('partager').click();
  document.getElementById('enregistrerPartage').click();
  await attendre(() => telecharge, 5000);
  HTMLAnchorElement.prototype.click = cliquerUnLien;
  const fichier = telecharge ? await (await fetch(telecharge.href)).text() : '{}';
  const partage = JSON.parse(fichier);
  const enregistre = texte('#copieDiscord');
  const autre = { class: 8, level: 200, invested: { strength: 400 } };
  app.etat.build = autre;
  app.etat.resolu = await appeler('resoudre', autre);
  const depot = new DataTransfer();
  depot.items.add(new File([fichier], telecharge ? telecharge.nom : 'rien.krozties', { type: 'application/json' }));
  document.dispatchEvent(new DragEvent('drop', { dataTransfer: depot, bubbles: true, cancelable: true }));
  await attendre(() => !document.getElementById('rotationRecue').hidden, 5000);
  const bandeau = texte('#rotationRecue');
  document.querySelector('#rotationRecue [data-recue=ouvrir]').click();
  await attendre(() => app.etat.build.class === partage.build.class && document.getElementById('partager'), 60000);
  resultat.partage = {
    nom: Boolean(telecharge) && telecharge.nom.endsWith('.krozties'),
    enregistre: Boolean(telecharge) && enregistre === `Fichier enregistré : ${telecharge.nom}`,
    bandeau: bandeau && bandeau.startsWith('Rotation reçue'),
    classe: app.etat.build.class === partage.build.class,
    horizon: app.etat.rotation.horizon === partage.reglages.horizon,
    coches: app.etat.rotation.coches instanceof Set && app.etat.rotation.coches.size === partage.reglages.coches.length,
    place: places().indexOf(quatrePaires[0].querySelector('button').dataset.id),
    total: Number((texte('#contenu .chiffre') || '').replace(/\D/g, '')) === partage.resume.total,
    ferme: document.getElementById('rotationRecue').hidden,
  };
  // Le lien d'un Xélor (objets, forgemagie, bonus, Chance, sorts cochés), tel que
  // « Copier le lien » le compose, collé dans Équipement pendant qu'un autre
  // build est chargé : le même total. Six sorts : ceux mis d'office prennent des
  // minutes sans optimisation.
  const xelor = {
    class: 5, level: 200, invested: { chance: 398 },
    items: [34330, 31761, 32234, 24035, 31762, 17575, 34332, 32236, 34331, 13673, 0, 8698, 7043, 6980, 739, 7754, 7115],
    forgemagic: { a1: { pa: 1 }, a2: { cc: 5 }, am: { cc: 8 }, ar: { cc: 6 }, bo: { cc: 6 }, br: { dc: 8 }, ca: { cc: 7 },
      ce: { cc: 6 }, ch: { cc: 6 } },
    boosts: [{ name: 'Rêve Nébuleux', stat: 'deg', percent: 20 }, { name: 'Bleu Turquoise', stat: 'deg', percent: 10 },
      { name: 'Pourpre Profond', stat: 'deg', percent: 5 }],
  };
  app.etat.build = xelor;
  app.etat.resolu = await appeler('resoudre', xelor);
  await app.afficher('rotation');
  document.getElementById('horizon').value = '2';
  document.getElementById('horizon').dispatchEvent(new Event('input', { bubbles: true }));
  choisir(['arme', 'gelure', 'petrification', 'permutation', 'rembobinage', 'paradoxe']);
  const limiteChoisie = () => document.querySelector('.limite-par-tour input:checked')?.value ?? null;
  const limiter = (n) => document.querySelector(`.limite-par-tour input[value="${n}"]`).click();
  const [limiteDOffice, dejaModifies] = [limiteChoisie(), texte('#reglagesModifies')];
  limiter(1);
  const comptee = texte('#reglagesModifies') !== dejaModifies;
  document.getElementById('calculer').click();
  await attendre(() => app.etat.build.class === 5 && document.getElementById('partager'), 60000);
  document.getElementById('partager').click();
  const entrees = [...document.querySelectorAll('#menuPartage button')].map((b) => b.firstChild.textContent.trim());
  document.getElementById('partager').click();
  const codec = await import('/commun/lien.js');
  const deck = await import('/commun/deck.js');
  const classeRecue = app.etat.classes.classes.find((c) => c.id === app.etat.build.class);
  const lien = codec.lienDuPartage(app.etat.resolu.partage, app.etat.rotation,
    deck.sortsDuBuild(classeRecue, app.etat.resolu),
    { ecartes: app.etat.bonusEcartes || [], inclus: app.etat.bonusInclus || [] }, classeRecue.etats_declares || []);
  const totalEnvoye = Number((texte('#contenu .chiffre') || '').replace(/\D/g, ''));
  app.etat.build = autre;
  app.etat.resolu = await appeler('resoudre', autre);
  await app.afficher('equipement');
  document.getElementById('lien').value = lien;
  document.getElementById('ouvrir').click();
  await attendre(() => !document.getElementById('rotationRecue').hidden, 5000);
  const bandeauDuLien = texte('#rotationRecue');
  document.querySelector('#rotationRecue [data-recue=ouvrir]').click();
  await attendre(() => app.etat.build.class === 5 && document.getElementById('partager'), 60000);
  resultat.lien = {
    entrees,
    version: codec.enTete(codec.chargeDuLien(lien)).version,
    court: lien.length < 400,
    bandeau: Boolean(bandeauDuLien) && bandeauDuLien.startsWith('Rotation reçue Xélor 200 · 2 tours'),
    classe: app.etat.build.class === 5,
    total: totalEnvoye > 0 && Number((texte('#contenu .chiffre') || '').replace(/\D/g, '')) === totalEnvoye,
  };
  // La limite de Téléfrags suit le lien, se dit sous le résultat et n'est pas des réglages
  // repliés ; sans elle, le total monte ; une valeur hors de la liste n'en est pas une.
  const groupe = document.querySelector('.limite-par-tour');
  resultat.limite = {
    nom: document.getElementById(groupe.getAttribute('aria-labelledby')).textContent,
    choix: [...groupe.querySelectorAll('label')].map((l) => l.textContent.trim()),
    dOffice: limiteDOffice,
    recue: limiteChoisie(),
    dite: document.querySelector('#resumeRotation .hypotheses').textContent.includes("un Téléfrag, jusqu'à 1 par tour."),
    comptee,
    champs: document.querySelectorAll('[data-etat=telefrag_per_turn]').length,
    repliee: document.getElementById('plusLoin').textContent.includes('Votre combat'),
  };
  limiter(0);
  document.getElementById('calculer').click();
  await attendre(() => !document.querySelector('#panneau.perime'), 60000);
  resultat.limite.monte = Number((texte('#contenu .chiffre') || '').replace(/\D/g, '')) > totalEnvoye;
  app.etat.rotation.etats.telefrag_per_turn = 5;
  await app.afficher('rotation');
  resultat.limite.horsListe = limiteChoisie();
  // En quatre tours, deux Synchros explosent d'elles-mêmes : une ligne sans PA ni conseil dans
  // la frise, rien à lancer dans le compagnon, qui la sait partie au tour d'après, et deux
  // lancers comptés.
  choisir(['synchro', 'raulebaque']);
  const surTours = (n) => {
    document.getElementById('horizon').value = n;
    document.getElementById('horizon').dispatchEvent(new Event('input', { bubbles: true }));
  };
  surTours('4');
  document.getElementById('calculer').click();
  await attendre(() => texte('#contenu .chiffre') === '276', 60000);
  const suiviSynchro = JSON.parse(localStorage.getItem('krozties.compagnon'));
  const tourExplose = suiviSynchro.tours.findIndex((t) => t.suites.length);
  const explosion = document.querySelector(`#detailRotation [data-pli="${tourExplose}"] .lancers li:last-child`);
  localStorage.setItem('krozties.compagnon.position',
    JSON.stringify({ calcule_le: suiviSynchro.calcule_le, tour: tourExplose + 1, lancer: 0 }));
  const cadreSynchro = document.createElement('iframe');
  cadreSynchro.src = 'compagnon.html';
  document.body.append(cadreSynchro);
  const dansLeCadre = (sel) => cadreSynchro.contentDocument && cadreSynchro.contentDocument.querySelector(sel);
  await attendre(() => dansLeCadre('[data-action=recaler]'), 10000);
  dansLeCadre('[data-action=recaler]').click();
  await attendre(() => dansLeCadre('[data-compteur=synchro].actif'), 5000);
  const encoreEnJeu = dansLeCadre('[data-compteur=synchro].actif')?.textContent ?? null;
  dansLeCadre('[data-action=recalculer]').click();
  await attendre(() => !dansLeCadre('.cp-fiche') || dansLeCadre('.cp-erreur'), 20000);
  const { ecartParSort } = await import('/commun/graphique.js');
  const deuxTours = (lancers, damage) => ({
    total: damage, turns: [{ casts: lancers }], repartition: [{ id: 'synchro', name: 'Synchro', damage }] });
  const invoquer = { id: 'synchro', name: 'Synchro', ap: 2 };
  resultat.explosion = {
    ligne: explosion.textContent.replace(/\s+/g, ' ').trim(),
    cliquable: explosion.getAttribute('role') === 'button',
    compagnon: suiviSynchro.tours.flatMap((t) => t.lancers.map((l) => l.nom)).sort(),
    encoreEnJeu,
    recalcule: JSON.parse(localStorage.getItem('krozties.compagnon')).tours.flatMap((t) => t.suites),
    parPA: [...document.querySelectorAll('#graphiques figure text')].map((t) => t.textContent)
      .find((t) => t.includes('÷')) ?? null,
    ecart: ecartParSort(deuxTours([invoquer], 100), deuxTours([invoquer, { ...invoquer, ap: 0, apart: true }], 238))
      .includes('plus fort par lancer'),
  };
  surTours('2');
  cadreSynchro.remove();
  localStorage.removeItem('krozties.compagnon.position');

  // Placer le combat : un Forgelance et quatre ennemis posés au clic, dont un
  // hors de portée de toute zone. Chaque lancer dit qui il touche, le survol
  // d'un lancer peint sa zone, et le fichier comme le lien emportent le
  // placement.
  const forgelance = { class: 20, level: 200, invested: { strength: 400 } };
  app.etat.build = forgelance;
  app.etat.resolu = await appeler('resoudre', forgelance);
  await app.afficher('rotation');
  await attendre(() => document.querySelector('#dessinPlacement polygon.case'), 5000);
  const avecPlacement = document.getElementById('avecPlacement');
  avecPlacement.checked = true;
  avecPlacement.dispatchEvent(new Event('change', { bubbles: true }));
  // Le plateau est celui des KrozTools, resté sur une carte de boss plus haut.
  const plateauPlace = document.getElementById('plateauPlacement');
  plateauPlace.value = 'damier:15';
  plateauPlace.dispatchEvent(new Event('change', { bubbles: true }));
  const poserSurLePlacement = (outil, x, y) => {
    document.querySelector(`input[name=outilPlacement][value=${outil}]`).click();
    document.querySelector(`#dessinPlacement polygon.case[data-x="${x}"][data-y="${y}"]`)
      .dispatchEvent(new MouseEvent('click', { bubbles: true }));
  };
  document.getElementById('viderPlacement').click();
  poserSurLePlacement('lanceur', -1, 0);
  const ennemisPoses = [[0, 0], [0, 1], [1, 0], [5, 4]];
  ennemisPoses.forEach(([x, y]) => poserSurLePlacement('ennemi', x, y));
  const cibles = document.getElementById('cibles');
  const ciblesTues = cibles.disabled && cibles.value === '4';
  const pousseesTues = document.getElementById('pousseesBloquees').disabled
    && texte('#aidePoussees').startsWith('Le placement décide');
  document.getElementById('calculer').click();
  await attendre(() => document.querySelector('#lancersPlacement .lancer-place'), 60000);
  const liste = texte('#lancersPlacement');
  let zone = 0;
  let survol = '';
  for (const l of document.querySelectorAll('#detailRotation .lancer[data-tour]')) {
    l.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
    zone = document.querySelectorAll('#dessinPlacement polygon.zone-fond').length;
    survol = texte('#lancersPlacement b');
    if (zone > 1) break;
  }
  // La souris quitte la rotation : la fiche du dernier lancer survolé ne
  // s'ouvre pas.
  document.body.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
  const partageJs = await import('/commun/partage.js');
  const { pourLaRequete } = await import('/commun/placement-rotation.js');
  const fichierPlace = partageJs.lireUneReception({
    texte: partageJs.contenuDuPartage(app.etat, { turns: [], total: 0 }, { targets: 4 }),
  });
  const classePlacee = app.etat.classes.classes.find((c) => c.id === 20);
  const lienPlace = codec.lienDuPartage(app.etat.resolu.partage, app.etat.rotation,
    deck.sortsDuBuild(classePlacee, app.etat.resolu),
    { ecartes: app.etat.bonusEcartes || [], inclus: app.etat.bonusInclus || [] }, classePlacee.etats_declares || [],
    pourLaRequete(app.etat));
  const totalPlace = Number((texte('#contenu .chiffre') || '').replace(/\D/g, ''));
  // Le placement oublié, puis le lien collé dans Équipement : il revient.
  app.etat.placement = { lanceur: [-4, 0], visee: [0, 0], ennemis: [[0, 0]] };
  app.etat.rotation.placement = false;
  app.etat.build = autre;
  app.etat.resolu = await appeler('resoudre', autre);
  await app.afficher('equipement');
  document.getElementById('lien').value = lienPlace;
  document.getElementById('ouvrir').click();
  await attendre(() => !document.getElementById('rotationRecue').hidden, 5000);
  document.querySelector('#rotationRecue [data-recue=ouvrir]').click();
  await attendre(() => app.etat.build.class === 20 && document.querySelector('#lancersPlacement .lancer-place'), 60000);
  resultat.placement = {
    cibles: ciblesTues,
    poussees: pousseesTues,
    tour: liste.startsWith('Tour 1'),
    touche: [...document.querySelectorAll('#lancersPlacement .touche')].some((t) => t.textContent.startsWith('touche')),
    loin: liste.includes("Aucun sort ne touche l'ennemi 4."),
    zone: zone > 1,
    survol: survol.includes('survol de'),
    fichier: Boolean(fichierPlace.placement) && fichierPlace.reglages.placement === true
      && JSON.stringify(fichierPlace.placement.ennemis) === JSON.stringify(ennemisPoses),
    lien: app.etat.rotation.placement === true && document.getElementById('avecPlacement').checked
      && JSON.stringify(app.etat.placement.lanceur) === '[-1,0]'
      && JSON.stringify(app.etat.placement.ennemis) === JSON.stringify(ennemisPoses),
    total: totalPlace > 0 && Number((texte('#contenu .chiffre') || '').replace(/\D/g, '')) === totalPlace,
  };
  // Sans placement, le nombre d'ennemis reprend la main : celui du lien, que
  // la suite ramène à un.
  const sansPlacement = document.getElementById('avecPlacement');
  sansPlacement.checked = false;
  sansPlacement.dispatchEvent(new Event('change', { bubbles: true }));
  resultat.placement.ennemisSansPlacement = document.getElementById('cibles').value;
  resultat.placement.pousseesRendues = !document.getElementById('pousseesBloquees').disabled;
  document.getElementById('cibles').value = '1';
  document.getElementById('cibles').dispatchEvent(new Event('input', { bubbles: true }));

  // Un sort qui jette : le lancer qui porte nomme l'ennemi porté, le jet dit qui il jette
  // et qui il touche. L'écart entre les ennemis se lit sur le plateau : pas de remarque.
  const placementDuForgelance = app.etat.placement;
  app.etat.build = { class: 12, level: 200, invested: { agility: 400 } };
  app.etat.resolu = await appeler('resoudre', app.etat.build);
  await app.afficher('rotation');
  app.etat.rotation.coches = new Set(['karcham', 'propulsion']);
  app.etat.rotation.placement = true;
  app.etat.placement = { lanceur: [-1, 0], visee: [0, 0], ennemis: [[-2, 0], [0, 0], [-3, -1]] };
  await app.afficher('rotation');
  document.getElementById('calculer').click();
  await attendre(() => texte('#lancersPlacement').includes('jette'), 60000);
  resultat.jet = {
    lancers: [...document.querySelectorAll('#lancersPlacement .touche')].slice(0, 2).map((t) => t.textContent.trim()),
    sansEcart: !texte('#detailRotation').includes('entre les ennemis touchés'),
  };
  app.etat.placement = placementDuForgelance;
  app.etat.rotation.placement = false;

  // La lignée d'un Bellaphone dont le build n'est à aucun personnage : elle se
  // choisit dans la barre, KrozZone compte sa Bellaura, le lien et le fichier
  // l'emportent, la rotation reçue la retrouve jusqu'au total, et elle suit le
  // build qu'on enregistre.
  const Pl = await import('/commun/personnages.js');
  const placementAvant = app.etat.placement;
  Pl.oublierCourant();
  const bellaphone = { class: 21, level: 200, invested: { chance: 400 } };
  app.etat.build = bellaphone;
  app.etat.resolu = await appeler('resoudre', bellaphone);
  app.etat.lignee = null;
  app.etat.ligneeNiveau = null;
  app.majIdentite();
  // Chaque choix redessine l'outil ouvert : on le laisse finir.
  const cliquerLaLignee = async (id) => {
    document.querySelector(`#selecteurPerso [data-lignee="${id}"]`).click();
    await attendre(() => app.etat.lignee === id, 5000);
    await pause(500);
  };
  await cliquerLaLignee(11);
  const ebene = app.etat.lignee === 11;
  await cliquerLaLignee(14);
  const niveauTrois = document.querySelector('#selecteurPerso input[name=niveauLignee][value="3"]');
  niveauTrois.checked = true;
  niveauTrois.dispatchEvent(new Event('change', { bubbles: true }));
  await attendre(() => app.etat.ligneeNiveau === 3, 5000);
  await pause(500);
  const barre = texte('#selecteurPerso');
  // KrozZone, Plongeon sur un ennemi au contact, avec puis sans la lignée.
  app.etat.placement = { lanceur: [-2, 0], visee: [0, 0], ennemis: [[0, 0]] };
  app.etat.plateau = { carte: null, damier: 15 };
  app.etat.kroztool = 'zone';
  app.etat.zonesClasse = 21;
  app.etat.zonesAvecBuild = true;
  const plongeon = async () => {
    await app.afficher('kroztools');
    await attendre(() => document.getElementById('sortChoisi'), 5000);
    const choix = document.getElementById('sortChoisi');
    const avant = texte('#detailZone');
    choix.value = 'plongeon';
    choix.dispatchEvent(new Event('change', { bubbles: true }));
    await attendre(() => texte('#detailZone') !== avant && / à /.test(texte('#detailZone') || ''), 10000);
    return { table: texte('#detailZone table') || '', detail: texte('#detailZone') || '' };
  };
  const avecLignee = await plongeon();
  app.etat.lignee = null;
  const sansLignee = await plongeon();
  // Chœur Cristallin frappe dans le meilleur élément du lanceur : sa zone prend
  // la couleur de l'Eau du build. L'Éclipse du Forgelance, elle, ne frappe qu'au
  // tour suivant.
  const { COULEUR_ELEMENT } = await import('/commun/format.js');
  const observer = async (champ, valeur, pret) => {
    const choix = document.getElementById(champ);
    choix.value = valeur;
    choix.dispatchEvent(new Event('change', { bubbles: true }));
    await attendre(pret, 10000);
  };
  await observer('sortChoisi', 'choeur_cristallin', () => texte('#ficheZone h4') === 'Chœur Cristallin');
  const teintes = new Set([...document.querySelectorAll('#plateauZone .zone-fond')].map((p) => p.getAttribute('fill')));
  resultat.meilleurElement = {
    couleur: teintes.size === 1 && teintes.has(COULEUR_ELEMENT.Water),
    degats: / à /.test(texte('#detailZone table') || ''),
    fiche: (texte('#ficheZone .ligne1') || '').startsWith('Meilleur élément'),
  };
  // Ses dégâts se lisent Pilier par Pilier ; un autre sort garde ses charges.
  const paliers = (classe, sort, resolu) => {
    const fiche = document.createElement('div');
    const s = app.etat.classes.classes.find((c) => c.id === classe).spells.find((x) => x.id === sort);
    fiche.innerHTML = ficheDeSort(s, { critique: 30, tables: resolu.damage_tables, certain: 78 });
    return [...fiche.querySelectorAll('dt')].map((d) => d.textContent).filter((t) => /pilier|charge/i.test(t));
  };
  resultat.piliers = {
    zone: /sans Pilier/i.test(texte('#detailZone') || ''),
    choeur: paliers(21, 'choeur_cristallin', app.etat.resolu),
    glas: paliers(5, 'glas', await appeler('resoudre', { class: 5, level: 200, invested: { chance: 400 } })).slice(0, 3),
  };
  await observer('classeZone', '20', () => document.querySelector('#sortChoisi [value=eclipse]'));
  await observer('sortChoisi', 'eclipse', () => texte('#ficheZone h4') === 'Éclipse');
  resultat.meilleurElement.differe = texte('#detailZone p.aide');
  await observer('classeZone', '4', () => document.querySelector('#sortChoisi [value=concentration_de_chakra]'));
  await observer('sortChoisi', 'concentration_de_chakra', () => texte('#ficheZone h4') === 'Concentration de Chakra');
  resultat.meilleurElement.piege = texte('#detailZone p.aide');
  // La Transfusion du Sacrieur frappe en pourcentage de vie : un seul montant.
  await observer('classeZone', '11', () => document.querySelector('#sortChoisi [value=transfusion]'));
  await observer('sortChoisi', 'transfusion', () => texte('#ficheZone h4') === 'Transfusion');
  resultat.piliers.transfusion = [...document.querySelectorAll('#detailZone tbody tr, #detailZone tr')]
    .map((l) => l.lastElementChild.textContent.trim()).filter((t) => /\d/.test(t))[0];
  // Le Bluff n'a pas de coup sans cartes : les deux outils le disent.
  await observer('classeZone', '6', () => document.querySelector('#sortChoisi [value=bluff]'));
  await observer('sortChoisi', 'bluff', () => texte('#ficheZone h4') === 'Bluff');
  resultat.fiches.outils = [texte('#detailZone p.aide')];
  // KrozPortal, le même Plongeon projeté par les portails, sans puis avec elle.
  const portailsAvant = app.etat.portails;
  app.etat.portails = { eliotrope: [-1, 0], portails: [[0, 0], [3, 0], [2, 4]], entree: [0, 0], ennemis: [[3, 4]] };
  app.etat.kroztool = 'portal';
  app.etat.portailsClasse = 21;
  app.etat.portailsSort = 'plongeon';
  app.etat.portailsAvecBuild = true;
  const projete = async () => {
    await app.afficher('kroztools');
    await attendre(() => document.querySelector('#detailPortail table'), 10000);
    return { table: texte('#detailPortail table') || '', detail: texte('#detailPortail') || '' };
  };
  const projeteSans = await projete();
  resultat.meilleurElement.portail = Boolean(document.querySelector('#sortPortail [value=choeur_cristallin]'));
  await observer('classePortail', '6', () => document.querySelector('#sortPortail [value=bluff]'));
  await observer('sortPortail', 'bluff', () => document.querySelector('#detailPortail p.aide') && !document.querySelector('#detailPortail table'));
  resultat.fiches.outils.push(texte('#detailPortail p.aide'));
  // L'Épidémie projetée à côté de l'ennemi : rien n'interdit de viser l'entrée.
  app.etat.portails.ennemis = [[4, 4]];
  await observer('classePortail', '4', () => document.querySelector('#sortPortail [value=epidemie]'));
  await observer('sortPortail', 'epidemie', () => /autour/.test(texte('#detailPortail') || ''));
  resultat.sansCible.portail = [texte('#etatPortails'), texte('#detailPortail')];
  app.etat.portails.ennemis = [[3, 4]];
  app.etat.portailsClasse = 21;
  app.etat.portailsSort = 'plongeon';
  app.etat.lignee = 14;
  const projeteAvec = await projete();
  app.etat.portails = portailsAvant;
  app.majIdentite();
  // Le réglage des Piliers de la Terre ne se montre qu'à la lignée qui les pose.
  resultat.piliers.reglage = [];
  for (const id of [14, 16]) {
    app.etat.lignee = id;
    await app.afficher('rotation');
    resultat.piliers.reglage.push(Boolean(document.querySelector('[data-etat=piliers_intacts]')));
  }
  app.etat.lignee = 14;
  // Ses vingt-cinq emplacements ouvrent un troisième rang.
  await app.afficher('rotation');
  const { paires } = await import('/commun/barre.js');
  const toutes = paires(app.etat.classes.classes.find((c) => c.id === 21).spells
    .filter((s) => s.lignee == null || s.lignee === 14));
  app.etat.rotation.coches = new Set(toutes.map(([s]) => s.id));
  await app.afficher('rotation');
  resultat.barre.pleine = [places().filter(Boolean).length, places().length];
  // La Rotation, sur quatre sorts dont l'ultime de Pourpre.
  const cochesEnvoyees = ['plongeon', 'creuset_ecarlate', 'brasier', 'pyrolyse'];
  app.etat.rotation.coches = new Set(cochesEnvoyees);
  await app.afficher('rotation');
  document.getElementById('horizon').value = '2';
  document.getElementById('horizon').dispatchEvent(new Event('input', { bubbles: true }));
  document.getElementById('calculer').click();
  await attendre(() => app.etat.build.class === 21 && document.getElementById('partager'), 60000);
  const totalBellaphone = Number((texte('#contenu .chiffre') || '').replace(/\D/g, ''));
  let lienCopie = null;
  const ecrireAvant = navigator.clipboard && navigator.clipboard.writeText;
  if (navigator.clipboard) navigator.clipboard.writeText = async (t) => { lienCopie = t; };
  document.getElementById('partager').click();
  document.getElementById('copierLien').click();
  await attendre(() => lienCopie, 5000);
  if (navigator.clipboard) navigator.clipboard.writeText = ecrireAvant;
  let fichierBellaphone = null;
  HTMLAnchorElement.prototype.click = function () {
    if (this.download) fichierBellaphone = { href: this.href, nom: this.download };
    else cliquerUnLien.call(this);
  };
  document.getElementById('partager').click();
  document.getElementById('enregistrerPartage').click();
  await attendre(() => fichierBellaphone, 5000);
  HTMLAnchorElement.prototype.click = cliquerUnLien;
  const contenuBellaphone = fichierBellaphone ? JSON.parse(await (await fetch(fichierBellaphone.href)).text()) : {};
  // Le lien collé dans Équipement pendant qu'un Iop sans lignée est chargé.
  app.etat.build = autre;
  app.etat.resolu = await appeler('resoudre', autre);
  app.etat.lignee = null;
  app.etat.ligneeNiveau = null;
  await app.afficher('equipement');
  document.getElementById('lien').value = lienCopie || '';
  document.getElementById('ouvrir').click();
  await attendre(() => !document.getElementById('rotationRecue').hidden, 5000);
  const bandeauBellaphone = texte('#rotationRecue');
  document.querySelector('#rotationRecue [data-recue=ouvrir]').click();
  await attendre(() => app.etat.build.class === 21 && document.getElementById('partager'), 60000);
  const recues = app.etat.rotation.coches instanceof Set ? [...app.etat.rotation.coches].sort() : [];
  const ligneeRecue = app.etat.lignee === 14 && app.etat.ligneeNiveau === 3;
  const totalRecu = Number((texte('#contenu .chiffre') || '').replace(/\D/g, ''));
  // Enregistré sous un nouveau personnage, le build lui donne sa lignée.
  const aEnregistrer = document.querySelector('#selecteurPerso .enregistrer');
  if (aEnregistrer) aEnregistrer.open = true;
  document.getElementById('nomBuildNeuf').value = 'Pourpre Eau';
  document.getElementById('persoDuBuild').value = '';
  document.getElementById('nomPersoNeuf').value = 'Essai';
  document.getElementById('validerBuild').click();
  const enregistres = Pl.lire().personnages;
  const persoBellaphone = enregistres.find((p) => p.classe === 21) || {};
  resultat.lignee = {
    ebene,
    barre: Boolean(barre) && barre.includes('Pourpre · niveau 3'),
    zone: avecLignee.detail.includes('Lignée Pourpre') && Boolean(avecLignee.table)
      && avecLignee.table !== sansLignee.table && !sansLignee.detail.includes('Lignée'),
    portail: projeteAvec.detail.includes('lignée Pourpre comprise') && Boolean(projeteAvec.table)
      && projeteAvec.table !== projeteSans.table && !projeteSans.detail.includes('lignée'),
    lien: Boolean(lienCopie) && codec.enTete(codec.chargeDuLien(lienCopie)).version === 3,
    fichier: contenuBellaphone.version === 3 && JSON.stringify(contenuBellaphone.lignee) === '{"id":14,"niveau":3}',
    bandeau: Boolean(bandeauBellaphone) && bandeauBellaphone.includes('Bellaphone 200 · lignée Pourpre · 2 tours'),
    recue: ligneeRecue,
    coches: JSON.stringify(recues) === JSON.stringify([...cochesEnvoyees].sort()),
    total: totalBellaphone > 0 && totalRecu === totalBellaphone,
    enregistre: persoBellaphone.lignee === 14 && persoBellaphone.lignee_niveau === 3,
  };
  Pl.oublierCourant();
  localStorage.removeItem('krozties.personnages');
  app.etat.placement = placementAvant;
  app.majIdentite();

  // L'arme du build, un sort de plus au deck de la Rotation, avec son réglage
  // de Maîtrise et sa fiche : la Hachebarde de Guerre d'un Ouginak, lancée dans
  // un calcul de deux tours.
  const objets = Array(17).fill(0);
  objets[8] = 22368;
  // La Couronne de Brâm Barbe-Monde répond aux retraits de PM de l'arme.
  objets[0] = 20359;
  const ouginak = { class: 18, level: 200, items: objets, invested: { intelligence: 400 } };
  app.etat.build = ouginak;
  app.etat.resolu = await appeler('resoudre', ouginak);
  await app.afficher('rotation');
  await pause(400);
  const ficheArme = document.createElement('div');
  ficheArme.innerHTML = ficheDeSort(app.etat.resolu.arme, {
    critique: app.etat.resolu.crit, tables: app.etat.resolu.damage_tables, certain: 78,
  });
  resultat.arme = {
    dans_la_barre: places().includes('arme'),
    maitrise: (document.getElementById('maitrise') || {}).value || null,
    titre: (ficheArme.querySelector('h4') || {}).textContent || null,
  };
  document.getElementById('horizon').value = '2';
  document.getElementById('horizon').dispatchEvent(new Event('input', { bubbles: true }));
  document.getElementById('calculer').click();
  await attendre(() => document.querySelector('#detailRotation .lancer[data-tour]'), 60000);
  resultat.arme.lancee = document.querySelectorAll('#detailRotation .lancer[data-sort="arme"]').length;
  resultat.copierRotation = Boolean(document.getElementById('copierDiscord'));
  // Les réglages de la Rotation se gardent : une session neuve, comme après un
  // redémarrage, retrouve les 2 tours réglés plus haut.
  const { reglagesRotation } = await import('/commun/reglages-rotation.js');
  resultat.reglagesGardes = reglagesRotation({}).horizon;
  // Les hypothèses du calcul : sous le tour 1, ou dépliables sous le total.
  resultat.remarques = [...document.querySelectorAll('#resumeRotation .hypotheses li, #detailRotation .note-tour')]
    .map((li) => li.textContent);

  // Les résistances de la cible : le moteur range ses éléments dans un autre
  // ordre que l'affichage, et 50 % Feu divisent par deux cette rotation Feu.
  const { versMoteur } = await import('/commun/resistances.js');
  const versLeMoteur = versMoteur({
    mode: 'elements',
    elements: { Neutral: 5, Earth: 4, Fire: 1, Water: 3, Air: 2 },
    fixes: { Neutral: 50, Earth: 40, Fire: 10, Water: 30, Air: 20 },
  }, false);
  resultat.ordreDesResistances = [versLeMoteur.resistance_percent, versLeMoteur.resistance_flat];
  const totalSans = texte('#resumeRotation .chiffre');
  document.querySelector('input[name="resistances"][value="elements"]').click();
  const feu = document.getElementById('res-Fire');
  feu.value = '50';
  feu.dispatchEvent(new Event('input', { bubbles: true }));
  document.getElementById('calculer').click();
  await attendre(() => !document.getElementById('panneau').classList.contains('perime')
    && texte('#resumeRotation .chiffre') !== totalSans, 60000);
  const contre = [...document.querySelectorAll('#resumeRotation dt')].find((dt) => dt.textContent === 'Contre');
  resultat.resistances = {
    sans: totalSans,
    avec: texte('#resumeRotation .chiffre'),
    contre: contre ? contre.nextElementSibling.textContent : null,
  };
  document.querySelector('input[name="resistances"][value="aucune"]').click();

  // Le sort qu'un objet ajoute à la barre, au deck de la Rotation : la Pelle
  // Fantomatique de l'Épée Nécronyx, chez un Crâ Feu.
  const objetsCra = Array(17).fill(0);
  objetsCra[8] = 19482;
  const craFeu = { class: 9, level: 200, items: objetsCra, invested: { intelligence: 400 } };
  app.etat.build = craFeu;
  app.etat.resolu = await appeler('resoudre', craFeu);
  await app.afficher('rotation');
  await pause(400);
  const fichePelle = document.createElement('div');
  fichePelle.innerHTML = ficheDeSort((app.etat.resolu.sorts_d_objets || [])[0] || {}, {
    critique: app.etat.resolu.crit, tables: app.etat.resolu.damage_tables, certain: 78,
  });
  resultat.sortDObjet = {
    dans_la_barre: places().includes('sort_d_objet_2056'),
    titre: (fichePelle.querySelector('h4') || {}).textContent || null,
  };

  // La fiche d'un objet au survol de son Dofus : le Dofus Ocre, son effet
  // spécial compté, et son attitude.
  objetsCra[11] = 7754;
  app.etat.resolu = await appeler('resoudre', craFeu);
  await app.afficher('equipement');
  await pause(400);
  const ocre = document.querySelector('[data-objet="d1"]');
  if (ocre) ocre.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
  await attendre(() => {
    const b = document.querySelector('.infobulle');
    return b && !b.hidden && b.querySelector('h4');
  }, 3000);
  const bulle = document.querySelector('.infobulle');
  resultat.ficheObjet = {
    titre: (bulle.querySelector('h4') || {}).textContent || null,
    statut: (bulle.querySelector('.statut') || {}).textContent || null,
    aussi: [...bulle.querySelectorAll('.section p')].map((p) => p.textContent).pop() || null,
  };

  // Les personnages : le build chargé, enregistré sous un nouveau personnage
  // depuis la barre du haut ; la barre le nomme, la page de gestion le range.
  const CLE_PERSOS = 'krozties.personnages';
  localStorage.removeItem(CLE_PERSOS);
  app.majIdentite();
  document.querySelector('#selecteurPerso .choix.enregistrer summary').click();
  await pause(100);
  document.getElementById('nomBuildNeuf').value = 'Essai';
  document.getElementById('nomPersoNeuf').value = 'Pyrus';
  document.getElementById('validerBuild').click();
  await pause(200);
  resultat.personnages = {
    barre: [...document.querySelectorAll('#selecteurPerso .valeur')].map((v) => v.textContent),
  };
  await app.afficher('personnages');
  await pause(300);
  resultat.personnages.cartes = document.querySelectorAll('.carte-perso').length;
  resultat.personnages.builds = [...document.querySelectorAll('.build-perso .quoi b')].map((b) => b.textContent);

  // La comparaison : un second build du même Crâ, puis les deux calculés avec
  // les réglages de la Rotation, côte à côte.
  const P = await import('/commun/personnages.js');
  const donneesPersos = P.lire();
  P.ajouterBuild(donneesPersos.personnages[0], {
    nom: 'Agilité', charge: { class: 9, level: 200, invested: { agility: 400 } },
  });
  P.ecrire(donneesPersos);
  await app.afficher('comparaison');
  document.getElementById('comparer').click();
  await attendre(() => document.querySelector('#resultatComparaison table'), 60000);
  const lignesComparees = [...document.querySelectorAll('#resultatComparaison table.comparaison')];
  const toursCompares = (app.etat.rotation && app.etat.rotation.horizon) || 7;
  resultat.comparaison = {
    builds: [...document.querySelectorAll('#buildA option:checked, #buildB option:checked')].map((o) => o.textContent),
    lignes: lignesComparees[0] ? lignesComparees[0].querySelectorAll('tbody tr').length >= 3 : false,
    ecarts: lignesComparees[0] ? [...lignesComparees[0].querySelectorAll('td.moins, td.plus')]
      .every((td) => /^[+\u2212]\d+,\d %$/.test(td.textContent)) : false,
    // Ce qui fait l'écart : une barre par source qui change, et sa raison.
    ecartParSort: document.querySelectorAll('#resultatComparaison rect.g-serie-1, #resultatComparaison rect.g-serie-2')
      .length > 0,
    // Le cumul : un point par tour et par build.
    cumul: document.querySelectorAll('#resultatComparaison circle.g-pt-1').length === toursCompares
      && document.querySelectorAll('#resultatComparaison circle.g-pt-2').length === toursCompares,
    copier: Boolean(document.getElementById('copierComparaison')),
  };
  // Un build importé sans être enregistré se compare aussi : il vient en
  // tête, choisi d'office pour A.
  P.oublierCourant();
  app.etat.build = { ...app.etat.build };
  await app.afficher('comparaison');
  const premierA = document.querySelector('#persoA option');
  resultat.comparaison.charge = premierA ? `${premierA.textContent}${premierA.selected ? ' (choisi)' : ''}` : null;

  // La date de lecture sur DofusBook, sous le nom du build ; la mise à jour,
  // qui relit DofusBook, n'existe que dans l'application de bureau.
  const datees = P.lire();
  Object.assign(datees.personnages[0].builds[0], {
    lien: 'https://d-bk.net/fr/d/XXXXX', lu_le: new Date(2026, 9, 15, 21, 40).toISOString(),
  });
  P.ecrire(datees);
  await app.afficher('personnages');
  await pause(200);
  resultat.miseAJourBuild = {
    date: texte('.build-perso .date-import'),
    boutons: document.querySelectorAll('[data-maj]').length,
  };

  // Un build copié sur un personnage d'une autre classe, depuis la carte qui
  // le reçoit : il prend sa classe et se charge aussitôt.
  const avecLyra = P.lire();
  const lyra = P.creerPersonnage(avecLyra, { nom: 'Lyra', classe: 21, niveau: 200 });
  P.ecrire(avecLyra);
  await app.afficher('personnages');
  await pause(200);
  const choixCopie = document.querySelector(`[data-copie="${lyra.id}"]`);
  const optionEssai = choixCopie && [...choixCopie.options].find((o) => o.textContent === 'Essai');
  if (optionEssai) choixCopie.value = optionEssai.value;
  const boutonCopie = document.querySelector(`[data-copier="${lyra.id}"]`);
  if (boutonCopie) boutonCopie.click();
  const copieDeLyra = () => (P.personnage(P.lire(), lyra.id) || { builds: [] }).builds[0];
  await attendre(() => copieDeLyra() && texte('#etatPersos') !== null
    && texte('#etatPersos').includes('copié'), 30000);
  resultat.copieBuild = {
    classe: copieDeLyra() ? copieDeLyra().charge.class : null,
    classeDofusbook: copieDeLyra() ? copieDeLyra().classe_dofusbook : null,
    barre: [...document.querySelectorAll('#selecteurPerso .valeur')].map((v) => v.textContent),
    message: texte('#etatPersos'),
  };
  // Sa lignée se choisit dans la barre et se garde avec le personnage.
  const ligneeOcre = document.querySelector('#selecteurPerso [data-lignee="16"]');
  if (ligneeOcre) ligneeOcre.click();
  await pause(300);
  resultat.copieBuild.lignee = {
    choix: document.querySelectorAll('#selecteurPerso [data-lignee]').length,
    barre: [...document.querySelectorAll('#selecteurPerso .valeur')].map((v) => v.textContent).pop(),
    gardee: (P.personnage(P.lire(), lyra.id) || {}).lignee,
  };
  // Le niveau de son sort ultime, 5 d'office, se choisit dans la même liste.
  const niveau3 = document.querySelector('#selecteurPerso input[name="niveauLignee"][value="3"]');
  if (niveau3) niveau3.click();
  await pause(300);
  resultat.copieBuild.niveau = {
    barre: [...document.querySelectorAll('#selecteurPerso .valeur')].map((v) => v.textContent).pop(),
    garde: (P.personnage(P.lire(), lyra.id) || {}).lignee_niveau,
  };
  // Parmi les sorts ultimes, la Rotation ne montre que celui de sa lignée.
  await app.afficher('rotation');
  await pause(300);
  const ULTIMES = ['Pic des Tempêtes', 'Piliers de la Terre', 'Cité Engloutie', 'Creuset Écarlate', "Tour d'Ivoire",
    'Royaume des Ombres'];
  document.getElementById('choisirSorts').click();
  resultat.copieBuild.ultimes = [...document.querySelectorAll('.fenetre-sorts .choix-sort')]
    .map((b) => b.getAttribute('aria-label').split(',')[0]).filter((n) => ULTIMES.includes(n));
  fenetreDesSorts('[data-fait=fermer]').click();
  localStorage.removeItem(CLE_PERSOS);

  // Sans bêta à calculer dans cette version, l'entête ne propose pas de donnée,
  // aucun bandeau ne parle de bêta, et la demander est refusé.
  let refusBeta = null;
  try {
    await appeler('donnee', { beta: true });
  } catch (e) {
    refusBeta = e.message;
  }
  resultat.donnee = {
    choix: document.getElementById('choixDonnee').hidden,
    bandeau: document.getElementById('bandeauBeta').hidden,
    refus: refusBeta,
  };

  // Un combat, geste par geste, sur le deck de la Rotation.
  {
    const build = { class: 4, level: 200, invested: { strength: 300 } };
    app.etat.build = build;
    app.etat.resolu = await appeler('resoudre', build);
    await app.afficher('rotation');
    await pause(300);
    const deck = ['truanderie', 'peur', 'piege_mortel', 'piege_sournois'];
    choisir(deck);
    app.etat.placement = null;
    await app.afficher('kroztools');
    const ouvrir = async (onglet) => { document.getElementById(`onglet-${onglet}`).click(); await pause(600); };
    await ouvrir('combat');

    const c = (sel) => document.querySelector(`.combat ${sel}`);
    const tous = (sel) => [...document.querySelectorAll(`.combat ${sel}`)];
    const dit = () => c('.dit').textContent;
    const journal = () => tous('.journal li').map((l) => l.textContent);
    const fait = async (nom) => { c(`[data-fait="${nom}"]`).click(); await pause(600); };
    const clavier = async (el, key, options = {}) => {
      el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...options }));
      await pause(600);
    };
    // La souris touche ce qui est vraiment sous elle, au milieu de la case ou de la pièce.
    const souris = (cible, types, pointerType = 'mouse') => {
      const r = c(cible.length === 1 ? `[data-piece="${cible}"] .prise` : `.sol [data-c="${cible}"]`).getBoundingClientRect();
      const [clientX, clientY] = [r.x + r.width / 2, r.y + r.height / 2];
      types.forEach((type) => document.elementFromPoint(clientX, clientY)
        .dispatchEvent(new PointerEvent(type, { bubbles: true, clientX, clientY, pointerType })));
    };
    const cliquer = async (cible) => { souris(cible, ['pointermove', 'click']); await pause(600); };
    const prendre = async (id) => { c(`#barreDuCombat [data-id="${id}"]`).click(); await pause(600); };
    const etiquettes = () => tous('.etiquette-de-combat').map((e) => [...e.querySelectorAll('text')].map((x) => x.textContent).join(' '));
    const points = () => c('.points').getAttribute('aria-label').replace(/\s/g, ' ');
    const suite = () => document.querySelector('.combat [data-repli="combat-suite"]');
    const combat = {};
    resultat.combat = combat;

    combat.ouvert = [texte('#onglet-combat .nom'), dit(), texte('.combat [data-fait=fin]'), tous('#barreDuCombat [data-id]').length,
      texte('.combat .non-compte').split(' : ')[0]];
    // La Rotation, déjà ouverte, a laissé ses écouteurs sur la page : un clic replie, un autre rouvre.
    combat.panneau = [];
    for (let i = 0; i < 3; i += 1) {
      suite().click();
      await pause(600);
      combat.panneau.push(c('.suite').classList.contains('repliee'));
    }
    await cliquer('V');
    combat.tenue = dit();
    await cliquer('-1,0');
    await fait('plus');
    await cliquer('1');
    await cliquer('2,1');
    combat.place = [app.etat.placement.lanceur, [...app.etat.placement.ennemis], texte('#nombreDEnnemis')];
    // Le menu d'un sort, resté ouvert, se ferme quand le combat commence.
    c('#barreDuCombat [data-id]').click();
    const menus = () => document.querySelectorAll('.menu-sort').length;
    combat.menuFerme = [menus()];
    await fait('fin');
    combat.menuFerme.push(menus());
    // À la largeur minimale de la fenêtre, les boutons se resserrent avant les places.
    const section = document.querySelector('.combat');
    section.style.width = '860px';
    combat.parRang = tous('#barreDuCombat [data-place]').filter((e, i, l) => e.offsetTop === l[0].offsetTop).length;
    section.style.width = '';
    combat.commence = [points(), texte('.combat .frise-du-combat .tour'), tous('.c.marche').length > 0, Boolean(c('.contour.marche')),
      ['plus', 'moins', 'sorts', 'annuler', 'recommencer'].map((nom) => c(`[data-fait="${nom}"]`).disabled)];
    // Aucun panneau ne couvre une case, et la fiche d'un sort laisse voir la barre.
    combat.degage = tous('.sol .c').every((el) => {
      const r = el.getBoundingClientRect();
      return c('.sol-de-combat').contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
    c('#barreDuCombat [data-id]').dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
    await pause(600);
    const bulle = document.querySelector('.infobulle');
    combat.fiche = [texte('.infobulle h4'), bulle.getBoundingClientRect().bottom < c('#barreDuCombat').getBoundingClientRect().top];
    bulle.hidden = true;
    // Le deuxième ennemi cache le milieu de la case du piège.
    await prendre('piege_sournois');
    await cliquer('1,0');
    await prendre('truanderie');
    souris('0', ['pointermove']);
    combat.annonce = etiquettes();
    await cliquer('0');
    // Un sort refusé repose celui qu'on tenait.
    await prendre('peur');
    await prendre('piege_mortel');
    combat.refuse = [dit(), app.etat.combat.main];
    await prendre('peur');
    await cliquer('3,0');
    combat.premierTour = [journal(), points()];
    await clavier(document.body, 'F1');
    const apres = journal().length;
    await clavier(document.body, 'z', { ctrlKey: true });
    combat.annule = [journal().length - apres, texte('.combat .frise-du-combat .tour')];
    await fait('fin');
    // Au clavier : un sort pris et reposé, puis trois cases à gauche de la dernière visée.
    await clavier(document.body, '1', { code: 'Digit1' });
    const enMain = app.etat.combat.main;
    await clavier(document.body, 'Escape');
    combat.touches = [enMain, app.etat.combat.main];
    const sol = c('.sol-de-combat');
    sol.focus();
    for (const key of ['ArrowLeft', 'ArrowLeft', 'ArrowLeft', 'Enter']) await clavier(sol, key);
    combat.marche = [journal().pop(), points()];
    const auMenuDe = async (piece, i) => {
      c(`[data-piece-de="${piece}"]`).click();
      const choix = [...document.querySelectorAll('.menu-sort [role=menuitem]')];
      choix[i].click();
      await pause(600);
      return choix.map((b) => b.textContent);
    };
    combat.menu = (await auMenuDe(1, 0)).slice(0, 1);
    const visee = suite().textContent;
    combat.menu.push(...await auMenuDe(1, 2));
    combat.retire = [journal().pop(), tous('[data-piece]').length, visee, suite().textContent];
    // Au doigt, le premier appui montre et le second joue.
    await prendre('truanderie');
    combat.doigt = [];
    for (let i = 0; i < 2; i += 1) {
      const avant = app.etat.combat.gestes.length;
      souris('0', ['pointerdown', 'pointerup', 'click'], 'touch');
      await pause(600);
      combat.doigt.push([app.etat.combat.gestes.length - avant, etiquettes().length]);
    }
    // Les dégâts affichés, et ceux du même combat demandé à part.
    const aPart = await appeler('combat', {
      requete: { ...build, deck, horizon: 3, placement: { lanceur: [-1, 0], visee: [0, 0], ennemis: [[0, 0], [2, 1]], damier: 15 } },
      gestes: app.etat.combat.gestes,
    });
    const coups = aPart.gestes.flatMap((g) => [...(g.coups || []), ...((g.debut || {}).coups || [])]);
    combat.total = [texte('.combat .totaux > div:nth-child(2) dd'), String(Math.round(coups.reduce((s, x) => s + x.degats, 0)))];
    // La meilleure suite se cherche au panneau déplié, et son bouton joue le premier geste.
    suite().click();
    await attendre(() => c('[data-fait=suivre]'), 30000);
    const joues = app.etat.combat.gestes.length;
    const montres = tous('.suite .icones .icone').length;
    await fait('suivre');
    suite().click();
    combat.suite = [montres > 0, app.etat.combat.gestes.length - joues];
    // Le combat attend pendant qu'on regarde ailleurs, même si la Rotation place ses
    // ennemis autrement ; un autre deck le recommence.
    const avant = journal();
    await ouvrir('vue');
    await app.afficher('rotation');
    await pause(300);
    const placer = async () => {
      document.getElementById('avecPlacement').click();
      await pause(300);
    };
    const poser = async () => {
      document.querySelector('#contenu .case[data-x="3"][data-y="3"]').dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await pause(300);
    };
    await placer();
    await poser();
    const poses = app.etat.placement.ennemis.length;
    await app.afficher('kroztools');
    await ouvrir('combat');
    combat.retrouve = [JSON.stringify(journal()) === JSON.stringify(avant), poses, tous('[data-piece]').length];
    await app.afficher('rotation');
    await pause(300);
    await poser();
    await placer();
    basculer('peur');
    await app.afficher('kroztools');
    await pause(600);
    combat.recommence = [dit(), texte('.combat [data-fait=fin]')];
    // Le calcul tombe, puis revient.
    const vraiFetch = window.fetch;
    window.fetch = (...a) => (String(a[0]).includes('/api/combat') ? Promise.reject(new Error('coupé')) : vraiFetch(...a));
    await fait('fin');
    combat.panne = [dit(), texte('.combat [data-fait=fin]')];
    window.fetch = vraiFetch;
    await fait('fin');
    combat.reprise = [dit(), texte('.combat [data-fait=fin]'), texte('.combat .frise-du-combat .tour')];
    // Une recherche qui répond après « Recommencer » ne sert pas au combat suivant.
    const cherchees = [];
    window.fetch = async (...a) => {
      if (!String(a[0]).includes('/api/suite')) return vraiFetch(...a);
      const ennemis = JSON.parse(a[1].body).requete.placement.ennemis.length;
      cherchees.push(ennemis);
      await pause(4000);
      return new Response(JSON.stringify({ gestes: [{ geste: 'marcher', case: [-2, 0], cout: 1 }], degats: 100 * ennemis, ensuite: 0 }));
    };
    suite().click();
    await pause(600);
    for (const nom of ['recommencer', 'plus', 'fin']) await fait(nom);
    await pause(10000);
    combat.recherche = [cherchees, texte('.combat .suite .gain b')];
    suite().click();
    // Sans aucune réponse encore, un clic sur le plateau laisse le message de la panne.
    window.fetch = (...a) => (String(a[0]).includes('/api/combat') ? Promise.reject(new Error('coupé')) : vraiFetch(...a));
    app.etat.combat = null;
    await app.afficher('kroztools');
    await pause(600);
    c('.sol [data-c="0,0"]').dispatchEvent(new PointerEvent('click', { bubbles: true, pointerType: 'mouse' }));
    await pause(600);
    combat.sansReponse = [dit()];
    window.fetch = vraiFetch;
    await fait('fin');
    combat.sansReponse.push(dit(), texte('.combat [data-fait=fin]'));
    // Sans équipement : une classe se choisit, et sa barre ne passe pas à la Rotation.
    const garde = [...app.etat.rotation.coches];
    Object.assign(app.etat, { build: null, resolu: null });
    await app.afficher('kroztools');
    await pause(600);
    combat.sansBuild = [document.querySelectorAll('#classeDuCombat option').length, tous('#barreDuCombat [data-id]').length > 10,
      JSON.stringify([...app.etat.rotation.coches]) === JSON.stringify(garde)];
  }
} catch (e) {
  erreurs.push(`exception : ${e.message}`);
}

const pre = document.createElement('pre');
pre.id = 'fumee';
pre.textContent = JSON.stringify(resultat);
document.body.appendChild(pre);
