//! Voirie au quart de bloc : bords de trottoir et passages piétons, dessinés par des escaliers enfoncés dans
//! le sol. La partie basse d'un escalier fait un trait sombre, large d'un demi-bloc, qui suit les courbes.

use crate::build::{self, Rings};
use crate::ground::{Cover, Field, Role, Site, Way, nearest, neighbours};
use crate::ign::Bounds;
use crate::net::{self, Kind};
use crate::par;
use crate::projection::from_geo;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    None,
    Road,
    Walk,
}

/// Plan de voirie d'une ville, en blocs : le tracé exact des bordures.
#[derive(Default)]
pub struct Plan {
    pub road: Vec<Rings>,
    pub walk: Vec<Rings>,
    pub stairs: Vec<Rings>,
}

/// Plan de voirie de Paris. `None` hors de la ville.
pub fn paris(b: Bounds) -> Option<crate::Result<Plan>> {
    if b.lat1 < 48.815 || b.lat0 > 48.903 || b.lon1 < 2.223 || b.lon0 > 2.471 {
        return None;
    }
    let load = |name: &str| -> crate::Result<Vec<Rings>> {
        let (w, s, e, n) = (b.lon0, b.lat0, b.lon1, b.lat1);
        let shape = format!("{w:.6}%20{s:.6},{e:.6}%20{s:.6},{e:.6}%20{n:.6},{w:.6}%20{n:.6},{w:.6}%20{s:.6}");
        let url = format!(
            "https://opendata.paris.fr/api/explore/v2.1/catalog/datasets/plan-de-voirie-{name}/exports/geojson\
             ?where=intersects(geo_shape,geom%27POLYGON(({shape}))%27)"
        );
        let data = net::fetch(&url, Kind::Json)?;
        let v: Value = serde_json::from_slice(&data)?;
        let ring = |r: &Value| -> Vec<[f64; 2]> {
            let points = r.as_array().into_iter().flatten();
            points.filter_map(|p| from_geo(p[0].as_f64()?, p[1].as_f64()?)).collect()
        };
        let rings = |p: &Value| -> Rings { p.as_array().into_iter().flatten().map(ring).collect() };
        let mut out = Vec::new();
        for f in v["features"].as_array().ok_or("plan de voirie illisible")? {
            let g = &f["geometry"];
            match g["type"].as_str() {
                Some("Polygon") => out.push(rings(&g["coordinates"])),
                Some("MultiPolygon") => out.extend(g["coordinates"].as_array().into_iter().flatten().map(rings)),
                _ => {}
            }
        }
        Ok(out)
    };
    Some(std::thread::scope(|s| {
        let walk = par::spawn(s, || load("trottoirs-emprises"));
        let stairs = par::spawn(s, || load("voies-en-escalier"));
        let road = load("chaussees")?;
        Ok(Plan { road, walk: par::join(walk)?, stairs: par::join(stairs)? })
    }))
}

/// Grille deux fois plus fine que celle des blocs.
pub struct Quarters {
    w: usize,
    l: usize,
    pub zone: Vec<Zone>,
}

impl Quarters {
    /// Quarts d'un bloc : nord-ouest, nord-est, sud-ouest, sud-est.
    pub fn of(&self, field: &Field, i: usize) -> [usize; 4] {
        let q = 2 * (i / field.w) * self.w + 2 * (i % field.w);
        [q, q + 1, q + self.w, q + self.w + 1]
    }

    fn cell(&self, q: usize) -> usize {
        q / self.w / 2 * (self.w / 2) + q % self.w / 2
    }

    fn center(&self, site: &Site, q: usize) -> [f64; 2] {
        [site.x0 as f64 + (q % self.w) as f64 / 2. + 0.25, site.z0 as f64 + (q / self.w) as f64 / 2. + 0.25]
    }

    fn index(&self, site: &Site, [x, z]: [i32; 2]) -> Option<usize> {
        let (x, z) = (x - 2 * site.x0, z - 2 * site.z0);
        (x >= 0 && z >= 0 && (x as usize) < self.w && (z as usize) < self.l).then(|| z as usize * self.w + x as usize)
    }

    fn inside(&self, site: &Site, shapes: &[Rings]) -> Vec<usize> {
        let double = |r: &Rings| -> Rings { r.iter().map(|r| r.iter().map(|p| p.map(|v| 2. * v)).collect()).collect() };
        shapes.iter().flat_map(|r| build::fill(&double(r))).filter_map(|c| self.index(site, c)).collect()
    }

    /// Quarts à moins de `reach` d'une voie, avec leur distance et le côté (-1 à gauche, 1 à droite).
    fn along(&self, site: &Site, way: &Way, reach: f64) -> Vec<(usize, f64, f64)> {
        let field = Field { w: self.w / 2, l: self.l / 2 };
        let cells = way.cells(reach).filter_map(|c| site.cell(&field, c));
        let near = |q: usize| {
            let (d, a) = nearest(way, self.center(site, q));
            (d <= reach).then_some((q, d, a.t.signum()))
        };
        cells.flat_map(|i| self.of(&field, i)).filter_map(near).collect()
    }
}

