#!/usr/bin/env python3
"""Les sorts des classes, relus dans les fichiers du jeu.

Lit `spells.json`, `spell_levels.json` et les textes d'une version du jeu
extraite par dofusdude (depot `dofus3-main`, une release par version) et refait
chaque sort de `data/snapshots/breed-N.json` : noms, description, couts,
portees, lancers, relances, regles de lancement, lignes de degats, autres
effets, pieges et glyphes poses. Les variantes sont gardees telles quelles ;
`--version V` donne aux fiches relues la version et la date de cette lecture.

    python3 tools/import_jeu.py <dossier de la version>
    python3 tools/import_jeu.py <dossier de la version> --ecrire

Sans `--ecrire`, rien n'est ecrit : la sortie dit chaque valeur qui changerait.
`--classe N --version V` cree la fiche d'une classe absente des instantanes ;
`--icones` copie dans `data/icons` les icones qui manquent, tirees par
`tools/extraire_le_jeu.py --icones`.
"""

from __future__ import annotations

import argparse
import datetime
import functools
import json
import pathlib
import re
import shutil
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent

# Effet du jeu -> (element, nature) des lignes de degats : 91 a 95 volent de la
# vie, 96 a 100 frappent.
ELEMENTS = {
    91: ("water", "life_steal"),
    92: ("earth", "life_steal"),
    93: ("air", "life_steal"),
    94: ("fire", "life_steal"),
    95: ("neutral", "life_steal"),
    96: ("water", "damage"),
    97: ("earth", "damage"),
    98: ("air", "damage"),
    99: ("fire", "damage"),
    100: ("neutral", "damage"),
}

# Les effets qui posent au sol un sous-sort : `diceNum` le nomme, `diceSide`
# dit son grade. Une rune (2022) reste dehors : elle ne frappe pas d'elle-meme.
POSES = {
    400: "piege",
    401: "glyphe de debut de tour",
    402: "glyphe de fin de tour",
    1091: "glyphe-aura",
    1165: "glyphe",
}

# Les regles de lancement d'un niveau, rangees par le jeu dans les bits de
# `m_flags`.
REGLES = (
    ("in_line", 0),
    ("in_diagonal", 1),
    ("needs_line_of_sight", 2),
    ("range_boostable", 6),
    ("needs_free_cell", 3),
    ("needs_taken_cell", 4),
    ("needs_cell_without_portal", 11),
    ("needs_free_trap_cell", 5),
)


# Les effets qui lancent un sous-sort : `diceNum` le nomme, `diceSide` dit son
# grade. Ce que le sous-sort fait est dans ses propres effets, que la fiche
# range dans `subspells`.
SOUS_SORTS = (1160, 2160, 2960, 792, 2794, 2795, 1017, 1018, 1019)

# Les effets qui invoquent un monstre : `diceNum` le nomme, `diceSide` dit son grade.
INVOQUE = (181, 405, 1008, 1011)

# Les effets qui deplacent quelqu'un, `diceNum` cases pour ceux qui comptent des
# cases.
DEPLACEMENTS = (4, 5, 6, 8, 50, 51, 783, 1021, 1022, 1023, 1041, 1042, 1043,
                1099, 1100, 1101, 1103, 1104, 1105, 1106)

# Les effets qui changent les PM ou la Portee, `diceNum` en plus ou en moins. Le vol
# de PM (77) reste dehors : la cible peut l'esquiver.
PM_ET_PORTEE = (78, 116, 117, 127, 128, 169, 320)

# Ceux qui changent la facon de viser un sort du lanceur : `diceNum` le nomme, zero
# pour tous, `value` porte la valeur.
VISEE = (280, 281, 282, 288, 289, 294, 295, 297, 299, 314, 2905, 2906, 2914)

# L'effet qui retire tout ce qu'un sort a pose ; `value` le nomme.
DISSIPE = 406

# L'effet qui pose un piege, et ce qu'un piege fait en plus de deplacer : ses degats,
# le dernier au meilleur element, et ce qu'il s'ajoute de degats de base (`diceNum` le
# nomme lui-meme).
PIEGE = 400
COUPS = (96, 97, 98, 99, 100, 2822)
BASE_EN_PLUS = 293

# Les sous-sorts dont ces changements durent autant qu'un etat que suit un compteur :
# les regles les portent sur lui.
TENUS_PAR_UN_ETAT = (13746, 23286, 23385, 24036)

# Les effets qui lancent un sous-sort au moment meme : un deplacement s'y cherche
# aussi.
RELAIS = SOUS_SORTS + (793, 2017, 2792, 2793, 3026)

