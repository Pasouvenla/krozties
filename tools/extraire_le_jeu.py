#!/usr/bin/env python3
"""Les fichiers de donnees d'une version du jeu, tires des serveurs d'Ankama.

doduda (dofusdude, GPL v3) telecharge sur le CDN d'Ankama les paquets de
donnees et de textes de la version demandee et les deballe en JSON, sans aucune
image. Le dossier `data` obtenu est celui que lit `tools/import_jeu.py`.

L'outil prend la derniere version stable de doduda, celle dont dofusdude se sert
pour ses propres releases, et la compile depuis son code. Une version qui n'a
jamais servi sur cette machine s'accepte une fois, en la nommant, avec
`--accepter`. Quand dofusdude a publie la meme version du jeu, chaque fichier
obtenu se compare a l'empreinte du fichier de leur release.

    python3 tools/extraire_le_jeu.py 3.8.2.5 /chemin/jeu-3.8.2.5
    python3 tools/import_jeu.py /chemin/jeu-3.8.2.5/data

Avec `--icones`, seules les icones des sorts sont tirees, sans la donnee.

Demande git et Go 1.26 ou plus. Rien ne s'ecrit dans le depot : doduda et ses
modules vont dans le cache de l'utilisateur, les donnees dans le dossier donne,
qui doit etre hors du depot.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
DODUDA = "https://github.com/dofusdude/doduda.git"
API = "https://api.github.com/repos/"
# Ce que cite deja le code de la v0.7.5 : le CDN des donnees, l'API de GitHub
# pour la sous-commande `render` (jamais lancee ici) et le texte d'aide.
HOTES_CONNUS = {"cytrus.cdn.ankama.com", "api.github.com", "github.com"}
URL = re.compile(r"https?://([A-Za-z0-9.-]+)")
COMMENTAIRE = re.compile(r"(?<!:)//")
# Les categories que doduda ignore : toutes les images, ou bien tout sauf les
# icones des sorts.
SANS_IMAGES = "images-*"
ICONES_SEULES = r"^(data-|images-(?!spells$)).*"


def cache() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_CACHE_HOME") or pathlib.Path.home() / ".cache") / "krozties"


def github(chemin: str) -> dict:
    requete = urllib.request.Request(
        API + chemin, headers={"Accept": "application/vnd.github+json", "User-Agent": "krozties"}
    )
    with urllib.request.urlopen(requete, timeout=30) as reponse:
        return json.load(reponse)


def hotes_du_code(texte: str) -> set[str]:
    """Les hotes qu'un fichier Go cite hors de ses commentaires de fin de ligne."""
    hotes = set()
    for ligne in texte.splitlines():
        commentaire = COMMENTAIRE.search(ligne)
        code = ligne[: commentaire.start()] if commentaire else ligne
        hotes.update(hote.lower() for hote in URL.findall(code))
    return hotes


def hotes_inconnus(source: pathlib.Path) -> set[str]:
    hotes: set[str] = set()
    for fichier in source.rglob("*.go"):
        if not fichier.name.endswith("_test.go"):
            hotes |= hotes_du_code(fichier.read_text(errors="replace"))
    return hotes - HOTES_CONNUS


def statut(acceptees: dict[str, str], etiquette: str, commit: str, accepter: str | None) -> str:
    """`connue`, `acceptee` (a l'instant), `a_accepter`, ou `deplacee` quand
    l'etiquette ne pointe plus sur le commit accepte."""
    if etiquette in acceptees:
        return "connue" if acceptees[etiquette] == commit else "deplacee"
    return "acceptee" if accepter == etiquette else "a_accepter"


