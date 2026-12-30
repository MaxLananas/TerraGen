#!/usr/bin/env python3
"""Télécharge les tuiles BlueMap des lieux de référence (BTE France) et les rend.

Lancé par le job `bluemap-refs` de build.yml (mode=bluemap) : les runners
GitHub Actions ont un accès Internet complet ; l'environnement de
développement, lui, ne joint pas le serveur. Les PNG rendus sont commités
dans docs/bluemap-refs/ pour analyse.

Le script ne lève jamais d'exception globale : chaque échec (réseau, HTTP,
décodage) est consigné dans docs/bluemap-refs/MANIFEST.txt, qui est toujours
écrit et commité — y compris en échec total, pour pouvoir diagnostiquer
depuis le repo ce que le runner a réellement vu.

Formules (lues dans le code officiel BlueMap : webapp JS `Map.loadMapArea`,
`TileLoader`, `LowresTileLoader`, `Utils.pathFromCoords` ; stockage Java
`FileGridStorage.getItemPath`) :
- chemins par chiffres : tuile (5026,-10273) -> x5/0/2/6/z-1/0/2/7/3
- hires : tiles/0/...prbm, tuile = floor((coord - translate[2]) / 512)
  (le settings du serveur donne tileSize [32,32] en chunks)
- lowres lod1 : tiles/1/...png, tuile = floor(coord / 500)

Le .prbm est un PRWM (cf. PRBMLoader.js / PRBMWriter.java) : attributs
position (float32), normal (int8 normalisé), color (uint8), uv, ao,
blocklight, sunlight. Le rendu colorie chaque pixel de la couleur moyenne
des sommets du triangle horizontal supérieur qui le couvre.

Analyse uniquement : ces PNG sont des références visuelles, pas des données
de génération.
"""

import gzip
import math
import struct
import sys
import time
import traceback
import urllib.error
import urllib.request
import zlib
from pathlib import Path

try:  # présent en CI (pip install pillow dans le workflow) ; absent en local
    from PIL import Image
except ImportError:
    Image = None

