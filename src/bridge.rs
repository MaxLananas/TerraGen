//! Ponts, d'après le nuage de points LiDAR HD : tablier, épaisseur, piles, arches, treillis et garde-corps.
//!
//! Une pile n'existe que si ses faces ont été relevées : rien n'est posé à intervalle régulier.
//! Tout se lit dans le repère du pont : `s` le long de l'axe, `t` en travers.

use crate::cloud::{self, Point};
use crate::ign::{self, Bounds};
use crate::job::{self, CancelOnDrop, Task, Token};
use crate::palette::{self, Block, Catalog, Lab};
use crate::projection::from_geo;
use crate::trees::Decor;
use crate::{Result, par};
use std::collections::{HashMap, HashSet};

type Line = Vec<[f64; 2]>;

/// Ce que le relevé et les cartes savent des ponts, en blocs (altitude en mètres).
#[derive(Default)]
struct Survey {
    points: Vec<Point>,
    /// Voies portées.
    lines: Vec<Line>,
    /// Ponts que la carte dit en arc.
    arches: Vec<Line>,
}

pub struct Early {
    survey: Task<Survey>,
    _stop: CancelOnDrop,
}

impl Early {
    pub fn start(b: Bounds) -> Early {
        let stop = CancelOnDrop(Token::child());
        Early { survey: job::apart(stop.0.clone(), move || survey(b)), _stop: stop }
    }
}

/// Ouvrage cherché, en Lambert 93.
struct Target {
    line: Line,
    /// Contour fermé, ou axe.
    area: bool,
    reach: f64,
    low: [f64; 2],
    high: [f64; 2],
}

impl Target {
    fn new(line: &Line, area: bool, reach: f64) -> Target {
        let line: Line = line.iter().map(|p| cloud::lambert(*p)).collect();
        let end = |k: usize, f: fn(f64, f64) -> f64, from: f64| line.iter().map(|p| p[k]).fold(from, f);
        let low = [end(0, f64::min, f64::MAX) - reach, end(1, f64::min, f64::MAX) - reach];
        let high = [end(0, f64::max, f64::MIN) + reach, end(1, f64::max, f64::MIN) + reach];
        Target { line, area, reach, low, high }
    }

    fn near(&self, p: [f64; 2], r: f64) -> bool {
        if (0..2).any(|k| p[k] + r < self.low[k] || p[k] - r > self.high[k]) {
            return false;
        }
        let crosses = |s: &[[f64; 2]]| {
            (s[0][1] <= p[1]) != (s[1][1] <= p[1])
                && p[0] < s[0][0] + (p[1] - s[0][1]) / (s[1][1] - s[0][1]) * (s[1][0] - s[0][0])
        };
        cloud::distance(p, &self.line) < self.reach + r
            || (self.area && self.line.windows(2).filter(|s| crosses(s)).count() % 2 == 1)
    }
}

fn survey(b: Bounds) -> Result<Survey> {
    let layers = ["construction_surfacique", "construction_lineaire", "troncon_de_route", "troncon_de_voie_ferree"];
    let mut found =
        par::each_on(4, 4, &|k| ign::buildings(&format!("BDTOPO_V3:{}", layers[k]), b).map_err(|e| e.to_string()));
    let mut targets = Vec::new();
    let mut lines = Vec::new();
    for (k, layer) in found.iter_mut().enumerate() {
        for f in std::mem::replace(layer, Ok(Vec::new()))? {
            let text = |k: &str| f.props[k].as_str().unwrap_or("");
            let raised = text("position_par_rapport_au_sol").parse::<i32>().is_ok_and(|p| p > 0);
            if (k < 2 && text("nature") != "Pont") || (k >= 2 && !raised) {
                continue;
            }
            let half = f.props["largeur_de_chaussee"].as_f64().unwrap_or(4.) / 2.;
            targets.extend(f.rings.iter().map(|r| Target::new(r, k == 0, if k == 0 { 6. } else { half + 8. })));
            if k > 0 {
                lines.extend(f.rings);
            }
        }
    }
    if targets.is_empty() {
        return Ok(Survey::default());
    }
    let project = |l: &Line| -> Line { l.iter().filter_map(|p| from_geo(p[0], p[1])).collect() };
    let (arches, points) = std::thread::scope(|s| {
        let arches = par::spawn(s, || arched(b));
        let points = cloud::points(b, &|p, r| targets.iter().any(|t| t.near(p, r))).map_err(|e| e.to_string());
        (par::join(arches), points)
    });
    Ok(Survey {
        points: blocks(points?),
        lines: lines.iter().map(project).collect(),
        arches: arches.iter().map(project).collect(),
    })
}

/// Lambert 93 → blocs, par interpolation sur un quadrillage : la projection BTE est trop lente point par point.
fn blocks(points: Vec<Point>) -> Vec<Point> {
    const STEP: f64 = 32.;
    let mut known: HashMap<(i64, i64), Option<[f64; 2]>> = HashMap::new();
    let mut corner = |i: i64, j: i64| {
        *known.entry((i, j)).or_insert_with(|| {
            let [lon, lat] = cloud::geo([i as f64 * STEP, j as f64 * STEP]);
            from_geo(lon, lat)
        })
    };
    let place = |p: Point| {
        let (u, v) = (p.x / STEP, p.y / STEP);
        let (i, j) = (u.floor() as i64, v.floor() as i64);
        let (u, v) = (u - i as f64, v - j as f64);
        let (a, b, c, d) = (corner(i, j)?, corner(i + 1, j)?, corner(i, j + 1)?, corner(i + 1, j + 1)?);
        let mix = |k: usize| (a[k] * (1. - u) + b[k] * u) * (1. - v) + (c[k] * (1. - u) + d[k] * u) * v;
        Some(Point { x: mix(0), y: mix(1), ..p })
    };
    points.into_iter().filter_map(place).collect()
}

/// Ponts en arc d'OpenStreetMap. Un échec ne coûte que les arches que le relevé n'a pas vues.
fn arched(b: Bounds) -> Vec<Line> {
    let query = |b: Bounds| {
        format!(
            "[out:json][timeout:20];way[\"bridge:structure\"=\"arch\"]({:.6},{:.6},{:.6},{:.6});out geom;",
            b.lat0, b.lon0, b.lat1, b.lon1
        )
    };
    let Ok(answer) = ign::openstreetmap_tiles(b, &query) else { return Vec::new() };
    let line = |e: &serde_json::Value| -> Line {
        let points = e["geometry"].as_array().into_iter().flatten();
        points.filter_map(|p| Some([p["lon"].as_f64()?, p["lat"].as_f64()?])).collect()
    };
    answer["elements"].as_array().into_iter().flatten().map(line).collect()
}

/// La zone, vue par les ponts.
pub struct Land<'a> {
    pub x0: i32,
    pub z0: i32,
    pub width: usize,
    pub ground: &'a [f64],
    /// Colonnes d'un bâtiment : ce qui y dépasse n'est pas au pont.
    pub built: &'a [bool],
    /// Colonnes d'eau.
    pub wet: &'a (dyn Fn(usize) -> bool + Sync),
    /// Colonnes à construire.
    pub active: &'a [bool],
    /// Teinte de la photo aérienne.
    pub photo: &'a (dyn Fn(usize) -> Option<Lab> + Sync),
    /// Blocs des rues de la zone.
    pub paving: &'a [&'a Block],
    pub catalog: &'a Catalog,
    pub y_offset: i32,
}

/// Tabliers mesurés : altitude par colonne.
pub struct Decks {
    survey: Survey,
    pub level: Vec<f64>,
    spans: Vec<Vec<usize>>,
}

/// Attend le relevé et y trouve les tabliers.
pub fn decks(early: Early, x0: i32, z0: i32, width: usize, ground: &[f64]) -> Result<Decks> {
    let Early { survey, _stop } = early;
    let survey = job::collect(survey)?;
    let (n, length) = (ground.len(), ground.len() / width);
    let cell = |p: &Point| {
        let (x, z) = (p.x.floor() as i64 - x0 as i64, p.y.floor() as i64 - z0 as i64);
        (x >= 0 && z >= 0 && x < width as i64 && z < length as i64).then(|| z as usize * width + x as usize)
    };
    let mut seen: HashMap<usize, Vec<f64>> = HashMap::new();
    for p in survey.points.iter().filter(|p| p.class == cloud::DECK) {
        cell(p).into_iter().for_each(|i| seen.entry(i).or_default().push(p.z));
    }
    let mut level = vec![f64::NAN; n];
    for (i, mut z) in seen {
        let top = z.iter().copied().fold(f64::MIN, f64::max);
        // Des galeries passent parfois sous le tablier : seul le plus haut étage compte ici.
        z.retain(|z| *z > top - 0.7);
        level[i] = middle(&mut z);
    }
    // Un camion ou un pylône laisse un trou dans le tablier.
    for _ in 0..3 {
        let fill: Vec<(usize, f64)> = (0..n)
            .filter(|&i| level[i].is_nan())
            .filter_map(|i| {
                let mut near: Vec<f64> = ring(i, width, length).map(|j| level[j]).filter(|z| !z.is_nan()).collect();
                (near.len() >= 5).then(|| (i, middle(&mut near)))
            })
            .collect();
        fill.into_iter().for_each(|(i, z)| level[i] = z);
    }
    let mut spans = Vec::new();
    let mut left: HashSet<usize> = (0..n).filter(|&i| !level[i].is_nan()).collect();
    for start in 0..n {
        if !left.remove(&start) {
            continue;
        }
        let mut span = vec![start];
        let mut k = 0;
        while k < span.len() {
            let i = span[k];
            // Une passerelle de service longe parfois le tablier ; deux ponts qui se croisent sont bien plus écartés.
            let next = ring(i, width, length).filter(|&j| (level[j] - level[i]).abs() < 3.);
            let next: Vec<usize> = next.filter(|j| left.remove(j)).collect();
            span.extend(next);
            k += 1;
        }
        let high = span.iter().filter(|&&i| level[i] - ground[i] > 1.5).count();
        if span.len() >= 12 && high * 10 >= span.len() {
            spans.push(span);
        } else {
            span.iter().for_each(|&i| level[i] = f64::NAN);
        }
    }
    Ok(Decks { survey, level, spans })
}

