//! Pans de toit : le nuage du LiDAR est découpé en plans, redressés sur les façades, puis redessinés au propre.
use std::collections::{HashMap, VecDeque};

/// Hauteur en fonction de la position : `a·x + b·z + c`, autour d'une origine propre au bâtiment.
#[derive(Clone, Copy, Debug)]
struct Plane {
    a: f64,
    b: f64,
    c: f64,
}

impl Plane {
    /// Écart toléré : sur un pan raide, un petit décalage de côté fait un grand écart de hauteur.
    fn noise(&self) -> f64 {
        NOISE * 1f64.hypot(self.a.hypot(self.b))
    }

    fn at(&self, p: [f64; 2]) -> f64 {
        self.a * p[0] + self.b * p[1] + self.c
    }
}

/// Sommes des moindres carrés : deux pans se réunissent en additionnant les leurs.
#[derive(Clone, Copy, Default)]
struct Sums([f64; 10]);

impl Sums {
    fn of(points: impl Iterator<Item = ([f64; 2], f64)>) -> Self {
        let mut s = [0.; 10];
        for ([x, z], h) in points {
            for (sum, v) in s.iter_mut().zip([1., x, z, h, x * x, x * z, z * z, x * h, z * h, h * h]) {
                *sum += v;
            }
        }
        Sums(s)
    }

    fn add(&self, o: &Sums) -> Sums {
        Sums(std::array::from_fn(|k| self.0[k] + o.0[k]))
    }

    fn plane(&self) -> Option<Plane> {
        let [n, x, z, h, xx, xz, zz, xh, zh, _] = self.0;
        if n < 3. {
            return None;
        }
        let (xx, xz, zz) = (xx - x * x / n, xz - x * z / n, zz - z * z / n);
        let (xh, zh) = (xh - x * h / n, zh - z * h / n);
        let d = xx * zz - xz * xz;
        if d < 1e-3 * n {
            return None;
        }
        let (a, b) = ((xh * zz - zh * xz) / d, (zh * xx - xh * xz) / d);
        Some(Plane { a, b, c: (h - a * x - b * z) / n })
    }

    /// Écart quadratique moyen au plan.
    fn error(&self, p: &Plane) -> f64 {
        let [n, x, z, h, xx, xz, zz, xh, zh, hh] = self.0;
        let Plane { a, b, c } = *p;
        let sum = hh + a * a * xx + b * b * zz + n * c * c + 2. * (a * b * xz + a * c * x + b * c * z)
            - 2. * (a * xh + b * zh + c * h);
        (sum / n).max(0.).sqrt()
    }

    /// Plan de pente imposée, à la hauteur moyenne des points.
    fn through(&self, a: f64, b: f64) -> Plane {
        let [n, x, z, h, ..] = self.0;
        Plane { a, b, c: (h - a * x - b * z) / n }
    }
}

const NONE: usize = usize::MAX;
/// Écart d'un point à son pan, en blocs : tuiles et bruit du LiDAR.
const NOISE: f64 = 0.4;
/// Plus petit pan, en blocs.
const LEAST: usize = 14;

