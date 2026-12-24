use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

const MODRINTH_API: &str = concat!("https://", "api.", "modrinth.com", "/v2");
const USER_AGENT: &str = "daunwewp/mc-launcher/0.7.0";

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum ProjectType { Mod, Shader, ResourcePack }

impl ProjectType {
    pub fn api_slug(&self) -> &'static str {
        match self { Self::Mod => "mod", Self::Shader => "shader", Self::ResourcePack => "resourcepack" }
    }
    pub fn folder_name(&self) -> &'static str {
        match self { Self::Mod => "mods", Self::Shader => "shaderpacks", Self::ResourcePack => "resourcepacks" }
    }
    pub fn label(&self) -> &'static str {
        match self { Self::Mod => "🧩 Моды", Self::Shader => "✨ Шейдеры", Self::ResourcePack => "🎨 Ресурспаки" }
    }
}

#[derive(Deserialize, Debug, Clone)]
pub struct SearchResponse { pub hits: Vec<ModHit> }

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ModHit {
    pub project_id: String, pub title: String, pub description: String,
    pub author: String, pub downloads: u64, pub slug: String,
    #[serde(default)] pub icon_url: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct ProjectVersion {
    pub id: String, pub name: String, pub version_number: String,
    pub files: Vec<VersionFile>,
    #[serde(default)] pub dependencies: Vec<VersionDependency>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct VersionDependency { pub project_id: Option<String>, pub dependency_type: String }

#[derive(Deserialize, Debug, Clone)]
pub struct VersionFile { pub url: String, pub filename: String, pub primary: bool }

#[derive(Serialize, Debug, Clone)]
pub struct InstalledMod { pub filename: String, pub path: PathBuf, pub enabled: bool }

pub async fn search_mods(query: &str, game_version: &str, loader: &str, project_type: ProjectType, strict: bool) -> Result<Vec<ModHit>> {
    let pt = format!(r#"["project_type:{}"]"#, project_type.api_slug());
    let facets = if strict {
        if project_type == ProjectType::Mod {
            let lf = match loader {
                "quilt" => r#"["categories:quilt","categories:fabric"]"#.to_string(),
                "neoforge" => r#"["categories:neoforge","categories:forge"]"#.to_string(),
                other => format!(r#"["categories:{}"]"#, other),
            };
            format!(r#"[["versions:{}"],{},{}]"#, game_version, lf, pt)
        } else { format!(r#"[["versions:{}"],{}]"#, game_version, pt) }
    } else { format!("[{}]", pt) };

    let client = reqwest::Client::builder().user_agent(USER_AGENT).build()?;
    let resp: SearchResponse = client.get(format!("{}/search", MODRINTH_API))
        .query(&[("query", query), ("facets", &facets), ("limit", "50"), ("index", "downloads")])
        .send().await?.error_for_status()?.json().await?;
    Ok(resp.hits)
}

pub async fn install_mod_with_deps(project_id: &str, game_version: &str, loader: &str, project_type: ProjectType, target_dir: &Path) -> Result<Vec<String>> {
    fs::create_dir_all(target_dir)?;
    let client = reqwest::Client::builder().user_agent(USER_AGENT).build()?;
    let (mut visited, mut installed) = (HashSet::new(), Vec::new());
    install_rec(&client, project_id, game_version, loader, project_type, target_dir, &mut visited, &mut installed).await?;
    Ok(installed)
}

fn install_rec<'a>(c: &'a reqwest::Client, pid: &'a str, gv: &'a str, ld: &'a str, pt: ProjectType, dir: &'a Path, vis: &'a mut HashSet<String>, inst: &'a mut Vec<String>) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
    Box::pin(async move {
        if !vis.insert(pid.to_string()) { return Ok(()); }
        let vp = format!(r#"["{}"]"#, gv);
        let mut q = vec![("game_versions", vp)];
        if pt == ProjectType::Mod {
            let lp = match ld {
                "quilt" => r#"["quilt","fabric"]"#.to_string(),
                "neoforge" => r#"["neoforge","forge"]"#.to_string(),
                other => format!(r#"["{}"]"#, other),
            };
            q.push(("loaders", lp));
        }
        let mut vers: Vec<ProjectVersion> = c.get(format!("{}/project/{}/version", MODRINTH_API, pid)).query(&q).send().await?.error_for_status()?.json().await?;
        if vers.is_empty() && pt != ProjectType::Mod {
            vers = c.get(format!("{}/project/{}/version", MODRINTH_API, pid)).send().await?.error_for_status()?.json().await?;
        }
        let latest = vers.into_iter().next().ok_or_else(|| anyhow!("Нет версии для {}", gv))?;
        let file = latest.files.iter().find(|f| f.primary).or_else(|| latest.files.first()).ok_or_else(|| anyhow!("Нет файлов"))?;
        let dest = dir.join(&file.filename);
        if !dest.exists() && !dir.join(format!("{}.disabled", file.filename)).exists() {
            let bytes = c.get(&file.url).send().await?.error_for_status()?.bytes().await?;
            fs::write(&dest, &bytes)?;
            inst.push(file.filename.clone());
        }
        if pt == ProjectType::Mod {
            for dep in latest.dependencies {
                if dep.dependency_type == "required" {
                    if let Some(did) = dep.project_id {
                        let _ = install_rec(c, &did, gv, ld, pt, dir, vis, inst).await;
                    }
                }
            }
        }
        Ok(())
    })
}

pub fn list_installed_mods(dir: &Path, pt: ProjectType) -> Vec<InstalledMod> {
    let mut list = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return list; };
    let ext = if pt == ProjectType::Mod { ".jar" } else { ".zip" };
    let dext = format!("{}.disabled", ext);
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() { continue; }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue; };
        if name.ends_with(ext) { list.push(InstalledMod { filename: name.to_string(), path, enabled: true }); }
        else if name.ends_with(&dext) { list.push(InstalledMod { filename: name.trim_end_matches(".disabled").to_string(), path, enabled: false }); }
    }
    list.sort_by(|a, b| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
    list
}

pub fn toggle_mod(m: &InstalledMod) -> Result<()> {
    let np = if m.enabled { PathBuf::from(format!("{}.disabled", m.path.display())) } else { PathBuf::from(m.path.to_string_lossy().trim_end_matches(".disabled")) };
    fs::rename(&m.path, np)?;
    Ok(())
}

pub fn delete_mod(m: &InstalledMod) -> Result<()> {
    fs::remove_file(&m.path)?;
    Ok(())
}