fn middle(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
}

/// Les huit colonnes voisines.
fn ring(i: usize, width: usize, length: usize) -> impl Iterator<Item = usize> {
    let (x, z) = ((i % width) as i64, (i / width) as i64);
    (-1..=1)
        .flat_map(move |dz| (-1..=1).map(move |dx| (x + dx, z + dz)))
        .filter(move |&(a, b)| (a, b) != (x, z) && a >= 0 && b >= 0 && a < width as i64 && b < length as i64)
        .map(move |(a, b)| b as usize * width + a as usize)
}

/// Repère d'un pont : son axe, courbe s'il le faut.
struct Frame {
    axis: Line,
    /// Abscisse de chaque sommet.
    at: Vec<f64>,
}

impl Frame {
    fn new(axis: Line) -> Frame {
        let mut at = vec![0.];
        for p in axis.windows(2) {
            at.push(at[at.len() - 1] + (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]));
        }
        Frame { axis, at }
    }

    /// Position en long et en travers ; les bouts se prolongent tout droit.
    fn locate(&self, p: [f64; 2]) -> (f64, f64) {
        let last = self.axis.len() - 2;
        let mut best = (f64::MAX, 0., 0.);
        for (k, w) in self.axis.windows(2).enumerate() {
            let length = (self.at[k + 1] - self.at[k]).max(1e-6);
            let d = [(w[1][0] - w[0][0]) / length, (w[1][1] - w[0][1]) / length];
            let e = [p[0] - w[0][0], p[1] - w[0][1]];
            let along = e[0] * d[0] + e[1] * d[1];
            let (lo, hi) = (if k == 0 { f64::MIN } else { 0. }, if k == last { f64::MAX } else { length });
            let kept = along.clamp(lo, hi);
            let side = d[0] * e[1] - d[1] * e[0];
            let gap = side.hypot(along - kept);
            if gap < best.0 {
                best = (gap, self.at[k] + kept, side);
            }
        }
        (best.1, best.2)
    }

    /// Axe d'une bande de colonnes : départ dans le sens des voies, puis milieu de chaque tranche.
    fn of(cells: &[[f64; 2]], lines: &[Line]) -> Option<Frame> {
        let taken: HashSet<[i32; 2]> = cells.iter().map(|c| c.map(|v| v.floor() as i32)).collect();
        // Moyenne des directions, sans tenir compte du sens : angles doublés.
        let mut sum = [0., 0.];
        for w in lines.iter().flat_map(|l| l.windows(2)) {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let length = d[0].hypot(d[1]);
            let steps = length.ceil().max(1.) as usize;
            let inside = (0..steps)
                .filter(|k| {
                    let t = (*k as f64 + 0.5) / steps as f64;
                    taken.contains(&[0, 1].map(|a| (w[0][a] + d[a] * t).floor() as i32))
                })
                .count() as f64;
            let angle = 2. * d[1].atan2(d[0]);
            sum = [sum[0] + inside * angle.cos(), sum[1] + inside * angle.sin()];
        }
        let n = cells.len() as f64;
        let mean = [0, 1].map(|k| cells.iter().map(|c| c[k]).sum::<f64>() / n);
        if sum[0].hypot(sum[1]) < 3. {
            for c in cells {
                let d = [c[0] - mean[0], c[1] - mean[1]];
                sum = [sum[0] + d[0] * d[0] - d[1] * d[1], sum[1] + 2. * d[0] * d[1]];
            }
        }
        let angle = sum[1].atan2(sum[0]) / 2.;
        let d = [angle.cos(), angle.sin()];
        let mut frame = Frame::new(vec![mean, [mean[0] + d[0], mean[1] + d[1]]]);
        for _ in 0..2 {
            let places: Vec<(f64, f64)> = cells.iter().map(|c| frame.locate(*c)).collect();
            let (lo, hi) = places.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
            let count = ((hi - lo) / 8.).round().max(1.) as usize;
            let step = (hi - lo).max(1.) / count as f64;
            let mut slices = vec![(f64::MAX, f64::MIN, 0.); count];
            for &(s, t) in &places {
                let k = (((s - lo) / step) as usize).min(count - 1);
                slices[k] = (slices[k].0.min(t), slices[k].1.max(t), slices[k].2 + 1.);
            }
            // Trop court pour courber : l'axe reste droit, au milieu.
            let mids: Vec<(f64, f64)> = slices
                .iter()
                .enumerate()
                .filter(|(_, s)| s.2 > 0.)
                .map(|(k, s)| (lo + (k as f64 + 0.5) * step, (s.0 + s.1) / 2.))
                .collect();
            if mids.len() < 5 {
                let t = mids.iter().map(|m| m.1).sum::<f64>() / mids.len().max(1) as f64;
                frame = Frame::new([lo, hi.max(lo + 1.)].map(|s| frame.point(s, t)).to_vec());
                break;
            }
            let smooth = |k: usize| {
                let near = &mids[k.saturating_sub(2)..(k + 3).min(mids.len())];
                let m = near.len() as f64;
                (near.iter().map(|p| p.0).sum::<f64>() / m, near.iter().map(|p| p.1).sum::<f64>() / m)
            };
            let axis = (0..mids.len()).map(smooth).map(|(s, t)| frame.point(s, t)).collect();
            frame = Frame::new(axis);
        }
        Some(frame).filter(|f| f.axis.len() >= 2 && f.at.iter().all(|v| v.is_finite()))
    }

    fn point(&self, s: f64, t: f64) -> [f64; 2] {
        let k = self.at.partition_point(|a| *a <= s).clamp(1, self.at.len() - 1) - 1;
        let length = (self.at[k + 1] - self.at[k]).max(1e-6);
        let d = [0, 1].map(|a| (self.axis[k + 1][a] - self.axis[k][a]) / length);
        let u = s - self.at[k];
        [self.axis[k][0] + d[0] * u - d[1] * t, self.axis[k][1] + d[1] * u + d[0] * t]
    }
}

/// Élévation d'un pont : une case par bloc, `s` en largeur, altitude en hauteur.
#[derive(Clone)]
struct Face {
    w: usize,
    h: usize,
    on: Vec<bool>,
}

impl Face {
    fn new(w: usize, h: usize) -> Face {
        Face { w, h, on: vec![false; w * h] }
    }

    fn get(&self, s: i64, y: i64) -> bool {
        s >= 0 && y >= 0 && s < self.w as i64 && y < self.h as i64 && self.on[y as usize * self.w + s as usize]
    }

    fn set(&mut self, s: i64, y: i64) {
        if s >= 0 && y >= 0 && s < self.w as i64 && y < self.h as i64 {
            self.on[y as usize * self.w + s as usize] = true;
        }
    }

    fn map(&self, f: impl Fn(i64, i64) -> bool) -> Face {
        let on = (0..self.w * self.h).map(|i| f((i % self.w) as i64, (i / self.w) as i64)).collect();
        Face { on, ..*self }
    }

    /// Cases pleines autour d'une case, sur un carré de côté `2 r + 1`.
    fn around(&self, s: i64, y: i64, r: i64) -> usize {
        (-r..=r).map(|dy| (-r..=r).filter(|ds| self.get(s + ds, y + dy)).count()).sum()
    }

    /// Vides enfermés de toutes parts, rapportés au plein : un treillis en est fait.
    fn holes(&self) -> f64 {
        let mut open = Face::new(self.w + 2, self.h + 2);
        let mut stack = vec![(0, 0)];
        open.set(0, 0);
        while let Some((s, y)) = stack.pop() {
            for (a, b) in [(s + 1, y), (s - 1, y), (s, y + 1), (s, y - 1)] {
                let inside = a >= 0 && b >= 0 && a < open.w as i64 && b < open.h as i64;
                if inside && !open.get(a, b) && !self.get(a - 1, b - 1) {
                    open.set(a, b);
                    stack.push((a, b));
                }
            }
        }
        let full = self.on.iter().filter(|v| **v).count();
        let free = open.on.iter().filter(|v| **v).count();
        (open.on.len() - free - full) as f64 / full.max(1) as f64
    }

    /// Maçonnerie : les trous du semis de points se bouchent, les barres d'un treillis restent des barres.
    fn solid(&self) -> Face {
        let wide = self.map(|s, y| self.around(s, y, 1) > 0);
        let closed = self.map(|s, y| self.get(s, y) || wide.around(s, y, 1) == 9);
        let dense = self.map(|s, y| closed.get(s, y) && self.around(s, y, 2) * 100 >= 25 * 55);
        let core = dense.map(|s, y| dense.around(s, y, 1) >= 6);
        closed.map(|s, y| closed.get(s, y) && core.around(s, y, 1) > 0)
    }
}

