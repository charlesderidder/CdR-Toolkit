use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

use crate::config::data_dir;
use crate::logger::{LogLevel, Logger};

pub const BASE_URL: &str = "https://charlesderidder.nl/toolkit/scripts";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Manifest {
    #[serde(default)]
    pub categorieen: BTreeMap<String, Vec<Entry>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Entry {
    #[serde(default)]
    pub naam: String,
    #[serde(default)]
    pub pad: String,
    #[serde(default)]
    pub beschrijving: String,
}

pub fn directory() -> PathBuf {
    let path = data_dir().join("scripts");
    let _ = fs::create_dir_all(&path);
    path
}

pub fn load_cache() -> Manifest {
    fs::read_to_string(directory().join("scripts.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("CdRToolkit-Scripts")
        .build()?)
}

pub fn refresh(log: &Logger) -> bool {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let result = client()
        .and_then(|client| {
            client
                .get(format!("{BASE_URL}/scripts.json?t={stamp}"))
                .send()?
                .error_for_status()?
                .bytes()
                .context("manifest downloaden")
        })
        .and_then(|bytes| {
            let manifest: Manifest = serde_json::from_slice(&bytes)?;
            fs::write(directory().join("scripts.json"), &bytes)?;
            Ok(manifest)
        });
    match result {
        Ok(manifest) => {
            let count: usize = manifest.categorieen.values().map(Vec::len).sum();
            log.log(
                format!(
                    "Scripts-bibliotheek bijgewerkt: {} categorieën, {count} scripts.",
                    manifest.categorieen.len()
                ),
                LogLevel::Success,
            );
            true
        }
        Err(error) => {
            log.log(
                format!("Manifest downloaden mislukt: {error}"),
                LogLevel::Error,
            );
            false
        }
    }
}

pub fn content(category: &str, entry: &Entry) -> Result<String> {
    if entry.pad.is_empty() {
        anyhow::bail!("ongeldige manifest-entry (geen pad)");
    }
    let local = local_path(category, entry);
    if local.exists() {
        return Ok(fs::read_to_string(local)?);
    }
    Ok(client()?
        .get(format!("{BASE_URL}/{}", entry.pad))
        .send()?
        .error_for_status()?
        .text()?)
}

pub fn download(log: &Logger, category: &str, entry: &Entry) -> Option<PathBuf> {
    let result = (|| -> Result<PathBuf> {
        if entry.pad.is_empty() {
            anyhow::bail!("ongeldige manifest-entry (geen pad)");
        }
        let bytes = client()?
            .get(format!("{BASE_URL}/{}", entry.pad))
            .send()?
            .error_for_status()?
            .bytes()?;
        let path = local_path(category, entry);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, bytes)?;
        Ok(path)
    })();
    match result {
        Ok(path) => {
            log.log(format!("Opgeslagen: {}", path.display()), LogLevel::Success);
            Some(path)
        }
        Err(error) => {
            log.log(
                format!(
                    "Downloaden van '{}' mislukt: {error}",
                    if entry.naam.is_empty() {
                        file_name(&entry.pad)
                    } else {
                        &entry.naam
                    }
                ),
                LogLevel::Error,
            );
            None
        }
    }
}

pub fn synchronize(log: &Logger) -> bool {
    log.log("=== Scripts synchroniseren met server ===", LogLevel::Step);
    if !refresh(log) {
        return false;
    }
    let manifest = load_cache();
    let mut failures = 0;
    let mut downloaded = 0;
    for (category, entries) in &manifest.categorieen {
        for entry in entries {
            if download(log, category, entry).is_some() {
                downloaded += 1;
            } else {
                failures += 1;
            }
        }
    }
    log.log(
        format!(
            "Synchronisatie klaar: {downloaded} scripts in {} categorieën.",
            manifest.categorieen.len()
        ),
        if failures == 0 {
            LogLevel::Success
        } else {
            LogLevel::Warning
        },
    );
    failures == 0
}

fn local_path(category: &str, entry: &Entry) -> PathBuf {
    directory().join(category).join(file_name(&entry.pad))
}

fn file_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}