def doduda(accepter: str | None) -> tuple[pathlib.Path, str, str]:
    """Le binaire de la derniere version stable de doduda, son etiquette et son
    commit. Rien ne se compile avant que la version soit acceptee."""
    etiquette = github("dofusdude/doduda/releases/latest")["tag_name"]
    if accepter and accepter != etiquette:
        raise SystemExit(f"La derniere version stable de doduda est {etiquette}, pas {accepter}.")
    racine = cache() / f"doduda-{etiquette}"
    source = racine / "source"
    if not source.exists():
        subprocess.run(
            ["git", "-c", "advice.detachedHead=false", "clone", "--quiet", "--depth", "1", "--branch", etiquette,
             DODUDA, str(source)],
            check=True,
        )
    commit = subprocess.run(
        ["git", "-C", str(source), "rev-parse", "HEAD"], check=True, capture_output=True, text=True
    ).stdout.strip()
    inconnus = hotes_inconnus(source)
    if inconnus:
        raise SystemExit(f"doduda {etiquette} cite des adresses nouvelles : {', '.join(sorted(inconnus))}. Rien n'est compile.")
    registre = cache() / "doduda-acceptees.json"
    acceptees = json.loads(registre.read_text()) if registre.exists() else {}
    etat = statut(acceptees, etiquette, commit, accepter)
    if etat == "deplacee":
        raise SystemExit(f"doduda {etiquette} pointe sur {commit}, accepte sur {acceptees[etiquette]} : rien n'est compile.")
    if etat == "a_accepter":
        precedente = list(acceptees)[-1] if acceptees else None
        changements = (
            f"https://github.com/dofusdude/doduda/compare/{precedente}...{etiquette}"
            if precedente
            else f"https://github.com/dofusdude/doduda/tree/{etiquette}"
        )
        print(
            f"doduda {etiquette} (commit {commit}) n'a jamais servi ici.\n"
            f"Ce qui change : {changements}\n"
            f"Pour l'accepter, relancer avec --accepter {etiquette}",
            file=sys.stderr,
        )
        raise SystemExit(3)
    if etat == "acceptee":
        acceptees[etiquette] = commit
        registre.parent.mkdir(parents=True, exist_ok=True)
        registre.write_text(json.dumps(acceptees, indent=1) + "\n")
    binaire = racine / "doduda"
    if not binaire.exists():
        # Les dependances suivent go.sum ; aucune autre chaine de compilation
        # n'est telechargee.
        env = dict(
            os.environ, GOTOOLCHAIN="local", GOFLAGS="-mod=readonly", GOMODCACHE=str(cache() / "modules-go")
        )
        subprocess.run(["go", "build", "-trimpath", "-o", str(binaire), "."], cwd=source, env=env, check=True)
    return binaire, etiquette, commit


def empreinte(fichier: pathlib.Path) -> str:
    somme = hashlib.sha256()
    with fichier.open("rb") as flux:
        for bloc in iter(lambda: flux.read(1 << 20), b""):
            somme.update(bloc)
    return "sha256:" + somme.hexdigest()


def ecarts(publiees: dict[str, str], locales: dict[str, str]) -> tuple[list[str], list[str]]:
    """Parmi les fichiers que la release et l'extraction ont tous deux, ceux
    qui sont identiques et ceux qui different."""
    communs = sorted(nom for nom in locales if publiees.get(nom, "").startswith("sha256:"))
    return [n for n in communs if publiees[n] == locales[n]], [n for n in communs if publiees[n] != locales[n]]


def comparer(version: str, sortie: pathlib.Path) -> list[str]:
    """Compare l'extraction a la release dofusdude de la meme version, par les
    empreintes que publie GitHub. Rend les fichiers qui different."""
    try:
        release = github(f"dofusdude/dofus3-main/releases/tags/{version}")
    except urllib.error.HTTPError as erreur:
        raison = f"dofusdude n'a pas publie la {version}" if erreur.code == 404 else f"GitHub repond {erreur.code}"
        print(f"Pas de comparaison : {raison}.")
        return []
    except urllib.error.URLError as erreur:
        print(f"Pas de comparaison : {erreur.reason}.")
        return []
    publiees = {a["name"]: a.get("digest") or "" for a in release["assets"]}
    locales = {f.name: empreinte(f) for f in sortie.rglob("*") if f.is_file() and f.name in publiees}
    identiques, differents = ecarts(publiees, locales)
    print(f"{len(identiques)} fichiers identiques a la release dofusdude {version}, {len(differents)} differents.")
    for nom in differents:
        print(f"  different : {nom}")
    return differents


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("version", help="la version du jeu, 3.8.2.5 par exemple")
    parser.add_argument("dossier", type=pathlib.Path, help="ou deposer les donnees, hors du depot")
    parser.add_argument("--jobs", type=int, default=4, help="travaux en parallele")
    parser.add_argument("--accepter", metavar="ETIQUETTE", help="accepte cette version de doduda, la derniere stable")
    parser.add_argument("--icones", action="store_true", help="les seules icones des sorts, sans la donnee")
    args = parser.parse_args()
    dossier = args.dossier.resolve()
    if dossier == ROOT or ROOT in dossier.parents:
        print(f"{dossier} est dans le depot : les donnees du jeu n'y vont pas.", file=sys.stderr)
        return 2
    binaire, etiquette, commit = doduda(args.accepter)
    print(f"doduda {etiquette} ({commit[:12]})")
    sortie = dossier / "data"
    sortie.mkdir(parents=True, exist_ok=True)
    # doduda ecrit son manifeste dans le dossier courant.
    subprocess.run(
        [
            str(binaire), "--headless", "--jobs", str(args.jobs), "--dofus-version", args.version,
            "-i", ICONES_SEULES if args.icones else SANS_IMAGES, "--output", str(sortie),
        ],
        cwd=dossier,
        check=True,
    )
    if args.icones:
        print(f"Icones des sorts dans {sortie}")
        return 0
    for attendu in ("spells.json", "spell_levels.json"):
        if not (sortie / attendu).exists():
            print(f"{attendu} manque dans {sortie}.", file=sys.stderr)
            return 1
    differents = comparer(args.version, sortie)
    print(f"python3 tools/import_jeu.py {sortie}")
    return 4 if differents else 0


if __name__ == "__main__":
    raise SystemExit(main())
