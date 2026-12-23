//! Ce qui pousse sur le sol : herbes, sous-bois, buissons et cultures. Comme pour les murs, une plante se choisit
//! pour sa teinte et sa hauteur ; qu'elle puisse tenir là en survie n'a aucune importance.

use crate::flora::Plant;
use crate::ground::{hash, noise};
use crate::palette::Lab;
use crate::trees::Decor;
use std::collections::{HashMap, HashSet};

/// Ce qui couvre une colonne.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Growth {
    #[default]
    None,
    /// Pelouse tondue.
    Lawn,
    /// Prairie, pâture.
    Meadow,
    /// Friche, lande, broussaille.
    Scrub,
    /// Sous quelques arbres.
    Grove,
    /// Sous-bois fermé.
    Forest,
    /// Rang de la parcelle.
    Crop(u16),
}

/// Façon dont une culture occupe son champ.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Crop {
    /// Couvre tout le sol, avec des passages de roues.
    Cereal,
    /// Rangs serrés, deux blocs de haut.
    Maize,
    Rape,
    Sunflower,
    /// Trèfle, luzerne, pois : tapis bas.
    Clover,
    /// Betterave, pomme de terre, légumes : rangs bas, terre visible.
    Roots,
    Lavender,
    Vine,
}

/// Ce que le registre parcellaire dit d'une parcelle ; `None` : elle pousse comme une prairie.
pub fn crop(code: &str, group: &str) -> Option<Crop> {
    Some(match (code, group) {
        ("SOG", _) | (_, "2" | "26") => Crop::Maize,
        ("LAV" | "PRF", _) => Crop::Lavender,
        ("HBL" | "PFR", _) | (_, "21") => Crop::Vine,
        ("MOT" | "CML", _) | (_, "5") => Crop::Rape,
        (_, "1" | "3" | "4" | "9" | "14") => Crop::Cereal,
        (_, "6") => Crop::Sunflower,
        (_, "7" | "8" | "15" | "16") => Crop::Clover,
        (_, "24" | "25") => Crop::Roots,
        _ => return None,
    })
}

pub struct Parcel {
    pub crop: Crop,
    /// Sens des rangs.
    pub axis: [f64; 2],
    /// Teinte sur la photo aérienne.
    pub color: Lab,
}

/// Sens le plus long d'un contour : on laboure le long du grand côté.
pub fn direction(rings: &[Vec<[f64; 2]>]) -> [f64; 2] {
    const BINS: usize = 60;
    let mut votes = [0.; BINS];
    let sides = rings.iter().flat_map(|r| r.windows(2)).map(|p| [p[1][0] - p[0][0], p[1][1] - p[0][1]]);
    for d in sides {
        let turn = d[1].atan2(d[0]).rem_euclid(std::f64::consts::PI) / std::f64::consts::PI;
        votes[(turn * BINS as f64) as usize % BINS] += d[0].hypot(d[1]);
    }
    let total = |k: usize| votes[k] + 0.6 * (votes[(k + 1) % BINS] + votes[(k + BINS - 1) % BINS]);
    let best = (0..BINS).max_by(|a, b| total(*a).total_cmp(&total(*b))).unwrap_or(0);
    let angle = (best as f64 + 0.5) / BINS as f64 * std::f64::consts::PI;
    [angle.cos(), angle.sin()]
}

/// Sens dans lequel s'étend un groupe de points.
pub fn spread(points: &[[f64; 2]]) -> [f64; 2] {
    let n = points.len().max(1) as f64;
    let mean = [0, 1].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let sum = |a: usize, b: usize| points.iter().map(|p| (p[a] - mean[a]) * (p[b] - mean[b])).sum::<f64>();
    let angle = 0.5 * (2. * sum(0, 1)).atan2(sum(0, 0) - sum(1, 1));
    [angle.cos(), angle.sin()]
}

const FRESH: Lab = [50., -6.5, 7.5];
const DARK: Lab = [44., -5.5, 6.];
const LUSH: Lab = [53., -10., 9.];
const DRY: Lab = [66., -1., 9.];

fn gap(a: Lab, b: Lab) -> f64 {
    (a[0] - b[0]).hypot(2.5 * (a[1] - b[1]).hypot(a[2] - b[2]))
}

