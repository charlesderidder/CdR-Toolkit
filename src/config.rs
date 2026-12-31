use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use serde_json::{Map, Value};

static CONFIG: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();

pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub fn data_dir() -> PathBuf {
    let base = directories::UserDirs::new()
        .and_then(|dirs| dirs.document_dir().map(Path::to_path_buf))
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Documents"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    let path = base.join("CharlesOnderhoud");
    let _ = fs::create_dir_all(&path);
    path
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

fn load() -> &'static Mutex<Map<String, Value>> {
    CONFIG.get_or_init(|| {
        let path = config_path();
        if !path.exists() {
            let legacy = app_dir().join("config.json");
            if legacy.exists() {
                let _ = fs::copy(legacy, &path);
            }
        }
        let values = fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        Mutex::new(values)
    })
}

pub fn get(key: &str) -> Option<Value> {
    load().lock().ok()?.get(key).cloned()
}

pub fn get_string(key: &str) -> Option<String> {
    get(key)?.as_str().map(ToOwned::to_owned)
}

pub fn get_bool(key: &str, default: bool) -> bool {
    get(key)
        .and_then(|value| value.as_bool())
        .unwrap_or(default)
}

pub fn get_u64(key: &str, default: u64) -> u64 {
    get(key).and_then(|value| value.as_u64()).unwrap_or(default)
}

pub fn set(key: impl Into<String>, value: Value) -> Result<()> {
    let key = key.into();
    let mut values = load()
        .lock()
        .map_err(|_| anyhow::anyhow!("configuratievergrendeling is beschadigd"))?;
    values.insert(key, value);
    save_locked(&values)
}

pub fn remove(key: &str) -> Result<()> {
    let mut values = load()
        .lock()
        .map_err(|_| anyhow::anyhow!("configuratievergrendeling is beschadigd"))?;
    values.remove(key);
    save_locked(&values)
}

fn save_locked(values: &Map<String, Value>) -> Result<()> {
    let path = config_path();
    let temporary = path.with_extension("json.tmp");
    let content = serde_json::to_string_pretty(values)?;
    fs::write(&temporary, content)
        .with_context(|| format!("opslaan van {} is mislukt", temporary.display()))?;
    fs::rename(&temporary, &path)
        .or_else(|_| {
            let _ = fs::remove_file(&path);
            fs::rename(&temporary, &path)
        })
        .with_context(|| format!("vervangen van {} is mislukt", path.display()))
}
