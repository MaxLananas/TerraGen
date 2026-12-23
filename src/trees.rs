//! Arbres : repérés un par un sur le LiDAR, identifiés par OpenStreetMap ou CoSIA, puis remplacés par le
//! modèle de la palette BTE le plus proche en genre, en hauteur et en couronne.

use crate::Result;
use crate::build::{Column, around};
use crate::ground::{Field, Site, hash};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::collections::HashMap;

/// Palette de BTE France, produite par `tools/extraire_arbres.py`.
const LIBRARY: &[u8] = include_bytes!("../assets/arbres.json.gz");

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Feuillu,
    Conifere,
    Pin,
    Palmier,
    Fleuri,
    /// Jamais choisi seul : les données ne disent pas qu'un arbre est mort.
    SansFeuilles,
}

#[derive(Deserialize)]
struct Model {
    kind: Kind,
    height: i32,
    radius: f64,
    base: [i32; 2],
    /// x, y, z, indice dans la palette, à la suite.
    blocks: Vec<i32>,
}

#[derive(Deserialize)]
pub struct Library {
    palette: Vec<String>,
    trees: Vec<Model>,
}

impl Library {
    /// `exists` : le bloc est-il connu de cette version du jeu ? Deux ont changé de nom depuis la palette.
    /// Un fichier `arbres.json.gz` à côté de l'exécutable remplace la palette livrée.
    pub fn load(exists: impl Fn(&str) -> bool) -> Result<Library> {
        let own = std::env::current_exe().ok().and_then(|p| std::fs::read(p.parent()?.join("arbres.json.gz")).ok());
        let mut library: Library = serde_json::from_reader(GzDecoder::new(own.as_deref().unwrap_or(LIBRARY)))?;
        for state in &mut library.palette {
            for (old, new) in
                [("minecraft:grass", "minecraft:short_grass"), ("minecraft:chain", "minecraft:iron_chain")]
            {
                let (id, props) = state.split_at(state.find('[').unwrap_or(state.len()));
                if id == old && exists(new) {
                    *state = format!("{new}{props}");
                }
            }
        }
        Ok(library)
    }
}

/// Arbre d'un inventaire public, versé dans OpenStreetMap.
pub struct Known {
    pub at: [f64; 2],
    pub genus: String,
    pub needles: bool,
    pub height: Option<f64>,
}

/// Arbre à planter : colonne du pied, modèle, quarts de tour, hauteur voulue.
#[derive(Clone, Copy)]
pub struct Planted {
    pub cell: usize,
    model: usize,
    turn: u8,
    height: i32,
}

pub struct Forest<'a> {
    pub site: &'a Site<'a>,
    pub field: &'a Field,
    pub library: &'a Library,
    /// Couvert d'arbres vu par CoSIA, et conifères.
    pub cover: &'a dyn Fn(usize) -> bool,
    pub needles: &'a dyn Fn(usize) -> bool,
    /// Un tronc peut-il se tenir là ?
    pub rooting: &'a dyn Fn(usize) -> bool,
}

fn kind(genus: &str, needles: bool, latitude: f64) -> Kind {
    match genus {
        "Pinus" => Kind::Pin,
        "Phoenix" | "Trachycarpus" | "Washingtonia" | "Chamaerops" | "Butia" | "Brahea" => Kind::Palmier,
        "Prunus" | "Malus" | "Magnolia" | "Cercis" | "Crataegus" | "Pyrus" | "Paulownia" | "Lagerstroemia" => {
            Kind::Fleuri
        }
        "" if needles && latitude < 44.4 => Kind::Pin,
        _ if needles => Kind::Conifere,
        _ => Kind::Feuillu,
    }
}

/// Points rangés par case de 8 blocs.
#[derive(Default)]
struct Buckets(HashMap<[i32; 2], Vec<([i32; 2], usize)>>);

impl Buckets {
    const SIDE: i32 = 8;

    fn add(&mut self, at: [i32; 2], id: usize) {
        self.0.entry(at.map(|v| v.div_euclid(Self::SIDE))).or_default().push((at, id));
    }

    /// Tous les points à moins de `reach` de `at` (et quelques autres).
    fn around(&self, at: [i32; 2], reach: f64) -> impl Iterator<Item = ([i32; 2], usize)> + '_ {
        let r = reach.ceil() as i32;
        let cells = |v: i32| (v - r).div_euclid(Self::SIDE)..=(v + r).div_euclid(Self::SIDE);
        let xs = cells(at[0]);
        cells(at[1])
            .flat_map(move |z| xs.clone().map(move |x| [x, z]))
            .filter_map(|c| self.0.get(&c))
            .flatten()
            .copied()
    }
}