/// Plantes les plus proches d'une teinte entre deux hauteurs, de la plus sombre à la plus claire.
fn pick(plants: &[Plant], target: Lab, [low, high]: [f64; 2], count: usize) -> Vec<&Plant> {
    let mut all: Vec<&Plant> =
        plants.iter().filter(|p| (low..=high).contains(&p.height) && p.accent < 0.2 && p.density > 0.2).collect();
    all.sort_by(|a, b| gap(a.color, target).total_cmp(&gap(b.color, target)));
    // Les âges voisins d'une même culture ont souvent le même dessin.
    let mut seen: Vec<(f64, f64)> = Vec::new();
    all.retain(|p| {
        let key = (p.color[0], p.density);
        let new = !seen.contains(&key);
        seen.push(key);
        new
    });
    let limit = all.get(1).or(all.first()).map_or(0., |p| gap(p.color, target)) + 9.;
    all.retain(|p| gap(p.color, target) <= limit);
    all.truncate(count);
    all.sort_by(|a, b| a.color[0].total_cmp(&b.color[0]));
    all
}

/// Teinte sous laquelle une culture se montre : celle, parmi ses saisons, qui ressemble le plus à la photo.
fn season(looks: &[Lab], photo: Lab) -> Lab {
    // Terre nue sur la photo : la culture est montrée à son meilleur moment.
    let bare = photo[1] > 0.6 || photo[1].hypot(photo[2]) < 1.5;
    // La photo est voilée, donc pâle : on compare la direction de la teinte, pas sa force.
    let angle = |c: &Lab| c[2].atan2(c[1]);
    let hue = |c: &Lab| {
        let turn = (angle(c) - angle(&photo)).abs();
        turn.min(std::f64::consts::TAU - turn)
    };
    match looks.iter().min_by(|a, b| hue(a).total_cmp(&hue(b))) {
        Some(best) if !bare => *best,
        _ => looks[0],
    }
}

/// Terrain où planter.
pub struct Land<'a> {
    pub x0: i32,
    pub z0: i32,
    pub width: usize,
    pub growth: &'a [Growth],
    pub parcels: &'a [Parcel],
    /// Sol de chaque colonne, si rien d'autre n'y est posé.
    pub floor: &'a dyn Fn(usize) -> Option<i32>,
    /// Hauteur de ce qui dépasse du sol sur le LiDAR.
    pub rise: &'a dyn Fn(usize) -> f64,
    /// Usure du sol, de 0 (vert) à 1 (terre).
    pub worn: &'a dyn Fn(usize) -> f64,
    pub plants: &'a [Plant],
    pub leaves: &'a [Plant],
    /// Blocs par mètre.
    pub scale: f64,
}

struct Beds {
    decor: Decor,
    index: HashMap<String, u16>,
    taken: HashMap<(i32, usize), u16>,
}

impl Beds {
    fn put(&mut self, y: i32, i: usize, state: &str) {
        let id = match self.index.get(state) {
            Some(id) => *id,
            None => {
                self.decor.states.push(state.into());
                let id = self.decor.states.len() as u16 - 1;
                self.index.insert(state.into(), id);
                id
            }
        };
        self.taken.entry((y, i)).or_insert(id);
    }
}

/// Plante à deux étages : bas et haut du même bloc.
struct Tall<'a> {
    low: &'a str,
    high: &'a str,
}

