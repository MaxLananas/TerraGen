//! Projection BTE (Dymaxion conforme modifiée), portée de Terra-- / Terra++ (MIT).
//! Limitée à la partie eurasienne de la carte, ce qui couvre la France métropolitaine.

use std::f64::consts::PI;
use std::io::Read;
use std::sync::LazyLock;

const SCALE: f64 = 7318261.522857145;
const VECTOR_SCALE: f64 = 1.1473979730192934;
const N: usize = 256;

const VERTICES: [[f64; 2]; 12] = [
    [10.536199, 64.7],
    [-5.24539, 2.300882],
    [58.157706, 10.447378],
    [122.3, 39.1],
    [-143.47849, 50.103201],
    [-67.13233, 23.717925],
    [36.52151, -50.1032],
    [112.867673, -23.71793],
    [174.75461, -2.300882],
    [-121.84229, -10.44735],
    [-57.7, -39.1],
    [-169.4638, -64.7],
];

/// Sommets, centre sur la carte dépliée et retournement de chaque face de l'icosaèdre.
const FACES: [([usize; 3], [f64; 2], bool); 20] = [
    ([2, 1, 6], [-3., 7.], true),
    ([1, 0, 2], [-2., 5.], false),
    ([0, 1, 5], [-1., 7.], true),
    ([1, 5, 10], [2., 5.], false),
    ([1, 6, 10], [4., 5.], false),
    ([7, 2, 6], [-4., 1.], true),
    ([2, 3, 7], [-3., -1.], false),
    ([3, 0, 2], [-2., 1.], true),
    ([0, 3, 4], [-1., -1.], false),
    ([4, 0, 5], [0., 1.], true),
    ([5, 4, 9], [1., -1.], false),
    ([9, 5, 10], [2., 1.], true),
    ([10, 9, 11], [3., -1.], false),
    ([11, 6, 10], [4., 1.], true),
    ([6, 7, 11], [5., -1.], false),
    ([8, 3, 7], [-3., -5.], true),
    ([8, 3, 4], [-1., -5.], true),
    ([8, 4, 9], [1., -5.], true),
    ([9, 8, 11], [2., -7.], false),
    ([7, 8, 11], [-4., -7.], false),
];

type Vec3 = [f64; 3];
type Mat3 = [Vec3; 3];

struct Face {
    centroid: Vec3,
    rotation: Mat3,
    center: [f64; 2],
    sign: f64,
}

struct Tables {
    faces: Vec<Face>,
    field: Vec<[f64; 2]>,
    root3: f64,
    arc: f64,
    z: f64,
    el6: f64,
    dve: f64,
}

static TABLES: LazyLock<Tables> = LazyLock::new(Tables::new);

fn cartesian(lon: f64, lat: f64) -> Vec3 {
    let (lam, phi) = (lon.to_radians(), (90. - lat).to_radians());
    [phi.sin() * lam.cos(), phi.sin() * lam.sin(), phi.cos()]
}

fn rot_z(a: f64) -> Mat3 {
    [[a.cos(), -a.sin(), 0.], [a.sin(), a.cos(), 0.], [0., 0., 1.]]
}

fn rot_y(a: f64) -> Mat3 {
    [[a.cos(), 0., a.sin()], [0., 1., 0.], [-a.sin(), 0., a.cos()]]
}

fn mul(a: &Mat3, b: &Mat3) -> Mat3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn apply(m: &Mat3, v: Vec3) -> Vec3 {
    std::array::from_fn(|i| (0..3).map(|k| m[i][k] * v[k]).sum())
}

