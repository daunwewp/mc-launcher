use crate::models::LauncherPaths;
use anyhow::Context;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::sync::mpsc::UnboundedSender;

fn log(tx: &UnboundedSender<String>, msg: impl Into<String>) {
    let _ = tx.send(msg.into());
}

fn java_executable_name() -> &'static str {
    #[cfg(target_os = "windows")]
    { "javaw.exe" }
    #[cfg(not(target_os = "windows"))]
    { "java" }
}

fn detect_java_major(java_bin: &Path) -> Option<u32> {
    let mut cmd = Command::new(java_bin);
    cmd.arg("-version");

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let out = cmd.output().ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined = format!("{}\n{}", stderr, stdout);

    for line in combined.lines() {
        if let Some(start) = line.find('"') {
            if let Some(end) = line[start + 1..].find('"') {
                let ver_str = &line[start + 1..start + 1 + end];
                let mut parts = ver_str.split('.');
                let first: u32 = parts.next()?.parse().ok()?;
                if first == 1 { return parts.next()?.parse().ok(); }
                return Some(first);
            }
        }
    }
    None
}

fn find_existing_java(major_version: u32, paths: &LauncherPaths) -> Option<PathBuf> {
    let exe_name = java_executable_name();
    let custom_java = paths
        .runtimes_dir()
        .join(format!("java-{}", major_version))
        .join("bin")
        .join(exe_name);
    if custom_java.exists() {
        return Some(custom_java);
    }

    #[cfg(not(target_os = "windows"))]
    if let Ok(entries) = fs::read_dir("/usr/lib/jvm") {
        for entry in entries.flatten() {
            let candidate = entry.path().join("bin").join("java");
            if candidate.exists() && detect_java_major(&candidate) == Some(major_version) {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let roots = ["C:\\Program Files\\Java", "C:\\Program Files\\Eclipse Adoptium", "C:\\Program Files\\BellSoft"];
        for root in roots {
            if let Ok(entries) = fs::read_dir(root) {
                for entry in entries.flatten() {
                    let candidate = entry.path().join("bin").join("javaw.exe");
                    if candidate.exists() && detect_java_major(&candidate) == Some(major_version) {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    let path_java = PathBuf::from(exe_name);
    if detect_java_major(&path_java) == Some(major_version) {
        return Some(path_java);
    }
    None
}

pub async fn ensure_java(
    major_version: u32,
    paths: &LauncherPaths,
    log_tx: &UnboundedSender<String>,
) -> anyhow::Result<PathBuf> {
    if let Some(found) = find_existing_java(major_version, paths) {
        log(log_tx, format!("[Java] Найдена Java {}: {}", major_version, found.display()));
        return Ok(found);
    }

    log(log_tx, format!("[Java] Java {} не найдена, скачиваем Temurin JRE...", major_version));

    #[cfg(target_os = "windows")]
    let os_slug = "windows";
    #[cfg(not(target_os = "windows"))]
    let os_slug = "linux";

    let url = format!(
        "https://api.adoptium.net/v3/binary/latest/{}/ga/{}/x64/jre/hotspot/normal/eclipse",
        major_version, os_slug
    );

    let client = reqwest::Client::new();
    let resp = client.get(&url).send().await?.error_for_status()?;
    let bytes = resp.bytes().await?;

    let target_dir = paths.runtimes_dir().join(format!("java-{}", major_version));
    let tmp_extract = paths.runtimes_dir().join(format!("tmp-java-{}", major_version));
    let _ = fs::remove_dir_all(&tmp_extract);
    let _ = fs::remove_dir_all(&target_dir);
    fs::create_dir_all(&tmp_extract)?;

    log(log_tx, "[Java] Распаковка архива JRE...");
    extract_jre_archive(&bytes, &tmp_extract)?;

    let inner_dir = fs::read_dir(&tmp_extract)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .context("В архиве Temurin не найдена корневая папка")?;

    fs::rename(&inner_dir, &target_dir)?;
    let _ = fs::remove_dir_all(&tmp_extract);

    let java_bin = target_dir.join("bin").join(java_executable_name());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&java_bin)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&java_bin, perms)?;
    }

    log(log_tx, format!("[Java] Готово: {}", java_bin.display()));
    Ok(java_bin)
}

#[cfg(not(target_os = "windows"))]
fn extract_jre_archive(bytes: &[u8], dest: &Path) -> anyhow::Result<()> {
    use flate2::read::GzDecoder;
    use tar::Archive;
    let decoder = GzDecoder::new(bytes);
    let mut archive = Archive::new(decoder);
    archive.unpack(dest)?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn extract_jre_archive(bytes: &[u8], dest: &Path) -> anyhow::Result<()> {
    use std::io::{Cursor, Read};
    let reader = Cursor::new(bytes);
    let mut zip = zip::ZipArchive::new(reader)?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let outpath = match file.enclosed_name() {
            Some(path) => dest.join(path),
            None => continue,
        };
        if file.is_dir() {
            fs::create_dir_all(&outpath)?;
        } else {
            if let Some(p) = outpath.parent() {
                fs::create_dir_all(p)?;
            }
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)?;
            fs::write(&outpath, buf)?;
        }
    }
    Ok(())
}