/// Amas de blocs, à deux blocs près. Toujours dans le même ordre.
fn clusters(mut left: HashSet<(i32, i32, i32)>) -> Vec<Vec<(i32, i32, i32)>> {
    let mut order: Vec<(i32, i32, i32)> = left.iter().copied().collect();
    order.sort_unstable();
    let mut out = Vec::new();
    for start in order {
        if !left.remove(&start) {
            continue;
        }
        let mut group = vec![start];
        let mut k = 0;
        while k < group.len() {
            let (x, z, y) = group[k];
            for d in 0..125 {
                let v = (x + d % 5 - 2, z + d / 5 % 5 - 2, y + d / 25 - 2);
                if left.remove(&v) {
                    group.push(v);
                }
            }
            k += 1;
        }
        out.push(group);
    }
    out
}

/// Suites de `true`, trous de `gap` au plus compris.
fn runs(on: &[bool], gap: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for s in (0..on.len()).filter(|&s| on[s]) {
        match out.last_mut() {
            Some(r) if s <= r.1 + gap => r.1 = s + 1,
            _ => out.push((s, s + 1)),
        }
    }
    out
}

/// Vis-à-vis des deux rives : milieu et décalage, quand chacun est le plus proche de l'autre.
fn facing(a: &[f64], b: &[f64], most: f64) -> Vec<(f64, f64)> {
    let nearest = |v: f64, l: &[f64]| l.iter().copied().min_by(|x, y| (x - v).abs().total_cmp(&(y - v).abs()));
    let pair = |&x: &f64| {
        let y = nearest(x, b)?;
        (nearest(y, a) == Some(x) && (y - x).abs() <= most).then_some(((x + y) / 2., y - x))
    };
    a.iter().filter_map(pair).collect()
}

/// Valeur en `s` d'une ligne brisée, constante au-delà de ses bouts.
fn between(line: &[(f64, f64)], s: f64) -> f64 {
    let next = line.partition_point(|p| p.0 < s);
    match (next.checked_sub(1).map(|k| line[k]), line.get(next)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (s - a.0) / (b.0 - a.0),
        (Some(a), None) => a.1,
        (None, b) => b.map_or(0., |b| b.1),
    }
}

/// Dessine les ponts. Chaque bloc est rangé par couche, puis par colonne.
///
/// Rend aussi le nombre de longs ponts dont le relevé ne montre aucun appui.
pub fn raise(decks: &Decks, land: &Land) -> (Decor, usize) {
    let built = par::map(decks.spans.len(), &|k| span(decks, &decks.spans[k], land));
    let mut decor = Decor::default();
    let mut states: HashMap<String, u16> = HashMap::new();
    let mut taken: HashMap<(i32, usize), u16> = HashMap::new();
    let mut unseen = 0;
    for (blocks, held) in built {
        unseen += (!held && !blocks.is_empty()) as usize;
        decor.count += !blocks.is_empty() as usize;
        for ((y, i), state) in blocks {
            if !land.active[i] {
                continue;
            }
            let id = *states.entry(state).or_insert_with_key(|s| {
                decor.states.push(s.clone());
                decor.states.len() as u16 - 1
            });
            taken.insert((y + land.y_offset, i), id);
        }
    }
    decor.blocks = taken.into_iter().map(|((y, i), id)| (y, i, id)).collect();
    decor.blocks.sort_unstable();
    (decor, unseen)
}