impl Tables {
    fn new() -> Self {
        let root3 = 3f64.sqrt();
        let root5 = 5f64.sqrt();
        let arc = 2. * ((5. - root5).sqrt() / 10f64.sqrt()).asin();
        let corners = VERTICES.map(|[lon, lat]| cartesian(lon, lat));

        let faces = FACES
            .iter()
            .map(|(tri, center, flip)| {
                let sum: Vec3 = std::array::from_fn(|k| tri.iter().map(|&i| corners[i][k]).sum());
                let norm = sum.iter().map(|c| c * c).sum::<f64>().sqrt();
                let centroid = sum.map(|c| c / norm);
                let lam = centroid[1].atan2(centroid[0]);
                let phi = centroid[2].acos();
                let base = mul(&rot_y(-phi), &rot_z(-lam));
                let v = apply(&base, corners[tri[0]]);
                Face {
                    centroid,
                    rotation: mul(&rot_z(PI / 2. - v[1].atan2(v[0])), &base),
                    center: [center[0] * 0.5 * arc, center[1] * arc * root3 / 12.],
                    sign: if *flip { -1. } else { 1. },
                }
            })
            .collect();

        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&include_bytes!("../assets/conformal.gz")[..])
            .read_to_end(&mut raw)
            .expect("table conforme illisible");
        let mut values = raw.chunks_exact(8).map(|b| f64::from_be_bytes(b.try_into().unwrap()) / VECTOR_SCALE);
        let mut field = vec![[f64::NAN; 2]; (N + 1) * (N + 1)];
        for v in 0..=N {
            for u in 0..=N - v {
                field[u * (N + 1) + v] = [values.next().unwrap(), values.next().unwrap()];
            }
        }

        Tables {
            faces,
            field,
            root3,
            arc,
            z: (5. + 2. * root5).sqrt() / 15f64.sqrt(),
            el6: 8f64.sqrt() / (5. + root5).sqrt() / 6.,
            dve: (3. + root5).sqrt() / (5. + root5).sqrt(),
        }
    }

    /// Valeur du champ conforme et ses dérivées en x et y.
    fn interpolate(&self, x: f64, y: f64) -> ([f64; 2], [f64; 2], [f64; 2]) {
        let n = N as f64;
        let (x, mut y) = (x * n, y * n);
        let v = 2. * y / self.root3;
        let u = x - v / 2.;
        let u1 = (u as isize).clamp(0, N as isize - 1) as usize;
        let v1 = (v as isize).clamp(0, (N - 1 - u1) as isize) as usize;
        let at = |u: usize, v: usize| self.field[u * (N + 1) + v];
        let (uf, vf) = (u1 as f64, v1 as f64);

        let (a, b, c, flip, x3, y3);
        if y < -self.root3 * (x - uf - vf - 1.) || v1 == N - u1 - 1 {
            (a, b, c) = (at(u1, v1), at(u1, v1 + 1), at(u1 + 1, v1));
            flip = 1.;
            (x3, y3) = (uf + 1. + 0.5 * vf, 0.5 * self.root3 * vf);
        } else {
            (a, b, c) = (at(u1, v1 + 1), at(u1 + 1, v1), at(u1 + 1, v1 + 1));
            flip = -1.;
            y = -y;
            (x3, y3) = (uf + 1. + 0.5 * (vf + 1.), -0.5 * self.root3 * (vf + 1.));
        }
        let w1 = -(y - y3) / self.root3 - (x - x3);
        let w2 = 2. * (y - y3) / self.root3;
        let w3 = 1. - w1 - w2;
        (
            std::array::from_fn(|i| a[i] * w1 + b[i] * w2 + c[i] * w3),
            std::array::from_fn(|i| (c[i] - a[i]) * n),
            std::array::from_fn(|i| n * flip * (2. * b[i] - a[i] - c[i]) / self.root3),
        )
    }
}

/// Longitude, latitude -> X, Z en blocs. `None` hors de la zone gérée.
pub fn from_geo(lon: f64, lat: f64) -> Option<[f64; 2]> {
    let t = &*TABLES;
    let vec = cartesian(lon, lat);
    let dist = |f: &Face| (0..3).map(|k| (f.centroid[k] - vec[k]).powi(2)).sum::<f64>();
    let face = t.faces.iter().min_by(|a, b| dist(a).total_cmp(&dist(b)))?;

    let p = apply(&face.rotation, vec);
    let (xp, yp) = (t.z / p[2] * p[0], t.z / p[2] * p[1]);
    let a = ((2. * yp / t.root3 - t.el6) / t.dve).atan();
    let b = ((xp - yp / t.root3 - t.el6) / t.dve).atan();
    let c = ((-xp - yp / t.root3 - t.el6) / t.dve).atan();
    let (x, y) = ((b - c) / 2., (2. * a - b - c) / (2. * t.root3));

    let (mut ex, mut ey) = (x / t.arc + 0.5, y / t.arc + t.root3 / 6.);
    for _ in 0..5 {
        let (val, dx, dy) = t.interpolate(ex, ey);
        let (f, g) = (val[0] - x, val[1] - y);
        let det = dx[0] * dy[1] - dy[0] * dx[1];
        ex -= (dy[1] * f - dy[0] * g) / det;
        ey -= (dx[0] * g - dx[1] * f) / det;
    }

    let x = (ex - 0.5) * t.arc * face.sign + face.center[0];
    let y = (ey - t.root3 / 6.) * t.arc * face.sign + face.center[1];
    if x.is_nan() || x >= -0.5 * t.arc {
        return None;
    }
    let (x, y) = (x + t.arc, y - 0.75 * t.arc * t.root3);
    let (sin, cos) = (-150f64).to_radians().sin_cos();
    Some([(sin * x + cos * y) * SCALE, (cos * x - sin * y) * SCALE])
}

