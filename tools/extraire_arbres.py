#!/usr/bin/env python3
"""Extrait les arbres d'une palette BTE : tools/extraire_arbres.py <Arbres.schem>

Chaque arbre est encadré par deux laines de la couleur de son type, une en bas et une en haut.
Écrit arbres/<type>/<taille>/*.schem, à coller à la main, et assets/arbres.json.gz pour l'outil.
"""
import collections, gzip, json, os, shutil, struct, sys

TYPES = {"light_blue": "conifere", "magenta": "feuillu", "orange": "mediterraneen", "yellow": "fleuri", "brown": "sans_feuilles"}
TRUNK = ("_wall[", "_fence[", "_wood[", "_log[", "basalt", "packed_mud", "mud_bricks", "stone_bricks", "lodestone", "pointed_dripstone", "cobblestone")
AIR = "minecraft:air"


def read(path):
    d, p = gzip.open(path).read(), 0

    def num(k):
        nonlocal p
        v = struct.unpack_from(">" + k, d, p)[0]
        p += struct.calcsize(">" + k)
        return v

    def text():
        nonlocal p
        n = num("H")
        p += n
        return d[p - n:p].decode("utf-8", "replace")

    def value(t):
        nonlocal p
        if t <= 6:
            return num("bhiqfd"[t - 1])
        if t == 7:
            n = num("i")
            p += n
            return d[p - n:p]
        if t == 8:
            return text()
        if t == 9:
            k, n = num("b"), num("i")
            return [value(k) for _ in range(n)]
        if t == 10:
            o = {}
            while k := num("b"):
                name = text()
                o[name] = value(k)
            return o
        return [num("i" if t == 11 else "q") for _ in range(num("i"))]

    kind = num("b")
    text()
    r = value(kind)
    names = {v: k for k, v in r["Palette"].items()}
    size = r["Width"], r["Height"], r["Length"]
    cells, raw, i = {}, r["BlockData"], 0
    for n in range(size[0] * size[1] * size[2]):
        v = s = 0
        while True:
            b = raw[i]
            i += 1
            v |= (b & 127) << s
            s += 7
            if b < 128:
                break
        if names[v] != AIR:
            cells[n % size[0], n // (size[0] * size[2]), n // size[0] % size[2]] = names[v]
    return cells, r["DataVersion"]


def write(path, blocks, size, base, version):
    """`base` : pied du tronc, là où se tient le joueur au collage."""
    palette = {AIR: 0}
    data = bytearray()
    for y in range(size[1]):
        for z in range(size[2]):
            for x in range(size[0]):
                v = palette.setdefault(blocks.get((x, y, z), AIR), len(palette))
                while v > 127:
                    data.append(v & 127 | 128)
                    v >>= 7
                data.append(v)
    tag = lambda t, n: bytes([t]) + struct.pack(">H", len(n)) + n.encode()
    integer = lambda n, v: tag(3, n) + struct.pack(">i", v)
    out = tag(10, "Schematic") + integer("Version", 2) + integer("DataVersion", version)
    for n, v in zip(("Width", "Height", "Length"), size):
        out += tag(2, n) + struct.pack(">h", v)
    out += tag(10, "Metadata")
    for n, v in zip(("WEOffsetX", "WEOffsetY", "WEOffsetZ"), (-base[0], 0, -base[1])):
        out += integer(n, v)
    out += b"\0" + integer("PaletteMax", len(palette)) + tag(10, "Palette")
    out += b"".join(integer(n, v) for n, v in palette.items()) + b"\0"
    out += tag(7, "BlockData") + struct.pack(">i", len(data)) + bytes(data)
    out += tag(9, "BlockEntities") + b"\x0a" + struct.pack(">i", 0) + b"\0"
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(gzip.compress(out, mtime=0))


def main():
    cells, version = read(sys.argv[1])
    marks = collections.defaultdict(list)
    for (x, y, z), s in cells.items():
        # Les laines du panneau de légende sont en haut de la palette, au milieu.
        if s.endswith("_wool") and not (53 <= x <= 57 and z <= 3):
            marks[s[10:-5]].append((x, y, z))
    trees, covered = [], set()
    for color, kind in TYPES.items():
        def inside(a, b):
            low, high = [min(u, v) for u, v in zip(a, b)], [max(u, v) for u, v in zip(a, b)]
            return {p: s for p, s in cells.items() if all(l <= v <= h for l, v, h in zip(low, p, high)) and p not in (a, b)}

        pairs = []
        for a in (m for m in marks[color] if m[1] == 2):
            for b in marks[color]:
                gap = abs(a[0] - b[0]), abs(a[2] - b[2])
                if b[1] > 4 and min(gap) >= 2 and max(gap) <= 24:
                    box = inside(a, b)
                    # Un arbre touche le sol ; entre deux arbres, la boîte est vide ou contient une autre laine.
                    if len(box) > 20 and any(p[1] == 2 for p in box) and not any(p in box for m in TYPES for p in marks[m]):
                        pairs.append((sum(gap), a, b))
        pairs.sort()
        used = set()
        for _, a, b in pairs:
            if a in used or b in used:
                continue
            used |= {a, b}
            box = inside(a, b)
            covered |= box.keys() | {a, b}
            # Une feuille non persistante disparaîtrait en quelques minutes.
            blocks = {p: s.replace("persistent=false", "persistent=true") for p, s in box.items()}
            low = [min(p[k] for p in blocks) for k in range(3)]
            size = [max(p[k] for p in blocks) - low[k] + 1 for k in range(3)]
            blocks = {tuple(v - l for v, l in zip(p, low)): s for p, s in blocks.items()}
            wood = lambda x, y, z: any(t in blocks.get((x, y, z), "") for t in TRUNK)

            def run(c):
                y = 0
                while wood(c[0], y, c[1]):
                    y += 1
                return y

            feet = [(x, z) for x, y, z in blocks if y == 0 and wood(x, 0, z)] or [(x, z) for x, y, z in blocks if y == 0]
            middle = [sum(f[k] for f in feet) / len(feet) for k in (0, 1)]
            base = max(feet, key=lambda c: (run(c), -abs(c[0] - middle[0]) - abs(c[1] - middle[1])))
            trees.append(dict(kind=kind, size=size, base=base, blocks=blocks, at=low))
        for m in marks[color]:
            if m not in used:
                print("laine sans paire :", color, m)
    # Le même arbre est parfois posé deux fois.
    unique = {}
    for t in trees:
        unique.setdefault((t["kind"], tuple(sorted(t["blocks"].items()))), t)
    print(len(trees), "arbres,", len(unique), "différents")
    left = collections.Counter(
        (p[0] // 11 * 11, p[2] // 11 * 11) for p, s in cells.items()
        if p[1] >= 2 and p not in covered and not (52 <= p[0] <= 58 and p[2] <= 4)
    )
    print("blocs hors de tout arbre :", dict(left))

    trees = sorted(unique.values(), key=lambda t: (t["kind"], t["size"][1]))
    shutil.rmtree("arbres", ignore_errors=True)
    palette, count, library = {}, collections.Counter(), []
    for t in trees:
        w, h, l = t["size"]
        kind = t["kind"]
        names = " ".join(t["blocks"].values())
        if kind == "mediterraneen":
            kind = "palmier" if "big_dripleaf" in names else "pin"
        size = "1_petit" if h < 10 else "2_moyen" if h < 16 else "3_grand" if h < 24 else "4_tres_grand"
        count[kind, size] += 1
        name = f"{kind}_{h}m_{chr(96 + count[kind, size])}"
        write(f"arbres/{kind}/{size}/{name}.schem", t["blocks"], t["size"], t["base"], version)
        # Couronne : surface vue du ciel, au-dessus du tiers bas.
        crown = {(x, z) for x, y, z in t["blocks"] if 3 * y >= h}
        library.append(dict(
            name=name, kind=kind, height=h, radius=round((len(crown) / 3.1416) ** 0.5, 2), base=t["base"],
            blocks=[v for (x, y, z), s in sorted(t["blocks"].items(), key=lambda b: (b[0][1], b[0])) for v in (x, y, z, palette.setdefault(s, len(palette)))],
        ))
        print(f"  {name:28} {w:2}x{l:2}  couronne {library[-1]['radius']:4}  {len(t['blocks']):5} blocs  palette {tuple(t['at'])}")
    print(dict(count))
    with open("assets/arbres.json.gz", "wb") as f:
        f.write(gzip.compress(json.dumps(dict(palette=list(palette), trees=library)).encode(), 9, mtime=0))


main()