fn span(decks: &Decks, cells: &[usize], land: &Land) -> (HashMap<(i32, usize), String>, bool) {
    let mut out = HashMap::new();
    let (width, length) = (land.width, land.ground.len() / land.width);
    let center = |i: usize| [(i % width) as f64 + 0.5 + land.x0 as f64, (i / width) as f64 + 0.5 + land.z0 as f64];
    let column = |p: [f64; 2]| {
        let (x, z) = (p[0].floor() as i64 - land.x0 as i64, p[1].floor() as i64 - land.z0 as i64);
        (x >= 0 && z >= 0 && x < width as i64 && z < length as i64).then(|| z as usize * width + x as usize)
    };
    let centers: Vec<[f64; 2]> = cells.iter().map(|&i| center(i)).collect();
    let Some(frame) = Frame::of(&centers, &decks.survey.lines) else { return (out, true) };
    let places: Vec<(f64, f64)> = centers.iter().map(|c| frame.locate(*c)).collect();
    let (from, to) = places.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
    // Les culées dépassent un peu du tablier.
    // Une tranche par bloc : la première est centrée sur la première colonne.
    let from = from - 4.5;
    let w = (to - from).ceil() as usize + 5;
    let slot = |s: f64| ((s - from).floor().max(0.) as usize).min(w - 1);

    // Bords et altitude du tablier, lissés le long de l'axe.
    let mut slices: Vec<Vec<(f64, f64)>> = vec![Vec::new(); w];
    for (&(s, t), &i) in places.iter().zip(cells) {
        slices[slot(s)].push((t, decks.level[i]));
    }
    let along = |k: usize, r: usize, read: &dyn Fn(&[(f64, f64)]) -> f64| -> f64 {
        let near = |r: usize| {
            let slices = &slices[k.saturating_sub(r)..(k + r + 1).min(w)];
            middle(&mut slices.iter().filter(|s| !s.is_empty()).map(|s| read(s)).collect::<Vec<_>>())
        };
        Some(near(r)).filter(|v| v.is_finite()).unwrap_or_else(|| near(8))
    };
    let least = |s: &[(f64, f64)]| s.iter().map(|p| p.0).fold(f64::MAX, f64::min) - 0.5;
    let most = |s: &[(f64, f64)]| s.iter().map(|p| p.0).fold(f64::MIN, f64::max) + 0.5;
    let height = |s: &[(f64, f64)]| middle(&mut s.iter().map(|p| p.1).collect::<Vec<_>>());
    let edges: Vec<[f64; 2]> = (0..w).map(|k| [along(k, 2, &least), along(k, 2, &most)]).collect();
    let deck: Vec<f64> = (0..w).map(|k| along(k, 3, &height)).collect();
    if deck.iter().chain(edges.iter().flatten()).any(|v| !v.is_finite()) {
        return (out, true);
    }
    let broad = middle(&mut edges.iter().map(|e| e[1] - e[0]).collect::<Vec<_>>());
    // Sol sous le pont, par tranche : le plus bas en travers.
    let mut soil = vec![f64::MAX; w];
    for (&(s, _), &i) in places.iter().zip(cells) {
        soil[slot(s)] = soil[slot(s)].min(land.ground[i]);
    }
    for k in 0..w {
        if soil[k] == f64::MAX {
            let near = &soil[k.saturating_sub(5)..(k + 6).min(w)];
            soil[k] = near.iter().copied().filter(|v| *v < f64::MAX).fold(deck[k], f64::min);
        }
    }
    // Le modèle de terrain prend parfois un arc pour du sol : aucune pente ne monte aussi vite.
    for k in 1..w {
        soil[k] = soil[k].min(soil[k - 1] + 2.);
    }
    for k in (1..w).rev() {
        soil[k - 1] = soil[k - 1].min(soil[k] + 2.);
    }
    let y0 = soil.iter().copied().fold(f64::MAX, f64::min).floor() as i64 - 1;
    let h = (deck.iter().copied().fold(f64::MIN, f64::max).floor() as i64 - y0 + 2).max(3) as usize;

    // Points de l'ouvrage, sous le tablier puis au-dessus.
    let mut below: Vec<(f64, f64, f64, usize)> = Vec::new();
    let mut above: Vec<(f64, f64, f64, usize, u8)> = Vec::new();
    let density = decks.survey.points.iter().filter(|p| p.class == cloud::DECK).count() as f64
        / decks.spans.iter().map(Vec::len).sum::<usize>().max(1) as f64;
    for p in decks.survey.points.iter().filter(|p| matches!(p.class, 1 | 2 | 6 | 17 | 64 | 65 | 67)) {
        let Some(i) = column([p.x, p.y]) else { continue };
        let (s, t) = frame.locate([p.x, p.y]);
        if s < from || s >= from + w as f64 {
            continue;
        }
        let k = slot(s);
        let out = (edges[k][0] - t).max(t - edges[k][1]);
        let over = p.z - if decks.level[i].is_nan() { deck[k] } else { decks.level[i] };
        if over < -0.6 && p.z > land.ground[i] + 1.2 && out < 12. && !land.built[i] {
            below.push((s, t, p.z, i));
        } else if over > 0.45 && (out < 1.2 || over > 2.5 && out < 6.) && !matches!(p.class, 2 | 65) {
            above.push((s, t, over, i, p.class));
        }
    }

    let arch = {
        let inside: HashSet<usize> = cells.iter().copied().collect();
        let over = |l: &Line| {
            l.windows(2).any(|p| {
                (0..=20).any(|k| {
                    let t = k as f64 / 20.;
                    column([0, 1].map(|a| p[0][a] + (p[1][a] - p[0][a]) * t)).is_some_and(|i| inside.contains(&i))
                })
            })
        };
        decks.survey.arches.iter().any(over)
    };

    // Ce qui flotte à côté du pont (bateau, arbre mal classé) n'en fait pas partie.
    let mut voxels: HashMap<(i32, i32, i32), usize> = HashMap::new();
    let key = |i: usize, z: f64| ((i % width) as i32, (i / width) as i32, z.floor() as i32);
    for p in &below {
        *voxels.entry(key(p.3, p.2)).or_default() += 1;
    }
    let mut own: HashSet<(i32, i32, i32)> = HashSet::new();
    let mut touching: HashSet<(i32, i32, i32)> = HashSet::new();
    for group in clusters(voxels.keys().copied().collect()) {
        let under = |v: &(i32, i32, i32)| {
            let i = v.1 as usize * width + v.0 as usize;
            let (s, t) = frame.locate(center(i));
            let e = edges[slot(s)];
            (t > e[0] - 1.5 && t < e[1] + 1.5, deck[slot(s)] - v.2 as f64)
        };
        let aside = |v: &(i32, i32, i32)| {
            let (s, t) = frame.locate(center(v.1 as usize * width + v.0 as usize));
            (edges[slot(s)][0] - t).max(t - edges[slot(s)][1])
        };
        let held = group.iter().map(under).filter(|u| u.0).count();
        let touch = group.iter().map(aside).fold(f64::MAX, f64::min) < 2.2;
        // Un bec de pile dépasse du pont, mais il en part, reste étroit et monte plus haut qu'un bateau.
        let beak = arch && touch && {
            let spots: Vec<(f64, f64)> = group
                .iter()
                .map(|v| {
                    let (s, _) = frame.locate(center(v.1 as usize * width + v.0 as usize));
                    (s, v.2 as f64 - soil[slot(s)])
                })
                .collect();
            let (lo, hi) = spots.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
            hi - lo <= 9. && spots.iter().any(|p| p.1 >= 5.)
        };
        if group.len() >= 6 && (held * 4 >= group.len() || beak) {
            if touch {
                touching.extend(group.iter().copied());
            }
            own.extend(group);
        }
    }
    below.retain(|p| own.contains(&key(p.3, p.2)));
    // Sur la terre ferme, rien de plus bas qu'un camion ne compte sans un fût qui le dépasse, sous le tablier.
    let wet: Vec<bool> = {
        let mut wet = vec![false; w];
        places.iter().zip(cells).filter(|(_, i)| (land.wet)(**i)).for_each(|(p, _)| wet[slot(p.0)] = true);
        wet
    };
    const TRUCK: f64 = 4.9;
    let mut shaft = [vec![false; w], vec![false; w]];
    let side_of = |s: f64, t: f64| (t > (edges[slot(s)][0] + edges[slot(s)][1]) / 2.) as usize;
    for p in below.iter().filter(|p| p.2 > soil[slot(p.0)] + TRUCK && p.2 < deck[slot(p.0)] - 2.) {
        shaft[side_of(p.0, p.1)][slot(p.0)] = true;
    }
    below.retain(|p| {
        let k = slot(p.0);
        let near = k.saturating_sub(2)..(k + 3).min(w);
        p.2 > land.ground[p.3] + TRUCK
            || wet[near.clone()].contains(&true)
            || shaft[side_of(p.0, p.1)][near].contains(&true)
    });

    // Loin de la rive, une pile qui s'évase ou un bec se voit des deux côtés ; un camion, d'un seul.
    let mut far = [vec![0f64; w], vec![0f64; w]];
    for p in &below {
        let k = slot(p.0);
        let side = (p.1 > (edges[k][0] + edges[k][1]) / 2.) as usize;
        let out = (edges[k][0] - p.1).max(p.1 - edges[k][1]);
        far[side][k] = far[side][k].max(out);
    }
    let paired = |p: &(f64, f64, f64, usize)| {
        let (s, t) = (p.0, p.1);
        let k = slot(s);
        let side = (t > (edges[k][0] + edges[k][1]) / 2.) as usize;
        let out = (edges[k][0] - t).max(t - edges[k][1]);
        out <= 1.2
            // Le pied d'une pile n'est pas dans l'eau, mais il y touche ; un bateau, lui, ne touche pas le pont.
            || (arch
                && wet[k.saturating_sub(4)..(k + 5).min(w)].contains(&true)
                && touching.contains(&key(p.3, p.2)))
            || far[1 - side][k.saturating_sub(4)..(k + 5).min(w)].iter().any(|o| *o >= out - 1.5)
    };
    below.retain(paired);
    own = below.iter().map(|p| key(p.3, p.2)).collect();

    // Élévation de chaque côté.
    let mut sides = [Face::new(w, h), Face::new(w, h)];
    let mut reach = [vec![(0., 0.); w * h], vec![(0., 0.); w * h]];
    // Sous un tablier en encorbellement, les piles sont en retrait : on ne les cherche là que si rien ne tient la rive.
    let inner = (broad / 2. - 2.).max(0.);
    let far = |s: f64, t: f64| (t - (edges[slot(s)][0] + edges[slot(s)][1]) / 2.).abs();
    let mut held = [vec![false; w], vec![false; w]];
    let sure = |s: f64, z: f64| {
        let k = slot(s);
        wet[k] || z > soil[k] + TRUCK || deck[k] - soil[k] < TRUCK + 3.
    };
    for p in below.iter().filter(|p| far(p.0, p.1) >= inner && p.2 < deck[slot(p.0)] - 3. && sure(p.0, p.2)) {
        held[side_of(p.0, p.1)][slot(p.0)] = true;
    }
    for &(s, t, z, _) in &below {
        let (k, side) = (slot(s), side_of(s, t));
        let y = z.floor() as i64 - y0;
        let set_back = far(s, t) < inner;
        if y < 0 || y as usize >= h || (set_back && held[side][k.saturating_sub(3)..(k + 4).min(w)].contains(&true)) {
            continue;
        }
        sides[side].set(k as i64, y);
        let r: &mut (f64, f64) = &mut reach[side][y as usize * w + k];
        *r = (r.0 + t, r.1 + 1.);
    }
    let solid = [sides[0].solid(), sides[1].solid()];
    // Un pont en biais a ses piles décalées d'un bord à l'autre.
    let most_skew = broad.min(40.) as i64;
    let score = |d: i64| {
        let hits = (0..w * h).filter(|&i| sides[0].on[i] && sides[1].get((i % w) as i64 + d, (i / w) as i64)).count();
        hits as f64 * (1. - 0.2 * d.abs() as f64 / (most_skew + 1) as f64)
    };
    let skew = (-most_skew..=most_skew).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(0);
    let skew = if score(skew) > 1.3 * score(0) + 25. { skew } else { 0 };
    // Tout se ramène au milieu du pont.
    let mut shift = vec![[skew.div_euclid(2), skew - skew.div_euclid(2)]; w];
    // Un vieux pont a parfois un biais propre à chaque pile : il se lit d'un bec à celui d'en face.
    if arch && skew == 0 {
        let beaks = [0, 1].map(|side: usize| {
            let on = |s: usize| {
                let water = wet[s.saturating_sub(4)..(s + 5).min(w)].contains(&true);
                let top = deck[s].floor() as i64 - y0 - 2;
                water && (0..top).filter(|&y| sides[side].get(s as i64, y)).count() >= 2
            };
            let found = runs(&(0..w).map(on).collect::<Vec<_>>(), 2);
            let found = found.into_iter().filter(|r| (2..=16).contains(&(r.1 - r.0)));
            found.map(|r| (r.0 + r.1) as f64 / 2.).collect::<Vec<f64>>()
        });
        let pairs = facing(&beaks[0], &beaks[1], broad / 2.);
        if pairs.len() >= 2 && pairs.iter().any(|p| p.1.abs() >= 2.) {
            for (s, shift) in shift.iter_mut().enumerate() {
                let lean = between(&pairs, s as f64 + 0.5).round() as i64;
                *shift = [lean.div_euclid(2), lean - lean.div_euclid(2)];
            }
        }
    }
    let moved = |side: usize, s: i64| {
        let by = shift[s.clamp(0, w as i64 - 1) as usize];
        if side == 0 { s - by[0] } else { s + by[1] }
    };
    let see = |f: &[Face; 2], side: usize, s: i64, y: i64| f[side].get(moved(side, s), y);
    // Une face est plane ; un arbre, non.
    let flat = |side: usize, s: i64, y: i64| {
        let s = moved(side, s);
        let near = (-2..=2).flat_map(|dy| (-2..=2).map(move |ds| (s + ds, y + dy)));
        let near = near.filter(|&(s, y)| s >= 0 && y >= 0 && s < w as i64 && y < h as i64);
        let read = near.map(|(s, y)| reach[side][y as usize * w + s as usize]).filter(|r| r.1 > 0.);
        let mut read: Vec<f64> = read.map(|r| r.0 / r.1).collect();
        read.sort_by(f64::total_cmp);
        read.len() >= 6 && read[read.len() * 9 / 10] - read[read.len() / 10] < 1.2
    };
    // Plein d'un bord à l'autre : vu des deux côtés, ou d'un seul si c'est bien une face.
    let mut core = solid[0].map(|s, y| {
        let (a, b) = (see(&solid, 0, s, y), see(&solid, 1, s, y));
        (a && b) || (a && flat(0, s, y)) || (b && flat(1, s, y))
    });

    // Les deux faces ensemble ; un bouchon d'une case pour les manques du semis.
    let both = core.map(|s, y| see(&sides, 0, s, y) || see(&sides, 1, s, y));
    let lattice = {
        let wide = both.map(|s, y| both.around(s, y, 1) > 0);
        both.map(|s, y| both.get(s, y) || wide.around(s, y, 1) == 9).holes() > 0.12
    };
    if lattice {
        // Rien n'est plein, sauf les socles de pierre.
        core = core.map(|s, y| core.get(s, y) && both.around(s, y, 2) >= 21);
    }
    // Rive du tablier et reins des voûtes : jusqu'où descend la suite de points sous le bord.
    let skirt: Vec<Option<i64>> = (0..w)
        .map(|k| {
            let top = deck[k].floor() as i64 - y0;
            let mut low = None;
            let mut y = top - 1;
            while y >= 0 && low.unwrap_or(top) - y <= 3 {
                if both.get(k as i64, y) {
                    low = Some(y);
                }
                y -= 1;
            }
            // Un seul côté descend plus bas que l'autre : c'est autre chose que le pont.
            let deep = |side: usize| (0..top).find(|&y| (-1..=1).any(|d| see(&sides, side, k as i64 + d, y)));
            match (low, deep(0), deep(1)) {
                (Some(low), Some(a), Some(b)) => Some(low.max(a.max(b) - 1)).filter(|v| *v < top),
                (low, ..) => low,
            }
        })
        .collect();
    let thick = {
        let top = |k: usize| deck[k].floor() as i64 - y0;
        let mut depth: Vec<f64> = (0..w).filter_map(|k| Some((top(k) - skirt[k]?) as f64)).collect();
        depth.sort_by(f64::total_cmp);
        // À la clé d'une voûte, il ne reste que l'épaisseur du tablier.
        if depth.len() * 4 >= w && !lattice { depth[depth.len() / 5].min(6.) as i64 } else { 0 }
    };
    let under = |k: usize| deck[k].floor() as i64 - y0 - thick - 1;
    let floor = |k: usize| soil[k].floor() as i64 - y0;

    // Piles dont on ne voit que des morceaux, sous les deux rives.
    let foot = |side: usize| -> Vec<bool> {
        (0..w as i64)
            .map(|s| {
                let (a, b) = (floor(s as usize) + 1, under(s as usize) - 2);
                // Quelques points perdus sous un pont haut ne prouvent rien, ni une galerie, ni ce qui pend du tablier :
                // la suite de points doit partir du bas, sans grand trou.
                let Some(low) = (a..b).find(|&y| see(&sides, side, s, y)) else { return false };
                let (mut high, mut seen) = (low, 0);
                for y in low..b {
                    if y - high > 3 {
                        break;
                    }
                    if see(&sides, side, s, y) {
                        (high, seen) = (y, seen + 1);
                    }
                }
                low - a <= 5.max((b - a) / 4) && 7 * seen >= b - a && 5 * (high - low + 1) >= b - a - 5
            })
            .collect()
    };
    let feet = [foot(0), foot(1)].map(|f| runs(&f, 2));
    let sized = |r: &&(usize, usize)| (2..=16).contains(&(r.1 - r.0));
    let mut piers: Vec<(usize, usize)> = Vec::new();
    for a in feet[0].iter().filter(sized) {
        for b in feet[1].iter().filter(sized) {
            let (lo, hi) = (a.0.max(b.0), a.1.min(b.1));
            if hi > lo && 2 * (hi - lo) >= (a.1 - a.0).min(b.1 - b.0) {
                // Très inégales, la plus large a pris autre chose avec la pile.
                let (la, lb) = (a.1 - a.0, b.1 - b.0);
                piers.push(match (2 * la >= 3 * lb, 2 * lb >= 3 * la) {
                    (true, _) => *b,
                    (_, true) => *a,
                    _ => ((a.0 + b.0) / 2, (a.1 + b.1).div_ceil(2)),
                });
            }
        }
    }
    // D'un seul côté, ce peut être un bateau ou un poteau : il faut un pont en arc, et plus haut qu'un bateau.
    for side in 0..2 {
        for r in feet[side].iter().filter(sized).filter(|_| arch) {
            let tall = (0..h as i64).filter(|&y| (r.0..r.1).any(|s| see(&sides, side, s as i64, y))).count();
            let base = (r.0..r.1).map(floor).min().unwrap_or(0);
            let top = (0..h as i64).rev().find(|&y| (r.0..r.1).any(|s| see(&sides, side, s as i64, y))).unwrap_or(0);
            if tall >= 4 && top - base >= 5 && piers.iter().all(|p| p.1 + 3 < r.0 || r.1 + 3 < p.0) {
                piers.push(*r);
            }
        }
    }
    // Face extérieure d'une pile : la bande la plus écartée parmi les plus denses. Un massif de fondation déborde,
    // mais renvoie peu de points.
    let outer = |side: usize, r: (usize, usize)| -> Option<f64> {
        let k = ((r.0 + r.1) / 2) as i64;
        let move_by = moved(side, k) - k;
        let on = |s: f64| (r.0 as i64 + move_by..r.1 as i64 + move_by).contains(&(slot(s) as i64));
        let seen = below.iter().filter(|p| on(p.0) && side_of(p.0, p.1) == side && sure(p.0, p.2));
        let mut t: Vec<f64> = seen.filter(|p| p.2 < deck[slot(p.0)] - 2.).map(|p| p.1).collect();
        t.sort_by(f64::total_cmp);
        if t.len() < 6 {
            return None;
        }
        let band = |c: f64| t.partition_point(|v| *v <= c + 1.3) - t.partition_point(|v| *v < c - 1.3);
        let most = t.iter().map(|c| band(*c)).max()?;
        let dense = |c: &&f64| 10 * band(**c) >= 8 * most;
        if side == 0 { t.iter().find(dense) } else { t.iter().rev().find(dense) }.copied()
    };
    // Haut fût étroit et plan, vu d'un seul côté : un arbre n'a pas de face, un engin ne monte pas si haut.
    for side in 0..2 {
        let seen = |s: usize| {
            let (a, b) = (floor(s) + 1, under(s));
            (a..b).filter(|&y| see(&sides, side, s as i64, y)).collect::<Vec<i64>>()
        };
        let tall: Vec<bool> = (0..w).map(|s| seen(s).len() >= 3).collect();
        for r in runs(&tall, 2).into_iter().filter(|r| r.1 - r.0 <= 9 && !lattice) {
            let rows: HashSet<i64> = (r.0..r.1).flat_map(seen).collect();
            let (Some(&low), Some(&high)) = (rows.iter().min(), rows.iter().max()) else { continue };
            let base = (r.0..r.1).map(floor).min().unwrap_or(0);
            // La face du bout renvoie bien plus de points que le feuillage n'en renvoie à une même distance.
            let Some(face) = outer(side, r) else { continue };
            let on = |s: f64| (r.0..r.1).contains(&slot(s));
            let of = below.iter().filter(|p| on(p.0) && side_of(p.0, p.1) == side && sure(p.0, p.2));
            let (near, all) = of.fold((0, 0), |(near, all), p| (near + ((p.1 - face).abs() < 1.3) as usize, all + 1));
            let upright = high - low >= 7 && 2 * (high - low) >= 3 * (r.1 - r.0) as i64;
            let whole = rows.len() as i64 * 10 >= 8 * (high - low) && low - base <= 6;
            let new = piers.iter().all(|p| p.1 + 3 < r.0 || r.1 + 3 < p.0);
            if upright && whole && new && 10 * near >= 3 * all && high - base >= 9 {
                piers.push(r);
            }
        }
    }
    let measured = core.clone();
    // Une pile dont on voit le fût n'a pas besoin de ses becs pour être tracée.
    let shaft = |s: usize| {
        let (a, b) = (floor(s), under(s));
        let seen = (a + 1..b).filter(|&y| measured.get(s as i64, y)).count() as i64;
        b - a > 8 && 4 * seen > 3 * (b - a)
    };
    piers.retain(|r| !lattice && 2 * (r.0..r.1).filter(|&s| shaft(s)).count() < r.1 - r.0);
    // Les piles d'un même pont se ressemblent : à un bloc ou deux près, c'est le semis de points qui varie.
    if piers.len() >= 4 {
        let usual = middle(&mut piers.iter().map(|r| (r.1 - r.0) as f64).collect::<Vec<_>>());
        for r in piers.iter_mut().filter(|r| ((r.1 - r.0) as f64 - usual).abs() <= 2.) {
            let start = (r.0 + r.1) as f64 / 2. - usual / 2.;
            *r = (start.round().max(0.) as usize, ((start + usual).round() as usize).min(w));
        }
    }
    for &(a, b) in &piers {
        for s in a..b {
            (floor(s) - 6..=under(s)).for_each(|y| core.set(s as i64, y));
        }
    }
    if !lattice {
        for (s, low) in skirt.iter().enumerate() {
            low.iter().for_each(|low| (*low..=under(s)).for_each(|y| core.set(s as i64, y)));
        }
    }
    // Ce qui touche presque le tablier ou le sol y arrive vraiment.
    for s in 0..w {
        let column: Vec<i64> = (0..h as i64).filter(|&y| measured.get(s as i64, y)).collect();
        let (Some(&low), Some(&high)) = (column.first(), column.last()) else { continue };
        if under(s) - high <= 4 && !lattice {
            (high..=under(s)).for_each(|y| core.set(s as i64, y));
        }
        if low - floor(s) <= 4 && !lattice {
            (floor(s) - 6..=low).for_each(|y| core.set(s as i64, y));
            // Le haut d'un fût est à l'ombre du tablier : l'avion n'en voit que le bas, mais il porte le pont.
            if 5 * (high - floor(s)) >= 2 * (under(s) - floor(s)) && column.len() as i64 * 2 > high - low {
                (high..=under(s)).for_each(|y| core.set(s as i64, y));
            }
        }
    }
    // Voûtes que l'avion n'a pas vues : la carte dit « en arc », les piles sont mesurées.
    if arch && piers.len() >= 2 {
        piers.sort_unstable();
        let top = |r: (usize, usize)| {
            let seen =
                |s: usize| (0..under(s)).rev().find(|&y| see(&sides, 0, s as i64, y) || see(&sides, 1, s as i64, y));
            (r.0..r.1).filter_map(seen).max().unwrap_or(0)
        };
        // Dernière travée de chaque côté : elle retombe sur la rive, à une portée ordinaire.
        let mean = (piers[piers.len() - 1].0 - piers[0].0) / (piers.len() - 1);
        let ashore = |s: usize| floor(s) + 1 >= top(piers[0]).min(under(s) - 2);
        let first = (4..piers[0].0).rev().find(|&s| ashore(s)).filter(|s| piers[0].0 - s <= mean * 3 / 2);
        let after = piers[piers.len() - 1].1;
        let last = (after..w.saturating_sub(4)).find(|&s| ashore(s)).filter(|s| s - after <= mean * 3 / 2);
        let mut feet = piers.clone();
        feet.extend(first.map(|s| (s, s)));
        feet.extend(last.map(|s| (s, s)));
        feet.sort_unstable();
        for p in feet.windows(2) {
            let (a, b) = (p[0].1, p[1].0);
            if b < a + 4 || (a..b).any(|s| (floor(s) + 5..under(s) - 1).any(|y| measured.get(s as i64, y))) {
                continue;
            }
            let spring = p.iter().filter(|p| p.1 > p.0).map(|p| top(*p)).min().unwrap_or(0) as f64;
            let half = (b - a) as f64 / 2.;
            for s in a..b {
                let u = (s as f64 + 0.5 - a as f64) / half - 1.;
                let curve = spring + (under(s) as f64 - spring) * (1. - u * u).max(0.).sqrt();
                (curve.ceil() as i64..=under(s)).for_each(|y| core.set(s as i64, y));
            }
        }
    }

    // Ce qui ne rejoint pas le tablier n'est pas une pile : un arbre, un engin, un mur.
    if !lattice {
        let mut joined = Face::new(w, h);
        let mut stack: Vec<(i64, i64)> = (0..w)
            .flat_map(|s| (under(s) - 1..h as i64).map(move |y| (s as i64, y)))
            .filter(|&(s, y)| core.get(s, y))
            .collect();
        while let Some((s, y)) = stack.pop() {
            if joined.get(s, y) || !core.get(s, y) {
                continue;
            }
            joined.set(s, y);
            stack.extend((0..9).map(|d| (s + d % 3 - 1, y + d / 3 - 1)));
        }
        core = joined;
        let kept = |v: &(i32, i32, i32)| {
            let (s, _) = frame.locate(center(v.1 as usize * width + v.0 as usize));
            let (k, y) = (slot(s) as i64, v.2 as i64 - y0);
            y >= under(slot(s)) - 2 || core.around(k, y, 2) > 0
        };
        let groups = clusters(std::mem::take(&mut own));
        own.extend(groups.into_iter().filter(|g| g.iter().any(kept)).flatten());
    }

    // Contrôle à l'œil : `TERRAGEN_PONTS=dossier` garde l'élévation relevée (deux premières) et construite.
    if let Some(folder) = std::env::var_os("TERRAGEN_PONTS") {
        let mut image = image::RgbImage::from_pixel(w as u32 * 4, h as u32 * 12 + 16, image::Rgb([255; 3]));
        for (n, f) in [&sides[0], &sides[1], &core].into_iter().enumerate() {
            for (x, y) in (0..w * 4).flat_map(|x| (0..h * 4).map(move |y| (x, y))) {
                let (s, v) = ((x / 4) as i64, h as i64 - 1 - (y / 4) as i64);
                let color = match v {
                    v if f.get(s, v) => [40, 40, 40],
                    v if v == floor(s as usize) => [60, 160, 60],
                    v if v == deck[s as usize].floor() as i64 - y0 => [220, 60, 60],
                    v if v > under(s as usize) && v < deck[s as usize].floor() as i64 - y0 => [250, 190, 190],
                    _ => continue,
                };
                image.put_pixel(x as u32, (y + n * (h * 4 + 8)) as u32, image::Rgb(color));
            }
        }
        let _ = image.save(std::path::Path::new(&folder).join(format!("pont-{}-{w}.png", cells[0])));
        let counts = (thick, skew, piers.len(), arch, lattice);
        eprintln!(
            "pont de {w} m : épaisseur, biais, pieds, arc, treillis = {counts:?}, densité {density:.1}, large {broad}"
        );
    }

    // Teintes : la rive vue du ciel pour l'ouvrage, la chaussée le long de l'axe.
    let hue = |mut v: Vec<Lab>| -> Option<Lab> {
        (!v.is_empty()).then(|| {
            [0, 1, 2].map(|k| {
                v.sort_by(|a, b| a[k].total_cmp(&b[k]));
                v[v.len() / 2][k]
            })
        })
    };
    let rim = places.iter().zip(cells).filter(|((s, t), _)| {
        let e = edges[slot(*s)];
        t - e[0] < 1. || e[1] - t < 1.
    });
    // L'ombre du parapet assombrit la rive : sa moitié la plus claire dit la pierre.
    let mut rim: Vec<Lab> = rim.filter_map(|(_, &i)| (land.photo)(i)).collect();
    rim.sort_by(|a, b| b[0].total_cmp(&a[0]));
    rim.truncate(rim.len().div_ceil(2));
    let tint = hue(rim).unwrap_or([60., 0., 4.]);
    let stones = [4., 8., 14.]
        .iter()
        .map(|spread| {
            // Une teinte vive manque de blocs : on s'en rapproche en la ternissant.
            let fade = 1. - spread / 20.;
            palette::shades(&land.catalog.blocks, [tint[0], tint[1] * fade, tint[2] * fade], 3., 4)
        })
        .find(|v| v.len() == 4)
        .unwrap_or_default();
    if stones.is_empty() {
        return (out, true);
    }
    let stone = |s: usize, y: i64| {
        let (top, bottom) = (under(s) + thick, floor(s));
        stones[((top - y).min(y - bottom).max(0) as usize / 2).min(stones.len() - 1)].state.clone()
    };

    // Faces de la maçonnerie : la médiane d'un voisinage, car chaque point tremble de quelques centimètres.
    let faces: Vec<Vec<f64>> = (0..2)
        .map(|side| {
            par::map(w * h, &|i| {
                let (s, y) = ((i % w) as i64, (i / w) as i64);
                let near = (-3..=3).flat_map(|dy| (-1..=1).map(move |ds| (s + ds, y + dy)));
                let near = near.filter(|&(s, y)| s >= 0 && y >= 0 && s < w as i64 && y < h as i64);
                let read = near.map(|(s, y)| reach[side][y as usize * w + s as usize]).filter(|r| r.1 > 0.);
                let mut read: Vec<f64> = read.map(|r| r.0 / r.1).collect();
                if read.len() < 3 { edges[s as usize][side] } else { middle(&mut read) }
            })
        })
        .collect();
    // Place dans la maçonnerie, ramenée au milieu du pont si celui-ci est en biais.
    let mid = |s: f64, t: f64| {
        let e = edges[slot(s)];
        let part = ((t - e[0]) / (e[1] - e[0]).max(1.)).clamp(0., 1.);
        let by = shift[slot(s)];
        s + by[0] as f64 * (1. - part) - by[1] as f64 * part
    };

    // Les piles sont plus larges en bas qu'en haut.
    let mut around: HashSet<usize> = cells.iter().copied().collect();
    for _ in 0..4 {
        let next: Vec<usize> = around.iter().flat_map(|&i| ring(i, width, length)).collect();
        around.extend(next);
    }

    // Treillis, câbles, becs : tels que relevés.
    for &(x, z, y) in &own {
        let i = z as usize * width + x as usize;
        let (s, t) = frame.locate(center(i));
        let (k, v) = (slot(s), y as i64 - y0);
        let out_of = (edges[k][0] - t).max(t - edges[k][1]);
        let near = (k.saturating_sub(2)..k + 3).any(|k| core.get(k as i64, v) || core.get(k as i64, v + 2));
        if !lattice && out_of > 1.5 && !near {
            continue;
        }
        if !lattice
            && around.contains(&i)
            && v >= 0
            && (v as usize) < h
            && core.around(slot(mid(s, t)) as i64, v, 1) > 0
        {
            let at = v as usize * w + k;
            // Bavure sur une face : la maçonnerie y est tracée.
            let beak = piers.iter().any(|r| (r.0..r.1).contains(&slot(mid(s, t))));
            if !beak && t > faces[0][at] - 1.8 && t < faces[1][at] + 1.8 {
                continue;
            }
        }
        out.insert((y, i), stone(k, v));
    }
    if lattice {
        // Les deux faces d'un treillis sont les mêmes : ce que l'une a manqué se lit sur l'autre.
        for side in 0..2 {
            let other = &sides[1 - side];
            let line = |s: i64, y: i64| {
                [(1, 0), (0, 1), (1, 1), (1, -1)]
                    .iter()
                    .any(|(a, b)| other.get(s + a, y + b) && other.get(s - a, y - b))
            };
            for i in 0..w * h {
                let (s, y) = ((i % w) as i64, (i / w) as i64);
                // Une case manquante au milieu d'une barre.
                let gap = !other.on[i] && other.around(s, y, 1) <= 4 && line(s, y);
                if !(other.on[i] || gap) {
                    continue;
                }
                let there = faces[1 - side][i];
                let here = edges[i % w][0] + edges[i % w][1] - there;
                let mirror = (sides[side].around(s, y, 1) <= 1).then_some(here);
                for t in [mirror, gap.then_some(there)].into_iter().flatten() {
                    let at = column(frame.point(from + s as f64 + 0.5, t));
                    at.into_iter().for_each(|i| {
                        out.entry(((y + y0) as i32, i)).or_insert_with(|| stone(s as usize, y));
                    });
                }
            }
        }
    }
    // Becs pleins jusqu'au fond.
    for &(x, z, y) in &own {
        let i = z as usize * width + x as usize;
        let (s, t) = frame.locate(center(i));
        let foot = piers.iter().any(|r| (r.0..r.1).contains(&slot(mid(s, t))));
        if foot && y as i64 - y0 - floor(slot(s)) <= 4 {
            let bottom = land.ground[i].floor() as i32 - 6;
            (bottom..y).for_each(|y| {
                out.entry((y, i)).or_insert_with(|| stone(slot(s), y as i64 - y0));
            });
        }
    }
    // Le relevé n'a que la peau d'un bec : il est plein, de là jusqu'à la pile.
    for &(x, z, y) in own.iter().filter(|v| arch && touching.contains(v)) {
        let (s, t) = frame.locate(center(z as usize * width + x as usize));
        let (k, m) = (slot(s), slot(mid(s, t)));
        let out_of = (edges[k][0] - t).max(t - edges[k][1]);
        let water = wet[k.saturating_sub(4)..(k + 5).min(w)].contains(&true);
        if !water || out_of <= 0. || !piers.iter().any(|r| (r.0.saturating_sub(2)..r.1 + 2).contains(&m)) {
            continue;
        }
        let inward = if t < edges[k][0] { 0.5 } else { -0.5 };
        for step in 0..=(2. * out_of).ceil() as usize + 2 {
            let Some(i) = column(frame.point(s, t + inward * step as f64)) else { continue };
            let bottom = land.ground[i].floor() as i32 - 6;
            (bottom..=y).for_each(|y| {
                out.entry((y, i)).or_insert_with(|| stone(k, y as i64 - y0));
            });
        }
    }
    // Faces de chaque pile, sur toute sa hauteur. Vue d'un seul côté, elle est symétrique.
    let walls: Vec<((usize, usize), [f64; 2])> = piers
        .iter()
        .map(|&r| {
            let k = (r.0 + r.1) / 2;
            let e = edges[k.min(w - 1)];
            let read = |side: usize| {
                let t = outer(side, r).ok_or(true)?;
                (t > e[0] + 1.5 && t < e[1] - 1.5).then_some(t).ok_or(false)
            };
            let sum = e[0] + e[1];
            let (a, b) = match (read(0), read(1)) {
                (Ok(a), Ok(b)) => (a, b),
                (Ok(a), Err(true)) => (a, sum - a),
                (Err(true), Ok(b)) => (sum - b, b),
                (a, b) => (a.unwrap_or(e[0]), b.unwrap_or(e[1])),
            };
            (r, [a, b])
        })
        .collect();
    // Un pylône a des jambes : celles qu'on voit au-dessus du tablier continuent dessous.
    let mut legs: Vec<HashSet<i32>> = vec![HashSet::new(); w];
    let mut weight = vec![0; w];
    for &(s, t, over, _, class) in above.iter().filter(|p| p.2 > 5. && p.2 < 20.) {
        if matches!(class, 1 | 6 | 17 | 67) && over > 5. {
            legs[slot(s)].extend([-1, 0, 1].map(|d| t.floor() as i32 + d));
            weight[slot(s)] += 1;
        }
    }
    let legs = |k: usize, t: f64| {
        let near = k.saturating_sub(2)..(k + 3).min(w);
        weight[near.clone()].iter().sum::<usize>() < 60
            || near.into_iter().any(|k| legs[k].contains(&(t.floor() as i32)))
    };
    // Maçonnerie, entre les deux faces mesurées.
    for &i in &around {
        let (s, t) = frame.locate(center(i));
        if s < from || s >= from + w as f64 {
            continue;
        }
        let e = edges[slot(s)];
        let mid = mid(s, t);
        if mid < from || mid >= from + w as f64 {
            continue;
        }
        let k = slot(mid);
        if !legs(k, t) {
            continue;
        }
        for y in (0..h as i64).filter(|&y| core.get(k as i64, y)) {
            let face = |side: usize| faces[side][y as usize * w + slot(s)];
            let set_back =
                |side: usize| (face(side) - e[side]).abs() > 2. && (face(side) > e[0]) && (face(side) < e[1]);
            let from = if set_back(0) { face(0) } else { face(0).min(e[0] + 1.) };
            let to = if set_back(1) { face(1) } else { face(1).max(e[1] - 1.) };
            let (from, to) = match walls.iter().find(|p| (p.0.0..p.0.1).contains(&k) && y < under(k)) {
                Some(p) => (p.1[0], p.1[1]),
                None => (from, to),
            };
            if t >= from - 0.3 && t <= to + 0.3 {
                out.entry(((y + y0) as i32, i)).or_insert_with(|| stone(k, y));
            }
        }
    }

    // Tablier. L'altitude se lit le long de l'axe, pour ne pas trembler d'un bloc à l'autre.
    let mut lanes: HashMap<(usize, i32), Vec<usize>> = HashMap::new();
    for (&(s, t), &i) in places.iter().zip(cells) {
        lanes.entry((slot(s), t.floor() as i32)).or_default().push(i);
    }
    let near = |s: f64, t: f64, r: usize| -> Vec<usize> {
        let k = slot(s);
        (k.saturating_sub(r)..(k + r + 1).min(w))
            .filter_map(|k| lanes.get(&(k, t.floor() as i32)))
            .flatten()
            .copied()
            .collect()
    };
    let paving: Vec<&Block> = if land.paving.len() >= 3 {
        land.paving.to_vec()
    } else {
        land.catalog.blocks.iter().filter(|b| b.uniform && b.motif < 4.).collect()
    };
    let mut top: HashMap<usize, i32> = HashMap::new();
    for (&(s, t), &i) in places.iter().zip(cells) {
        let mut levels: Vec<f64> = near(s, t, 4).iter().map(|&j| decks.level[j]).collect();
        let y = middle(&mut levels).floor() as i32;
        top.insert(i, y);
        let color = hue(near(s, t, 3).iter().filter_map(|&j| (land.photo)(j)).collect()).unwrap_or([55., 0., 0.]);
        let gap = |b: &Block| (0..3).map(|k| (b.color[k] - color[k]).powi(2)).sum::<f64>();
        let block = paving.iter().min_by(|a, b| gap(a).total_cmp(&gap(b)));
        if let Some(block) = block {
            out.insert((y, i), block.state.clone());
        }
        for d in 1..=thick as i32 {
            out.insert((y - d, i), stone(slot(s), (y - d) as i64 - y0));
        }
    }

    // Garde-corps : là où le bord en porte un, à sa hauteur.
    let mut rails = [vec![false; w], vec![false; w]];
    let mut tall: Vec<f64> = Vec::new();
    let mut hits = 0;
    for &(s, t, over, _, _) in above.iter().filter(|p| p.2 < 2.2) {
        let k = slot(s);
        for side in 0..2 {
            if (t - edges[k][side]).abs() < 1.3 {
                rails[side][k] = true;
                tall.push(over);
                hits += 1;
            }
        }
    }
    let seen = rails.iter().flatten().filter(|r| **r).count();
    let guard = |r: &Vec<bool>| -> Vec<(usize, usize)> {
        let runs: Vec<(usize, usize)> = runs(r, 6).into_iter().filter(|r| r.1 - r.0 >= 5).collect();
        // Un parapet mince échappe à une partie des tirs, mais il court d'un bout à l'autre.
        if 4 * r.iter().filter(|r| **r).count() >= w { vec![(0, w)] } else { runs }
    };
    let guard: Vec<Vec<(usize, usize)>> = rails.iter().map(guard).collect();
    let tall = if middle(&mut tall) > 1.45 { 2 } else { 1 };
    // Une pierre large renvoie bien plus de points qu'une grille.
    let full = hits as f64 / seen.max(1) as f64 > 0.3 * density;
    let inside: HashSet<usize> = cells.iter().copied().collect();
    let cross = |i: usize| {
        let (x, z) = (i % width, i / width);
        [
            (z > 0).then(|| i - width),
            (x + 1 < width).then(|| i + 1),
            (z + 1 < length).then(|| i + width),
            (x > 0).then(|| i - 1),
        ]
    };
    let mut fence: HashSet<usize> = HashSet::new();
    for (&(s, t), &i) in places.iter().zip(cells) {
        let k = slot(s);
        let rim = ring(i, width, length).filter(|j| inside.contains(j)).count() < 8;
        let side = (t - edges[k][0] > edges[k][1] - t) as usize;
        let at_edge = (t - edges[k][side]).abs() < 2.;
        if rim && at_edge && guard[side].iter().any(|r| (r.0..r.1).contains(&k)) {
            fence.insert(i);
        }
    }
    let gray = |b: &&Block| (0..3).map(|k| (b.color[k] - tint[k]).powi(2)).sum::<f64>();
    let wall = land.catalog.walls.iter().min_by(|a, b| gray(a).total_cmp(&gray(b))).filter(|_| full);
    for &i in &fence {
        let joined = cross(i).map(|j| j.is_some_and(|j| fence.contains(&j)));
        for d in 1..=tall {
            out.insert((top[&i] + d, i), barrier(wall.map(|b| b.state.as_str()), joined));
        }
    }

    // Pylônes, câbles et poutres au-dessus du tablier. Les caténaires ont leur propre classe, un camion reste bas.
    let high: HashSet<(i32, i32, i32)> = above
        .iter()
        .filter(|p| p.2 > 2.5 && matches!(p.4, 1 | 6 | 17 | 67))
        .map(|p| key(p.3, p.2 + if decks.level[p.3].is_nan() { deck[slot(p.0)] } else { decks.level[p.3] }))
        .collect();
    let mut frame_of: HashSet<usize> = HashSet::new();
    for group in clusters(high) {
        let rise = |v: &(i32, i32, i32)| {
            let i = v.1 as usize * width + v.0 as usize;
            v.2 as f64 - deck[slot(frame.locate(center(i)).0)]
        };
        // Posé sur le tablier, et bien plus haut qu'un camion.
        let (low, high) = group.iter().map(rise).fold((f64::MAX, 0f64), |(lo, hi), r| (lo.min(r), hi.max(r)));
        if group.len() < 60 || high < 8. || low > 4. {
            continue;
        }
        for &(x, z, y) in &group {
            let i = z as usize * width + x as usize;
            frame_of.insert(i);
            out.insert((y, i), stones[2].state.clone());
        }
    }

    // Lampadaires, mâts et pylônes : des points les uns au-dessus des autres. Un camion ne monte pas à cinq mètres.
    let mut columns: HashMap<usize, Vec<i32>> = HashMap::new();
    for &(_, _, over, i, _) in above.iter().filter(|p| !frame_of.contains(&p.3)) {
        columns.entry(i).or_default().push(over.floor() as i32);
    }
    for (i, mut levels) in columns {
        levels.sort_unstable();
        levels.dedup();
        let high = levels.last().copied().unwrap_or(0);
        if high < 5 || levels.len() < 4 || levels.len() as i32 * 2 < high {
            continue;
        }
        let Some(&y) = top.get(&i) else { continue };
        for d in 1..=high {
            out.insert((y + d, i), barrier(None, [false; 4]));
        }
    }
    // Un pont court tient d'une rive à l'autre.
    let held = lattice || w < 45 || (0..w).any(|s| (floor(s) + 2..under(s) - 1).any(|y| core.get(s as i64, y)));
    (out, held)
}