impl Forest<'_> {
    fn near(&self, i: usize, r: i32) -> impl Iterator<Item = (usize, f64)> + '_ {
        let c = self.site.place(self.field, i);
        around(c, r).filter_map(move |p| {
            let d = ((p[0] - c[0]) as f64).hypot((p[1] - c[1]) as f64);
            Some((self.site.cell(self.field, p)?, d))
        })
    }

    /// Modèle le plus proche ; un peu de hasard évite de répéter le même.
    fn choose(&self, wanted: Kind, height: f64, radius: f64, i: usize) -> Option<(usize, i32)> {
        let models = || self.library.trees.iter().enumerate().filter(move |(_, m)| m.kind == wanted);
        let cost = |k: usize, m: &Model| {
            let tall = m.height as f64;
            let (h, r) = ((tall / height).ln(), (m.radius / radius).ln());
            2. * h * h + r * r + 0.12 * hash(i as i64, k as i64, 77)
        };
        let (k, m) = models().min_by(|a, b| cost(a.0, a.1).total_cmp(&cost(b.0, b.1)))?;
        // Trop grand : on retire des couches, sans l'écraser au point de le défigurer.
        let tall = m.height as f64;
        let fitted = if tall > 1.15 * height { height.max(0.55 * tall) } else { tall };
        (fitted < 1.5 * height).then_some((k, fitted.round() as i32))
    }

    pub fn plant(&self, known: &[Known]) -> Vec<Planted> {
        let (site, field) = (self.site, self.field);
        let n = site.ground.len();
        let rise: Vec<f64> =
            (0..n).map(|i| site.surface[i].map_or(0., |s| (s - site.ground[i]).clamp(0., 45.))).collect();
        let leafy: Vec<bool> = (0..n).map(|i| !site.built[i] && rise[i] > 2.5 && (self.cover)(i)).collect();
        let weight: Vec<f64> = leafy.iter().map(|&l| l as u8 as f64).collect();
        let (smooth, _) = field.blur(&rise, &weight, 0.9);

        struct Seed {
            i: usize,
            height: f64,
            genus: String,
            needles: bool,
            known: bool,
        }
        let mut seeds: Vec<Seed> = Vec::new();
        for k in known {
            let Some(i) = site.cell(field, k.at.map(|v| v.floor() as i32)).filter(|&i| !site.built[i]) else {
                continue;
            };
            let seen = self.near(i, 2).filter(|(j, _)| leafy[*j]).map(|(j, _)| rise[j]).fold(0., f64::max);
            // Absent du LiDAR : jeune plant, ou grand arbre abattu depuis l'inventaire.
            let height = if seen > 2.5 { seen } else { k.height.filter(|h| *h <= 6.).unwrap_or(0.) };
            if height > 2.5 {
                seeds.push(Seed { i, height, genus: k.genus.clone(), needles: k.needles, known: true });
            }
        }
        // Sommets de la canopée : plus l'arbre est haut, plus sa cime est large.
        let mut tops: Vec<usize> = (0..n)
            .filter(|&i| {
                let r = (0.17 * smooth[i]).clamp(1.5, 4.);
                leafy[i]
                    && self
                        .near(i, r as i32)
                        .all(|(j, _)| !leafy[j] || smooth[j] < smooth[i] || (smooth[j] == smooth[i] && j >= i))
            })
            .collect();
        tops.sort_by(|a, b| smooth[*b].total_cmp(&smooth[*a]));
        // Arbres déjà posés, par case : on ne compare qu'aux voisins, pas à toute la zone.
        let mut near_seeds = Buckets::default();
        seeds.iter().for_each(|s| near_seeds.add(site.place(field, s.i), 0));
        for i in tops {
            let gap = (0.2 * smooth[i]).clamp(2.5, 6.);
            let a = site.place(field, i);
            let taken = near_seeds.around(a, gap).any(|(b, _)| ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64) < gap);
            if !taken {
                near_seeds.add(a, 0);
                let around: Vec<usize> = self.near(i, 2).map(|n| n.0).filter(|&j| leafy[j]).collect();
                let needles = around.iter().filter(|&&j| (self.needles)(j)).count() * 2 > around.len();
                seeds.push(Seed { i, height: rise[i].max(smooth[i]), genus: String::new(), needles, known: false });
            }
        }

        // Couronne : part de canopée la plus proche, les grands arbres portant plus loin.
        let mut nearest = vec![(f64::MAX, usize::MAX); n];
        for (k, s) in seeds.iter().enumerate() {
            for (j, d) in self.near(s.i, 11).filter(|(j, _)| leafy[*j]) {
                let d = d / s.height.powf(0.6);
                if d < nearest[j].0 {
                    nearest[j] = (d, k);
                }
            }
        }
        let mut area = vec![0.; seeds.len()];
        nearest.iter().filter(|n| n.1 != usize::MAX).for_each(|n| area[n.1] += 1.);

        let mut order: Vec<usize> = (0..seeds.len()).collect();
        order.sort_by(|a, b| seeds[*b].height.total_cmp(&seeds[*a].height));
        let mut planted: Vec<Planted> = Vec::new();
        let mut feet = Buckets::default();
        let (mut sizes, mut widest) = (Vec::<f64>::new(), 0f64);
        for k in order {
            let s = &seeds[k];
            let radius = (area[k] / std::f64::consts::PI).sqrt().max(0.15 * s.height).max(1.5);
            // Le pied n'est pas forcément sous la cime : il évite chaussées, murs et rambardes.
            let foot = self.near(s.i, 4).filter(|(j, _)| (self.rooting)(*j)).min_by(|a, b| a.1.total_cmp(&b.1));
            let Some((cell, _)) = foot else { continue };
            let wanted = kind(&s.genus, s.needles, site.geo[s.i][1]);
            let choice = self.choose(wanted, s.height, radius, s.i);
            let Some((model, height)) = choice.or_else(|| self.choose(Kind::Feuillu, s.height, radius, s.i)) else {
                continue;
            };
            let size = self.library.trees[model].radius;
            let here = site.place(field, cell);
            let share = if s.known { 0.3 } else { 0.5 };
            let crowded = feet.around(here, (share * (widest + size)).max(1.5)).any(|(there, k)| {
                let d = ((here[0] - there[0]) as f64).hypot((here[1] - there[1]) as f64);
                d < (share * (sizes[k] + size)).max(1.5)
            });
            if !crowded {
                let turn = (4. * hash(s.i as i64, 5, 78)) as u8 % 4;
                feet.add(here, sizes.len());
                sizes.push(size);
                widest = widest.max(size);
                planted.push(Planted { cell, model, turn, height });
            }
        }
        planted
    }
}