# Ce qui, dans un masque, reserve l'effet a une invocation, a un monstre precis, a
# celui qui l'a declenche ou a une vie deja basse.
RESERVE = re.compile(r"(?:[PpjJhOU]|[FBV]\d+)$")

# Les effets qui posent un etat, et qui le retirent : `value` le nomme.
ETATS = (950, 951)

# Ceux qui retiennent celui qui les porte : Enracine, Pesanteur, Indeplacable et
# Inebranlable. Ils comptent sans qu'aucun masque ne les lise.
ENTRAVES = (6, 7, 97, 157)

# Ce qui, dans un masque, exige un etat du lanceur (`*`) ou de la cible, ou son
# absence (`e`).
ETAT_LU = re.compile(r"\*?[Ee](\d+)$")

# 3792 et 3793 jouent un script du sort lui-meme (`boundScriptUsageData`, dont
# `value` est l'identifiant) : une animation, aucun effet de jeu.
ANIMATIONS = (3792, 3793)

# Le bit 4 du `m_flags` d'un effet : l'effet ne fait que l'infobulle, le jeu ne
# l'applique pas (le vrai vient alors d'un sous-sort).
INFOBULLE = 16


def infobulle(effet: dict) -> bool:
    return bool(effet.get("m_flags", 0) & INFOBULLE)


# Les paires que le jeu range sous une autre classe : les sorts ultimes des
# lignees du Bellaphone forment la paire 743, sous la classe 19.
PAIRES_EN_PLUS = {21: (743,)}


def variantes_de(variantes: list[dict], classe: int) -> list[dict]:
    """Les paires de sorts d'une classe, celles rangees ailleurs comprises."""
    return [v for v in variantes if v["breedId"] == classe or v["id"] in PAIRES_EN_PLUS.get(classe, ())]


def tableau(valeur) -> list:
    """Une liste du jeu, rangee sous `Array`."""
    if isinstance(valeur, dict):
        return valeur.get("Array") or []
    return valeur or []


def references(chemin: pathlib.Path) -> list[dict]:
    with open(chemin, encoding="utf-8") as f:
        return [r["data"] for r in json.load(f)["references"]["RefIds"]]


class Jeu:
    """Les sorts et leurs niveaux d'une version du jeu."""

    def __init__(self, dossier: pathlib.Path):
        self.sorts = {s["id"]: s for s in references(dossier / "spells.json")}
        self.niveaux = {n["id"]: n for n in references(dossier / "spell_levels.json")}
        self.par_grade = {(n["spellId"], n["grade"]): n for n in self.niveaux.values()}
        self.dossier = dossier

    @functools.cached_property
    def monstres(self) -> dict[int, dict]:
        return {m["id"]: m for m in references(self.dossier / "monsters.json")}

    def niveaux_du_sort(self, sort: dict) -> list[dict]:
        return [self.niveaux[i] for i in tableau(sort.get("spellLevels")) if i in self.niveaux]


def zone_cells(forme: str, r: int, p2: int = 0) -> int | None:
    """Combien de cases une zone couvre ; None pour une forme non comptee."""
    r, p2 = max(r or 0, 0), max(p2 or 0, 0)
    if forme == "P":
        return 1
    if forme == "C":
        # Sans ce qui est plus pres que `p2` : le centre des que `p2` vaut un.
        return 1 + 2 * r * (r + 1) - (1 + 2 * (p2 - 1) * p2 if p2 else 0)
    if forme in ("L", "/"):
        # La case visee, puis `r` cases derriere elle.
        return max(r - p2, 0) + 1
    if forme in ("T", "-", "U"):
        return 1 + 2 * r
    if forme == "O":
        return max(4 * r, 1)
    if forme == "G":
        return (2 * r + 1) ** 2
    if forme == "W":
        # Un carre prive de ses deux diagonales.
        return (2 * r + 1) ** 2 - (4 * r + 1)
    if forme == "R":
        return (2 * r + 1) * (p2 + 1)
    if forme == "V":
        return (r + 1) ** 2
    if forme == "*":
        return 8 * r + 1
    if forme == "F":
        return 3 * (r + 1) + 1
    if forme in ("X", "+", "Q", "#"):
        # Quatre bras, de `p2` a `r` cases de l'impact. `X` et `+` ont l'impact
        # quand `p2` vaut zero, `Q` et `#` jamais.
        return 4 * max(r - max(p2, 1) + 1, 0) + (1 if p2 == 0 and forme in ("X", "+") else 0)
    # `l`, du lanceur a la case visee, se borne a la portee du sort.
    return None


