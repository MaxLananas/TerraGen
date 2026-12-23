/// Télécharge le jeu depuis Mojang : à lancer à la main avec `--ignored`.
#[test]
#[ignore]
fn telecharge_et_lit_les_textures() {
    let jar = terragen::minecraft::download_jar().unwrap();
    let reg = terragen::minecraft::load_registry(&jar).unwrap();
    assert!(reg.assets.texture("minecraft:block/red_wool").is_some());
}
