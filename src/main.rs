#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod downloader;
pub mod java;
pub mod models;
pub mod modrinth;
pub mod runner;

use eframe::egui;
use models::{InstanceConfig, LauncherPaths, LauncherSettings, LoaderType, ManifestVersion};
use modrinth::{InstalledMod, ModHit};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use tokio::runtime::Runtime;

#[derive(PartialEq, Clone, Copy)]
enum ActiveTab {
Console,
Mods,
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
}

struct McLauncherApp {
rt: Runtime,
paths: LauncherPaths,
settings: LauncherSettings,
instances: Vec<InstanceConfig>,
selected_idx: Option<usize>,

logs: Vec<String>,
is_running: bool,
active_tab: ActiveTab,

mod_query: String,
mod_search_results: Vec<ModHit>,
is_searching_mods: bool,
installing_mods: HashSet<String>,
installed_mods: Vec<InstalledMod>,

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
let mut v = egui::Visuals::dark();
v.panel_fill = egui::Color32::from_rgb(18, 20, 26);
v.window_fill = egui::Color32::from_rgb(24, 27, 35);
v.extreme_bg_color = egui::Color32::from_rgb(13, 15, 20);
v.faint_bg_color = egui::Color32::from_rgb(31, 35, 45);
v.widgets.inactive.bg_fill = egui::Color32::from_rgb(33, 38, 50);
v.widgets.hovered.bg_fill = egui::Color32::from_rgb(45, 52, 68);
v.widgets.active.bg_fill = egui::Color32::from_rgb(56, 64, 84);
let r = egui::CornerRadius::same(8);
v.window_corner_radius = egui::CornerRadius::same(12);
v.widgets.noninteractive.corner_radius = r;
v.widgets.inactive.corner_radius = r;
v.widgets.hovered.corner_radius = r;
v.widgets.active.corner_radius = r;
cc.egui_ctx.set_visuals(v);

let mut s = (*cc.egui_ctx.style()).clone();
s.spacing.item_spacing = egui::vec2(10.0, 8.0);
s.spacing.button_padding = egui::vec2(12.0, 7.0);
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
active_tab: ActiveTab::Console,
mod_query: String::new(),
mod_search_results: Vec::new(),
is_searching_mods: false,
installing_mods: HashSet::new(),
installed_mods: Vec::new(),
show_create_modal: false,
new_name: "Новый профиль".to_string(),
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
let query = self.mod_query.trim().to_string();
let tx = self.tx.clone();
self.rt.spawn(async move {
match modrinth::search_mods(&query, &mc_ver, &loader).await {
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
fn start_launch(&mut self, cfg: InstanceConfig) {
self.is_running = true;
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
self.logs.push(line);
if self.logs.len() > 1000 { self.logs.remove(0); }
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
}
ctx.request_repaint();
}
egui::SidePanel::left("instances_panel")
.resizable(false)
.default_width(220.0)
.show(ctx, |ui| {
ui.add_space(8.0);
ui.heading("Профили");
ui.separator();
if ui.button("+ Новый инстанс").clicked() {
self.show_create_modal = true;
if self.loader_choice != SelectedLoaderChoice::Vanilla && !self.selected_mc_ver.is_empty() {
self.fetch_loader_versions_bg();
}
}
ui.add_space(8.0);
let mut newly_selected = None;
egui::ScrollArea::vertical().show(ui, |ui| {
for (idx, inst) in self.instances.iter().enumerate() {
let selected = self.selected_idx == Some(idx);
let label = format!("{}\n{} ({})", inst.name, inst.mc_version, inst.loader.short_name());
if ui.selectable_label(selected, label).clicked() {
newly_selected = Some(idx);
}
ui.add_space(4.0);
}
});
if let Some(idx) = newly_selected {
self.selected_idx = Some(idx);
self.settings.last_instance_id = Some(self.instances[idx].id.clone());
self.save_settings();
self.refresh_installed_mods();
self.mod_search_results.clear();
}
});
egui::CentralPanel::default().show(ctx, |ui| {
ui.horizontal(|ui| {
ui.label("Никнейм:");
if ui.add(egui::TextEdit::singleline(&mut self.settings.username).desired_width(180.0)).changed() {
self.save_settings();
}
});
ui.separator();
let mut active_cfg: Option<InstanceConfig> = None;
let mut delete_idx: Option<usize> = None;
if let Some(idx) = self.selected_idx {
if let Some(cfg) = self.instances.get_mut(idx) {
ui.heading(&cfg.name);
ui.label(format!("Версия: {} | Загрузчик: {}", cfg.mc_version, cfg.loader.display_name()));
ui.add_space(6.0);
let mut changed = false;
ui.horizontal(|ui| {
ui.label("Выделено ОЗУ (МБ):");
if ui.add(egui::Slider::new(&mut cfg.ram_mb, 1024..=16384).step_by(512.0)).changed() {
changed = true;
}
});
ui.horizontal(|ui| {
if ui.checkbox(&mut cfg.optimize_jvm, "Оптимизация JVM (G1GC)").changed() {
changed = true;
}
if ui.checkbox(&mut cfg.use_discrete_gpu, "Дискретная GPU").changed() {
changed = true;
}
ui.label("IP сервера:");
if ui.add(
egui::TextEdit::singleline(&mut cfg.server_ip)
.hint_text("необязательно")
.desired_width(160.0),
).changed() {
changed = true;
}
});
let mut jvm_str = cfg.jvm_args.join(" ");
ui.horizontal(|ui| {
ui.label("Свои JVM аргументы:");
if ui.add(egui::TextEdit::singleline(&mut jvm_str).desired_width(400.0)).changed() {
cfg.jvm_args = jvm_str.split_whitespace().map(String::from).collect();
changed = true;
}
});
let cfg_clone = cfg.clone();
if changed {
self.save_instance(&cfg_clone);
}
ui.add_space(8.0);
ui.horizontal(|ui| {
let play_btn = egui::Button::new(
egui::RichText::new(if self.is_running { "Запуск / В игре..." } else { "▶  ИГРАТЬ" })
.strong()
.color(egui::Color32::BLACK),
)
.fill(egui::Color32::from_rgb(30, 215, 96))
.min_size(egui::vec2(140.0, 36.0));
if ui.add_enabled(!self.is_running, play_btn).clicked() {
self.start_launch(cfg_clone.clone());
}
if ui.button("Открыть папку").clicked() {
Self::open_folder(&self.paths.instance_game_dir(&cfg_clone.id));
}
if ui.button("Удалить").clicked() {
delete_idx = Some(idx);
}
});
active_cfg = Some(cfg_clone);
}
} else {
ui.label("Создайте первый профиль слева («+ Новый инстанс»).");
}
if let Some(idx) = delete_idx {
let id = self.instances[idx].id.clone();
let _ = fs::remove_dir_all(self.paths.instance_dir(&id));
self.instances.remove(idx);
self.selected_idx = if self.instances.is_empty() { None } else { Some(0) };
self.refresh_installed_mods();
return;
}
ui.add_space(8.0);
ui.separator();
ui.horizontal(|ui| {
ui.selectable_value(&mut self.active_tab, ActiveTab::Console, "Консоль");
let mods_label = format!("Моды ({})", self.installed_mods.len());
if ui.selectable_value(&mut self.active_tab, ActiveTab::Mods, mods_label).clicked() {
self.refresh_installed_mods();
}
});
ui.separator();
match self.active_tab {
ActiveTab::Console => {
egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
for line in &self.logs {
ui.monospace(line);
}
});
}
ActiveTab::Mods => {
let Some(cfg) = active_cfg else {
ui.label("Сначала выберите профиль слева.");
return;
};
let modrinth_loader = cfg.loader.modrinth_slug().unwrap_or("fabric").to_string();
if cfg.loader == LoaderType::Vanilla {
ui.colored_label(
egui::Color32::from_rgb(240, 180, 60),
"Внимание: этот профиль на Vanilla. Чтобы моды работали, выберите Fabric, Quilt, NeoForge или Forge.",
);
ui.add_space(6.0);
}
ui.columns(2, |cols| {
cols[0].heading(format!("Поиск на Modrinth ({})", modrinth_loader));
cols[0].horizontal(|ui| {
let resp = ui.add(
egui::TextEdit::singleline(&mut self.mod_query)
.hint_text("Например: sodium, jei, create...")
.desired_width(210.0),
);
let enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
if (ui.button("Найти").clicked() || enter_pressed) && !self.is_searching_mods {
self.search_mods_bg(cfg.mc_version.clone(), modrinth_loader.clone());
}
});
if self.is_searching_mods {
cols[0].spinner();
}
cols[0].add_space(6.0);
egui::ScrollArea::vertical().id_salt("modrinth_search_scroll").show(&mut cols[0], |ui| {
let hits = self.mod_search_results.clone();
for hit in hits {
ui.group(|ui| {
ui.horizontal(|ui| {
ui.strong(&hit.title);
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
ui.add_space(4.0);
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
}
if need_refresh {
self.refresh_installed_mods();
}
});
});
}
}
});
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
fn main() -> eframe::Result<()> {
let options = eframe::NativeOptions {
viewport: egui::ViewportBuilder::default().with_inner_size([920.0, 650.0]),
..Default::default()
};
eframe::run_native(
"MC Launcher",
options,
Box::new(|cc| Ok(Box::new(McLauncherApp::new(cc)))),
)
}
