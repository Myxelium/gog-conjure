#![allow(dead_code)]

use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::Value;

const EMBED_BASE: &str = "https://embed.gog.com";
const API_BASE: &str = "https://api.gog.com";

#[derive(Debug, Clone)]
pub struct LibraryGame {
    pub id: u64,
    pub title: String,
    pub image: Option<String>,
    pub slug: Option<String>,
    pub category: Option<String>,
    pub year: Option<String>,
    /// First developer. Used by `{studio}` and `{developer}`.
    pub developer: Option<String>,
    pub developers: Option<String>,
    pub publisher: Option<String>,
    pub publishers: Option<String>,
    pub genres: Option<String>,
}

impl Default for LibraryGame {
    fn default() -> Self {
        Self {
            id: 0,
            title: String::new(),
            image: None,
            slug: None,
            category: None,
            year: None,
            developer: None,
            developers: None,
            publisher: None,
            publishers: None,
            genres: None,
        }
    }
}

/// Studio, publisher, year, and genres from gamesdb, filled in after the library list.
#[derive(Debug, Clone, Default)]
pub struct FolderMeta {
    pub developer: Option<String>,
    pub developers: Option<String>,
    pub publisher: Option<String>,
    pub publishers: Option<String>,
    pub year: Option<String>,
    pub genres: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FilteredProducts {
    pub products: Vec<Product>,
    #[serde(rename = "totalPages", default)]
    pub total_pages: u32,
}

#[derive(Debug, Deserialize)]
pub struct Product {
    pub id: u64,
    pub title: String,
    pub image: Option<String>,
    pub slug: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// Unix seconds, an ISO date, or `{ "date": "..." }`.
    #[serde(default, rename = "releaseDate")]
    pub release_date: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct GameDetails {
    pub id: u64,
    pub title: String,
    pub image: Option<String>,
    /// Wide Galaxy / store backdrop. Cover stays in `image`.
    pub background: Option<String>,
    pub installers: Vec<DownloadFile>,
    pub extras: Vec<DownloadFile>,
    /// Owned DLC installers and extras. Files are stored under a subfolder of the game.
    pub dlcs: Vec<Dlc>,
}

#[derive(Debug, Clone)]
pub struct Dlc {
    pub id: Option<u64>,
    pub title: String,
    /// Installers, patches, and language packs.
    pub installers: Vec<DownloadFile>,
    pub extras: Vec<DownloadFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub os: Option<String>,
    pub language: Option<String>,
    pub downlink: String,
    pub kind: FileKind,
    /// Set when this file belongs to a DLC. The value is the folder name under the game.
    pub dlc: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Installer,
    Extra,
    Patch,
    LanguagePack,
}

impl GameDetails {
    pub fn iter_files(&self) -> impl Iterator<Item = &DownloadFile> {
        self.installers.iter().chain(self.extras.iter()).chain(
            self.dlcs
                .iter()
                .flat_map(|dlc| dlc.installers.iter().chain(dlc.extras.iter())),
        )
    }

    pub fn download_files(&self) -> Vec<DownloadFile> {
        self.iter_files().cloned().collect()
    }

    pub fn from_json(id: u64, value: Value) -> Result<Self> {
        let title = value
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown")
            .to_string();

        let image = value
            .get("image")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                value
                    .pointer("/images/logo")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| {
                value
                    .pointer("/images/icon")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });

        let background = background_from_value(&value);

        let mut installers = Vec::new();
        let mut extras = Vec::new();

        // Typical shape:
        // "downloads": [ [ "English", { "windows": [ {...} ], "linux": [ {...} ] } ], ... ]
        if let Some(downloads) = value.get("downloads").and_then(|v| v.as_array()) {
            for (block_idx, block) in downloads.iter().enumerate() {
                parse_download_block(block, block_idx, &mut installers);
            }
        }

        if let Some(extra_list) = value.get("extras").and_then(|v| v.as_array()) {
            for (idx, extra) in extra_list.iter().enumerate() {
                if let Some(file) = parse_file_node(extra, None, None, FileKind::Extra, idx) {
                    extras.push(file);
                }
            }
        }

        let mut dlcs = Vec::new();
        if let Some(list) = value.get("dlcs").and_then(|v| v.as_array()) {
            let mut folders = std::collections::HashSet::new();
            parse_embed_dlcs(list, &mut dlcs, &mut folders);
        }

        let mut details = Self {
            id,
            title,
            image,
            background,
            installers,
            extras,
            dlcs,
        };
        ensure_unique_ids(&mut details);
        Ok(details)
    }
}

impl DownloadFile {
    pub fn relative_name(&self) -> String {
        match self.dlc.as_deref() {
            Some(title) => format!("{}/{}", dlc_folder_name(title), self.name),
            None => self.name.clone(),
        }
    }

