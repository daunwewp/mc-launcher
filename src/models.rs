use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct VersionManifestV2 {
pub latest: LatestVersions,
pub versions: Vec<ManifestVersion>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatestVersions {
pub release: String,
pub snapshot: String,
}

#[derive(Serialize, Debug, Clone, Deserialize)]
pub struct ManifestVersion {
pub id: String,
#[serde(rename = "type")]
pub version_type: String,
pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FabricLoaderEntry {
pub loader: FabricLoaderInfo,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FabricLoaderInfo {
pub version: String,
#[serde(default)]
pub stable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionDetails {
pub id: String,
#[serde(rename = "type", default)]
pub version_type: Option<String>,
#[serde(rename = "mainClass")]
pub main_class: String,
#[serde(rename = "assetIndex")]
pub asset_index: Option<AssetIndexInfo>,
pub downloads: Option<VersionDownloads>,
#[serde(default)]
pub libraries: Vec<Library>,
#[serde(rename = "javaVersion")]
pub java_version: Option<JavaVersionInfo>,
#[serde(rename = "minecraftArguments")]
pub minecraft_arguments: Option<String>,
pub arguments: Option<ArgumentsBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JavaVersionInfo {
#[serde(rename = "majorVersion")]
pub major_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetIndexInfo {
pub id: String,
pub sha1: String,
pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionDownloads {
pub client: Option<DownloadArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadArtifact {
pub path: Option<String>,
pub sha1: Option<String>,
pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
pub name: String,
pub url: Option<String>,
pub downloads: Option<LibraryDownloads>,
pub rules: Option<Vec<OsRule>>,
pub natives: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryDownloads {
pub artifact: Option<DownloadArtifact>,
pub classifiers: Option<HashMap<String, DownloadArtifact>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsRule {
pub action: String,
pub os: Option<OsTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsTarget {
pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArgumentsBlock {
#[serde(default)]
pub game: Vec<serde_json::Value>,
#[serde(default)]
pub jvm: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetIndexFile {
pub objects: HashMap<String, AssetObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetObject {
pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LoaderType {
Vanilla,
Fabric { loader_version: String },
Quilt { loader_version: String },
NeoForge { loader_version: String },
Forge { loader_version: String },
}

impl LoaderType {
pub fn short_name(&self) -> &'static str {
match self {
LoaderType::Vanilla => "Vanilla",
LoaderType::Fabric { .. } => "Fabric",
LoaderType::Quilt { .. } => "Quilt",
LoaderType::NeoForge { .. } => "NeoForge",
LoaderType::Forge { .. } => "Forge",
}
}

pub fn display_name(&self) -> String {
match self {
LoaderType::Vanilla => "Vanilla".to_string(),
LoaderType::Fabric { loader_version } => format!("Fabric {}", loader_version),
LoaderType::Quilt { loader_version } => format!("Quilt {}", loader_version),
LoaderType::NeoForge { loader_version } => format!("NeoForge {}", loader_version),
LoaderType::Forge { loader_version } => format!("Forge {}", loader_version),
}
}

pub fn modrinth_slug(&self) -> Option<&'static str> {
match self {
LoaderType::Vanilla => None,
LoaderType::Fabric { .. } => Some("fabric"),
LoaderType::Quilt { .. } => Some("quilt"),
LoaderType::NeoForge { .. } => Some("neoforge"),
LoaderType::Forge { .. } => Some("forge"),
}
}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceConfig {
pub id: String,
pub name: String,
pub mc_version: String,
pub loader: LoaderType,
pub ram_mb: u32,
#[serde(default)]
pub jvm_args: Vec<String>,
#[serde(default)]
pub optimize_jvm: bool,
#[serde(default)]
pub use_discrete_gpu: bool,
#[serde(default)]
pub server_ip: String,
    #[serde(default)]
    pub playtime_minutes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherSettings {
pub username: String,
pub last_instance_id: Option<String>,
}

impl Default for LauncherSettings {
fn default() -> Self {
Self {
username: "Player".to_string(),
last_instance_id: None,
}
}
}

#[derive(Clone)]
pub struct LauncherPaths {
pub base_dir: PathBuf,
}

impl LauncherPaths {
pub fn new() -> anyhow::Result<Self> {
let project_dirs = directories::ProjectDirs::from("com", "mclauncher", "mc-launcher")
.ok_or_else(|| anyhow::anyhow!("Не удалось определить директорию данных приложения"))?;
let base_dir = project_dirs.data_local_dir().to_path_buf();
std::fs::create_dir_all(&base_dir)?;
Ok(Self { base_dir })
}

pub fn settings_path(&self) -> PathBuf { self.base_dir.join("launcher_settings.json") }
pub fn versions_dir(&self) -> PathBuf { self.base_dir.join("versions") }
pub fn assets_dir(&self) -> PathBuf { self.base_dir.join("assets") }
pub fn libraries_dir(&self) -> PathBuf { self.base_dir.join("libraries") }
pub fn runtimes_dir(&self) -> PathBuf { self.base_dir.join("runtimes") }
pub fn loaders_dir(&self) -> PathBuf { self.base_dir.join("loaders") }
pub fn instances_dir(&self) -> PathBuf { self.base_dir.join("instances") }
pub fn instance_dir(&self, id: &str) -> PathBuf { self.instances_dir().join(id) }
pub fn instance_game_dir(&self, id: &str) -> PathBuf { self.instance_dir(id).join("game") }
pub fn instance_mods_dir(&self, id: &str) -> PathBuf { self.instance_game_dir(id).join("mods") }
pub fn instance_natives_dir(&self, id: &str) -> PathBuf { self.instance_dir(id).join("natives") }
pub fn instance_config_path(&self, id: &str) -> PathBuf { self.instance_dir(id).join("instance.json") }
}

pub fn current_os_name() -> &'static str {
#[cfg(target_os = "windows")]
{ "windows" }
#[cfg(target_os = "macos")]
{ "osx" }
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
{ "linux" }
}

pub fn native_classifier_key() -> &'static str {
#[cfg(target_os = "windows")]
{ "natives-windows" }
#[cfg(target_os = "macos")]
{ "natives-macos" }
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
{ "natives-linux" }
}

pub fn is_library_allowed(rules: &Option<Vec<OsRule>>) -> bool {
let Some(rules) = rules else { return true; };
let target_os = current_os_name();
let mut allowed = false;
for rule in rules {
let matches_os = match &rule.os {
None => true,
Some(os) => os.name.as_deref() == Some(target_os),
};
if matches_os {
allowed = rule.action == "allow";
}
}
allowed
}

pub fn maven_to_path(coords: &str) -> Option<String> {
let parts: Vec<&str> = coords.split(':').collect();
if parts.len() < 3 { return None; }
let group = parts[0].replace('.', "/");
let artifact = parts[1];
let version = parts[2];
let classifier = if parts.len() >= 4 { format!("-{}", parts[3]) } else { String::new() };
Some(format!("{}/{}/{}/{}-{}{}.jar", group, artifact, version, artifact, version, classifier))
}
