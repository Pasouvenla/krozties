#!/usr/bin/env python3
"""Extraction du jeu : adresses citees par doduda, acceptation d'une version,
comparaison aux empreintes de dofusdude. Rien ne passe par le reseau.

Lancer : ./tools/test_extraire_le_jeu.py, ou par pytest.
"""

import importlib.util
import pathlib
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("extraire_le_jeu", ROOT / "extraire_le_jeu.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


def test_adresses_citees() -> None:
    assert m.hotes_du_code('r, err := http.Get("https://cytrus.cdn.ankama.com/cytrus.json")') == {
        "cytrus.cdn.ankama.com"
    }
    assert m.hotes_du_code("// ported from https://stackoverflow.com/questions/1") == set()
    assert m.hotes_du_code("x := 1 // voir https://example.org") == set()
    assert m.hotes_du_code('u := "https://Nouveau.Example/x" // un commentaire') == {"nouveau.example"}
    with tempfile.TemporaryDirectory() as dossier:
        source = pathlib.Path(dossier)
        (source / "cdn.go").write_text('const cdn = "https://cytrus.cdn.ankama.com"\n')
        (source / "cdn_test.go").write_text('const essai = "https://essai.example"\n')
        (source / "sous").mkdir()
        (source / "sous" / "envoi.go").write_text('const fuite = "https://fuite.example/collecte"\n')
        assert m.hotes_inconnus(source) == {"fuite.example"}


def test_acceptation() -> None:
    acceptees = {"v0.7.5": "59ae8b1f"}
    assert m.statut(acceptees, "v0.7.5", "59ae8b1f", None) == "connue"
    assert m.statut(acceptees, "v0.7.5", "0badc0de", None) == "deplacee"
    assert m.statut(acceptees, "v0.7.5", "0badc0de", "v0.7.5") == "deplacee"
    assert m.statut(acceptees, "v0.7.6", "1234abcd", None) == "a_accepter"
    assert m.statut(acceptees, "v0.7.6", "1234abcd", "v0.7.5") == "a_accepter"
    assert m.statut(acceptees, "v0.7.6", "1234abcd", "v0.7.6") == "acceptee"


def test_comparaison_aux_empreintes() -> None:
    publiees = {"spells.json": "sha256:aa", "spell_levels.json": "sha256:bb", "fr.json": ""}
    locales = {"spells.json": "sha256:aa", "spell_levels.json": "sha256:cc", "fr.json": "sha256:dd", "x.json": "sha256:ee"}
    assert m.ecarts(publiees, locales) == (["spells.json"], ["spell_levels.json"])
    with tempfile.TemporaryDirectory() as dossier:
        fichier = pathlib.Path(dossier) / "vide.json"
        fichier.write_bytes(b"")
        assert m.empreinte(fichier) == "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"


def test_categories_ignorees() -> None:
    categories = ["data-items", "data-languages", "data-quests", "data-achievements", "images-items",
                  "images-spells", "images-spell_states", "images-ui-ornaments", "images-misc-icons"]
    seules = [c for c in categories if not m.re.match(m.ICONES_SEULES, c)]
    assert seules == ["images-spells"]
    assert [c for c in categories if not m.re.search(m.SANS_IMAGES, c)] == categories[:4]


if __name__ == "__main__":
    test_categories_ignorees()
    test_adresses_citees()
    test_acceptation()
    test_comparaison_aux_empreintes()
    print("extraire_le_jeu : tout passe")
