#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod discord;
pub mod downloader;
pub mod java;
pub mod models;
pub mod modrinth;
pub mod mrpack;
pub mod runner;

use models::{InstanceConfig, LauncherPaths, LauncherSettings, LoaderType};
use modrinth::{InstalledMod, ProjectType};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;
use tokio::runtime::Runtime;

slint::include_modules!();

enum UiMsg {
    Log(String),
    Progress(usize, usize, String),
    ProgressClear,
    Versions(Vec<String>),
    LoaderVersions(Vec<String>),
    SearchHits(Vec<modrinth::ModHit>),
    ModIconLoaded(usize, u32, u32, Vec<u8>),
    AvatarLoaded(u32, u32, Vec<u8>),
    InstallDone,
    MrpackDone(InstanceConfig),
    LaunchDone(String, u64),
}

fn rgba_to_slint_image(w: u32, h: u32, raw: Vec<u8>) -> Image {
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&raw, w, h);
    Image::from_rgba8(buf)
}

fn load_image_from_bytes(bytes: &[u8], max_dim: Option<u32>) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if let Some(m) = max_dim { img.thumbnail(m, m) } else { img };
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

fn load_instances(paths: &LauncherPaths) -> Vec<InstanceConfig> {
    let mut list = Vec::new();
    if let Ok(entries) = fs::read_dir(paths.instances_dir()) {
        for e in entries.flatten() {
            if let Ok(txt) = fs::read_to_string(e.path().join("instance.json")) {
                if let Ok(cfg) = serde_json::from_str::<InstanceConfig>(&txt) {
                    list.push(cfg);
                }
            }
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

fn save_instance(paths: &LauncherPaths, cfg: &InstanceConfig) {
    let _ = fs::create_dir_all(paths.instance_dir(&cfg.id));
    if let Ok(j) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(paths.instance_config_path(&cfg.id), j);
    }
}

fn kind_from_idx(idx: i32) -> ProjectType {
    match idx {
        1 => ProjectType::Shader,
        2 => ProjectType::ResourcePack,
        _ => ProjectType::Mod,
    }
}

fn open_dir(p: &Path) {
    let _ = fs::create_dir_all(p);
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer").arg(p).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(p).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(p).spawn();
}

fn fetch_avatar_bg(rt: &Runtime, tx: Sender<UiMsg>, username: String) {
    let name = username.trim().to_string();
    if name.is_empty() { return; }
    rt.spawn(async move {
        let url = format!(concat!("https://", "minotar.net", "/avatar/{}/32.png"), name);
        if let Ok(resp) = reqwest::get(&url).await {
            if let Ok(bytes) = resp.bytes().await {
                if let Some((w, h, raw)) = load_image_from_bytes(&bytes, None) {
                    let _ = tx.send(UiMsg::AvatarLoaded(w, h, raw));
                }
            }
        }
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    ui.set_app_version(format!("v{}", env!("CARGO_PKG_VERSION")).into());

    let rt = Rc::new(Runtime::new().expect("Tokio runtime"));
    let paths = Rc::new(LauncherPaths::new().expect("Paths"));
    let _ = fs::create_dir_all(paths.instances_dir());

    let settings = Rc::new(std::cell::RefCell::new(
        fs::read_to_string(paths.settings_path())
            .ok()
            .and_then(|s| serde_json::from_str::<LauncherSettings>(&s).ok())
            .unwrap_or_default(),
    ));
    let init_user = settings.borrow().username.clone();
    ui.set_username(init_user.clone().into());

    let instances = Rc::new(std::cell::RefCell::new(load_instances(&paths)));
    let discord = Rc::new(std::cell::RefCell::new(discord::DiscordPresence::new()));
    let (tx, rx): (Sender<UiMsg>, Receiver<UiMsg>) = mpsc::channel();

    fetch_avatar_bg(&rt, tx.clone(), init_user);

    let sync_screenshots = {
        let ui_weak = ui.as_weak();
        let instances = instances.clone();
        let paths = paths.clone();
        move || {
            let Some(ui) = ui_weak.upgrade() else { return; };
            let idx = ui.get_selected_idx();
            let Some(c) = instances.borrow().get(idx as usize).cloned() else { return; };
            let dir = paths.instance_game_dir(&c.id).join("screenshots");
            let mut files: Vec<PathBuf> = fs::read_dir(dir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("png")).unwrap_or(false))
                .collect();
            files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

            let items: Vec<ScreenshotItem> = files
                .into_iter()
                .filter_map(|p| {
                    let bytes = fs::read(&p).ok()?;
                    let (w, h, raw) = load_image_from_bytes(&bytes, Some(320))?;
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("screenshot.png").to_string();
                    Some(ScreenshotItem {
                        path: p.to_string_lossy().to_string().into(),
                        name: name.into(),
                        thumb: rgba_to_slint_image(w, h, raw),
                    })
                })
                .collect();
            ui.set_screenshots(ModelRc::new(VecModel::from(items)));
        }
    };

    let sync_ui = {
        let ui_weak = ui.as_weak();
        let instances = instances.clone();
        let paths = paths.clone();
        let sync_screenshots = sync_screenshots.clone();
        let discord = discord.clone();
        move |sel_idx: i32| {
            let Some(ui) = ui_weak.upgrade() else { return; };
            let list = instances.borrow();
            let items: Vec<InstanceItem> = list
                .iter()
                .map(|c| InstanceItem {
                    id: c.id.clone().into(),
                    name: c.name.clone().into(),
                    mc_version: c.mc_version.clone().into(),
                    loader_name: c.loader.short_name().into(),
                    playtime: format!("{} мин", c.playtime_minutes).into(),
                })
                .collect();
            ui.set_instances(ModelRc::new(VecModel::from(items)));
            ui.set_selected_idx(sel_idx);

            if sel_idx >= 0 && (sel_idx as usize) < list.len() {
                let c = &list[sel_idx as usize];
                let pt = if c.playtime_minutes == 0 { "⏱ Впервые".to_string() } else { format!("⏱ {} мин", c.playtime_minutes) };
                ui.set_hero_name(c.name.clone().into());
                ui.set_hero_badge(format!("MC {} • {}", c.mc_version, c.loader.display_name()).into());
                ui.set_hero_meta(format!("ОЗУ: {} МБ • {} • {}", c.ram_mb, if c.optimize_jvm { "G1GC" } else { "Стандарт" }, pt).into());
                ui.set_cfg_name(c.name.clone().into());
                ui.set_cfg_server(c.server_ip.clone().into());
                ui.set_cfg_ram(c.ram_mb as f32);
                ui.set_cfg_optimize(c.optimize_jvm);
                ui.set_cfg_gpu(c.use_discrete_gpu);
                ui.set_cfg_jvm(c.jvm_args.join(" ").into());

                let pt_kind = kind_from_idx(ui.get_content_kind());
                let dir = paths.instance_game_dir(&c.id).join(pt_kind.folder_name());
                let inst_mods: Vec<InstalledItem> = modrinth::list_installed_mods(&dir, pt_kind)
                    .into_iter()
                    .map(|m| InstalledItem {
                        filename: m.filename.into(),
                        path: m.path.to_string_lossy().to_string().into(),
                        enabled: m.enabled,
                    })
                    .collect();
                ui.set_installed_items(ModelRc::new(VecModel::from(inst_mods)));
                discord.borrow_mut().set_idle(c);
                drop(list);
                if ui.get_active_tab() == 2 {
                    sync_screenshots();
                }
            } else {
                discord.borrow_mut().clear();
            }
        }
    };

    let initial_idx = if instances.borrow().is_empty() { -1 } else { 0 };
    sync_ui(initial_idx);

    {
        let tx_v = tx.clone();
        rt.spawn(async move {
            if let Ok(vers) = downloader::fetch_mojang_versions().await {
                let rels: Vec<String> = vers.into_iter().filter(|v| v.version_type == "release").map(|v| v.id).collect();
                let _ = tx_v.send(UiMsg::Versions(rels));
            }
        });
    }

    {
        let settings = settings.clone();
        let paths = paths.clone();
        let rt = rt.clone();
        let tx = tx.clone();
        ui.on_username_changed(move |name| {
            let s = name.to_string();
            settings.borrow_mut().username = s.clone();
            if let Ok(j) = serde_json::to_string_pretty(&*settings.borrow()) {
                let _ = fs::write(paths.settings_path(), j);
            }
            fetch_avatar_bg(&rt, tx.clone(), s);
        });
    }

    {
        let sync_ui = sync_ui.clone();
        ui.on_select_instance(move |idx| sync_ui(idx));
    }

    {
        let ui_weak = ui.as_weak();
        let instances = instances.clone();
        let paths = paths.clone();
let sync_ui = sync_ui.clone();
ui.on_save_overview(move || {
let Some(ui) = ui_weak.upgrade() else { return; };
let idx = ui.get_selected_idx();
if idx < 0 { return; }
let mut list = instances.borrow_mut();
if let Some(c) = list.get_mut(idx as usize) {
c.name = ui.get_cfg_name().to_string();
c.server_ip = ui.get_cfg_server().to_string();
c.ram_mb = ui.get_cfg_ram().round() as u32;
c.optimize_jvm = ui.get_cfg_optimize();
c.use_discrete_gpu = ui.get_cfg_gpu();
c.jvm_args = ui.get_cfg_jvm().split_whitespace().map(String::from).collect();
save_instance(&paths, c);
}
drop(list);
sync_ui(idx);
});
}
{
let ui_weak = ui.as_weak();
let instances = instances.clone();
let paths = paths.clone();
let sync_ui = sync_ui.clone();
ui.on_delete_instance(move || {
let Some(ui) = ui_weak.upgrade() else { return; };
let idx = ui.get_selected_idx();
if idx < 0 { return; }
let mut list = instances.borrow_mut();
if (idx as usize) < list.len() {
let id = list.remove(idx as usize).id;
let _ = fs::remove_dir_all(paths.instance_dir(&id));
}
let next = if list.is_empty() { -1 } else { 0 };
drop(list);
sync_ui(next);
});
}
{
let ui_weak = ui.as_weak();
let instances = instances.clone();
let paths = paths.clone();
ui.on_open_folder(move |sub| {
let Some(ui) = ui_weak.upgrade() else { return; };
let idx = ui.get_selected_idx();
if let Some(c) = instances.borrow().get(idx as usize) {
let base = paths.instance_game_dir(&c.id);
let target = if sub.is_empty() { base } else { base.join(sub.as_str()) };
open_dir(&target);
}
});
}
// Скриншоты: обновление, просмотр, удаление
{
let sync_screenshots = sync_screenshots.clone();
ui.on_refresh_screenshots(move || sync_screenshots());
}
{
let ui_weak = ui.as_weak();
ui.on_open_screenshot(move |path, name| {
let Some(ui) = ui_weak.upgrade() else { return; };
if let Ok(bytes) = fs::read(path.as_str()) {
if let Some((w, h, raw)) = load_image_from_bytes(&bytes, None) {
ui.set_preview_ss_path(path);
ui.set_preview_ss_name(name);
ui.set_preview_ss_img(rgba_to_slint_image(w, h, raw));
ui.set_show_ss_preview(true);
}
}
});
}
{
let sync_screenshots = sync_screenshots.clone();
ui.on_delete_screenshot(move |path| {
let _ = fs::remove_file(path.as_str());
sync_screenshots();
});
}
// Импорт .mrpack
{
let ui_weak = ui.as_weak();
let rt = rt.clone();
let paths = paths.clone();
let tx = tx.clone();
ui.on_import_mrpack(move || {
let Some(file) = rfd::FileDialog::new().add_filter("Modrinth Modpack", &["mrpack"]).pick_file() else { return; };
if let Some(ui) = ui_weak.upgrade() {
ui.set_active_tab(3);
ui.set_console_text("=== Импорт .mrpack ===\n".into());
}
let p = (*paths).clone();
let tx_u = tx.clone();
rt.spawn(async move {
let (ltx, mut lrx) = tokio::sync::mpsc::unbounded_channel::<String>();
let tx_f = tx_u.clone();
tokio::spawn(async move {
while let Some(line) = lrx.recv().await {
if let Some(rest) = line.strip_prefix("@@PROG:") {
let pts: Vec<&str> = rest.splitn(3, ':').collect();
if pts.len() == 3 {
if let (Ok(c), Ok(t)) = (pts[0].parse::<usize>(), pts[1].parse::<usize>()) {
let _ = tx_f.send(UiMsg::Progress(c, t, pts[2].to_string()));
}
}
} else {
let _ = tx_f.send(UiMsg::Log(line));
}
}
});
match mrpack::import_mrpack(&file, &p, ltx).await {
Ok(cfg) => { let _ = tx_u.send(UiMsg::MrpackDone(cfg)); }
Err(e) => { let _ = tx_u.send(UiMsg::Log(format!("[Ошибка] {:#}", e))); }
}
let _ = tx_u.send(UiMsg::ProgressClear);
});
});
}
// Запуск игры
{
 let ui_weak = ui.as_weak();
 let instances = instances.clone();
 let paths = paths.clone();
 let rt = rt.clone();
 let tx = tx.clone();
 let discord = discord.clone();
 ui.on_play_clicked(move || {
 let Some(ui) = ui_weak.upgrade() else { return; };
 let idx = ui.get_selected_idx();
 let Some(cfg) = instances.borrow().get(idx as usize).cloned() else { return; };
 ui.set_is_running(true);
 ui.set_active_tab(3);
 ui.set_console_text(format!("=== Подготовка {} ===\n", cfg.name).into());
 discord.borrow_mut().set_playing(&cfg, discord::now_ms());
let p = (*paths).clone();
let user = ui.get_username().to_string();
let tx_u = tx.clone();
let inst_id = cfg.id.clone();
rt.spawn(async move {
let started = std::time::Instant::now();
let (ltx, mut lrx) = tokio::sync::mpsc::unbounded_channel::<String>();
let tx_f = tx_u.clone();
tokio::spawn(async move {
while let Some(line) = lrx.recv().await {
if let Some(rest) = line.strip_prefix("@@PROG:") {
let pts: Vec<&str> = rest.splitn(3, ':').collect();
if pts.len() == 3 {
if let (Ok(c), Ok(t)) = (pts[0].parse::<usize>(), pts[1].parse::<usize>()) {
let _ = tx_f.send(UiMsg::Progress(c, t, pts[2].to_string()));
}
}
} else {
let _ = tx_f.send(UiMsg::Log(line));
}
}
});
let res: anyhow::Result<()> = async {
let details = downloader::prepare_instance(&cfg, &p, &ltx).await?;
let req_java = details.java_version.as_ref().map(|j| j.major_version).unwrap_or(17);
let java_bin = java::ensure_java(req_java, &p, &ltx).await?;
let _ = tx_u.send(UiMsg::ProgressClear);
runner::launch_game(&java_bin, &cfg, &details, &user, &p, ltx.clone()).await?;
Ok(())
}.await;
if let Err(e) = res {
let _ = tx_u.send(UiMsg::Log(format!("[ОШИБКА] {:#}", e)));
}
let _ = tx_u.send(UiMsg::ProgressClear);
let mins = (started.elapsed().as_secs() / 60).max(1);
let _ = tx_u.send(UiMsg::LaunchDone(inst_id, mins));
});
});
}
// Modrinth поиск и асинхронная загрузка обложек модов
{
let ui_weak = ui.as_weak();
let instances = instances.clone();
let rt = rt.clone();
let tx = tx.clone();
ui.on_search_mods(move || {
let Some(ui) = ui_weak.upgrade() else { return; };
let idx = ui.get_selected_idx();
let Some(cfg) = instances.borrow().get(idx as usize).cloned() else { return; };
let q = ui.get_mod_query().to_string();
let strict = ui.get_mod_strict();
let kind = kind_from_idx(ui.get_content_kind());
let loader = cfg.loader.modrinth_slug().unwrap_or("fabric").to_string();
let tx_u = tx.clone();
rt.spawn(async move {
if let Ok(hits) = modrinth::search_mods(&q, &cfg.mc_version, &loader, kind, strict).await {
let icon_urls: Vec<(usize, String)> = hits
.iter()
.enumerate()
.filter_map(|(i, h)| h.icon_url.clone().filter(|u| !u.is_empty()).map(|u| (i, u)))
.collect();
let _ = tx_u.send(UiMsg::SearchHits(hits));
for (idx, url) in icon_urls {
let tx_ic = tx_u.clone();
tokio::spawn(async move {
if let Ok(resp) = reqwest::get(&url).await {
if let Ok(bytes) = resp.bytes().await {
if let Some((w, h, raw)) = load_image_from_bytes(&bytes, Some(64)) {
let _ = tx_ic.send(UiMsg::ModIconLoaded(idx, w, h, raw));
}
}
}
});
}
}
});
});
}
{
let ui_weak = ui.as_weak();
let instances = instances.clone();
let paths = paths.clone();
let rt = rt.clone();
let tx = tx.clone();
ui.on_install_mod(move |pid| {
let Some(ui) = ui_weak.upgrade() else { return; };
let idx = ui.get_selected_idx();
let Some(cfg) = instances.borrow().get(idx as usize).cloned() else { return; };
let kind = kind_from_idx(ui.get_content_kind());
let loader = cfg.loader.modrinth_slug().unwrap_or("fabric").to_string();
let dir = paths.instance_game_dir(&cfg.id).join(kind.folder_name());
let tx_u = tx.clone();
let pid_s = pid.to_string();
rt.spawn(async move {
match modrinth::install_mod_with_deps(&pid_s, &cfg.mc_version, &loader, kind, &dir).await {
Ok(_) => { let _ = tx_u.send(UiMsg::InstallDone); }
Err(e) => { let _ = tx_u.send(UiMsg::Log(format!("[Modrinth] {:#}", e))); }
}
});
});
}
{
let ui_weak = ui.as_weak();
let sync_ui = sync_ui.clone();
ui.on_change_content_kind(move |_| {
if let Some(ui) = ui_weak.upgrade() {
sync_ui(ui.get_selected_idx());
ui.invoke_search_mods();
}
});
}
{
let ui_weak = ui.as_weak();
let sync_ui = sync_ui.clone();
ui.on_toggle_mod(move |p, en| {
let _ = modrinth::toggle_mod(&InstalledMod { filename: String::new(), path: p.to_string().into(), enabled: en });
if let Some(ui) = ui_weak.upgrade() { sync_ui(ui.get_selected_idx()); }
});
}
{
let ui_weak = ui.as_weak();
let sync_ui = sync_ui.clone();
ui.on_delete_mod(move |p| {
let _ = modrinth::delete_mod(&InstalledMod { filename: String::new(), path: p.to_string().into(), enabled: true });
if let Some(ui) = ui_weak.upgrade() { sync_ui(ui.get_selected_idx()); }
});
}
{
let ui_weak = ui.as_weak();
let rt = rt.clone();
let tx = tx.clone();
ui.on_loader_choice_changed(move || {
let Some(ui) = ui_weak.upgrade() else { return; };
let l_idx = ui.get_new_loader_idx();
if l_idx == 0 { return; }
let m_idx = ui.get_new_mc_idx() as usize;
let mc_ver = ui.get_mc_versions().row_data(m_idx).map(|s| s.to_string()).unwrap_or_else(|| "1.20.1".into());
let tx_u = tx.clone();
rt.spawn(async move {
let res = match l_idx {
1 => downloader::fetch_fabric_versions(&mc_ver).await,
2 => downloader::fetch_quilt_versions(&mc_ver).await,
3 => downloader::fetch_neoforge_versions(&mc_ver).await,
4 => downloader::fetch_forge_versions(&mc_ver).await,
_ => Ok(Vec::new()),
};
if let Ok(v) = res { let _ = tx_u.send(UiMsg::LoaderVersions(v)); }
});
});
}
{
let ui_weak = ui.as_weak();
let instances = instances.clone();
let paths = paths.clone();
let sync_ui = sync_ui.clone();
ui.on_confirm_create(move || {
let Some(ui) = ui_weak.upgrade() else { return; };
let m_idx = ui.get_new_mc_idx() as usize;
let mc_ver = ui.get_mc_versions().row_data(m_idx).map(|s| s.to_string()).unwrap_or_else(|| "1.20.1".into());
let l_idx = ui.get_new_loader_idx();
let lv_idx = ui.get_new_loader_ver_idx() as usize;
let l_ver = ui.get_loader_versions().row_data(lv_idx).map(|s| s.to_string()).unwrap_or_default();
let loader = match l_idx {
1 => LoaderType::Fabric { loader_version: l_ver },
2 => LoaderType::Quilt { loader_version: l_ver },
3 => LoaderType::NeoForge { loader_version: l_ver },
4 => LoaderType::Forge { loader_version: l_ver },
_ => LoaderType::Vanilla,
};
let id = format!("inst_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs());
let cfg = InstanceConfig {
id,
name: ui.get_new_name().to_string(),
mc_version: mc_ver,
loader,
ram_mb: 4096,
jvm_args: vec![],
optimize_jvm: true,
use_discrete_gpu: false,
server_ip: String::new(),
playtime_minutes: 0,
};
save_instance(&paths, &cfg);
instances.borrow_mut().push(cfg);
let new_idx = (instances.borrow().len() as i32) - 1;
ui.set_show_create(false);
sync_ui(new_idx);
});
}
 let timer = slint::Timer::default();
 let ui_weak = ui.as_weak();
 let discord = discord.clone();
 let mut tick_count: u64 = 0;
 timer.start(slint::TimerMode::Repeated, Duration::from_millis(33), move || {
 let Some(ui) = ui_weak.upgrade() else { return; };
 tick_count = tick_count.wrapping_add(1);
 discord.borrow_mut().tick();
// Световой блик (shimmer) на кнопке ИГРАТЬ каждые ~3.5 секунды
let phase = (tick_count % 110) as f32 / 35.0;
ui.set_shimmer_pos(if phase <= 1.4 { -0.3 + phase } else { -0.4 });
while let Ok(msg) = rx.try_recv() {
match msg {
UiMsg::Log(line) => {
let mut txt = ui.get_console_text().to_string();
txt.push_str(&line);
txt.push('\n');
ui.set_console_text(txt.into());
}
UiMsg::Progress(c, t, lbl) => {
let pct = if t > 0 { c as f32 / t as f32 } else { 0.0 };
ui.set_progress_val(pct);
ui.set_progress_text(format!("{}: {} / {} ({}%)", lbl, c, t, (pct * 100.0) as u32).into());
}
UiMsg::ProgressClear => {
ui.set_progress_text("".into());
}
UiMsg::Versions(vers) => {
let m: Vec<SharedString> = vers.into_iter().map(Into::into).collect();
ui.set_mc_versions(ModelRc::new(VecModel::from(m)));
}
UiMsg::LoaderVersions(vers) => {
let m: Vec<SharedString> = vers.into_iter().map(Into::into).collect();
ui.set_loader_versions(ModelRc::new(VecModel::from(m)));
ui.set_new_loader_ver_idx(0);
}
UiMsg::SearchHits(hits) => {
let items: Vec<ModItem> = hits.into_iter().map(|h| ModItem {
project_id: h.project_id.into(),
title: h.title.into(),
description: h.description.into(),
downloads: (if h.downloads >= 1_000_000 {
    format!("⬇ {:.1}M", h.downloads as f64 / 1_000_000.0)
} else if h.downloads >= 1_000 {
    format!("⬇ {:.1}K", h.downloads as f64 / 1_000.0)
} else {
    format!("⬇ {}", h.downloads)
}).into(),
icon: Image::default(),
has_icon: false,
}).collect();
ui.set_search_results(ModelRc::new(VecModel::from(items)));
}
UiMsg::ModIconLoaded(idx, w, h, raw) => {
let model = ui.get_search_results();
if let Some(mut item) = model.row_data(idx) {
item.icon = rgba_to_slint_image(w, h, raw);
item.has_icon = true;
model.set_row_data(idx, item);
}
}
UiMsg::AvatarLoaded(w, h, raw) => {
ui.set_avatar_img(rgba_to_slint_image(w, h, raw));
ui.set_has_avatar(true);
}
UiMsg::InstallDone => {
sync_ui(ui.get_selected_idx());
}
UiMsg::MrpackDone(cfg) => {
instances.borrow_mut().push(cfg);
let idx = (instances.borrow().len() as i32) - 1;
sync_ui(idx);
}
 UiMsg::LaunchDone(id, mins) => {
 ui.set_is_running(false);
 discord.borrow_mut().stop_playing(None);
 if let Some(c) = instances.borrow_mut().iter_mut().find(|i| i.id == id) {
 c.playtime_minutes += mins;
 save_instance(&paths, c);
 }
 sync_ui(ui.get_selected_idx());
 }
}
}
});
ui.run()
}
