#!/usr/bin/env python3
"""Lecture des niveaux de sorts du jeu : zones, regles de lancement, lignes de
degats, autres effets, pieges et glyphes poses.

Lancer : ./tools/test_import_jeu.py, ou par pytest.
"""

import importlib.util
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("import_jeu", ROOT / "import_jeu.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


def effet(action, a, b, forme=80, p1=1, p2=0, cible="A", ordre=0):
    return {"actionId": action, "diceNum": a, "diceSide": b, "value": 0, "duration": 0, "delay": 0,
            "targetMask": cible, "order": ordre,
            "zoneDescr": {"shape": forme, "param1": p1, "param2": p2, "damageDecreaseStepPercent": 10,
                          "maxDamageDecreaseApplyCount": 4}}


class FauxJeu:
    def __init__(self, niveaux, monstres=()):
        self.par_grade = {(n["spellId"], n["grade"]): n for n in niveaux}
        self.niveaux = {n["id"]: n for n in niveaux if "id" in n}
        self.monstres = {x["id"]: x for x in monstres}


def test_lecture_des_niveaux() -> None:
    assert m.zone_cells("C", 2) == 13
    assert (m.zone_cells("Q", 1, 1), m.zone_cells("Q", 3, 1), m.zone_cells("Q", 1, 0)) == (4, 12, 4)
    assert (m.zone_cells("C", 3, 1), m.zone_cells("C", 2, 2)) == (24, 8), "le cercle part de sa distance minimale"
    assert (m.zone_cells("X", 3, 3), m.zone_cells("+", 2, 0)) == (4, 9), "les croix aussi"
    assert (m.zone_cells("L", 3), m.zone_cells("T", 2), m.zone_cells("-", 2)) == (4, 5, 5), "les lignes, impact compris"
    assert m.zone_cells("l", 1, 63) is None
    assert m.zone(effet(99, 1, 2, forme=ord("l"), p2=63), portee=6)["cells"] == 6, "la ligne depuis le lanceur"
    assert m.lignes([effet(99, 6, 0)], 1)[0]["range"] == [6, 6], "un diceSide nul : valeur fixe"

    sous_sort = {"spellId": 900, "grade": 2, "effects": {"Array": [effet(97, 10, 12), effet(5, 2, 0)]}}
    brut = {
        "grade": 1, "apCost": 3, "maxCastPerTurn": 2, "maxCastPerTarget": 1, "minCastInterval": 0,
        "globalCooldown": 0, "initialCooldown": 0, "maxStack": -1, "criticalHitProbability": 10,
        "minRange": 1, "range": 5, "statesCriterion": "", "m_flags": 1 | 4 | 64,
        "effects": {"Array": [effet(98, 15, 17), effet(5, 2, 0, cible="a,A", ordre=1),
                              effet(400, 900, 2, forme=ord("C"), p1=0, ordre=2)]},
        "criticalEffect": {"Array": [effet(98, 18, 20, ordre=3)]},
    }
    n = m.niveau(FauxJeu([sous_sort]), brut, detaille=True)
    assert n["cast"] == {"in_line": True, "in_diagonal": False, "needs_line_of_sight": True,
                         "range_boostable": True, "needs_free_cell": False, "needs_taken_cell": False,
                         "needs_cell_without_portal": False, "needs_free_trap_cell": False}, n["cast"]
    assert n["range"] == [1, 5]
    assert n["normal_lines"] == [{"element": "air", "kind": "damage", "range": [15, 17], "order": 0,
                                  "zone": {"shape": "P", "size": 1, "cells": 1, "falloff_percent": 10,
                                           "falloff_steps": 4, "size2": 0}, "target": "A"}], n["normal_lines"]
    assert [x["range"] for x in n["critical_lines"]] == [[18, 20]]
    assert n["effect_ids"] == [98], "les effets du coup critique quand il en a"
    assert [e["id"] for e in n["other_effects"]] == [5, 400]
    assert [(x["range"], x["subspell"], x["placed_by"]) for x in n["placed_lines"]] == [([10, 12], 900, "piege")]
    assert n["placed_effect_ids"] == [5, 97]
    assert n["placed_trigger_zone"]["shape"] == "C" and n["placed_trigger_zone"]["cells"] == 1
    assert [e["id"] for e in n["placed_effects"]] == [97, 5]


def test_relecture_des_textes() -> None:
    class Jeu:
        sorts = {7: {"id": 7, "nameId": 1, "descriptionId": 2, "iconId": 70}}

        def niveaux_du_sort(self, s):
            return []

    fiche = {"source": "dofusdb.fr", "fetched_at": "2026-09-04", "game_version": "3.6.12",
             "breed": {"id": 1, "name": "Féca"}, "variants": [],
             "spells": [{"id": 7, "name": {"fr": "Ancien", "en": "Old"}, "description_fr": "Avant.",
                         "icon_id": 1, "variant_group": 3, "levels": []}]}
    textes = {"fr": {"1": "Nouveau", "2": "Après."}, "en": {"1": "New"}}
    neuve = m.refaire(fiche, Jeu(), textes, "3.8.2.5", "2026-12-09")
    assert (neuve["source"], neuve["game_version"], neuve["fetched_at"]) == ("fichiers du jeu", "3.8.2.5", "2026-12-09")
    s = neuve["spells"][0]
    assert (s["name"], s["description_fr"], s["variant_group"], s["icon_id"]) == (
        {"fr": "Nouveau", "en": "New"}, "Après.", 3, 70)
    assert m.refaire(fiche, Jeu())["spells"][0]["name"] == {"fr": "Ancien", "en": "Old"}, "sans textes, les noms restent"
    assert fiche["source"] == "dofusdb.fr", "la fiche lue reste intacte"


def test_effets_reels_et_sous_sorts() -> None:
    def avec(e, **champs):
        e.update(champs)
        return e

    # 901 donne 30 de Puissance et lance 902, qui donne 1 PA et relance 901 : une boucle.
    sous_1 = {"spellId": 901, "grade": 1, "effects": {"Array": [
        avec(effet(138, 30, 0, cible="C"), duration=2), avec(effet(792, 902, 1, cible="C"), m_flags=64)]}}
    sous_2 = {"spellId": 902, "grade": 1, "effects": {"Array": [
        effet(111, 1, 0, cible="C"), effet(1160, 901, 1, cible="C")]}}
    brut = {
        "spellId": 900, "grade": 1, "apCost": 3, "maxCastPerTurn": 1, "maxCastPerTarget": 0, "minCastInterval": 2,
        "globalCooldown": 0, "initialCooldown": 1, "maxStack": 3, "criticalHitProbability": 0,
        "minRange": 1, "range": 4, "statesCriterion": "", "m_flags": 0,
        "effects": {"Array": [avec(effet(99, 30, 34), m_flags=16), effet(99, 20, 24, ordre=1),
                              avec(effet(138, 30, 0, cible="C"), m_flags=95), avec(effet(3793, 0, 0), value=7),
                              avec(effet(1160, 901, 1, cible="a,A"), triggers="I")]},
        "criticalEffect": {"Array": []},
    }

    class Jeu(FauxJeu):
        sorts = {900: {"id": 900, "nameId": 1}, 901: {"id": 901, "nameId": 2}}

        def niveaux_du_sort(self, s):
            return [brut] if s["id"] == 900 else []

    jeu = Jeu([sous_1, sous_2])
    n = m.niveau(jeu, brut, detaille=False)
    assert [(x["range"], x.get("client_only", False)) for x in n["normal_lines"]] == [([30, 34], True), ([20, 24], False)], \
        "une ligne d'infobulle reste lue, mais marquee"
    assert [x.get("client_only", False) for x in n["other_effects"]] == [True, False, False]
    reels = m.effets_reels(m.tableau(brut["effects"]))
    assert [e["id"] for e in reels] == [99, 1160], "ni l'infobulle, ni l'animation"
    assert reels[1]["triggers"] == "I" and reels[1]["target"] == "a,A"
    a = m.arbre(jeu, {"breed": {"id": 99}, "game_version": "3.8", "spells": [{"id": 900}]}, {"fr": {"2": "Sous"}})
    assert [(x["id"], x["grade"], len(x["real_effects"])) for x in a["spells"]] == [(900, 1, 2)]
    assert [(x["id"], x["grade"]) for x in a["subspells"]] == [(901, 1), (902, 1)], "chaque sous-sort une fois, boucle comprise"
    assert a["subspells"][0]["name"] == "Sous"
    assert [e["id"] for e in a["subspells"][0]["real_effects"]] == [138, 792]
    assert a["subspells"][0]["real_effects"][0]["duration"] == 2
    assert [e["id"] for e in a["subspells"][1]["real_effects"]] == [111, 1160]
    pose = {"id": 400, "value": 0, "dice_num": 902, "dice_side": 1, "duration": 0, "delay": 0, "target": "C", "triggers": "I"}
    assert [(x["id"], x["grade"]) for x in m.sous_sorts(jeu, [[pose]], None)] == [(901, 1), (902, 1)], \
        "un piege pose son sous-sort, suivi comme les autres"
    texte = m.arbre_en_texte(a)
    assert m.json.loads(texte) == a, "le texte relu rend l'arbre"
    assert len(texte.splitlines()) == 9, "une ligne par sort et par sous-sort"


def test_ce_que_lance_une_invocation() -> None:
    def monstre(numero, *departs):
        grades = [{"grade": g + 1, "startingSpellId": d} for g, d in enumerate(departs)]
        return {"id": numero, "nameId": 1000 + numero, "grades": {"Array": grades}}

    # 700 invoque 50 au grade 2, dont l'arrivee (901) invoque 51, qui lance 902 en arrivant.
    # 52 ne lance rien.
    niveaux = [
        {"id": 1, "spellId": 900, "grade": 1, "effects": {"Array": [effet(99, 1, 2)]}},
        {"id": 2, "spellId": 901, "grade": 3, "effects": {"Array": [effet(1011, 51, 0), effet(181, 52, 1)]}},
        {"id": 3, "spellId": 902, "grade": 1, "effects": {"Array": [effet(138, 40, 0, cible="h,P")]}},
    ]
    brut = {"spellId": 700, "grade": 1, "effects": {"Array": [effet(181, 50, 2)]}}

    class Jeu(FauxJeu):
        sorts = {700: {"id": 700}}

        def niveaux_du_sort(self, s):
            return [brut]

    jeu = Jeu(niveaux, [monstre(50, 1, 2), monstre(51, 3), monstre(52, 0)])
    a = m.arbre(jeu, {"breed": {"id": 99}, "spells": [{"id": 700}]}, {"fr": {"1050": "Bras"}})
    assert [(x["monster"], x["grade"], x["name"], x["starting_spell"]) for x in a["summons"]] == \
        [(50, 2, "Bras", [901, 3]), (51, 1, "", [902, 1])]
    assert [(x["id"], x["grade"]) for x in a["subspells"]] == [(901, 3), (902, 1)], "leurs effets avec les sous-sorts"
    assert m.json.loads(m.arbre_en_texte(a)) == a


def test_duree_des_effets_declenches() -> None:
    def declenche(action, a, declencheur, tours):
        e = effet(action, a, 0)
        e.update(triggers=declencheur, effectTriggerDuration=tours)
        return e

    effets = [declenche(1163, 110, "D", 2), declenche(1163, 115, "I", 2), declenche(1163, 104, "D", 0)]
    for lus in (m.effets_reels(effets), m.autres_effets(effets, 4)):
        assert [(e["dice_num"], e["duration"], e.get("trigger_duration")) for e in lus] == \
            [(110, 0, 2), (115, 0, None), (104, 0, None)], "la duree d'un effet declenche, et elle seule"
    piege = {"spellId": 902, "grade": 1, "effects": {"Array": [declenche(1163, 110, "D", 2)]}}
    brut = {"effects": {"Array": [effet(400, 902, 1)]}}
    assert [e.get("trigger_duration") for e in m.detail_des_poses(FauxJeu([piege]), brut)[1]] == [2]


def test_deplacements() -> None:
    def avec(e, **champs):
        e.update(champs)
        return e

    # 901 pose l'etat 77 sur sa cible, puis repousse qui le porte.
    sous = {"spellId": 901, "grade": 2, "effects": {"Array": [
        avec(effet(950, 0, 0), value=77, duration=1), avec(effet(950, 0, 0), value=88),
        effet(5, 3, 1, cible="a,A,E77"), effet(1160, 901, 2), effet(99, 5, 6)]}}
    brut = {"spellId": 900, "grade": 1, "range": 4, "effects": {"Array": [
        avec(effet(5, 2, 0), m_flags=16),
        effet(6, 1, 0, cible="a,A,*E12"),
        avec(effet(5, 4, 0), delay=1), avec(effet(5, 4, 0), triggers="PD"), effet(5, 4, 0, cible="J,A"),
        avec(effet(4, 0, 0, cible="C"), random=50),
        effet(1160, 901, 2, forme=ord("C"), p1=2), effet(1160, 902, 1)]}}
    jeu = FauxJeu([sous, {"spellId": 902, "grade": 1, "effects": {"Array": [effet(99, 1, 2)]}}])
    retient = {"spellId": 904, "grade": 1, "effects": {"Array": [
        avec(effet(950, 0, 0), value=97, duration=1), avec(effet(950, 0, 0), value=88)]}}
    niveaux = {900: [{"grade": 0, "effects": {"Array": []}}, brut], 903: [], 904: [retient]}
    trouves = m.deplacements_des_sorts(jeu, niveaux)
    assert list(trouves) == [900, 904]
    assert [(e["id"], e["value"]) for e in trouves[904]] == [(950, 97)], "un etat qui retient compte sans etre lu"
    un_a_un = [(e["id"], e["target"], e.get("dice_num"), e.get("random")) for e in trouves[900]]
    assert un_a_un == [(6, "a,A,*E12", 1, None), (4, "C", 0, 50), (1160, "A", None, None)], \
        "ni infobulle, ni delai, ni declencheur, ni effet reserve, ni sous-sort qui ne deplace pas"
    relais = trouves[900][2]
    assert relais["zone"] == {"shape": "C", "size": 2, "size2": 0}
    assert [(e["id"], e.get("value"), e.get("dice_side")) for e in relais["moves"]] == [(950, 77, None), (5, None, 1)], \
        "le seul etat qu'un deplacement lit, une fois dans la boucle"


def test_pieges() -> None:
    def avec(e, **champs):
        e.update(champs)
        return e

    # 921 frappe, empoisonne en fin de tour, repousse, et gagne 20 de base par ennemi autour de lui.
    piege = {"spellId": 921, "grade": 3, "effects": {"Array": [
        avec(effet(98, 8, 9), triggers="TE"), avec(effet(98, 1, 2), triggers="PD"), avec(effet(5, 1, 0), triggers="TE"),
        effet(1160, 921, 6, forme=ord("C"), p1=2, p2=1), avec(effet(293, 921, 0, cible="C"), m_flags=16, value=20),
        effet(2822, 28, 32), effet(5, 2, 0, cible="a,A"), avec(effet(950, 0, 0), value=7, duration=1),
        effet(792, 922, 1, cible="C")]}}
    renfort = {"spellId": 921, "grade": 6, "effects": {"Array": [
        avec(effet(293, 921, 0, cible="C"), value=20), avec(effet(293, 920, 0, cible="C"), value=8)]}}
    rien = {"spellId": 923, "grade": 1, "effects": {"Array": [effet(1080, 4, 0)]}}
    pose = {"spellId": 920, "grade": 1, "range": 8, "effects": {"Array": [
        effet(99, 1, 2), effet(400, 921, 3, cible="a,A", forme=ord("X"), p1=1), effet(400, 923, 1),
        avec(effet(400, 923, 1), delay=1), effet(401, 921, 3)]}}
    trouves = m.deplacements_des_sorts(FauxJeu([piege, renfort, rien]), {920: [pose]})[920]
    assert [(e["id"], e["target"], e["zone"]["shape"], e["subspell"]) for e in trouves] == \
        [(400, "a,A", "X", 921), (400, "A", "P", 923)], "ni les degats du sort, ni un piege differe, ni un glyphe"
    assert trouves[1]["moves"] == [], "un piege qui ne fait rien a personne reste un piege"
    champs = ("dice_num", "dice_side", "turn_end", "value")
    dedans = [(e["id"], *(e.get(c) for c in champs)) for e in trouves[0]["moves"]]
    assert dedans == [(98, 8, 9, True, None), (1160, None, None, None, None), (2822, 28, 32, None, None),
                      (5, 2, 0, None, None), (950, None, None, None, 7)], \
        "ses degats, son poison de fin de tour, ce qu'il deplace, et l'etat qui retient"
    autour = trouves[0]["moves"][1]
    assert autour["zone"] == {"shape": "C", "size": 2, "size2": 1}
    assert [(e["id"], e["value"]) for e in autour["moves"]] == [(293, 20)], \
        "ses propres degats de base, pas ceux d'un autre"


def test_reglages() -> None:
    def avec(e, **champs):
        e.update(champs)
        return e

    # 911 donne 2 PM et retire la ligne au sort 12, le tour d'apres.
    sous = {"spellId": 911, "grade": 1, "maxStack": 3, "effects": {"Array": [
        avec(effet(128, 2, 0, cible="C"), duration=1), avec(effet(288, 12, 0, cible="C"), value=1, duration=2),
        effet(5, 1, 0)]}}
    brut = {"spellId": 910, "grade": 1, "range": 4, "maxStack": -1, "effects": {"Array": [
        avec(effet(117, 6, 0, cible="C"), duration=1), avec(effet(117, 6, 0, cible="C"), m_flags=16),
        avec(effet(116, 6, 0, cible="C"), duration=1, delay=1), avec(effet(116, 6, 0, cible="C"), triggers="PD"),
        avec(effet(281, 12, 0, cible="C"), value=3, duration=2), avec(effet(281, 14, 0, cible="C"), value=4, duration=2),
        avec(effet(281, 13, 0, cible="C"), value=3, duration=2), avec(effet(117, 9, 0, cible="C,V50"), duration=1),
        effet(77, 2, 0),
        avec(effet(1160, 911, 1, cible="C"), delay=1)]}}
    retire = {"spellId": 912, "grade": 1, "effects": {"Array": [
        avec(effet(406, 0, 0, cible="C"), value=911), avec(effet(406, 0, 0, cible="C"), value=800)]}}
    # Un etat suivi par un compteur porte lui-meme ce que ce sous-sort change.
    tenu = {"spellId": m.TENUS_PAR_UN_ETAT[0], "grade": 1, "effects": {"Array": [
        avec(effet(128, 2, 0, cible="C"), duration=2)]}}
    trouves = m.deplacements_des_sorts(FauxJeu([sous]), {910: [brut], 912: [retire], tenu["spellId"]: [tenu]})
    lus = [(e["id"], e.get("dice_num"), e.get("spells"), e.get("value"), e["duration"], e.get("delay"), e.get("stack"))
           for e in trouves[910][:-1]]
    assert lus == [(117, 6, None, None, 1, None, None), (116, 6, None, None, 1, 1, None),
                   (281, None, [12, 13], 3, 2, None, None), (281, None, [14], 4, 2, None, None)], \
        "ni infobulle, ni declencheur, ni vie basse, ni vol de PM ; un meme changement ne s'ecrit qu'une fois"
    assert [(e["id"], e["source"], e["delay"], e["stack"]) for e in trouves[910][-1]["moves"]] == \
        [(128, 911, 1, 3), (288, 911, 1, 3)], "le delai du relais vaut pour ce qu'il change, pas pour ce qu'il deplace"
    assert [(e["id"], e["value"]) for e in trouves[912]] == [(406, 911)], "seul un sort qui change quelque chose se dissipe"
    assert trouves[tenu["spellId"]] == []


def test_paire_rangee_ailleurs() -> None:
    class Jeu:
        sorts = {7: {"id": 7, "nameId": 1, "descriptionId": 2, "iconId": 70},
                 9: {"id": 9, "nameId": 3, "descriptionId": 4, "iconId": 90}}

        def niveaux_du_sort(self, s):
            return []

    fiche = {"source": "fichiers du jeu", "fetched_at": "2026-12-09", "game_version": "3.8.2.5",
             "breed": {"id": 21, "name": "Bellaphone"}, "variants": [{"id": 1, "spell_ids": [7]}],
             "spells": [{"id": 7, "name": {"fr": "A", "en": "A"}, "description_fr": "", "icon_id": 70,
                         "variant_group": 1, "levels": []}]}
    textes = {"fr": {"1": "A", "3": "Ultime", "4": "Frappe."}, "en": {"1": "A", "3": "Ultimate"}}
    variantes = [{"id": 743, "breedId": 19, "spellIds": {"Array": [9]}},
                 {"id": 5, "breedId": 19, "spellIds": {"Array": [8]}}]
    neuve = m.refaire(fiche, Jeu(), textes, None, None, variantes)
    assert [s["id"] for s in neuve["spells"]] == [7, 9], "seule la paire 743 de la classe 19"
    assert neuve["spells"][1] == {"id": 9, "name": {"fr": "Ultime", "en": "Ultimate"}, "description_fr": "Frappe.",
                                  "icon_id": 90, "variant_group": 743, "levels": []}
    assert [v["id"] for v in neuve["variants"]] == [1, 743]
    assert m.refaire(neuve, Jeu(), textes, None, None, variantes) == neuve, "rien ne s'ajoute deux fois"
    assert len(fiche["spells"]) == 1, "la fiche lue reste intacte"


if __name__ == "__main__":
    test_lecture_des_niveaux()
    test_relecture_des_textes()
    test_effets_reels_et_sous_sorts()
    test_ce_que_lance_une_invocation()
    test_duree_des_effets_declenches()
    test_deplacements()
    test_pieges()
    test_reglages()
    test_paire_rangee_ailleurs()
    print("import_jeu : tout passe")
