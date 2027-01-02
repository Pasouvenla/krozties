// La barre de sorts, comme en jeu : des places numérotées, une variante au plus par paire, et
// une fenêtre pour la remplir. Elle range les sorts du calcul (`reglages.coches`) ; l'ordre
// des places (`reglages.barre`) ne change pas le résultat.

import { cleDePaire, cochesParDefaut } from './deck.js';
import { flecher } from './fleches.js';
import { echapper } from './format.js';
import { ficheDeSort } from './infobulle.js';
import { fermerLeMenu, ouvrirUnMenu } from './menu.js';

const PAR_RANG = 12;
/// Deux rangs, et un troisième quand il en faut plus.
const RANGS = 2;
const PLACES = 3 * PAR_RANG;
/// Le trajet de la souris, en pixels, à partir duquel un appui devient un glissement.
const SEUIL = 5;

/// Les sorts par emplacement du jeu : une paire de variantes, ou un sort seul.
export function paires(sorts) {
  const groupes = new Map();
  for (const s of sorts) {
    const cle = cleDePaire(s);
    if (!groupes.has(cle)) groupes.set(cle, []);
    groupes.get(cle).push(s);
  }
  return [...groupes.values()];
}

/// Les places de la barre, recalées sur les sorts du calcul : un sort retiré ou inconnu du
/// build libère la sienne, une paire garde une seule variante, et un sort sans place prend
/// la première libre.
export function ranger(reglages, sorts) {
  const connus = new Map(sorts.map((s) => [s.id, s]));
  const gardes = new Map();
  const barre = (reglages.barre || []).slice(0, PLACES).map((id) => {
    const s = connus.get(id);
    if (!s || !reglages.coches.has(id) || gardes.has(cleDePaire(s))) return null;
    gardes.set(cleDePaire(s), id);
    return id;
  });
  // Dans l'ordre de la fenêtre.
  for (const s of paires(sorts).flat()) {
    if (!reglages.coches.has(s.id) || gardes.get(cleDePaire(s)) === s.id) continue;
    if (gardes.has(cleDePaire(s))) {
      reglages.coches.delete(s.id);
      continue;
    }
    gardes.set(cleDePaire(s), s.id);
    const libre = barre.indexOf(null);
    barre[libre < 0 ? barre.length : libre] = s.id;
  }
  while (barre.length && barre[barre.length - 1] === null) barre.pop();
  reglages.barre = barre;
  return barre;
}

/// L'image d'un sort, d'une arme ou du sort d'un objet.
export function imageDuSort(s) {
  const src = s.icone_objet ? `objets/${s.icone_objet}.webp` : s.dofusdb_id ? `icons/${s.dofusdb_id}.png` : null;
  return src ? `<img src="${src}" alt="" decoding="async" draggable="false">`
    : `<span class="sans-image">${echapper(s.name.slice(0, 2))}</span>`;
}

