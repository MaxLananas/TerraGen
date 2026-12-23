#![cfg_attr(windows, windows_subsystem = "windows")]

use terragen::{Result, app, minecraft, projection};

/// Points « lat,lon » de la ligne de commande, en longitude / latitude.
fn zone(args: &[String]) -> Result<Vec<[f64; 2]>> {
    args.iter()
        .map(|a| {
            let (lat, lon) = a.split_once(',').ok_or("point attendu : lat,lon")?;
            Ok([lon.parse()?, lat.parse()?])
        })
        .collect()
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => app::run(Vec::new()).map_err(|e| e.to_string())?,
        Some("--version") => println!("TerraGen {}", env!("CARGO_PKG_VERSION")),
        // terragen open <lat,lon> <lat,lon> <lat,lon> ...
        Some("open") if args.len() >= 4 => app::run(zone(&args[1..])?).map_err(|e| e.to_string())?,
        // terragen tpll <lat> <lon>
        Some("tpll") if args.len() == 3 => {
            let p = projection::from_geo(args[2].parse()?, args[1].parse()?).ok_or("hors zone")?;
            println!("{:.3} {:.3}", p[0], p[1]);
        }
        // terragen gen <sortie.schem> <lat,lon> <lat,lon> <lat,lon> ...
        Some("gen") if args.len() >= 5 => {
            let reg = minecraft::find_jar().map(|j| minecraft::load_registry(&j)).transpose()?;
            let g = app::generate(
                &zone(&args[2..])?,
                0,
                reg.as_deref(),
                &std::path::absolute(&args[1])?,
                true,
                &|step, detail| eprintln!("{step} : {detail}"),
            )?;
            println!(
                "{} bâtiments, {} arbres, coin minimum {:?}, taille {:?}",
                g.buildings.len(),
                g.trees,
                g.min,
                g.size
            );
            g.photos.iter().for_each(|p| println!("{p}"));
            g.warnings.iter().for_each(|w| println!("{w}"));
        }
        _ => eprintln!(
            "usage : terragen | terragen open <lat,lon>... | terragen tpll <lat> <lon> | terragen gen <sortie.schem> <lat,lon>..."
        ),
    }
    Ok(())
}
