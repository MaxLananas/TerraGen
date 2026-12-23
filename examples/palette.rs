//! `cargo run --example palette -- <étendue> <nombre> <rrggbb>...` : affiche les palettes et en fait une planche PNG.

use terragen::{Result, minecraft, palette};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let reg = minecraft::load_registry(&minecraft::find_jar().ok_or("jar introuvable")?)?;
    let blocks = palette::catalog(&reg)?.blocks;
    for name in args[0].split(',').filter(|a| a.parse::<f64>().is_err()) {
        blocks.iter().filter(|b| b.state.contains(name)).for_each(|b| println!("{b:?}"));
    }
    if args.len() < 3 {
        return Ok(());
    }
    let all: Vec<_> = blocks.iter().collect();
    println!("{} blocs utilisables au sol", blocks.len());
    let (spread, count): (f64, usize) = (args[0].parse()?, args[1].parse()?);
    for hex in &args[2..] {
        let v = u32::from_str_radix(hex, 16)?;
        let target = palette::from_srgb([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
        println!("\n#{hex} clarté {:.1}", target[0]);
        for b in palette::ramp(&all, target, spread, count, None) {
            let name = b.state.trim_start_matches("minecraft:");
            println!(
                "  {name:36} clarté {:5.1}  grain {:4.1}  motif {:4.1}  a {:5.1} b {:5.1}",
                b.color[0], b.grain, b.motif, b.color[1], b.color[2]
            );
        }
    }
    Ok(())
}
