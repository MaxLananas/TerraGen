//! Export au format Sponge v2 (`.schem`), lu par WorldEdit et FAWE.

use crate::{Result, job};
use crate::build::{Column, Scene};
use flate2::{Compression, write::GzEncoder};
use std::io::{BufWriter, Write};

/// Version de données de Minecraft 1.21.4, quand aucun jar ne donne la version des blocs.
const DATA_VERSION: i32 = 4189;
const COLORS: [&str; 16] = [
    "red",
    "light_blue",
    "yellow",
    "purple",
    "lime",
    "orange",
    "blue",
    "pink",
    "green",
    "magenta",
    "cyan",
    "white",
    "brown",
    "light_gray",
    "black",
    "gray",
];
/// Couleur moyenne de chaque laine, pour les repères de la carte.
pub const RGB: [[u8; 3]; 16] = [
    [161, 39, 35],
    [58, 175, 217],
    [249, 198, 40],
    [122, 42, 173],
    [112, 185, 26],
    [241, 118, 20],
    [53, 57, 157],
    [238, 141, 172],
    [85, 110, 28],
    [190, 69, 180],
    [21, 138, 145],
    [234, 236, 237],
    [114, 72, 41],
    [142, 142, 135],
    [21, 21, 26],
    [63, 68, 72],
];
const BLOCKS: [&str; 4] = ["air", "stone", "dirt", "water[level=0]"];
const AIR: u16 = 0;
const STONE: u16 = 1;
const DIRT: u16 = 2;
const WATER: u16 = 3;

/// `joints` : nord, est, sud, ouest.
fn rail_state(joints: u8) -> String {
    let on = |k: u8| joints >> k & 1 == 1;
    let (north, east, south, west) = (on(0), on(1), on(2), on(3));
    format!("minecraft:iron_bars[east={east},north={north},south={south},waterlogged=false,west={west}]")
}

struct Nbt<W: Write>(W);

impl<W: Write> Nbt<W> {
    fn tag(&mut self, kind: u8, name: &str) -> Result<()> {
        self.0.write_all(&[kind])?;
        self.0.write_all(&(name.len() as u16).to_be_bytes())?;
        Ok(self.0.write_all(name.as_bytes())?)
    }
    fn int(&mut self, name: &str, v: i32) -> Result<()> {
        self.tag(3, name)?;
        Ok(self.0.write_all(&v.to_be_bytes())?)
    }
    fn short(&mut self, name: &str, v: usize) -> Result<()> {
        self.tag(2, name)?;
        Ok(self.0.write_all(&u16::try_from(v)?.to_be_bytes())?)
    }
    fn end(&mut self) -> Result<()> {
        Ok(self.0.write_all(&[0])?)
    }
}

/// Nuance d'un mur à la hauteur `y` : sombre en haut et en bas, de plus en plus claire vers le milieu.
fn tone(y: i32, bottom: i32, top: i32, count: usize) -> usize {
    ((top - y).min(y - bottom).max(0) as usize).min(count - 1)
}

