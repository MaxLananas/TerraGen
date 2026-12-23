//! Ouvertures d'une façade remises en ordre : des étages, des travées, et ce qui s'ouvre à chaque croisement.

/// Ouverture vue sur la photo : étendue en largeur et en hauteur, en blocs.
pub type Seen = ([f64; 2], [f64; 2]);

#[derive(Debug, Default)]
pub struct Bays {
    /// Axe et largeur de chaque travée.
    pub columns: Vec<(f64, f64)>,
    /// Bas et hauteur de chaque étage.
    pub rows: Vec<(f64, f64)>,
    /// Croisements ouverts : étage, travée.
    pub open: Vec<(usize, usize)>,
    /// Une vraie grille en ressort ; sinon la photo est trop mauvaise pour être recopiée.
    pub clear: bool,
}

fn mean(v: [f64; 2]) -> f64 {
    (v[0] + v[1]) / 2.
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Paquets de valeurs séparés par plus de `gap`.
fn groups(values: &[f64], gap: f64) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    order.chunk_by(|&a, &b| values[b] - values[a] <= gap).map(<[usize]>::to_vec).collect()
}

pub fn order(seen: &[Seen]) -> Bays {
    // Deux travées à moins d'un bloc et demi, ou deux étages à moins de deux : la même, mal lue par endroits.
    let line = |axis: usize, gap: f64, apart: f64| {
        let middle = |k: usize| mean(if axis == 0 { seen[k].0 } else { seen[k].1 });
        let center = |g: &[usize]| median(g.iter().map(|&k| middle(k)).collect());
        let mut found = groups(&(0..seen.len()).map(middle).collect::<Vec<_>>(), gap);
        found.sort_by_key(|g| std::cmp::Reverse(g.len()));
        let mut kept: Vec<Vec<usize>> = Vec::new();
        for g in found {
            if kept.iter().all(|k| (center(k) - center(&g)).abs() >= apart) {
                kept.push(g);
            }
        }
        kept.sort_by(|a, b| center(a).total_cmp(&center(b)));
        kept
    };
    let (rows, kept) = (line(1, 0.8, 2.), line(0, 0.6, 1.5));
    let axis = |c: &[usize]| median(c.iter().map(|&k| mean(seen[k].0)).collect());
    let at = |row: &[usize], column: &[usize]| row.iter().any(|k| column.contains(k));
    let count = |f: &dyn Fn(usize) -> bool, n: usize| (0..n).filter(|&k| f(k)).count();
    let (r, c) = (rows.len(), kept.len());
    let across: Vec<usize> = rows.iter().map(|row| count(&|k| at(row, &kept[k]), c)).collect();
    let down: Vec<usize> = kept.iter().map(|column| count(&|k| at(&rows[k], column), r)).collect();
    let filled: usize = across.iter().sum();
    let clear = match c {
        0 => false,
        1 | 2 => r >= 3 && 4 * filled >= 3 * r * c,
        _ => r >= 2 && 2 * filled >= r * c,
    };
    let mut open = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        for (j, column) in kept.iter().enumerate() {
            let (strong_row, strong_column) = (2 * across[i] >= c, 2 * down[j] >= r);
            let here = at(row, column);
            // Une ouverture perdue dans un reflet se devine ; une tache seule entre deux travées s'oublie.
            if if clear { strong_row && strong_column || here && (strong_row || strong_column) } else { here } {
                open.push((i, j));
            }
        }
    }
    // Une travée ou un étage sans ouverture retenue ne doit gêner personne.
    let used = |n: usize, on: &dyn Fn(usize) -> bool| (0..n).filter(|&k| on(k)).collect::<Vec<_>>();
    let (up, along) = (used(r, &|k| open.iter().any(|o| o.0 == k)), used(c, &|k| open.iter().any(|o| o.1 == k)));
    let rank = |of: &[usize], k: usize| of.iter().position(|v| *v == k).unwrap();
    let open = open.iter().map(|o| (rank(&up, o.0), rank(&along, o.1))).collect();
    let rows: Vec<Vec<usize>> = up.iter().map(|&k| rows[k].clone()).collect();
    let kept: Vec<Vec<usize>> = along.iter().map(|&k| kept[k].clone()).collect();
    let size = |of: &[usize], axis: usize| {
        median(
            of.iter()
                .map(|&k| if axis == 0 { seen[k].0[1] - seen[k].0[0] } else { seen[k].1[1] - seen[k].1[0] })
                .collect(),
        )
    };
    Bays {
        columns: kept.iter().map(|c| (axis(c), size(c, 0))).collect(),
        rows: rows.iter().map(|r| (median(r.iter().map(|&k| seen[k].1[0]).collect()), size(r, 1))).collect(),
        open,
        clear,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_windows_come_back_and_stains_go() {
        // Quatre étages de cinq travées, un peu tremblées, une fenêtre perdue et une tache isolée.
        let mut seen: Vec<Seen> = Vec::new();
        for row in 0..4 {
            for bay in 0..5 {
                if (row, bay) != (2, 3) {
                    let (x, y) = (2. + 3. * bay as f64 + 0.2 * (row % 2) as f64, 10. + 3.5 * row as f64);
                    seen.push(([x - 0.5, x + 0.5], [y, y + 2.]));
                }
            }
        }
        seen.push(([3.2, 3.9], [18.9, 19.4]));
        let bays = order(&seen);
        assert_eq!(bays.columns.len(), 5);
        assert!(bays.clear);
        assert_eq!(bays.open.len(), 20);
    }

    #[test]
    fn a_messy_wall_is_not_a_grid() {
        let seen: Vec<Seen> =
            [[1., 5.], [6., 9.5], [11., 14.]].iter().map(|p| ([p[0], p[0] + 1.], [p[1], p[1] + 2.])).collect();
        assert!(!order(&seen).clear);
    }
}
