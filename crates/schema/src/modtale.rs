//! Modtale's public API for Hytale mods. It needs no key. Checked against the live API on
//! 2026-12-11.

use std::sync::Arc;

use serde::Deserialize;

pub const MODTALE_API_URL: &str = "https://api.modtale.net/api/v1";

/// A page of `GET /projects`, as Spring pages them.
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ModtaleProjectPage {
    pub content: Arc<[ModtaleProject]>,
    #[serde(default)]
    pub total_elements: u64,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ModtaleProject {
    pub id: Arc<str>,
    pub title: Arc<str>,
    #[serde(default)]
    pub description: Option<Arc<str>>,
    #[serde(default)]
    pub author: Option<Arc<str>>,
    #[serde(default)]
    pub image_url: Option<Arc<str>>,
    /// `PLUGIN`, `DATA`, `ART`, `SAVE` or `MODPACK`.
    #[serde(default)]
    pub classification: Option<Arc<str>>,
    #[serde(default)]
    pub download_count: u64,
}

/// `GET /projects/{id}/versions`.
#[derive(Debug, Deserialize, Clone)]
pub struct ModtaleVersions {
    pub versions: Arc<[ModtaleVersion]>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ModtaleVersion {
    /// What a version is downloaded by, such as `1.3.0`.
    pub version_number: Arc<str>,
    /// `RELEASE`, `BETA` or `ALPHA`.
    #[serde(default)]
    pub channel: Option<Arc<str>>,
    /// Server versions such as `0.8.1` and `0.9.0-pre.1`, or the dated builds from before them
    /// like `2026.01.13-dcad8778f`.
    #[serde(default)]
    pub game_versions: Arc<[Arc<str>]>,
    /// Where the file is on Modtale's CDN, such as `files/plugin/<uuid>-Name-1.3.0.jar`.
    pub file_url: Arc<str>,
    /// Either a date and time or only a date, both of which sort as text.
    #[serde(default)]
    pub release_date: Option<Arc<str>>,
}

/// `GET /projects/{id}/versions/{version}/download-url`: a path on the API, good for a few minutes.
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ModtaleDownloadUrl {
    pub download_url: Arc<str>,
}
