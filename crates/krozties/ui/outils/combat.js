// Un combat joué sur un plateau : placer les pièces, lancer ses sorts, marcher, finir son tour.
// La page tient la liste des gestes et le serveur les rejoue à chaque appel : annuler, c'est ne
// plus envoyer le dernier.

import { brancherBarre, imageDuSort } from '../commun/barre.js';
import { memeCase } from '../commun/damier.js';
import { echapper, FR_ELEMENT, intervalle, nb, pluriel } from '../commun/format.js';
import { fermerLeMenu, ouvrirUnMenu } from '../commun/menu.js';
import { nonCompte } from '../commun/non-compte.js';
import { placementDe } from '../commun/placement-rotation.js';
import { chargerCartes, choisir, garderLeSol, plateauActif, pourLeServeur, recaler, selecteur } from '../commun/plateaux.js';
import { brancherRepli, classeRepli, titreRepliable } from '../commun/repli.js';
import { preparer } from '../commun/requete.js';
import { decrire } from '../commun/resistances.js';
import { caseDe, cleDe, contour, creerScene, marque, nappe, silhouette, trajet } from '../commun/scene.js';

/// Où le bouton + pose ses ennemis, sans qu'un en cache un autre ; il n'en pose pas plus.
const PLACES = [[0, 0], [-1, 4], [3, -2], [2, 3], [-1, -4], [5, 1], [-4, 6], [1, -6]];
/// Le temps laissé au joueur avant de chercher la meilleure suite, en millisecondes.
const REPIT = 250;
const PARTS = 4;
const ETATS = 2;
/// Les touches du premier rang de la barre.
const TOUCHES = ['Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6', 'Digit7', 'Digit8', 'Digit9', 'Digit0', 'Minus', 'Equal'];
/// Ce que dit la couleur d'une case, du plus discret au plus fort.
const ZONES = ['masquee', 'portee', 'marche', 'chemin', 'tir', 'vise'];
const TEINTES = { Earth: 'terre', Fire: 'feu', Water: 'eau', Air: 'air', Neutral: 'neutre' };

const COEUR = 'M36 62 C12 46 3 34 3 20 C3 9 11 3 20 3 C27 3 33 7 36 12 C39 7 45 3 52 3 C61 3 69 9 69 20 C69 34 60 46 36 62 Z';
const ETOILE = 'M24 3 L30 17 L45 18 L34 28 L37 43 L24 35 L11 43 L14 28 L3 18 L18 17 Z';
const LOSANGE = 'M24 2 L45 23 L24 44 L3 23 Z';

/// Le lanceur, parmi les pièces ; un ennemi est son rang.
const MOI = 'V';
const nomDe = (id) => (id === MOI ? 'Vous' : `Ennemi ${id + 1}`);
const moins = (v) => `−${nb(Math.round(v))}`;
const somme = (coups) => coups.reduce((t, c) => t + c.degats, 0);
const enTours = (n) => `${n} ${pluriel(n, 'tour')}`;

/// Pourquoi un geste ne se fait pas.
function refusEnClair(r) {
  switch (r.motif) {
    case 'pa': return `${r.cout} PA, il en reste ${r.reste}`;
    case 'par_tour': return `${r.limite} par tour`;
    case 'par_cible': return `${r.limite} par cible`;
    case 'relance': return `Relance dans ${enTours(r.tours)}`;
    case 'en_attente': return 'Déjà en attente ici';
    case 'condition': return 'Conditions non remplies';
    case 'case_occupee': return 'Case occupée';
    case 'case_vide': return 'Case vide';
    case 'case_piegee': return 'Un piège est déjà là';
    case 'hors_de_marche': return `${r.reste} PM restants`;
    case 'dernier_tour': return `${r.limite} tours au plus`;
    case 'trop_loin': return 'Hors de portée';
    case 'trop_pres': return 'Trop près';
    case 'hors_axe': return "Pas dans l'axe";
    case 'hors_vue': return 'Pas de ligne de vue';
    case 'hors_sol': return 'Hors du plateau';
    default: return r.texte || 'Impossible ici';
  }
}