    pub fn dest_dir(&self, game_dir: &std::path::Path) -> std::path::PathBuf {
        match self.dlc.as_deref() {
            Some(title) => game_dir.join(dlc_folder_name(title)),
            None => game_dir.to_path_buf(),
        }
    }
}

/// Galaxy formatter on gamesdb `url_format` strings (`{formatter}` includes the underscore).
const GAMESDB_BG_FORMATTER: &str = "_glx_bg_top_padding_7";

/// Wide backdrop from a catalog or gameDetails payload.
///
/// Order: galaxy-specific keys, then `images.background` (the field on
/// `https://api.gog.com/products/{id}`), then top-level `backgroundImage`.
pub fn background_from_value(value: &Value) -> Option<String> {
    fn nonempty(value: Option<&Value>) -> Option<String> {
        value
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    nonempty(value.get("galaxyBackgroundImage"))
        .or_else(|| nonempty(value.get("galaxy_background")))
        .or_else(|| nonempty(value.pointer("/images/galaxyBackgroundImage")))
        .or_else(|| nonempty(value.pointer("/images/galaxy_background")))
        .or_else(|| nonempty(value.pointer("/images/background")))
        .or_else(|| nonempty(value.get("backgroundImage")))
}

/// Galaxy background from `https://gamesdb.gog.com/platforms/gog/external_releases/{id}`.
pub fn background_from_gamesdb(value: &Value) -> Option<String> {
    let raw = value
        .pointer("/game/background/url_format")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(
        raw.replace("{formatter}", GAMESDB_BG_FORMATTER)
            .replace("{ext}", "jpg"),
    )
}

fn parse_download_block(block: &Value, block_idx: usize, out: &mut Vec<DownloadFile>) {
    // Preferred: [ language, { os: [files...] } ]
    if let Some(arr) = block.as_array() {
        let language = arr.first().and_then(|v| v.as_str()).map(|s| s.to_string());
        if let Some(oses) = arr.get(1).and_then(|v| v.as_object()) {
            for (os, entries) in oses {
                collect_os_file_list(os, entries, language.as_deref(), block_idx, out);
            }
            return;
        }
    }

    // Fallback: { windows: [...], mac: [...] }
    if let Some(obj) = block.as_object() {
        for (os, entries) in obj {
            collect_os_file_list(os, entries, None, block_idx, out);
        }
    }
}

fn collect_os_file_list(
    os: &str,
    entries: &Value,
    language: Option<&str>,
    block_idx: usize,
    out: &mut Vec<DownloadFile>,
) {
    let os_norm = normalize_os(os);
    let Some(list) = entries.as_array() else {
        return;
    };

    for (idx, item) in list.iter().enumerate() {
        // Nested language groups: [ { language, files: [...] }, ... ]
        if let Some(files) = item.get("files").and_then(|v| v.as_array()) {
            let lang = item
                .get("language")
                .and_then(|v| v.as_str())
                .or(language)
                .map(|s| s.to_string());
            for (j, file) in files.iter().enumerate() {
                if let Some(parsed) = parse_file_node(
                    file,
                    Some(&os_norm),
                    lang.as_deref(),
                    FileKind::Installer,
                    block_idx * 10_000 + idx * 100 + j,
                ) {
                    out.push(parsed);
                }
            }
            continue;
        }

        if let Some(parsed) = parse_file_node(
            item,
            Some(&os_norm),
            language,
            FileKind::Installer,
            block_idx * 10_000 + idx,
        ) {
            out.push(parsed);
        }
    }
}

fn parse_file_node(
    node: &Value,
    os: Option<&str>,
    language: Option<&str>,
    kind: FileKind,
    idx: usize,
) -> Option<DownloadFile> {
    let downlink = resolve_downlink_field(node)?;
    let name = node
        .get("name")
        .and_then(|v| v.as_str())
        .or_else(|| node.get("manualUrl").and_then(|v| v.as_str()))
        .map(|s| s.rsplit('/').next().unwrap_or(s).to_string())
        .unwrap_or_else(|| "download.bin".into());
    let size = parse_size(node.get("size"));
    let id = node
        .get("id")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => format!("{name}-{idx}"),
        })
        .unwrap_or_else(|| format!("{name}-{idx}-{}", os.unwrap_or("any")));

    Some(DownloadFile {
        id,
        name,
        size,
        os: os.map(|s| s.to_string()),
        language: language.map(|s| s.to_string()),
        downlink,
        kind,
        dlc: None,
    })
}