/// Tourne un état de bloc d'un quart de tour vers la droite, `turn` fois.
fn rotated(state: &str, turn: u8) -> String {
    const SIDES: [&str; 4] = ["north", "east", "south", "west"];
    let Some((id, props)) = state.trim_end_matches(']').split_once('[') else { return state.into() };
    let next = |side: &str| SIDES.iter().position(|s| *s == side).map(|k| SIDES[(k + turn as usize) % 4]);
    let mut props: Vec<(&str, &str)> = props
        .split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| match (k, v) {
            ("facing", v) => (k, next(v).unwrap_or(v)),
            ("axis", "x") if turn % 2 == 1 => (k, "z"),
            ("axis", "z") if turn % 2 == 1 => (k, "x"),
            _ => (next(k).unwrap_or(k), v),
        })
        .collect();
    props.sort();
    let props: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{id}[{}]", props.join(","))
}

fn wooden(state: &str) -> bool {
    const TRUNK: [&str; 11] = [
        "_wall[",
        "_fence[",
        "_wood[",
        "_log[",
        "basalt",
        "packed_mud",
        "mud_bricks",
        "stone_bricks",
        "lodestone",
        "pointed_dripstone",
        "cobblestone",
    ];
    TRUNK.iter().any(|t| state.contains(t)) && !state.contains("coral")
}

/// Blocs posés au-dessus du sol : états, puis (y, colonne, état), rangés par couche.
#[derive(Default)]
pub struct Decor {
    pub states: Vec<String>,
    pub blocks: Vec<(i32, usize, u16)>,
    pub count: usize,
}