/// Sépare chaussées et trottoirs. `solid` : sol dur, ou caché sous un arbre.
pub fn split(
    site: &Site,
    field: &Field,
    ways: &[Way],
    plan: &Plan,
    scale: f64,
    solid: &dyn Fn(usize) -> bool,
) -> Quarters {
    let (w, l) = (2 * field.w, 2 * field.l);
    let n = w * l;
    let mut out = Quarters { w, l, zone: vec![Zone::None; n] };
    // Chaussée la plus proche : distance au bord, et côté.
    let mut edge = vec![(f64::MAX, 0usize, 0.); n];
    let roads: Vec<&Way> = ways.iter().filter(|w| w.car && !w.area && !w.planned).collect();
    for (k, way) in roads.iter().enumerate() {
        for (q, d, side) in out.along(site, way, way.half + 4.) {
            if d - way.half < edge[q].0 {
                edge[q] = (d - way.half, k, side);
            }
        }
    }
    for q in 0..n {
        if edge[q].0 <= 0. {
            out.zone[q] = Zone::Road;
        }
    }
    for way in ways.iter().filter(|w| w.role == Role::Walk && !w.area) {
        for (q, d, _) in out.along(site, way, way.half + 2.) {
            let (gap, k, _) = edge[q];
            if out.zone[q] == Zone::Road || !solid(out.cell(q)) {
                continue;
            }
            // Entre la chaussée tracée et le trottoir : du stationnement, donc encore la chaussée.
            let between = gap < f64::MAX && {
                let middle = out.center(site, q);
                let (_, a) = nearest(way, middle);
                let foot = point(way, a.s);
                d > way.half && nearest(roads[k], foot).0 > gap + roads[k].half
            };
            out.zone[q] = if between { Zone::Road } else { Zone::Walk };
        }
    }
    for q in 0..n {
        let (gap, k, side) = edge[q];
        if out.zone[q] == Zone::None && gap <= 2. * scale && solid(out.cell(q)) {
            let tagged = roads[k].walks[(side > 0.) as usize];
            if tagged {
                out.zone[q] = Zone::Walk;
            }
        }
    }
    // Éclat pris entre deux voies parallèles ou au milieu d'un carrefour : ce n'est pas un trottoir.
    let before = out.zone.clone();
    let meets = |q: usize, dx: i32, dz: i32| {
        let (x, z) = ((q % w) as i32, (q / w) as i32);
        let ahead = (1..=5).map(|k| (x + k * dx, z + k * dz));
        let inside = ahead.take_while(|p| p.0 >= 0 && p.1 >= 0 && p.0 < w as i32 && p.1 < l as i32);
        let first = inside.map(|p| before[p.1 as usize * w + p.0 as usize]).find(|z| *z != Zone::Walk);
        first == Some(Zone::Road)
    };
    for q in (0..n).filter(|&q| before[q] == Zone::Walk) {
        if [(1, 0), (0, 1), (1, 1), (1, -1)].iter().any(|&(x, z)| meets(q, x, z) && meets(q, -x, -z)) {
            out.zone[q] = Zone::Road;
        }
    }
    let walk: Vec<bool> = out.zone.iter().map(|z| *z == Zone::Walk).collect();
    let small = Field { w, l }.components(&walk).into_iter().filter(|c| c.len() < 24);
    small.flatten().for_each(|q| out.zone[q] = Zone::Road);
    // Le plan de la ville l'emporte.
    for (shapes, zone) in [(&plan.road, Zone::Road), (&plan.walk, Zone::Walk), (&plan.stairs, Zone::None)] {
        for q in out.inside(site, shapes) {
            out.zone[q] = zone;
        }
    }
    out
}

/// Point d'une voie à l'abscisse `s`.
fn point(way: &Way, mut s: f64) -> [f64; 2] {
    for p in way.points.windows(2) {
        let length = (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]);
        if s <= length && length > 1e-6 {
            return std::array::from_fn(|k| p[0][k] + (p[1][k] - p[0][k]) * s / length);
        }
        s -= length;
    }
    *way.points.last().unwrap()
}

/// Bloc remplacé par un escalier enfoncé : quarts qui restent au niveau du sol.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Kerb(u8),
    White(u8),
}

/// Pas de mesure le long et en travers d'une voie, en blocs.
const ALONG: f64 = 0.3;
const ACROSS: f64 = 0.2;

/// Ligne peinte reconnue sur la photo : un point tous les `ALONG`, et là où elle est peinte.
struct Line {
    points: Vec<[f64; 2]>,
    on: Vec<bool>,
}

impl Line {
    fn painted(&self) -> usize {
        self.on.iter().filter(|o| **o).count()
    }

    fn heading(&self, i: usize) -> [f64; 2] {
        let (a, b) = (self.points[i.saturating_sub(5)], self.points[(i + 5).min(self.points.len() - 1)]);
        let d = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
        [(b[0] - a[0]) / d, (b[1] - a[1]) / d]
    }

    /// Quarts de bloc du tracé : une rangée de blocs avance toujours d'un seul tenant, les marches sont régulières.
    fn draw(&self) -> Vec<[i32; 2]> {
        let mut out = Vec::new();
        for pair in simplify(&self.points, 0.5).windows(2) {
            let (a, b) = (self.points[pair[0]], self.points[pair[1]]);
            let main = ((b[1] - a[1]).abs() > (b[0] - a[0]).abs()) as usize;
            let run = b[main] - a[main];
            if run.abs() < 1e-6 {
                continue;
            }
            let (from, to) = (a[main].min(b[main]).floor() as i32, a[main].max(b[main]).ceil() as i32);
            for c in from..to {
                let u = (c as f64 + 0.5 - a[main]) / run;
                let i = pair[0] as f64 + u * (pair[1] - pair[0]) as f64;
                if !(0. ..=1.).contains(&u) || !self.on[i as usize] {
                    continue;
                }
                let side = (2. * (a[1 - main] + u * (b[1 - main] - a[1 - main]))).floor() as i32;
                for half in 0..2 {
                    let mut q = [side; 2];
                    q[main] = 2 * c + half;
                    out.push(q);
                }
            }
        }
        out
    }
}

/// Sommets à garder pour que la ligne brisée ne s'écarte pas de plus de `gap` (Douglas-Peucker).
fn simplify(points: &[[f64; 2]], gap: f64) -> Vec<usize> {
    let last = points.len() - 1;
    let (mut keep, mut todo) = (vec![0, last], vec![(0, last)]);
    while let Some((a, b)) = todo.pop() {
        let (p, q) = (points[a], points[b]);
        let d = (q[0] - p[0]).hypot(q[1] - p[1]).max(1e-6);
        let off = |i: usize| {
            let v = points[i];
            ((v[0] - p[0]) * (q[1] - p[1]) - (v[1] - p[1]) * (q[0] - p[0])).abs() / d
        };
        if let Some(far) = (a + 1..b).max_by(|&i, &j| off(i).total_cmp(&off(j))).filter(|&i| off(i) > gap) {
            keep.push(far);
            todo.extend([(a, far), (far, b)]);
        }
    }
    keep.sort_unstable();
    keep
}

