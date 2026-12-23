//! `cargo run --example flore` : plantes connues du jeu, avec leur teinte, leur hauteur et leur densité.

use terragen::{Result, flora, minecraft, palette};

fn main() -> Result<()> {
    let reg = minecraft::load_registry(&minecraft::find_jar().ok_or("jar introuvable")?)?;
    let names = palette::names(&reg)?;
    for p in flora::plants(&reg, &names).into_iter().chain(flora::leaves(&reg, &names)) {
        let [l, a, b] = p.color;
        let state = p.state.trim_start_matches("minecraft:");
        let [x, y, z] = p.bloom;
        println!(
            "{:.2} {:.2} {:.2} | {l:5.1} {a:5.1} {b:5.1} | {x:5.1} {y:5.1} {z:5.1} | {state}",
            p.height, p.density, p.accent
        );
    }
    Ok(())
}