/// Branche la barre dans `hote`. `dire` reçoit ce qu'elle porte, ou la place qu'elle attend ;
/// `change` répond quand ses sorts changent, pas quand ils se déplacent. `tenue` habille la
/// fenêtre et le menu. `jouer`, pour un combat : tant que `jouer.actif()`, un clic prend le sort
/// (`jouer.prendre(id)`) au lieu d'ouvrir son menu, et `jouer.habiller(place, id)` montre où il
/// en est.
export function brancherBarre(hote, { sorts, reglages, resolu, certain, dire, change, tenue = '', jouer = null }) {
  const parId = new Map(sorts.map((s) => [s.id, s]));
  const enJeu = () => Boolean(jouer && jouer.actif());
  let fenetre = null;
  let dit = null;
  /// La place dont le sort se déplace, une fois « Déplacer » choisi.
  let prise = null;

  const nombre = () => ranger(reglages, sorts).filter(Boolean).length;
  const barres = () => [hote, fenetre && fenetre.querySelector('.places')].filter(Boolean);

  // ------------------------------------------------------------------ dessin

  function dessinerPlaces(ici) {
    const barre = ranger(reglages, sorts);
    const n = Math.max(RANGS, Math.ceil(barre.length / PAR_RANG)) * PAR_RANG;
    const focus = ici.contains(document.activeElement) ? document.activeElement.dataset.place : null;
    const arret = Number(focus ?? ici.querySelector('[tabindex="0"]')?.dataset.place ?? 0);
    ici.innerHTML = Array.from({ length: n }, (_, i) => {
      const s = parId.get(barre[i]);
      const attributs = s
        ? ` data-id="${echapper(s.id)}"${enJeu() ? '' : ' aria-haspopup="menu"'} aria-label="${echapper(s.name)}, ${s.ap} PA"${
          ici === hote ? ` data-sort="${echapper(s.id)}"` : ''}`
        : ` aria-label="Place ${i + 1}, vide"`;
      return `<button type="button" class="place${s ? '' : ' vide'}${prise === i ? ' prise' : ''}" data-place="${i}"
        tabindex="${i === (arret < n ? arret : 0) ? 0 : -1}"${attributs}>${s ? imageDuSort(s) : ''}</button>`;
    }).join('');
    ici.classList.toggle('en-deplacement', prise !== null);
    if (enJeu() && ici === hote) ici.querySelectorAll('.place[data-id]').forEach((p) => jouer.habiller(p, p.dataset.id));
    if (focus !== null) ici.querySelector(`[data-place="${Math.min(Number(focus), n - 1)}"]`).focus();
  }

  function dessinerCompte() {
    const texte = prise === null ? `${nombre()} dans la barre`
      : `Choisissez la place de ${parId.get(reglages.barre[prise]).name}`;
    const compte = fenetre && fenetre.querySelector('.compte');
    if (compte) compte.textContent = texte;
    if (texte !== dit) dire(texte, prise !== null);
    dit = texte;
  }

  function dessinerChoix() {
    if (!fenetre) return;
    fenetre.querySelectorAll('.paire').forEach((p) => {
      const boutons = [...p.querySelectorAll('button')];
      const pris = boutons.find((b) => reglages.coches.has(b.dataset.id));
      boutons.forEach((b) => b.setAttribute('aria-pressed', String(b === pris)));
      const nom = p.querySelector('.nom');
      nom.textContent = parId.get((pris || boutons[0]).dataset.id).name;
      nom.classList.toggle('hors', !pris);
    });
  }

  function dessiner() {
    barres().forEach(dessinerPlaces);
    dessinerCompte();
    dessinerChoix();
  }

  function montrerLaFiche(id) {
    const s = parId.get(id);
    if (!fenetre || !s) return;
    const r = resolu || {};
    fenetre.querySelector('.fiche-sort').innerHTML = imageDuSort(s)
      + ficheDeSort(s, { critique: r.crit, tables: r.damage_tables, modifs: r.sorts_modifies, certain });
  }

  // ------------------------------------------------------------------ gestes

  const applique = () => { reposer(); dessiner(); change(); };

  /// « Déplacer » attend la place d'arrivée ; Échap ou un clic ailleurs y renonce.
  function prendre(place) {
    prise = place;
    document.addEventListener('pointerdown', ailleurs, true);
    document.addEventListener('keydown', renoncer, true);
    dessiner();
  }

  function reposer() {
    prise = null;
    document.removeEventListener('pointerdown', ailleurs, true);
    document.removeEventListener('keydown', renoncer, true);
  }

  function ailleurs(e) {
    if (barres().some((h) => h.contains(e.target))) return;
    reposer();
    dessiner();
  }

  function renoncer(e) {
    if (e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    reposer();
    dessiner();
  }

  function retirer(id) {
    reglages.coches.delete(id);
    applique();
  }

  /// Met un sort dans la barre : à la place de l'autre variante, sinon à `vers`, sinon à la
  /// première place libre. Un sort délogé va à la première place libre.
  function mettre(id, vers = null) {
    const barre = ranger(reglages, sorts);
    const cle = cleDePaire(parId.get(id));
    const sienne = barre.findIndex((autre) => autre !== null && cleDePaire(parId.get(autre)) === cle);
    if (sienne >= 0) barre[sienne] = id;
    reglages.coches.add(id);
    if (vers !== null && vers !== sienne) {
      while (barre.length <= vers) barre.push(null);
      const deloge = barre[vers];
      barre[vers] = id;
      if (sienne >= 0) barre[sienne] = deloge;
    }
    applique();
  }

  function deplacer(de, vers) {
    const barre = ranger(reglages, sorts);
    while (barre.length <= Math.max(de, vers)) barre.push(null);
    [barre[de], barre[vers]] = [barre[vers], barre[de]];
    reposer();
    dessiner();
  }

  const basculer = (id) => (reglages.coches.has(id) ? retirer(id) : mettre(id));

  // ------------------------------------------------------------------ menu

  function ouvrirLeMenu(bouton) {
    const place = Number(bouton.dataset.place);
    const s = parId.get(bouton.dataset.id);
    const autres = sorts.filter((x) => x !== s && cleDePaire(x) === cleDePaire(s));
    // Le menu prend la place de l'infobulle du sort.
    const { sort } = bouton.dataset;
    ouvrirUnMenu(bouton, s.name, [
      ...autres.map((x) => ({ texte: `Remplacer par ${x.name}`, image: imageDuSort(x), fait: () => mettre(x.id) })),
      { texte: 'Déplacer', fait: () => prendre(place) },
      { texte: 'Retirer de la barre', fait: () => retirer(s.id) },
    ], { tenue, fin: () => { if (sort) bouton.dataset.sort = sort; } });
    delete bouton.dataset.sort;
  }

  // ------------------------------------------------------------------ souris et clavier

  /// Un sort glissé à la souris, depuis une place ou depuis la fenêtre. Au doigt, la page
  /// défile : le menu déplace.
  function glisser(e) {
    const source = e.target.closest('.place[data-id], .choix-sort');
    if (!source || e.button !== 0 || e.pointerType === 'touch') return;
    const { id } = source.dataset;
    const [x0, y0] = [e.clientX, e.clientY];
    let image = null;
    const suivre = (m) => {
      if (!image && Math.hypot(m.clientX - x0, m.clientY - y0) < SEUIL) return;
      if (!image) {
        fermerLeMenu();
        image = document.createElement('div');
        image.className = 'sort-glisse';
        image.innerHTML = imageDuSort(parId.get(id));
        (source.closest('dialog') || document.body).appendChild(image);
      }
      image.style.left = `${m.clientX}px`;
      image.style.top = `${m.clientY}px`;
    };
    const lacher = (m) => {
      window.removeEventListener('pointermove', suivre);
      window.removeEventListener('pointerup', lacher);
      window.removeEventListener('pointercancel', lacher);
      if (!image) return;
      image.remove();
      // Le clic qui suit le glissement n'en est pas un ; celui du clavier, si.
      const taire = (c) => { if (c.detail) { c.stopPropagation(); c.preventDefault(); } };
      window.addEventListener('click', taire, { capture: true, once: true });
      setTimeout(() => window.removeEventListener('click', taire, true), 0);
      const dessous = m.type === 'pointerup' && document.elementFromPoint(m.clientX, m.clientY)?.closest('.place');
      if (!dessous || !barres().some((h) => h.contains(dessous))) return;
      const vers = Number(dessous.dataset.place);
      if (source.dataset.place !== undefined) deplacer(Number(source.dataset.place), vers);
      else mettre(id, vers);
    };
    window.addEventListener('pointermove', suivre);
    window.addEventListener('pointerup', lacher);
    window.addEventListener('pointercancel', lacher);
  }

  function brancherLesPlaces(ici) {
    ici.classList.add('places');
    ici.setAttribute('role', 'toolbar');
    ici.setAttribute('aria-label', 'Barre de sorts');
    ici.addEventListener('pointerdown', glisser);
    ici.addEventListener('click', (e) => {
      const place = e.target.closest('.place');
      if (!place) return;
      if (prise !== null) deplacer(prise, Number(place.dataset.place));
      else if (enJeu()) { if (place.dataset.id) jouer.prendre(place.dataset.id); }
      else if (place.dataset.id) ouvrirLeMenu(place);
      else if (ici === hote) ouvrir();
    });
    flecher(ici, '.place');
  }

  // ------------------------------------------------------------------ fenêtre

  function ouvrir() {
    if (fenetre) return;
    const origine = document.activeElement;
    const d = document.createElement('dialog');
    const fermer = () => {
      if (!fenetre) return;
      fenetre = null;
      fermerLeMenu();
      reposer();
      d.close();
      d.remove();
      dessiner();
      if (origine && origine.isConnected) origine.focus();
      else hote.querySelector('[tabindex="0"]')?.focus();
    };
    d.className = `fenetre-sorts ${tenue}`.trim();
    d.setAttribute('aria-label', 'Sorts');
    const choix = (s) => `<button type="button" class="choix-sort" data-id="${echapper(s.id)}" tabindex="-1"
      aria-label="${echapper(s.name)}, ${s.ap} PA">${imageDuSort(s)}</button>`;
    d.innerHTML = `
      <div class="bandeau"><h3>Sorts</h3><span class="compte" role="status"></span></div>
      <div class="corps">
        <div class="paires" role="group" aria-label="Sorts">${paires(sorts).map((p) => `
          <div class="paire">${p.map(choix).join('')}<span class="nom"></span></div>`).join('')}</div>
        <div class="fiche-sort"></div>
      </div>
      <div class="pied">
        <div class="cadre-places"><div></div></div>
        <div class="actions">
          <button type="button" class="action discret" data-fait="orientation">Limiter à l'orientation</button>
          <button type="button" class="action discret" data-fait="vider">Vider</button>
          <button type="button" class="action" data-fait="fermer">Fermer</button>
        </div>
      </div>`;
    brancherLesPlaces(d.querySelector('.cadre-places > div'));
    fenetre = d;
    document.body.appendChild(d);

    const choixDesSorts = d.querySelector('.paires');
    flecher(choixDesSorts, '.choix-sort');
    choixDesSorts.addEventListener('pointerdown', glisser);
    choixDesSorts.addEventListener('click', (e) => {
      const b = e.target.closest('.choix-sort');
      if (b) basculer(b.dataset.id);
    });
    const suivreLaFiche = (e) => {
      const b = e.target.closest('[data-id]');
      if (b) montrerLaFiche(b.dataset.id);
    };
    d.addEventListener('pointerover', suivreLaFiche);
    d.addEventListener('focusin', suivreLaFiche);
    d.querySelector('.actions').addEventListener('click', (e) => {
      const { fait } = (e.target.closest('button') || { dataset: {} }).dataset;
      if (fait === 'orientation') limiter();
      if (fait === 'vider') vider();
      if (fait === 'fermer') fermer();
    });
    // Un clic sur le voile ferme, s'il y a commencé.
    let surLeVoile = false;
    d.addEventListener('pointerdown', (e) => { surLeVoile = e.target === d; });
    d.addEventListener('click', (e) => { if (e.target === d && surLeVoile) fermer(); });
    d.addEventListener('close', fermer);
    d.showModal();
    dessiner();
    const premier = d.querySelector('.choix-sort[aria-pressed="true"]') || d.querySelector('.choix-sort');
    if (premier) { montrerLaFiche(premier.dataset.id); premier.focus(); }
  }

  function vider() {
    reglages.coches.clear();
    reglages.barre = [];
    applique();
  }

  /// Les sorts de l'orientation du build, rangés depuis la première place.
  function limiter() {
    reglages.coches = cochesParDefaut(sorts, resolu);
    reglages.barre = [];
    applique();
  }

  brancherLesPlaces(hote);
  dessiner();
  return { dessiner, nombre, ouvrir, vider };
}