/// Chemin le mieux marqué d'un bout à l'autre de la voie : (rang, écart) à chaque pas. Un trou coûte peu, un saut cher.
fn track(gain: &[f64], n: usize, m: usize) -> (f64, Vec<(usize, usize)>) {
    const TURN: f64 = 0.3;
    let mut sum = vec![0.; n * m];
    let mut from = vec![usize::MAX; n * m];
    let mut end = (0., 0);
    for i in 0..n {
        for j in 0..m {
            let c = i * m + j;
            if i > 0 {
                for o in j.saturating_sub(1)..(j + 2).min(m) {
                    let v = sum[c - m - j + o] - if o == j { 0. } else { TURN };
                    if v > sum[c] {
                        (sum[c], from[c]) = (v, c - m - j + o);
                    }
                }
            }
            sum[c] += gain[c];
            if sum[c] > end.0 {
                end = (sum[c], c);
            }
        }
    }
    let mut path = Vec::new();
    let mut c = end.1;
    while c != usize::MAX {
        path.push((c / m, c % m));
        c = from[c];
    }
    path.reverse();
    (end.0, path)
}

/// Remet au propre ce que la photo montre d'une ligne : plein sans trou, ou tirets réguliers ; rien si ce n'est ni l'un
/// ni l'autre. `metre` : pas de mesure dans un mètre.
fn regular(seen: &[bool], metre: f64) -> Vec<bool> {
    let n = seen.len();
    let steps = |m: f64| ((m * metre).round() as usize).max(1);
    let runs = |v: &[bool], value: bool| -> Vec<(usize, usize)> {
        let mut at = 0;
        let sizes = v.chunk_by(|a, b| a == b).map(|r| (r[0], r.len()));
        let all = sizes.map(|(on, size)| {
            at += size;
            (on, at - size, at)
        });
        all.filter(|r| r.0 == value).map(|r| (r.1, r.2)).collect()
    };
    let fill = |v: &mut Vec<bool>, longest: usize| {
        for (a, b) in runs(v, false) {
            if a > 0 && b < n && b - a <= longest {
                v[a..b].fill(true);
            }
        }
    };
    let mut close = seen.to_vec();
    fill(&mut close, steps(0.7));
    // Plein : presque tout est peint sur douze mètres. Les tirets les plus serrés n'en couvrent que les deux tiers.
    let mut out = vec![false; n];
    let window = steps(12.).min(n);
    let mut count = close[..window].iter().filter(|s| **s).count();
    for a in 0..=n - window {
        if a > 0 {
            count = count + close[a + window - 1] as usize - close[a - 1] as usize;
        }
        if count as f64 >= 0.84 * window as f64 && window >= steps(8.) {
            out[a..a + window].fill(true);
        }
    }
    for (a, b) in runs(&close, true) {
        if b - a >= steps(7.) {
            out[a..b].fill(true);
        }
    }
    // Le bout de la ligne est là où on cesse de la voir.
    for (a, b) in runs(&out.clone(), true) {
        let first = close[a..b].iter().position(|s| *s).unwrap_or(0);
        let last = close[a..b].iter().rposition(|s| *s).unwrap_or(0);
        out[a..a + first].fill(false);
        out[a + last + 1..b].fill(false);
    }
    // Une voiture ou une ombre cache un morceau de ligne pleine.
    fill(&mut out, steps(5.));
    let mut dashed = Vec::new();
    // Tirets serrés : la photo comble presque leurs intervalles, mais les creux qui restent tombent en rythme.
    for (a, b) in runs(&out.clone(), true) {
        let count = ((b - a) as f64 / steps(40.) as f64).ceil() as usize;
        let parts: Vec<_> = (0..count).map(|k| (a + (b - a) * k / count, a + (b - a) * (k + 1) / count)).collect();
        let found: Vec<_> = parts
            .iter()
            .map(|&(a, b)| {
                let holes = seen[a..b].iter().filter(|s| !**s).count();
                (20 * holes > b - a).then(|| dashes(&seen[a..b], metre, 5.5)).flatten()
            })
            .collect();
        if 2 * found.iter().flatten().count() <= count {
            continue;
        }
        let Some(usual) = found.iter().flatten().next().copied() else { continue };
        for (&(a, b), (dash, period, phase)) in parts.iter().zip(found.iter().map(|f| f.unwrap_or(usual))) {
            for (i, o) in out[a..b].iter_mut().enumerate() {
                *o = (i as f64 + phase).rem_euclid(period) < dash;
            }
        }
        dashed.push((a, b));
    }
    for (a, b) in runs(&out, false) {
        if dashed.iter().any(|d| d.0 <= a && b <= d.1) {
            continue;
        }
        let count = ((b - a) as f64 / steps(40.) as f64).ceil() as usize;
        for k in 0..count {
            let (a, b) = (a + (b - a) * k / count, a + (b - a) * (k + 1) / count);
            let (Some(first), Some(last)) = (close[a..b].iter().position(|s| *s), close[a..b].iter().rposition(|s| *s))
            else {
                continue;
            };
            let part = &close[a + first..=a + last];
            if let Some((dash, period, phase)) = dashes(part, metre, 13.5) {
                for (i, o) in out[a + first..=a + last].iter_mut().enumerate() {
                    *o = (i as f64 + phase).rem_euclid(period) < dash;
                }
            }
        }
    }
    out
}