/// `roof` : haut du bâtiment qui occupe la colonne ; `soft` : sol où l'herbe pousse.
pub fn stamp(
    library: &Library,
    planted: &[Planted],
    columns: &[Option<Column>],
    width: usize,
    roof: &dyn Fn(usize) -> Option<i32>,
    soft: &dyn Fn(usize) -> bool,
) -> Decor {
    let length = columns.len() / width;
    let mut decor = Decor::default();
    let mut index: HashMap<(i32, u8), u16> = HashMap::new();
    let mut taken: HashMap<(i32, usize), u16> = HashMap::new();
    let planted: Vec<(&Planted, i32)> = planted.iter().filter_map(|p| Some((p, columns[p.cell]?.ground + 1))).collect();
    decor.count = planted.len();
    // Tous les troncs d'abord : le feuillage d'un voisin ne doit pas en couper un.
    for trunks in [true, false] {
        for &(p, foot) in &planted {
            let m = &library.trees[p.model];
            let (px, pz) = ((p.cell % width) as i32, (p.cell / width) as i32);
            for b in m.blocks.chunks_exact(4) {
                let state = &library.palette[b[3] as usize];
                if wooden(state) != trunks {
                    continue;
                }
                // Arbre raccourci : le pied et la cime restent, des couches du milieu sautent.
                let y = squeeze(b[1], m.height, p.height);
                let Some(y) = y else { continue };
                let (mut dx, mut dz) = (b[0] - m.base[0], b[2] - m.base[1]);
                for _ in 0..p.turn {
                    (dx, dz) = (-dz, dx);
                }
                let (x, z) = (px + dx, pz + dz);
                if x < 0 || z < 0 || x >= width as i32 || z >= length as i32 {
                    continue;
                }
                let i = z as usize * width + x as usize;
                let Some(c) = columns[i] else { continue };
                let floor =
                    roof(i).unwrap_or(c.ground).max(c.water.unwrap_or(c.ground)) + (c.rail || c.slab.is_some()) as i32;
                // Herbes et feuilles du pied : seulement si le sol est vraiment dessous.
                if foot + y <= floor || (b[1] == 0 && !trunks && (c.ground + 1 != foot || !soft(i))) {
                    continue;
                }
                let id = *index.entry((b[3], p.turn)).or_insert_with(|| {
                    decor.states.push(rotated(state, p.turn));
                    decor.states.len() as u16 - 1
                });
                // Dans une pente, le tronc descend jusqu'au sol.
                let low = if b[1] == 0 && trunks { (floor + 1).max(foot - 4) } else { foot + y };
                for y in low..=foot + y {
                    taken.entry((y, i)).or_insert(id);
                }
            }
        }
    }
    decor.blocks = taken.into_iter().map(|((y, i), id)| (y, i, id)).collect();
    decor.blocks.sort_unstable();
    decor
}

/// Nouvelle hauteur de la couche `y`, ou `None` si elle est retirée.
fn squeeze(y: i32, from: i32, to: i32) -> Option<i32> {
    const FOOT: i32 = 2;
    if to >= from || y < FOOT {
        return Some(y);
    }
    let (rest, kept) = (from - FOOT, (to - FOOT).max(1));
    // Couches retenues régulièrement, dernière comprise.
    let rank = |k: i32| ((k + 1) * kept).div_euclid(rest);
    let k = y - FOOT;
    (rank(k) > rank(k - 1)).then(|| FOOT + rank(k) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_is_sound() {
        let library = Library::load(|_| true).unwrap();
        assert!(library.trees.len() > 60);
        for s in &library.palette {
            assert!(!s.starts_with("minecraft:grass") && !s.contains("persistent=false"));
            let turned = (0..4).fold(rotated(s, 0), |s, _| rotated(&s, 1));
            assert_eq!(turned, rotated(s, 0));
        }
        assert_eq!(rotated("a:b[facing=north,x=1]", 1), "a:b[facing=east,x=1]");
        assert_eq!(
            rotated("a:b[east=tall,north=low,south=none,west=none]", 1),
            "a:b[east=low,north=none,south=tall,west=none]"
        );
    }

    #[test]
    fn squeezed_layers_are_contiguous() {
        for (from, to) in [(34, 20), (19, 11), (13, 8), (9, 9)] {
            let kept: Vec<i32> = (0..from).filter_map(|y| squeeze(y, from, to)).collect();
            assert_eq!(kept, (0..to).collect::<Vec<_>>());
            assert!(squeeze(from - 1, from, to).is_some());
        }
    }
}