def zone(effet: dict, portee: int | None = None) -> dict | None:
    """La zone d'un effet ; une ligne depuis le lanceur couvre `portee` cases."""
    z = effet.get("zoneDescr") or {}
    if not z.get("shape"):
        return None
    forme = chr(z["shape"])
    cases = zone_cells(forme, z.get("param1") or 0, z.get("param2") or 0)
    if forme == "l" and cases is None and portee is not None:
        cases = max(portee, 1)
    return {
        "shape": forme,
        "size": z.get("param1"),
        "size2": z.get("param2") or 0,
        "cells": cases,
        "falloff_percent": z.get("damageDecreaseStepPercent") or 0,
        "falloff_steps": z.get("maxDamageDecreaseApplyCount") or 0,
    }


def zone_de_ligne(effet: dict, portee: int | None) -> dict | None:
    """La zone d'une ligne de degats du sort, `size2` en dernier comme dans les
    fiches."""
    z = zone(effet, portee)
    if z is None:
        return None
    return {k: z[k] for k in ("shape", "size", "cells", "falloff_percent", "falloff_steps", "size2")}


def lignes(effets: list[dict], portee: int | None, zone_de=zone_de_ligne) -> list[dict]:
    """Les lignes de degats : de `diceNum` a `diceSide`, fixe si `diceSide` vaut
    zero."""
    out = []
    for e in effets:
        if e["actionId"] not in ELEMENTS:
            continue
        element, nature = ELEMENTS[e["actionId"]]
        ligne = {
            "element": element,
            "kind": nature,
            "range": [e["diceNum"], e["diceSide"] or e["diceNum"]],
            "order": e.get("order", 0),
            "zone": zone_de(e, portee),
            "target": e.get("targetMask"),
        }
        if infobulle(e):
            ligne["client_only"] = True
        out.append(ligne)
    return out


def attente(e: dict) -> dict:
    """Combien de tours un effet attend l'evenement qui le declenche, 63 sans
    limite : un poison ou des dommages subis en plus tiennent autant. Rien pour un
    effet immediat."""
    tours = e.get("effectTriggerDuration") or 0
    return {"trigger_duration": tours} if tours and (e.get("triggers") or "I") != "I" else {}


def autres_effets(effets: list[dict], portee: int | None) -> list[dict]:
    """Les effets qui ne sont pas des lignes, valeurs comprises, et leur zone
    quand ils en ont une."""
    out = []
    for e in effets:
        if e["actionId"] in ELEMENTS:
            continue
        effet = {
            "id": e["actionId"],
            "value": e.get("value"),
            "dice_num": e.get("diceNum"),
            "dice_side": e.get("diceSide"),
            "duration": e.get("duration"),
            **attente(e),
            "delay": e.get("delay"),
            "target": e.get("targetMask"),
        }
        z = zone(e, portee)
        if z:
            effet["zone"] = z
        if infobulle(e):
            effet["client_only"] = True
        out.append(effet)
    return out


def deplacements(jeu, niveau: dict, portee: int | None, etats: set[int], poseurs: set[int],
                 vus: tuple = (), retard: int = 0, piege: int | None = None) -> list[dict]:
    """Les deplacements qu'un sort impose sur le coup a son lanceur ou a un ennemi,
    dans l'ordre ou il les applique, ceux de ses sous-sorts ranges sous l'effet qui
    les lance, et les poses des `etats` que des deplacements lisent. S'y trouvent aussi
    ce qu'il change des PM, de la Portee et de la visee, meme differe, ce qu'il
    retire de ce qu'un des `poseurs` a change, et les pieges qu'il pose. Un effet qu'un
    evenement declenche ou reserve a une invocation n'y est pas. `piege` : ces effets
    sont les siens, et ses degats comptent, ceux d'une fin de tour a part."""
    out = []
    for e in tableau(niveau.get("effects")):
        masque = e.get("targetMask") or ""
        attend = retard + (e.get("delay") or 0)
        poison = piege is not None and e["actionId"] in COUPS and e.get("triggers") == "TE"
        if (infobulle(e) or ((e.get("triggers") or "I") != "I" and not poison)
                or (attend and e["actionId"] not in PM_ET_PORTEE + VISEE + RELAIS)
                or any(RESERVE.match(j) for j in masque.split(","))):
            continue
        effet = {"id": e["actionId"], "target": masque}
        if z := zone(e, portee):
            effet["zone"] = {k: z[k] for k in ("shape", "size", "size2")}
        if e.get("random"):
            effet["random"] = e["random"]
        if e["actionId"] in DEPLACEMENTS:
            effet |= {"dice_num": e.get("diceNum"), "dice_side": e.get("diceSide")}
        elif e["actionId"] in PM_ET_PORTEE + VISEE:
            if niveau["spellId"] in TENUS_PAR_UN_ETAT:
                continue
            effet |= {"duration": e.get("duration"), "source": niveau["spellId"]}
            if attend:
                effet["delay"] = attend
            if (niveau.get("maxStack") or 0) > 0:
                effet["stack"] = niveau["maxStack"]
            if e["actionId"] in VISEE:
                effet |= {"value": e.get("value"), "spells": []}
                # Le meme changement sur plusieurs sorts ne s'ecrit qu'une fois.
                pareil = next((x for x in out if {**x, "spells": []} == effet), None)
                (pareil or effet)["spells"].append(e.get("diceNum"))
                if pareil:
                    continue
            else:
                effet["dice_num"] = e.get("diceNum")
        elif e["actionId"] == DISSIPE and e.get("value") in poseurs:
            effet["value"] = e["value"]
        elif e["actionId"] in ETATS and e.get("value") in etats:
            effet |= {"value": e["value"], "duration": e.get("duration")}
        elif piege is not None and e["actionId"] in COUPS:
            effet |= {"dice_num": e.get("diceNum"), "dice_side": e.get("diceSide")}
            if poison:
                effet["turn_end"] = True
        elif piege is not None and (e["actionId"], e.get("diceNum")) == (BASE_EN_PLUS, piege):
            effet["value"] = e.get("value")
        elif e["actionId"] in RELAIS or e["actionId"] == PIEGE:
            cle = (e.get("diceNum"), e.get("diceSide") or 1)
            sous_sort = jeu.par_grade.get(cle)
            if sous_sort is None or cle in vus:
                continue
            pose = e["actionId"] == PIEGE
            if pose:
                effet["subspell"] = cle[0]
            effet["moves"] = deplacements(jeu, sous_sort, portee, etats, poseurs, (*vus, cle), attend,
                                          cle[0] if pose else piege)
            if not effet["moves"] and not pose:
                continue
        else:
            continue
        out.append(effet)
    return out