/// `version` : version de données du jeu dont vient la palette.
pub fn write(scene: &Scene, version: Option<i32>, out: impl Write) -> Result<()> {
    let (y0, y1) = scene.y_range();
    let height = (y1 - y0 + 1) as usize;
    let mut n = Nbt(GzEncoder::new(BufWriter::new(out), Compression::fast()));

    n.tag(10, "Schematic")?;
    n.int("Version", 2)?;
    n.int("DataVersion", version.unwrap_or(DATA_VERSION))?;
    n.short("Width", scene.width)?;
    n.short("Height", height)?;
    n.short("Length", scene.length)?;
    n.tag(11, "Offset")?;
    n.0.write_all(&3i32.to_be_bytes())?;
    for v in [scene.x0, y0, scene.z0] {
        n.0.write_all(&v.to_be_bytes())?;
    }
    // Origine = coin minimum, pour que `//paste -o` tombe aux coordonnées BTE.
    n.tag(10, "Metadata")?;
    for axis in ["WEOffsetX", "WEOffsetY", "WEOffsetZ"] {
        n.int(axis, 0)?;
    }
    n.end()?;

    let mut palette: Vec<String> = BLOCKS.iter().map(|b| format!("minecraft:{b}")).collect();
    let wool = palette.len();
    palette.extend(COLORS.iter().map(|c| format!("minecraft:{c}_wool")));
    // Un même bloc peut servir à plusieurs revêtements : une seule entrée de palette.
    let mut surfaces = Vec::new();
    for (state, _) in &scene.surfaces {
        let i = palette.iter().position(|p| p == state).unwrap_or_else(|| {
            palette.push(state.clone());
            palette.len() - 1
        });
        surfaces.push(i as u16);
    }
    let rails = palette.len();
    if scene.columns.iter().flatten().any(|c| c.rail) {
        palette.extend((0..16).map(rail_state));
    }
    // Bâtiments, puis arbres par-dessus.
    let decors = [&scene.houses, &scene.trees];
    let extra: Vec<Vec<u16>> = decors
        .iter()
        .map(|d| {
            let add = |state: &String| {
                let known = palette.iter().position(|p| p == state);
                known.unwrap_or_else(|| {
                    palette.push(state.clone());
                    palette.len() - 1
                }) as u16
            };
            d.states.iter().map(add).collect()
        })
        .collect();
    n.int("PaletteMax", palette.len() as i32)?;
    n.tag(10, "Palette")?;
    for (i, state) in palette.iter().enumerate() {
        n.int(state, i as i32)?;
    }
    n.end()?;

    // Une rambarde se raccorde à celles d'à côté, et à un sol plus haut d'un bloc.
    let joints: Vec<u8> = (0..scene.columns.len())
        .map(|i| {
            let Some(c) = scene.columns[i].filter(|c| c.rail) else { return 0 };
            let (x, z) = (i % scene.width, i / scene.width);
            let near = [
                (z > 0).then(|| i - scene.width),
                (x + 1 < scene.width).then(|| i + 1),
                (z + 1 < scene.length).then(|| i + scene.width),
                (x > 0).then(|| i - 1),
            ];
            let joined = |j: usize| {
                scene.columns[j].is_some_and(|o| (o.rail && o.ground == c.ground) || o.ground == c.ground + 1)
            };
            (0..4).filter(|&k| near[k].is_some_and(joined)).map(|k| 1 << k).sum()
        })
        .collect();
    let mut layer = vec![0u16; scene.columns.len()];
    // Chaque bloc est un entier de longueur variable : sept bits par octet.
    let mut data = Vec::with_capacity(scene.width * height * scene.length);
    let mut queues = decors.map(|d| d.blocks.iter().peekable());
    for y in y0..=y1 {
        job::check();
        for (i, (block, column)) in layer.iter_mut().zip(&scene.columns).enumerate() {
            *block = match column {
                None => AIR,
                Some(c) if c.retaining && y >= c.low && y <= c.ground => {
                    surfaces[scene.masonry[tone(y, c.low + 1, c.ground, scene.masonry.len())] as usize]
                }
                // Talus : le flanc prend le bloc du dessus.
                Some(c) if y > c.low && y < c.ground => surfaces[c.surface as usize],
                Some(c) if c.rail && y == c.ground + 1 => rails as u16 + joints[i] as u16,
                Some(Column { slab: Some(slab), ground, .. }) if y == ground + 1 => surfaces[*slab as usize],
                Some(c) if y < c.ground - 3 => STONE,
                Some(c) if y < c.ground => DIRT,
                Some(c) if y == c.ground => surfaces[c.surface as usize],
                Some(c) => match (c.wall, c.water) {
                    (Some(w), _) if y <= w.top => wool as u16 + w.color as u16,
                    (_, Some(top)) if y <= top => WATER,
                    _ => AIR,
                },
            };
        }
        for (queue, states) in queues.iter_mut().zip(&extra) {
            while let Some(&(_, i, state)) = queue.next_if(|b| b.0 <= y) {
                layer[i] = states[state as usize];
            }
        }
        for &block in &layer {
            if block > 127 {
                data.push(block as u8 | 128);
                data.push((block >> 7) as u8);
            } else {
                data.push(block as u8);
            }
        }
    }
    n.tag(7, "BlockData")?;
    let bytes = i32::try_from(data.len()).map_err(|_| "zone trop grande et trop haute pour un seul .schem")?;
    n.0.write_all(&bytes.to_be_bytes())?;
    n.0.write_all(&data)?;
    n.tag(9, "BlockEntities")?;
    n.0.write_all(&[10, 0, 0, 0, 0])?;
    n.end()?;
    n.0.finish()?.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trees::Decor;
    use std::collections::HashMap;
    use std::io::Read;

    #[test]
    fn walls_are_dark_light_dark() {
        let wall = |h: i32| (1..=h).map(|y| tone(y, 1, h, 5)).collect::<Vec<_>>();
        assert_eq!(wall(1), [0]);
        assert_eq!(wall(3), [0, 1, 0]);
        assert_eq!(wall(4), [0, 1, 1, 0]);
        assert_eq!(wall(5), [0, 1, 2, 1, 0]);
        assert_eq!(wall(12), [0, 1, 2, 3, 4, 4, 4, 4, 3, 2, 1, 0]);
    }

    /// Lecteur NBT minimal : ce que WorldEdit lira, `chemin/du/champ` → octets bruts de la valeur.
    struct Reader<'a> {
        data: &'a [u8],
        found: HashMap<String, Vec<u8>>,
    }

    impl Reader<'_> {
        fn take(&mut self, n: usize) -> Vec<u8> {
            let (head, rest) = self.data.split_at(n);
            self.data = rest;
            head.to_vec()
        }

        fn number(&mut self, n: usize) -> usize {
            self.take(n).iter().fold(0, |v, b| v << 8 | *b as usize)
        }

        fn compound(&mut self, path: &str) {
            loop {
                let kind = self.number(1);
                if kind == 0 {
                    return;
                }
                let length = self.number(2);
                let name = String::from_utf8(self.take(length)).unwrap();
                let path = format!("{path}/{name}");
                let value = match kind {
                    2 => self.take(2),
                    3 => self.take(4),
                    7 => {
                        let n = self.number(4);
                        self.take(n)
                    }
                    8 => {
                        let n = self.number(2);
                        self.take(n)
                    }
                    9 => {
                        assert_eq!(self.take(5), [10, 0, 0, 0, 0], "seule une liste vide est attendue");
                        vec![]
                    }
                    10 => {
                        self.compound(&path);
                        continue;
                    }
                    11 => {
                        let n = self.number(4);
                        self.take(4 * n)
                    }
                    k => panic!("type NBT inattendu : {k}"),
                };
                assert!(self.found.insert(path.clone(), value).is_none(), "champ en double : {path}");
            }
        }
    }

    fn numbers(v: &[u8]) -> Vec<i32> {
        v.chunks_exact(4).map(|c| i32::from_be_bytes(c.try_into().unwrap())).collect()
    }

    #[test]
    fn le_fichier_se_colle_aux_bonnes_coordonnees() {
        let flat = Column {
            ground: 70,
            surface: 0,
            water: None,
            wall: None,
            low: 70,
            retaining: false,
            rail: false,
            slab: None,
        };
        let columns = vec![Some(flat), None, Some(Column { ground: 66, water: Some(69), ..flat }), Some(flat)];
        // Un arbre bien plus haut que le sol : `y_range` doit le couvrir.
        let trees = Decor { states: vec!["minecraft:oak_leaves".into()], blocks: vec![(130, 3, 0)], count: 1 };
        let scene = Scene {
            x0: -7_812_345,
            z0: -5_432_100,
            width: 2,
            length: 2,
            columns,
            buildings: vec![],
            ignored: 0,
            surfaces: vec![("minecraft:moss_block".into(), [50., 0., 0.])],
            masonry: vec![0],
            houses: Decor::default(),
            trees,
            warnings: vec![],
            photos: None,
        };
        let mut file = Vec::new();
        write(&scene, Some(4325), &mut file).unwrap();
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&file[..]).read_to_end(&mut raw).unwrap();
        let mut nbt = Reader { data: &raw, found: HashMap::new() };
        // Racine : un compound nommé « Schematic », et rien après.
        assert_eq!((nbt.number(1), nbt.number(2), nbt.take(9)), (10, 9, b"Schematic".to_vec()));
        nbt.compound("");
        assert!(nbt.data.is_empty());
        let get = |name: &str| &nbt.found[&format!("/{name}")];

        // WorldEdit : coin minimum = Offset, origine de `//paste -o` = Offset - WEOffset.
        let (y0, y1) = scene.y_range();
        assert_eq!(numbers(get("Offset")), [scene.x0, y0, scene.z0]);
        for axis in ["X", "Y", "Z"] {
            assert_eq!(numbers(get(&format!("Metadata/WEOffset{axis}"))), [0]);
        }
        assert_eq!((numbers(get("Version")), numbers(get("DataVersion"))), (vec![2], vec![4325]));
        let height = (y1 - y0 + 1) as usize;
        assert!(y1 >= 130 && y0 <= 61);
        for (name, size) in [("Width", 2), ("Height", height), ("Length", 2)] {
            assert_eq!(get(name)[..], (size as u16).to_be_bytes());
        }

        // Palette : indices tous différents, sans trou, et aussi nombreux qu'annoncé.
        let palette: HashMap<i32, &str> = nbt
            .found
            .iter()
            .filter_map(|(k, v)| k.strip_prefix("/Palette/").map(|state| (numbers(v)[0], state)))
            .collect();
        assert_eq!(numbers(get("PaletteMax")), [palette.len() as i32]);
        assert!((0..palette.len() as i32).all(|i| palette.contains_key(&i)));
        assert!(!palette.values().any(|s| s.contains("structure_void")));

        // Moins de 128 états : un octet par bloc, rangés par y, puis z, puis x.
        let blocks = get("BlockData");
        assert_eq!(blocks.len(), 4 * height);
        let at = |i: usize, y: i32| palette[&(blocks[(y - y0) as usize * 4 + i] as i32)];
        assert!((y0..=y1).all(|y| at(1, y) == "minecraft:air"), "hors sélection : que de l'air");
        assert_eq!([69, 70, 71].map(|y| at(0, y)), ["minecraft:dirt", "minecraft:moss_block", "minecraft:air"]);
        assert_eq!([66, 69, 70].map(|y| at(2, y)), ["minecraft:moss_block", "minecraft:water[level=0]", "minecraft:air"]);
        assert_eq!(at(3, 130), "minecraft:oak_leaves");
    }
}
