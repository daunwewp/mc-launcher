#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod downloader;
pub mod java;
pub mod models;
pub mod modrinth;
pub mod mrpack;
pub mod runner;

use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Rect, Stroke, Vec2};
use models::{InstanceConfig, LauncherPaths, LauncherSettings, LoaderType, ManifestVersion};
use modrinth::{InstalledMod, ModHit};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use tokio::runtime::Runtime;

#[derive(PartialEq, Clone, Copy)]
enum ActiveTab {
    Overview,
    Mods,
    Screenshots,
    Console,
}

#[derive(PartialEq, Clone, Copy)]
enum SelectedLoaderChoice {
    Vanilla,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
}

impl SelectedLoaderChoice {
    fn label(&self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla (без модов)",
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::NeoForge => "NeoForge",
            Self::Forge => "Forge",
        }
    }
}

enum UiEvent {
    Log(String),
    VersionsLoaded(Vec<ManifestVersion>),
    LoaderVersionsLoaded(Vec<String>),
    LaunchFinished,
    ModsSearched(Vec<ModHit>),
    ModInstalled { project_id: String, files: Vec<String> },
    ModInstallFailed { project_id: String, error: String },
    MrpackImported(InstanceConfig),
    ImageLoaded { key: String, image: egui::ColorImage },
    ImageFailed { key: String },
}

fn setup_custom_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    let ui_candidates = [
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/Inter-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "C:/Windows/Fonts/segoeui.ttf",
    ];
    for path in ui_candidates {
        if let Ok(data) = std::fs::read(path) {
            fonts.font_data.insert("custom_ui".to_owned(), std::sync::Arc::new(egui::FontData::from_owned(data)));
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                fam.insert(0, "custom_ui".to_owned());
            }
            break;
        }
    }

    let mono_candidates = [
        "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "C:/Windows/Fonts/consola.ttf",
    ];
    for path in mono_candidates {
        if let Ok(data) = std::fs::read(path) {
            fonts.font_data.insert("custom_mono".to_owned(), std::sync::Arc::new(egui::FontData::from_owned(data)));
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                fam.insert(0, "custom_mono".to_owned());
            }
            break;
        }
    }

    ctx.set_fonts(fonts);
}

fn loader_palette(loader: &LoaderType) -> (Color32, Color32, Color32) {
    match loader {
        LoaderType::Vanilla => (
            Color32::from_rgb(46, 229, 118),
            Color32::from_rgb(18, 148, 92),
            Color32::from_rgb(14, 48, 38),
        ),
        LoaderType::Fabric { .. } => (
            Color32::from_rgb(235, 206, 152),
            Color32::from_rgb(166, 132, 78),
            Color32::from_rgb(48, 40, 28),
        ),
        LoaderType::Quilt { .. } => (
            Color32::from_rgb(192, 132, 252),
            Color32::from_rgb(126, 58, 242),
            Color32::from_rgb(38, 22, 66),
        ),
        LoaderType::NeoForge { .. } => (
            Color32::from_rgb(251, 146, 60),
            Color32::from_rgb(217, 70, 23),
            Color32::from_rgb(56, 26, 18),
        ),
        LoaderType::Forge { .. } => (
            Color32::from_rgb(96, 165, 250),
            Color32::from_rgb(37, 99, 235),
            Color32::from_rgb(20, 34, 64),
        ),
    }
}

fn draw_h_gradient(painter: &egui::Painter, rect: Rect, left: Color32, right: Color32) {
    let mut mesh = egui::Mesh::default();
    let steps = 28;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = egui::lerp(rect.left()..=rect.right(), t);
        let col = Color32::from_rgba_unmultiplied(
            egui::lerp(left.r() as f32..=right.r() as f32, t) as u8,
            egui::lerp(left.g() as f32..=right.g() as f32, t) as u8,
            egui::lerp(left.b() as f32..=right.b() as f32, t) as u8,
            egui::lerp(left.a() as f32..=right.a() as f32, t) as u8,
        );
        mesh.colored_vertex(Pos2::new(x, rect.top()), col);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), col);
        if i < steps {
            let idx = (i * 2) as u32;
            mesh.add_triangle(idx, idx + 1, idx + 2);
            mesh.add_triangle(idx + 1, idx + 3, idx + 2);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn draw_v_gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    let steps = 20;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let y = egui::lerp(rect.top()..=rect.bottom(), t);
        let col = Color32::from_rgba_unmultiplied(
            egui::lerp(top.r() as f32..=bottom.r() as f32, t) as u8,
            egui::lerp(top.g() as f32..=bottom.g() as f32, t) as u8,
            egui::lerp(top.b() as f32..=bottom.b() as f32, t) as u8,
            egui::lerp(top.a() as f32..=bottom.a() as f32, t) as u8,
        );
        mesh.colored_vertex(Pos2::new(rect.left(), y), col);
        mesh.colored_vertex(Pos2::new(rect.right(), y), col);
        if i < steps {
            let idx = (i * 2) as u32;
            mesh.add_triangle(idx, idx + 1, idx + 2);
            mesh.add_triangle(idx + 1, idx + 3, idx + 2);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn draw_iso_block(painter: &egui::Painter, center: Pos2, radius: f32, top_col: Color32) {
    let dx = radius * 0.866;
    let dy = radius * 0.5;

    let top = Pos2::new(center.x, center.y - radius);
    let mid = center;
    let left_top = Pos2::new(center.x - dx, center.y - dy);
    let right_top = Pos2::new(center.x + dx, center.y - dy);
    let left_bot = Pos2::new(center.x - dx, center.y + dy);
    let right_bot = Pos2::new(center.x + dx, center.y + dy);
    let bot = Pos2::new(center.x, center.y + radius);

    painter.add(egui::Shape::convex_polygon(
        vec![top, right_top, mid, left_top],
        top_col,
        Stroke::NONE,
    ));

    let left_col = Color32::from_rgb(126, 88, 58);
    painter.add(egui::Shape::convex_polygon(
        vec![left_top, mid, bot, left_bot],
        left_col,
        Stroke::NONE,
    ));

    let right_col = Color32::from_rgb(92, 62, 40);
    painter.add(egui::Shape::convex_polygon(
        vec![mid, right_top, right_bot, bot],
        right_col,
        Stroke::NONE,
    ));

    let grass_edge = radius * 0.28;
    let l_edge_1 = Pos2::new(left_top.x, left_top.y + grass_edge);
    let m_edge = Pos2::new(mid.x, mid.y + grass_edge);
    let r_edge_1 = Pos2::new(right_top.x, right_top.y + grass_edge);

    let side_grass_l = Color32::from_rgb(
        (top_col.r() as f32 * 0.82) as u8,
        (top_col.g() as f32 * 0.82) as u8,
        (top_col.b() as f32 * 0.82) as u8,
    );
    let side_grass_r = Color32::from_rgb(
        (top_col.r() as f32 * 0.65) as u8,
        (top_col.g() as f32 * 0.65) as u8,
        (top_col.b() as f32 * 0.65) as u8,
    );

    painter.add(egui::Shape::convex_polygon(
        vec![left_top, mid, m_edge, l_edge_1],
        side_grass_l,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![mid, right_top, r_edge_1, m_edge],
        side_grass_r,
        Stroke::NONE,
    ));
}

fn draw_hero_banner(painter: &egui::Painter, rect: Rect, accent: Color32, deep: Color32, time: f64) {
    let clipped = painter.with_clip_rect(rect);
    draw_v_gradient(&clipped, rect, deep, Color32::from_rgb(13, 16, 24));
    draw_h_gradient(
        &clipped,
        rect,
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 45),
        Color32::from_rgba_unmultiplied(15, 19, 30, 10),
    );

    for i in 0..18 {
        let fx = ((i * 73 + 19) % 100) as f32 / 100.0;
        let fy = ((i * 41 + 7) % 65) as f32 / 100.0;
        let blink = ((time * 2.2 + i as f64 * 1.3).sin() * 0.5 + 0.5) as f32;
        let alpha = (35.0 + blink * 110.0) as u8;
        let pos = Pos2::new(rect.left() + rect.width() * fx, rect.top() + rect.height() * fy);
        clipped.rect_filled(
            Rect::from_min_size(pos, Vec2::splat(2.5)),
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
        );
    }

    for c_idx in 0..4 {
        let speed = 12.0 + (c_idx as f32) * 4.0;
        let cw = 72.0 + (c_idx as f32) * 18.0;
        let ch = 12.0 + (c_idx % 2) as f32 * 4.0;
        let span = rect.width() + cw + 40.0;
        let cx = rect.left() - cw + (((time as f32 * speed) + c_idx as f32 * 190.0) % span);
        let cy = rect.top() + 14.0 + (c_idx as f32) * 13.0;
        let cloud_rect = Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(cw, ch));
        clipped.rect_filled(
            cloud_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
        );
    }

    let base_y = rect.bottom();
    let far_w = 28.0_f32;
    let far_cols = (rect.width() / far_w) as i32 + 2;
    for fc in 0..far_cols {
        let t = fc as f32 / far_cols.max(1) as f32;
        if t < 0.22 { continue; }
        let hf = ((fc as f32 * 0.42 + 1.2).cos() * 0.5 + 0.5) * 0.65;
        let ch = rect.height() * (0.24 + hf * 0.45) * ((t - 0.22) / 0.78);
        let x = rect.left() + fc as f32 * far_w;
        let r = Rect::from_min_max(Pos2::new(x, base_y - ch), Pos2::new(x + far_w + 1.0, base_y));
        clipped.rect_filled(r, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(accent.r() / 5, accent.g() / 5, accent.b() / 5, 55));
    }
    let step_w = 22.0_f32;
    let cols = (rect.width() / step_w) as i32 + 2;
    for c in 0..cols {
        let t = c as f32 / cols.max(1) as f32;
        if t < 0.35 {
            continue;
        }
        let h_factor = ((c as f32 * 0.65).sin() * 0.5 + 0.5) * 0.55 + ((c as f32 * 0.25).cos() * 0.5 + 0.5) * 0.45;
        let col_h = rect.height() * (0.18 + h_factor * 0.48) * ((t - 0.35) / 0.65);
        let x = rect.left() + c as f32 * step_w;
        let m_rect = Rect::from_min_max(Pos2::new(x, base_y - col_h), Pos2::new(x + step_w + 1.0, base_y));
        clipped.rect_filled(
            m_rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(accent.r() / 3, accent.g() / 3, accent.b() / 3, 75),
        );
    }

    painter.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 95)),
        egui::StrokeKind::Inside,
    );
}