impl Land<'_> {
    fn at(&self, i: usize) -> [f64; 2] {
        [((i % self.width) as i32 + self.x0) as f64, ((i / self.width) as i32 + self.z0) as f64]
    }

    fn sides(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let (w, n) = (self.width, self.growth.len());
        [(i % w > 0).then(|| i - 1), (i % w + 1 < w).then_some(i + 1), i.checked_sub(w), Some(i + w).filter(|j| *j < n)]
            .into_iter()
            .flatten()
    }

    /// Plantes à deux étages dont le bas a cette teinte.
    fn tall(&self, target: Lab, count: usize) -> Vec<Tall<'_>> {
        let find = |state: String| self.plants.iter().find(|p| p.state == state);
        let mut all: Vec<(f64, Tall)> = self
            .plants
            .iter()
            .filter(|p| p.state.contains("half=lower") && p.accent < 0.2 && p.density > 0.35)
            .filter_map(|p| {
                let high = find(p.state.replace("half=lower", "half=upper")).filter(|h| h.accent < 0.2)?;
                Some((gap(p.color, target), Tall { low: &p.state, high: &high.state }))
            })
            .collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.retain(|t| t.0 < 22.);
        all.truncate(count);
        all.into_iter().map(|t| t.1).collect()
    }

    /// `busy` : cases déjà prises par les arbres.
    pub fn grow(&self, busy: &HashSet<(i32, usize)>) -> Decor {
        let mut beds = Beds { decor: Decor::default(), index: HashMap::new(), taken: HashMap::new() };
        self.bushes(&mut beds, busy);
        self.fields(&mut beds);
        self.grasses(&mut beds);
        let Beds { mut decor, taken, .. } = beds;
        decor.blocks = taken.into_iter().filter(|(k, _)| !busy.contains(k)).map(|((y, i), id)| (y, i, id)).collect();
        decor.blocks.sort_unstable();
        decor
    }

    /// Un buisson : une feuille au sol, et des plantes de sa teinte dans toutes les cases d'air qui la touchent.
    fn bushes(&self, beds: &mut Beds, busy: &HashSet<(i32, usize)>) {
        let n = self.growth.len();
        let kinds: Vec<Vec<(&Plant, Vec<&Plant>)>> = [DARK, FRESH, LUSH]
            .iter()
            .map(|tone| {
                let mut leaves: Vec<&Plant> = self.leaves.iter().filter(|l| l.accent < 0.2).collect();
                leaves.sort_by(|a, b| gap(a.color, *tone).total_cmp(&gap(b.color, *tone)));
                leaves.truncate(3);
                leaves.iter().map(|l| (*l, pick(self.plants, l.color, [0.45, 1.], 4))).collect()
            })
            .collect();
        // Hauteur de feuillage voulue par colonne.
        let mut leafy = vec![0; n];
        for (i, tall) in leafy.iter_mut().enumerate() {
            let [x, z] = self.at(i);
            let (x, z) = (x as i64, z as i64);
            // Haie ou taillis que le LiDAR a vraiment vu.
            let seen = (self.rise)(i);
            let dense = |g: Growth| matches!(g, Growth::Scrub | Growth::Grove | Growth::Forest);
            if dense(self.growth[i]) && (0.9..3.).contains(&seen) {
                *tall = (seen.round() as i32).min(2);
                continue;
            }
            // Ailleurs, des pieds espacés, groupés là où le sous-bois est épais.
            let (reach, rare) = match self.growth[i] {
                Growth::Forest => (2, 0.42),
                Growth::Scrub => (2, 0.3),
                Growth::Grove => (3, 0.6),
                Growth::Meadow => (5, 0.8),
                _ => continue,
            };
            let mine = hash(x, z, 31);
            let first = (-reach..=reach)
                .flat_map(|a| (-reach..=reach).map(move |b| (a, b)))
                .all(|(a, b)| (a, b) == (0, 0) || hash(x + a, z + b, 31) < mine);
            if first && noise(x as f64 / 14., z as f64 / 14., 32) > rare {
                *tall = 1;
            }
        }
        for i in (0..n).filter(|&i| leafy[i] > 0) {
            let Some(floor) = (self.floor)(i) else { continue };
            let [x, z] = self.at(i);
            let tone = &kinds[(3. * noise(x / 31., z / 31., 33)) as usize % 3];
            if tone.is_empty() {
                continue;
            }
            // Un même buisson, ou une même haie, garde son feuillage sur plusieurs blocs.
            let (leaf, around) = &tone[(noise(x / 7., z / 7., 34) * tone.len() as f64) as usize % tone.len()];
            if (1..=leafy[i]).any(|k| busy.contains(&(floor + k, i))) {
                continue;
            }
            (1..=leafy[i]).for_each(|k| beds.put(floor + k, i, &leaf.state));
            if around.is_empty() {
                continue;
            }
            let choose =
                |k: u64| around[(hash(x as i64, z as i64, 40 + k) * around.len() as f64) as usize % around.len()];
            beds.put(floor + leafy[i] + 1, i, &choose(0).state);
            for (k, j) in self.sides(i).enumerate() {
                let Some(ground) = (self.floor)(j).filter(|_| leafy[j] == 0) else { continue };
                // Collé à la feuille, ou posé sur la marche d'à côté.
                for y in (ground + 1).max(floor + 1)..=floor + leafy[i] {
                    beds.put(y, j, &choose(1 + k as u64).state);
                }
                if ground < floor && floor - ground < 3 {
                    beds.put(ground + 1, j, &choose(5 + k as u64).state);
                }
            }
        }
    }

    /// Herbes folles : un bruit dit où, un autre, plus lent, de quel genre. Deux genres ne se mêlent pas.
    fn grasses(&self, beds: &mut Beds) {
        let tones = [DARK, FRESH, LUSH, DRY];
        let mut short = tones.map(|t| pick(self.plants, t, [0.2, 0.62], 4));
        let mut long = tones.map(|t| pick(self.plants, t, [0.5, 0.96], 5));
        // Pas de brin vert vif dans l'herbe sèche.
        for set in [&mut short[3], &mut long[3]] {
            set.retain(|p| p.color[1] > -5.);
        }
        let tall = tones.map(|t| self.tall(t, 2));
        let mut flowers: Vec<&Plant> = self
            .plants
            .iter()
            .filter(|p| p.accent > 0.3 && p.height > 0.5 && p.height < 0.9 && !p.state.contains("half="))
            .collect();
        flowers.sort_by(|a, b| a.state.cmp(&b.state));
        for i in 0..self.growth.len() {
            // Part du sol couverte, part des hautes herbes parmi elles.
            let (cover, high) = match self.growth[i] {
                Growth::Lawn => (0.07, 0.),
                Growth::Meadow => (0.5, 0.03),
                Growth::Scrub => (0.72, 0.25),
                Growth::Grove => (0.3, 0.04),
                Growth::Forest => (0.52, 0.16),
                _ => continue,
            };
            let Some(floor) = (self.floor)(i) else { continue };
            // Herbe sèche : ses touffes cachent le bloc jaune du sol, dont la texture se voit trop.
            let worn = (self.worn)(i);
            let dry = worn > 0.4;
            let cover = if !dry {
                cover
            } else if worn < 0.5 {
                0.92
            } else {
                0.55
            };
            let [x, z] = self.at(i);
            let roll = |seed: u64| hash(x as i64, z as i64, seed);
            // Le bruit se tasse autour de 0,5 : on l'étale pour que `cover` soit bien une part.
            let mask = 0.6 * noise(x / 8., z / 8., 51) + 0.4 * noise(x / 3., z / 3., 52);
            let mask = ((mask - 0.5) * 2.1 + 0.5 + 0.3 * (roll(53) - 0.5)).clamp(0., 1.);
            if mask < 1. - cover {
                continue;
            }
            let slow = noise(x / 23., z / 23., 54);
            let tone = match self.growth[i] {
                _ if dry => 3,
                Growth::Forest | Growth::Grove => (slow > 0.58) as usize,
                Growth::Scrub => {
                    if slow < 0.45 {
                        1
                    } else {
                        3
                    }
                }
                _ => {
                    if slow < 0.66 {
                        1
                    } else {
                        2
                    }
                }
            };
            let bloom = matches!(self.growth[i], Growth::Meadow | Growth::Scrub)
                && noise(x / 9., z / 9., 55) > 0.68
                && roll(56) < 0.25;
            if bloom && !flowers.is_empty() {
                let k = (noise(x / 17., z / 17., 57) * flowers.len() as f64) as usize % flowers.len();
                beds.put(floor + 1, i, &flowers[k].state);
                continue;
            }
            if roll(58) < high * 2. * mask && !tall[tone].is_empty() {
                let t = &tall[tone][(roll(59) * tall[tone].len() as f64) as usize % tall[tone].len()];
                beds.put(floor + 1, i, t.low);
                beds.put(floor + 2, i, t.high);
                continue;
            }
            // Au cœur d'une touffe, l'herbe est plus haute que sur son bord.
            let deep = mask > 1. - 0.6 * cover && self.growth[i] != Growth::Lawn;
            let set = if deep { &long[tone] } else { &short[tone] };
            if !set.is_empty() {
                let k = 0.6 * noise(x / 4., z / 4., 60) + 0.4 * roll(61);
                beds.put(floor + 1, i, &set[(k * set.len() as f64) as usize % set.len()].state);
            }
        }
    }

    fn fields(&self, beds: &mut Beds) {
        let n = self.growth.len();
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); self.parcels.len()];
        for i in 0..n {
            if let Growth::Crop(k) = self.growth[i] {
                cells[k as usize].push(i);
            }
        }
        for (parcel, cells) in self.parcels.iter().zip(&cells).filter(|(_, c)| !c.is_empty()) {
            self.field(parcel, cells, beds);
        }
    }

    fn field(&self, parcel: &Parcel, cells: &[usize], beds: &mut Beds) {
        let [dx, dz] = parcel.axis;
        let flat = dx.abs() >= dz.abs();
        let (slope, cos) = if flat { (dz / dx, dx.abs()) } else { (dx / dz, dz.abs()) };
        // Rang et position dans le rang : décalés par marches entières, les rangs restent réguliers en biais.
        let row = |i: usize| -> (i64, i64) {
            let [x, z] = self.at(i);
            let (u, v) = if flat { (x, z) } else { (z, x) };
            ((v - ((u - self.x0 as f64) * slope).round()) as i64, u as i64)
        };
        let every = |meters: f64, least: i64| ((meters * self.scale / cos).round() as i64).max(least);
        let edge = |i: usize| self.sides(i).count() < 4 || self.sides(i).any(|j| self.growth[j] != self.growth[i]);
        let looks: &[Lab] = match parcel.crop {
            Crop::Cereal => &[[70., -0.5, 9.], [55., -7., 9.]],
            Crop::Maize => &[[50., -7., 8.], [68., 0., 9.]],
            Crop::Rape => &[[53., -7., 8.5], [76., -4., 14.], [70., 0., 8.5]],
            Crop::Sunflower => &[[54., -8., 9.]],
            Crop::Clover => &[[49., -7., 7.5]],
            Crop::Roots => &[[52., -8., 8.]],
            Crop::Lavender => &[[66., 3., -5.5], [58., -4., 5.]],
            Crop::Vine => &[[50., -8., 8.]],
        };
        let look = season(looks, parcel.color);
        let low = pick(self.plants, look, [0.2, 0.62], 3);
        let full = pick(self.plants, look, [0.55, 1.], 3);
        // Tiges épaisses, plus vives que le feuillage qui les coiffe.
        let stem = if look[1] < -3. { [58., -10., 10.5] } else { look };
        let stalk = pick(self.plants, stem, [0.9, 1.], 2);
        let named = |state: &str| self.plants.iter().find(|p| p.state.trim_start_matches("minecraft:") == state);
        // Champs en fleurs : ce sont les pétales qui donnent la couleur.
        let petals = |target: Lab, count: usize| -> Vec<&Plant> {
            // De loin, un pied très fleuri compte plus qu'une belle fleur seule sur sa tige.
            let cost = |p: &Plant| gap(p.bloom, target) + 0.6 * gap(p.color, target) - 20. * p.density.min(0.5);
            let mut all: Vec<&Plant> =
                self.plants.iter().filter(|p| p.accent > 0.2 && p.density < 0.8 && p.height < 0.95).collect();
            all.sort_by(|a, b| cost(a).total_cmp(&cost(b)));
            all.truncate(count);
            all
        };
        let (bloom, purple) = (petals([84., -2., 17.], 2), petals([68., 9., -11.], 3));
        let vine = {
            let mut leaves: Vec<&Plant> = self.leaves.iter().filter(|l| l.accent < 0.2).collect();
            leaves.sort_by(|a, b| gap(a.color, look).total_cmp(&gap(b.color, look)));
            leaves.truncate(2);
            leaves
        };
        let shoots = vine.first().map_or(vec![], |l| pick(self.plants, l.color, [0.4, 0.8], 3));
        let one = |set: &[&Plant], i: usize, seed: u64| -> Option<String> {
            let [x, z] = self.at(i);
            // Des plaques larges, pas des confettis : un champ est semé d'un coup.
            let k = 0.55 * noise(x / 5., z / 5., seed) + 0.45 * hash(x as i64, z as i64, seed + 1);
            set.get(((k * set.len() as f64) as usize).min(set.len().saturating_sub(1))).map(|p| p.state.clone())
        };
        for &i in cells {
            let Some(floor) = (self.floor)(i) else { continue };
            let [x, z] = self.at(i);
            let roll = |seed: u64| hash(x as i64, z as i64, seed);
            let (v, u) = row(i);
            let mut put = |k: i32, state: Option<String>| {
                if let Some(state) = state {
                    beds.put(floor + k, i, &state);
                }
            };
            // Manques à la levée, par plaques.
            let thin = noise(x / 6., z / 6., 70) + 0.5 * roll(71);
            match parcel.crop {
                Crop::Cereal | Crop::Rape => {
                    let step = every(24., 12);
                    if matches!(v.rem_euclid(step), 0 | 2) || thin < 0.22 {
                        continue;
                    }
                    let yellow = parcel.crop == Crop::Rape && look[2] > 12.;
                    put(1, one(&full, i, 72).filter(|_| !yellow).or_else(|| one(&bloom, i, 72)));
                    if yellow {
                        put(2, one(&bloom, i, 74).filter(|_| roll(75) < 0.4));
                    }
                }
                Crop::Maize | Crop::Sunflower => {
                    if v.rem_euclid(every(1.5, 2)) != 0 {
                        put(1, one(&low, i, 76).filter(|_| roll(77) < 0.35));
                        continue;
                    }
                    if thin < 0.2 {
                        continue;
                    }
                    if parcel.crop == Crop::Sunflower {
                        put(1, named("sunflower[half=lower]").map(|p| p.state.clone()));
                        // Les tournesols regardent tous vers l'est : d'autres fleurs jaunes se voient de partout.
                        let head = named("sunflower[half=upper]").filter(|_| roll(89) < 0.6 || bloom.is_empty());
                        put(2, head.map(|p| p.state.clone()).or_else(|| one(&bloom, i, 90)));
                    } else {
                        put(1, one(&stalk, i, 78));
                        put(2, one(&full, i, 79));
                    }
                }
                Crop::Clover => put(1, one(if thin < 0.6 { &low } else { &full }, i, 80).filter(|_| thin > 0.25)),
                Crop::Roots => {
                    if v.rem_euclid(every(1.5, 2)) == 0 && thin > 0.2 {
                        put(1, one(&low, i, 81));
                    }
                }
                Crop::Lavender => {
                    if v.rem_euclid(every(1.8, 2)) == 0 && thin > 0.15 {
                        put(1, one(&purple, i, 82));
                    }
                }
                Crop::Vine => {
                    if v.rem_euclid(every(2.2, 3)) != 0 || edge(i) || roll(83) < 0.03 {
                        continue;
                    }
                    // Un cep, puis le feuillage palissé ; un piquet de loin en loin.
                    if u.rem_euclid(6) == 0 {
                        put(1, Some("minecraft:spruce_fence".into()));
                    } else {
                        put(1, named("dead_bush").map(|p| p.state.clone()));
                    }
                    put(2, one(&vine, i, 84));
                    // Des sarments dépassent.
                    put(3, one(&shoots, i, 86).filter(|_| roll(88) < 0.22));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_the_long_side() {
        let field = vec![vec![[0., 0.], [80., 80.], [70., 90.], [-10., 10.], [0., 0.]]];
        let [x, z] = direction(&field);
        assert!((x - z).abs() < 0.08, "{x} {z}");
    }

    #[test]
    fn a_bare_field_shows_its_best_season() {
        let (gold, green) = ([69., -0.5, 9.8], [57., -11., 10.5]);
        assert_eq!(season(&[gold, green], [55., 1.5, 5.]), gold);
        assert_eq!(season(&[gold, green], [50., -6., 6.]), green);
    }
}