BASE = "https://map.btefrance.fr/maps/btefrance"
OUT = Path(__file__).resolve().parent.parent / "docs" / "bluemap-refs"
UA = {"User-Agent": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36"}

# Lieux de référence : nom de fichier -> (x, z) blocs BTE.
SITES = {
    "serpent": (2454074, -4996597),          # ancre du lien de l'utilisateur
    "pont-du-gard": (2835378, -4450810),     # monument (l'ancre du lien est la caméra)
    "phare-de-goury": (2573687, -5259407),
    "montmartre-temoin": (2852010, -5052977),  # startPos du serveur : témoin hires
}


def split_path(tx, tz):
    def sp(n):
        return ("-" if n < 0 else "") + "/".join(str(abs(n))) + "/"
    return ("x" + sp(tx) + "z" + sp(tz))[:-1]


def hires_url(x, z):
    tx, tz = math.floor((x - 2) / 512), math.floor((z - 2) / 512)
    return f"{BASE}/tiles/0/{split_path(tx, tz)}.prbm", tx, tz


def lowres_url(tx, tz):
    return f"{BASE}/tiles/1/{split_path(tx, tz)}.png"


def download(url):
    """(octets ou None, description du résultat). Ne lève jamais.

    Un 204 ou un corps vide signifient « tuile absente » côté BlueMap :
    on les rend comme None pour que les replis (.gz) puissent jouer.
    """
    last = "?"
    for attempt in range(3):
        try:
            req = urllib.request.Request(url, headers=UA)
            with urllib.request.urlopen(req, timeout=90) as r:
                data = r.read()
                if r.status == 204 or not data:
                    return None, f"HTTP {r.status} (vide)"
                return data, f"HTTP {r.status}"
        except urllib.error.HTTPError as e:
            last = f"HTTP {e.code}"
            if e.code in (404, 204, 403, 401):
                return None, last
        except Exception as e:
            last = f"{type(e).__name__}: {e}"
        if attempt < 2:
            time.sleep(2 * (attempt + 1))
    return None, last


def maybe_gunzip(data):
    if data[:2] == b"\x1f\x8b":
        return gzip.decompress(data)
    return data


# --- Décodage PRWM (fidèle à PRBMLoader.js) ---------------------------------

ENCODING = {1: "f", 3: "b", 4: "h", 6: "i", 7: "B", 8: "H", 10: "I"}


def parse_prwm(data):
    version, flags = data[0], data[1]
    if version != 1:
        raise ValueError(f"version PRWM non gérée: {version}")
    indexed = bool(flags >> 7 & 1)
    indices_type = flags >> 6 & 1
    big = bool(flags >> 5 & 1)
    attr_count = flags & 0x1F
    e = ">" if big else "<"
    values_number = int.from_bytes(data[2:5], "big" if big else "little")
    indices_number = int.from_bytes(data[5:8], "big" if big else "little")

    pos = 8
    attributes = {}
    for _ in range(attr_count):
        end = data.index(b"\x00", pos)
        name = data[pos:end].decode("ascii", "replace")
        pos = end + 1
        aflags = data[pos]
        pos += 1
        cardinality = (aflags >> 4 & 0x03) + 1
        fmt = ENCODING[aflags & 0x0F]
        pos = -(-pos // 4) * 4  # alignement sur 4
        count = cardinality * values_number
        size = struct.calcsize(fmt)
        values = struct.unpack_from(f"{e}{count}{fmt}", data, pos)
        pos += size * count
        attributes[name] = values

    indices = None
    if indexed:
        pos = -(-pos // 4) * 4
        fmt = "I" if indices_type else "H"
        size = 4 if indices_type else 2
        indices = struct.unpack_from(f"{e}{indices_number}{fmt}", data, pos)

    groups = []
    pos = -(-pos // 4) * 4
    while pos + 4 <= len(data):
        (nxt,) = struct.unpack_from(f"{e}i", data, pos)
        pos += 4
        if nxt == -1:
            break
        material, start, count = struct.unpack_from(f"{e}ii", data, pos)
        groups.append((nxt, start, count))
        pos += 8
    return attributes, indices, groups


def render_topdown(attrs):
    """Vue de dessus : chaque pixel prend la couleur du triangle horizontal supérieur."""
    pos = attrs["position"]
    nrm = attrs["normal"]
    col = attrs["color"]
    nverts = len(pos) // 3
    xs, zs = pos[0::3], pos[2::3]
    x0, x1, z0, z1 = min(xs), max(xs), min(zs), max(zs)
    w, h = max(1, round(x1 - x0)), max(1, round(z1 - z0))
    img = bytearray(w * h * 3)  # noir = vide

    tris = []
    for t in range(0, nverts - 2, 3):
        # normal.y du premier sommet (int8, échelle 127) : face supérieure ?
        if nrm[t * 3 + 1] < 89:  # ~0.7 : plats et pentes douces
            continue
        y = pos[t * 3 + 1]
        if pos[(t + 1) * 3 + 1] != y or pos[(t + 2) * 3 + 1] != y:
            continue  # pas horizontal
        tris.append((y, t))
    tris.sort()  # du plus bas au plus haut : le plus haut gagne

    for _y, t in tris:
        ax, az = pos[t * 3] - x0, pos[t * 3 + 2] - z0
        bx, bz = pos[(t + 1) * 3] - x0, pos[(t + 1) * 3 + 2] - z0
        cx, cz = pos[(t + 2) * 3] - x0, pos[(t + 2) * 3 + 2] - z0
        r = (col[t * 3] + col[(t + 1) * 3] + col[(t + 2) * 3]) // 3
        g = (col[t * 3 + 1] + col[(t + 1) * 3 + 1] + col[(t + 2) * 3 + 1]) // 3
        b = (col[t * 3 + 2] + col[(t + 1) * 3 + 2] + col[(t + 2) * 3 + 2]) // 3
        denom = (bz - cz) * (ax - cx) + (cx - bx) * (az - cz)
        if denom == 0:
            continue
        for pz in range(max(0, math.floor(min(az, bz, cz))), min(h, math.ceil(max(az, bz, cz)))):
            for px in range(max(0, math.floor(min(ax, bx, cx))), min(w, math.ceil(max(ax, bx, cx)))):
                qx, qz = px + 0.5, pz + 0.5
                w0 = ((bz - cz) * (qx - cx) + (cx - bx) * (qz - cz)) / denom
                w1 = ((cz - az) * (qx - cx) + (ax - cx) * (qz - cz)) / denom
                w2 = 1.0 - w0 - w1
                if w0 >= -1e-9 and w1 >= -1e-9 and w2 >= -1e-9:
                    o = (pz * w + px) * 3
                    img[o], img[o + 1], img[o + 2] = r, g, b
    return w, h, bytes(img)


def write_png(path, w, h, rgb):
    def chunk(kind, payload):
        return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload))
    raw = b"".join(b"\x00" + rgb[y * w * 3:(y + 1) * w * 3] for y in range(h))
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    manifest = ["Tuiles BlueMap BTE France — téléchargées par tools/bluemap_refs.py", ""]
    ok = 0

    # Sonde de connectivité (même fichier que le fetch web a réussi à lire).
    _raw, info = download(f"{BASE}/settings.json")
    manifest += [f"sonde settings.json : {info}", ""]

    for name, (x, z) in SITES.items():
        # Hires (.prbm, repli .prbm.gz)
        url, tx, tz = hires_url(x, z)
        raw, info = download(url)
        if raw is None:
            raw2, info2 = download(url + ".gz")
            if raw2 is not None:
                raw, info, url = raw2, info2, url + ".gz"
            else:
                info = f"{info} ; {url}.gz : {info2}"
        if raw is None:
            manifest.append(f"{name} hires tuile ({tx},{tz}) : ABSENTE ({info})")
        else:
            try:
                attrs, _idx, _grp = parse_prwm(maybe_gunzip(raw))
                w, h, rgb = render_topdown(attrs)
                dest = OUT / f"{name}-hires.png"
                write_png(dest, w, h, rgb)
                manifest.append(
                    f"{name} hires tuile ({tx},{tz}) : {info} ({len(raw)} o) {url} "
                    f"-> {dest.name} ({w}x{h}, {dest.stat().st_size} o PNG)"
                )
                ok += 1
            except Exception:
                manifest.append(f"{name} hires tuile ({tx},{tz}) : téléchargée ({info}) mais DÉCODAGE ÉCHOUE\n"
                                + traceback.format_exc(limit=3))
        time.sleep(0.3)

        # Lowres lod1 : grille 3x3 autour du point, assemblée en une image.
        ctx, ctz = math.floor(x / 500), math.floor(z / 500)
        tiles = {}
        for dz in (-1, 0, 1):
            for dx in (-1, 0, 1):
                txx, tzz = ctx + dx, ctz + dz
                url = lowres_url(txx, tzz)
                raw, info = download(url)
                if raw is None:
                    manifest.append(f"{name} lowres ({txx},{tzz}) : ABSENTE ({info})")
                elif not raw.startswith(b"\x89PNG"):
                    manifest.append(f"{name} lowres ({txx},{tzz}) : non-PNG ({info}, {len(raw)} o)")
                else:
                    tiles[(dx, dz)] = raw
                    if dx == 0 and dz == 0:
                        (OUT / f"{name}-lowres.png").write_bytes(raw)
                        manifest.append(f"{name} lowres centre ({txx},{tzz}) : {info} ({len(raw)} o)")
                        ok += 1
                time.sleep(0.3)
        if Image is not None and len(tiles) >= 1:
            size = 500
            canvas = Image.new("RGB", (3 * size, 3 * size), (0, 0, 0))
            import io
            for (dx, dz), raw in tiles.items():
                canvas.paste(Image.open(io.BytesIO(raw)), ((dx + 1) * size, (dz + 1) * size))
            dest = OUT / f"{name}-lowres3x3.png"
            canvas.save(dest)
            manifest.append(f"{name} lowres 3x3 assemblée -> {dest.name} ({dest.stat().st_size} o, {len(tiles)}/9 tuiles)")
        elif tiles:
            for (dx, dz), raw in tiles.items():
                if dx or dz:
                    (OUT / f"{name}-lowres-{dx:+d}_{dz:+d}.png").write_bytes(raw)
            manifest.append(f"{name} lowres : tuiles individuelles sauvées (PIL absent, pas d'assemblage)")

    manifest.append("")
    manifest.append(f"{ok} tuile(s) centrale(s)/hires récupérée(s).")
    (OUT / "MANIFEST.txt").write_text("\n".join(manifest) + "\n", encoding="utf-8")
    print("\n".join(manifest))
    return 0 if ok else 3


if __name__ == "__main__":
    sys.exit(main())
