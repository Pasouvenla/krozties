// La barre de sorts, comme en jeu : des places numérotées, une variante au plus par paire, et
// une fenêtre pour la remplir. Elle range les sorts du calcul (`reglages.coches`) ; l'ordre
// des places (`reglages.barre`) ne change pas le résultat.

import { cleDePaire, cochesParDefaut } from './deck.js';
import { echapper } from './format.js';
import { ficheDeSort } from './infobulle.js';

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

/// Un groupe de boutons qui ne prend qu'un arrêt de tabulation : les flèches vont au voisin à
/// l'écran, Début et Fin aux deux bouts.
export function flecher(hote, selecteur) {
  const actifs = () => [...hote.querySelectorAll(selecteur)];
  hote.addEventListener('focusin', (e) => {
    const ici = e.target.closest(selecteur);
    if (ici) actifs().forEach((b) => { b.tabIndex = b === ici ? 0 : -1; });
  });
  hote.addEventListener('keydown', (e) => {
    const ici = e.target.closest(selecteur);
    if (!ici || e.altKey || e.ctrlKey || e.metaKey) return;
    const tous = actifs();
    const rang = tous.indexOf(ici);
    let vers = null;
    if (e.key === 'ArrowLeft') vers = tous[rang - 1];
    else if (e.key === 'ArrowRight') vers = tous[rang + 1];
    else if (e.key === 'Home') [vers] = tous;
    else if (e.key === 'End') vers = tous[tous.length - 1];
    else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
      const c = (b) => { const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; };
      const [x, y] = c(ici);
      const sens = e.key === 'ArrowUp' ? -1 : 1;
      const ecart = (b) => { const [u, v] = c(b); return Math.abs(v - y) * 1000 + Math.abs(u - x); };
      vers = tous.filter((b) => (c(b)[1] - y) * sens > 4).sort((a, b) => ecart(a) - ecart(b))[0];
    } else return;
    e.preventDefault();
    if (vers) vers.focus();
  });
}

/// Branche la barre dans `hote`. `compteur` dit combien de sorts elle porte ; `change`
/// répond quand ses sorts changent, pas quand ils se déplacent. `tenue` habille la fenêtre.
export function brancherBarre(hote, { sorts, reglages, resolu, certain, compteur, change, tenue = '' }) {
  const parId = new Map(sorts.map((s) => [s.id, s]));
  let fenetre = null;
  let menu = null;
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
        ? ` data-id="${echapper(s.id)}" aria-haspopup="menu" aria-label="${echapper(s.name)}, ${s.ap} PA"${
          ici === hote ? ` data-sort="${echapper(s.id)}"` : ''}`
        : ` aria-label="Place ${i + 1}, vide"`;
      return `<button type="button" class="place${s ? '' : ' vide'}${prise === i ? ' prise' : ''}" data-place="${i}"
        tabindex="${i === (arret < n ? arret : 0) ? 0 : -1}"${attributs}>${s ? imageDuSort(s) : ''}</button>`;
    }).join('');
    ici.classList.toggle('en-deplacement', prise !== null);
    if (focus !== null) ici.querySelector(`[data-place="${Math.min(Number(focus), n - 1)}"]`).focus();
  }

  function dessinerCompte() {
    const texte = prise === null ? `${nombre()} dans la barre`
      : `Choisissez la place de ${parId.get(reglages.barre[prise]).name}`;
    [compteur, fenetre && fenetre.querySelector('.compte')].filter(Boolean)
      .forEach((c) => { if (c.textContent !== texte) c.textContent = texte; });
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

  function fermerLeMenu(rendreLeFocus) {
    if (!menu) return;
    const { element, bouton, fiche, auDehors } = menu;
    menu = null;
    document.removeEventListener('pointerdown', auDehors, true);
    window.removeEventListener('resize', auDehors);
    element.remove();
    if (fiche) bouton.dataset.sort = fiche;
    if (rendreLeFocus && bouton.isConnected) bouton.focus();
  }

  function ouvrirLeMenu(bouton) {
    fermerLeMenu(false);
    const place = Number(bouton.dataset.place);
    const s = parId.get(bouton.dataset.id);
    const autres = sorts.filter((x) => x !== s && cleDePaire(x) === cleDePaire(s));
    const element = document.createElement('div');
    element.className = 'pop menu-sort';
    element.setAttribute('role', 'menu');
    element.setAttribute('aria-label', s.name);
    element.innerHTML = `${autres.map((x) => `
      <button type="button" role="menuitem" data-remplacer="${echapper(x.id)}">${imageDuSort(x)}Remplacer par ${echapper(x.name)}</button>`).join('')}
      <button type="button" role="menuitem" data-fait="deplacer">Déplacer</button>
      <button type="button" role="menuitem" data-fait="retirer">Retirer de la barre</button>`;
    (bouton.closest('dialog') || document.body).appendChild(element);
    const b = bouton.getBoundingClientRect();
    const m = element.getBoundingClientRect();
    element.style.left = `${Math.max(8, Math.min(b.left, window.innerWidth - m.width - 8))}px`;
    element.style.top = `${b.bottom + 4 + m.height <= window.innerHeight - 8 ? b.bottom + 4 : Math.max(8, b.top - 4 - m.height)}px`;
    const auDehors = (e) => { if (!element.contains(e.target)) fermerLeMenu(false); };
    // Le menu prend la place de l'infobulle du sort.
    menu = { element, bouton, fiche: bouton.dataset.sort, auDehors };
    delete bouton.dataset.sort;
    document.addEventListener('pointerdown', auDehors, true);
    window.addEventListener('resize', auDehors);

    element.addEventListener('click', (e) => {
      const choix = e.target.closest('[role=menuitem]');
      if (!choix) return;
      fermerLeMenu(true);
      if (choix.dataset.remplacer) mettre(choix.dataset.remplacer);
      else if (choix.dataset.fait === 'retirer') retirer(s.id);
      else prendre(place);
    });
    element.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape' && e.key !== 'Tab') return;
      e.preventDefault();
      e.stopPropagation();
      fermerLeMenu(true);
    });
    flecher(element, '[role=menuitem]');
    element.querySelector('[role=menuitem]').focus();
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
        fermerLeMenu(false);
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
      fermerLeMenu(false);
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