/// Longueur, période et départ des tirets qui expliquent le mieux ce qu'on voit, s'ils l'expliquent assez.
fn dashes(seen: &[bool], metre: f64, longest: f64) -> Option<(f64, f64, f64)> {
    let on = seen.iter().filter(|s| **s).count() as f64;
    let off = seen.len() as f64 - on;
    // Un tiret fait trois mètres en France ; seul l'intervalle change.
    const DASH: f64 = 3.;
    let mut best = (0.55, None);
    let long = DASH * metre;
    for tenth in 40..=(10. * longest) as usize {
        let period = tenth as f64 / 10. * metre;
        // Il faut au moins deux tirets et demi pour parler de rythme.
        if (seen.len() as f64) < 2. * period + 0.5 * long {
            break;
        }
        let mut phase = 0.;
        while phase < period {
            let (mut hit, mut miss) = (0., 0.);
            for (i, s) in seen.iter().enumerate() {
                if (i as f64 + phase).rem_euclid(period) < long {
                    *(if *s { &mut hit } else { &mut miss }) += 1.;
                }
            }
            let score = hit / on - miss / off.max(1.);
            if score > best.0 {
                best = (score, Some((long, period, phase)));
            }
            phase += 0.5 * metre;
        }
    }
    best.1
}

/// Lignes blanches de la chaussée, là où la photo aérienne les montre : axes et files.
/// Chaque ligne est suivie sur toute sa longueur, reconnue pleine ou en tirets, puis retracée droite.
/// `light` : clarté de la photo à une longitude et une latitude. Renvoie les quarts peints.
pub fn lines(
    site: &Site,
    quarters: &Quarters,
    ways: &[Way],
    scale: f64,
    geo: &(dyn Fn([f64; 2]) -> Option<[f64; 2]> + Sync),
    light: &(dyn Fn([f64; 2]) -> Option<f64> + Sync),
) -> Vec<usize> {
    let roads: Vec<&Way> = ways.iter().filter(|w| w.car && !w.area && w.half >= 2.2).collect();
    let found = crate::par::each(roads.len(), &|k| {
        let way = roads[k];
        let length: f64 = way.points.windows(2).map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1])).sum();
        let (n, side) = ((length / ALONG) as usize, ((way.half - 0.8) / ACROSS) as i32);
        let m = (2 * side + 1).max(0) as usize;
        if n < 20 || m < 5 {
            return Vec::new();
        }
        // Une ligne de mesure en travers de la voie, tous les 30 cm, avec de quoi regarder de chaque côté.
        let apart = (0.5 * scale / ACROSS).round().max(1.) as usize;
        let edge = (1. / ACROSS) as usize;
        let pad = apart.max(edge);
        let wide = m + 2 * pad;
        let mut cells: Vec<Option<usize>> = Vec::with_capacity(n * wide);
        let mut lights: Vec<Option<f64>> = Vec::with_capacity(n * wide);
        let frame = |i: usize| {
            let s = i as f64 * ALONG;
            let (p, a, b) = (point(way, s), point(way, (s - 1.).max(0.)), point(way, (s + 1.).min(length)));
            let d = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
            (p, [-(b[1] - a[1]) / d, (b[0] - a[0]) / d])
        };
        for i in 0..n {
            let (p, out) = frame(i);
            let far = pad as f64 + side as f64;
            let spot = |t: f64| [p[0] + out[0] * t, p[1] + out[1] * t];
            // Sur quelques mètres la projection est droite : ses deux bouts suffisent.
            let ends = geo(spot(-far * ACROSS)).zip(geo(spot(far * ACROSS)));
            for j in 0..wide {
                let q = quarters
                    .index(site, spot((j as f64 - far) * ACROSS).map(|v| (2. * v).floor() as i32))
                    .filter(|&q| quarters.zone[q] == Zone::Road);
                let k = j as f64 / (wide - 1) as f64;
                let at = |(a, b): ([f64; 2], [f64; 2])| light([a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k]);
                lights.push(q.and(ends).and_then(at));
                cells.push(q);
            }
        }
        // Un trait est plus clair que ce qui le borde des deux côtés, à un demi-mètre.
        let stripe = |i: usize, j: usize| {
            let c = i * wide + pad + j;
            // Pas contre la bordure, dont le granit est clair aussi.
            let clear = cells[c - edge].is_some() && cells[c + edge].is_some();
            match (clear, lights[c], lights[c - apart], lights[c + apart]) {
                (true, Some(c), Some(l), Some(r)) => (c - l.max(r)).clamp(-6., 10.),
                _ => -6.,
            }
        };
        // Lissé sur trois mètres dans le sens de la rue : un reflet ou un toit de voiture ne tient pas la distance.
        let half = (1.5 * scale / ALONG) as usize;
        let mut score = vec![0.; n * m];
        for j in 0..m {
            let mut total = vec![0.; n + 1];
            (0..n).for_each(|i| total[i + 1] = total[i] + stripe(i, j));
            for i in 0..n {
                let (from, to) = (i.saturating_sub(half), (i + half + 1).min(n));
                score[i * m + j] = (total[to] - total[from]) / (to - from) as f64;
            }
        }
        let mut gain: Vec<f64> = score.iter().map(|s| ((s - 1.4) / 2.).clamp(-0.12, 1.)).collect();
        let metre = scale / ALONG;
        let mut out = Vec::new();
        for _ in 0..12 {
            let (total, path) = track(&gain, n, m);
            if total < 6. * metre * 0.4 {
                break;
            }
            let weight: Vec<f64> = path.iter().map(|&(i, j)| gain[i * m + j].max(0.) + 1e-3).collect();
            let force: Vec<f64> = path
                .iter()
                .map(|&(i, j)| {
                    let row = i.saturating_sub(1)..(i + 2).min(n);
                    let mean = |j: usize| row.clone().map(|i| stripe(i, j)).sum::<f64>() / row.len() as f64;
                    (j.saturating_sub(1)..(j + 2).min(m)).map(mean).fold(f64::MIN, f64::max)
                })
                .collect();
            // Le contraste d'une ligne dépend de l'ombre et de l'usure : le seuil suit ce qu'elle a de plus net autour.
            let around = (20. * metre) as usize;
            let seen: Vec<bool> = (0..path.len())
                .map(|k| {
                    let mut near = force[k.saturating_sub(around)..(k + around + 1).min(path.len())].to_vec();
                    near.sort_unstable_by(f64::total_cmp);
                    force[k] > (0.4 * near[near.len() * 9 / 10]).clamp(1., 2.5)
                })
                .collect();
            // Droite ajustée sur six mètres de part et d'autre : le tracé ne tremble plus.
            let reach = (6. * metre) as usize;
            let points = (0..path.len())
                .map(|k| {
                    let (mut w, mut x, mut y, mut xx, mut xy) = (0., 0., 0., 0., 0.);
                    for o in k.saturating_sub(reach)..(k + reach + 1).min(path.len()) {
                        let (g, u, v) = (weight[o], o as f64 - k as f64, path[o].1 as f64);
                        w += g;
                        x += g * u;
                        y += g * v;
                        xx += g * u * u;
                        xy += g * u * v;
                    }
                    let d = w * xx - x * x;
                    let j = if d > 1e-6 { (y * xx - x * xy) / d } else { y / w };
                    let j = j.clamp(path[k].1 as f64 - 3., path[k].1 as f64 + 3.);
                    let (p, out) = frame(path[k].0);
                    let t = (j - side as f64) * ACROSS;
                    [p[0] + out[0] * t, p[1] + out[1] * t]
                })
                .collect();
            for &(i, j) in &path {
                for o in j.saturating_sub(5)..(j + 6).min(m) {
                    gain[i * m + o] = -1.;
                }
            }
            let line = Line { points, on: regular(&seen, metre) };
            if std::env::var_os("TERRAGEN_FACADES").is_some() {
                let show = |v: &[bool]| v.iter().step_by(2).map(|s| if *s { '#' } else { '.' }).collect::<String>();
                let end = line.points[line.points.len() - 1];
                println!("LIGNE {:.0?} {end:.0?} {total:.0}\n  {}\n  {}", line.points[0], show(&seen), show(&line.on));
            }
            if line.painted() as f64 >= 5. * metre {
                out.push(line);
            }
        }
        out
    });
    let mut found: Vec<Line> = found.into_iter().flatten().collect();
    found.sort_by_key(|l| std::cmp::Reverse(l.painted()));
    // Points de `b` le long desquels `a` court en parallèle, à moins de `gap`.
    let beside = |a: &Line, b: &Line, i: usize, gap: f64| {
        let (p, u) = (b.points[i], b.heading(i));
        a.points.iter().enumerate().step_by(3).any(|(k, v)| {
            (v[0] - p[0]).hypot(v[1] - p[1]) < gap && {
                let h = a.heading(k);
                (h[0] * u[0] + h[1] * u[1]).abs() > 0.9
            }
        })
    };
    // Deux voies voisines voient la même ligne : la mieux marquée reste.
    // Une flèche peinte au milieu d'une file passe aussi pour un trait, à moins de deux mètres du vrai.
    let mut kept: Vec<Line> = Vec::new();
    for mut line in found {
        for i in 0..line.points.len() {
            if line.on[i] && kept.iter().any(|k| beside(k, &line, i, 2.1 * scale)) {
                line.on[i] = false;
            }
        }
        if line.painted() as f64 * ALONG >= 9. * scale {
            kept.push(line);
        }
    }
    // Au moins trois traits serrés de proche en proche : un passage piéton ou des hachures, pas des files.
    let mut group: Vec<usize> = (0..kept.len()).collect();
    for a in 0..kept.len() {
        for b in 0..a {
            let (long, short) = if kept[a].painted() > kept[b].painted() { (a, b) } else { (b, a) };
            let on: Vec<usize> = (0..kept[short].on.len()).filter(|&i| kept[short].on[i]).step_by(5).collect();
            let near = on.iter().filter(|&&i| beside(&kept[long], &kept[short], i, 2.4 * scale)).count();
            if 2 * near > on.len() {
                let (from, to) = (group[a], group[b]);
                group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
            }
        }
    }
    let hatched = |k: usize| group.iter().filter(|g| **g == group[k]).count() >= 3;
    let mut out: Vec<usize> = (0..kept.len())
        .filter(|&k| !hatched(k))
        .flat_map(|k| kept[k].draw())
        .filter_map(|c| quarters.index(site, c))
        .filter(|&q| quarters.zone[q] == Zone::Road)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// `level` : hauteur du sol ; `free` : bloc où l'on peut mettre un escalier.
