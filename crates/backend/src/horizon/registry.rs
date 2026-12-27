//! The public list of what can be installed in Horizon, for browsing. Installing goes through the
//! launcher, which checks each download itself.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::horizon::{Kind, Project};
use parking_lot::Mutex;
use serde::Deserialize;

const INDEX: &str = "https://horizon-rust.github.io/horizon-mods/index.json";
/// Where the registry keeps its icons.
const ICONS: &str = "https://horizon-rust.github.io/horizon-mods/icons/";
/// As long as the registry says its list stays good for.
const FRESH: Duration = Duration::from_secs(10 * 60);
const MAX_SIZE: usize = 64 << 20;

#[derive(Deserialize)]
struct Index {
    projects: Vec<serde_json::Value>,
    #[serde(default)]
    revoked: Vec<Revoked>,
}

/// Something taken down: one file, or without a checksum the whole project.
#[derive(Deserialize)]
struct Revoked {
    id: String,
    sha256: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    kind: String,
    name: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    authors: Vec<String>,
    icon: Option<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    downloads: Option<u64>,
    versions: Vec<Version>,
}

#[derive(Deserialize)]
struct Version {
    #[serde(default)]
    published: String,
}

pub async fn get(client: &reqwest::Client) -> Result<Arc<[Project]>, String> {
    static READ: Mutex<Option<(Instant, Arc<[Project]>)>> = Mutex::new(None);
    if let Some((at, projects)) = &*READ.lock()
        && at.elapsed() < FRESH
    {
        return Ok(projects.clone());
    }
    let failed = |error: reqwest::Error| {
        log::warn!("Couldn't get the Horizon registry: {error}");
        "Couldn’t reach the Horizon registry. Check your connection and try again.".to_owned()
    };
    let mut response = client.get(INDEX).send().await.map_err(failed)?.error_for_status().map_err(failed)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if bytes.len() + chunk.len() > MAX_SIZE {
            return Err("The Horizon registry sent too much data.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let projects = tokio::task::spawn_blocking(move || projects(&bytes))
        .await
        .map_err(|error| error.to_string())??;
    *READ.lock() = Some((Instant::now(), projects.clone()));
    Ok(projects)
}

fn projects(index: &[u8]) -> Result<Arc<[Project]>, String> {
    let index: Index = serde_json::from_slice(index).map_err(|error| {
        log::warn!("Couldn't read the Horizon registry: {error}");
        "Pandora can’t read the Horizon registry any more. Check for updates.".to_owned()
    })?;
    let taken_down = |id: &str| index.revoked.iter().any(|revoked| revoked.id == id && revoked.sha256.is_none());
    Ok(index
        .projects
        .iter()
        // One in a shape Pandora doesn't know isn't a reason to hide the rest
        .filter_map(|project| Entry::deserialize(project).ok())
        .filter(|entry| !taken_down(&entry.id))
        .filter_map(project)
        .collect())
}

fn project(entry: Entry) -> Option<Project> {
    let kind = match entry.kind.as_str() {
        "mod" | "native-mod" => Kind::Mod,
        "resourcepack" => Kind::Resource,
        "shader" | "shaderpack" => Kind::Shader,
        "modpack" => Kind::Modpack,
        // A data pack goes in a world rather than an instance
        _ => return None,
    };
    let dates = || {
        entry
            .versions
            .iter()
            .map(|version| version.published.as_str())
            .filter(|date| !date.is_empty())
    };
    let authors = entry.authors.join(", ");
    let keywords = [
        entry.name.as_str(),
        &entry.id,
        &authors,
        &entry.tags.join(" "),
        &entry.summary,
    ]
    .join(" ");
    Some(Project {
        published: dates().min()?.into(),
        updated: dates().max()?.into(),
        native: entry.kind == "native-mod",
        kind,
        keywords: keywords.to_lowercase().into(),
        icon: entry.icon.filter(|icon| icon.starts_with(ICONS)).map(Arc::from),
        id: entry.id.into(),
        title: entry.name.trim().into(),
        summary: entry.summary.trim().into(),
        authors: authors.into(),
        categories: entry.categories.into_iter().map(Arc::from).collect(),
        downloads: entry.downloads.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_what_can_be_installed() {
        let list = projects(
            br#"{"schema":1,"projects":[
                {"id":"zoom","kind":"native-mod","name":" Zoom ","summary":"Look closer","authors":["A","B"],
                 "icon":"https://horizon-rust.github.io/horizon-mods/icons/zoom.png?v=1","categories":["utility"],
                 "tags":["Camera"],"downloads":7,"versions":[{"published":"2026-11-19"},{"published":"2026-10-01"}]},
                {"id":"sky","kind":"shaderpack","name":"Sky","downloads":null,"icon":"http://elsewhere/sky.png",
                 "versions":[{"published":"2026-11-02"}]},
                {"id":"gone","kind":"mod","name":"Gone","versions":[{"published":"2026-11-02"}]},
                {"id":"unreleased","kind":"mod","name":"Unreleased","versions":[]},
                {"id":"later","kind":"hologram","name":"Later","versions":[{"published":"2027-01-01"}]},
                {"id":"broken"}],
              "revoked":[{"id":"gone","reason":"Taken down"},{"id":"zoom","sha256":"00","reason":"One bad file"}]}"#,
        )
        .unwrap();
        assert_eq!(list.iter().map(|project| &*project.id).collect::<Vec<_>>(), ["zoom", "sky"]);
        let zoom = &list[0];
        assert!(zoom.native && zoom.kind == Kind::Mod);
        assert_eq!((&*zoom.title, &*zoom.authors, zoom.downloads), ("Zoom", "A, B", 7));
        assert_eq!((&*zoom.published, &*zoom.updated), ("2026-10-01", "2026-11-19"));
        assert!(zoom.icon.is_some() && zoom.keywords.contains("camera"));
        assert!(list[1].icon.is_none() && !list[1].native && list[1].kind == Kind::Shader);
        assert!(projects(b"<html>").is_err());
    }
}
