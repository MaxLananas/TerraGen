# Durée de chaque étape, à partir de lignes « horodatage titre : détail ».
import sys
seen, last, title = {}, None, None
for line in sys.stdin:
    t, _, rest = line.partition(' ')
    try: t = float(t)
    except ValueError: continue
    if title is not None: seen[title] = seen.get(title, 0) + t - last
    title, last = rest.split(' :')[0].strip()[:28], t
print('; '.join(f'{k} {v:.1f}s' for k, v in sorted(seen.items(), key=lambda x: -x[1]) if v > 0.2)[:700])