fn resolve_downlink_field(node: &Value) -> Option<String> {
    if let Some(url) = node.get("downlink").and_then(|v| v.as_str()) {
        return Some(absolutize_gog_url(url));
    }
    if let Some(url) = node.get("manualUrl").and_then(|v| v.as_str()) {
        return Some(absolutize_gog_url(url));
    }
    None
}

fn absolutize_gog_url(url: &str) -> String {
    absolutize_against(url, EMBED_BASE)
}

fn absolutize_api_url(url: &str) -> String {
    absolutize_against(url, API_BASE)
}

fn absolutize_against(url: &str, base: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else if url.starts_with('/') {
        format!("{base}{url}")
    } else {
        format!("{base}/{url}")
    }
}

fn parse_size(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => parse_human_size(s),
        _ => 0,
    }
}

fn parse_human_size(raw: &str) -> u64 {
    let cleaned = raw.replace(',', "").trim().to_string();
    if let Ok(n) = cleaned.parse::<u64>() {
        return n;
    }

    let lower = cleaned.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split_whitespace().collect();
    if parts.len() >= 2 {
        if let Ok(value) = parts[0].parse::<f64>() {
            let mult = match parts[1] {
                "b" | "byte" | "bytes" => 1.0,
                "kb" | "kib" => 1024.0,
                "mb" | "mib" => 1024.0 * 1024.0,
                "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
                "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
                _ => 1.0,
            };
            return (value * mult) as u64;
        }
    }

    // e.g. "1.5GB" without space
    let mut num = String::new();
    let mut unit = String::new();
    for ch in lower.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            if unit.is_empty() {
                num.push(ch);
            }
        } else if !ch.is_whitespace() {
            unit.push(ch);
        }
    }
    if let Ok(value) = num.parse::<f64>() {
        let mult = match unit.as_str() {
            "b" => 1.0,
            "kb" | "kib" => 1024.0,
            "mb" | "mib" => 1024.0 * 1024.0,
            "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
            "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
            _ => 0.0,
        };
        if mult > 0.0 {
            return (value * mult) as u64;
        }
    }
    0
}

