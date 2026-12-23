//! Carte IGN glissante : déplacement, zoom et dessin de la sélection.

use crate::net::{self, Kind};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

const TILE: f64 = 256.;
const MAX_NATIVE: u32 = 19;
const MAX_TILES: usize = 400;
const GREEN: Color32 = Color32::from_rgb(143, 214, 106);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    Photo,
    Plan,
}

type Key = (Layer, u32, u32, u32);

struct Tile {
    texture: Option<egui::TextureHandle>,
    used: u64,
}

/// Repère posé sur un bâtiment généré.
pub struct Marker {
    pub at: [f64; 2],
    pub color: [u8; 3],
    pub doubt: bool,
    pub text: String,
}

pub struct Map {
    /// Centre en Web Mercator, normalisé entre 0 et 1.
    center: [f64; 2],
    zoom: f64,
    pub layer: Layer,
    /// Sommets de la sélection, en longitude / latitude.
    pub points: Vec<[f64; 2]>,
    pub markers: Vec<Marker>,
    dragged: Option<usize>,
    tiles: HashMap<Key, Tile>,
    frame: u64,
    ask: Sender<Key>,
    loaded: Receiver<(Key, Option<egui::ColorImage>)>,
}

fn to_unit([lon, lat]: [f64; 2]) -> [f64; 2] {
    [(lon + 180.) / 360., (1. - lat.to_radians().tan().asinh() / PI) / 2.]
}

fn from_unit([x, y]: [f64; 2]) -> [f64; 2] {
    [x * 360. - 180., (PI * (1. - 2. * y)).sinh().atan().to_degrees()]
}

fn load((layer, z, x, y): Key) -> Option<egui::ColorImage> {
    let (name, format) = match layer {
        Layer::Photo => ("ORTHOIMAGERY.ORTHOPHOTOS", "jpeg"),
        Layer::Plan => ("GEOGRAPHICALGRIDSYSTEMS.PLANIGNV2", "png"),
    };
    let url = format!(
        "https://data.geopf.fr/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER={name}&STYLE=normal\
         &FORMAT=image/{format}&TILEMATRIXSET=PM&TILEMATRIX={z}&TILEROW={y}&TILECOL={x}"
    );
    let data = net::fetch(&url, Kind::Image).ok()?;
    let img = image::load_from_memory(&data).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img))
}

