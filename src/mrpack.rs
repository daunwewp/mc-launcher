use crate::models::{InstanceConfig, LauncherPaths, LoaderType};
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Semaphore;
use zip::ZipArchive;

#[derive(Deserialize, Debug)]
struct MrpackIndex {
    name: String,
    #[serde(default)]
    dependencies: HashMap<String, String>,
    #[serde(default)]
    files: Vec<MrpackFile>,
}

#[derive(Deserialize, Debug)]
struct MrpackFile {
    path: String,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    env: Option<MrpackEnv>,
}

#[derive(Deserialize, Debug)]
struct MrpackEnv {
    #[serde(default)]
    client: String,
}

fn log(tx: &UnboundedSender<String>, msg: impl Into<String>) {
    let _ = tx.send(msg.into());
}

pub async fn import_mrpack(
    mrpack_path: &Path,
    paths: &LauncherPaths,
    log_tx: UnboundedSender<String>,
) -> Result<InstanceConfig> {
    log(&log_tx, format!("[mrpack] Чтение архива {:?}...", mrpack_path.file_name().unwrap_or_default()));

    let archive_bytes = fs::read(mrpack_path).context("Не удалось прочитать файл .mrpack")?;
    let mut zip = ZipArchive::new(Cursor::new(&archive_bytes)).context("Файл не является корректным ZIP-архивом")?;

    let index_json = {
        let mut idx_file = zip
            .by_name("modrinth.index.json")
            .context("В архиве отсутствует modrinth.index.json")?;
        let mut s = String::new();
        idx_file.read_to_string(&mut s)?;
        s
    };

    let index: MrpackIndex = serde_json::from_str(&index_json).context("Ошибка разбора modrinth.index.json")?;

    let mc_version = index
        .dependencies
        .get("minecraft")
        .cloned()
        .ok_or_else(|| anyhow!("В сборке не указана версия Minecraft"))?;

    let loader = if let Some(v) = index.dependencies.get("fabric-loader") {
        LoaderType::Fabric { loader_version: v.clone() }
    } else if let Some(v) = index.dependencies.get("quilt-loader") {
        LoaderType::Quilt { loader_version: v.clone() }
    } else if let Some(v) = index.dependencies.get("neoforge") {
        LoaderType::NeoForge { loader_version: v.clone() }
    } else if let Some(v) = index.dependencies.get("forge") {
        LoaderType::Forge { loader_version: format!("{}-{}", mc_version, v) }
    } else {
        LoaderType::Vanilla
    };

    let id = format!(
        "inst_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );

    let cfg = InstanceConfig {
        id: id.clone(),
        name: index.name.trim().to_string(),
        mc_version,
        loader,
        ram_mb: 4096,
        jvm_args: vec![],
        optimize_jvm: true,
        use_discrete_gpu: false,
        server_ip: String::new(),
        playtime_minutes: 0,
    };

    let game_dir = paths.instance_game_dir(&id);
    fs::create_dir_all(&game_dir)?;

    log(&log_tx, "[mrpack] Распаковка конфигов и overrides...");
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let rel_opt = name
            .strip_prefix("overrides/")
            .or_else(|| name.strip_prefix("client-overrides/"));

        if let Some(rel) = rel_opt {
            if rel.is_empty() || rel.contains("..") {
                continue;
            }
            let out_path = game_dir.join(rel);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf)?;
            fs::write(out_path, buf)?;
        }
    }

    let client_files: Vec<MrpackFile> = index
        .files
        .into_iter()
        .filter(|f| {
            f.env
                .as_ref()
                .map(|e| e.client != "unsupported")
                .unwrap_or(true)
        })
        .collect();

    log(&log_tx, format!("[mrpack] Скачивание {} файлов сборки...", client_files.len()));
    let client = Client::builder()
        .user_agent("daunwewp/mc-launcher/0.4.3")
        .build()?;
    let sem = Arc::new(Semaphore::new(8));
    let mut tasks = Vec::new();

    for f in client_files {
        if f.path.contains("..") || f.downloads.is_empty() {
            continue;
        }
        let permit = sem.clone().acquire_owned().await?;
        let c = client.clone();
        let dest = game_dir.join(&f.path);
        let urls = f.downloads;
        let tx = log_tx.clone();

        tasks.push(tokio::spawn(async move {
            let _permit = permit;
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            for url in &urls {
                if let Ok(resp) = c.get(url).send().await {
                    if let Ok(ok_resp) = resp.error_for_status() {
                        if let Ok(bytes) = ok_resp.bytes().await {
                            fs::write(&dest, &bytes)?;
                            return Ok::<(), anyhow::Error>(());
                        }
                    }
                }
            }
            let _ = tx.send(format!("[mrpack] Не удалось скачать: {}", dest.display()));
            Ok(())
        }));
    }

    for t in tasks {
        t.await??;
    }

    let inst_dir = paths.instance_dir(&id);
    fs::create_dir_all(&inst_dir)?;
    fs::write(paths.instance_config_path(&id), serde_json::to_string_pretty(&cfg)?)?;

    log(&log_tx, format!("[mrpack] Сборка '{}' успешно импортирована!", cfg.name));
    Ok(cfg)
}
