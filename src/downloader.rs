use crate::java;
use crate::models::{
is_library_allowed, maven_to_path, native_classifier_key, AssetIndexFile, FabricLoaderEntry,
InstanceConfig, LauncherPaths, LoaderType, ManifestVersion, VersionDetails, VersionManifestV2,
};
use anyhow::{anyhow, Context};
use reqwest::Client;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;
use tokio::process::Command;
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

pub async fn fetch_quilt_versions(mc_version: &str) -> anyhow::Result<Vec<String>> {
let url = format!(concat!("https://", "meta.", "quiltmc.org", "/v3/versions/loader/{}"), mc_version);
let entries: Vec<FabricLoaderEntry> = reqwest::get(&url).await?.error_for_status()?.json().await?;
Ok(entries.into_iter().map(|e| e.loader.version).collect())
}

#[derive(Deserialize)]
struct NeoForgeVersionsResp {
versions: Vec<String>,
}

pub async fn fetch_neoforge_versions(mc_version: &str) -> anyhow::Result<Vec<String>> {
let url = concat!("https://", "maven.", "neoforged.net", "/api/maven/versions/releases/net/neoforged/neoforge");
let resp: NeoForgeVersionsResp = reqwest::get(url).await?.error_for_status()?.json().await?;
let prefix = mc_version.strip_prefix("1.").unwrap_or(mc_version);
let prefix_dot = format!("{}.", prefix);

let mut matched: Vec<String> = resp
.versions
.into_iter()
.filter(|v| v.starts_with(&prefix_dot) || v == prefix)
.collect();
matched.reverse();
Ok(matched)
}

pub async fn fetch_forge_versions(mc_version: &str) -> anyhow::Result<Vec<String>> {
let url = concat!("https://", "maven.", "minecraftforge.net", "/net/minecraftforge/forge/maven-metadata.xml");
let xml = reqwest::get(url).await?.error_for_status()?.text().await?;
let prefix = format!("{}-", mc_version);
let mut matched = Vec::new();

for line in xml.lines() {
let trimmed = line.trim();
if let Some(rest) = trimmed.strip_prefix("<version>") {
if let Some(ver) = rest.strip_suffix("</version>") {
if ver.starts_with(&prefix) {
matched.push(ver.to_string());
}
}
}
}
matched.reverse();
Ok(matched)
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

match &config.loader {
LoaderType::Vanilla => {}
LoaderType::Fabric { loader_version } => {
log(log_tx, format!("[Fabric] Загрузка профиля Fabric {}...", loader_version));
let url = format!(
"https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
config.mc_version, loader_version
);
let profile: VersionDetails = client.get(&url).send().await?.error_for_status()?.json().await?;
merge_profile(&mut details, profile);
}
LoaderType::Quilt { loader_version } => {
log(log_tx, format!("[Quilt] Загрузка профиля Quilt {}...", loader_version));
let url = format!(
concat!("https://", "meta.", "quiltmc.org", "/v3/versions/loader/{}/{}/profile/json"),
config.mc_version, loader_version
);
let profile: VersionDetails = client.get(&url).send().await?.error_for_status()?.json().await?;
merge_profile(&mut details, profile);
}
LoaderType::NeoForge { loader_version } => {
let profile_id = format!("neoforge-{}", loader_version);
let profile_json_path = paths.versions_dir().join(&profile_id).join(format!("{}.json", profile_id));
if !profile_json_path.exists() {
let installer_url = format!(
concat!("https://", "maven.", "neoforged.net", "/releases/net/neoforged/neoforge/{}/neoforge-{}-installer.jar"),
loader_version, loader_version
);
let installer_path = paths.loaders_dir().join(format!("neoforge-{}-installer.jar", loader_version));
run_modloader_installer(&client, &installer_url, &installer_path, &details, paths, log_tx, "NeoForge").await?;
}
let raw = fs::read_to_string(&profile_json_path)
.context("Не найден JSON-профиль NeoForge после установки")?;
let profile: VersionDetails = serde_json::from_str(&raw)?;
merge_profile(&mut details, profile);
}
LoaderType::Forge { loader_version } => {
let short_ver = loader_version
.strip_prefix(&format!("{}-", config.mc_version))
.unwrap_or(loader_version);
let profile_id = format!("{}-forge-{}", config.mc_version, short_ver);
let profile_json_path = paths.versions_dir().join(&profile_id).join(format!("{}.json", profile_id));
if !profile_json_path.exists() {
let installer_url = format!(
concat!("https://", "maven.", "minecraftforge.net", "/net/minecraftforge/forge/{}/forge-{}-installer.jar"),
loader_version, loader_version
);
let installer_path = paths.loaders_dir().join(format!("forge-{}-installer.jar", loader_version));
run_modloader_installer(&client, &installer_url, &installer_path, &details, paths, log_tx, "Forge").await?;
}
let raw = fs::read_to_string(&profile_json_path)
.context("Не найден JSON-профиль Forge после установки")?;
let profile: VersionDetails = serde_json::from_str(&raw)?;
merge_profile(&mut details, profile);
}
}

let natives_dir = paths.instance_natives_dir(&config.id);
fs::create_dir_all(&natives_dir)?;
let native_key = native_classifier_key();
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
if !artifact.url.is_empty() {
download_file(&client, &artifact.url, &dest, artifact.sha1.as_deref()).await?;
}

if lib.name.contains(native_key) && !lib.name.contains("arm") && dest.exists() {
extract_native_jar(&dest, &natives_dir)?;
}
} else if let Some(rel_path) = maven_to_path(&lib.name) {
let base = lib.url.as_deref().unwrap_or("https://libraries.minecraft.net/");
let full_url = format!("{}/{}", base.trim_end_matches('/'), rel_path);
let dest = paths.libraries_dir().join(&rel_path);
let _ = download_file(&client, &full_url, &dest, None).await;
}