export async function rendre(cible, etat, { appeler }) {
  await chargerCartes(etat, appeler);
  const classes = ((etat.classes && etat.classes.classes) || []).filter((c) => (c.spells || []).length);
  const F = etat.combat || (etat.combat = { phase: 'placement', gestes: [], main: null, vise: null });

  // Sans équipement, la classe choisie se joue avec ses dégâts de base, et sa barre ne passe
  // pas à la Rotation du prochain build.
  let { build, resolu } = etat;
  let source = etat;
  if (!resolu) {
    if (!classes.length) {
      cible.innerHTML = `<p class="aide">${echapper(etat.refusCatalogue || 'Les sorts ne sont pas chargés.')}</p>`;
      return;
    }
    if (!classes.some((c) => c.id === etat.zonesClasse)) etat.zonesClasse = classes[0].id;
    build = { class: etat.zonesClasse, level: 200 };
    resolu = { ...await appeler('resoudre', build), dominant: Object.values(FR_ELEMENT) };
    source = Object.assign(Object.create(etat), { rotation: F.sansBuild });
  }
  const prep = preparer(source, { build, resolu });
  if (source !== etat) F.sansBuild = source.rotation;
  const parId = new Map(prep.sorts.map((s) => [s.id, s]));
  const placement = placementDe(etat);
  /// La requête d'un combat : toutes les invocations de la barre se lancent à la main.
  const requete = (extra) => prep.requete({ invocations_de_classe: true, invocations_communes: true, ...extra });

  /// Ce qui change le calcul, hors des pièces et de ce que seule la Rotation lit : un combat
  /// commencé avec d'autres réglages ne reprend pas. Triés : l'ordre des clés ne compte pas.
  const reglages = () => JSON.stringify(Object.entries(requete({
    placement: null, targets: 1, horizon: 1, exhaustif: false, etalement: 0, pm_depenses: 0, position: 'libre', poussees_bloquees: true,
  })).sort());
  let avis = '';
  if (F.phase === 'combat' && F.reglages !== reglages()) {
    Object.assign(F, { phase: 'placement', gestes: [], main: null, vise: null });
    avis = 'Votre build ou vos réglages ont changé : le combat recommence.';
  }
  const enJeu = () => F.phase === 'combat';
  let plateau = enJeu() ? F.plateau : plateauActif(etat);

  cible.innerHTML = `
    <section class="combat en-jeu" aria-label="Combat" aria-live="off">
      <div class="reglages-du-combat">
        ${etat.resolu ? '' : `<label>Classe <select id="classeDuCombat">${[...classes]
    .sort((a, b) => a.label.localeCompare(b.label, 'fr')).map((c) => `<option value="${c.id}"${
    c.id === build.class ? ' selected' : ''}>${echapper(c.label)}</option>`).join('')}</select></label>`}
        ${selecteur('plateauDuCombat', enJeu() ? { ...etat, plateau: F.choix } : etat, true, true)}
        <div class="pas"><span>Ennemis</span>
          <button type="button" class="action discret" data-fait="moins" aria-label="Un ennemi de moins">−</button>
          <b id="nombreDEnnemis"></b>
          <button type="button" class="action discret" data-fait="plus" aria-label="Un ennemi de plus">+</button></div>
        <button type="button" class="action discret" data-fait="sorts">Sorts</button>
        <button type="button" class="action discret" data-fait="recommencer">Recommencer</button>
      </div>
      <p class="dit" role="status"></p>
      <div class="scene">
        <div class="plateau-du-combat"></div>
        <div class="frise-du-combat" role="group" aria-label="Combattants"></div>
        <section class="carte coin degats${classeRepli(etat, 'combat-degats')}">
          ${titreRepliable(etat, 'combat-degats', 'Dégâts')}<div class="corps"></div></section>
        <section class="carte coin droite suite${classeRepli(etat, 'combat-suite')}">
          ${titreRepliable(etat, 'combat-suite', 'Meilleure suite')}<div class="corps"></div></section>
        <section class="carte coin bas journal${classeRepli(etat, 'combat-journal')}">
          ${titreRepliable(etat, 'combat-journal', 'Journal')}<div class="corps" tabindex="0" role="log" aria-label="Journal" aria-live="off"></div></section>
      </div>
      <div class="hud">
        <div class="points" role="img"></div>
        <div class="cadre-places"><div id="barreDuCombat"></div></div>
        <div class="fin">
          <button type="button" class="action fort" data-fait="fin"></button>
          <button type="button" class="action discret" data-fait="annuler">Annuler</button></div>
      </div>
      <p class="non-compte">${echapper(nonCompte(build.class))}</p>
      <p class="lecture" role="status"></p>
      <p class="lecture" id="touchesDuPlateau">Flèches pour changer de case, Entrée pour jouer.</p>
    </section>`;
  const section = cible.firstElementChild;
  const $ = (s) => section.querySelector(s);
  $('.degats button').dataset.infobulle = 'Dégâts moyens, coups critiques compris.';

  /// La dernière réponse du serveur, et la meilleure suite qui en part.
  let vue = null;
  let suite = null;
  let survol = null;
  /// La pièce qui attend sa case.
  let tenue = null;
  let panne = null;

  const ennemis = () => vue.ennemis.map((e, id) => ({ ...e, id, rang: id + 1 })).filter((e) => e.case);
  const pieces = () => [{ id: MOI, case: vue.lanceur.case },
    ...ennemis().map((e) => ({ id: e.id, rang: e.rang, case: e.case, portee: e.porte }))];
  const pieceEn = (c) => (pieces().find((p) => !p.portee && memeCase(p.case, c)) || {}).id;
  const sortDuServeur = (id) => vue.sorts.find((s) => s.id === id);
  const enMain = () => (F.main && vue.en_main && vue.en_main.sort === F.main ? vue.en_main : null);

  // ------------------------------------------------------------------ ce qui s'écrit

  const dire = (texte) => { $('.dit').textContent = texte; };
  const annoncer = (texte) => { $('.lecture').textContent = texte; };

  /// La couleur d'une source qui ne frappe que dans un élément.
  function teinteDe(source) {
    const table = (resolu.damage_tables || {})[source];
    const s = parId.get(source);
    const elements = table && table.length ? (table[table.length - 1].by_element || []).map((e) => e.element)
      : (s && !(s.orientation || {}).meilleur && (s.orientation || {}).elements) || [];
    return elements.length === 1 ? TEINTES[elements[0]] : '';
  }

  const nomDeSource = (id) => (vue.sources[id] || {}).nom || (parId.get(id) || {}).name || '';
  const iconeDe = (s) => (s && (s.icone_objet || s.dofusdb_id)
    ? `<img src="${s.icone_objet ? `objets/${echapper(s.icone_objet)}.webp` : `icons/${s.dofusdb_id}.png`}" alt="">` : '');
  const iconeDuSort = (id, nom) => `<span class="icone" data-sort="${echapper(id)}" role="img" aria-label="${echapper(nom)}">${
    parId.has(id) ? imageDuSort(parId.get(id)) : iconeDe(vue.sources[id])}</span>`;

  /// Les dégâts de chaque tour, geste par geste : ceux de la fin d'un tour sont à lui, ceux du
  /// début au suivant.
  function parTour() {
    const tours = [{ n: 1, gestes: [{ debut: true, fait: vue.ouverture }] }];
    vue.gestes.forEach((g) => {
      tours[tours.length - 1].gestes.push({ g, fait: g });
      if (g.geste === 'fin_de_tour') tours.push({ n: g.tour + 1, gestes: [{ debut: true, fait: g.debut }] });
    });
    tours.forEach((t) => { t.coups = t.gestes.flatMap(({ fait }) => (fait && fait.coups) || []); });
    return tours;
  }

  function dessinerDegats(tours) {
    const tous = tours.flatMap((t) => t.coups);
    const parSource = new Map();
    tous.forEach((c) => parSource.set(c.source, (parSource.get(c.source) || 0) + c.degats));
    const parts = [...parSource].sort((a, b) => b[1] - a[1]).slice(0, PARTS);
    const total = somme(tous);
    const finis = tours.length > 1 ? tours.slice(0, -1) : tours;
    $('.degats .corps').innerHTML = `<dl class="totaux">
      ${[['Ce tour', somme(tours[tours.length - 1].coups)], ['Combat', total], ['Par tour', somme(finis.flatMap((t) => t.coups)) / finis.length]]
    .map(([nom, v]) => `<div><dt>${nom}</dt><dd>${nb(Math.round(v))}</dd></div>`).join('')}</dl>
      ${parts.length ? `<ul class="parts">${parts.map(([id, d]) => `<li>${iconeDuSort(id, nomDeSource(id))}
        <i style="width:${(d / parts[0][1]) * 100}%"></i><span>${nb(Math.round(d))}</span></li>`).join('')}</ul>` : ''}`;
  }

  const coupsEnClair = (coups, sauf) => {
    const lignes = new Map();
    coups.forEach((c) => {
      const cle = `${c.ennemi}/${c.source}`;
      const l = lignes.get(cle) || { ennemi: c.ennemi, source: c.source, degats: 0 };
      l.degats += c.degats;
      lignes.set(cle, l);
    });
    return [...lignes.values()].map((l) => ({
      debut: `${nomDe(l.ennemi)} : `, valeur: moins(l.degats), teinte: teinteDe(l.source),
      fin: l.source === sauf ? '' : ` ${nomDeSource(l.source)}`,
    }));
  };

  /// Ce qu'un geste a fait, en lignes du journal.
  function lignesDuGeste({ g, fait }) {
    const lignes = [];
    if (g && g.geste === 'lancer') lignes.push({ debut: 'Vous lancez ', valeur: (parId.get(g.sort) || {}).name || g.nom });
    if (g && g.geste === 'marcher') lignes.push({ debut: `Vous marchez, ${g.cout} PM` });
    if (g && g.geste === 'placer') lignes.push({ debut: `${g.ennemi == null ? 'Vous' : nomDe(g.ennemi)}, à une autre case` });
    if (g && g.geste === 'retirer') lignes.push({ debut: `${nomDe(g.ennemi)} retiré` });
    lignes.push(...coupsEnClair((fait && fait.coups) || [], g && g.sort));
    if (fait && fait.au_hasard) lignes.push({ debut: 'Effet au hasard non joué' });
    return lignes;
  }

  function dessinerJournal(tours) {
    const ligne = ({ debut, valeur, teinte, fin }) => `<li>${echapper(debut)}${
      valeur ? `<b class="${teinte || ''}">${echapper(valeur)}</b>` : ''}${fin ? `<span>${echapper(fin)}</span>` : ''}</li>`;
    const corps = $('.journal .corps');
    corps.innerHTML = enJeu() ? `<ul>${tours.map((t) => `<li class="tour">Tour ${t.n}</li>${
      t.gestes.flatMap(lignesDuGeste).map(ligne).join('')}`).join('')}</ul>` : '';
    corps.scrollTop = corps.scrollHeight;
  }

  function dessinerPoints() {
    const { pa, pm, vie } = vue;
    const points = $('.points');
    points.setAttribute('aria-label', `${nb(vie)} points de vie, ${pa.reste} PA, ${pm.reste} PM`);
    points.innerHTML = `<svg class="vie" viewBox="0 0 72 64"><path d="${COEUR}"/><text x="36" y="34">${nb(vie)}</text></svg>
      <svg class="pa" viewBox="0 0 48 47"><path d="${ETOILE}"/><text x="24" y="31">${pa.reste}</text></svg>
      <svg class="pm" viewBox="0 0 48 47"><path d="${LOSANGE}"/><text x="24" y="29">${pm.reste}</text></svg>`;
  }

  const etatEnClair = (e) => `${e.nom}${e.valeur > 1 ? ` : ${e.valeur}` : ''}${e.tours ? `, ${enTours(e.tours)}` : ''}`;
  const effetEnClair = (e) => {
    const signe = (v) => (v > 0 ? `+${v}` : `−${-v}`);
    const quoi = [e.pm && `${signe(e.pm)} PM`, e.portee && `${signe(e.portee)} Portée`].filter(Boolean).join(', ');
    return `${e.nom}${quoi ? ` : ${quoi}` : ''}${e.attente ? `, dans ${enTours(e.attente)}` : e.tours ? `, ${enTours(e.tours)}` : ''}`;
  };

  function portrait(id, porte, lignes, dessin) {
    const avecIcone = porte.filter((e) => iconeDe(e));
    const montres = avecIcone.slice(0, ETATS);
    const reste = porte.length - montres.length;
    return `<button type="button" class="portrait ${id === MOI ? 'moi' : 'ennemi'}${F.vise === id ? ' vise' : ''}" data-piece-de="${id}"
      aria-haspopup="menu" aria-label="${echapper(lignes.join(', '))}" data-infobulle="${echapper(lignes.join('\n'))}">
      <span class="cadre">${dessin}</span><span class="etats">${montres.map(iconeDe).join('')}${
  reste ? `<small>+${reste}</small>` : ''}</span></button>`;
  }

  function dessinerFrise() {
    const frise = $('.frise-du-combat');
    const actif = frise.contains(document.activeElement) ? document.activeElement.dataset.pieceDe : null;
    const contre = decrire(requete());
    const { lanceur } = vue;
    frise.innerHTML = `<div class="tour"><span>Tour</span><b>${vue.tour}</b></div>
      ${portrait(MOI, [...lanceur.etats, ...lanceur.effets.filter((e) => !lanceur.etats.some((x) => x.nom === e.nom))],
    ['Vous', ...lanceur.etats.map(etatEnClair), ...lanceur.effets.map(effetEnClair)],
    `<svg viewBox="-22 -44 44 44"><g transform="translate(0,8) scale(1.15)">${silhouette}</g></svg>`)}
      ${ennemis().map((e) => portrait(e.id, e.etats,
    [`${nomDe(e.id)}, ${nb(Math.round(e.degats))} subis`, ...(contre ? [`Résistances : ${contre}`] : []), ...e.etats.map(etatEnClair)],
    `<img src="plateau/poutch.png" alt=""><b>${e.rang}</b>`)).join('')}`;
    if (actif !== null) (frise.querySelector(`[data-piece-de="${actif}"]`) || frise.querySelector('button')).focus();
  }

  function dessinerCommandes() {
    const nombre = enJeu() && vue ? ennemis().length : placement.ennemis.length;
    $('#nombreDEnnemis').textContent = nombre;
    const sans = (s, non) => { $(s).disabled = non; };
    section.querySelectorAll('.reglages-du-combat select').forEach((s) => { s.disabled = enJeu(); });
    sans('[data-fait="plus"]', enJeu() || nombre >= PLACES.length);
    sans('[data-fait="moins"]', enJeu() || nombre <= 1);
    sans('[data-fait="sorts"]', enJeu());
    sans('[data-fait="recommencer"]', !enJeu());
    sans('[data-fait="annuler"]', !F.gestes.length);
    sans('[data-fait="fin"]', !panne && !enJeu() && !barre.nombre());
    $('[data-fait="fin"]').textContent = panne ? 'Réessayer' : enJeu() ? 'Fin de tour' : 'Prêt';
    section.classList.toggle('en-combat', enJeu());
  }

  /// La consigne du moment.
  function consigne() {
    if (tenue !== null) return `Choisissez la case : ${nomDe(tenue)}.`;
    if (enJeu()) return '';
    return barre.nombre() ? 'Cliquez sur une pièce, puis sur sa case.' : 'Choisissez au moins un sort.';
  }

  // ------------------------------------------------------------------ le plateau

  const scene = creerScene($('.plateau-du-combat'), {
    surClic: (c, { doigt }) => {
      if (!vue) return;
      // Au doigt, le premier appui montre et le second joue.
      if (doigt && !memeCase(c, survol)) { survol = c; peindre(); return; }
      if (doigt) survol = null;
      faire(() => cliquer(c));
    },
    surSurvol: (c, { clavier }) => {
      survol = c;
      peindre();
      if (clavier && c && vue) annoncer(caseEnClair(c));
    },
    // Une pièce laisse la main à la case qu'elle cache quand le geste ne se fait que là.
    derriere: (piece, sol) => {
      if (tenue !== null) return pieceEn(sol) === undefined ? sol : piece;
      const main = enJeu() && enMain();
      const part = (c) => { const v = main.vises[cleDe(c)]; return v && !v.refus; };
      return main && !part(piece) && part(sol) ? sol : piece;
    },
  });

  const ligne = (texte, classe = '') => ({ texte, classe });

  /// Ce que le sort en main ferait sur cette case, en étiquettes.
  function apercu(main, c) {
    const cle = cleDe(c);
    const v = main.vises[cle];
    const refus = v ? v.refus : main.refuses[cle] || (main.masquees.some((m) => memeCase(m, c)) && { motif: 'hors_vue' });
    if (refus) return [{ case: c, tete: pieceEn(c) !== undefined, lignes: [ligne(refusEnClair(refus))] }];
    if (!v) return [];
    return v.degats.map(({ ennemi, degats, normal }) => ({
      case: vue.ennemis[ennemi].case,
      lignes: [ligne(nomDe(ennemi)), ligne(moins(degats), teinteDe(main.sort)),
        ...(normal[0] === normal[1] ? [] : [ligne(intervalle(normal))])],
    }));
  }

  /// Ce qu'une case porte, sans sort en main.
  function surLaCase(c) {
    const id = pieceEn(c);
    if (id === MOI) return [];
    if (id !== undefined) return [{ case: c, lignes: [ligne(nomDe(id)), ligne(`${nb(Math.round(vue.ennemis[id].degats))} subis`)] }];
    const noms = [...vue.pieges, ...vue.sol].filter((p) => memeCase(p.case, c) && p.nom)
      .map((p) => ligne(`${p.nom}${p.tours ? `, ${enTours(p.tours)}` : ''}`));
    const pas = enJeu() && vue.marche.find((m) => memeCase(m.case, c));
    return noms.length || pas ? [{ case: c, tete: false, lignes: [...noms, ...(pas ? [ligne(`${pas.chemin.length} PM`)] : [])] }] : [];
  }

  function caseEnClair(c) {
    const main = enMain();
    const lu = (main ? apercu(main, c) : surLaCase(c)).flatMap((e) => e.lignes.map((l) => l.texte)).join(', ');
    return `${c[0]}, ${c[1]}${lu ? ` : ${lu}` : ''}`;
  }

  function peindre() {
    if (!vue) return;
    const main = enJeu() && tenue === null ? enMain() : null;
    const c = survol;
    const teintes = new Map();
    const teindre = (cases, classe) => cases.forEach((k) => teintes.set(cleDe(k), classe));
    const v = main && c && main.vises[cleDe(c)];
    let dessous = [...vue.sol.map((s) => nappe(s.zone, s.differe ? 'differe' : 'glyphe', s.case, `icons/${s.dofusdb_id}.png`)),
      ...vue.pieges.map((p) => nappe(p.zone, 'piege', p.case, `icons/${p.dofusdb_id}.png`))].join('');
    let dessus = '';
    let etiquettes = [];

    if (main) {
      teindre(main.masquees, 'masquee');
      teindre(main.a_portee, 'portee');
      Object.entries(main.vises).forEach(([cle, x]) => {
        const surUnEnnemi = ennemis().some((e) => cleDe(e.case) === cle);
        if (!x.refus && (x.degats.length || x.deplacements.length || surUnEnnemi)) teintes.set(cle, 'tir');
      });
      if (c) etiquettes = apercu(main, c);
      if (v && !v.refus) {
        teindre(v.zone, 'vise');
        teintes.set(cleDe(c), 'vise');
        const arrivees = new Map();
        v.deplacements.forEach((d) => {
          dessus += trajet(d);
          arrivees.set(d.ennemi === null ? MOI : d.ennemi, d.cases[d.cases.length - 1]);
        });
        // Deux pièces qui s'échangent se lisent à leur trajet.
        arrivees.forEach((k, id) => { if (k && pieceEn(k) === undefined) dessus += scene.ombre({ id, rang: id + 1 }, k); });
      }
    } else if (tenue !== null) {
      const p = pieces().find((x) => x.id === tenue);
      if (p) dessous += marque(p.case, 'repere');
      if (c && plateau.estSol(c) && pieceEn(c) === undefined) dessus += scene.ombre({ id: tenue, rang: tenue + 1 }, c);
    } else {
      if (enJeu()) {
        teindre(vue.marche.map((m) => m.case), 'marche');
        const pas = c && vue.marche.find((m) => memeCase(m.case, c));
        if (pas) teindre(pas.chemin, 'chemin');
        const premier = suite && suite.gestes[0];
        if (premier) dessous += marque(premier.case, 'conseil');
      }
      if (c) etiquettes = surLaCase(c);
      if (c && pieceEn(c) !== undefined) dessous += marque(c, 'repere');
    }
    scene.teindre((cle) => teintes.get(cle));
    const zones = ZONES.map((classe) => [classe, [...teintes].filter(([, x]) => x === classe).map(([cle]) => caseDe(cle))]);
    scene.dessous(zones.map(([classe, cases]) => (cases.length ? contour(cases, classe) : '')).join('') + dessous);
    scene.dessus(dessus + scene.etiqueter(etiquettes));
  }

  /// Les panneaux sont posés sur la scène, et non sous elle.
  const enPlein = () => getComputedStyle($('.coin')).position === 'absolute';

  /// Ce que les panneaux prennent au plateau, à leur plus grande hauteur : il ne bouge pas
  /// quand ils se remplissent.
  function obstacles() {
    const v = $('.plateau-du-combat').getBoundingClientRect();
    return [...section.querySelectorAll('.coin, .frise-du-combat')].map((p) => {
      const r = p.getBoundingClientRect();
      const h = p.classList.contains('repliee') ? 44 : parseFloat(getComputedStyle(p).maxHeight) || r.height;
      const haut = (p.classList.contains('bas') ? r.bottom - h : r.top) - v.top;
      return [r.left - v.left, haut, r.right - v.left, haut + h];
    });
  }

  function cadrer() {
    if (!vue) return;
    let tient = false;
    if (enPlein()) tient = scene.cadrer(obstacles());
    else {
      // La page défile : les sorts restent en bas de l'écran, au-dessus du rail.
      const rail = document.getElementById('rail');
      const bas = getComputedStyle(rail).position === 'fixed' ? rail.offsetHeight : 0;
      const hud = $('.hud').offsetHeight;
      section.style.setProperty('--rail', `${bas}px`);
      section.style.setProperty('--hud', `${hud}px`);
      scene.cadrer(null, document.getElementById('contenu').clientHeight - bas - hud - 16);
    }
    if (!tient) scene.centrer(vue.lanceur.case);
    peindre();
  }

  // ------------------------------------------------------------------ jouer

  /// Un geste après l'autre, chacun sur ce que le précédent a laissé.
  let file = Promise.resolve();
  function faire(action) {
    file = file.then(() => (section.isConnected ? action() : null)).catch((e) => {
      panne = e.message || String(e);
      dire(`Le calcul n'a pas abouti : ${panne}`);
      dessinerCommandes();
    });
    return file;
  }

  // Une copie : la Rotation déplace les mêmes pièces.
  const requeteDuPlacement = () => requete({
    placement: { lanceur: placement.lanceur, visee: placement.ennemis[0], ennemis: [...placement.ennemis], ...pourLeServeur(plateau) },
    targets: placement.ennemis.length,
  });

  const demander = (gestes, main) => appeler('combat', {
    requete: enJeu() ? F.requete : requeteDuPlacement(), gestes, en_main: main,
  });

  /// Montre où en est le combat. `faits` : ce que le dernier geste vient de faire.
  function montrer(reponse, { faits = null, doux = true } = {}) {
    vue = reponse;
    panne = null;
    const tours = parTour();
    scene.poser(pieces(), { faits, doux });
    dessinerPoints();
    dessinerFrise();
    dessinerDegats(tours);
    dessinerJournal(tours);
    barre.dessiner();
    dessinerCommandes();
    dire(consigne());
    peindre();
  }

  /// Redemande la partie telle qu'elle est.
  async function rejouer(options) {
    montrer(await demander(F.gestes, F.main), options);
    chercherLaSuite();
  }

  async function jouer(geste) {
    const gestes = [...F.gestes, geste];
    const r = await demander(gestes, F.main);
    if (r.refus) { dire(`${refusEnClair(r.refus)}.`); return; }
    F.gestes = gestes;
    // Le sort reste en main tant qu'il peut repartir.
    const s = F.main && r.sorts.find((x) => x.id === F.main);
    if (!s || s.refus || geste.geste !== 'lancer') F.main = null;
    if (geste.geste === 'retirer' && F.vise === geste.ennemi) F.vise = null;
    const fait = r.gestes[r.gestes.length - 1];
    montrer(r, { faits: [fait, ...(fait.debut ? [fait.debut] : [])] });
    annoncer([{ g: fait, fait }, ...(fait.debut ? [{ fait: fait.debut }] : [])].flatMap(lignesDuGeste)
      .map((l) => `${l.debut}${l.valeur || ''}${l.fin || ''}`).join('. ') || `Tour ${r.tour}`);
    chercherLaSuite();
  }

  async function prendre(id) {
    tenue = null;
    const s = sortDuServeur(id);
    const refus = F.main !== id && s && s.refus;
    F.main = refus || F.main === id ? null : id;
    vue = await demander(F.gestes, F.main);
    barre.dessiner();
    dire(refus ? `${s.nom} : ${refusEnClair(refus)}.` : consigne());
    peindre();
  }

  function cliquer(c) {
    if (tenue !== null) return poserLaPiece(c);
    const main = enJeu() && enMain();
    const id = pieceEn(c);
    if (main) {
      const cle = cleDe(c);
      const v = main.vises[cle];
      if (v && !v.refus) {
        if (v.facons) return choisirLaFacon(c, v.facons);
        return jouer({ geste: 'lancer', sort: main.sort, case: c });
      }
      const refus = v ? v.refus : main.refuses[cle];
      if (refus) dire(`${refusEnClair(refus)}.`);
      else if (main.masquees.some((m) => memeCase(m, c))) dire('Pas de ligne de vue.');
      else return prendre(main.sort);
      return null;
    }
    if (id !== undefined) return enJeu() ? ouvrirLeMenu(id, scene.ancre(id)) : tenir(id);
    if (enJeu() && vue.marche.some((m) => memeCase(m.case, c))) return jouer({ geste: 'marcher', case: c });
    return null;
  }

  /// Un sort qui part de deux façons sur la même case.
  function choisirLaFacon(c, facons) {
    const s = F.main;
    const occupant = pieceEn(c);
    ouvrirUnMenu(occupant !== undefined ? scene.ancre(occupant) : $('.plateau-du-combat [data-c].vise'), 'Façon de lancer',
      facons.map((facon) => ({ texte: facon, fait: () => faire(() => jouer({ geste: 'lancer', sort: s, case: c, facon })) })),
      { tenue: 'en-jeu', fin: () => scene.viser(c) });
  }

  function tenir(id) {
    tenue = tenue === id ? null : id;
    dire(consigne());
    peindre();
  }

  async function poserLaPiece(c) {
    const id = tenue;
    if (pieceEn(c) === id) { tenir(id); return; }
    if (enJeu()) {
      tenue = null;
      await jouer({ geste: 'placer', ...(id === MOI ? {} : { ennemi: id }), case: c });
      peindre();
      return;
    }
    const autre = pieceEn(c);
    if (autre !== undefined) { tenue = null; tenir(autre); return; }
    tenue = null;
    if (id === MOI) placement.lanceur = c;
    else placement.ennemis[id] = c;
    await rejouer();
  }

  function ouvrirLeMenu(id, ancre) {
    fermerLeMenu();
    const choix = [{ texte: 'Déplacer', fait: () => tenir(id) }];
    if (id !== MOI) {
      if (ennemis().length > 1) {
        choix.unshift(F.vise === id
          ? { texte: 'Viser tous les ennemis', fait: () => viser(null) }
          : { texte: 'Viser dans la meilleure suite', fait: () => viser(id) });
      }
      choix.push({ texte: 'Retirer du combat', fait: () => faire(() => jouer({ geste: 'retirer', ennemi: id })) });
    }
    const duPlateau = Boolean(ancre.closest('svg.sol-de-combat'));
    ouvrirUnMenu(ancre, nomDe(id), choix, {
      tenue: 'en-jeu', fin: () => { if (duPlateau) scene.viser(pieces().find((p) => p.id === id).case); },
    });
  }

  function viser(id) {
    F.vise = id;
    dessinerFrise();
    chercherLaSuite();
  }

  const GESTES = {
    sorts: () => barre.ouvrir(),
    plus: () => {
      const prises = [placement.lanceur, ...placement.ennemis];
      const place = PLACES.find((c) => plateau.estSol(c) && !prises.some((k) => memeCase(k, c)));
      placement.ennemis.push(place || recaler([0, 0], plateau, prises));
      tenue = null;
      return faire(async () => { await rejouer(); cadrer(); });
    },
    moins: () => {
      placement.ennemis.pop();
      tenue = null;
      return faire(async () => { await rejouer(); cadrer(); });
    },
    fin: () => faire(() => {
      if (panne) return vue ? rejouer() : dresser();
      if (enJeu()) return jouer({ geste: 'fin_de_tour' });
      fermerLeMenu();
      tenue = null;
      Object.assign(F, {
        requete: requeteDuPlacement(), reglages: reglages(), plateau, choix: { ...etat.plateau },
        phase: 'combat', gestes: [], main: null, vise: null,
      });
      if (!enPlein()) $('.plateau-du-combat').scrollIntoView();
      return rejouer();
    }),
    annuler: () => faire(() => {
      F.gestes = F.gestes.slice(0, -1);
      F.main = null;
      tenue = null;
      return rejouer();
    }),
    recommencer: () => faire(async () => {
      Object.assign(F, { phase: 'placement', gestes: [], main: null, vise: null });
      tenue = null;
      await dresser();
    }),
    suivre: () => faire(() => {
      const g = suite && suite.gestes[0];
      if (!g) return null;
      F.main = null;
      return jouer(g.geste === 'marcher' ? { geste: 'marcher', case: g.case }
        : { geste: 'lancer', sort: g.sort, case: g.case, ...(g.facon ? { facon: g.facon } : {}) });
    }),
  };

  // ------------------------------------------------------------------ la meilleure suite

  let recherche = null;
  let attente = null;

  /// Cherche ce qu'il reste de mieux à jouer : une recherche à la fois, et la dernière seule
  /// s'affiche.
  function chercherLaSuite() {
    suite = null;
    clearTimeout(attente);
    dessinerLaSuite();
    peindre();
    if (enJeu() && !estRepliee()) attente = setTimeout(lancerLaRecherche, REPIT);
  }

  const estRepliee = () => $('.suite').classList.contains('repliee');

  async function lancerLaRecherche() {
    if (recherche || !section.isConnected) return;
    const partie = F.requete;
    const cle = () => JSON.stringify([F.gestes, F.vise]);
    const demandee = cle();
    recherche = appeler('suite', { requete: partie, gestes: F.gestes, ...(F.vise === null ? {} : { ennemi: F.vise }) });
    let trouvee = null;
    try { trouvee = await recherche; } catch (e) { trouvee = { panne: true, gestes: [] }; }
    recherche = null;
    if (!section.isConnected || !enJeu()) return;
    if (F.requete !== partie || cle() !== demandee) { lancerLaRecherche(); return; }
    suite = trouvee;
    dessinerLaSuite();
    peindre();
  }

  function dessinerLaSuite() {
    const corps = $('.suite .corps');
    const avait = corps.contains(document.activeElement);
    $('.suite button[data-repli]').textContent = F.vise === null ? 'Meilleure suite' : `Meilleure suite : ${nomDe(F.vise)}`;
    corps.setAttribute('aria-busy', String(enJeu() && !suite));
    if (!enJeu()) corps.innerHTML = '<p>Cliquez sur Prêt pour commencer.</p>';
    else if (!suite) corps.innerHTML = '<p>Recherche…</p>';
    else if (suite.panne) corps.innerHTML = "<p>La recherche n'a pas abouti.</p>";
    else if (!suite.gestes.length) corps.innerHTML = '<p>Plus rien à lancer.</p>';
    else {
      const icone = (g) => (g.geste === 'marcher'
        ? `<span class="icone marche" role="img" aria-label="Marcher, ${g.cout} PM" data-infobulle="Marcher, ${g.cout} PM"><svg viewBox="0 0 48 47"><path d="${LOSANGE}"/><text x="24" y="31">${g.cout}</text></svg></span>`
        : iconeDuSort(g.sort, g.nom));
      corps.innerHTML = `<div class="icones">${suite.gestes.map(icone).join('')}</div>
        <div class="gain"><span>${suite.degats ? `Gain <b>+${nb(Math.round(suite.degats))}</b>` : ''}${
  Math.round(suite.ensuite) ? ` <small>puis +${nb(Math.round(suite.ensuite))}</small>` : ''}</span>
          <button type="button" class="action discret" data-fait="suivre">${suite.gestes[0].geste === 'marcher' ? 'Marcher' : 'Lancer'}</button></div>`;
    }
    if (avait) (corps.querySelector('button') || $('.suite button[data-repli]')).focus();
  }

  // ------------------------------------------------------------------ brancher

  const barre = brancherBarre($('#barreDuCombat'), {
    sorts: prep.sorts,
    reglages: prep.reglages,
    resolu,
    certain: ((etat.classes && etat.classes.limites) || {}).critique_certain,
    tenue: 'en-jeu',
    dire: (texte, attend) => { if (attend) dire(`${texte}.`); else if (vue) dire(consigne()); },
    change: () => faire(() => rejouer({ doux: false })),
    jouer: {
      actif: enJeu,
      prendre: (id) => faire(() => prendre(id)),
      habiller: (place, id) => {
        const s = vue && sortDuServeur(id);
        if (!s) return;
        place.setAttribute('aria-pressed', String(F.main === id));
        place.classList.toggle('indisponible', Boolean(s.refus));
        place.setAttribute('aria-label', `${s.nom}, ${s.cout} PA${s.refus ? `, ${refusEnClair(s.refus)}` : ''}`);
        if (s.refus) place.setAttribute('aria-disabled', 'true');
        if (s.refus && s.refus.motif === 'relance') place.insertAdjacentHTML('beforeend', `<span class="relance">${s.refus.tours}</span>`);
      },
    },
  });

  /// Le plateau en place, ses pièces sur leurs cases.
  async function dresser() {
    plateau = enJeu() ? F.plateau : plateauActif(etat);
    if (!enJeu()) {
      placement.lanceur = recaler(placement.lanceur, plateau);
      const vues = new Set([cleDe(placement.lanceur)]);
      garderLeSol(placement.ennemis, plateau);
      placement.ennemis.splice(0, placement.ennemis.length, ...placement.ennemis.filter((c) => {
        const neuve = !vues.has(cleDe(c));
        vues.add(cleDe(c));
        return neuve;
      }));
      if (!placement.ennemis.length) placement.ennemis.push(recaler([0, 0], plateau, [placement.lanceur]));
    }
    survol = null;
    scene.dresser(plateau);
    await rejouer({ doux: false });
    cadrer();
  }

  section.addEventListener('click', (e) => {
    const b = e.target.closest('[data-fait]');
    if (b && GESTES[b.dataset.fait]) GESTES[b.dataset.fait]();
    const p = e.target.closest('[data-piece-de]');
    if (p) {
      const id = p.dataset.pieceDe === MOI ? MOI : Number(p.dataset.pieceDe);
      if (enJeu()) ouvrirLeMenu(id, p);
      else tenir(id);
    }
  });
  brancherRepli(section, etat);
  section.addEventListener('click', (e) => {
    if (e.target.closest('[data-repli="combat-suite"]') && !suite) setTimeout(chercherLaSuite, 0);
  });
  // Un portrait montre sa pièce sur le plateau.
  const frise = $('.frise-du-combat');
  const montrerLaPiece = (e) => {
    const p = e.target.closest('[data-piece-de]');
    const piece = p && vue && pieces().find((x) => String(x.id) === p.dataset.pieceDe);
    survol = piece ? piece.case : null;
    peindre();
  };
  frise.addEventListener('pointerover', montrerLaPiece);
  frise.addEventListener('pointerleave', montrerLaPiece);

  $('#plateauDuCombat').addEventListener('change', (e) => {
    choisir(etat, e.target.value);
    tenue = null;
    faire(dresser);
  });
  if ($('#classeDuCombat')) {
    $('#classeDuCombat').addEventListener('change', (e) => {
      etat.zonesClasse = Number(e.target.value);
      rendre(cible, etat, { appeler });
    });
  }

  function auClavier(e) {
    if (!section.isConnected) { document.removeEventListener('keydown', auClavier); return; }
    if (e.defaultPrevented || e.target.closest('input, select, textarea, dialog, [role=menu]')) return;
    if (e.key === 'Escape') {
      if (tenue !== null) tenir(tenue);
      else if (F.main) faire(() => prendre(F.main));
      return;
    }
    if (!enJeu()) return;
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'z') {
      e.preventDefault();
      if (F.gestes.length) GESTES.annuler();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    const place = TOUCHES.indexOf(e.code);
    const id = place >= 0 && prep.reglages.barre[place];
    if (e.key === 'F1') GESTES.fin();
    else if (id) faire(() => prendre(id));
    else return;
    e.preventDefault();
  }
  document.addEventListener('keydown', auClavier);

  new ResizeObserver(() => { if (section.isConnected) cadrer(); }).observe($('.scene'));
  section.querySelectorAll('.coin').forEach((p) => new ResizeObserver(() => { if (section.isConnected) cadrer(); }).observe(p));

  await faire(dresser);
  if (avis) dire(avis);
}