pub fn marks(
    site: &Site,
    field: &Field,
    quarters: &Quarters,
    ways: &[Way],
    crossings: &[[f64; 2]],
    lines: &[usize],
    level: &[i32],
    scale: f64,
    free: &dyn Fn(usize) -> bool,
) -> Vec<Option<Mark>> {
    let (w, l) = (quarters.w, quarters.l);
    let zone = &quarters.zone;
    // Le trait est du côté de la chaussée ; une marche d'un bloc se voit déjà toute seule.
    let groove = |q: usize| {
        let (x, z) = (q % w, q / w);
        let near =
            [(x > 0).then(|| q - 1), (x + 1 < w).then(|| q + 1), (z > 0).then(|| q - w), (z + 1 < l).then(|| q + w)];
        zone[q] == Zone::Road
            && near
                .into_iter()
                .flatten()
                .any(|o| zone[o] == Zone::Walk && level[quarters.cell(o)] == level[quarters.cell(q)])
    };
    let mut white = vec![false; zone.len()];
    let mut line = vec![false; zone.len()];
    lines.iter().for_each(|&q| line[q] = true);
    // Bandes d'un demi-bloc dans le sens de la rue, une tous les blocs et demi environ, sur 4 m de long.
    let reach = 2. * scale;
    for c in crossings {
        let roads = ways.iter().filter(|w| w.car && !w.area).map(|w| (w, nearest(w, *c)));
        let Some((way, (_, a))) = roads.filter(|(_, n)| n.0 < 2.).min_by(|a, b| a.1.0.total_cmp(&b.1.0)) else {
            continue;
        };
        let (p, q) = (point(way, (a.s - 2.).max(0.)), point(way, a.s + 2.));
        let length = (q[0] - p[0]).hypot(q[1] - p[1]);
        if length < 0.5 {
            continue;
        }
        let u = [(q[0] - p[0]) / length, (q[1] - p[1]) / length];
        for cell in build::around(c.map(|v| v.floor() as i32), 14).filter_map(|c| site.cell(field, c)) {
            for q in quarters.of(field, cell) {
                let m = quarters.center(site, q);
                let d = [m[0] - c[0], m[1] - c[1]];
                let (s, t) = (d[0] * u[0] + d[1] * u[1], d[0] * u[1] - d[1] * u[0]);
                // Reste dans cette rue, pas dans celle d'à côté.
                let own = t.abs() < way.half + 3.;
                if zone[q] == Zone::Road && own && s.abs() <= reach + 1. {
                    // Les lignes s'arrêtent avant le passage.
                    line[q] = false;
                    white[q] &= s.abs() > reach;
                }
            }
        }
        // Un rectangle tourné dans l'axe de la rue et centré entre ses bords, quel que soit le point donné par la carte.
        let spot = |s: f64, t: f64| [c[0] + u[0] * s + u[1] * t, c[1] + u[1] * s - u[0] * t];
        let road = |p: [f64; 2]| {
            quarters.index(site, p.map(|v| (2. * v).floor() as i32)).is_some_and(|q| zone[q] == Zone::Road)
        };
        let limit = (4. * (way.half + 3.)) as i32;
        let side = |sign: f64| {
            let edge = |s: f64| (0..limit).take_while(|&k| road(spot(s, sign * k as f64 / 4.))).count() as f64 / 4.;
            // Le bord médian : un angle de trottoir ne décale pas tout le passage.
            let mut edges = [edge(-reach), edge(-reach / 2.), edge(0.), edge(reach / 2.), edge(reach)];
            edges.sort_unstable_by(f64::total_cmp);
            edges[2]
        };
        let (left, right) = (side(-1.), side(1.));
        let (middle, width) = ((right - left) / 2., right + left);
        // L'écart est un nombre entier de demi-blocs sur chaque rangée : les bandes se répètent à l'identique en biais.
        let lean = u[0].abs().max(u[1].abs());
        let period = (2. * 1.5 / lean).round() / 2. * lean;
        let count = ((width - 0.5) / period).floor().max(0.) as i32 + 1;
        for k in 0..count {
            let t = middle + (k as f64 - (count - 1) as f64 / 2.) * period;
            let stripe = Line { points: vec![spot(-reach, t), spot(reach, t)], on: vec![true; 2] };
            let cells: Vec<usize> = stripe.draw().into_iter().filter_map(|c| quarters.index(site, c)).collect();
            // Une bande est entière ou absente : rognée par le trottoir, elle déforme le passage.
            if cells.iter().filter(|&&q| zone[q] == Zone::Road).count() * 5 >= cells.len() * 4 {
                cells.into_iter().filter(|&q| zone[q] == Zone::Road).for_each(|q| white[q] = true);
            }
        }
    }
    (0..field.w * field.l)
        .map(|i| {
            if !free(i) {
                return None;
            }
            let of = quarters.of(field, i);
            let mask = |f: &dyn Fn(usize) -> bool| (0..4).filter(|&k| f(of[k])).map(|k| 1u8 << k).sum::<u8>();
            // Un escalier ne sait pas faire deux quarts en diagonale : le trait est complété.
            let whole = |m: u8| match m {
                0b1001 => 0b1011,
                0b0110 => 0b0111,
                _ => m,
            };
            match (whole(mask(&groove)), whole(mask(&|q| white[q] || line[q]))) {
                (0, 0) | (15, _) => None,
                (0, m) => Some(Mark::White(m)),
                (m, _) => Some(Mark::Kerb(15 - m)),
            }
        })
        .collect()
}

