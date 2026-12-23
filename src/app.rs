//! Fenêtre principale.

use crate::map::{Layer, Map, Marker};
use crate::progress::Report;
use crate::{Result, build, ign, minecraft, palette, paths, schem};
use eframe::egui::{self, Color32, RichText};
use mc_exporter::preview::{self, Camera, PreviewMesh};
use mc_exporter::registry::Registry;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Surface au-delà de laquelle l'aperçu 3D risque de saturer la mémoire.
const PREVIEW_COLUMNS: usize = 1600 * 1600;

/// Limites de hauteur d'un monde sans datapack.
const VANILLA: (i32, i32) = (-64, 319);
const ORANGE: Color32 = Color32::from_rgb(240, 180, 90);
const GREEN: Color32 = Color32::from_rgb(120, 200, 120);
const RED: Color32 = Color32::from_rgb(255, 123, 114);

/// Résultat d'une génération, écrit dans `path`.
pub struct Generated {
    pub path: PathBuf,
    pub min: [i32; 3],
    pub size: [usize; 3],
    pub buildings: Vec<build::Building>,
    pub trees: usize,
    pub warnings: Vec<String>,
    pub seconds: f64,
}

pub fn generate(
    zone: &[[f64; 2]],
    y_offset: i32,
    reg: Option<&Registry>,
    path: &Path,
    trees: bool,
    report: Report,
) -> Result<Generated> {
    let start = Instant::now();
    report("Couleurs des blocs du jeu", "");
    let mut catalog = reg.map(palette::catalog).transpose()?;
    if let Some(c) = catalog.as_mut().filter(|_| !trees) {
        c.trees = None;
    }
    let scene = build::build(zone, y_offset, catalog.as_ref(), report)?;
    report("Écriture du .schem", "");
    let (y0, y1) = scene.y_range();
    let mut data = Vec::new();
    schem::write(&scene, reg.and_then(|r| r.assets.jar_data_version()), &mut data)?;
    ign::save(path, &data)?;

    let mut warnings = scene.warnings;
    if reg.is_none() {
        warnings.push("Sol en herbe : sans Minecraft, pas de palette de blocs. Télécharge-le puis régénère.".into());
    }
    if y0 < VANILLA.0 || y1 > VANILLA.1 {
        warnings.push(format!("Y de {y0} à {y1} : dépasse un monde vanilla, il faut un décalage ou un datapack."));
    }
    if scene.ignored > 0 {
        warnings.push(format!("{} emprise(s) ignorée(s) : moins de 1,5 m de haut sur le LiDAR.", scene.ignored));
    }
    Ok(Generated {
        path: path.to_path_buf(),
        min: [scene.x0, y0, scene.z0],
        size: [scene.width, (y1 - y0 + 1) as usize, scene.length],
        buildings: scene.buildings,
        trees: scene.trees.count,
        warnings,
        seconds: start.elapsed().as_secs_f64(),
    })
}

/// Une ligne de la liste d'avancement ; `seconds` est connu une fois l'étape finie.
struct Step {
    title: String,
    detail: String,
    start: Instant,
    seconds: Option<f64>,
}

enum Message {
    /// Étape en cours et son détail.
    Step(String, String),
    Place([f64; 2]),
    Generated(Generated),
    Mesh(Arc<PreviewMesh>),
    Failed(String),
    Done,
}

struct App {
    map: Map,
    search: String,
    y_offset: i32,
    trees: bool,
    view_3d: bool,
    camera: Camera,
    mesh: Option<Arc<PreviewMesh>>,
    generation: u64,
    result: Option<Generated>,
    registry: Arc<Mutex<Option<Arc<Registry>>>>,
    has_jar: bool,
    job: Option<Receiver<Message>>,
    steps: Vec<Step>,
    /// Octets reçus au début du travail, puis relevés des dernières secondes.
    base: u64,
    flow: VecDeque<(Instant, u64)>,
    error: Option<String>,
    saved: Option<String>,
}