struct McLauncherApp {
    rt: Runtime,
    paths: LauncherPaths,
    settings: LauncherSettings,
    instances: Vec<InstanceConfig>,
    selected_idx: Option<usize>,

    logs: Vec<String>,
    is_running: bool,
    running_instance_id: Option<String>,
    session_started_at: Option<std::time::Instant>,
    active_tab: ActiveTab,
    tab_anim_epoch: f64,
    progress_state: Option<(usize, usize, String)>,
    theme_idx: usize,

    mod_query: String,
    mod_strict_filter: bool,
    mod_search_results: Vec<ModHit>,
    is_searching_mods: bool,
    installing_mods: HashSet<String>,
    is_importing_mrpack: bool,
    installed_mods: Vec<InstalledMod>,
    screenshots: Vec<std::path::PathBuf>,
    preview_screenshot: Option<std::path::PathBuf>,

    textures: HashMap<String, egui::TextureHandle>,
    loading_textures: HashSet<String>,
    failed_textures: HashSet<String>,
    avatar_fetched_name: String,
    avatar_last_edit: f64,

    show_create_modal: bool,
    new_name: String,
    version_search: String,
    only_releases: bool,
    all_versions: Vec<ManifestVersion>,
    selected_mc_ver: String,
    loader_choice: SelectedLoaderChoice,
    is_loading_loader_vers: bool,
    loader_versions: Vec<String>,
    selected_loader_ver: String,

    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
}

impl McLauncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
setup_custom_fonts(&cc.egui_ctx);
let mut v = egui::Visuals::dark();
v.panel_fill = Color32::from_rgb(10, 12, 18);
v.window_fill = Color32::from_rgb(17, 20, 30);
v.extreme_bg_color = Color32::from_rgb(8, 10, 15);
v.faint_bg_color = Color32::from_rgb(22, 26, 38);
v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(34, 40, 58));
v.widgets.inactive.bg_fill = Color32::from_rgb(24, 29, 42);
v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 72));
v.widgets.hovered.bg_fill = Color32::from_rgb(34, 41, 60);
v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(82, 102, 148));
v.widgets.active.bg_fill = Color32::from_rgb(44, 53, 76);
let r = CornerRadius::same(10);
v.window_corner_radius = CornerRadius::same(16);
v.widgets.noninteractive.corner_radius = r;
v.widgets.inactive.corner_radius = r;
v.widgets.hovered.corner_radius = r;
v.widgets.active.corner_radius = r;
cc.egui_ctx.set_visuals(v);
let mut s = (*cc.egui_ctx.style()).clone();
s.spacing.item_spacing = Vec2::new(10.0, 8.0);
s.spacing.button_padding = Vec2::new(14.0, 8.0);
cc.egui_ctx.set_style(s);
let rt = Runtime::new().expect("Не удалось создать Tokio Runtime");
let paths = LauncherPaths::new().expect("Не удалось инициализировать пути");
let _ = fs::create_dir_all(paths.instances_dir());
let settings = Self::load_settings(&paths);
let (tx, rx) = mpsc::channel();
let instances = Self::load_instances(&paths);
let selected_idx = if instances.is_empty() {
None
} else if let Some(ref last_id) = settings.last_instance_id {
instances.iter().position(|i| &i.id == last_id).or(Some(0))
} else {
Some(0)
};
let mut app = Self {
rt,
paths,
settings,
instances,
selected_idx,
logs: vec!["Лаунчер готов к работе.".to_string()],
is_running: false,
            running_instance_id: None,
            session_started_at: None,
active_tab: ActiveTab::Overview,
tab_anim_epoch: 0.0,
            progress_state: None,
            theme_idx: 0,
mod_query: String::new(),
mod_strict_filter: true,
mod_search_results: Vec::new(),
is_searching_mods: false,
installing_mods: HashSet::new(),
is_importing_mrpack: false,
installed_mods: Vec::new(),
            screenshots: Vec::new(),
            preview_screenshot: None,
textures: HashMap::new(),
loading_textures: HashSet::new(),
failed_textures: HashSet::new(),
avatar_fetched_name: String::new(),
avatar_last_edit: -10.0,
show_create_modal: false,
new_name: "Новая сборка".to_string(),
version_search: String::new(),
only_releases: true,
all_versions: Vec::new(),
selected_mc_ver: "1.20.1".to_string(),
loader_choice: SelectedLoaderChoice::Vanilla,
is_loading_loader_vers: false,
loader_versions: Vec::new(),
selected_loader_ver: String::new(),
tx,
rx,
};
app.refresh_installed_mods();
        app.refresh_screenshots();
