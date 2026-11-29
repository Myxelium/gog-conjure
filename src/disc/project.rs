//! Saved burn layouts. One file records every disc and the files assigned to it
//! so a later session can continue without planning again.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::media::DiscMedia;
use super::models::{BurnListEntry, DiscBurnStatus, DiscLayout, SplitPolicy};
use crate::config::{config_dir, save_json};

pub const BURN_PROJECT_VERSION: u32 = 1;
pub const AUTOSAVE_FILE: &str = "burn_project.json";

/// All discs in a burn session, plus the burn list those files came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BurnProject {
    #[serde(default = "current_version")]
    pub version: u32,
    /// Download folder the file paths were planned against.
    #[serde(default)]
    pub download_root: Option<PathBuf>,
    pub split: SplitPolicy,
    #[serde(default = "default_media")]
    pub new_disc_media: DiscMedia,
    #[serde(default)]
    pub list: Vec<BurnListEntry>,
    #[serde(default)]
    pub discs: Vec<DiscLayout>,
}

fn current_version() -> u32 {
    BURN_PROJECT_VERSION
}

fn default_media() -> DiscMedia {
    DiscMedia::default_for_new()
}

impl Default for BurnProject {
    fn default() -> Self {
        Self {
            version: BURN_PROJECT_VERSION,
            download_root: None,
            split: SplitPolicy::WhenOversized,
            new_disc_media: DiscMedia::default_for_new(),
            list: Vec::new(),
            discs: Vec::new(),
        }
    }
}

impl BurnProject {
    pub fn summary(&self) -> String {
        let burned = self
            .discs
            .iter()
            .filter(|disc| disc.status == DiscBurnStatus::Done)
            .count();
        let files: usize = self
            .discs
            .iter()
            .flat_map(|disc| &disc.units)
            .map(|unit| unit.files.len())
            .sum();
        format!(
            "{} disc(s), {burned} burned, {files} file(s)",
            self.discs.len()
        )
    }

    /// Files named in the layout whose saved path is not on disk yet.
    pub fn missing_file_count(&self) -> usize {
        self.discs
            .iter()
            .flat_map(|disc| &disc.units)
            .flat_map(|unit| &unit.files)
            .filter(|file| !file.path.as_os_str().is_empty() && !file.path.is_file())
            .count()
    }

    /// Reindex discs and mark a burn that never finished as failed.
    /// File assignment is left as saved.
    pub fn normalize(&mut self) {
        self.version = BURN_PROJECT_VERSION;
        for (index, disc) in self.discs.iter_mut().enumerate() {
            disc.index = index;
            if disc.status == DiscBurnStatus::Burning {
                disc.status = DiscBurnStatus::Failed;
                if disc.last_error.is_none() {
                    disc.last_error = Some(
                        "Burn was interrupted before it finished. The disc may be incomplete."
                            .into(),
                    );
                }
            }
            disc.recompute_usage();
        }
    }

    pub fn parse(data: &str) -> Result<Self, String> {
        let mut project: Self =
            serde_json::from_str(data).map_err(|err| format!("not a burn project: {err}"))?;
        if project.version > BURN_PROJECT_VERSION {
            return Err("This project was saved by a newer version of gog-conjure.".into());
        }
        project.normalize();
        Ok(project)
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|err| err.to_string())
    }

    pub fn read_from(path: &Path) -> Result<Self, String> {
        let data = fs::read_to_string(path)
            .map_err(|err| format!("could not read {}: {err}", path.display()))?;
        Self::parse(&data)
    }

    pub fn write_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
            }
        }
        let data = self.to_json()?;
        fs::write(path, data).map_err(|err| format!("could not write {}: {err}", path.display()))
    }

    pub fn load_autosave() -> Result<Self, String> {
        let path = config_dir()
            .map_err(|err| err.to_string())?
            .join(AUTOSAVE_FILE);
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::read_from(&path)
    }

    pub fn save_autosave(&self) -> Result<(), String> {
        save_json(AUTOSAVE_FILE, self).map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::super::models::{BurnFile, BurnOptions, BurnUnit, DownloadReadiness};
    use super::*;

    fn file(name: &str) -> BurnFile {
        BurnFile {
            path: PathBuf::from("/games/Example").join(name),
            relative_name: name.into(),
            size_bytes: 100,
        }
    }

    fn disc(index: usize, status: DiscBurnStatus, name: &str) -> DiscLayout {
        DiscLayout {
            index,
            media: DiscMedia::Bd25,
            volid: format!("DISC{}", index + 1),
            volid_manual: true,
            units: vec![BurnUnit {
                game_id: 7,
                game_title: "Example".into(),
                size_bytes: 100,
                files: vec![file(name)],
                part_index: index as u32,
                part_count: 3,
            }],
            used_bytes: 100,
            remaining_bytes: 0,
            status,
            last_error: None,
            options: BurnOptions::default(),
        }
    }

    fn sample() -> BurnProject {
        BurnProject {
            version: BURN_PROJECT_VERSION,
            download_root: Some(PathBuf::from("/games")),
            split: SplitPolicy::WhenOversized,
            new_disc_media: DiscMedia::Bd25,
            list: vec![BurnListEntry {
                game_id: 7,
                title: "Example".into(),
                folder: PathBuf::from("/games/Example"),
                size_bytes: 300,
                readiness: DownloadReadiness::Ready,
                split_override: None,
                included: true,
                planned_files: Vec::new(),
            }],
            discs: vec![
                disc(0, DiscBurnStatus::Done, "setup-1.bin"),
                disc(1, DiscBurnStatus::Planned, "setup-2.bin"),
                disc(2, DiscBurnStatus::Planned, "setup-3.bin"),
            ],
        }
    }

    #[test]
    fn roundtrip_keeps_each_discs_files() {
        let path = std::env::temp_dir().join(format!(
            "gog-conjure-burn-project-{}.json",
            std::process::id()
        ));
        let project = sample();
        project.write_to(&path).unwrap();
        let loaded = BurnProject::read_from(&path).unwrap();
        let _ = fs::remove_file(&path);

        assert_eq!(loaded.discs.len(), 3);
        assert_eq!(loaded.discs[0].status, DiscBurnStatus::Done);
        assert_eq!(
            loaded.discs[0].units[0].files[0].relative_name,
            "setup-1.bin"
        );
        assert_eq!(
            loaded.discs[1].units[0].files[0].relative_name,
            "setup-2.bin"
        );
        assert_eq!(
            loaded.discs[2].units[0].files[0].relative_name,
            "setup-3.bin"
        );
        assert_eq!(loaded.list[0].folder, PathBuf::from("/games/Example"));
        assert_eq!(loaded.discs[0].volid, "DISC1");
    }

    #[test]
    fn interrupted_burn_stays_on_the_same_disc() {
        let mut project = sample();
        project.discs[1].status = DiscBurnStatus::Burning;
        let loaded = BurnProject::parse(&project.to_json().unwrap()).unwrap();
        assert_eq!(loaded.discs[1].status, DiscBurnStatus::Failed);
        assert!(loaded.discs[1].last_error.is_some());
        assert_eq!(
            loaded.discs[1].units[0].files[0].relative_name,
            "setup-2.bin"
        );
        assert_eq!(loaded.discs[0].status, DiscBurnStatus::Done);
        assert_eq!(loaded.discs[2].status, DiscBurnStatus::Planned);
    }

    #[test]
    fn newer_project_version_is_rejected() {
        let err = BurnProject::parse(r#"{"version":99,"split":"Never","discs":[]}"#).unwrap_err();
        assert!(err.contains("newer"), "{err}");
    }
}
