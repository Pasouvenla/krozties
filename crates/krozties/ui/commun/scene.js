// La scène d'un combat : le sol, les pièces, et ce qu'un geste y change. Le sol se dessine une
// fois par plateau ; ensuite ses cases changent de classe et les pièces glissent.
//
// Tout est en unités du damier, sauf les étiquettes et les chiffres : la classe `fixe` leur
// garde la même taille à l'écran quelle que soit l'échelle.

import { bloc, contourZone, HAUTEUR_CASE, LARGEUR_CASE, losange, memeCase, parProfondeur, versEcran } from './damier.js';
import { echapper, nb } from './format.js';

/// L'échelle du plateau : des cases de 44 px de large au moins.
const MIN = 44 / LARGEUR_CASE;
const MAX = 1.6;
const PAS = 0.05;

/// Le pas d'un déplacement, le trajet le plus long, et le temps d'un chiffre, en millisecondes.
const UN_PAS = 90;
const TRAJET = 360;
const GLISSE = 280;
const CHIFFRE = 1100;

/// La tête d'une pièce, au-dessus du centre de sa case.
const TETE = 40;

export const cleDe = ([x, y]) => `${x},${y}`;
export const caseDe = (cle) => cle.split(',').map(Number);

const reduire = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;

/// Le joueur, debout : une cape, un visage, des cheveux.
export const silhouette = '<g class="silhouette"><path class="cape" d="M-11 0 C-11 -9 -6 -12 -6 -22 L6 -22 C6 -12 11 -9 11 0 C11 4 -11 4 -11 0 Z"/>'
  + '<circle class="visage" cx="0" cy="-29" r="9"/>'
  + '<path class="cape" d="M-10 -28 C-10 -42 10 -42 10 -28 C6 -33 -6 -33 -10 -28 Z"/></g>';

/// Une case, pleine ou seulement cernée selon sa classe.
export const marque = (c, classe) => `<polygon class="${classe}" points="${losange(c[0], c[1])}"/>`;

/// Le contour d'un ensemble de cases.
export const contour = (cases, classe) => `<path class="contour ${classe}" d="${contourZone(cases)}"/>`;

/// Des cases d'un seul tenant, leur contour, et l'icône de ce qui les tient.
export const nappe = (cases, classe, centre, image) => {
  const [x, y] = versEcran(centre[0], centre[1]);
  return `<g class="nappe ${classe}">${cases.map((c) => `<polygon points="${losange(c[0], c[1])}"/>`).join('')}
    <path d="${contourZone(cases)}"/>${image ? `<image href="${echapper(image)}" x="${x - 9}" y="${y - 9}" width="18" height="18"/>` : ''}</g>`;
};

/// Le trajet d'une pièce poussée, attirée ou portée.
export const trajet = ({ de, cases }) => `<path class="trajet" d="M${[de, ...cases]
  .map((c) => versEcran(c[0], c[1]).join(' ')).join(' L')}"/>`;

/// La plus grande échelle où aucune case ne passe sous un des `obstacles`, et où poser
/// l'origine du plateau dans `l` × `h`, au plus près du milieu de ce qui reste sous `plafond` ;
/// rien s'il n'y en a pas.
function placeLibre(points, bornes, l, h, obstacles, plafond) {
  const [gauche, droite, haut, bas] = bornes;
  for (let s = MAX; s >= MIN - 1e-6; s -= PAS) {
    const [a, b] = [(LARGEUR_CASE / 2) * s, (HAUTEUR_CASE / 2) * s];
    const large = l - (droite - gauche) * s;
    if (large < 0) continue;
    const libre = (ox, oy) => points.every(([x, y]) => obstacles.every((r) => {
      const dx = Math.max(r[0] - ox - x * s, 0, ox + x * s - r[2]);
      const dy = Math.max(r[1] - oy - y * s, 0, oy + y * s - r[3]);
      return dx / a + dy / b >= 1;
    }));
    const milieu = (plafond + h - (haut + bas) * s) / 2;
    const hauteurs = [];
    for (let oy = h - 4 - bas * s; oy + haut * s >= 0; oy -= 8) hauteurs.push(oy);
    hauteurs.sort((u, v) => Math.abs(u - milieu) - Math.abs(v - milieu));
    for (const oy of hauteurs) {
      for (const k of [0.5, 0.4, 0.6, 0.25, 0.75, 0, 1]) {
        const ox = large * k - gauche * s;
        if (libre(ox, oy)) return { s, ox, oy };
      }
    }
  }
  return null;
}