/// Ouvre la fenêtre. Si une zone est donnée, elle est générée tout de suite.
pub fn run(zone: Vec<[f64; 2]>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("TerraGen")
            .with_inner_size([1280., 820.])
            .with_min_inner_size([860., 540.]),
        // Tampon de profondeur de l'aperçu 3D.
        depth_buffer: 32,
        ..Default::default()
    };
    eframe::run_native(
        "terragen",
        options,
        Box::new(move |cc| {
            preview::init(cc.wgpu_render_state.as_ref().ok_or("carte graphique non prise en charge")?);
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            let mut app = App {
                map: Map::new(&cc.egui_ctx),
                search: String::new(),
                y_offset: 0,
                trees: true,
                view_3d: false,
                camera: Camera::new(16.),
                mesh: None,
                generation: 0,
                result: None,
                registry: Arc::default(),
                has_jar: minecraft::find_jar().is_some(),
                job: None,
                steps: Vec::new(),
                base: 0,
                flow: VecDeque::new(),
                error: None,
                saved: None,
            };
            if zone.len() >= 3 {
                app.map.points = zone;
                app.generate(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}

impl App {
    /// Lance un travail en arrière-plan ; ses messages sont lus par `poll`.
    fn start(
        &mut self,
        ctx: &egui::Context,
        step: &'static str,
        work: impl FnOnce(&(dyn Fn(Message) + Sync)) -> Result<()> + Send + 'static,
    ) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.job = Some(rx);
        self.steps.clear();
        self.base = ign::traffic().0;
        self.flow.clear();
        self.advance(step.into(), String::new());
        self.error = None;
        std::thread::spawn(move || {
            let send = |m| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            if let Err(e) = work(&send) {
                send(Message::Failed(e.to_string()));
            }
            send(Message::Done);
        });
    }

    fn advance(&mut self, title: String, detail: String) {
        if let Some(last) = self.steps.last_mut() {
            if last.title == title {
                last.detail = detail;
                return;
            }
            last.seconds = Some(last.start.elapsed().as_secs_f64());
        }
        self.steps.push(Step { title, detail, start: Instant::now(), seconds: None });
    }

    fn progress(&self, ui: &mut egui::Ui) {
        for s in &self.steps {
            ui.horizontal(|ui| match s.seconds {
                Some(t) => {
                    ui.colored_label(GREEN, "✔");
                    ui.weak(format!("{} ({t:.1} s)", s.title));
                }
                None if self.job.is_some() => {
                    ui.spinner();
                    ui.label(RichText::new(format!("{} ({:.0} s)", s.title, s.start.elapsed().as_secs_f64())).strong());
                }
                None => {
                    ui.colored_label(RED, "✖");
                    ui.label(&s.title);
                }
            });
            if s.seconds.is_none() && !s.detail.is_empty() {
                ui.indent("detail", |ui| ui.label(&s.detail));
            }
        }
    }

    /// Volume reçu et débit, tant qu'un téléchargement est en cours.
    fn network(&mut self, ui: &mut egui::Ui) {
        let (received, active) = ign::traffic();
        let now = Instant::now();
        self.flow.push_back((now, received));
        while self.flow.len() > 2 && now - self.flow[1].0 > Duration::from_secs(4) {
            self.flow.pop_front();
        }
        if active == 0 {
            return;
        }
        let (start, before) = self.flow[0];
        let speed = (received - before) as f64 / (now - start).as_secs_f64().max(1.) / 1e6;
        let speed = if speed < 0.005 { "en attente du serveur".into() } else { format!("{speed:.2} Mo/s") };
        ui.weak(format!("Réseau : {:.1} Mo reçus, {speed}", (received - self.base) as f64 / 1e6));
    }

    fn poll(&mut self) {
        let Some(rx) = self.job.take() else { return };
        let mut running = true;
        loop {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Ok(Message::Step(title, detail)) => self.advance(title, detail),
                Ok(Message::Place(at)) => {
                    self.map.go_to(at);
                    self.view_3d = false;
                }
                Ok(Message::Generated(g)) => {
                    self.map.markers = g.buildings.iter().map(marker).collect();
                    self.result = Some(g);
                }
                Ok(Message::Mesh(m)) => {
                    self.camera = Camera::new(m.radius);
                    self.mesh = Some(m);
                    self.generation += 1;
                    self.has_jar = true;
                    self.view_3d = true;
                }
                Ok(Message::Failed(e)) => self.error = Some(e),
                Ok(Message::Done) => {
                    running = false;
                    // Après une erreur, l'étape fautive reste ouverte pour qu'on la voie.
                    if let (None, Some(last)) = (&self.error, self.steps.last_mut()) {
                        last.seconds = Some(last.start.elapsed().as_secs_f64());
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if running {
                        self.error = Some("erreur interne pendant le calcul".into());
                    }
                    running = false;
                    break;
                }
            }
        }
        if running {
            self.job = Some(rx);
        }
    }

    fn generate(&mut self, ctx: &egui::Context) {
        let (zone, y_offset, registry) = (self.map.points.clone(), self.y_offset, self.registry.clone());
        let trees = self.trees;
        self.result = None;
        self.mesh = None;
        self.saved = None;
        self.map.markers.clear();
        self.start(ctx, "Lecture des textures du jeu", move |send| {
            let path = paths::cache_dir().join("dernier.schem");
            let reg = minecraft::find_jar().map(|jar| registry_of(send, &registry, &jar)).transpose()?;
            let report = |step: &str, detail: &str| send(Message::Step(step.into(), detail.into()));
            let mut generated = generate(&zone, y_offset, reg.as_deref(), &path, trees, &report)?;
            let preview = generated.size[0] * generated.size[2] <= PREVIEW_COLUMNS;
            if !preview {
                generated.warnings.push("Zone très grande : pas d'aperçu 3D, le .schem est complet.".into());
            }
            send(Message::Generated(generated));
            match reg.filter(|_| preview) {
                Some(reg) => show_mesh(send, &reg, &path),
                None => Ok(()),
            }
        });
    }

    fn save(&mut self) {
        let Some(result) = &self.result else { return };
        let name = format!("bte_{}_{}.schem", result.min[0], result.min[2]);
        let dialog = rfd::FileDialog::new().set_file_name(name).add_filter("Schematic", &["schem"]);
        if let Some(target) = dialog.save_file() {
            match std::fs::copy(&result.path, &target) {
                Ok(_) => self.saved = Some(format!("Enregistré : {}", target.display())),
                Err(e) => self.error = Some(format!("Enregistrement impossible : {e}")),
            }
        }
    }

    fn panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let busy = self.job.is_some();
        ui.add_space(8.);
        ui.label("Adresse ou lat, lon");
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut self.search).desired_width(200.));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let click = ui.add_enabled(!busy, egui::Button::new("Aller")).clicked();
            if (enter || click) && !busy && !self.search.trim().is_empty() {
                let query = self.search.trim().to_string();
                self.start(&ctx, "Recherche de l'adresse", move |send| {
                    send(Message::Place(ign::locate(&query)?));
                    Ok(())
                });
            }
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.map.layer, Layer::Photo, "Photo aérienne");
            ui.selectable_value(&mut self.map.layer, Layer::Plan, "Plan IGN");
        });
        ui.separator();

        ui.label(RichText::new("Zone").strong());
        ui.label("Clic : ajouter un coin. Glisser un coin : le déplacer. Clic droit : le supprimer.");
        ui.horizontal(|ui| {
            if ui.button("Annuler le dernier").clicked() {
                self.map.points.pop();
            }
            if ui.button("Effacer").clicked() {
                self.map.points.clear();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Décalage Y de ta map");
            ui.add(egui::DragValue::new(&mut self.y_offset).range(-9000..=9000));
        });
        ui.checkbox(&mut self.trees, "Planter les arbres");
        ui.add_space(6.);
        let ready = !busy && self.map.points.len() >= 3;
        if ui.add_enabled(ready, egui::Button::new(RichText::new("Générer").size(17.))).clicked() {
            self.generate(&ctx);
        }
        if self.job.is_some() {
            self.progress(ui);
            self.network(ui);
            // Les chronomètres avancent même quand le calcul n'a rien de neuf à dire.
            ctx.request_repaint_after(Duration::from_millis(200));
        } else if self.error.is_some() {
            self.progress(ui);
        } else if self.steps.len() > 1 {
            ui.collapsing("Détail du calcul", |ui| self.progress(ui));
        }
        if let Some(e) = &self.error {
            ui.colored_label(RED, e);
        }

        let Some(r) = &self.result else { return };
        ui.separator();
        ui.label(RichText::new(format!("{} bâtiments, {} arbres", r.buildings.len(), r.trees)).strong());
        ui.label(format!("{} × {} × {} blocs, en {:.1} s", r.size[0], r.size[1], r.size[2], r.seconds));
        ui.label(format!("Coin minimum : {} {} {}", r.min[0], r.min[1], r.min[2]));
        for w in &r.warnings {
            ui.colored_label(ORANGE, w);
        }
        let doubts = r.buildings.iter().filter(|b| b.doubtful()).count();
        if doubts > 0 {
            ui.colored_label(ORANGE, format!("{doubts} hauteur(s) à vérifier, cerclées en orange sur la carte."));
        }
        ui.add_space(6.);
        let path = r.path.clone();
        if ui.add_enabled(!busy, egui::Button::new("Enregistrer le .schem…")).clicked() {
            self.save();
        }
        if let Some(s) = &self.saved {
            ui.label(s);
        }
        ui.add_space(6.);
        ui.label("Dans WorldEdit, après //schem load :");
        let command = "//paste -o -m !structure_void";
        if ui.button(RichText::new(command).monospace()).on_hover_text("Cliquer pour copier").clicked() {
            ctx.copy_text(command.into());
        }

        if !self.has_jar {
            ui.separator();
            ui.label("Minecraft n'est pas installé ici : l'aperçu 3D a besoin de ses textures.");
            if ui.add_enabled(!busy, egui::Button::new("Télécharger depuis Mojang (environ 45 Mo)")).clicked() {
                let registry = self.registry.clone();
                self.start(&ctx, "Téléchargement de Minecraft", move |send| {
                    let jar = minecraft::download_jar()?;
                    show_mesh(send, &*registry_of(send, &registry, &jar)?, &path)
                });
            }
        }
    }
}

