"""Planche d'essai de fenêtres : `python3 tools/planche_fenetres.py out/fenetres.schem`. Façades tournées vers le sud."""
import gzip, struct, sys

B = {}
def put(x, y, z, s): B[x, y, z] = 'minecraft:' + s

ROD = 'end_rod[facing=up]'
DARK = 'black_concrete'
BACK, ROW, WALL, OUT = 0, 1, 2, 3   # fond sombre, end rods, mur, dehors

def facade(x0, wall, holes, storeys, height):
    """Mur plein sur trois épaisseurs, percé aux fenêtres."""
    for y in range(storeys * height + 1):
        for x in range(6):
            for z in (BACK, ROW, WALL):
                put(x0 + x, y, z, wall)
    for x, y in holes:
        put(x0 + x, y, BACK, DARK)
        for z in (ROW, WALL): B.pop((x0 + x, y, z), None)

def grid(xs, first, tall, storeys=3, height=4):
    return [(x, s * height + first + k) for s in range(storeys) for x in xs for k in range(tall)]

def cornice(x0, y, stairs):
    for x in range(6): put(x0 + x, y, OUT, f'{stairs}_stairs[facing=north,half=top,shape=straight,waterlogged=false]')

def side(kind, facing, half='bottom', opened=True):
    return f'{kind}_trapdoor[facing={facing},half={half},open={str(opened).lower()},powered=false,waterlogged=false]'

WHITE = 'smooth_quartz'

# A. Trappe de face, end rod derrière.
h = grid((1, 4), 1, 2); facade(0, WHITE, h, 3, 4)
for x, y in h: put(x, y, WALL, side('iron', 'north')); put(x, y, ROW, ROD)

# B. Fenêtre de deux blocs : trappes sur les côtés, vues par la tranche, end rods derrière.
o = 8; h2 = [(x, y) for x, y in grid((2, 3), 1, 2)]; facade(o, WHITE, h2, 3, 4)
for x, y in h2: put(o + x, y, WALL, side('iron', 'east' if x == 2 else 'west')); put(o + x, y, ROW, ROD)

# C. Trappes à plat, vues par la tranche : une ligne blanche en haut et en bas, end rod au milieu.
o = 16; facade(o, WHITE, h, 3, 4)
for x, y in h: put(o + x, y, WALL, side('iron', 'north', 'bottom' if y % 4 == 1 else 'top', False)); put(o + x, y, ROW, ROD)

# D. Comme C, avec volets : Montmartre.
o = 24; facade(o, WHITE, h, 3, 4)
for x, y in h:
    put(o + x, y, WALL, side('iron', 'north', 'bottom' if y % 4 == 1 else 'top', False)); put(o + x, y, ROW, ROD)
    for d in (-1, 1): put(o + x + d, y, OUT, side('pale_oak', 'south'))
cornice(o, 12, WHITE)

# E. Comme B, en hauteur de trois blocs : haussmannien, avec bandeau et balcon filant.
o = 32; h3 = grid((2, 3), 1, 3); facade(o, WHITE, h3, 3, 4)
for x, y in h3: put(o + x, y, WALL, side('iron', 'east' if x == 2 else 'west')); put(o + x, y, ROW, ROD)
for x in range(6):
    put(o + x, 8, OUT, 'smooth_quartz_slab[type=top,waterlogged=false]')
    put(o + x, 9, OUT, f'iron_bars[east={str(x < 5).lower()},north=false,south=false,waterlogged=false,west={str(x > 0).lower()}]')
cornice(o, 12, WHITE)

W = max(k[0] for k in B) + 1; H = max(k[1] for k in B) + 1; L = 4
names = ['minecraft:air'] + sorted(set(B.values())); index = {n: i for i, n in enumerate(names)}
data = bytes(index[B.get((x, y, z), 'minecraft:air')] for y in range(H) for z in range(L) for x in range(W))
def name(t, n): return bytes([t]) + struct.pack('>H', len(n)) + n.encode()
def integer(n, v): return name(3, n) + struct.pack('>i', v)
out = name(10, 'Schematic') + integer('Version', 2) + integer('DataVersion', 5141) + integer('PaletteMax', len(names))
for n, v in (('Width', W), ('Height', H), ('Length', L)): out += name(2, n) + struct.pack('>h', v)
out += name(10, 'Palette') + b''.join(integer(n, i) for n, i in index.items()) + b'\0'
out += name(7, 'BlockData') + struct.pack('>i', len(data)) + data + b'\0'
gzip.open(sys.argv[1], 'wb').write(out); print(W, H, L, len(names), 'blocs différents')