/// Dessine la scène dans `hote`, qui défile quand le plateau n'y tient pas. `surClic(case,
/// { doigt })` et `surSurvol(case | null, { clavier })` rapportent les gestes du joueur ;
/// `derriere(piece, sol)` tranche entre la case d'une pièce et celle que son dessin cache.
export function creerScene(hote, { surClic, surSurvol, derriere }) {
  let plateau = null;
  let svg = null;
  let cadre = { s: 1, ox: 0, oy: 0, l: 0, h: 0, obstacles: [] };
  /// La case du clavier, et si c'est lui qui mène : la souris efface le curseur.
  let curseur = null;
  let guide = false;
  let doigt = false;
  const cases = new Map();
  const tenues = new Map();
  const pieces = new Map();
  let animations = [];

  const couche = (nom) => svg.querySelector(`.${nom}`);

  // ------------------------------------------------------------------ le sol

  function dresser(p) {
    plateau = p;
    cases.clear();
    tenues.clear();
    pieces.clear();
    curseur = null;
    guide = false;
    hote.innerHTML = `<svg class="sol-de-combat" tabindex="0" role="application" aria-label="Plateau"
      aria-describedby="touchesDuPlateau"><g class="sol">${[...p.sol].sort(parProfondeur).map(([x, y]) => `
        <polygon class="c" data-c="${x},${y}" points="${losange(x, y)}"/>`).join('')}</g>
      <g class="dessous"></g><g class="murs">${[...p.murs].sort(parProfondeur).map(([x, y]) => bloc(x, y, [])).join('')}</g>
      <g class="pieces"></g><g class="dessus"></g><g class="vols"></g></svg>`;
    svg = hote.firstElementChild;
    svg.querySelectorAll('.c').forEach((el) => {
      const [x, y] = caseDe(el.dataset.c);
      el.dataset.pair = String((((x + y) % 2) + 2) % 2);
      cases.set(el.dataset.c, el);
    });
    svg.addEventListener('pointerdown', (e) => { doigt = e.pointerType === 'touch'; laSouris(); appui = true; });
    svg.addEventListener('pointerup', () => { appui = false; });
    svg.addEventListener('pointermove', (e) => { if (e.pointerType !== 'touch') { laSouris(); survoler(sous(e)); } });
    svg.addEventListener('pointerleave', (e) => { if (e.pointerType !== 'touch') survoler(null); });
    svg.addEventListener('click', (e) => {
      const c = sous(e);
      if (!c) return;
      curseur = c;
      surClic(c, { doigt });
    });
    svg.addEventListener('focus', () => {
      if (!appui) aller(curseur || (pieces.get('V') || {}).case || plateau.sol[0]);
    });
    svg.addEventListener('blur', () => { if (guide) { laSouris(); survoler(null); } });
    svg.addEventListener('keydown', auClavier);
  }

  const sous = (e) => {
    const el = e.target.closest('[data-c]');
    if (!el || !svg.contains(el)) return null;
    const c = caseDe(el.dataset.c);
    const sol = el.matches('.prise') && document.elementsFromPoint(e.clientX, e.clientY).find((x) => x.matches('.sol .c'));
    return sol ? derriere(c, caseDe(sol.dataset.c)) : c;
  };

  let appui = false;
  function laSouris() {
    guide = false;
    couche('dessus').querySelector('.curseur')?.remove();
  }

  let survolee = null;
  function survoler(c, clavier = false) {
    if (c === survolee || memeCase(c, survolee)) return;
    survolee = c;
    surSurvol(c, { clavier });
  }

  // ------------------------------------------------------------------ au clavier

  const SENS = { ArrowRight: [1, 0], ArrowLeft: [-1, 0], ArrowDown: [0, 1], ArrowUp: [0, -1] };

  function auClavier(e) {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    if ((e.key === 'Enter' || e.key === ' ') && curseur) {
      e.preventDefault();
      surClic(curseur, { doigt: false });
      return;
    }
    const sens = SENS[e.key];
    if (!sens) return;
    e.preventDefault();
    let c = curseur || (pieces.get('V') || {}).case;
    // Un mur ou un trou se saute.
    for (let k = 0; c && k < 40; k += 1) {
      c = [c[0] + sens[0], c[1] + sens[1]];
      if (plateau.estSol(c)) { aller(c); return; }
    }
  }

  /// Mène le curseur du clavier à cette case, et la garde à l'écran.
  function aller(c) {
    curseur = c;
    guide = true;
    survoler(c, true);
    dessinerLeCurseur();
    const r = cases.get(cleDe(c)).getBoundingClientRect();
    const v = hote.getBoundingClientRect();
    hote.scrollBy({
      left: Math.min(0, r.left - v.left - 44) + Math.max(0, r.right - v.right + 44),
      top: Math.min(0, r.top - v.top - 44) + Math.max(0, r.bottom - v.bottom + 44),
    });
  }

  function dessinerLeCurseur() {
    couche('dessus').querySelector('.curseur')?.remove();
    if (guide) couche('dessus').insertAdjacentHTML('beforeend', marque(curseur, 'curseur'));
  }

  // ------------------------------------------------------------------ le cadrage

  /// Met le plateau à la taille de la scène, hors des `obstacles`, des rectangles `[gauche,
  /// haut, droite, bas]`. Faute de place, il défile assez pour dégager chaque case ; rend faux.
  /// Sans `obstacles`, la scène prend la hauteur du plateau, qui vise `hauteur`.
  function cadrer(obstacles, hauteur = hote.clientHeight) {
    const [l, h] = [hote.clientWidth, hauteur];
    if (!plateau || !l || !h) return true;
    const points = [...plateau.sol.map(([x, y]) => versEcran(x, y)),
      ...plateau.murs.flatMap(([x, y]) => { const [u, v] = versEcran(x, y); return [[u, v], [u, v - 16]]; })];
    const xs = points.map((p) => p[0]);
    const ys = points.map((p) => p[1]);
    const bornes = [Math.min(...xs) - LARGEUR_CASE / 2 - 2, Math.max(...xs) + LARGEUR_CASE / 2 + 2,
      Math.min(...ys) - HAUTEUR_CASE / 2 - 2, Math.max(...ys) + HAUTEUR_CASE / 2 + 2];
    const aCote = (obstacles || []).filter((r) => r[0] <= 4 || r[2] >= l - 4);
    const my = Math.max(TETE, ...(obstacles || []).filter((r) => !aCote.includes(r)).map((r) => r[3]));
    const trouve = obstacles && placeLibre(points, bornes, l, h, obstacles, my);
    const [gauche, droite, haut, bas] = bornes;
    if (trouve) cadre = { ...trouve, l, h, obstacles };
    else {
      const mx = Math.max(0, ...aCote.map((r) => r[2] - r[0]));
      const s = Math.max(MIN, Math.min(MAX, l / (droite - gauche), (h - my) / (bas - haut)));
      const [large, longue] = [(droite - gauche) * s + 2 * mx, (bas - haut) * s + my];
      cadre = {
        s,
        l: Math.max(l, large),
        h: obstacles ? Math.max(h, longue) : longue,
        ox: Math.max(0, l - large) / 2 + mx - gauche * s,
        oy: (obstacles ? Math.max(0, h - longue) : 0) + my - haut * s,
        obstacles: [],
      };
    }
    svg.setAttribute('viewBox', `${-cadre.ox / cadre.s} ${-cadre.oy / cadre.s} ${cadre.l / cadre.s} ${cadre.h / cadre.s}`);
    svg.style.width = `${cadre.l}px`;
    svg.style.height = `${cadre.h}px`;
    svg.style.setProperty('--inverse', 1 / cadre.s);
    return Boolean(trouve);
  }

  /// Amène une case au milieu de la scène, quand elle défile.
  function centrer(c) {
    const [x, y] = versEcran(c[0], c[1]);
    hote.scrollTo({ left: cadre.ox + x * cadre.s - hote.clientWidth / 2, top: cadre.oy + y * cadre.s - hote.clientHeight / 2 });
  }

  // ------------------------------------------------------------------ peindre

  /// La classe de chaque case : `de(cle)` la rend, ou rien.
  function teindre(de) {
    cases.forEach((el, cle) => {
      const tenue = de(cle) || '';
      if (tenues.get(cle) === tenue) return;
      tenues.set(cle, tenue);
      el.setAttribute('class', `c ${tenue}`.trim());
    });
  }

  /// Ce qui tient au sol, sous les pièces, et ce qui passe par-dessus.
  const dessous = (dessin) => { couche('dessous').innerHTML = dessin; };
  const dessus = (dessin) => { couche('dessus').innerHTML = dessin; dessinerLeCurseur(); };

  /// Des étiquettes au-dessus de leurs cases, écartées quand elles se gênent, sortent de la
  /// scène ou passent sous un obstacle. `liste` : des `{ case, tete, lignes }`, chaque ligne
  /// `{ texte, classe }`.
  function etiqueter(liste) {
    const { s, ox, oy, l: large, obstacles } = cadre;
    const aCote = obstacles.filter((r) => r[0] <= 4 || r[2] >= large - 4);
    const posees = obstacles.filter((r) => !aCote.includes(r));
    return liste.map(({ case: c, tete = true, lignes }) => {
      const [x, y] = versEcran(c[0], c[1]).map((v, i) => v * s + (i ? oy : ox));
      const l = Math.max(...lignes.map(({ texte }) => texte.length)) * 8 + 16;
      const h = lignes.length * 20 + 4;
      const boite = (bas) => {
        const pres = aCote.filter((r) => bas > r[1] - 4 && bas - h < r[3] + 4);
        const g = Math.max(4, ...pres.filter((r) => r[0] <= 4).map((r) => r[2] + 4));
        const d = Math.min(large - 4, ...pres.filter((r) => r[0] > 4).map((r) => r[0] - 4));
        const cx = Math.max(g + l / 2, Math.min(d - l / 2, x));
        return [cx - l / 2, bas - h, cx + l / 2, bas];
      };
      const gene = (b) => posees.find((p) => b[0] < p[2] + 4 && p[0] < b[2] + 4 && b[1] < p[3] + 4 && p[1] < b[3] + 4);
      let b = boite(y - (tete ? TETE : HAUTEUR_CASE / 2) * s - 4);
      for (let g = gene(b); g; g = gene(b)) b = boite(g[1] - 4);
      if (b[1] < 4) {
        b = boite(y + (HAUTEUR_CASE / 2) * s + h + 4);
        for (let g = gene(b); g; g = gene(b)) b = boite(g[3] + h + 4);
      }
      posees.push(b);
      return `<g transform="translate(${((b[0] + b[2]) / 2 - ox) / s},${(b[3] - oy) / s})"><g class="fixe etiquette-de-combat">
        <rect x="${-l / 2}" y="${-h}" width="${l}" height="${h}" rx="4"/>${lignes.map(({ texte, classe = '' }, i) => `
        <text y="${-h + 17 + i * 20}" class="${classe}">${echapper(texte)}</text>`).join('')}</g></g>`;
    }).join('');
  }

  // ------------------------------------------------------------------ les pièces

  const dessinDe = ({ id, rang }) => `<g class="corps"><ellipse class="socle" rx="14.5" ry="7.25"/>${id === 'V'
    ? `<g transform="translate(0,1) scale(.76)">${silhouette}</g>`
    : `<image href="plateau/poutch.png" x="-24" y="-41" width="48" height="48"/>
      <g transform="translate(13,3)"><g class="fixe rang"><rect x="-8" y="-8" width="16" height="16" rx="4"/><text y="4.5">${rang}</text></g></g>`}</g>`;

  /// La pièce là où elle irait.
  const ombre = (p, [x, y]) => `<g class="ombre ${p.id === 'V' ? 'moi' : 'ennemi'}" transform="translate(${versEcran(x, y)})">${dessinDe(p)}</g>`;

  const ecran = (c) => { const [x, y] = versEcran(c[0], c[1]); return `translate(${x}px, ${y}px)`; };

  /// Met chaque pièce à sa case : `liste`, des `{ id, rang, case, portee }`. `faits` : ce que
  /// le dernier geste a fait, pour le montrer ; rien, et les pièces glissent à leur place.
  function poser(liste, { faits = null, doux = true } = {}) {
    animations.forEach((a) => a.cancel());
    animations = [];
    couche('vols').innerHTML = '';
    const avant = new Map([...pieces].map(([id, p]) => [id, p.case]));
    const hote_ = couche('pieces');
    [...pieces.keys()].filter((id) => !liste.some((p) => p.id === id)).forEach((id) => {
      pieces.get(id).el.remove();
      pieces.delete(id);
    });
    liste.forEach((p) => {
      let piece = pieces.get(p.id);
      if (!piece) {
        const el = document.createElementNS('http://www.w3.org/2000/svg', 'g');
        el.setAttribute('data-piece', p.id);
        el.innerHTML = `${dessinDe(p)}<ellipse class="prise" cy="-15" rx="11" ry="18"/>`;
        piece = { el };
        pieces.set(p.id, piece);
      }
      piece.case = p.case;
      piece.el.setAttribute('class', `piece ${p.id === 'V' ? 'moi' : 'ennemi'}${p.portee ? ' portee' : ''}`);
      piece.el.querySelector('.prise').dataset.c = cleDe(p.case);
      piece.el.style.transform = ecran(p.case);
    });
    // Du fond vers l'avant ; la pièce portée, devant son porteur.
    const ordre = [...liste].sort((a, b) => parProfondeur(a.case, b.case) || Number(Boolean(a.portee)) - Number(Boolean(b.portee)));
    if (ordre.some((p, i) => hote_.children[i] !== pieces.get(p.id).el)) {
      ordre.forEach((p) => hote_.appendChild(pieces.get(p.id).el));
    }
    if (faits) derouler(faits, avant);
    else if (doux && !reduire()) {
      pieces.forEach((p, id) => {
        const de = avant.get(id);
        if (de && !memeCase(de, p.case)) glisser(p.el, [{ t: 0, case: de }, { t: GLISSE, case: p.case }], GLISSE);
      });
    }
  }

  function glisser(el, piste, duree) {
    animations.push(el.animate(
      piste.map(({ t, case: c }) => ({ transform: ecran(c), offset: duree ? t / duree : 0 })),
      { duration: duree, easing: 'linear' },
    ));
  }

  /// Rejoue ce qu'un geste a fait : les trajets l'un après l'autre, et chaque chiffre au moment
  /// et à l'endroit du coup.
  function derouler(faits, avant) {
    const pistes = new Map();
    const chiffres = [];
    const fixe = reduire();
    let t = 0;
    const ou = (id) => { const piste = pistes.get(id); return piste ? piste[piste.length - 1].case : avant.get(id); };
    const chiffrer = (coups) => {
      const sommes = new Map();
      coups.forEach((c) => {
        sommes.set(c.ennemi, (sommes.get(c.ennemi) || 0) + c.degats);
      });
      sommes.forEach((degats, ennemi) => {
        const rang = chiffres.filter((x) => x.ennemi === ennemi && t - x.t < CHIFFRE / 2).length;
        const c = ou(ennemi) || (pieces.get(ennemi) || {}).case;
        if (c && Math.round(degats)) chiffres.push({ ennemi, degats, t, rang, case: c });
      });
    };
    faits.forEach(({ coups = [], deplacements = [], pieges = [] }) => {
      let restent = coups.filter((c) => c.origine === 'piege' || c.origine === 'poussee');
      chiffrer(coups.filter((c) => !restent.includes(c)));
      const partis = (k) => pieges.filter((p) => p.apres === k).forEach((p) => {
        chiffrer(restent.filter((c) => c.source === p.sort));
        restent = restent.filter((c) => c.source !== p.sort);
      });
      partis(0);
      deplacements.forEach((d, k) => {
        const id = d.ennemi === null ? 'V' : d.ennemi;
        const etapes = d.saut ? d.cases.slice(-1) : d.cases;
        const duree = fixe ? 0 : d.saut ? GLISSE : Math.min(TRAJET, UN_PAS * etapes.length);
        if (!pistes.has(id)) pistes.set(id, [{ t: 0, case: d.de }]);
        const piste = pistes.get(id);
        piste.push({ t, case: d.de }, ...etapes.map((c, i) => ({ t: t + (duree * (i + 1)) / etapes.length, case: c })));
        t += duree;
        partis(k + 1);
      });
      chiffrer(restent);
    });
    if (t) pistes.forEach((piste, id) => { if (pieces.has(id)) glisser(pieces.get(id).el, [...piste, { t, case: pieces.get(id).case }], t); });
    chiffres.forEach((c) => voler(c, fixe));
  }

  function voler({ case: c, degats, t, rang }, fixe) {
    const [x, y] = versEcran(c[0], c[1]);
    couche('vols').insertAdjacentHTML('beforeend', `<g transform="translate(${x},${y - TETE})"><g class="fixe">
      <text class="vol" y="${-rang * 20}">−${nb(Math.round(degats))}</text></g></g>`);
    const el = couche('vols').lastElementChild;
    const texte = el.querySelector('text');
    const a = texte.animate(fixe
      ? [{ opacity: 1 }, { opacity: 1 }]
      : [{ opacity: 1, transform: 'none' }, { opacity: 1, transform: 'translateY(-16px)', offset: 0.6 }, { opacity: 0, transform: 'translateY(-26px)' }],
    { duration: CHIFFRE, delay: t, fill: 'backwards', easing: 'ease-out' });
    a.onfinish = () => el.remove();
    animations.push(a);
  }

  return {
    dresser, cadrer, centrer, teindre, dessous, dessus, etiqueter, ombre, poser,
    /// Rend le clavier au plateau, le curseur sur cette case.
    viser(c) { curseur = c; svg.focus({ preventScroll: true }); },
    ancre: (id) => pieces.get(id).el.querySelector('.prise'),
  };
}
