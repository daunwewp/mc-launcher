pub mod downloader;
pub mod java;
pub mod models;
pub mod runner;

use eframe::egui;
use models::{InstanceConfig, LauncherPaths, LoaderType, ManifestVersion};
use std::fs;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use tokio::runtime::Runtime;

enum UiEvent {
    Log(String),
    VersionsLoaded(Vec<ManifestVersion>),
    FabricLoadersLoaded(Vec<String>),
    LaunchFinished,
}

struct McLauncherApp {
    rt: Runtime,
    paths: LauncherPaths,
    instances: Vec<InstanceConfig>,
    selected_idx: Option<usize>,

    username: String,
    logs: Vec<String>,
    is_running: bool,

    show_create_modal: bool,
    new_name: String,
    version_search: String,
    only_releases: bool,
    all_versions: Vec<ManifestVersion>,
    selected_mc_ver: String,
    use_fabric: bool,
    fabric_loaders: Vec<String>,
    selected_fabric_ver: String,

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

        let (tx, rx) = mpsc::channel();
        let instances = Self::load_instances(&paths);
        let selected_idx = if instances.is_empty() { None } else { Some(0) };

        let app = Self {
            rt,
            paths,
            instances,
            selected_idx,
            username: "Player".to_string(),
            logs: vec!["Лаунчер готов к работе.".to_string()],
            is_running: false,
            show_create_modal: false,
            new_name: "Новый профиль".to_string(),
            version_search: String::new(),
            only_releases: true,
            all_versions: Vec::new(),
            selected_mc_ver: "1.20.1".to_string(),
            use_fabric: false,
            fabric_loaders: Vec::new(),
            selected_fabric_ver: String::new(),
            tx,
            rx,
        };

        app.fetch_versions_bg();
        app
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