def etats_lus(effets: list[dict]) -> set[int]:
    """Les etats que lisent les masques de ces deplacements, sous-sorts compris."""
    lus = {int(m[1]) for e in effets for j in e["target"].split(",") if (m := ETAT_LU.match(j))}
    return lus.union(*(etats_lus(e.get("moves", [])) for e in effets))


def poseurs_de_reglages(effets: list[dict]) -> set[int]:
    """Les sorts qui changent les PM, la Portee ou la visee dans ces etapes,
    sous-sorts compris."""
    poseurs = {e["source"] for e in effets if "source" in e}
    return poseurs.union(*(poseurs_de_reglages(e.get("moves", [])) for e in effets))


def deplacements_des_sorts(jeu, niveaux: dict[int, list[dict]]) -> dict[int, list[dict]]:
    """Les deplacements des sorts d'une classe, a leur plus haut grade, avec les
    poses des entraves et de tous les etats que l'un d'eux lit, et ce qu'ils changent
    des PM, de la Portee et de la visee."""
    hauts = {i: max(n, key=lambda x: x.get("grade") or 0) for i, n in niveaux.items() if n}
    etats: set[int] = set(ENTRAVES)
    poseurs: set[int] = set()
    while True:
        out = {i: deplacements(jeu, n, n.get("range"), etats, poseurs) for i, n in hauts.items()}
        lus = etats.union(*(etats_lus(x) for x in out.values()))
        tous = poseurs.union(*(poseurs_de_reglages(x) for x in out.values()))
        if (lus, tous) == (etats, poseurs):
            return out
        etats, poseurs = lus, tous


def effets_reels(effets: list[dict]) -> list[dict]:
    """Les effets que le jeu applique vraiment : ni infobulle, ni animation.
    Un sous-sort lance s'y lit par son identifiant et son grade, et ce qu'il
    fait par la liste `subspells` de la fiche."""
    return [{
        "id": e["actionId"],
        "value": e.get("value"),
        "dice_num": e.get("diceNum"),
        "dice_side": e.get("diceSide"),
        "duration": e.get("duration"),
        **attente(e),
        "delay": e.get("delay"),
        "target": e.get("targetMask"),
        "triggers": e.get("triggers"),
    } for e in effets if not infobulle(e) and e["actionId"] not in ANIMATIONS]


def sous_sort_lance(effet: dict) -> tuple[int, int] | None:
    """Le sous-sort qu'un effet lance ou pose au sol (piege, glyphe),
    (identifiant, grade)."""
    if (effet["id"] in SOUS_SORTS or effet["id"] in POSES) and effet.get("dice_num"):
        return effet["dice_num"], effet.get("dice_side") or 1
    return None