impl Map {
    pub fn new(ctx: &egui::Context) -> Map {
        let (ask, queue) = channel::<Key>();
        let (done, loaded) = channel();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..6 {
            let (queue, done, ctx) = (queue.clone(), done.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let Ok(key) = queue.lock().unwrap().recv() else { return };
                    if done.send((key, load(key))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Map {
            center: to_unit([2.3395, 48.8868]),
            zoom: 18.,
            layer: Layer::Photo,
            points: Vec::new(),
            markers: Vec::new(),
            dragged: None,
            tiles: HashMap::new(),
            frame: 0,
            ask,
            loaded,
        }
    }

    pub fn go_to(&mut self, at: [f64; 2]) {
        self.center = to_unit(at);
        self.zoom = 18.;
    }

    fn scale(&self) -> f64 {
        TILE * self.zoom.exp2()
    }

    fn to_screen(&self, rect: Rect, u: [f64; 2]) -> Pos2 {
        let s = self.scale();
        rect.center() + vec2(((u[0] - self.center[0]) * s) as f32, ((u[1] - self.center[1]) * s) as f32)
    }

    fn to_map(&self, rect: Rect, p: Pos2) -> [f64; 2] {
        let (d, s) = (p - rect.center(), self.scale());
        [self.center[0] + d.x as f64 / s, self.center[1] + d.y as f64 / s]
    }

    fn draw_tiles(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect) {
        self.frame += 1;
        for (key, image) in self.loaded.try_iter() {
            let texture = image.map(|i| ctx.load_texture("tuile", i, egui::TextureOptions::LINEAR));
            self.tiles.insert(key, Tile { texture, used: self.frame });
        }
        let level = (self.zoom.round() as u32).min(MAX_NATIVE);
        // Le niveau du dessous sert de fond pendant le chargement.
        for z in [level.saturating_sub(2), level] {
            let n = (z as f64).exp2();
            let cell = |v: f64| (v * n).floor().clamp(0., n - 1.) as u32;
            let (a, b) = (self.to_map(rect, rect.min), self.to_map(rect, rect.max));
            for y in cell(a[1])..=cell(b[1]) {
                for x in cell(a[0])..=cell(b[0]) {
                    let key = (self.layer, z, x, y);
                    if !self.tiles.contains_key(&key) {
                        let _ = self.ask.send(key);
                    }
                    let tile = self.tiles.entry(key).or_insert(Tile { texture: None, used: 0 });
                    tile.used = self.frame;
                    if let Some(id) = tile.texture.as_ref().map(|t| t.id()) {
                        let corner = |x: u32, y: u32| self.to_screen(rect, [x as f64 / n, y as f64 / n]);
                        let full = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
                        painter.image(id, Rect::from_min_max(corner(x, y), corner(x + 1, y + 1)), full, Color32::WHITE);
                    }
                }
            }
        }
        if self.tiles.len() > MAX_TILES {
            let frame = self.frame;
            self.tiles.retain(|_, t| t.used == frame);
        }
    }

    /// Affiche la carte. Renvoie vrai si la sélection a changé.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        let rect = response.rect;
        let mut changed = false;

        let pointer = response.hover_pos();
        let screen: Vec<Pos2> = self.points.iter().map(|p| self.to_screen(rect, to_unit(*p))).collect();
        let near = |p: Pos2| screen.iter().position(|s| s.distance(p) < 10.);

        if response.drag_started_by(egui::PointerButton::Primary) {
            self.dragged = ui.input(|i| i.pointer.press_origin()).and_then(near);
        }
        if response.dragged() {
            match (self.dragged, response.interact_pointer_pos()) {
                (Some(i), Some(p)) if i < self.points.len() => {
                    self.points[i] = from_unit(self.to_map(rect, p));
                    changed = true;
                }
                _ => {
                    let (d, s) = (response.drag_delta(), self.scale());
                    self.center[0] = (self.center[0] - d.x as f64 / s).clamp(0., 1.);
                    self.center[1] = (self.center[1] - d.y as f64 / s).clamp(0., 1.);
                }
            }
        }
        if response.drag_stopped() {
            self.dragged = None;
        }
        if let Some(p) = pointer {
            if response.clicked() && near(p).is_none() {
                self.points.push(from_unit(self.to_map(rect, p)));
                changed = true;
            }
            if let Some(i) = near(p).filter(|_| response.secondary_clicked()) {
                self.points.remove(i);
                changed = true;
            }
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0. {
                // Le point sous le curseur ne bouge pas pendant le zoom.
                let fixed = self.to_map(rect, p);
                self.zoom = (self.zoom + scroll as f64 / 150.).clamp(5., 21.);
                let moved = self.to_map(rect, p);
                self.center = [self.center[0] + fixed[0] - moved[0], self.center[1] + fixed[1] - moved[1]];
            }
        }

        self.draw_tiles(ui.ctx(), &painter, rect);

        let screen: Vec<Pos2> = self.points.iter().map(|p| self.to_screen(rect, to_unit(*p))).collect();
        if screen.len() > 1 {
            painter.add(egui::Shape::closed_line(screen.clone(), Stroke::new(3., GREEN)));
        }
        for p in &screen {
            painter.circle(*p, 6., Color32::from_gray(25), Stroke::new(3., GREEN));
        }
        let mut hint = None;
        for m in &self.markers {
            let p = self.to_screen(rect, to_unit(m.at));
            let [r, g, b] = m.color;
            let stroke = if m.doubt {
                Stroke::new(4., Color32::from_rgb(255, 154, 46))
            } else {
                Stroke::new(1.5, Color32::WHITE)
            };
            painter.circle(p, 8., Color32::from_rgb(r, g, b), stroke);
            if pointer.is_some_and(|c| c.distance(p) < 10.) {
                hint = Some(&m.text);
            }
        }
        painter.text(
            rect.right_bottom() - Vec2::splat(6.),
            egui::Align2::RIGHT_BOTTOM,
            "© IGN",
            egui::FontId::proportional(12.),
            Color32::WHITE,
        );
        if let Some(text) = hint {
            response.on_hover_text_at_pointer(text);
        }
        changed
    }
}