    fn fetch_versions_bg(&self) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match downloader::fetch_mojang_versions().await {
                Ok(vers) => { let _ = tx.send(UiEvent::VersionsLoaded(vers)); }
                Err(e) => { let _ = tx.send(UiEvent::Log(format!("[Ошибка] Не удалось загрузить версии: {}", e))); }
            }
        });
    }

    fn fetch_fabric_bg(&self, mc_ver: String) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match downloader::fetch_fabric_versions(&mc_ver).await {
                Ok(loaders) => { let _ = tx.send(UiEvent::FabricLoadersLoaded(loaders)); }
                Err(e) => { let _ = tx.send(UiEvent::Log(format!("[Fabric] Ошибка списка: {}", e))); }
            }
        });
    }

    fn start_launch(&mut self, cfg: InstanceConfig) {
        self.is_running = true;
        self.logs.clear();
        self.logs.push(format!("=== Подготовка {} ===", cfg.name));

        let paths = self.paths.clone();
        let username = self.username.trim().to_string();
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
                UiEvent::FabricLoadersLoaded(loaders) => {
                    self.selected_fabric_ver = loaders.first().cloned().unwrap_or_default();
                    self.fabric_loaders = loaders;
                }
                UiEvent::LaunchFinished => {
                    self.is_running = false;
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
                    if self.use_fabric && !self.selected_mc_ver.is_empty() {
                        self.fetch_fabric_bg(self.selected_mc_ver.clone());
                    }
                }

                ui.add_space(8.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (idx, inst) in self.instances.iter().enumerate() {
                        let selected = self.selected_idx == Some(idx);
                        let badge = match &inst.loader {
                            LoaderType::Vanilla => "Vanilla",
                            LoaderType::Fabric { .. } => "Fabric",
                        };
                        let label = format!("{}\n{} ({})", inst.name, inst.mc_version, badge);
                        if ui.selectable_label(selected, label).clicked() {
                            self.selected_idx = Some(idx);
                        }
                        ui.add_space(4.0);
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Никнейм:");
                ui.add(egui::TextEdit::singleline(&mut self.username).desired_width(180.0));
            });
            ui.separator();

            if let Some(idx) = self.selected_idx {
                if let Some(cfg) = self.instances.get_mut(idx) {
                    ui.heading(&cfg.name);
                    ui.label(format!("Версия: {} | Загрузчик: {:?}", cfg.mc_version, cfg.loader));
                    ui.add_space(8.0);

                    let mut changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Выделено ОЗУ (МБ):");
                        if ui.add(egui::Slider::new(&mut cfg.ram_mb, 1024..=16384).step_by(512.0)).changed() {
                            changed = true;
                        }
                    });

                    let mut jvm_str = cfg.jvm_args.join(" ");
                    ui.horizontal(|ui| {
                        ui.label("JVM аргументы:");
                        if ui.add(egui::TextEdit::singleline(&mut jvm_str).desired_width(400.0)).changed() {
                            cfg.jvm_args = jvm_str.split_whitespace().map(String::from).collect();
                            changed = true;
                        }
                    });

                    let cfg_clone = cfg.clone();
                    if changed {
                        self.save_instance(&cfg_clone);
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let play_btn = egui::Button::new(egui::RichText::new(if self.is_running { "Запуск / В игре..." } else { "▶  ИГРАТЬ" }).strong().color(egui::Color32::BLACK)).fill(egui::Color32::from_rgb(30, 215, 96)).min_size(egui::vec2(140.0, 36.0));
                        if ui.add_enabled(!self.is_running, play_btn).clicked() {
                            self.start_launch(cfg_clone.clone());
                        }

                        if ui.button("Открыть папку").clicked() {
                            let dir = self.paths.instance_game_dir(&cfg_clone.id);
                            let _ = fs::create_dir_all(&dir);
                            let _ = Command::new("xdg-open").arg(dir).spawn();
                        }

                        if ui.button("Удалить").clicked() {
                            let _ = fs::remove_dir_all(self.paths.instance_dir(&cfg_clone.id));
                            self.instances.remove(idx);
                            self.selected_idx = if self.instances.is_empty() { None } else { Some(0) };
                        }
                    });
                }
            } else {
                ui.label("Создайте первый профиль слева («+ Новый инстанс»).");
            }

            ui.add_space(10.0);
            ui.separator();
            ui.label("Консоль лаунчера и игры:");
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                for line in &self.logs {
                    ui.monospace(line);
                }
            });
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

                    if prev_ver != self.selected_mc_ver && self.use_fabric {
                        self.fetch_fabric_bg(self.selected_mc_ver.clone());
                    }

                    if ui.checkbox(&mut self.use_fabric, "Установить Fabric").changed() && self.use_fabric {
                        self.fetch_fabric_bg(self.selected_mc_ver.clone());
                    }

                    if self.use_fabric {
                        egui::ComboBox::from_label("Версия Fabric")
                            .selected_text(&self.selected_fabric_ver)
                            .show_ui(ui, |ui| {
                                for fl in &self.fabric_loaders {
                                    ui.selectable_value(&mut self.selected_fabric_ver, fl.clone(), fl);
                                }
                            });
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Создать").clicked() {
                            let id = format!(
                                "inst_{}",
                                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
                            );
                            let loader = if self.use_fabric && !self.selected_fabric_ver.is_empty() {
                                LoaderType::Fabric { loader_version: self.selected_fabric_ver.clone() }
                            } else {
                                LoaderType::Vanilla
                            };
                            let cfg = InstanceConfig {
                                id,
                                name: self.new_name.trim().to_string(),
                                mc_version: self.selected_mc_ver.clone(),
                                loader,
                                ram_mb: 4096,
                                jvm_args: vec![],
                            };
                            self.save_instance(&cfg);
                            self.instances.push(cfg);
                            self.selected_idx = Some(self.instances.len() - 1);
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
        viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "MC Launcher",
        options,
        Box::new(|cc| Ok(Box::new(McLauncherApp::new(cc)))),
    )
}