def sous_sorts(jeu, racines: list[list[dict]], textes: dict | None) -> list[dict]:
    """Chaque sous-sort que ces listes d'effets reels lancent ou posent au sol,
    de proche en proche, une fois chacun : son nom et ses effets reels. Un
    graphe et non un arbre deplie, que les tirages de l'Ecaflip feraient
    exploser."""
    vus: dict[tuple[int, int], dict] = {}
    pile = [x for effets in racines for e in effets if (x := sous_sort_lance(e))]
    while pile:
        cle = pile.pop()
        if cle in vus:
            continue
        brut = jeu.par_grade.get(cle)
        if brut is None:
            continue
        reels = effets_reels(tableau(brut.get("effects")))
        sort = getattr(jeu, "sorts", {}).get(cle[0], {})
        nom = (textes or {}).get("fr", {}).get(str(sort.get("nameId")), "") if textes else ""
        vus[cle] = {"id": cle[0], "grade": cle[1], "name": nom, "real_effects": reels}
        pile.extend(x for e in reels if (x := sous_sort_lance(e)))
    return [vus[k] for k in sorted(vus)]


def invocations(jeu, racines: list[list[dict]], textes: dict | None) -> list[dict]:
    """Chaque monstre que ces listes d'effets reels invoquent, une fois chacun, et le
    sort qu'il lance en arrivant."""
    vus: dict[tuple[int, int], dict] = {}
    for e in (x for effets in racines for x in effets if x["id"] in INVOQUE):
        cle = (e["dice_num"], e.get("dice_side") or 1)
        monstre = jeu.monstres.get(cle[0], {})
        grade = next((g for g in tableau(monstre.get("grades")) if g["grade"] == cle[1]), {})
        depart = jeu.niveaux.get(grade.get("startingSpellId"))
        if depart is not None:
            nom = (textes or {}).get("fr", {}).get(str(monstre.get("nameId")), "")
            vus[cle] = {"monster": cle[0], "grade": cle[1], "name": nom,
                        "starting_spell": [depart["spellId"], depart["grade"]]}
    return [vus[k] for k in sorted(vus)]


def arbre_en_texte(a: dict) -> str:
    """L'arbre en JSON, un sort, un sous-sort ou une invocation par ligne : compact, et
    lisible dans un diff."""
    ligne = lambda x: json.dumps(x, ensure_ascii=False, separators=(",", ":"))
    return "\n".join([
        "{" + ligne({"breed": a["breed"], "game_version": a["game_version"]})[1:-1] + ",",
        '"spells":[',
        ",\n".join(ligne(x) for x in a["spells"]),
        '],"subspells":[',
        ",\n".join(ligne(x) for x in a["subspells"]),
        '],"summons":[',
        ",\n".join(ligne(x) for x in a["summons"]),
        "]}",
    ]) + "\n"


def arbre(jeu, fiche: dict, textes: dict | None) -> dict:
    """Ce que chaque sort de la fiche fait vraiment, a son plus haut grade :
    ses effets reels, le graphe des sous-sorts qu'ils lancent, et les invocations
    avec leur sort d'arrivee. Les tests le confrontent aux regles ; l'application ne
    le lit pas, d'ou un fichier a part (`data/arbres`), que l'executable n'embarque
    pas."""
    sorts = []
    for s in fiche["spells"]:
        brut = jeu.sorts.get(s["id"])
        niveaux = jeu.niveaux_du_sort(brut) if brut else []
        if not niveaux:
            continue
        haut = max(niveaux, key=lambda n: n.get("grade") or 0)
        sorts.append({"id": s["id"], "grade": haut.get("grade"), "real_effects": effets_reels(tableau(haut.get("effects")))})
    racines = [s["real_effects"] for s in sorts]
    arrives: list[dict] = []
    while True:
        # Un sort d'arrivee peut invoquer a son tour.
        departs = [{"id": SOUS_SORTS[0], "dice_num": s, "dice_side": g} for s, g in (x["starting_spell"] for x in arrives)]
        sous = sous_sorts(jeu, [*racines, departs], textes)
        suite = invocations(jeu, racines + [x["real_effects"] for x in sous], textes)
        if suite == arrives:
            break
        arrives = suite
    return {
        "breed": fiche["breed"]["id"],
        "game_version": fiche.get("game_version"),
        "spells": sorts,
        "subspells": sous,
        "summons": arrives,
    }


def pose(jeu: Jeu, effet: dict) -> dict | None:
    """Le niveau du sous-sort qu'un effet pose au sol."""
    if effet["actionId"] not in POSES or not effet.get("diceNum"):
        return None
    return jeu.par_grade.get((effet["diceNum"], effet.get("diceSide") or 1))


def lignes_posees(jeu: Jeu, effets: list[dict], portee: int | None) -> list[dict]:
    out = []
    for e in effets:
        niveau = pose(jeu, e)
        if niveau is None:
            continue
        for ligne in lignes(tableau(niveau.get("effects")), portee, zone_de=zone):
            ligne["placed_by"] = POSES[e["actionId"]]
            ligne["subspell"] = e["diceNum"]
            out.append(ligne)
    return out