if let Some(classifiers) = lib.downloads.as_ref().and_then(|d| d.classifiers.as_ref()) {
if let Some(native_art) = classifiers.get(native_key) {
let rel_path = native_art
.path
.clone()
.unwrap_or_else(|| format!("natives/{}.jar", lib.name.replace(':', "_")));
let dest = paths.libraries_dir().join(&rel_path);
if !native_art.url.is_empty() {
download_file(&client, &native_art.url, &dest, native_art.sha1.as_deref()).await?;
}
if dest.exists() {
extract_native_jar(&dest, &natives_dir)?;
}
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
fn merge_profile(base: &mut VersionDetails, overlay: VersionDetails) {
base.main_class = overlay.main_class;
base.libraries.extend(overlay.libraries);
if let Some(ov_args) = overlay.arguments {
let target_args = base.arguments.get_or_insert_with(|| crate::models::ArgumentsBlock {
game: vec![],
jvm: vec![],
});
target_args.jvm.extend(ov_args.jvm);
target_args.game.extend(ov_args.game);
}
}
async fn run_modloader_installer(
client: &Client,
installer_url: &str,
installer_path: &Path,
details: &VersionDetails,
paths: &LauncherPaths,
log_tx: &UnboundedSender<String>,
label: &str,
) -> anyhow::Result<()> {
log(log_tx, format!("[{}] Скачивание официального установщика...", label));
download_file(client, installer_url, installer_path, None).await?;
// Официальный installer требует наличия launcher_profiles.json в целевой директории
let profiles_stub = paths.base_dir.join("launcher_profiles.json");
if !profiles_stub.exists() {
fs::write(&profiles_stub, r#"{"profiles":{}}"#)?;
}
let required_java = details.java_version.as_ref().map(|j| j.major_version).unwrap_or(17);
let java_bin = java::ensure_java(required_java, paths, log_tx).await?;
log(log_tx, format!("[{}] Запуск установки (это может занять 30-60 сек)...", label));
let output = Command::new(&java_bin)
.arg("-jar")
.arg(installer_path)
.arg("--installClient")
.arg(&paths.base_dir)
.output()
.await?;
if !output.status.success() {
let err_text = String::from_utf8_lossy(&output.stderr);
return Err(anyhow!("Ошибка установщика {}: {}", label, err_text));
}
log(log_tx, format!("[{}] Установка завершена.", label));
Ok(())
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
