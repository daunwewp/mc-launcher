use crate::models::{
    is_library_allowed, maven_to_path, AssetIndexFile, FabricLoaderEntry, InstanceConfig,
    LauncherPaths, LoaderType, ManifestVersion, VersionDetails, VersionManifestV2,
};
use anyhow::Context;
use reqwest::Client;
use sha1::{Digest, Sha1};
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Semaphore;
use zip::ZipArchive;

fn log(tx: &UnboundedSender<String>, msg: impl Into<String>) {
    let _ = tx.send(msg.into());
}

fn sha1_matches(path: &Path, expected: Option<&str>) -> bool {
    let Ok(bytes) = fs::read(path) else { return false; };
    let Some(expected_hash) = expected else { return true; };
    let mut hasher = Sha1::new();
    hasher.update(&bytes);
    let actual = format!("{:x}", hasher.finalize());
    actual.eq_ignore_ascii_case(expected_hash)
}

async fn download_file(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
) -> anyhow::Result<()> {
    if dest.exists() && sha1_matches(dest, expected_sha1) {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = client.get(url).send().await?.error_for_status()?.bytes().await?;
    fs::write(dest, &bytes)?;
    Ok(())
}

pub async fn fetch_mojang_versions() -> anyhow::Result<Vec<ManifestVersion>> {
    let url = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
    let manifest: VersionManifestV2 = reqwest::get(url).await?.error_for_status()?.json().await?;
    Ok(manifest.versions)
}

pub async fn fetch_fabric_versions(mc_version: &str) -> anyhow::Result<Vec<String>> {
    let url = format!("https://meta.fabricmc.net/v2/versions/loader/{}", mc_version);
    let entries: Vec<FabricLoaderEntry> = reqwest::get(&url).await?.error_for_status()?.json().await?;
    Ok(entries.into_iter().map(|e| e.loader.version).collect())
}

pub async fn prepare_instance(
    config: &InstanceConfig,
    paths: &LauncherPaths,
    log_tx: &UnboundedSender<String>,
) -> anyhow::Result<VersionDetails> {
    let client = Client::new();
    log(log_tx, format!("[Download] Проверка версии {}...", config.mc_version));

    let versions = fetch_mojang_versions().await?;
    let ver_meta = versions
        .into_iter()
        .find(|v| v.id == config.mc_version)
        .context("Версия Minecraft не найдена в манифесте Mojang")?;

    let ver_dir = paths.versions_dir().join(&config.mc_version);
    fs::create_dir_all(&ver_dir)?;
    let ver_json_path = ver_dir.join(format!("{}.json", config.mc_version));
    download_file(&client, &ver_meta.url, &ver_json_path, None).await?;

    let raw_json = fs::read_to_string(&ver_json_path)?;
    let mut details: VersionDetails = serde_json::from_str(&raw_json)?;

    if let Some(client_dl) = details.downloads.as_ref().and_then(|d| d.client.as_ref()) {
        let client_jar = ver_dir.join(format!("{}.jar", config.mc_version));
        log(log_tx, "[Download] Проверка client.jar...");
        download_file(&client, &client_dl.url, &client_jar, client_dl.sha1.as_deref()).await?;
    }

    if let LoaderType::Fabric { loader_version } = &config.loader {
        log(log_tx, format!("[Fabric] Загрузка профиля Fabric {}...", loader_version));
        let fabric_url = format!(
            "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
            config.mc_version, loader_version
        );
        let fabric_profile: VersionDetails = client
            .get(&fabric_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        details.main_class = fabric_profile.main_class;
        details.libraries.extend(fabric_profile.libraries);
        if let Some(fab_args) = fabric_profile.arguments {
            let target_args = details.arguments.get_or_insert_with(|| crate::models::ArgumentsBlock {
                game: vec![],
                jvm: vec![],
            });
            target_args.jvm.extend(fab_args.jvm);
            target_args.game.extend(fab_args.game);
        }
    }

    let natives_dir = paths.instance_natives_dir(&config.id);
    fs::create_dir_all(&natives_dir)?;
    log(log_tx, format!("[Download] Проверка библиотек ({} шт.)...", details.libraries.len()));

    for lib in &details.libraries {
        if !is_library_allowed(&lib.rules) {
            continue;
        }

        if let Some(artifact) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
            let rel_path = artifact
                .path
                .clone()
                .or_else(|| maven_to_path(&lib.name))
                .context("Не удалось определить путь библиотеки")?;
            let dest = paths.libraries_dir().join(&rel_path);
            download_file(&client, &artifact.url, &dest, artifact.sha1.as_deref()).await?;

            if lib.name.contains("natives-linux") && !lib.name.contains("arm") {
                extract_native_jar(&dest, &natives_dir)?;
            }
        } else if let Some(rel_path) = maven_to_path(&lib.name) {
            let base = lib.url.as_deref().unwrap_or("https://libraries.minecraft.net/");
            let full_url = format!("{}/{}", base.trim_end_matches('/'), rel_path);
            let dest = paths.libraries_dir().join(&rel_path);
            download_file(&client, &full_url, &dest, None).await?;
        }

        if let Some(classifiers) = lib.downloads.as_ref().and_then(|d| d.classifiers.as_ref()) {
            if let Some(native_art) = classifiers.get("natives-linux") {
                let rel_path = native_art
                    .path
                    .clone()
                    .unwrap_or_else(|| format!("natives/{}.jar", lib.name.replace(':', "_")));
                let dest = paths.libraries_dir().join(&rel_path);
                download_file(&client, &native_art.url, &dest, native_art.sha1.as_deref()).await?;
                extract_native_jar(&dest, &natives_dir)?;
            }
        }
    }

    if let Some(asset_idx) = &details.asset_index {
        let indexes_dir = paths.assets_dir().join("indexes");
        fs::create_dir_all(&indexes_dir)?;
        let idx_file = indexes_dir.join(format!("{}.json", asset_idx.id));
        download_file(&client, &asset_idx.url, &idx_file, Some(&asset_idx.sha1)).await?;

        let idx_content = fs::read_to_string(&idx_file)?;
        let index_data: AssetIndexFile = serde_json::from_str(&idx_content)?;
        let objects_dir = paths.assets_dir().join("objects");

        let missing: Vec<String> = index_data
            .objects
            .into_values()
            .map(|o| o.hash)
            .filter(|h| !objects_dir.join(&h[..2]).join(h).exists())
            .collect();

        if !missing.is_empty() {
            log(log_tx, format!("[Assets] Скачивание {} файлов ресурсов...", missing.len()));
            let sem = Arc::new(Semaphore::new(16));
            let mut tasks = Vec::new();

            for hash in missing {
                let permit = sem.clone().acquire_owned().await?;
                let c = client.clone();
                let obj_dir = objects_dir.clone();
                tasks.push(tokio::spawn(async move {
                    let _permit = permit;
                    let prefix = &hash[..2];
                    let url = format!("https://resources.download.minecraft.net/{}/{}", prefix, hash);
                    let dest = obj_dir.join(prefix).join(&hash);
                    download_file(&c, &url, &dest, Some(&hash)).await
                }));
            }

            for t in tasks {
                t.await??;
            }
        }
        log(log_tx, "[Assets] Ресурсы проверены.");
    }

    Ok(details)
}

fn extract_native_jar(jar_path: &Path, natives_dir: &Path) -> anyhow::Result<()> {
    let bytes = fs::read(jar_path)?;
    let reader = Cursor::new(bytes);
    let mut zip = ZipArchive::new(reader)?;

    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let name = file.name().to_string();
        if file.is_dir() || name.starts_with("META-INF") {
            continue;
        }
        if let Some(file_name) = Path::new(&name).file_name() {
            let out_path = natives_dir.join(file_name);
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)?;
            fs::write(out_path, buf)?;
        }
    }
    Ok(())
}
