use crate::models::{is_library_allowed, maven_to_path, InstanceConfig, LauncherPaths, VersionDetails};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

fn offline_uuid(username: &str) -> String {
let source = format!("OfflinePlayer:{}", username);
Uuid::new_v3(&Uuid::NAMESPACE_OID, source.as_bytes()).to_string()
}

fn build_classpath(details: &VersionDetails, paths: &LauncherPaths) -> String {
let mut seen = HashSet::new();
let mut entries = Vec::new();

for lib in &details.libraries {
if !is_library_allowed(&lib.rules) {
continue;
}
let rel = lib
.downloads
.as_ref()
.and_then(|d| d.artifact.as_ref())
.and_then(|a| a.path.clone())
.or_else(|| maven_to_path(&lib.name));

if let Some(rel_path) = rel {
let full = paths.libraries_dir().join(rel_path);
if full.exists() {
let s = full.to_string_lossy().to_string();
if seen.insert(s.clone()) {
entries.push(s);
}
}
}
}

let client_jar = paths
.versions_dir()
.join(&details.id)
.join(format!("{}.jar", details.id));
entries.push(client_jar.to_string_lossy().to_string());

let sep = if cfg!(target_os = "windows") { ";" } else { ":" };
entries.join(sep)
}

fn replace_vars(input: &str, vars: &HashMap<&str, String>) -> String {
let mut out = input.to_string();
for (k, v) in vars {
out = out.replace(k, v);
}
out
}

fn collect_arg_values(items: &[serde_json::Value], vars: &HashMap<&str, String>) -> Vec<String> {
let mut out = Vec::new();
for item in items {
if let Some(s) = item.as_str() {
out.push(replace_vars(s, vars));
} else if let Some(obj) = item.as_object() {
if obj.get("rules").is_some() {
continue;
}
if let Some(val) = obj.get("value") {
if let Some(s) = val.as_str() {
out.push(replace_vars(s, vars));
} else if let Some(arr) = val.as_array() {
for v in arr {
if let Some(s) = v.as_str() {
out.push(replace_vars(s, vars));
}
}
}
}
}
}
out
}

fn optimized_jvm_flags(ram_mb: u32) -> Vec<String> {
let mut flags = vec![
format!("-Xms{}M", (ram_mb / 2).max(512)),
"-XX:+UseG1GC".to_string(),
"-XX:+ParallelRefProcEnabled".to_string(),
"-XX:MaxGCPauseMillis=200".to_string(),
"-XX:+UnlockExperimentalVMOptions".to_string(),
"-XX:+DisableExplicitGC".to_string(),
"-XX:+AlwaysPreTouch".to_string(),
"-XX:G1NewSizePercent=30".to_string(),
"-XX:G1MaxNewSizePercent=40".to_string(),
"-XX:G1HeapRegionSize=8M".to_string(),
"-XX:G1ReservePercent=20".to_string(),
"-XX:G1HeapWastePercent=5".to_string(),
"-XX:G1MixedGCCountTarget=4".to_string(),
"-XX:InitiatingHeapOccupancyPercent=15".to_string(),
"-XX:G1MixedGCLiveThresholdPercent=90".to_string(),
"-XX:G1RSetUpdatingPauseTimePercent=5".to_string(),
"-XX:SurvivorRatio=32".to_string(),
"-XX:+PerfDisableSharedMem".to_string(),
"-XX:MaxTenuringThreshold=1".to_string(),
];
if ram_mb >= 12288 {
flags.push("-XX:G1NewSizePercent=40".to_string());
flags.push("-XX:G1MaxNewSizePercent=50".to_string());
flags.push("-XX:G1HeapRegionSize=16M".to_string());
}
flags
}

fn supports_quick_play(mc_version: &str) -> bool {
let parts: Vec<u32> = mc_version
.split('.')
.filter_map(|p| p.parse::<u32>().ok())
.collect();
if parts.len() >= 2 {
parts[0] > 1 || (parts[0] == 1 && parts[1] >= 20)
} else {
true
}
}