def effets_poses(jeu: Jeu, effets: list[dict]) -> list[int]:
    return sorted({x["actionId"] for e in effets if (n := pose(jeu, e)) for x in tableau(n.get("effects"))})


def detail_des_poses(jeu: Jeu, brut: dict) -> tuple[dict | None, list[dict]]:
    """La zone qui declenche le piege ou le glyphe pose, et les effets du
    sous-sort, valeurs comprises."""
    tous = tableau(brut.get("effects")) + tableau(brut.get("criticalEffect"))
    declenchement, detail = None, []
    for e in tous:
        if e["actionId"] not in POSES or not e.get("diceNum"):
            continue
        premier = next(x for x in tous if x["actionId"] == e["actionId"] and x.get("diceNum") == e["diceNum"])
        declenchement = zone(premier) or declenchement
        niveau = pose(jeu, e)
        if niveau is None:
            continue
        detail.extend({
            "id": x["actionId"],
            "value": x.get("value"),
            "dice_num": x.get("diceNum"),
            "dice_side": x.get("diceSide"),
            "duration": x.get("duration"),
            **attente(x),
            "target": x.get("targetMask"),
            "zone": zone(x),
        } for x in tableau(niveau.get("effects")))
    return declenchement, detail


def pose_quelque_chose(niveaux: list[dict]) -> bool:
    return any(e["actionId"] in POSES and e.get("diceNum")
               for n in niveaux for e in tableau(n.get("effects")) + tableau(n.get("criticalEffect")))


def niveau(jeu: Jeu, brut: dict, detaille: bool) -> dict:
    """Un niveau de sort tel que les fiches le rangent."""
    portee = brut.get("range")
    normaux, critiques = tableau(brut.get("effects")), tableau(brut.get("criticalEffect"))
    out = {
        "grade": brut.get("grade"),
        "ap_cost": brut.get("apCost"),
        "max_cast_per_turn": brut.get("maxCastPerTurn"),
        "max_cast_per_target": brut.get("maxCastPerTarget"),
        "min_cast_interval": brut.get("minCastInterval"),
        "global_cooldown": brut.get("globalCooldown"),
        "initial_cooldown": brut.get("initialCooldown"),
        "max_stack": brut.get("maxStack"),
        "base_crit_percent": brut.get("criticalHitProbability"),
        "range": [brut.get("minRange"), portee],
        "cast": {nom: bool(brut.get("m_flags", 0) >> bit & 1) for nom, bit in REGLES},
        "states_criterion": brut.get("statesCriterion"),
        "normal_lines": lignes(normaux, portee),
        "critical_lines": lignes(critiques, portee),
        # Tous les effets du niveau, ceux du coup critique quand il en a.
        "effect_ids": sorted({e["actionId"] for e in (critiques or normaux)}),
        "other_effects": autres_effets(normaux, portee),
        "critical_other_effects": autres_effets(critiques, portee),
        "placed_lines": lignes_posees(jeu, normaux, portee),
        "placed_critical_lines": lignes_posees(jeu, critiques, portee),
        "placed_effect_ids": effets_poses(jeu, normaux),
    }
    if detaille:
        out["placed_trigger_zone"], out["placed_effects"] = detail_des_poses(jeu, brut)
    return out


def textes_du_jeu(dossier: pathlib.Path) -> dict:
    """Les textes du jeu, par langue."""
    textes = {}
    for langue in ("fr", "en"):
        with open(dossier / "languages" / f"{langue}.json", encoding="utf-8") as f:
            textes[langue] = json.load(f)["entries"]
    return textes