app.fetch_versions_bg();
app
}
fn load_settings(paths: &LauncherPaths) -> LauncherSettings {
fs::read_to_string(paths.settings_path())
.ok()
.and_then(|s| serde_json::from_str(&s).ok())
.unwrap_or_default()
}
fn save_settings(&self) {
if let Ok(json) = serde_json::to_string_pretty(&self.settings) {
let _ = fs::write(self.paths.settings_path(), json);
}
}
fn load_instances(paths: &LauncherPaths) -> Vec<InstanceConfig> {
let mut list = Vec::new();
if let Ok(entries) = fs::read_dir(paths.instances_dir()) {
for entry in entries.flatten() {
let cfg_path = entry.path().join("instance.json");
if let Ok(text) = fs::read_to_string(cfg_path) {
if let Ok(cfg) = serde_json::from_str::<InstanceConfig>(&text) {
list.push(cfg);
}
}
}
}
list.sort_by(|a, b| a.name.cmp(&b.name));
list
}
fn save_instance(&self, cfg: &InstanceConfig) {
let dir = self.paths.instance_dir(&cfg.id);
let _ = fs::create_dir_all(&dir);
if let Ok(json) = serde_json::to_string_pretty(cfg) {
let _ = fs::write(self.paths.instance_config_path(&cfg.id), json);
}
}
fn refresh_screenshots(&mut self) {
    self.screenshots.clear();
    if let Some(idx) = self.selected_idx {
        if let Some(cfg) = self.instances.get(idx) {
            let dir = self.paths.instance_game_dir(&cfg.id).join("screenshots");
            if let Ok(entries) = fs::read_dir(dir) {
                let mut list: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("png")).unwrap_or(false))
                    .collect();
                list.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
                self.screenshots = list;
            }
        }
    }
}

