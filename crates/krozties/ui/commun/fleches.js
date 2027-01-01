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