def refaire(fiche: dict, jeu: Jeu, textes: dict | None = None, version: str | None = None,
            date: str | None = None, variantes: list[dict] | None = None) -> dict:
    """La fiche d'une classe, ses sorts relus dans le jeu : leurs niveaux, et
    leurs noms et descriptions quand `textes` est donne. Avec `version`, la
    fiche dit venir des fichiers du jeu de cette version, lus a `date`. Avec
    `variantes`, les sorts d'une paire rangee ailleurs (`PAIRES_EN_PLUS`) qui
    manquent a la fiche s'y ajoutent."""
    fiche = dict(fiche)
    if variantes is not None and textes:
        presents = {s["id"] for s in fiche["spells"]}
        en_plus = [v for v in variantes if v["id"] in PAIRES_EN_PLUS.get(fiche["breed"]["id"], ())]
        nouveaux = [{"id": i, "name": {}, "description_fr": "", "icon_id": None, "variant_group": v["id"], "levels": []}
                    for v in en_plus for i in tableau(v["spellIds"]) if i not in presents]
        if nouveaux:
            fiche["spells"] = fiche["spells"] + nouveaux
            connues = {v["id"] for v in fiche.get("variants", [])}
            fiche["variants"] = fiche.get("variants", []) + [
                {"id": v["id"], "spell_ids": tableau(v["spellIds"])} for v in en_plus if v["id"] not in connues]
    sorts = {s["id"]: jeu.sorts.get(s["id"]) for s in fiche["spells"]}
    manquants = [i for i, s in sorts.items() if s is None]
    if manquants:
        raise ValueError(f"sorts absents du jeu : {manquants}")
    detaille = pose_quelque_chose([n for s in sorts.values() for n in jeu.niveaux_du_sort(s)])
    out = dict(fiche)
    if version:
        out.update({"source": "fichiers du jeu", "fetched_at": date, "game_version": version})
    out["spells"] = []
    for s in fiche["spells"]:
        brut = sorts[s["id"]]
        entree = dict(s)
        if textes:
            entree["name"] = {langue: textes[langue].get(str(brut["nameId"]), "") for langue in ("fr", "en")}
            entree["description_fr"] = textes["fr"].get(str(brut["descriptionId"]), "")
        entree["icon_id"] = brut.get("iconId")
        entree["levels"] = [niveau(jeu, n, detaille) for n in jeu.niveaux_du_sort(brut)]
        out["spells"].append(entree)
    ranger_les_deplacements(jeu, out["spells"], sorts)
    return out


def ranger_les_deplacements(jeu: Jeu, entrees: list[dict], sorts: dict[int, dict]) -> None:
    """Ecrit sous `moves` ce que chaque sort deplace, et ce qu'il change des PM, de la
    Portee et de la visee ; rien quand il ne fait rien de tout cela."""
    trouves = deplacements_des_sorts(jeu, {i: jeu.niveaux_du_sort(s) for i, s in sorts.items()})
    for entree in entrees:
        entree.pop("moves", None)
        if trouves.get(entree["id"]):
            entree["moves"] = trouves[entree["id"]]


def fiche_neuve(jeu: Jeu, dossier: pathlib.Path, classe: int, version: str, date: str) -> dict:
    """La fiche d'une classe que les instantanes n'ont pas encore, tiree du jeu."""
    textes = textes_du_jeu(dossier)
    breed = next(b for b in references(dossier / "breeds.json") if b["id"] == classe)
    variantes = variantes_de(references(dossier / "spell_variants.json"), classe)
    groupes = {s: v["id"] for v in variantes for s in tableau(v["spellIds"])}
    sorts = [jeu.sorts[i] for i in sorted(groupes)]
    detaille = pose_quelque_chose([n for s in sorts for n in jeu.niveaux_du_sort(s)])
    fiche = {
        "source": "fichiers du jeu",
        "fetched_at": date,
        "game_version": version,
        "breed": {"id": classe, "name": textes["fr"][str(breed["shortNameId"])]},
        "variants": [{"id": v["id"], "spell_ids": tableau(v["spellIds"])} for v in variantes],
        "spells": [
            {
                "id": s["id"],
                "name": {langue: textes[langue].get(str(s["nameId"]), "") for langue in ("fr", "en")},
                "description_fr": textes["fr"].get(str(s["descriptionId"]), ""),
                "icon_id": s.get("iconId"),
                "variant_group": groupes[s["id"]],
                "levels": [niveau(jeu, n, detaille) for n in jeu.niveaux_du_sort(s)],
            }
            for s in sorts
        ],
    }
    ranger_les_deplacements(jeu, fiche["spells"], {s["id"]: s for s in sorts})
    return fiche


def icones_manquantes(dossier: pathlib.Path) -> list[tuple[pathlib.Path, pathlib.Path | None]]:
    """Chaque sort que les regles modelisent sans icone dans `data/icons`, et
    l'icone 96 px du jeu qui lui revient, quand l'extraction l'a."""
    modelises = {
        int(m) for r in (ROOT / "data" / "rulesets").glob("*.yaml")
        for m in re.findall(r"^\s*dofusdb_id:\s*(\d+)", r.read_text(encoding="utf-8"), re.M)
    }
    out = []
    for chemin in sorted((ROOT / "data" / "snapshots").glob("breed-*.json")):
        for sort in json.loads(chemin.read_text(encoding="utf-8"))["spells"]:
            cible = ROOT / "data" / "icons" / f"{sort['id']}.png"
            if sort["id"] in modelises and not cible.exists():
                source = dossier / "img" / "spell" / "2x" / f"sort_{sort['icon_id']}-96.png"
                out.append((cible, source if source.exists() else None))
    return out