/// Orientation (nord, est, sud, ouest) et forme d'un escalier.
pub type Stair = (usize, usize);

const FACINGS: [&str; 4] = ["north", "east", "south", "west"];
const SHAPES: [&str; 5] = ["straight", "outer_left", "outer_right", "inner_left", "inner_right"];

/// Quarts hauts d'un escalier.
fn high((facing, shape): Stair) -> u8 {
    // Quarts dans le sens horaire depuis le nord-ouest, vers l'ordre de lecture.
    let bit = |k: usize| 1u8 << [0, 1, 3, 2][(facing + k) % 4];
    let (left, right, back_right, back_left) = (bit(0), bit(1), bit(2), bit(3));
    match shape {
        0 => left | right,
        1 => left,
        2 => right,
        3 => left | right | back_left,
        _ => left | right | back_right,
    }
}

/// Escaliers dont la partie haute couvre exactement `mask` : un angle s'écrit de deux façons.
fn writings(mask: u8) -> impl Iterator<Item = Stair> {
    (0..4).flat_map(|f| (0..5).map(move |s| (f, s))).filter(move |&s| high(s) == mask)
}

pub fn state(id: &str, (facing, shape): Stair) -> String {
    format!("{id}[facing={},half=bottom,shape={},waterlogged=false]", FACINGS[facing], SHAPES[shape])
}

/// Quarts hauts d'un état d'escalier.
pub fn high_of(text: &str) -> Option<u8> {
    let id = text.split_once("_stairs[")?.0;
    let id = format!("{id}_stairs");
    (0..4).flat_map(|f| (0..5).map(move |s| (f, s))).find(|&s| state(&id, s) == text).map(high)
}

