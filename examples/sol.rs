//! `cargo run --example sol -- <sortie.png> <lat,lon>...` : le sol vu du dessus, un pixel par bloc.

use std::collections::BTreeMap;
use terragen::{Result, build, minecraft, palette, schem, street};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut zone = Vec::new();
    for a in &args[1..] {
        let (lat, lon) = a.split_once(',').ok_or("lat,lon attendu")?;
        zone.push([lon.parse()?, lat.parse()?]);
    }
    let start = std::time::Instant::now();
    let reg = minecraft::load_registry(&minecraft::find_jar().ok_or("jar introuvable")?)?;
    let scene = build::build(&zone, 0, Some(&palette::catalog(&reg)?), &|_, _| {})?;
    println!("{:.1} s {:?}", start.elapsed().as_secs_f64(), scene.warnings);

    let version = reg.assets.jar_data_version();
    schem::write(&scene, version, std::fs::File::create(args[0].replace(".png", ".schem"))?)?;
    let colors: Vec<String> =
        scene.surfaces.iter().map(|(s, c)| format!("{s} {:.1} {:.2} {:.2}", c[0], c[1], c[2])).collect();
    std::fs::write(args[0].replace(".png", ".txt"), colors.join("\n"))?;
    println!("{} arbres, {} blocs", scene.trees.count, scene.trees.blocks.len());
    let mut heights: BTreeMap<i32, usize> = BTreeMap::new();
    scene
        .columns
        .iter()
        .flatten()
        .filter(|c| c.retaining)
        .for_each(|c| *heights.entry(c.ground - c.low).or_default() += 1);
    println!("murs, hauteur visible : {heights:?}");
    println!("dégradé : {:?}", scene.masonry.iter().map(|&m| &scene.surfaces[m as usize]).collect::<Vec<_>>());
    let start = std::time::Instant::now();
    minecraft::mesh(&reg, std::path::Path::new(&args[0].replace(".png", ".schem")), 1, &|_, _| {})?;
    println!("aperçu 3D : {:.1} s", start.elapsed().as_secs_f64());
    let mut count: BTreeMap<u16, usize> = BTreeMap::new();
    let mut slabs: BTreeMap<&String, usize> = BTreeMap::new();
    let mut img = image::RgbImage::new(2 * scene.width as u32, 2 * scene.length as u32);
    for (i, c) in scene.columns.iter().enumerate() {
        let Some(c) = c else { continue };
        *count.entry(c.surface).or_default() += 1;
        let [l, a, b] = scene.surfaces[c.surface as usize].1.map(|v| v / 100.);
        let lms = [
            l + 0.3963377774 * a + 0.2158037573 * b,
            l - 0.1055613458 * a - 0.0638541728 * b,
            l - 0.0894841775 * a - 1.291485548 * b,
        ]
        .map(|v| v.powi(3));
        let rgb = [
            4.0767416621 * lms[0] - 3.3077115913 * lms[1] + 0.2309699292 * lms[2],
            -1.2684380046 * lms[0] + 2.6097574011 * lms[1] - 0.3413193965 * lms[2],
            -0.0041960863 * lms[0] - 0.7034186147 * lms[1] + 1.707614701 * lms[2],
        ];
        let srgb =
            rgb.map(|v| (255. * if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1. / 2.4) - 0.055 }) as u8);
        let deep = c.water.map(|w| w - c.ground);
        // Eau : teintée par la profondeur.
        let srgb = match deep {
            Some(d) => [40, 200u8.saturating_sub(28 * d as u8), 235u8.saturating_sub(18 * d as u8)],
            _ => srgb,
        };
        // Relief : bord de marche assombri, mur de soutènement en violet, rambarde en jaune.
        let shade = if c.low < c.ground { 0.72 } else { 1. };
        let srgb = match (c.rail, c.retaining) {
            (true, _) => [255, 220, 60],
            (_, true) => [190, 90, 220],
            _ => srgb.map(|v| (v as f64 * shade) as u8),
        };
        if let Some(s) = c.slab {
            *slabs.entry(&scene.surfaces[s as usize].0).or_default() += 1;
        }
        let srgb = if c.slab.is_some() { [90, 220, 255] } else { srgb };
        let color = if c.wall.is_some() { [250, 80, 60] } else { srgb };
        let high = street::high_of(&scene.surfaces[c.surface as usize].0);
        for k in 0..4 {
            let dark = high.is_some_and(|m| m >> k & 1 == 0);
            let color = color.map(|v| if dark { (v as f64 * 0.5) as u8 } else { v });
            let (x, z) = (2 * (i % scene.width) as u32 + k % 2, 2 * (i / scene.width) as u32 + k / 2);
            img.put_pixel(x, z, image::Rgb(color));
        }
    }
    println!("dalles : {slabs:?}");
    for (k, n) in count {
        println!("{n:6}  {} ({:.0})", scene.surfaces[k as usize].0, scene.surfaces[k as usize].1[0]);
    }
    image::imageops::resize(&img, img.width() * 3, img.height() * 3, image::imageops::FilterType::Nearest)
        .save(&args[0])?;
    Ok(())
}