def ecarts(avant, apres, chemin: str = "") -> list[tuple[str, object, object]]:
    """Chaque valeur qui differe entre deux fiches."""
    if isinstance(avant, dict) and isinstance(apres, dict):
        out = []
        for cle in list(avant) + [c for c in apres if c not in avant]:
            out += ecarts(avant.get(cle), apres.get(cle), f"{chemin}.{cle}" if chemin else cle)
        return out
    if isinstance(avant, list) and isinstance(apres, list) and len(avant) == len(apres):
        return [e for i, (a, b) in enumerate(zip(avant, apres)) for e in ecarts(a, b, f"{chemin}[{i}]")]
    return [] if avant == apres else [(chemin, avant, apres)]


def lisible(fiche: dict, chemin: str) -> str:
    """Un chemin de fiche avec le nom du sort et le grade."""
    if not chemin.startswith("spells["):
        return chemin
    i = int(chemin[7:chemin.index("]")])
    sort = fiche["spells"][i]
    reste = chemin[chemin.index("]") + 2:]
    if reste.startswith("levels["):
        j = int(reste[7:reste.index("]")])
        grade = sort["levels"][j].get("grade") if j < len(sort["levels"]) else j + 1
        reste = f"grade {grade} {reste[reste.index(']') + 2:]}"
    return f"{sort['name']['fr']} ({sort['id']}) {reste}"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("dossier", type=pathlib.Path, help="les fichiers d'une version du jeu")
    parser.add_argument("--ecrire", action="store_true", help="recrire les fiches")
    parser.add_argument("--classe", type=int, help="cree la fiche de cette classe, absente des instantanes")
    parser.add_argument("--version", help="la version du jeu de ces fichiers, que portent les fiches creees ou relues")
    parser.add_argument("--icones", action="store_true", help="copie les icones manquantes des sorts des fiches")
    args = parser.parse_args()
    if args.icones:
        manquantes = icones_manquantes(args.dossier)
        for cible, source in manquantes:
            if source is None:
                print(f"{cible.name} : aucune icone dans l'extraction", file=sys.stderr)
            elif args.ecrire:
                shutil.copyfile(source, cible)
        print(f"{sum(1 for _, s in manquantes if s)} icone(s) {'copiee(s)' if args.ecrire else 'a copier'}", file=sys.stderr)
        return 1 if any(s is None for _, s in manquantes) else 0
    jeu = Jeu(args.dossier)
    if args.classe is not None:
        chemin = ROOT / "data" / "snapshots" / f"breed-{args.classe}.json"
        if chemin.exists():
            print(f"{chemin.name} existe : l'import sans --classe la relit.", file=sys.stderr)
            return 2
        if not args.version:
            print("--version est demandee pour creer une fiche.", file=sys.stderr)
            return 2
        fiche = fiche_neuve(jeu, args.dossier, args.classe, args.version, datetime.date.today().isoformat())
        print(f"{fiche['breed']['name']} : {len(fiche['spells'])} sorts, {len(fiche['variants'])} variantes")
        if args.ecrire:
            chemin.write_text(json.dumps(fiche, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        return 0
    total = 0
    textes = textes_du_jeu(args.dossier)
    variantes = references(args.dossier / "spell_variants.json")
    date = datetime.date.today().isoformat()
    for chemin in sorted((ROOT / "data" / "snapshots").glob("breed-*.json"), key=lambda p: int(p.stem[6:])):
        fiche = json.loads(chemin.read_text(encoding="utf-8"))
        neuve = refaire(fiche, jeu, textes, args.version, date, variantes)
        trouves = ecarts(fiche, neuve)
        total += len(trouves)
        for ou, avant, apres in trouves:
            print(f"{fiche['breed']['name']} : {lisible(fiche, ou)} : {json.dumps(avant, ensure_ascii=False)}"
                  f" -> {json.dumps(apres, ensure_ascii=False)}")
        if args.ecrire and trouves:
            chemin.write_text(json.dumps(neuve, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        chemin_arbre = ROOT / "data" / "arbres" / chemin.name
        texte_arbre = arbre_en_texte(arbre(jeu, neuve, textes))
        ancien = chemin_arbre.read_text(encoding="utf-8") if chemin_arbre.exists() else None
        if ancien != texte_arbre:
            total += 1
            print(f"{fiche['breed']['name']} : arbre des sous-sorts {'cree' if ancien is None else 'change'}")
            if args.ecrire:
                chemin_arbre.parent.mkdir(exist_ok=True)
                chemin_arbre.write_text(texte_arbre, encoding="utf-8")
    print(f"{total} valeur(s) {'recrite(s)' if args.ecrire else 'a changer'}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
