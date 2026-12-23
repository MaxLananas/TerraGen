use terragen::projection::{from_geo, to_geo};

/// 3000 points tirés au hasard en France, projetés par Terra-- 2.2.1.
#[test]
fn identique_a_terra() {
    let mut worst = 0f64;
    let mut count = 0;
    for line in include_str!("projection_ref.csv").lines() {
        let v: Vec<f64> = line.split(',').map(|s| s.parse().unwrap()).collect();
        let p = from_geo(v[0], v[1]).unwrap();
        worst = worst.max((p[0] - v[2]).abs()).max((p[1] - v[3]).abs());
        let g = to_geo(v[2], v[3]).unwrap();
        assert!((g[0] - v[0]).abs() < 1e-7 && (g[1] - v[1]).abs() < 1e-7);
        count += 1;
    }
    println!("{count} points, écart max {worst:e} bloc");
    assert_eq!(count, 3000);
    assert!(worst < 1e-3);
}