/// Muret (`wall`) ou grille, raccordé au nord, à l'est, au sud et à l'ouest.
fn barrier(wall: Option<&str>, joined: [bool; 4]) -> String {
    let [north, east, south, west] = joined;
    match wall {
        None => format!("minecraft:iron_bars[east={east},north={north},south={south},waterlogged=false,west={west}]"),
        Some(id) => {
            let side = |on: bool| if on { "low" } else { "none" };
            let up = !matches!(joined, [true, false, true, false] | [false, true, false, true]);
            format!(
                "{id}[east={},north={},south={},up={up},waterlogged=false,west={}]",
                side(east),
                side(north),
                side(south),
                side(west)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(rows: &[&str]) -> Face {
        let mut f = Face::new(rows[0].len(), rows.len());
        for (y, row) in rows.iter().rev().enumerate() {
            row.bytes().enumerate().filter(|c| c.1 == b'#').for_each(|(s, _)| f.set(s as i64, y as i64));
        }
        f
    }

    #[test]
    fn treillis_et_maconnerie() {
        let truss = face(&["#############", "##  ##  ##  #", "# ##  ##  ###", "#############"]);
        assert!(truss.holes() > 0.12, "{}", truss.holes());
        let arches = face(&["#############", "###   #   ###", "##    #    ##", "##    #    ##"]);
        assert_eq!(arches.holes(), 0.);
        // Un manque du semis se bouche, sans élargir la pile.
        let pier = face(&["  #####  ", "  #####  ", "  ## ##  ", "  #####  ", "  #####  ", "  #####  "]).solid();
        assert!(pier.get(4, 3) && !pier.get(1, 3) && !pier.get(7, 3));
    }

    #[test]
    fn suites() {
        let on: Vec<bool> = "##.##....#".bytes().map(|b| b == b'#').collect();
        assert_eq!(runs(&on, 2), [(0, 5), (9, 10)]);
    }

    #[test]
    fn biais_de_chaque_pile() {
        // Becs du Pont Neuf ; ceux de la première et de la cinquième pile manquent en aval.
        let pairs = facing(&[7., 29., 55.5, 81., 106., 132.5], &[36.5, 60.5, 87., 131.5], 11.5);
        assert_eq!(pairs.iter().map(|p| p.1).collect::<Vec<_>>(), [7.5, 5., 6., -1.]);
        assert_eq!((between(&pairs, 0.), between(&pairs, 200.)), (7.5, -1.));
        assert!((between(&pairs, 84.) - 6.).abs() < 1e-9);
    }

    #[test]
    fn axe_courbe() {
        // Quart de cercle large de neuf blocs.
        let cells: Vec<[f64; 2]> = (0..70)
            .flat_map(|x| (0..70).map(move |z| [x as f64 + 0.5, z as f64 + 0.5]))
            .filter(|p| (p[0].hypot(p[1]) - 60.).abs() < 4.5)
            .collect();
        let frame = Frame::of(&cells, &[]).unwrap();
        let widest = cells.iter().map(|c| frame.locate(*c).1.abs()).fold(0., f64::max);
        assert!(widest < 6.5, "{widest}");
        let (s, t) = frame.locate(frame.point(30., 3.));
        assert!((s - 30.).abs() < 0.5 && (t - 3.).abs() < 0.2, "{s} {t}");
    }

    /// Pont droit de 80 blocs, 10 m au-dessus d'une route, sur les points que `more` ajoute.
    fn build(more: impl Fn(&mut dyn FnMut(f64, f64, f64))) -> HashMap<(i32, usize), String> {
        let (width, length) = (100, 40);
        let mut points = Vec::new();
        let mut add = |x: f64, y: f64, z: f64, class: u8| points.push(Point { x, y, z, class });
        for (x, z) in (10..90).flat_map(|x| (15..25).map(move |z| (x as f64 + 0.5, z as f64 + 0.5))) {
            (0..6).for_each(|_| add(x, z, 10.2, cloud::DECK));
        }
        more(&mut |x, y, z| add(x, y, z, 1));
        let ground = vec![0.; width * length];
        let survey = Survey { points, lines: vec![vec![[10., 20.], [90., 20.]]], arches: Vec::new() };
        let stop = CancelOnDrop(Token::child());
        let early = Early { survey: job::apart(stop.0.clone(), move || Ok(survey)), _stop: stop };
        let decks = decks(early, 0, 0, width, &ground).unwrap();
        assert_eq!(decks.spans.len(), 1);
        let gray = |k: usize| Block {
            state: format!("gris{k}"),
            color: [45. + 3. * k as f64, 0., 0.],
            grain: 0.,
            motif: 0.,
            uniform: true,
        };
        let catalog = Catalog {
            blocks: (0..10).map(gray).collect(),
            sides: Vec::new(),
            meadow: Vec::new(),
            stairs: Vec::new(),
            slabs: Vec::new(),
            walls: Vec::new(),
            trapdoors: Vec::new(),
            plants: Vec::new(),
            leaves: Vec::new(),
            trees: None,
        };
        let (no, yes) = (vec![false; ground.len()], vec![true; ground.len()]);
        let land = Land {
            x0: 0,
            z0: 0,
            width,
            ground: &ground,
            built: &no,
            wet: &|_| false,
            active: &yes,
            photo: &|_| Some([55., 0., 0.]),
            paving: &[],
            catalog: &catalog,
            y_offset: 0,
        };
        span(&decks, &decks.spans[0], &land).0
    }

    #[test]
    fn piles_relevees_seulement() {
        let low = |b: &HashMap<(i32, usize), String>| b.keys().filter(|k| (1..8).contains(&k.0)).count();
        assert_eq!(low(&build(|_| ())), 0, "aucune pile sans mesure");
        // Un camion de chaque côté, au même endroit.
        let trucks = build(|add| {
            for (x, z) in (45..53).flat_map(|x| (2..9).map(move |z| (x as f64 + 0.5, z as f64 / 2.))) {
                [13.5, 14.5, 25.5, 26.5].iter().for_each(|y| add(x, *y, z));
            }
        });
        assert_eq!(low(&trucks), 0, "un camion n'est pas une pile");
        // Des broussailles au sol et une passerelle à mi-hauteur, sans rien entre les deux.
        let scraps = build(|add| {
            for (x, y) in (60..64).flat_map(|x| [15.2, 24.8].map(|y| (x as f64 + 0.5, y))) {
                [1.4, 6.5].iter().for_each(|z| add(x, y, *z));
            }
        });
        assert_eq!(low(&scraps), 0, "des points perdus ne sont pas une pile");
        // Une pile de quatre blocs, vue des deux côtés jusqu'à 8 m.
        let pier = build(|add| {
            for (x, z) in (180..196).flat_map(|x| (3..32).map(move |z| (x as f64 / 4. + 0.1, z as f64 / 4. + 0.1))) {
                [15.1, 24.9].iter().for_each(|y| add(x, *y, z));
            }
        });
        let mut xs: Vec<usize> = pier.keys().filter(|k| k.0 == 5).map(|k| k.1 % 100).collect();
        xs.sort_unstable();
        xs.dedup();
        assert_eq!(xs, [45, 46, 47, 48]);
        assert!((1..10).all(|y| pier.contains_key(&(y, 20 * 100 + 46))), "pleine, du sol au tablier");
    }
}
