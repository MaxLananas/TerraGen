//! Plantes du jeu, mesurées comme les blocs pleins : on les choisit pour leur teinte et leur hauteur, pas pour leur nom.

use crate::palette::{Lab, linear, oklab};
use mc_exporter::registry::Registry;

#[derive(Clone, Debug)]
pub struct Plant {
    pub state: String,
    pub color: Lab,
    /// Haut du feuillage, en blocs : au plus 1, sauf pour le bas d'une plante double, toujours coupé à 1.
    pub height: f64,
    /// Surface de feuillage visible : 0 = trois brins, 1 = touffe pleine.
    pub density: f64,
    /// Part des pixels loin de la teinte moyenne : fleurs, fruits.
    pub accent: f64,
    /// Teinte de ce qui n'est pas vert, donc des pétales.
    pub bloom: Lab,
}

/// Mots des blocs percés qui ne ressemblent pas à une plante, qui brillent, bougent ou vivent sous l'eau.
const NOT_PLANTS: &[&str] = &[
    "fire",
    "torch",
    "rail",
    "redstone",
    "repeater",
    "comparator",
    "lantern",
    "candle",
    "coral",
    "kelp",
    "seagrass",
    "sea_pickle",
    "door",
    "glass",
    "bars",
    "chain",
    "ladder",
    "cluster",
    "amethyst",
    "web",
    "campfire",
    "portal",
    "lever",
    "tripwire",
    "egg",
    "frogspawn",
    "head",
    "skull",
    "sign",
    "banner",
    "bed",
    "potted",
    "flower_pot",
    "decorated_pot",
    "pitcher_crop",
    "scaffolding",
    "spawner",
    "vault",
    "hopper",
    "cauldron",
    "brewing",
    "bell",
    "anvil",
    "rod",
    "dripstone",
    "sculk",
    "beacon",
    "conduit",
    "grindstone",
    "stonecutter",
    "lectern",
    "hanging",
    "cocoa",
    "vine",
    "lichen",
    "resin",
    "wall_",
    "_fan",
    "shelf",
    "statue",
    "golem",
    "chest",
    "copper",
    "iron",
    "spike",
    "eyeblossom",
    "chorus",
    "leaves",
    "shulker",
    "mushroom_block",
    "roots_block",
    "lily_pad",
    "heart",
    "snow",
    "cake",
    "light",
    "heavy",
    "structure",
    "propagule",
    "icicle",
    "ice_",
    "spore",
    "cactus",
    "wither",
    "attached",
];

/// Toutes les plantes de cette version du jeu.
pub fn plants(reg: &Registry, names: &[String]) -> Vec<Plant> {
    let mut out: Vec<Plant> = Vec::new();
    for id in names.iter().filter(|id| !NOT_PLANTS.iter().any(|w| id.contains(w))) {
        let Some(json) = reg.assets.json(&format!("assets/minecraft/blockstates/{id}.json")) else { continue };
        let Some(variants) = json["variants"].as_object() else { continue };
        for key in variants.keys() {
            let props: Vec<(String, String)> =
                key.split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
            // Une seule orientation suffit à la mesure.
            if props.iter().any(|(k, v)| k == "facing" && v != "north" || k == "tilt" && v != "none") {
                continue;
            }
            let state = if key.is_empty() { format!("minecraft:{id}") } else { format!("minecraft:{id}[{key}]") };
            out.extend(measure(reg, id, props, state, false));
        }
    }
    out
}

/// Feuillages, en blocs pleins : le cœur des buissons.
pub fn leaves(reg: &Registry, names: &[String]) -> Vec<Plant> {
    let read = |id: &String| measure(reg, id, vec![], format!("minecraft:{id}[persistent=true]"), true);
    names.iter().filter(|id| id.ends_with("_leaves")).filter_map(read).collect()
}

fn measure(reg: &Registry, id: &str, props: Vec<(String, String)>, state: String, full: bool) -> Option<Plant> {
    let geom = reg.geom(reg.state_id(&format!("minecraft:{id}"), props));
    if geom.full != full || geom.be || geom.unknown {
        return None;
    }
    let biome = reg.biome_colors(reg.biome_id("minecraft:plains"));
    const STEPS: usize = 16;
    let (mut heights, mut colors, mut holes) = (Vec::new(), Vec::new(), 0);
    let mut area = 0.;
    for q in geom.parts.iter().filter_map(|p| p.first()).flat_map(|v| &v.1) {
        let texture = reg.assets.texture(&reg.tex_name(q.tex))?;
        let (w, h) = (texture.w as usize, texture.h as usize);
        let tint = q.tint.color(&biome).map_or([1.; 3], |c| c.map(|v| linear(v)));
        let side = |a: usize, b: usize| (0..3).map(|k| (q.pos[a][k] - q.pos[b][k]).powi(2)).sum::<f32>().sqrt();
        let part = (side(0, 1) * side(1, 2)) as f64 / (STEPS * STEPS) as f64;
        for s in 0..STEPS * STEPS {
            let (a, b) = (((s % STEPS) as f32 + 0.5) / STEPS as f32, ((s / STEPS) as f32 + 0.5) / STEPS as f32);
            let mix = |v: [f32; 4]| (v[0] * (1. - a) + v[1] * a) * (1. - b) + (v[3] * (1. - a) + v[2] * a) * b;
            let uv = [0, 1].map(|k| mix(q.uv.map(|p| p[k])));
            let x = ((uv[0].rem_euclid(1.) * w as f32) as usize).min(w - 1);
            // Première image seulement, si la texture est animée.
            let tall = h.min(w);
            let y = (((1. - uv[1]).rem_euclid(1.) * tall as f32) as usize).min(tall - 1);
            let p = &texture.rgba[4 * (y * w + x)..][..4];
            if p[3] < 128 {
                holes += 1;
                continue;
            }
            area += part;
            heights.push(mix(q.pos.map(|p| p[1])) as f64);
            colors.push(std::array::from_fn::<f64, 3, _>(|k| linear(p[k]) * tint[k]));
        }
    }
    // Sans aucun trou, c'est un objet, pas une plante.
    if heights.len() < 20 || holes == 0 {
        return None;
    }
    heights.sort_by(f64::total_cmp);
    let mean: [f64; 3] = std::array::from_fn(|k| colors.iter().map(|c| c[k]).sum::<f64>() / colors.len() as f64);
    let color = oklab(mean);
    let all: Vec<Lab> = colors.iter().map(|c| oklab(*c)).collect();
    let odd: Vec<&Lab> = all.iter().filter(|c| (c[1] - color[1]).hypot(c[2] - color[2]) > 9.).collect();
    // Tout ce qui n'est ni vert, ni trop sombre pour avoir une couleur.
    let green = |c: &Lab| (106. ..165.).contains(&c[2].atan2(c[1]).to_degrees());
    let petals: Vec<&Lab> = all.iter().filter(|c| !green(c) && c[0] > 35.).collect();
    Some(Plant {
        state,
        color,
        height: heights[heights.len() * 97 / 100],
        // Deux plans croisés vus des deux côtés.
        density: area / 4.,
        accent: odd.len() as f64 / colors.len() as f64,
        bloom: std::array::from_fn(|k| petals.iter().map(|c| c[k]).sum::<f64>() / petals.len().max(1) as f64),
    })
}