fn registry_of(
    send: &(dyn Fn(Message) + Sync),
    slot: &Mutex<Option<Arc<Registry>>>,
    jar: &Path,
) -> Result<Arc<Registry>> {
    let mut slot = slot.lock().map_err(|_| "textures indisponibles")?;
    if slot.is_none() {
        send(Message::Step("Lecture des textures du jeu".into(), String::new()));
        *slot = Some(minecraft::load_registry(jar)?);
    }
    Ok(slot.clone().unwrap())
}

fn show_mesh(send: &(dyn Fn(Message) + Sync), reg: &Registry, path: &Path) -> Result<()> {
    let report = |step: &str, detail: &str| send(Message::Step(step.into(), detail.into()));
    send(Message::Mesh(minecraft::mesh(reg, path, &report)?));
    Ok(())
}

fn marker(b: &build::Building) -> Marker {
    let mut text = format!("{:.1} m du sol à la gouttière", b.gutter - b.ground);
    if let Some(r) = b.reference {
        text += &format!("\nGouttière : LiDAR {:.1} m, BD TOPO {r:.1} m", b.gutter);
    }
    Marker { at: b.center, color: schem::RGB[b.color as usize], doubt: b.doubtful(), text }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        egui::Panel::right("reglages").default_size(300.).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.panel(ui));
        });
        egui::Panel::top("vues").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.view_3d, false, "Carte");
                ui.add_enabled_ui(self.mesh.is_some(), |ui| {
                    ui.selectable_value(&mut self.view_3d, true, "Aperçu 3D");
                });
                if self.view_3d {
                    ui.separator();
                    ui.weak("Glisser : tourner. Clic droit : déplacer. Molette : zoomer. Double-clic : recentrer.");
                }
            });
        });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if self.view_3d && self.mesh.is_some() {
                let rect = ui.available_rect_before_wrap();
                ui.painter().rect_filled(rect, 0., Color32::from_rgb(128, 170, 220));
                preview::show(ui, rect, &mut self.camera, &self.mesh, self.generation, None);
            } else {
                self.map.show(ui);
            }
        });
    }
}
