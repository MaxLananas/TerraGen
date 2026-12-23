import gzip, struct, sys
def read(path):
    d = gzip.open(path).read(); p = 0
    def take(n):
        nonlocal p; p += n; return d[p-n:p]
    def name(): return take(struct.unpack('>H', take(2))[0]).decode()
    def value(t):
        if t == 1: return take(1)[0]
        if t == 2: return struct.unpack('>H', take(2))[0]
        if t == 3: return struct.unpack('>i', take(4))[0]
        if t == 7: return take(struct.unpack('>i', take(4))[0])
        if t == 8: return name()
        if t == 9:
            k = take(1)[0]; return [value(k) for _ in range(struct.unpack('>i', take(4))[0])]
        if t == 10:
            o = {}
            while (k := take(1)[0]): n = name(); o[n] = value(k)
            return o
        if t == 11: return [value(3) for _ in range(struct.unpack('>i', take(4))[0])]
        raise ValueError(t)
    take(1); name(); s = value(10)
    names = {v: k for k, v in s['Palette'].items()}
    blocks, v, shift = [], 0, 0
    for b in s['BlockData']:
        v |= (b & 127) << shift
        if b & 128: shift += 7
        else: blocks.append(names[v]); v = shift = 0
    return (s['Width'], s['Height'], s['Length'], tuple(s['Offset'])), blocks
a, b = read(sys.argv[1]), read(sys.argv[2])
if a[0] != b[0]: print(f"dimensions differentes {a[0]} / {b[0]}"); sys.exit()
n = sum(x != y for x, y in zip(a[1], b[1]))
print(f"dimensions {a[0]}, {n} blocs differents sur {len(a[1])} ({100*n/len(a[1]):.4f} %)")
