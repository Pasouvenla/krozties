// Un petit menu contre l'élément qui l'ouvre : une ligne par choix, les flèches, Échap. Un seul
// à la fois.

import { echapper } from './format.js';
import { flecher } from './fleches.js';

let menu = null;

export function fermerLeMenu(rendreLeFocus = false) {
  if (!menu) return;
  const { element, ancre, fin, auDehors } = menu;
  menu = null;
  document.removeEventListener('pointerdown', auDehors, true);
  window.removeEventListener('resize', auDehors);
  element.remove();
  if (fin) fin();
  if (rendreLeFocus && ancre.isConnected) ancre.focus();
}

/// Ouvre un menu sous `ancre`, ou au-dessus quand la place manque. `choix` : des
/// `{ texte, image, fait }`. `tenue` l'habille, `fin` répond à sa fermeture.
export function ouvrirUnMenu(ancre, nom, choix, { tenue = '', fin = null } = {}) {
  fermerLeMenu();
  const element = document.createElement('div');
  element.className = `pop menu-sort ${tenue}`.trim();
  element.setAttribute('role', 'menu');
  element.setAttribute('aria-label', nom);
  element.innerHTML = choix.map(({ texte, image = '' }, i) => `
    <button type="button" role="menuitem" data-choix="${i}">${image}${echapper(texte)}</button>`).join('');
  (ancre.closest('dialog') || document.body).appendChild(element);
  const a = ancre.getBoundingClientRect();
  const m = element.getBoundingClientRect();
  element.style.left = `${Math.max(8, Math.min(a.left, window.innerWidth - m.width - 8))}px`;
  element.style.top = `${a.bottom + 4 + m.height <= window.innerHeight - 8 ? a.bottom + 4 : Math.max(8, a.top - 4 - m.height)}px`;
  const auDehors = (e) => { if (e.type === 'resize' || !element.contains(e.target)) fermerLeMenu(); };
  menu = { element, ancre, fin, auDehors };
  document.addEventListener('pointerdown', auDehors, true);
  window.addEventListener('resize', auDehors);

  element.addEventListener('click', (e) => {
    const b = e.target.closest('[role=menuitem]');
    if (!b) return;
    fermerLeMenu(true);
    choix[Number(b.dataset.choix)].fait();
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