/// Choisit pour chaque angle l'écriture que le jeu garde quand un bloc voisin change.
pub fn settle(field: &Field, masks: &[Option<u8>], level: &[i32]) -> Vec<Option<Stair>> {
    let mut out: Vec<Option<Stair>> = masks.iter().map(|m| m.and_then(|m| writings(m).next())).collect();
    let side = |i: usize, facing: usize| -> Option<usize> {
        let (x, z) = (i % field.w, i / field.w);
        let j = match facing {
            0 => (z > 0).then(|| i - field.w),
            1 => (x + 1 < field.w).then(|| i + 1),
            2 => (z + 1 < field.l).then(|| i + field.w),
            _ => (x > 0).then(|| i - 1),
        };
        j.filter(|&j| level[j] == level[i])
    };
    // Règle du jeu : l'escalier de derrière fait un angle sortant, celui de devant un angle rentrant.
    let kept = |out: &[Option<Stair>], i: usize| {
        let Some((facing, shape)) = out[i] else { return true };
        let at = |d: usize| side(i, d).and_then(|j| out[j]).map(|s| s.0);
        let turned = |d: Option<usize>| d.filter(|d| (d + facing) % 2 == 1);
        let free = |d: usize| at(d) != Some(facing);
        let left = (facing + 3) % 4;
        let expected = match (turned(at(facing)), turned(at((facing + 2) % 4))) {
            (Some(d), _) if free((d + 2) % 4) => 1 + (d != left) as usize,
            (_, Some(d)) if free(d) => 3 + (d != left) as usize,
            _ => 0,
        };
        expected == shape
    };
    for _ in 0..8 {
        let mut changed = false;
        for i in 0..masks.len() {
            let Some(mask) = masks[i] else { continue };
            let around: Vec<usize> = (0..4).filter_map(|d| side(i, d)).chain([i]).collect();
            let before = out[i];
            let best = writings(mask).max_by_key(|&s| {
                out[i] = Some(s);
                2 * around.iter().filter(|&&j| kept(&out, j)).count() + (before == Some(s)) as usize
            });
            out[i] = best;
            changed |= best != before;
        }
        if !changed {
            break;
        }
    }
    out
}

/// Lignes de dalles au pied des marches d'un chemin : une seule par marche, et seulement si le palier est assez
/// profond pour qu'elle adoucisse la montée. Une liste de blocs par ligne.
pub fn steps(field: &Field, level: &[i32], path: &dyn Fn(usize) -> bool) -> Vec<Vec<usize>> {
    let foot = |i: usize| {
        path(i)
            && neighbours(field, i).any(|j| path(j) && level[j] == level[i] + 1)
            && neighbours(field, i).all(|j| !path(j) || (level[i]..=level[i] + 1).contains(&level[j]))
    };
    let mask: Vec<bool> = (0..level.len()).map(foot).collect();
    // Une ligne en biais se touche par les coins : on la suit en diagonale, à hauteur égale.
    let mut seen = vec![false; mask.len()];
    let mut lines = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut line = vec![start];
        let mut k = 0;
        while k < line.len() {
            let (x, z) = (line[k] % field.w, line[k] / field.w);
            for nz in z.saturating_sub(1)..=(z + 1).min(field.l - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(field.w - 1) {
                    let j = nz * field.w + nx;
                    if mask[j] && !seen[j] && level[j] == level[start] {
                        seen[j] = true;
                        line.push(j);
                    }
                }
            }
            k += 1;
        }
        if line.len() > 1 {
            lines.push(line);
        }
    }
    lines
}

/// Largeur réelle des chemins sans largeur connue, mesurée là où rien ne les cache.
pub fn widths(site: &Site, field: &Field, ways: &mut [Way], hard: &dyn Fn(usize) -> bool) {
    let measure = |way: &Way| -> Vec<f64> {
        let total: f64 = way.points.windows(2).map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1])).sum();
        let step = |s: f64| {
            let (a, b) = (point(way, (s - 1.).max(0.)), point(way, s + 1.));
            let length = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
            let (c, v) = (point(way, s), [-(b[1] - a[1]) / length, (b[0] - a[0]) / length]);
            let run = |sign: f64| {
                let at = |k: i32| std::array::from_fn(|j| (c[j] + sign * v[j] * k as f64 / 2.).floor() as i32);
                (0..12).take_while(|&k| site.cell(field, at(k)).is_some_and(hard)).count() as f64 / 2.
            };
            let (a, b) = (run(1.), run(-1.));
            // Au-delà, c'est une place ou une rue que le chemin traverse.
            (a > 0. && b > 0. && a + b < 7.).then_some((a + b) / 2.)
        };
        (0..total as usize).filter_map(|s| step(s as f64 + 0.5)).collect()
    };
    let middle = |v: &mut Vec<f64>| crate::ground::quantile(v, 0.5);
    let unknown = |w: &Way| matches!(w.role, Role::Path | Role::Track) && !w.area && !w.sized && w.points.len() > 1;
    let found: Vec<Vec<f64>> = ways.iter().map(|w| if unknown(w) { measure(w) } else { vec![] }).collect();
    let paths = ways.iter().zip(&found).filter(|(w, _)| w.role == Role::Path);
    let mut all: Vec<f64> = paths.flat_map(|(_, v)| v).copied().collect();
    let usual = if all.len() >= 30 { middle(&mut all) } else { 1.25 };
    for (way, mut seen) in ways.iter_mut().zip(found).filter(|(w, _)| unknown(w)) {
        way.half = match (way.role, seen.len() >= 5) {
            (Role::Track, true) => middle(&mut seen).clamp(1.3, 2.),
            (Role::Track, false) => way.half,
            (_, true) => middle(&mut seen).clamp(1., 3.),
            _ => usual.clamp(1., 3.),
        };
    }
}