fn refresh_installed_mods(&mut self) {
if let Some(idx) = self.selected_idx {
if let Some(cfg) = self.instances.get(idx) {
let mods_dir = self.paths.instance_mods_dir(&cfg.id);
self.installed_mods = modrinth::list_installed_mods(&mods_dir);
return;
}
}
self.installed_mods.clear();
}
fn open_folder(path: &Path) {
let _ = fs::create_dir_all(path);
#[cfg(target_os = "windows")]
let _ = Command::new("explorer").arg(path).spawn();
#[cfg(target_os = "macos")]
let _ = Command::new("open").arg(path).spawn();
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
let _ = Command::new("xdg-open").arg(path).spawn();
}
fn request_image(&mut self, key: String, url: String) {
if self.textures.contains_key(&key) || self.loading_textures.contains(&key) || self.failed_textures.contains(&key) {
return;
}
self.loading_textures.insert(key.clone());
let tx = self.tx.clone();
self.rt.spawn(async move {
let res: anyhow::Result<egui::ColorImage> = async {
let bytes = reqwest::Client::builder()
.user_agent("daunwewp/mc-launcher/0.5.1")
.build()?
.get(&url)
.send()
.await?
.error_for_status()?
.bytes()
.await?;
let img = image::load_from_memory(&bytes)?;
let rgba = img.to_rgba8();
let size = [rgba.width() as usize, rgba.height() as usize];
Ok(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}.await;
match res {
Ok(image) => { let _ = tx.send(UiEvent::ImageLoaded { key, image }); }
Err(_) => { let _ = tx.send(UiEvent::ImageFailed { key }); }
}
});
}
fn fetch_versions_bg(&self) {
let tx = self.tx.clone();
self.rt.spawn(async move {
match downloader::fetch_mojang_versions().await {
Ok(vers) => { let _ = tx.send(UiEvent::VersionsLoaded(vers)); }
Err(e) => { let _ = tx.send(UiEvent::Log(format!("[Ошибка] Не удалось загрузить версии: {}", e))); }
}
});
}
fn fetch_loader_versions_bg(&mut self) {
self.loader_versions.clear();
self.selected_loader_ver.clear();
if self.loader_choice == SelectedLoaderChoice::Vanilla {
self.is_loading_loader_vers = false;
return;
}
self.is_loading_loader_vers = true;
let choice = self.loader_choice;
let mc_ver = self.selected_mc_ver.clone();
let tx = self.tx.clone();
self.rt.spawn(async move {
let res = match choice {
SelectedLoaderChoice::Vanilla => Ok(Vec::new()),
SelectedLoaderChoice::Fabric => downloader::fetch_fabric_versions(&mc_ver).await,
SelectedLoaderChoice::Quilt => downloader::fetch_quilt_versions(&mc_ver).await,
SelectedLoaderChoice::NeoForge => downloader::fetch_neoforge_versions(&mc_ver).await,
SelectedLoaderChoice::Forge => downloader::fetch_forge_versions(&mc_ver).await,
};
match res {
Ok(list) => { let _ = tx.send(UiEvent::LoaderVersionsLoaded(list)); }
Err(e) => {
let _ = tx.send(UiEvent::Log(format!("[Loader] Ошибка загрузки версий: {}", e)));
let _ = tx.send(UiEvent::LoaderVersionsLoaded(Vec::new()));
}
}
});
}
fn search_mods_bg(&mut self, mc_ver: String, loader: String) {
self.is_searching_mods = true;
let strict = self.mod_strict_filter;
let query = self.mod_query.trim().to_string();
let tx = self.tx.clone();
self.rt.spawn(async move {
match modrinth::search_mods(&query, &mc_ver, &loader, strict).await {
Ok(hits) => { let _ = tx.send(UiEvent::ModsSearched(hits)); }
Err(e) => {
let _ = tx.send(UiEvent::Log(format!("[Modrinth] Ошибка поиска: {:#}", e)));
let _ = tx.send(UiEvent::ModsSearched(Vec::new()));
}
}
});
}
fn install_mod_bg(&mut self, project_id: String, mc_ver: String, loader: String, instance_id: String) {
self.installing_mods.insert(project_id.clone());
let mods_dir = self.paths.instance_mods_dir(&instance_id);
let tx = self.tx.clone();
self.rt.spawn(async move {
match modrinth::install_mod_with_deps(&project_id, &mc_ver, &loader, &mods_dir).await {
Ok(files) => {
let _ = tx.send(UiEvent::ModInstalled { project_id, files });
}
Err(e) => {
let _ = tx.send(UiEvent::ModInstallFailed {
project_id,
error: format!("{:#}", e),
});
}
}
});
}
fn start_import_mrpack(&mut self, path: std::path::PathBuf) {
self.is_importing_mrpack = true;
self.active_tab = ActiveTab::Console;
self.logs.clear();
self.logs.push("=== Импорт сборки .mrpack ===".to_string());
let paths = self.paths.clone();
let tx_ui = self.tx.clone();
self.rt.spawn(async move {
let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
let tx_fwd = tx_ui.clone();
tokio::spawn(async move {
while let Some(m) = log_rx.recv().await {
let _ = tx_fwd.send(UiEvent::Log(m));
}
});
match mrpack::import_mrpack(&path, &paths, log_tx).await {
Ok(cfg) => { let _ = tx_ui.send(UiEvent::MrpackImported(cfg)); }
Err(e) => { let _ = tx_ui.send(UiEvent::Log(format!("[Ошибка импорта] {:#}", e))); }
}
});
}
fn start_launch(&mut self, cfg: InstanceConfig) {
self.is_running = true;
        self.running_instance_id = Some(cfg.id.clone());
        self.session_started_at = Some(std::time::Instant::now());
self.active_tab = ActiveTab::Console;
self.logs.clear();
self.logs.push(format!("=== Подготовка {} ===", cfg.name));
let paths = self.paths.clone();
let username = self.settings.username.trim().to_string();
let tx_ui = self.tx.clone();
self.rt.spawn(async move {
let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
let tx_forward = tx_ui.clone();
tokio::spawn(async move {
while let Some(msg) = log_rx.recv().await {
let _ = tx_forward.send(UiEvent::Log(msg));
}
});
let result: anyhow::Result<()> = async {
let details = downloader::prepare_instance(&cfg, &paths, &log_tx).await?;
let required_java = details.java_version.as_ref().map(|j| j.major_version).unwrap_or(17);
let java_bin = java::ensure_java(required_java, &paths, &log_tx).await?;
runner::launch_game(&java_bin, &cfg, &details, &username, &paths, log_tx.clone()).await?;
Ok(())
}.await;
if let Err(e) = result {
let _ = tx_ui.send(UiEvent::Log(format!("[ОШИБКА ЗАПУСКА] {:#}", e)));
}
let _ = tx_ui.send(UiEvent::LaunchFinished);
});
}
}
impl eframe::App for McLauncherApp {
fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
while let Ok(ev) = self.rx.try_recv() {
match ev {
UiEvent::Log(line) => {
    if let Some(rest) = line.strip_prefix("@@PROG:") {
        let parts: Vec<&str> = rest.splitn(3, ':').collect();
        if parts.len() == 3 {
            if let (Ok(cur), Ok(tot)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) {
                self.progress_state = Some((cur, tot, parts[2].to_string()));
            }
        }
    } else {
        self.logs.push(line);
        if self.logs.len() > 1000 { self.logs.remove(0); }
    }
}
UiEvent::VersionsLoaded(vers) => {
if let Some(first_rel) = vers.iter().find(|v| v.version_type == "release") {
self.selected_mc_ver = first_rel.id.clone();
}
self.all_versions = vers;
}
UiEvent::LoaderVersionsLoaded(loaders) => {
self.is_loading_loader_vers = false;
self.selected_loader_ver = loaders.first().cloned().unwrap_or_default();
self.loader_versions = loaders;
}
UiEvent::LaunchFinished => {
self.is_running = false;
self.progress_state = None;
if let (Some(inst_id), Some(started)) = (self.running_instance_id.take(), self.session_started_at.take()) {
    let mins = (started.elapsed().as_secs() / 60).max(1);
    if let Some(inst) = self.instances.iter_mut().find(|i| i.id == inst_id) {
        inst.playtime_minutes += mins;
        let snapshot = inst.clone();
        self.save_instance(&snapshot);
    }
}
}
UiEvent::ModsSearched(hits) => {
self.is_searching_mods = false;
self.mod_search_results = hits;
}
UiEvent::ModInstalled { project_id, files } => {
self.installing_mods.remove(&project_id);
if files.is_empty() {
self.logs.push("[Modrinth] Мод и его зависимости уже установлены.".to_string());
} else {
self.logs.push(format!("[Modrinth] Установлено: {}", files.join(", ")));
}
self.refresh_installed_mods();
}
UiEvent::ModInstallFailed { project_id, error } => {
self.installing_mods.remove(&project_id);
self.logs.push(format!("[Modrinth] Ошибка установки: {}", error));
}
UiEvent::MrpackImported(cfg) => {
self.is_importing_mrpack = false;
self.progress_state = None;
let id = cfg.id.clone();
self.instances.push(cfg);
self.selected_idx = Some(self.instances.len() - 1);
self.settings.last_instance_id = Some(id);
self.save_settings();
self.refresh_installed_mods();
}
UiEvent::ImageLoaded { key, image } => {
self.loading_textures.remove(&key);
let tex = ctx.load_texture(&key, image, egui::TextureOptions::LINEAR);
self.textures.insert(key, tex);
}
UiEvent::ImageFailed { key } => {
self.loading_textures.remove(&key);
self.failed_textures.insert(key);
}
}
ctx.request_repaint();
}
let time = ctx.input(|i| i.time);
ctx.request_repaint();
egui::SidePanel::left("instances_panel")
.resizable(false)
.default_width(250.0)
.frame(
egui::Frame::new()
.fill(Color32::from_rgb(13, 16, 24))
.inner_margin(Margin::same(14))
.stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 31, 46))),
)
.show(ctx, |ui| {
ui.horizontal(|ui| {
let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::hover());
draw_iso_block(ui.painter(), logo_rect.center(), 12.0, Color32::from_rgb(46, 229, 118));
ui.label(egui::RichText::new("MC LAUNCHER").size(16.5).strong().color(Color32::WHITE));
ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
ui.label(egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).small().weak());
});
});
let (sep_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 2.0), egui::Sense::hover());
draw_h_gradient(
ui.painter(),
sep_rect,
Color32::from_rgb(46, 229, 118),
Color32::from_rgba_unmultiplied(96, 165, 250, 30),
);
ui.add_space(8.0);
ui.horizontal(|ui| {
let create_btn = egui::Button::new(egui::RichText::new("+ Создать").strong())
.fill(Color32::from_rgb(26, 32, 48))
.min_size(Vec2::new(105.0, 34.0));
if ui.add(create_btn).clicked() {
self.show_create_modal = true;
if self.loader_choice != SelectedLoaderChoice::Vanilla && !self.selected_mc_ver.is_empty() {
self.fetch_loader_versions_bg();
}
}
let import_label = if self.is_importing_mrpack { "Импорт..." } else { "📦 .mrpack" };
let import_btn = egui::Button::new(import_label)
.fill(Color32::from_rgb(23, 28, 42))
.min_size(Vec2::new(107.0, 34.0));
if ui.add_enabled(!self.is_importing_mrpack, import_btn).clicked() {
if let Some(file) = rfd::FileDialog::new()
.add_filter("Modrinth Modpack", &["mrpack"])
.pick_file()
{
self.start_import_mrpack(file);
}
}
});
ui.add_space(12.0);
ui.label(egui::RichText::new("ВАШИ СБОРКИ").size(11.0).strong().color(Color32::from_rgb(115, 126, 152)));
ui.add_space(4.0);
let mut newly_selected = None;
let mut double_clicked_cfg = None;
egui::ScrollArea::vertical().show(ui, |ui| {
for (idx, inst) in self.instances.iter().enumerate() {
let is_selected = self.selected_idx == Some(idx);
let (accent_light, accent_mid, _) = loader_palette(&inst.loader);
let (rect, resp) = ui.allocate_exact_size(
Vec2::new(ui.available_width(), 58.0),
egui::Sense::click(),
);
let hover_t = ctx.animate_bool(resp.id.with("h"), resp.hovered());
let sel_t = ctx.animate_bool(resp.id.with("s"), is_selected);
let bg = Color32::from_rgb(
egui::lerp(19.0..=30.0, hover_t.max(sel_t * 0.85)) as u8,
egui::lerp(23.0..=36.0, hover_t.max(sel_t * 0.85)) as u8,
egui::lerp(34.0..=54.0, hover_t.max(sel_t * 0.85)) as u8,
);
let border = if is_selected {
accent_light
} else if resp.hovered() {
Color32::from_rgb(64, 76, 108)
} else {
Color32::from_rgb(29, 35, 50)
};
ui.painter().rect(
rect,
CornerRadius::same(11),
bg,
Stroke::new(if is_selected { 1.5_f32 } else { 1.0_f32 }, border),
egui::StrokeKind::Inside,
);
if sel_t > 0.05 {
let bar = Rect::from_min_size(
Pos2::new(rect.left() + 4.0, rect.top() + 11.0),
Vec2::new(3.5, (rect.height() - 22.0) * sel_t),
);
ui.painter().rect_filled(bar, CornerRadius::same(2), accent_light);
}
let block_center = Pos2::new(rect.left() + 24.0 + sel_t * 2.0, rect.center().y);
draw_iso_block(ui.painter(), block_center, 11.0, accent_light);
let tx = rect.left() + 42.0 + sel_t * 3.0;
ui.painter().text(
Pos2::new(tx, rect.top() + 18.0),
egui::Align2::LEFT_CENTER,
&inst.name,
egui::FontId::proportional(14.5),
Color32::WHITE,
);
ui.painter().text(
Pos2::new(tx, rect.top() + 39.0),
egui::Align2::LEFT_CENTER,
&inst.mc_version,
egui::FontId::proportional(12.0),
Color32::from_rgb(148, 158, 184),
);
let badge_rect = Rect::from_min_size(
Pos2::new(rect.right() - 74.0, rect.top() + 30.0),
Vec2::new(64.0, 18.0),
);
ui.painter().rect_filled(
badge_rect,
CornerRadius::same(6),
Color32::from_rgba_unmultiplied(accent_mid.r(), accent_mid.g(), accent_mid.b(), 110),
);
ui.painter().text(
badge_rect.center(),
egui::Align2::CENTER_CENTER,
inst.loader.short_name(),
egui::FontId::proportional(11.0),
accent_light,
);
if resp.clicked() {
newly_selected = Some(idx);
}
if resp.double_clicked() && !self.is_running {
double_clicked_cfg = Some(inst.clone());
}
ui.add_space(6.0);
}
});
if let Some(cfg) = double_clicked_cfg {
    self.start_launch(cfg);
}
if let Some(idx) = newly_selected {
self.selected_idx = Some(idx);
self.settings.last_instance_id = Some(self.instances[idx].id.clone());
self.save_settings();
self.refresh_installed_mods();
self.mod_search_results.clear();
}
});
egui::CentralPanel::default()
.frame(
egui::Frame::new()
.fill(match self.theme_idx { 1 => Color32::from_rgb(9, 16, 15), 2 => Color32::from_rgb(15, 11, 22), _ => Color32::from_rgb(10, 12, 18) })
.inner_margin(Margin::same(16)),
)
.show(ctx, |ui| {
egui::Frame::new()
.fill(Color32::from_rgb(17, 21, 31))
.corner_radius(CornerRadius::same(12))
.stroke(Stroke::new(1.0_f32, Color32::from_rgb(31, 37, 54)))
.inner_margin(Margin::symmetric(14, 8))
.show(ui, |ui| {
ui.horizontal(|ui| {
let uname = self.settings.username.trim().to_string();
if !uname.is_empty() && uname != self.avatar_fetched_name && (time - self.avatar_last_edit) > 0.6 {
self.avatar_fetched_name = uname.clone();
let key = format!("avatar:{}", uname);
let url = format!(concat!("https://", "minotar.net", "/avatar/{}/32.png"), uname);
self.request_image(key, url);
}
let (av_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::hover());
ui.painter().rect_filled(av_rect, CornerRadius::same(6), Color32::from_rgb(28, 34, 48));
let av_key = format!("avatar:{}", uname);
if let Some(tex) = self.textures.get(&av_key) {
ui.painter().image(
tex.id(),
av_rect.shrink(1.0),
Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
Color32::WHITE,
);
} else {
let inner = av_rect.shrink(4.0);
ui.painter().rect_filled(inner, CornerRadius::same(3), Color32::from_rgb(184, 134, 102));
let hair = Rect::from_min_size(inner.min, Vec2::new(inner.width(), inner.height() * 0.28));
ui.painter().rect_filled(hair, CornerRadius::same(2), Color32::from_rgb(68, 44, 30));
let eye_y = inner.top() + inner.height() * 0.48;
ui.painter().rect_filled(Rect::from_min_size(Pos2::new(inner.left() + 3.0, eye_y), Vec2::new(4.0, 3.0)), CornerRadius::ZERO, Color32::from_rgb(56, 78, 168));
ui.painter().rect_filled(Rect::from_min_size(Pos2::new(inner.right() - 7.0, eye_y), Vec2::new(4.0, 3.0)), CornerRadius::ZERO, Color32::from_rgb(56, 78, 168));
}
ui.painter().rect_stroke(av_rect, CornerRadius::same(6), Stroke::new(1.0_f32, Color32::from_rgb(58, 70, 98)), egui::StrokeKind::Inside);
ui.label(egui::RichText::new("Игрок:").color(Color32::from_rgb(165, 176, 204)));
if ui.add(egui::TextEdit::singleline(&mut self.settings.username).desired_width(165.0)).changed() {
self.avatar_last_edit = time;
self.save_settings();
}
ui.add_space(12.0);
let tab_idx_target = match self.active_tab {
ActiveTab::Overview => 0.0_f32,
ActiveTab::Mods => 1.0_f32,
ActiveTab::Screenshots => 2.0_f32,
ActiveTab::Console => 3.0_f32,
};
let slide_t = ctx.animate_value_with_time(ui.id().with("tab_slider"), tab_idx_target, 0.22);
let mods_label = format!("🧩 Моды ({})", self.installed_mods.len());
let ss_label = format!("📸 Скриншоты ({})", self.screenshots.len());
let tab_titles = ["🎮 Обзор", mods_label.as_str(), ss_label.as_str(), "🖥 Консоль"];
let tab_variants = [ActiveTab::Overview, ActiveTab::Mods, ActiveTab::Screenshots, ActiveTab::Console];
let tab_w = 126.0_f32;
let tab_h = 30.0_f32;
let (tabs_rect, _) = ui.allocate_exact_size(Vec2::new(tab_w * 4.0 + 10.0, tab_h), egui::Sense::hover());
ui.painter().rect_filled(tabs_rect, CornerRadius::same(9), Color32::from_rgb(12, 15, 22));
let pill_x = tabs_rect.left() + 2.0 + slide_t * (tab_w + 2.0);
let active_pill = Rect::from_min_size(Pos2::new(pill_x, tabs_rect.top() + 2.0), Vec2::new(tab_w, tab_h - 4.0));
draw_h_gradient(ui.painter(), active_pill, Color32::from_rgb(38, 48, 72), Color32::from_rgb(28, 36, 56));
ui.painter().rect_stroke(
active_pill,
CornerRadius::same(7),
Stroke::new(1.0_f32, Color32::from_rgb(76, 102, 156)),
egui::StrokeKind::Inside,
);
for i in 0..4 {
let r = Rect::from_min_size(Pos2::new(tabs_rect.left() + 2.0 + i as f32 * (tab_w + 2.0), tabs_rect.top() + 2.0), Vec2::new(tab_w, tab_h - 4.0));
let resp = ui.interact(r, ui.id().with(("tab_btn", i)), egui::Sense::click());
let is_curr = self.active_tab == tab_variants[i];
let text_col = if is_curr { Color32::WHITE } else if resp.hovered() { Color32::from_rgb(205, 215, 235) } else { Color32::from_rgb(135, 146, 172) };
ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, tab_titles[i], egui::FontId::proportional(13.0), text_col);
if resp.clicked() && !is_curr {
self.active_tab = tab_variants[i];
self.tab_anim_epoch = time;
if self.active_tab == ActiveTab::Mods { self.refresh_installed_mods(); }
if self.active_tab == ActiveTab::Screenshots { self.refresh_screenshots(); }
}
}
ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
    let theme_names = ["🎨 Obsidian", "🎨 Emerald", "🎨 Amethyst"];
    if ui.button(theme_names[self.theme_idx % 3]).on_hover_text("Сменить цветовую тему фона").clicked() {
        self.theme_idx = (self.theme_idx + 1) % 3;
    }
});
});
});
ui.add_space(12.0);
let mut active_cfg: Option<InstanceConfig> = None;
let mut delete_idx: Option<usize> = None;
if let Some(idx) = self.selected_idx {
if let Some(mut cfg) = self.instances.get(idx).cloned() {
let (accent_light, accent_mid, accent_deep) = loader_palette(&cfg.loader);
let (hero_rect, _) = ui.allocate_exact_size(
Vec2::new(ui.available_width(), 126.0),
egui::Sense::hover(),
);
draw_hero_banner(ui.painter(), hero_rect, accent_light, accent_deep, time);
let pill_rect = Rect::from_min_size(
Pos2::new(hero_rect.left() + 20.0, hero_rect.top() + 18.0),
Vec2::new(190.0, 22.0),
);
ui.painter().rect_filled(
pill_rect,
CornerRadius::same(7),
Color32::from_rgba_unmultiplied(accent_mid.r(), accent_mid.g(), accent_mid.b(), 140),
);
ui.painter().text(
pill_rect.center(),
egui::Align2::CENTER_CENTER,
format!("MC {}  •  {}", cfg.mc_version, cfg.loader.display_name()),
egui::FontId::proportional(11.5),
Color32::WHITE,
);
ui.painter().text(
Pos2::new(hero_rect.left() + 20.0, hero_rect.top() + 62.0),
egui::Align2::LEFT_CENTER,
&cfg.name,
egui::FontId::proportional(24.0),
Color32::WHITE,
);
if self.is_running && self.running_instance_id.as_deref() == Some(cfg.id.as_str()) {
    let live_pulse = ((time * 4.5).sin() * 0.5 + 0.5) as f32;
    let dot_pos = Pos2::new(pill_rect.right() + 18.0, pill_rect.center().y);
    ui.painter().circle_filled(dot_pos, 5.0 + live_pulse * 2.5, Color32::from_rgba_unmultiplied(46, 229, 118, 70));
    ui.painter().circle_filled(dot_pos, 4.0, Color32::from_rgb(46, 229, 118));
    ui.painter().text(Pos2::new(dot_pos.x + 10.0, dot_pos.y), egui::Align2::LEFT_CENTER, "LIVE", egui::FontId::proportional(11.0), Color32::from_rgb(46, 229, 118));
}
ui.painter().text(
Pos2::new(hero_rect.left() + 20.0, hero_rect.top() + 92.0),
egui::Align2::LEFT_CENTER,
{
    let pt = if cfg.playtime_minutes == 0 {
        "⏱ Впервые".to_string()
    } else if cfg.playtime_minutes < 60 {
        format!("⏱ {} мин", cfg.playtime_minutes)
    } else {
        format!("⏱ {} ч {} мин", cfg.playtime_minutes / 60, cfg.playtime_minutes % 60)
    };
    format!("ОЗУ: {} МБ  •  Модов: {}  •  {}  •  {}", cfg.ram_mb, self.installed_mods.len(), if cfg.optimize_jvm { "G1GC" } else { "Стандартная JVM" }, pt)
},
egui::FontId::proportional(12.5),
Color32::from_rgb(185, 195, 218),
);
let play_rect = Rect::from_min_size(
Pos2::new(hero_rect.right() - 205.0, hero_rect.center().y - 23.0),
Vec2::new(185.0, 46.0),
);
let play_resp = ui.interact(play_rect, ui.id().with("hero_play_btn"), egui::Sense::click());
let hover_p = ctx.animate_bool(play_resp.id, play_resp.hovered());
let pulse = ((time * 3.0).sin() * 0.5 + 0.5) as f32;
if !self.is_running {
let glow_rect = play_rect.expand(4.0 + hover_p * 3.0);
ui.painter().rect_filled(
glow_rect,
CornerRadius::same(14),
Color32::from_rgba_unmultiplied(accent_light.r(), accent_light.g(), accent_light.b(), (28.0 + pulse * 22.0 + hover_p * 35.0) as u8),
);
}
let (btn_l, btn_r) = if self.is_running {
(Color32::from_rgb(55, 65, 85), Color32::from_rgb(40, 48, 65))
} else {
(accent_light, accent_mid)
};
draw_h_gradient(ui.painter(), play_rect, btn_l, btn_r);
if !self.is_running {
let cycle = (time % 3.5) as f32;
if cycle < 1.1 {
let t = cycle / 1.1;
let shimmer_w = 46.0_f32;
let sx = play_rect.left() - shimmer_w + (play_rect.width() + shimmer_w * 2.0) * t;
let s_rect = Rect::from_min_size(Pos2::new(sx, play_rect.top()), Vec2::new(shimmer_w, play_rect.height()));
ui.painter().with_clip_rect(play_rect).rect_filled(
s_rect,
CornerRadius::same(8),
Color32::from_rgba_unmultiplied(255, 255, 255, 55),
);
}
}
ui.painter().rect_stroke(
play_rect,
CornerRadius::same(11),
Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 140)),
egui::StrokeKind::Inside,
);
ui.painter().text(
play_rect.center(),
egui::Align2::CENTER_CENTER,
if self.is_running { "ЗАПУСК..." } else { "▶   ИГРАТЬ" },
egui::FontId::proportional(16.0),
if self.is_running { Color32::WHITE } else { Color32::from_rgb(10, 14, 20) },
);
if !self.is_running && play_resp.clicked() {
self.start_launch(cfg.clone());
}
if self.is_running || self.is_importing_mrpack {
    ui.add_space(8.0);
    if let Some((cur, tot, ref label)) = self.progress_state {
        let frac = if tot > 0 { (cur as f32 / tot as f32).clamp(0.0, 1.0) } else { 0.0 };
        let pct = (frac * 100.0) as u32;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{}: {} / {}", label, cur, tot)).small().color(Color32::from_rgb(185, 198, 224)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("{}%", pct)).small().strong().color(accent_light));
            });
        });
        let (bar_bg, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), egui::Sense::hover());
        ui.painter().rect_filled(bar_bg, CornerRadius::same(4), Color32::from_rgb(22, 28, 42));
        let fill_w = (bar_bg.width() * frac).max(6.0);
        let fill_rect = Rect::from_min_size(bar_bg.min, Vec2::new(fill_w, 8.0));
        draw_h_gradient(ui.painter(), fill_rect, accent_light, Color32::from_rgb(96, 165, 250));
    } else {
        let (bar_bg, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 5.0), egui::Sense::hover());
        ui.painter().rect_filled(bar_bg, CornerRadius::same(3), Color32::from_rgb(24, 30, 44));
        let pos = ((time * 0.75) % 1.0) as f32;
        let seg_w = bar_bg.width() * 0.32;
        let start_x = bar_bg.left() + (bar_bg.width() - seg_w) * pos;
        let active_seg = Rect::from_min_size(Pos2::new(start_x, bar_bg.top()), Vec2::new(seg_w, 5.0));
        draw_h_gradient(ui.painter(), active_seg, accent_light, Color32::from_rgb(96, 165, 250));
    }
}
ui.add_space(10.0);
let enter_t = ((time - self.tab_anim_epoch) / 0.22).clamp(0.0, 1.0) as f32;
let ease_out = 1.0_f32 - (1.0_f32 - enter_t).powi(3);
ui.add_space((1.0_f32 - ease_out) * 14.0);
match self.active_tab {
ActiveTab::Overview => {
egui::Frame::new()
.fill(Color32::from_rgb(17, 21, 31))
.corner_radius(CornerRadius::same(12))
.stroke(Stroke::new(1.0_f32, Color32::from_rgb(31, 37, 54)))
.inner_margin(Margin::same(16))
.show(ui, |ui| {
ui.heading("Настройки сборки");
ui.add_space(8.0);
let mut changed = false;
ui.horizontal(|ui| {
ui.label("Выделено ОЗУ (МБ):");
if ui.add(egui::Slider::new(&mut cfg.ram_mb, 1024..=16384).step_by(512.0)).changed() {
changed = true;
}
});
ui.add_space(4.0);
ui.horizontal(|ui| {
if ui.checkbox(&mut cfg.optimize_jvm, "Оптимизация JVM (флаги G1GC / Aikar)").changed() {
changed = true;
}
if ui.checkbox(&mut cfg.use_discrete_gpu, "Дискретная видеокарта (DRI_PRIME / NV)").changed() {
changed = true;
}
});
ui.add_space(4.0);
ui.horizontal(|ui| {
ui.label("Автоподключение к серверу (IP):");
if ui.add(
egui::TextEdit::singleline(&mut cfg.server_ip)
.hint_text("например: mc.hypixel.net")
.desired_width(220.0),
).changed() {
changed = true;
}
});
let mut jvm_str = cfg.jvm_args.join(" ");
ui.horizontal(|ui| {
ui.label("Дополнительные JVM аргументы:");
if ui.add(egui::TextEdit::singleline(&mut jvm_str).desired_width(360.0)).changed() {
cfg.jvm_args = jvm_str.split_whitespace().map(String::from).collect();
changed = true;
}
});
if changed {
self.instances[idx] = cfg.clone();
self.save_instance(&cfg);
}
ui.add_space(14.0);
ui.separator();
ui.add_space(6.0);
ui.horizontal(|ui| {
if ui.button("📂 Открыть папку игры").clicked() {
Self::open_folder(&self.paths.instance_game_dir(&cfg.id));
}
if ui.button("🧩 Перейти к модам").clicked() {
self.active_tab = ActiveTab::Mods;
self.tab_anim_epoch = time;
self.refresh_installed_mods();
}
ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
if ui.button("🗑 Удалить профиль").clicked() {
delete_idx = Some(idx);
}
});
});
});
}
ActiveTab::Mods => {
let modrinth_loader = cfg.loader.modrinth_slug().unwrap_or("fabric").to_string();
if cfg.loader == LoaderType::Vanilla {
ui.colored_label(
Color32::from_rgb(245, 185, 65),
"Внимание: профиль на Vanilla. Для работы модов создайте профиль с Fabric, Quilt, NeoForge или Forge.",
);
ui.add_space(4.0);
}
ui.columns(2, |cols| {
cols[0].heading(format!("Каталог Modrinth ({})", modrinth_loader));
cols[0].horizontal(|ui| {
let resp = ui.add(
egui::TextEdit::singleline(&mut self.mod_query)
.hint_text("Поиск: sodium, jei, create, tacz...")
.desired_width(210.0),
);
let enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
if (ui.button("Найти").clicked() || enter_pressed) && !self.is_searching_mods {
self.search_mods_bg(cfg.mc_version.clone(), modrinth_loader.clone());
}
});
if cols[0].checkbox(&mut self.mod_strict_filter, "Только под версию и загрузчик профиля").changed() && !self.is_searching_mods {
self.search_mods_bg(cfg.mc_version.clone(), modrinth_loader.clone());
}
if self.is_searching_mods {
cols[0].spinner();
}
cols[0].add_space(6.0);
egui::ScrollArea::vertical().id_salt("modrinth_search_scroll").show(&mut cols[0], |ui| {
let hits = self.mod_search_results.clone();
for hit in hits {
if let Some(ref icon_url) = hit.icon_url {
if !icon_url.is_empty() {
self.request_image(icon_url.clone(), icon_url.clone());
}
}
egui::Frame::new()
.fill(Color32::from_rgb(17, 21, 31))
.corner_radius(CornerRadius::same(10))
.stroke(Stroke::new(1.0_f32, Color32::from_rgb(31, 37, 54)))
.inner_margin(Margin::same(10))
.show(ui, |ui| {
ui.horizontal(|ui| {
let (ic_rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
ui.painter().rect_filled(ic_rect, CornerRadius::same(8), Color32::from_rgb(26, 32, 46));
if let Some(tex) = hit.icon_url.as_ref().and_then(|u| self.textures.get(u)) {
ui.painter().image(
tex.id(),
ic_rect.shrink(1.0),
Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
Color32::WHITE,
);
} else {
ui.painter().text(ic_rect.center(), egui::Align2::CENTER_CENTER, "🧩", egui::FontId::proportional(18.0), Color32::from_rgb(130, 145, 175));
}
ui.vertical(|ui| {
ui.horizontal(|ui| {
ui.strong(&hit.title);
let dl_str = if hit.downloads >= 1_000_000 {
    format!("⬇ {:.1}M", hit.downloads as f64 / 1_000_000.0)
} else if hit.downloads >= 1_000 {
    format!("⬇ {:.1}K", hit.downloads as f64 / 1_000.0)
} else {
    format!("⬇ {}", hit.downloads)
};
ui.label(egui::RichText::new(dl_str).small().color(Color32::from_rgb(125, 140, 170)));
ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
let is_busy = self.installing_mods.contains(&hit.project_id);
let btn_text = if is_busy { "Скачивание..." } else { "Скачать" };
if ui.add_enabled(!is_busy, egui::Button::new(btn_text)).clicked() {
self.install_mod_bg(
hit.project_id.clone(),
cfg.mc_version.clone(),
modrinth_loader.clone(),
cfg.id.clone(),
);
}
});
});
ui.label(egui::RichText::new(&hit.description).small().weak());
});
});
});
ui.add_space(5.0);
}
});
cols[1].horizontal(|ui| {
ui.heading("Установленные");
if ui.button("Обновить").clicked() {
self.refresh_installed_mods();
}
if ui.button("Папка mods").clicked() {
Self::open_folder(&self.paths.instance_mods_dir(&cfg.id));
}
});
cols[1].add_space(6.0);
egui::ScrollArea::vertical().id_salt("installed_mods_scroll").show(&mut cols[1], |ui| {
if self.installed_mods.is_empty() {
ui.label("В папке mods пока пусто.");
}
let mut need_refresh = false;
for m in &self.installed_mods {
egui::Frame::new()
.fill(Color32::from_rgb(17, 21, 31))
.corner_radius(CornerRadius::same(8))
.stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 34, 49)))
.inner_margin(Margin::symmetric(10, 6))
.show(ui, |ui| {
ui.horizontal(|ui| {
let mut enabled = m.enabled;
if ui.checkbox(&mut enabled, "").changed() {
let _ = modrinth::toggle_mod(m);
need_refresh = true;
}
if m.enabled {
ui.label(&m.filename);
} else {
ui.label(egui::RichText::new(format!("{} (откл.)", m.filename)).weak());
}
ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
if ui.button("✕").on_hover_text("Удалить мод").clicked() {
let _ = modrinth::delete_mod(m);
need_refresh = true;
}
});
});
});
ui.add_space(3.0);
}
if need_refresh {
self.refresh_installed_mods();
}
});
});
}
                            ActiveTab::Screenshots => {
                                ui.horizontal(|ui| {
                                    ui.heading("Галерея скриншотов");
                                    if ui.button("🔄 Обновить").clicked() { self.refresh_screenshots(); }
                                    if ui.button("📂 Папка").clicked() { Self::open_folder(&self.paths.instance_game_dir(&cfg.id).join("screenshots")); }
                                });
                                ui.add_space(6.0);
                                if self.screenshots.is_empty() {
                                    ui.label("Скриншотов пока нет. Нажмите F2 во время игры в Minecraft!");
                                } else {
                                    egui::ScrollArea::vertical().id_salt("ss_grid").show(ui, |ui| {
                                        let list = self.screenshots.clone();
                                        ui.horizontal_wrapped(|ui| {
                                            for path in list {
                                                let key = format!("ss:{}", path.display());
                                                if !self.textures.contains_key(&key) && !self.failed_textures.contains(&key) {
                                                    if let Ok(bytes) = fs::read(&path) {
                                                        if let Ok(img) = image::load_from_memory(&bytes) {
                                                            let thumb = img.thumbnail(320, 180).to_rgba8();
                                                            let tex = ctx.load_texture(&key, egui::ColorImage::from_rgba_unmultiplied([thumb.width() as usize, thumb.height() as usize], thumb.as_raw()), egui::TextureOptions::LINEAR);
                                                            self.textures.insert(key.clone(), tex);
                                                        } else { self.failed_textures.insert(key.clone()); }
                                                    }
                                                }
                                                let (r, resp) = ui.allocate_exact_size(Vec2::new(205.0, 115.0), egui::Sense::click());
                                                ui.painter().rect_filled(r, CornerRadius::same(8), Color32::from_rgb(17, 21, 31));
                                                if let Some(tex) = self.textures.get(&key) {
                                                    ui.painter().image(tex.id(), r.shrink(3.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                                                }
                                                if resp.clicked() { self.preview_screenshot = Some(path); }
                                            }
                                        });
                                    });
                                }
                            }
                            ActiveTab::Console => {
ui.horizontal(|ui| {
    ui.label(egui::RichText::new(format!("Строк в журнале: {}", self.logs.len())).small().weak());
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button("🧹 Очистить консоль").clicked() {
            self.logs.clear();
        }
    });
});
ui.add_space(4.0);
egui::Frame::new()
.fill(Color32::from_rgb(8, 10, 15))
.corner_radius(CornerRadius::same(12))
.stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 31, 46)))
.inner_margin(Margin::same(12))
.show(ui, |ui| {
egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
for line in &self.logs {
let color = if line.contains("ОШИБКА") || line.contains("[ERR]") {
Color32::from_rgb(248, 113, 113)
} else if line.contains("Установлено") || line.contains("успешно") || line.contains("готов") {
Color32::from_rgb(74, 222, 128)
} else {
Color32::from_rgb(190, 202, 224)
};
ui.colored_label(color, egui::RichText::new(line).monospace().size(12.0));
}
});
});
}
}
active_cfg = Some(cfg);
}
} else {
egui::Frame::new()
.fill(Color32::from_rgb(17, 21, 31))
.corner_radius(CornerRadius::same(14))
.inner_margin(Margin::same(24))
.show(ui, |ui| {
ui.heading("Добро пожаловать в MC Launcher");
ui.add_space(6.0);
ui.label("Создайте первый профиль слева («+ Создать») или импортируйте готовую сборку «📦 .mrpack».");
});
}
let _ = active_cfg;
if let Some(idx) = delete_idx {
let id = self.instances[idx].id.clone();
let _ = fs::remove_dir_all(self.paths.instance_dir(&id));
self.instances.remove(idx);
self.selected_idx = if self.instances.is_empty() { None } else { Some(0) };
self.refresh_installed_mods();
}
});
        if let Some(ref ss_path) = self.preview_screenshot.clone() {
            let mut open = true;
            let title = ss_path.file_name().and_then(|n| n.to_str()).unwrap_or("Скриншот").to_string();
            egui::Window::new(title).open(&mut open).collapsible(false).resizable(true).default_size([740.0, 440.0]).show(ctx, |ui| {
                let fk = format!("ss_full:{}", ss_path.display());
                if !self.textures.contains_key(&fk) {
                    if let Ok(bytes) = fs::read(ss_path) {
                        if let Ok(img) = image::load_from_memory(&bytes) {
                            let rgba = img.to_rgba8();
                            let tex = ctx.load_texture(&fk, egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), egui::TextureOptions::LINEAR);
                            self.textures.insert(fk.clone(), tex);
                        }
                    }
                }
                if let Some(tex) = self.textures.get(&fk) {
                    ui.image((tex.id(), ui.available_size() - Vec2::new(0.0, 34.0)));
                }
                if ui.button("🗑 Удалить снимок").clicked() {
                    let _ = fs::remove_file(ss_path);
                    self.preview_screenshot = None;
                    self.refresh_screenshots();
                }
            });
            if !open { self.preview_screenshot = None; }
        }

        if self.show_create_modal {
egui::Window::new("Создать новый инстанс")
.collapsible(false)
.resizable(false)
.show(ctx, |ui| {
ui.horizontal(|ui| {
ui.label("Название:");
ui.text_edit_singleline(&mut self.new_name);
});
ui.horizontal(|ui| {
ui.label("Поиск версии:");
ui.text_edit_singleline(&mut self.version_search);
ui.checkbox(&mut self.only_releases, "Только релизы");
});
let prev_ver = self.selected_mc_ver.clone();
egui::ComboBox::from_label("Версия Minecraft")
.selected_text(&self.selected_mc_ver)
.show_ui(ui, |ui| {
for v in &self.all_versions {
if self.only_releases && v.version_type != "release" { continue; }
if !self.version_search.is_empty() && !v.id.contains(&self.version_search) { continue; }
ui.selectable_value(&mut self.selected_mc_ver, v.id.clone(), &v.id);
}
});
let prev_choice = self.loader_choice;
egui::ComboBox::from_label("Загрузчик модов")
.selected_text(self.loader_choice.label())
.show_ui(ui, |ui| {
for choice in [
SelectedLoaderChoice::Vanilla,
SelectedLoaderChoice::Fabric,
SelectedLoaderChoice::Quilt,
SelectedLoaderChoice::NeoForge,
SelectedLoaderChoice::Forge,
] {
ui.selectable_value(&mut self.loader_choice, choice, choice.label());
}
});
if prev_ver != self.selected_mc_ver || prev_choice != self.loader_choice {
self.fetch_loader_versions_bg();
}
if self.loader_choice != SelectedLoaderChoice::Vanilla {
ui.horizontal(|ui| {
egui::ComboBox::from_label("Версия загрузчика")
.selected_text(if self.is_loading_loader_vers {
"Загрузка..."
} else if self.selected_loader_ver.is_empty() {
"Нет доступных версий"
} else {
&self.selected_loader_ver
})
.show_ui(ui, |ui| {
for lv in &self.loader_versions {
ui.selectable_value(&mut self.selected_loader_ver, lv.clone(), lv);
}
});
if self.is_loading_loader_vers {
ui.spinner();
}
});
}
ui.add_space(10.0);
ui.horizontal(|ui| {
let can_create = self.loader_choice == SelectedLoaderChoice::Vanilla
|| !self.selected_loader_ver.is_empty();
if ui.add_enabled(can_create, egui::Button::new("Создать")).clicked() {
let id = format!(
"inst_{}",
std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
);
let loader = match self.loader_choice {
SelectedLoaderChoice::Vanilla => LoaderType::Vanilla,
SelectedLoaderChoice::Fabric => LoaderType::Fabric { loader_version: self.selected_loader_ver.clone() },
SelectedLoaderChoice::Quilt => LoaderType::Quilt { loader_version: self.selected_loader_ver.clone() },
SelectedLoaderChoice::NeoForge => LoaderType::NeoForge { loader_version: self.selected_loader_ver.clone() },
SelectedLoaderChoice::Forge => LoaderType::Forge { loader_version: self.selected_loader_ver.clone() },
};
let cfg = InstanceConfig {
id: id.clone(),
name: self.new_name.trim().to_string(),
mc_version: self.selected_mc_ver.clone(),
loader,
ram_mb: 4096,
jvm_args: vec![],
optimize_jvm: true,
use_discrete_gpu: false,
server_ip: String::new(),
                                playtime_minutes: 0,
};
self.save_instance(&cfg);
self.instances.push(cfg);
self.selected_idx = Some(self.instances.len() - 1);
self.settings.last_instance_id = Some(id);
self.save_settings();
self.refresh_installed_mods();
self.show_create_modal = false;
}
if ui.button("Отмена").clicked() {
self.show_create_modal = false;
}
});
});
}
}
}
fn build_window_icon() -> egui::IconData {
    let w = 32_u32;
    let h = 32_u32;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let in_box = (4..28).contains(&x) && (4..28).contains(&y);
            let col = if !in_box {
                [0, 0, 0, 0]
            } else if y < 12 {
                [46, 229, 118, 255]
            } else if y == 12 && (x % 3 == 0) {
                [34, 185, 92, 255]
            } else {
                [112, 78, 52, 255]
            };
            rgba.extend_from_slice(&col);
        }
    }
    egui::IconData { rgba, width: w, height: h }
}

fn main() -> eframe::Result<()> {
let options = eframe::NativeOptions {
viewport: egui::ViewportBuilder::default().with_inner_size([980.0, 680.0]).with_icon(build_window_icon()),
..Default::default()
};
eframe::run_native(
"MC Launcher",
options,
Box::new(|cc| Ok(Box::new(McLauncherApp::new(cc)))),
)
}