pub async fn launch_game(
java_bin: &Path,
config: &InstanceConfig,
details: &VersionDetails,
username: &str,
paths: &LauncherPaths,
log_tx: UnboundedSender<String>,
) -> anyhow::Result<()> {
let game_dir = paths.instance_game_dir(&config.id);
let natives_dir = paths.instance_natives_dir(&config.id);
fs::create_dir_all(&game_dir)?;

let classpath = build_classpath(details, paths);
let uuid = offline_uuid(username);
let asset_index_id = details
.asset_index
.as_ref()
.map(|a| a.id.clone())
.unwrap_or_else(|| "legacy".to_string());

let mut vars = HashMap::new();
vars.insert("${auth_player_name}", username.to_string());
vars.insert("${version_name}", details.id.clone());
vars.insert("${game_directory}", game_dir.to_string_lossy().to_string());
vars.insert("${assets_root}", paths.assets_dir().to_string_lossy().to_string());
vars.insert("${assets_index_name}", asset_index_id);
vars.insert("${auth_uuid}", uuid);
vars.insert("${auth_access_token}", "0".to_string());
vars.insert("${user_type}", "legacy".to_string());
vars.insert("${version_type}", details.version_type.clone().unwrap_or_else(|| "release".to_string()));
vars.insert("${natives_directory}", natives_dir.to_string_lossy().to_string());
vars.insert("${launcher_name}", "mc-launcher".to_string());
vars.insert("${launcher_version}", env!("CARGO_PKG_VERSION").to_string());
vars.insert("${library_directory}", paths.libraries_dir().to_string_lossy().to_string());
    vars.insert("${classpath_separator}", (if cfg!(target_os = "windows") { ";" } else { ":" }).to_string());
    vars.insert("${classpath}", classpath.clone());
vars.insert("${user_properties}", "{}".to_string());

let mut cmd_args = Vec::new();
cmd_args.push(format!("-Xmx{}M", config.ram_mb));

if config.optimize_jvm {
cmd_args.extend(optimized_jvm_flags(config.ram_mb));
}

for custom in &config.jvm_args {
if !custom.trim().is_empty() {
cmd_args.push(custom.clone());
}
}

if let Some(args_block) = &details.arguments {
let jvm_parsed = collect_arg_values(&args_block.jvm, &vars);
if jvm_parsed.is_empty() {
cmd_args.push(format!("-Djava.library.path={}", natives_dir.display()));
cmd_args.push("-cp".to_string());
cmd_args.push(classpath);
} else {
cmd_args.extend(jvm_parsed);
}
cmd_args.push(details.main_class.clone());
cmd_args.extend(collect_arg_values(&args_block.game, &vars));
} else {
cmd_args.push(format!("-Djava.library.path={}", natives_dir.display()));
cmd_args.push("-cp".to_string());
cmd_args.push(classpath);
cmd_args.push(details.main_class.clone());
if let Some(mc_args) = &details.minecraft_arguments {
for part in mc_args.split_whitespace() {
cmd_args.push(replace_vars(part, &vars));
}
}
}

let server = config.server_ip.trim();
if !server.is_empty() {
if supports_quick_play(&config.mc_version) {
cmd_args.push("--quickPlayMultiplayer".to_string());
cmd_args.push(server.to_string());
} else {
let mut split = server.splitn(2, ':');
let host = split.next().unwrap_or(server);
let port = split.next().unwrap_or("25565");
cmd_args.push("--server".to_string());
cmd_args.push(host.to_string());
cmd_args.push("--port".to_string());
cmd_args.push(port.to_string());
}
}

let _ = log_tx.send(format!("[Launch] Запуск {} ({})...", config.name, details.main_class));

let mut command = Command::new(java_bin);
command
.args(&cmd_args)
.current_dir(&game_dir)
.stdout(Stdio::piped())
.stderr(Stdio::piped());

if config.use_discrete_gpu {
command
.env("DRI_PRIME", "1")
.env("__NV_PRIME_RENDER_OFFLOAD", "1")
.env("__GLX_VENDOR_LIBRARY_NAME", "nvidia");
let _ = log_tx.send("[Launch] Включён приоритет дискретной видеокарты (DRI_PRIME=1 / NV_OFFLOAD)".to_string());
}

let mut child = command.spawn()?;

if let Some(stdout) = child.stdout.take() {
let tx = log_tx.clone();
tokio::spawn(async move {
let mut lines = BufReader::new(stdout).lines();
while let Ok(Some(line)) = lines.next_line().await {
let _ = tx.send(line);
}
});
}

if let Some(stderr) = child.stderr.take() {
let tx = log_tx.clone();
tokio::spawn(async move {
let mut lines = BufReader::new(stderr).lines();
while let Ok(Some(line)) = lines.next_line().await {
let _ = tx.send(format!("[ERR] {}", line));
}
});
}

let status = child.wait().await?;
let _ = log_tx.send(format!("[Launch] Игра завершилась с кодом: {}", status));
Ok(())
}