/// Inversion numérique de `from_geo`, en repli.
fn to_geo_newton(x: f64, z: f64) -> Option<[f64; 2]> {
    const H: f64 = 1e-5;
    let (mut lon, mut lat) = (2.5, 46.5);
    for _ in 0..20 {
        let p = from_geo(lon, lat)?;
        let (ex, ez) = (x - p[0], z - p[1]);
        if ex.abs().max(ez.abs()) < 1e-4 {
            return Some([lon, lat]);
        }
        let (e, n) = (from_geo(lon + H, lat)?, from_geo(lon, lat + H)?);
        let (a, b) = ((e[0] - p[0]) / H, (n[0] - p[0]) / H);
        let (c, d) = ((e[1] - p[1]) / H, (n[1] - p[1]) / H);
        let det = a * d - b * c;
        lon += (d * ex - b * ez) / det;
        lat += (a * ez - c * ex) / det;
    }
    None
}

/// Inversion directe : la table conforme se lit à l'endroit, il ne reste qu'une inconnue.
fn inverse(x: f64, z: f64) -> Option<[f64; 2]> {
    let t = &*TABLES;
    // La matrice de `from_geo` est symétrique et orthogonale : elle est son propre inverse.
    let (sin, cos) = (-150f64).to_radians().sin_cos();
    let (u, v) = (x / SCALE, z / SCALE);
    let (x, y) = (sin * u + cos * v - t.arc, cos * u - sin * v + 0.75 * t.arc * t.root3);
    let dist = |f: &Face| (f.center[0] - x).powi(2) + (f.center[1] - y).powi(2);
    let face = t.faces.iter().min_by(|a, b| dist(a).total_cmp(&dist(b)))?;

    let ex = (x - face.center[0]) * face.sign / t.arc + 0.5;
    let ey = (y - face.center[1]) * face.sign / t.arc + t.root3 / 6.;
    let ([x, y], ..) = t.interpolate(ex, ey);

    // tan a + tan b + tan c = -3 el6 / dve, avec b = c + 2x et a = c + x + y√3.
    let mut c = -(3. * x + t.root3 * y) / 3. + (-t.el6 / t.dve).atan();
    for _ in 0..8 {
        let (ta, tb, tc) = ((c + x + t.root3 * y).tan(), (c + 2. * x).tan(), c.tan());
        let step = (ta + tb + tc + 3. * t.el6 / t.dve) / (3. + ta * ta + tb * tb + tc * tc);
        c -= step;
        if step.abs() < 1e-14 {
            break;
        }
    }
    let yp = ((c + x + t.root3 * y).tan() * t.dve + t.el6) * t.root3 / 2.;
    let xp = (c + 2. * x).tan() * t.dve + yp / t.root3 + t.el6;

    let p = [xp / t.z, yp / t.z, 1.];
    let norm = p.iter().map(|c| c * c).sum::<f64>().sqrt();
    // La rotation est orthogonale : on applique sa transposée.
    let v: Vec3 = std::array::from_fn(|i| (0..3).map(|k| face.rotation[k][i] * p[k]).sum::<f64>() / norm);
    Some([v[1].atan2(v[0]).to_degrees(), 90. - v[2].clamp(-1., 1.).acos().to_degrees()])
}

/// X, Z en blocs -> longitude, latitude.
pub fn to_geo(x: f64, z: f64) -> Option<[f64; 2]> {
    // Vérifié par la projection directe ; sinon on retombe sur la méthode itérative.
    if let Some([lon, lat]) = inverse(x, z)
        && let Some(p) = from_geo(lon, lat)
        && (x - p[0]).abs().max((z - p[1]).abs()) < 1e-4
    {
        return Some([lon, lat]);
    }
    to_geo_newton(x, z)
}
