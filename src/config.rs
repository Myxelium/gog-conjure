use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_FOLDER_TEMPLATE: &str = "{title}";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub download_root: Option<PathBuf>,
    pub max_concurrent_downloads: usize,
    /// Pattern for each game's folder. `{title}` matches the original names.
    /// Older configs stored `folder_naming` instead; [`AppConfig::load`] migrates that.
    #[serde(default = "default_folder_template")]
    pub folder_template: String,
}

fn default_folder_template() -> String {
    DEFAULT_FOLDER_TEMPLATE.to_string()
}

impl AppConfig {
    pub fn load() -> Self {
        let Ok(path) = config_dir().map(|dir| dir.join("config.json")) else {
            return Self::fresh();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::fresh();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::fresh();
        };
        let mut config = serde_json::from_value::<Self>(value.clone()).unwrap_or_else(|_| Self::fresh());
        if config.max_concurrent_downloads == 0 {
            config.max_concurrent_downloads = 2;
        }
        let template_missing = value
            .get("folder_template")
            .and_then(|v| v.as_str())
            .is_none_or(|s| s.trim().is_empty());
        if template_missing {
            config.folder_template = if value.get("folder_naming").and_then(|v| v.as_str()) == Some("slug")
            {
                "{slug}".to_string()
            } else {
                DEFAULT_FOLDER_TEMPLATE.to_string()
            };
        }
        config
    }

    fn fresh() -> Self {
        Self {
            download_root: None,
            max_concurrent_downloads: 2,
            folder_template: DEFAULT_FOLDER_TEMPLATE.to_string(),
        }
    }

    pub fn save(&self) -> Result<()> {
        save_json("config.json", self)
    }
}

pub fn config_dir() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("com", "gog-conjure", "gog-conjure")
        .context("could not resolve config directory")?;
    let path = dirs.config_dir().to_path_buf();
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn load_json<T: for<'de> Deserialize<'de>>(name: &str) -> Result<T> {
    let path = config_dir()?.join(name);
    let data = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&data)?)
}

pub fn save_json<T: Serialize>(name: &str, value: &T) -> Result<()> {
    let path = config_dir()?.join(name);
    let data = serde_json::to_string_pretty(value)?;
    fs::write(path, data)?;
    Ok(())
}