/// Hauteur redressée, numéro et pente du pan de chaque point. `axes` : directions des façades, en radians.
pub fn flatten(cells: &[([i32; 2], f64)], axes: &[f64]) -> Vec<(f64, usize, f64)> {
    let Some(&(origin, _)) = cells.first() else { return Vec::new() };
    let at: Vec<[f64; 2]> = cells.iter().map(|(c, _)| [(c[0] - origin[0]) as f64, (c[1] - origin[1]) as f64]).collect();
    let index: HashMap<[i32; 2], usize> = cells.iter().enumerate().map(|(k, (c, _))| (*c, k)).collect();
    let near = |k: usize, r: i32| {
        let [x, z] = cells[k].0;
        let index = &index;
        (-r..=r)
            .flat_map(move |dz| (-r..=r).map(move |dx| [x + dx, z + dz]))
            .filter_map(move |c| index.get(&c).copied())
            .filter(move |&j| j != k)
    };
    let gap = |p: &Plane, k: usize| (cells[k].1 - p.at(at[k])).abs();
    let sums = |part: &[usize]| Sums::of(part.iter().map(|&k| (at[k], cells[k].1)));

    // Départs : là où la surface est la plus plane.
    let mut seeds: Vec<(f64, usize, Plane)> = (0..cells.len())
        .flat_map(|k| [(k, 2, 12), (k, 1, 6)])
        .filter_map(|(k, r, least)| {
            let part: Vec<usize> = near(k, r).chain([k]).collect();
            let sums = sums(&part);
            let plane = sums.plane().filter(|_| part.len() >= least)?;
            // Un brisis n'a que deux ou trois blocs de large : la petite fenêtre passe après la grande.
            let late = if r == 1 { NOISE } else { 0. };
            Some((sums.error(&plane) / plane.noise() * NOISE + late, k, plane)).filter(|s| s.0 < NOISE + 0.6 * late)
        })
        .collect();
    seeds.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut label = vec![NONE; cells.len()];
    let mut parts: Vec<Sums> = Vec::new();
    for (_, start, mut plane) in seeds {
        if label[start] != NONE {
            continue;
        }
        let mut found = Vec::new();
        // Le plan se précise à mesure que le pan grandit.
        for _ in 0..4 {
            let mut seen: std::collections::HashSet<usize> = [start].into();
            let mut todo = VecDeque::from([start]);
            found.clear();
            while let Some(k) = todo.pop_front() {
                found.push(k);
                for j in near(k, 1) {
                    if label[j] == NONE && gap(&plane, j) < plane.noise() && seen.insert(j) {
                        todo.push_back(j);
                    }
                }
            }
            match sums(&found).plane() {
                Some(p) => plane = p,
                None => break,
            }
        }
        if found.len() >= LEAST {
            found.iter().for_each(|&k| label[k] = parts.len());
            parts.push(sums(&found));
        }
    }

    // Ce qui n'est pas plan mais fait un vrai volume : édicule, lucarne large. On lui donne un dessus plat.
    let mut seen = vec![false; cells.len()];
    for start in 0..cells.len() {
        if label[start] != NONE || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut group = vec![start];
        let mut k = 0;
        while k < group.len() {
            for j in near(group[k], 1) {
                if label[j] == NONE && !seen[j] && (cells[j].1 - cells[group[k]].1).abs() < 1. {
                    seen[j] = true;
                    group.push(j);
                }
            }
            k += 1;
        }
        // Une bande étroite est le bord flou d'un pan, pas un volume.
        let thick = |&&k: &&usize| near(k, 1).filter(|j| group.contains(j)).count() == 8;
        if group.len() >= LEAST && group.iter().filter(thick).count() >= 2 {
            let s = sums(&group);
            let mut heights: Vec<f64> = group.iter().map(|&k| cells[k].1).collect();
            heights.sort_by(f64::total_cmp);
            let mut flat = Sums::default();
            let (n, h) = (s.0[0], heights[heights.len() / 2]);
            flat.0 = [n, s.0[1], s.0[2], n * h, s.0[4], s.0[5], s.0[6], s.0[1] * h, s.0[2] * h, n * h * h];
            group.iter().for_each(|&k| label[k] = parts.len());
            parts.push(flat);
        }
    }
    if parts.is_empty() {
        return cells.iter().map(|c| (c.1, 0, 0.)).collect();
    }

    // Deux morceaux voisins du même pan, coupés par une cheminée ou un creux.
    let planes = |parts: &[Sums]| -> Vec<Plane> {
        parts.iter().map(|s| s.plane().unwrap_or_else(|| s.through(0., 0.))).collect()
    };
    loop {
        let mut pairs: Vec<(usize, usize)> = (0..cells.len())
            .filter(|&k| label[k] != NONE)
            .flat_map(|k| near(k, 2).map(move |j| (k, j)))
            .filter(|&(k, j)| label[j] != NONE && label[k] < label[j])
            .map(|(k, j)| (label[k], label[j]))
            .collect();
        pairs.sort_unstable();
        pairs.dedup();
        let joint = |&(a, b): &(usize, usize)| {
            let (sum, now) = (parts[a].add(&parts[b]), planes(&[parts[a], parts[b]]));
            let plane = sum.plane()?;
            // Le petit doit s'y retrouver aussi, sans se noyer dans la moyenne du grand.
            let worst = parts[a].error(&plane).max(parts[b].error(&plane));
            let turn = (now[0].a - now[1].a).hypot(now[0].b - now[1].b);
            (worst < 0.75 * plane.noise() && turn < 0.35).then_some((worst, a, b))
        };
        let Some((_, a, b)) = pairs.iter().filter_map(joint).min_by(|x, y| x.0.total_cmp(&y.0)) else { break };
        parts[a] = parts[a].add(&parts[b]);
        parts[b] = Sums::default();
        label.iter_mut().filter(|l| **l == b).for_each(|l| *l = a);
    }

    // Pente presque nulle : terrasse. Sinon, un pan descend droit vers une façade.
    let mut plane = planes(&parts);
    for (p, s) in plane.iter_mut().zip(&parts).filter(|(_, s)| s.0[0] > 0.) {
        let slope = p.a.hypot(p.b);
        if slope < 0.07 {
            *p = s.through(0., 0.);
            continue;
        }
        let (angle, quarter) = (p.b.atan2(p.a), std::f64::consts::FRAC_PI_2);
        let turn = |axis: &f64| (axis - angle + quarter / 2.).rem_euclid(quarter) - quarter / 2.;
        let Some(turn) = axes.iter().map(turn).min_by(|a, b| a.abs().total_cmp(&b.abs())) else { continue };
        if turn.abs() < 0.3 {
            let straight = s.through(slope * (angle + turn).cos(), slope * (angle + turn).sin());
            if s.error(&straight) < s.error(p) + 0.2 {
                *p = straight;
            }
        }
    }

    // Chaque bloc rejoint le pan qui lui va le mieux parmi ceux d'à côté ; les limites se lissent toutes seules.
    while label.contains(&NONE) {
        let next: Vec<(usize, usize)> = (0..cells.len())
            .filter(|&k| label[k] == NONE)
            .filter_map(|k| {
                let around = near(k, 1).map(|j| label[j]).filter(|l| *l != NONE);
                let best = around.min_by(|a, b| gap(&plane[*a], k).total_cmp(&gap(&plane[*b], k)).then(a.cmp(b)))?;
                Some((k, best))
            })
            .collect();
        if next.is_empty() {
            break;
        }
        next.into_iter().for_each(|(k, l)| label[k] = l);
    }
    for _ in 0..10 {
        let mut changed = false;
        for k in 0..cells.len() {
            let around: Vec<usize> = near(k, 1).map(|j| label[j]).filter(|l| *l != NONE).collect();
            let mut choices: Vec<usize> = around.iter().copied().chain([label[k]]).filter(|l| *l != NONE).collect();
            choices.sort_unstable();
            choices.dedup();
            let cost = |l: usize| {
                (gap(&plane[l], k) * NOISE / plane[l].noise()).min(1.5)
                    + 0.22 * around.iter().filter(|o| **o != l).count() as f64
                    - if l == label[k] { 1e-6 } else { 0. }
            };
            if let Some(best) = choices.into_iter().min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
                && best != label[k]
            {
                label[k] = best;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Un plan prolongé ne sort pas des hauteurs vues sur son pan.
    let mut seen: Vec<Vec<f64>> = vec![Vec::new(); parts.len()];
    (0..cells.len()).filter(|&k| label[k] != NONE).for_each(|k| seen[label[k]].push(cells[k].1));
    let range: Vec<(f64, f64)> = seen
        .iter_mut()
        .map(|v| {
            v.sort_by(f64::total_cmp);
            let at = |q: f64| v.get((q * v.len() as f64) as usize).copied().unwrap_or(0.);
            (at(0.03) - 0.4, at(0.97) + 0.4)
        })
        .collect();
    (0..cells.len())
        .map(|k| match label[k] {
            NONE => (cells[k].1, NONE, 0.),
            l => (plane[l].at(at[k]).clamp(range[l].0, range[l].1), l, plane[l].a.hypot(plane[l].b)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_noisy_gable_becomes_two_clean_slopes() {
        // Toit à deux pans de 24 × 16, avec du bruit et une cheminée.
        let real = |z: i32| 10. + 0.6 * (8. - (z as f64 - 7.5).abs());
        let cells: Vec<([i32; 2], f64)> = (0..16)
            .flat_map(|z| (0..24).map(move |x| [x, z]))
            .map(|[x, z]| {
                let noise = 0.25 * ((x * 7 + z * 13) as f64).sin();
                let stack = if (10..12).contains(&x) && (4..6).contains(&z) { 2. } else { 0. };
                ([x, z], real(z) + noise + stack)
            })
            .collect();
        let out = flatten(&cells, &[0.]);
        let mut labels: Vec<usize> = out.iter().map(|o| o.1).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), 2);
        for ((c, _), (h, ..)) in cells.iter().zip(&out) {
            assert!((h - real(c[1])).abs() < 0.35, "{c:?} {h}");
        }
        // Chaque rangée est parfaitement de niveau.
        assert!(out[..24].iter().all(|o| (o.0 - out[0].0).abs() < 1e-9));
    }
}