fn normalize_os(os: &str) -> String {
    match os.to_ascii_lowercase().as_str() {
        "osx" | "mac" | "macos" => "mac".into(),
        "windows" | "win" => "windows".into(),
        "linux" => "linux".into(),
        other => other.into(),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn file_label(file: &DownloadFile) -> String {
    let mut parts = Vec::new();
    if let Some(os) = &file.os {
        parts.push(os.clone());
    }
    if let Some(lang) = &file.language {
        parts.push(lang.clone());
    }
    parts.push(file.name.clone());
    if file.size > 0 {
        parts.push(format_bytes(file.size));
    }
    parts.join(" · ")
}

pub fn ensure_unique_ids(details: &mut GameDetails) {
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    assign_unique_ids(&mut details.installers, &mut seen);
    assign_unique_ids(&mut details.extras, &mut seen);
    for dlc in &mut details.dlcs {
        assign_unique_ids(&mut dlc.installers, &mut seen);
        assign_unique_ids(&mut dlc.extras, &mut seen);
    }
}

fn assign_unique_ids(files: &mut [DownloadFile], seen: &mut std::collections::HashSet<String>) {
    for file in files {
        let base = file.id.clone();
        let mut id = base.clone();
        let mut n = 1;
        while !seen.insert(id.clone()) {
            n += 1;
            id = format!("{base}-{n}");
        }
        file.id = id;
    }
}

fn dlc_folder_name(title: &str) -> String {
    let clean = sanitize_filename::sanitize(title);
    if clean.is_empty() || clean == "." || clean == ".." {
        "DLC".into()
    } else {
        clean
    }
}

fn unique_dlc_title(title: &str, folders: &mut std::collections::HashSet<String>) -> String {
    let base = {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            "DLC"
        } else {
            trimmed
        }
    };
    let mut candidate = base.to_string();
    let mut n = 2;
    loop {
        let folder = dlc_folder_name(&candidate).to_lowercase();
        if folders.insert(folder) {
            return candidate;
        }
        candidate = format!("{base} ({n})");
        n += 1;
    }
}

/// Embed `gameDetails` shape: `dlcs` is an array of objects with the same
/// `downloads` / `extras` / nested `dlcs` fields as the base game.
fn parse_embed_dlcs(
    list: &[Value],
    out: &mut Vec<Dlc>,
    folders: &mut std::collections::HashSet<String>,
) {
    for node in list {
        let raw_title = node.get("title").and_then(|v| v.as_str()).unwrap_or("DLC");
        let id = json_u64(node.get("id"));

        let mut installers = Vec::new();
        let mut extras = Vec::new();
        if let Some(downloads) = node.get("downloads") {
            if let Some(blocks) = downloads.as_array() {
                for (block_idx, block) in blocks.iter().enumerate() {
                    parse_download_block(block, block_idx, &mut installers);
                }
            } else if downloads.is_object() {
                let (parsed_installers, parsed_extras) = parse_catalog_downloads(downloads, id);
                installers.extend(parsed_installers);
                extras.extend(parsed_extras);
            }
        }
        if let Some(extra_list) = node.get("extras").and_then(|v| v.as_array()) {
            for (idx, extra) in extra_list.iter().enumerate() {
                if let Some(file) = parse_file_node(extra, None, None, FileKind::Extra, idx) {
                    extras.push(file);
                }
            }
        }
        if !installers.is_empty() || !extras.is_empty() {
            let title = unique_dlc_title(raw_title, folders);
            stamp_dlc(&mut installers, &mut extras, &title);
            out.push(Dlc {
                id,
                title,
                installers,
                extras,
            });
        }
        if let Some(nested) = node.get("dlcs").and_then(|v| v.as_array()) {
            parse_embed_dlcs(nested, out, folders);
        }
    }
}

fn stamp_dlc(installers: &mut [DownloadFile], extras: &mut [DownloadFile], title: &str) {
    for file in installers.iter_mut().chain(extras.iter_mut()) {
        file.dlc = Some(title.to_string());
    }
    disambiguate_names(installers);
    disambiguate_names(extras);
}

fn disambiguate_names(files: &mut [DownloadFile]) {
    use std::collections::HashMap;
    let mut totals: HashMap<String, usize> = HashMap::new();
    for file in files.iter() {
        *totals.entry(file.name.to_lowercase()).or_insert(0) += 1;
    }
    for file in files.iter_mut() {
        if totals.get(&file.name.to_lowercase()).copied().unwrap_or(0) <= 1 {
            continue;
        }
        let mut bits = Vec::new();
        if let Some(os) = &file.os {
            bits.push(os.clone());
        }
        if let Some(lang) = &file.language {
            bits.push(lang.clone());
        }
        bits.push(file.id.clone());
        file.name = format!("{} ({})", file.name, bits.join(" · "));
    }
}

/// Catalog product document (`api.gog.com/products/{id}?expand=downloads,expanded_dlcs`).
///
/// `expanded_dlcs` is preferred. When that array is empty, [`dlc_ids_pending`]
/// lists ids from `dlcs.products` that still need a second request.
pub fn dlcs_from_product_json(
    root: &Value,
    owned: Option<&std::collections::HashSet<u64>>,
) -> Vec<Dlc> {
    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut folders = std::collections::HashSet::new();
    if let Some(id) = json_u64(root.get("id")) {
        seen_ids.insert(id);
    }
    if let Some(list) = root.get("expanded_dlcs").and_then(|v| v.as_array()) {
        for product in list {
            push_catalog_dlc(product, owned, &mut out, &mut seen_ids, &mut folders);
        }
    }
    out
}

/// Products returned by `GET /products?ids=…&expand=downloads,expanded_dlcs`.
pub fn dlcs_from_product_list(
    products: &[Value],
    owned: Option<&std::collections::HashSet<u64>>,
) -> Vec<Dlc> {
    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut folders = std::collections::HashSet::new();
    for product in products {
        push_catalog_dlc(product, owned, &mut out, &mut seen_ids, &mut folders);
    }
    out
}

/// DLC product ids that still need `GET /products?ids=…` because they were not inlined.
pub fn dlc_ids_pending(root: &Value) -> Vec<u64> {
    let mut ids = Vec::new();
    if let Some(list) = root.get("expanded_dlcs").and_then(|v| v.as_array()) {
        let inlined = !list.is_empty()
            && list.iter().all(|product| {
                product.get("downloads").is_some() || product.get("expanded_dlcs").is_some()
            });
        if inlined {
            return Vec::new();
        }
        for product in list {
            if product.get("downloads").is_none() {
                if let Some(id) = json_u64(product.get("id")) {
                    ids.push(id);
                }
            }
        }
    }
    if let Some(products) = root.pointer("/dlcs/products").and_then(|v| v.as_array()) {
        for product in products {
            if let Some(id) = json_u64(product.get("id")) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    ids
}

/// Keep catalog DLCs, and any embed-only titles the catalog response did not include.
pub fn merge_dlcs(embed: Vec<Dlc>, product: Vec<Dlc>) -> Vec<Dlc> {
    if product.is_empty() {
        return embed;
    }
    let mut folders: std::collections::HashSet<String> = product
        .iter()
        .map(|dlc| dlc_folder_name(&dlc.title).to_lowercase())
        .collect();
    let mut out = product;
    for mut dlc in embed {
        let folder = dlc_folder_name(&dlc.title).to_lowercase();
        if !folders.insert(folder) {
            continue;
        }
        let title = dlc.title.clone();
        stamp_dlc(&mut dlc.installers, &mut dlc.extras, &title);
        out.push(dlc);
    }
    out
}

fn push_catalog_dlc(
    product: &Value,
    owned: Option<&std::collections::HashSet<u64>>,
    out: &mut Vec<Dlc>,
    seen_ids: &mut std::collections::HashSet<u64>,
    folders: &mut std::collections::HashSet<String>,
) {
    let id = json_u64(product.get("id"));
    if let Some(id) = id {
        if !seen_ids.insert(id) {
            return;
        }
    }
    let owned_by_user = match (id, owned) {
        (Some(id), Some(set)) => set.contains(&id),
        _ => true,
    };
    let installable = product.get("is_installable").and_then(|v| v.as_bool()) != Some(false);

    let raw_title = product
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("DLC");
    if owned_by_user && installable {
        if let Some(downloads) = product.get("downloads") {
            let (mut installers, mut extras) = parse_catalog_downloads(downloads, id);
            if !installers.is_empty() || !extras.is_empty() {
                let title = unique_dlc_title(raw_title, folders);
                stamp_dlc(&mut installers, &mut extras, &title);
                out.push(Dlc {
                    id,
                    title,
                    installers,
                    extras,
                });
            }
        }
    }
    if let Some(nested) = product.get("expanded_dlcs").and_then(|v| v.as_array()) {
        for child in nested {
            push_catalog_dlc(child, owned, out, seen_ids, folders);
        }
    }
}

fn parse_catalog_downloads(
    downloads: &Value,
    product_id: Option<u64>,
) -> (Vec<DownloadFile>, Vec<DownloadFile>) {
    let mut installers = Vec::new();
    let mut extras = Vec::new();
    let Some(obj) = downloads.as_object() else {
        return (installers, extras);
    };
    for (category, kind, bonus) in [
        ("installers", FileKind::Installer, false),
        ("patches", FileKind::Patch, false),
        ("language_packs", FileKind::LanguagePack, false),
        ("bonus_content", FileKind::Extra, true),
    ] {
        let Some(groups) = obj.get(category).and_then(|v| v.as_array()) else {
            continue;
        };
        for group in groups {
            let parsed = parse_catalog_group(group, kind, product_id);
            if bonus {
                extras.extend(parsed);
            } else {
                installers.extend(parsed);
            }
        }
    }
    (installers, extras)
}

fn parse_catalog_group(
    group: &Value,
    kind: FileKind,
    product_id: Option<u64>,
) -> Vec<DownloadFile> {
    let count = group.get("count").and_then(|v| v.as_u64());
    let total_size = parse_size(group.get("total_size"));
    if count == Some(0) && total_size == 0 {
        return Vec::new();
    }
    let Some(files) = group.get("files").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    if files.is_empty() {
        return Vec::new();
    }
    let group_name = group
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let os = group.get("os").and_then(|v| v.as_str()).map(normalize_os);
    let language = group
        .get("language_full")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            group
                .get("language")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
    let os_for_kind = match kind {
        FileKind::Extra => None,
        _ => os,
    };
    let language_for_kind = match kind {
        FileKind::Extra => None,
        _ => language,
    };

    let mut out = Vec::new();
    for (idx, file) in files.iter().enumerate() {
        let Some(downlink) = file.get("downlink").and_then(|v| v.as_str()) else {
            continue;
        };
        let file_id = file
            .get("id")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => format!("{idx}"),
            })
            .unwrap_or_else(|| format!("{idx}"));
        let mut size = parse_size(file.get("size"));
        if size == 0 && files.len() == 1 {
            size = total_size;
        }
        let name = if files.len() == 1 {
            if group_name.is_empty() {
                file_id.clone()
            } else {
                group_name.clone()
            }
        } else if group_name.is_empty() {
            file_id.clone()
        } else {
            format!("{group_name} ({file_id})")
        };
        let id = match product_id {
            Some(product) => format!("dlc-{product}-{file_id}"),
            None => format!("dlc-{file_id}"),
        };
        out.push(DownloadFile {
            id,
            name,
            size,
            os: os_for_kind.clone(),
            language: language_for_kind.clone(),
            downlink: absolutize_api_url(downlink),
            kind,
            dlc: None,
        });
    }
    out
}

fn json_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| value.as_str()?.parse().ok())
}