/// Écarte les voies ferrées engazonnées, comme celles de certains tramways.
pub fn keep_tracks(site: &Site, field: &Field, ways: &mut Vec<Way>, classes: &[Role]) {
    ways.retain(|way| {
        if way.role != Role::Track {
            return true;
        }
        let total: f64 = way.points.windows(2).map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1])).sum();
        let at = |k: usize| site.cell(field, point(way, k as f64).map(|v| v.floor() as i32));
        let seen: Vec<Role> = (0..=total as usize).filter_map(at).map(|i| classes[i]).collect();
        let count = |r: Role| seen.iter().filter(|s| **s == r).count();
        2 * count(Role::Lawn) <= seen.len() - count(Role::Shade)
    });
}

/// Sol caché par les arbres : il est dur si ce qui l'entoure l'est, sauf dans une pelouse connue des cartes.
pub fn uncover(site: &Site, field: &Field, classes: &mut [Role], lawns: &[Rings], rails: &[bool]) {
    let n = classes.len();
    let mut green = vec![false; n];
    lawns.iter().flat_map(build::fill).filter_map(|c| site.cell(field, c)).for_each(|i| green[i] = true);
    let seen: Vec<f64> = classes.iter().map(|c| (*c != Role::Shade) as u8 as f64).collect();
    let hard: Vec<f64> = classes.iter().map(|c| matches!(c, Role::Paved | Role::Built) as u8 as f64).collect();
    let (share, support) = field.blur(&hard, &seen, 3.);
    for i in 0..n {
        if classes[i] == Role::Shade && !green[i] && !rails[i] && support[i] > 1. && share[i] > 0.65 {
            classes[i] = Role::Paved;
        }
    }
}

/// Revêtement du trottoir le plus proche.
pub fn paving(site: &Site, field: &Field, ways: &[Way]) -> Vec<Cover> {
    let mut best = vec![(f64::MAX, Cover::Unknown); field.w * field.l];
    for way in ways.iter().filter(|w| w.role == Role::Walk && !w.area && w.cover != Cover::Unknown) {
        for c in way.cells(5.) {
            let Some(i) = site.cell(field, c) else { continue };
            let d = nearest(way, [c[0] as f64 + 0.5, c[1] as f64 + 0.5]).0;
            if d < 5. && d < best[i].0 {
                best[i] = (d, way.cover);
            }
        }
    }
    best.into_iter().map(|b| b.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stairs_cover_every_shape_but_diagonals() {
        let count: Vec<usize> = (0..16).map(|m| writings(m).count()).collect();
        assert_eq!(count, [0, 2, 2, 1, 2, 1, 0, 2, 2, 0, 1, 2, 1, 2, 2, 0]);
        // Dos au nord, angle à gauche : seul le quart nord-ouest est haut.
        assert_eq!((high((0, 1)), high((0, 3)), high((1, 0))), (0b0001, 0b0111, 0b1010));
    }

    #[test]
    fn lines_are_redrawn_clean() {
        // Un pas par décimètre. Ligne pleine cachée trois mètres par une voiture.
        let solid: Vec<bool> = (0..300).map(|i| !(100..130).contains(&i)).collect();
        assert!(regular(&solid, 10.).iter().all(|o| *o));
        // Tirets de 3 m tous les 6,5 m, dont un à moitié effacé.
        let worn: Vec<bool> = (0..400).map(|i| i % 65 < 30 && !(130..145).contains(&i)).collect();
        let clean = regular(&worn, 10.);
        let sizes: Vec<usize> = clean.chunk_by(|a, b| a == b).filter(|r| r[0]).map(|r| r.len()).collect();
        assert!(sizes[1..sizes.len() - 1].iter().all(|s| (29..=31).contains(s)), "{sizes:?}");
        // Tirets serrés dont la photo bouche presque les vides.
        let tight: Vec<bool> = (0..600).map(|i| i % 43 < 37).collect();
        let gaps = regular(&tight, 10.).chunk_by(|a, b| a == b).filter(|r| !r[0]).count();
        assert!((12..=15).contains(&gaps), "{gaps}");
        // Quelques taches sans rythme ne font pas une ligne.
        let spots: Vec<bool> =
            (0..400).map(|i| [20..32, 51..60, 190..215, 233..241].iter().any(|r| r.contains(&i))).collect();
        assert!(regular(&spots, 10.).iter().all(|o| !*o));
        // En biais, chaque rangée porte exactement un demi-bloc.
        let points: Vec<[f64; 2]> = (0..100).map(|i| [0.15 * i as f64, 0.26 * i as f64]).collect();
        let cells = Line { on: vec![true; 100], points }.draw();
        assert!((1..24).all(|z| cells.iter().filter(|c| c[1] == z).count() == 1));
    }

    #[test]
    fn one_line_of_slabs_per_step() {
        // Chemin de 2 blocs de large : un palier, une marche, un palier, puis deux marches collées.
        let field = Field { w: 2, l: 8 };
        let level: Vec<i32> = [0, 0, 0, 1, 1, 2, 3, 3].iter().flat_map(|&h| [h, h]).collect();
        let lines = steps(&field, &level, &|_| true);
        assert_eq!(
            lines,
            [vec![4, 5], vec![]].into_iter().filter(|l| !l.is_empty()).chain([vec![8, 9]]).collect::<Vec<_>>()
        );
    }

    #[test]
    fn corner_keeps_its_shape() {
        // Bordure qui tourne : est, puis angle, puis sud.
        let field = Field { w: 2, l: 2 };
        let masks = [Some(0b1000), Some(0b1100), Some(0b1010), None];
        let stairs = settle(&field, &masks, &[0; 4]);
        assert!(stairs.iter().zip(masks).all(|(s, m)| s.map(high) == m));
        assert_eq!(stairs[0].map(|s| s.1 == 1 || s.1 == 2), Some(true));
    }
}
