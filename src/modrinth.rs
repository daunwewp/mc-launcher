use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

const MODRINTH_API: &str = concat!("https://", "api.", "modrinth.com", "/v2");
const USER_AGENT: &str = "daunwewp/mc-launcher/0.5.0";

#[derive(Deserialize, Debug, Clone)]
pub struct SearchResponse {
    pub hits: Vec<ModHit>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct ModHit {
    pub project_id: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    pub slug: String,
    #[serde(default)]
    pub icon_url: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct ProjectVersion {
    pub id: String,
    pub name: String,
    pub version_number: String,
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub dependencies: Vec<VersionDependency>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct VersionDependency {
    pub project_id: Option<String>,
    pub dependency_type: String,
}

#[derive(Deserialize, Debug, Clone)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    pub primary: bool,
}

#[derive(Debug, Clone)]
pub struct InstalledMod {
    pub filename: String,
    pub path: PathBuf,
    pub enabled: bool,
}

pub async fn search_mods(query: &str, game_version: &str, loader: &str, strict_filter: bool) -> Result<Vec<ModHit>> {
    let loader_facet = match loader {
        "quilt" => r#"["categories:quilt","categories:fabric"]"#.to_string(),
        "neoforge" => r#"["categories:neoforge","categories:forge"]"#.to_string(),
        other => format!(r#"["categories:{}"]"#, other),
    };
    let facets = if strict_filter {
        format!(r#"[["versions:{}"],{},["project_type:mod"]]"#, game_version, loader_facet)
    } else {
        r#"[["project_type:mod"]]"#.to_string()
    };

    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()?;

    let resp: SearchResponse = client
        .get(format!("{}/search", MODRINTH_API))
        .query(&[
            ("query", query),
            ("facets", &facets),
            ("limit", "50"),
        ])
        .send()
        .await
        .context("Ошибка запроса к Modrinth API")?
        .error_for_status()?
        .json()
        .await
        .context("Ошибка разбора ответа Modrinth")?;

    Ok(resp.hits)
}

pub async fn install_mod_with_deps(
    project_id: &str,
    game_version: &str,
    loader: &str,
    mods_dir: &Path,
) -> Result<Vec<String>> {
    fs::create_dir_all(mods_dir)?;
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()?;

    let mut visited = HashSet::new();
    let mut installed = Vec::new();
    install_recursive(
        &client,
        project_id,
        game_version,
        loader,
        mods_dir,
        &mut visited,
        &mut installed,
    )
    .await?;

    Ok(installed)
}

fn install_recursive<'a>(
    client: &'a reqwest::Client,
    project_id: &'a str,
    game_version: &'a str,
    loader: &'a str,
    mods_dir: &'a Path,
    visited: &'a mut HashSet<String>,
    installed: &'a mut Vec<String>,
) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
    Box::pin(async move {
        if !visited.insert(project_id.to_string()) {
            return Ok(());
        }

        let loaders_param = match loader {
            "quilt" => r#"["quilt","fabric"]"#.to_string(),
            "neoforge" => r#"["neoforge","forge"]"#.to_string(),
            other => format!(r#"["{}"]"#, other),
        };
        let versions_param = format!(r#"["{}"]"#, game_version);

        let versions: Vec<ProjectVersion> = client
            .get(format!("{}/project/{}/version", MODRINTH_API, project_id))
            .query(&[
                ("loaders", loaders_param.as_str()),
                ("game_versions", versions_param.as_str()),
            ])
            .send()
            .await
            .context("Не удалось получить список версий мода")?
            .error_for_status()?
            .json()
            .await?;

        let latest = versions
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("Нет совместимой версии для {} ({})", game_version, loader))?;

        let file = latest
            .files
            .iter()
            .find(|f| f.primary)
            .or_else(|| latest.files.first())
            .ok_or_else(|| anyhow!("У релиза отсутствуют файлы"))?;

        let dest_path = mods_dir.join(&file.filename);
        let disabled_path = mods_dir.join(format!("{}.disabled", file.filename));

        if !dest_path.exists() && !disabled_path.exists() {
            let bytes = client
                .get(&file.url)
                .send()
                .await
                .context("Ошибка скачивания .jar")?
                .error_for_status()?
                .bytes()
                .await?;

            fs::write(&dest_path, &bytes).context("Не удалось сохранить мод")?;
            installed.push(file.filename.clone());
        }

        for dep in latest.dependencies {
            if dep.dependency_type == "required" {
                if let Some(dep_id) = dep.project_id {
                    let _ = install_recursive(
                        client,
                        &dep_id,
                        game_version,
                        loader,
                        mods_dir,
                        visited,
                        installed,
                    )
                    .await;
                }
            }
        }

        Ok(())
    })
}

pub fn list_installed_mods(mods_dir: &Path) -> Vec<InstalledMod> {
    let mut list = Vec::new();
    let Ok(entries) = fs::read_dir(mods_dir) else {
        return list;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if name.ends_with(".jar") {
            list.push(InstalledMod {
                filename: name.to_string(),
                path,
                enabled: true,
            });
        } else if name.ends_with(".jar.disabled") {
            list.push(InstalledMod {
                filename: name.trim_end_matches(".disabled").to_string(),
                path,
                enabled: false,
            });
        }
    }

    list.sort_by(|a, b| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
    list
}

pub fn toggle_mod(mod_item: &InstalledMod) -> Result<()> {
    let new_path = if mod_item.enabled {
        PathBuf::from(format!("{}.disabled", mod_item.path.display()))
    } else {
        let s = mod_item.path.to_string_lossy();
        PathBuf::from(s.trim_end_matches(".disabled"))
    };
    fs::rename(&mod_item.path, new_path)?;
    Ok(())
}

pub fn delete_mod(mod_item: &InstalledMod) -> Result<()> {
    fs::remove_file(&mod_item.path)?;
    Ok(())
}