/// Year from a filtered-products `releaseDate` or an ISO timestamp.
pub fn year_from_release(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => map
            .get("date")
            .and_then(year_from_release)
            .or_else(|| map.get("timestamp").and_then(year_from_release)),
        Value::Number(n) => {
            let secs = n.as_i64().or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))?;
            if (1970..=2100).contains(&secs) {
                return Some(secs.to_string());
            }
            chrono::DateTime::from_timestamp(secs, 0).map(|dt| dt.format("%Y").to_string())
        }
        Value::String(raw) => year_in_text(raw),
        _ => None,
    }
}

fn year_in_text(raw: &str) -> Option<String> {
    let digits: String = raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() == 4 {
        let year: i32 = digits.parse().ok()?;
        if (1970..=2100).contains(&year) {
            return Some(digits);
        }
    }
    None
}

pub fn folder_meta_from_gamesdb(value: &Value) -> FolderMeta {
    let game = value.get("game").unwrap_or(value);
    let developers = names_from_list(game.get("developers"));
    let publishers = names_from_list(game.get("publishers"));
    let genres = names_from_list(game.get("genres"));
    let year = game
        .get("first_release_date")
        .and_then(year_from_release)
        .or_else(|| value.get("first_release_date").and_then(year_from_release));
    FolderMeta {
        developer: developers.as_ref().and_then(|list| list.split(", ").next().map(str::to_string)),
        developers,
        publisher: publishers.as_ref().and_then(|list| list.split(", ").next().map(str::to_string)),
        publishers,
        year,
        genres,
    }
}

