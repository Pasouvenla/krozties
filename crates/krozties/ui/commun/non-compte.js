// Ce qu'un combat ne suit pas, et ce qu'il reprend des réglages de la Rotation, par classe.

const POUR_TOUTES = 'tacle, vie, soins et boucliers, déplacements déclenchés plus tard';

const PAR_CLASSE = {
  1: { repris: 'traversée de la Barrière' },
  2: { non: 'place des invocations, Gobgobs', repris: 'souffle du Dragonnet' },
  3: { non: 'Sac, Pelle, Musette et Malle Animés, Avarice, Corruption' },
  4: { non: 'Double et Comploteur', repris: 'mort du double au contact' },
  5: { non: 'Synchro, Cadran de Xélor, PA rendus au tour suivant' },
  6: { non: 'effets au hasard, Chaton', repris: 'déplacements forcés' },
  7: { non: 'Fées, Fioles' },
  8: { non: 'Stratège Iop, Emprise' },
  9: { non: 'balises', repris: 'attaques subies' },
  10: { non: 'arbres et poupées', repris: 'arbres feuillus, ennemis Infectés, poupée morte' },
  11: { non: 'place des épées, Rituel de Jashin', repris: 'vie restante' },
  12: { non: 'tonneaux, bambous, Pandawasta, Varappe' },
  13: { non: 'place et explosion des bombes', repris: 'mur, dès deux bombes posées' },
  14: { non: 'Masque Grimaçant', repris: 'vie restante' },
  15: { non: 'place et sorts des tourelles', repris: 'tourelles au contact' },
  16: { non: 'portails, Totem Eliotrope', repris: 'cases entre vos portails, sorts projetés' },
  17: { non: 'place des runes, Propagation, Prisme Runique' },
  18: { non: 'Poursuite' },
  20: { non: 'place de la Lance', repris: "aura de l'Holmgang, coups reçus en mêlée" },
  21: { non: 'Ouroboros', repris: 'Piliers intacts' },
};

export function nonCompte(classe) {
  const { non, repris } = PAR_CLASSE[classe] || {};
  return `Non compté : ${POUR_TOUTES}${non ? `, ${non}` : ''}.${repris ? ` Repris de la Rotation : ${repris}.` : ''}`;
}