fn names_from_list(value: Option<&Value>) -> Option<String> {
    let list = value?.as_array()?;
    let names: Vec<&str> = list
        .iter()
        .filter_map(|item| item.get("name").and_then(|v| v.as_str()).or_else(|| item.as_str()))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

pub fn parse_owned_ids(value: Value) -> Result<Vec<u64>> {
    value
        .get("owned")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("missing owned array"))
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .collect()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_language_os_download_blocks() {
        let value = json!({
            "title": "Example Game",
            "downloads": [[
                "English",
                {
                    "windows": [{
                        "name": "setup_example.exe",
                        "size": "1.5 GB",
                        "manualUrl": "/downlink/example/setup_example.exe"
                    }],
                    "linux": [{
                        "name": "example.sh",
                        "size": "800 MB",
                        "downlink": "https://embed.gog.com/downlink/example/example.sh"
                    }]
                }
            ]],
            "extras": [{
                "name": "manual.pdf",
                "size": "12 MB",
                "manualUrl": "/downlink/example/manual.pdf"
            }]
        });

        let details = GameDetails::from_json(42, value).unwrap();
        assert_eq!(details.title, "Example Game");
        assert_eq!(details.installers.len(), 2);
        assert_eq!(details.extras.len(), 1);
        assert!(details
            .installers
            .iter()
            .any(|f| f.os.as_deref() == Some("windows")));
        assert!(details
            .installers
            .iter()
            .any(|f| f.os.as_deref() == Some("linux")));
        assert!(details.installers[0]
            .downlink
            .starts_with("https://embed.gog.com/"));
        assert!(details.installers.iter().any(|f| f.size > 1_000_000_000));
    }

    #[test]
    fn parse_human_sizes() {
        assert_eq!(parse_human_size("1024"), 1024);
        assert_eq!(
            parse_human_size("1.5 GB"),
            (1.5 * 1024.0 * 1024.0 * 1024.0) as u64
        );
        assert_eq!(parse_human_size("800 MB"), 800 * 1024 * 1024);
    }

    #[test]
    fn parses_multiple_language_download_blocks() {
        let value = json!({
            "title": "Multi Lang Game",
            "downloads": [
                ["English", { "windows": [{
                    "name": "setup_en.exe", "size": "100 MB",
                    "manualUrl": "/downlink/game/setup_en.exe"
                }]}],
                ["Deutsch", { "windows": [{
                    "name": "setup_de.exe", "size": "100 MB",
                    "manualUrl": "/downlink/game/setup_de.exe"
                }], "linux": [{
                    "name": "setup_de.sh", "size": "90 MB",
                    "manualUrl": "/downlink/game/setup_de.sh"
                }]}],
                ["français", { "windows": [{
                    "name": "setup_fr.exe", "size": "100 MB",
                    "manualUrl": "/downlink/game/setup_fr.exe"
                }]}]
            ],
            "extras": []
        });
        let details = GameDetails::from_json(1, value).unwrap();
        let langs: std::collections::BTreeSet<_> = details
            .installers
            .iter()
            .filter_map(|f| f.language.as_deref())
            .collect();
        assert_eq!(
            langs,
            ["Deutsch", "English", "français"]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
        );
        assert_eq!(details.installers.len(), 4);
    }

    #[test]
    fn background_prefers_galaxy_then_images_background_then_embed_field() {
        let galaxy = json!({
            "title": "G",
            "image": "cover-id",
            "galaxyBackgroundImage": "//images.gog-statics.com/galaxy.jpg",
            "images": { "background": "//images.gog-statics.com/store.jpg" },
            "backgroundImage": "//images.gog-statics.com/embed.jpg"
        });
        let details = GameDetails::from_json(1, galaxy).unwrap();
        assert_eq!(
            details.background.as_deref(),
            Some("//images.gog-statics.com/galaxy.jpg")
        );

        let store = json!({
            "title": "S",
            "images": { "background": "//images.gog-statics.com/store.jpg" },
            "backgroundImage": "//images.gog-statics.com/embed.jpg"
        });
        assert_eq!(
            GameDetails::from_json(2, store)
                .unwrap()
                .background
                .as_deref(),
            Some("//images.gog-statics.com/store.jpg")
        );

        let embed = json!({
            "title": "E",
            "image": "cover-id",
            "backgroundImage": "//images.gog-statics.com/embed.jpg"
        });
        assert_eq!(
            GameDetails::from_json(3, embed)
                .unwrap()
                .background
                .as_deref(),
            Some("//images.gog-statics.com/embed.jpg")
        );

        let cover_only = json!({ "title": "C", "image": "cover-id" });
        assert_eq!(
            GameDetails::from_json(4, cover_only).unwrap().background,
            None
        );

        let product = json!({
            "id": 1453375253,
            "title": "Stardew Valley",
            "images": {
                "background": "//images-4.gog-statics.com/stardew-bg.jpg",
                "logo": "//images-1.gog-statics.com/stardew_glx_logo.jpg"
            }
        });
        assert_eq!(
            background_from_value(&product).as_deref(),
            Some("//images-4.gog-statics.com/stardew-bg.jpg")
        );
    }

    #[test]
    fn gamesdb_background_uses_galaxy_formatter() {
        let value = json!({
            "external_id": "1453375253",
            "game": {
                "background": {
                    "url_format": "https://images.gog.com/abc{formatter}.{ext}?namespace=gamesdb"
                }
            }
        });
        assert_eq!(
            background_from_gamesdb(&value).as_deref(),
            Some("https://images.gog.com/abc_glx_bg_top_padding_7.jpg?namespace=gamesdb")
        );
        assert_eq!(background_from_gamesdb(&json!({})), None);
    }

    #[test]
    fn parses_embed_dlcs_including_nested() {
        let value = json!({
            "title": "Base Game",
            "downloads": [[
                "English",
                { "windows": [{
                    "id": "base",
                    "name": "setup_base.exe",
                    "size": "10 MB",
                    "manualUrl": "/downlink/base/setup_base.exe"
                }]}
            ]],
            "extras": [],
            "dlcs": [{
                "id": 7,
                "title": "Hearts of Stone",
                "downloads": [[
                    "English",
                    { "windows": [{
                        "id": "hos",
                        "name": "setup_hos.exe",
                        "size": "2 GB",
                        "manualUrl": "/downlink/hos/setup_hos.exe"
                    }]}
                ]],
                "extras": [{
                    "name": "soundtrack.zip",
                    "size": "40 MB",
                    "manualUrl": "/downlink/hos/soundtrack.zip"
                }],
                "dlcs": [{
                    "title": "Bonus Quest",
                    "downloads": [[
                        "English",
                        { "linux": [{
                            "name": "setup_quest.sh",
                            "size": "5 MB",
                            "manualUrl": "/downlink/quest/setup_quest.sh"
                        }]}
                    ]],
                    "extras": []
                }]
            }]
        });
        let details = GameDetails::from_json(1, value).unwrap();
        assert_eq!(details.dlcs.len(), 2);
        assert_eq!(details.dlcs[0].title, "Hearts of Stone");
        assert_eq!(details.dlcs[0].id, Some(7));
        assert_eq!(details.dlcs[0].installers.len(), 1);
        assert_eq!(details.dlcs[0].extras.len(), 1);
        assert_eq!(
            details.dlcs[0].installers[0].dlc.as_deref(),
            Some("Hearts of Stone")
        );
        assert_eq!(
            details.dlcs[0].installers[0].relative_name(),
            "Hearts of Stone/setup_hos.exe"
        );
        assert_eq!(details.dlcs[1].title, "Bonus Quest");
        assert_eq!(details.dlcs[1].installers[0].os.as_deref(), Some("linux"));
        assert_eq!(details.download_files().len(), 4);
    }

    #[test]
    fn catalog_dlcs_keep_owned_installers_and_split_parts() {
        let value = json!({
            "id": 1,
            "title": "Base",
            "expanded_dlcs": [
                {
                    "id": 2,
                    "title": "Hearts of Stone",
                    "is_installable": true,
                    "downloads": {
                        "installers": [{
                            "name": "Hearts of Stone",
                            "os": "windows",
                            "language": "en",
                            "language_full": "English",
                            "total_size": 1000,
                            "files": [
                                {"id": "part0", "size": 400, "downlink": "https://api.gog.com/products/2/downlink/installer/part0"},
                                {"id": "part1", "size": 600, "downlink": "https://api.gog.com/products/2/downlink/installer/part1"}
                            ]
                        }],
                        "patches": [{
                            "name": "Update",
                            "os": "osx",
                            "language_full": "English",
                            "files": [{
                                "id": "patch0",
                                "size": 10,
                                "downlink": "/products/2/downlink/patch/patch0"
                            }]
                        }],
                        "bonus_content": [{
                            "name": "Soundtrack",
                            "count": 1,
                            "total_size": 50,
                            "files": [{
                                "id": 9,
                                "size": 50,
                                "downlink": "https://api.gog.com/products/2/downlink/product_bonus/9"
                            }]
                        }]
                    }
                },
                {
                    "id": 3,
                    "title": "Not Owned",
                    "is_installable": true,
                    "downloads": {
                        "installers": [{
                            "name": "Skip",
                            "os": "windows",
                            "language_full": "English",
                            "files": [{
                                "id": "nope",
                                "size": 1,
                                "downlink": "https://api.gog.com/dl/nope"
                            }]
                        }]
                    }
                }
            ]
        });
        let mut owned = std::collections::HashSet::new();
        owned.insert(2);
        let dlcs = dlcs_from_product_json(&value, Some(&owned));
        assert_eq!(dlcs.len(), 1);
        assert_eq!(dlcs[0].title, "Hearts of Stone");
        assert_eq!(dlcs[0].installers.len(), 3);
        assert_eq!(dlcs[0].extras.len(), 1);
        assert_eq!(dlcs[0].extras[0].kind, FileKind::Extra);
        assert!(dlcs[0].extras[0].os.is_none());
        let names: Vec<_> = dlcs[0].installers.iter().map(|f| f.name.as_str()).collect();
        assert!(names.iter().any(|n| n.contains("part0")));
        assert!(names.iter().any(|n| n.contains("part1")));
        assert_eq!(dlcs[0].installers[2].os.as_deref(), Some("mac"));
        assert_eq!(dlcs[0].installers[2].kind, FileKind::Patch);
        assert!(dlcs[0].installers[2]
            .downlink
            .starts_with("https://api.gog.com/"));
        assert!(dlc_ids_pending(&value).is_empty());
    }

    #[test]
    fn pending_dlc_ids_when_expansion_is_empty() {
        let value = json!({
            "id": 1,
            "expanded_dlcs": [],
            "dlcs": { "products": [{"id": 9}, {"id": "10"}] }
        });
        assert_eq!(dlc_ids_pending(&value), vec![9, 10]);
        assert!(dlcs_from_product_json(&value, None).is_empty());
    }

    #[test]
    fn gamesdb_meta_reads_studio_and_year() {
        let value = json!({
            "first_release_date": "2016-02-26T00:00:00+0000",
            "game": {
                "developers": [{"name": "ConcernedApe"}],
                "publishers": [{"name": "Chucklefish Games"}, {"name": "ConcernedApe"}],
                "genres": [{"name": "Simulation"}],
                "first_release_date": "2016-02-26T00:00:00+0000"
            }
        });
        let meta = folder_meta_from_gamesdb(&value);
        assert_eq!(meta.developer.as_deref(), Some("ConcernedApe"));
        assert_eq!(meta.publisher.as_deref(), Some("Chucklefish Games"));
        assert_eq!(meta.year.as_deref(), Some("2016"));
        assert_eq!(meta.genres.as_deref(), Some("Simulation"));
        assert_eq!(
            year_from_release(&json!(1456704000)).as_deref(),
            Some("2016")
        );
    }
}
