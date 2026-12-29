use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PACKAGEINFO_MAGIC_27: u32 = 0x06_56_55_27;
const PACKAGEINFO_MAGIC_28: u32 = 0x06_56_55_28;
const APPINFO_MAGIC_27: u32 = 0x07_56_44_27;
const APPINFO_MAGIC_28: u32 = 0x07_56_44_28;
const APPINFO_MAGIC_29: u32 = 0x07_56_44_29;
const APPINFO_MAGIC_42: u32 = 0x07_56_44_2a;
const MAX_STORAGE_SCAN_ENTRIES: usize = 250_000;
const MAX_STORAGE_SCAN_DURATION: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalAppName {
    pub appid: u64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct LocalLicenseApp {
    pub appid: u64,
    pub package_id: u32,
    pub time_created: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StorageLibrary {
    pub path: String,
    pub drive: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StorageInstall {
    pub appid: u64,
    pub library_path: String,
    pub install_path: String,
    pub game_bytes: u64,
    pub workshop_bytes: u64,
    pub shader_cache_bytes: u64,
    pub compatdata_bytes: u64,
    pub total_bytes: u64,
    pub scanned_at: u64,
    pub scan_truncated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StorageInventory {
    pub libraries: Vec<StorageLibrary>,
    pub installs: Vec<StorageInstall>,
}

#[derive(Debug, Clone, PartialEq)]
enum BinaryKvValue {
    Object(BTreeMap<String, BinaryKvValue>),
    String(String),
    I32(i32),
    U64(u64),
}

#[tauri::command]
pub fn load_local_license_library(
    steam_path: String,
    steam_id3: String,
) -> Result<Vec<LocalLicenseApp>, String> {
    let account_id = steam_id3
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("Invalid Steam ID3/account ID: {steam_id3}"))?;
    let license_path = PathBuf::from(&steam_path)
        .join("userdata")
        .join(&steam_id3)
        .join("config")
        .join("licensecache");
    let package_path = PathBuf::from(&steam_path)
        .join("appcache")
        .join("packageinfo.vdf");

    if !license_path.exists() {
        return Err(format!(
            "licensecache not found at {}",
            license_path.display()
        ));
    }
    if !package_path.exists() {
        return Err(format!(
            "packageinfo.vdf not found at {}",
            package_path.display()
        ));
    }

    let licenses = parse_licensecache_entries(
        &fs::read(&license_path).map_err(|error| {
            format!(
                "Failed to read licensecache {}: {}",
                license_path.display(),
                error
            )
        })?,
        account_id,
    )?;
    let packages = parse_packageinfo(&fs::read(&package_path).map_err(|error| {
        format!(
            "Failed to read packageinfo.vdf {}: {}",
            package_path.display(),
            error
        )
    })?)?;

    let mut apps = BTreeSet::new();
    for (package_id, time_created) in licenses {
        if package_id == 0 {
            continue;
        }
        if let Some(appids) = packages.get(&package_id) {
            for appid in appids {
                apps.insert(LocalLicenseApp {
                    appid: u64::from(*appid),
                    package_id,
                    time_created,
                });
            }
        }
    }

    Ok(apps.into_iter().collect())
}

/// Return the app IDs for Steam games that have a local app manifest.
///
/// Steam can keep games in more than one library, so include the configured
/// Steam root and the paths listed in libraryfolders.vdf. A manifest filename
/// is the most stable local signal that an app is installed; its contents are
/// deliberately not parsed here because Steam may rewrite them while the
/// client is running.
#[tauri::command]
pub fn load_installed_library(steam_path: String) -> Result<Vec<u64>, String> {
    let trimmed = steam_path.trim();
    if trimmed.is_empty() {
        return Err("Steam path is required to scan installed games".to_string());
    }

    let steam_root = PathBuf::from(trimmed);
    if !steam_root.is_dir() {
        return Err(format!(
            "Steam installation directory does not exist: {}",
            steam_root.display()
        ));
    }
    if !steam_root.join("steamapps").is_dir() {
        return Err(format!(
            "Steam apps directory does not exist: {}",
            steam_root.join("steamapps").display()
        ));
    }

    let mut installed = BTreeSet::new();
    for library_root in steam_library_roots(&steam_root) {
        let steamapps = library_root.join("steamapps");
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };

        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_file() {
                continue;
            }
            if let Some(appid) = appid_from_manifest_name(&entry.path()) {
                installed.insert(appid);
            }
        }
    }

    Ok(installed.into_iter().collect())
}

#[tauri::command]
pub async fn load_storage_inventory(steam_path: String) -> Result<StorageInventory, String> {
    tauri::async_runtime::spawn_blocking(move || build_storage_inventory(&steam_path))
        .await
        .map_err(|error| format!("Storage scan worker failed: {error}"))?
}

fn build_storage_inventory(steam_path: &str) -> Result<StorageInventory, String> {
    let steam_root = PathBuf::from(steam_path.trim());
    if !steam_root.join("steamapps").is_dir() {
        return Err(format!(
            "Steam apps directory does not exist: {}",
            steam_root.join("steamapps").display()
        ));
    }
    let scanned_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut libraries = Vec::new();
    let mut installs = Vec::new();
    let mut scan_budget = DirectoryScanBudget::new();
    for library_root in steam_library_roots(&steam_root) {
        let steamapps = library_root.join("steamapps");
        if !steamapps.is_dir() {
            continue;
        }
        libraries.push(StorageLibrary {
            path: library_root.to_string_lossy().into_owned(),
            drive: drive_label(&library_root),
            total_bytes: fs2::total_space(&library_root).unwrap_or(0),
            free_bytes: fs2::available_space(&library_root).unwrap_or(0),
        });
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.flatten() {
            let manifest_path = entry.path();
            let Some(appid) = appid_from_manifest_name(&manifest_path) else {
                continue;
            };
            let Ok(manifest) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let install_dir =
                vdf_string_value(&manifest, "installdir").unwrap_or_else(|| appid.to_string());
            let install_path = steamapps.join("common").join(install_dir);
            // Steam already records these two expensive directory totals. Reading
            // the manifests avoids walking every game and Workshop file whenever
            // the planner opens. Fall back to a filesystem scan for old or
            // incomplete manifests.
            let game = manifest_size(&manifest)
                .map(complete_directory_size)
                .unwrap_or_else(|| directory_size_with_budget(&install_path, &mut scan_budget));
            let workshop_path = steamapps
                .join("workshop")
                .join("content")
                .join(appid.to_string());
            let workshop_manifest = steamapps
                .join("workshop")
                .join(format!("appworkshop_{appid}.acf"));
            let workshop = fs::read_to_string(&workshop_manifest)
                .ok()
                .and_then(|content| manifest_size(&content))
                .map(complete_directory_size)
                .unwrap_or_else(|| directory_size_with_budget(&workshop_path, &mut scan_budget));
            let shader_cache = directory_size_with_budget(
                &steamapps.join("shadercache").join(appid.to_string()),
                &mut scan_budget,
            );
            let compatdata = directory_size_with_budget(
                &steamapps.join("compatdata").join(appid.to_string()),
                &mut scan_budget,
            );
            installs.push(StorageInstall {
                appid,
                library_path: library_root.to_string_lossy().into_owned(),
                install_path: install_path.to_string_lossy().into_owned(),
                game_bytes: game.bytes,
                workshop_bytes: workshop.bytes,
                shader_cache_bytes: shader_cache.bytes,
                compatdata_bytes: compatdata.bytes,
                total_bytes: game
                    .bytes
                    .saturating_add(workshop.bytes)
                    .saturating_add(shader_cache.bytes)
                    .saturating_add(compatdata.bytes),
                scanned_at,
                scan_truncated: game.truncated
                    || workshop.truncated
                    || shader_cache.truncated
                    || compatdata.truncated,
            });
        }
    }
    installs.sort_by_key(|item| item.appid);
    libraries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(StorageInventory {
        libraries,
        installs,
    })
}

fn manifest_size(content: &str) -> Option<u64> {
    vdf_string_value(content, "SizeOnDisk")?.parse().ok()
}

fn complete_directory_size(bytes: u64) -> DirectorySize {
    DirectorySize {
        bytes,
        truncated: false,
    }
}

fn vdf_string_value(content: &str, wanted_key: &str) -> Option<String> {
    content.lines().find_map(|line| {
        let values = parse_vdf_quoted_strings(line);
        (values.len() >= 2 && values[0].eq_ignore_ascii_case(wanted_key)).then(|| values[1].clone())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DirectorySize {
    bytes: u64,
    truncated: bool,
}

struct DirectoryScanBudget {
    started: Instant,
    visited: usize,
}

impl DirectoryScanBudget {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            visited: 0,
        }
    }

    fn exhausted(&self) -> bool {
        self.visited >= MAX_STORAGE_SCAN_ENTRIES
            || self.started.elapsed() >= MAX_STORAGE_SCAN_DURATION
    }
}

#[cfg(test)]
fn directory_size(root: &Path) -> DirectorySize {
    directory_size_with_budget(root, &mut DirectoryScanBudget::new())
}

fn directory_size_with_budget(root: &Path, budget: &mut DirectoryScanBudget) -> DirectorySize {
    let mut bytes = 0_u64;
    let mut stack = vec![root.to_path_buf()];

    while let Some(path) = stack.pop() {
        if budget.exhausted() {
            return DirectorySize {
                bytes,
                truncated: true,
            };
        }
        budget.visited += 1;

        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link_like(&metadata) {
            continue;
        }
        if metadata.is_file() {
            bytes = bytes.saturating_add(metadata.len());
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget.exhausted() {
                return DirectorySize {
                    bytes,
                    truncated: true,
                };
            }
            stack.push(entry.path());
        }
    }

    DirectorySize {
        bytes,
        truncated: false,
    }
}

fn is_link_like(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

fn drive_label(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.components()
            .next()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned())
    }
    #[cfg(not(windows))]
    {
        path.ancestors()
            .last()
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }
}

fn steam_library_roots(steam_root: &Path) -> Vec<PathBuf> {
    let mut roots = BTreeSet::from([steam_root.to_path_buf()]);
    let vdf_paths = [
        steam_root.join("steamapps").join("libraryfolders.vdf"),
        steam_root.join("config").join("libraryfolders.vdf"),
    ];

    for path in vdf_paths {
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        for library_path in parse_vdf_path_values(&content) {
            let candidate = PathBuf::from(library_path);
            roots.insert(if candidate.is_absolute() {
                candidate
            } else {
                steam_root.join(candidate)
            });
        }
    }

    roots.into_iter().collect()
}

fn parse_vdf_path_values(content: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(|line| {
            let values = parse_vdf_quoted_strings(line);
            (values.len() >= 2 && values[0].eq_ignore_ascii_case("path"))
                .then(|| values[1].trim().to_string())
        })
        .filter(|value| !value.is_empty())
        .collect()
}

fn parse_vdf_quoted_strings(line: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;

    for character in line.chars() {
        if !in_quotes {
            if character == '"' {
                current.clear();
                in_quotes = true;
            }
            continue;
        }

        if escaped {
            current.push(match character {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '\\' => '\\',
                '"' => '"',
                other => other,
            });
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            values.push(current.clone());
            current.clear();
            in_quotes = false;
        } else {
            current.push(character);
        }
    }

    if in_quotes && escaped {
        current.push('\\');
    }
    if in_quotes {
        values.push(current);
    }
    values
}

fn appid_from_manifest_name(path: &Path) -> Option<u64> {
    let filename = path.file_name()?.to_str()?;
    let appid = filename.strip_prefix("appmanifest_")?;
    let appid = appid
        .strip_suffix(".acf")
        .or_else(|| appid.strip_suffix(".ACF"))?;
    let appid = appid.parse::<u64>().ok()?;
    (appid > 0).then_some(appid)
}

pub fn parse_licensecache(data: &[u8], account_id: i32) -> Result<Vec<u32>, String> {
    Ok(parse_licensecache_entries(data, account_id)?
        .into_iter()
        .map(|(package_id, _)| package_id)
        .collect())
}

pub fn parse_licensecache_entries(
    data: &[u8],
    account_id: i32,
) -> Result<Vec<(u32, u64)>, String> {
    if data.len() <= 4 {
        return Ok(Vec::new());
    }
    let decrypted = decrypt_licensecache(account_id, data);
    parse_license_list_protobuf(&decrypted[..decrypted.len().saturating_sub(4)])
}

fn decrypt_licensecache(account_id: i32, data: &[u8]) -> Vec<u8> {
    let mut random = SteamRandomStream::new();
    random.set_seed(account_id);
    data.iter()
        .map(|byte| byte ^ random.random_char())
        .collect()
}

fn parse_license_list_protobuf(data: &[u8]) -> Result<Vec<(u32, u64)>, String> {
    let mut pos = 0usize;
    let mut packages = Vec::new();
    while pos < data.len() {
        let key = read_varint(data, &mut pos)?;
        let field = key >> 3;
        let wire_type = key & 0x07;
        if field == 2 && wire_type == 2 {
            let len = read_varint(data, &mut pos)? as usize;
            let end = pos
                .checked_add(len)
                .ok_or("licensecache protobuf length overflow".to_string())?;
            let message = data
                .get(pos..end)
                .ok_or("licensecache protobuf license message truncated".to_string())?;
            if let Some(entry) = parse_license_entry(message)? {
                packages.push(entry);
            }
            pos = end;
        } else {
            skip_protobuf_field(data, &mut pos, wire_type)?;
        }
    }
    Ok(packages)
}

fn parse_license_entry(data: &[u8]) -> Result<Option<(u32, u64)>, String> {
    let mut pos = 0usize;
    let mut package_id = None;
    let mut time_created = 0u64;
    while pos < data.len() {
        let key = read_varint(data, &mut pos)?;
        let field = key >> 3;
        let wire_type = key & 0x07;
        if field == 1 && wire_type == 0 {
            package_id = Some(read_varint(data, &mut pos)? as u32);
        } else if field == 2 && wire_type == 5 {
            let bytes = data
                .get(pos..pos + 4)
                .ok_or("licensecache time_created truncated".to_string())?;
            pos += 4;
            time_created = u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        } else if field == 2 && wire_type == 0 {
            time_created = read_varint(data, &mut pos)?;
        } else {
            skip_protobuf_field(data, &mut pos, wire_type)?;
        }
    }
    Ok(package_id.map(|id| (id, time_created)))
}

fn read_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *data
            .get(*pos)
            .ok_or("protobuf varint ended unexpectedly".to_string())?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift >= 64 {
            return Err("protobuf varint is too long".to_string());
        }
    }
}

fn skip_protobuf_field(data: &[u8], pos: &mut usize, wire_type: u64) -> Result<(), String> {
    match wire_type {
        0 => {
            let _ = read_varint(data, pos)?;
        }
        1 => {
            *pos = pos
                .checked_add(8)
                .ok_or("protobuf fixed64 offset overflow".to_string())?;
        }
        2 => {
            let len = read_varint(data, pos)? as usize;
            *pos = pos
                .checked_add(len)
                .ok_or("protobuf bytes offset overflow".to_string())?;
        }
        5 => {
            *pos = pos
                .checked_add(4)
                .ok_or("protobuf fixed32 offset overflow".to_string())?;
        }
        other => return Err(format!("Unsupported protobuf wire type: {other}")),
    }
    if *pos > data.len() {
        return Err("protobuf field extends past end of data".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn load_local_app_names(
    steam_path: String,
    app_ids: Vec<u64>,
) -> Result<Vec<LocalAppName>, String> {
    if steam_path.trim().is_empty() || app_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut remaining: BTreeSet<u64> = app_ids.into_iter().filter(|&id| id > 0).collect();
    if remaining.is_empty() {
        return Ok(Vec::new());
    }

    let steam_root = PathBuf::from(&steam_path);
    let mut resolved = BTreeMap::<u64, String>::new();

    // 1. Check installed appmanifest_<appid>.acf files across all library folders
    for library_root in steam_library_roots(&steam_root) {
        let dir = library_root.join("steamapps");
        let candidates: Vec<u64> = remaining.iter().copied().collect();
        for appid in candidates {
            let manifest_path = dir.join(format!("appmanifest_{appid}.acf"));
            if let Ok(content) = fs::read_to_string(&manifest_path) {
                if let Some(name) = vdf_string_value(&content, "name") {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        resolved.insert(appid, trimmed.to_string());
                        remaining.remove(&appid);
                    }
                }
            }
        }
        if remaining.is_empty() {
            break;
        }
    }

    // 2. Fallback to sharded appcache/appinfo/appinfo_*.vdf or legacy appcache/appinfo.vdf
    if !remaining.is_empty() {
        let sharded_dir = steam_root.join("appcache").join("appinfo");
        if sharded_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&sharded_dir) {
                for entry in entries.flatten() {
                    if remaining.is_empty() {
                        break;
                    }
                    let path = entry.path();
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if !name.starts_with("appinfo_") || !name.ends_with(".vdf") {
                        continue;
                    }
                    if let Ok(data) = fs::read(&path) {
                        if let Ok(names) = parse_sharded_appinfo_names(&data, &remaining) {
                            for (appid, resolved_name) in names {
                                resolved.insert(appid, resolved_name);
                                remaining.remove(&appid);
                            }
                        }
                    }
                }
            }
        }
    }

    if !remaining.is_empty() {
        let appinfo_path = steam_root.join("appcache").join("appinfo.vdf");
        if appinfo_path.exists() {
            if let Ok(data) = fs::read(&appinfo_path) {
                if let Ok(names) = parse_appinfo_names(&data, &remaining) {
                    for (appid, name) in names {
                        resolved.insert(appid, name);
                    }
                }
            }
        }
    }

    Ok(resolved
        .into_iter()
        .map(|(appid, name)| LocalAppName { appid, name })
        .collect())
}

pub fn parse_sharded_appinfo_names(
    data: &[u8],
    wanted: &BTreeSet<u64>,
) -> Result<BTreeMap<u64, String>, String> {
    if wanted.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut reader = BinaryReader { data, pos: 0 };
    let magic = reader.read_u32()?;
    if magic != APPINFO_MAGIC_42 {
        return Err("sharded appinfo.vdf has an unsupported magic header".to_string());
    }
    let _universe = reader.read_u32()?;
    let _bucket = reader.read_u32()?;
    let _bucket_count = reader.read_u32()?;
    let dir_start = reader.read_u32()? as usize;
    let dir_size = reader.read_u32()? as usize;
    let str_count = reader.read_u32()? as usize;
    let str_size = reader.read_u32()? as usize;

    let str_start = dir_start
        .checked_add(dir_size)
        .and_then(|v| v.checked_add(4))
        .ok_or("sharded appinfo.vdf directory overflow".to_string())?;
    let data_start = str_start
        .checked_add(str_size)
        .ok_or("sharded appinfo.vdf string table overflow".to_string())?;
    if data_start > data.len() {
        return Err("sharded appinfo.vdf header extends past EOF".to_string());
    }

    let mut string_table: Option<Vec<String>> = None;

    let mut names = BTreeMap::new();
    let dir_end = dir_start + dir_size;
    let mut off = dir_start;
    while off + 80 <= dir_end {
        let mut entry_reader = BinaryReader { data, pos: off + 4 };
        let appid = u64::from(entry_reader.read_u32()?);
        let rel_offset = entry_reader.read_u32()? as usize;
        let entry_size = entry_reader.read_u32()? as usize;
        off += 80;

        if !wanted.contains(&appid) || entry_size <= 20 {
            continue;
        }
        let abs_offset = data_start.saturating_add(rel_offset);
        let abs_end = abs_offset.saturating_add(entry_size);
        if abs_end > data.len() {
            continue;
        }
        let table = match string_table {
            Some(ref table) => table,
            None => {
                let mut parsed = Vec::with_capacity(str_count.min(200_000));
                let mut str_reader = BinaryReader {
                    data: &data[..data_start],
                    pos: str_start,
                };
                while str_reader.pos < data_start && parsed.len() < str_count {
                    parsed.push(str_reader.read_cstring()?);
                }
                string_table.insert(parsed)
            }
        };
        let mut kv_reader = BinaryReader {
            data: &data[..abs_end],
            pos: abs_offset + 20, // skip binary_sha1(20)
        };
        if let Ok(root) = kv_reader.read_appinfo_kv(table) {
            if let Some(name) = extract_appinfo_name(&root) {
                names.insert(appid, name);
            }
        }
        if names.len() == wanted.len() {
            break;
        }
    }

    Ok(names)
}

pub fn parse_appinfo_names(
    data: &[u8],
    wanted: &BTreeSet<u64>,
) -> Result<BTreeMap<u64, String>, String> {
    if wanted.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut reader = BinaryReader { data, pos: 0 };
    let magic = reader.read_u32()?;
    if magic != APPINFO_MAGIC_27 && magic != APPINFO_MAGIC_28 && magic != APPINFO_MAGIC_29 {
        return Err("appinfo.vdf has an unsupported magic header".to_string());
    }
    let _universe = reader.read_u32()?;
    let string_table = if magic == APPINFO_MAGIC_29 {
        let offset = reader.read_u64()? as usize;
        read_appinfo_string_table(data, offset)?
    } else {
        Vec::new()
    };

    let mut names = BTreeMap::new();
    loop {
        let appid = reader.read_u32()?;
        if appid == 0 {
            break;
        }
        let size = reader.read_u32()? as usize;
        let entry_end = reader
            .pos
            .checked_add(size)
            .ok_or("appinfo.vdf entry size overflow".to_string())?;
        if entry_end > data.len() {
            return Err("Unexpected end of appinfo.vdf entry".to_string());
        }

        let appid_u64 = u64::from(appid);
        if !wanted.contains(&appid_u64) {
            reader.pos = entry_end;
            continue;
        }

        // Skip info_state(4), last_updated(4), pics_token(8), sha1(20), change_number(4)
        reader.read_exact(40)?;
        if magic >= APPINFO_MAGIC_28 {
            // Skip binary_sha1(20)
            reader.read_exact(20)?;
        }

        if let Ok(root) = reader.read_appinfo_kv(&string_table) {
            if let Some(name) = extract_appinfo_name(&root) {
                names.insert(appid_u64, name);
            }
        }
        reader.pos = entry_end;
        if names.len() == wanted.len() {
            break;
        }
    }

    Ok(names)
}

fn read_appinfo_string_table(data: &[u8], offset: usize) -> Result<Vec<String>, String> {
    let mut reader = BinaryReader { data, pos: offset };
    let count = reader.read_u32()? as usize;
    let mut table = Vec::with_capacity(count.min(200_000));
    for _ in 0..count {
        table.push(reader.read_cstring()?);
    }
    Ok(table)
}

fn extract_appinfo_name(root: &BTreeMap<String, BinaryKvValue>) -> Option<String> {
    let appinfo = match root.get("appinfo") {
        Some(BinaryKvValue::Object(obj)) => obj,
        _ => root,
    };
    let Some(BinaryKvValue::Object(common)) = appinfo.get("common") else {
        return None;
    };
    match common.get("name") {
        Some(BinaryKvValue::String(name)) if !name.trim().is_empty() => {
            Some(name.trim().to_string())
        }
        _ => None,
    }
}

pub fn parse_packageinfo(data: &[u8]) -> Result<BTreeMap<u32, Vec<u32>>, String> {
    let mut reader = BinaryReader { data, pos: 0 };
    let magic = reader.read_u32()?;
    if magic != PACKAGEINFO_MAGIC_27 && magic != PACKAGEINFO_MAGIC_28 {
        return Err("packageinfo.vdf has an unsupported magic header".to_string());
    }
    let _universe = reader.read_u32()?;

    let mut packages = BTreeMap::new();
    loop {
        let header_package_id = reader.read_u32()?;
        if header_package_id == 0xffff_ffff {
            break;
        }
        let _sha = reader.read_exact(20)?;
        let _change_number = reader.read_u32()?;
        if magic == PACKAGEINFO_MAGIC_28 {
            let _token = reader.read_u64()?;
        }

        let entries = reader.read_kv_entries()?;
        let package_obj = if entries.contains_key("appids") || entries.contains_key("packageid") {
            &entries
        } else if let Some(BinaryKvValue::Object(nested)) = entries
            .get(&header_package_id.to_string())
            .or_else(|| entries.values().next())
        {
            nested
        } else {
            &entries
        };
        let package_id = object_i32(package_obj, "packageid")
            .map(|value| value as u32)
            .unwrap_or(header_package_id);
        let appids = object_appids(package_obj, "appids");
        packages.insert(package_id, appids);
    }

    Ok(packages)
}

fn object_i32(object: &BTreeMap<String, BinaryKvValue>, key: &str) -> Option<i32> {
    match object.get(key) {
        Some(BinaryKvValue::I32(value)) => Some(*value),
        Some(BinaryKvValue::U64(value)) => Some(*value as i32),
        Some(BinaryKvValue::String(value)) => value.parse().ok(),
        _ => None,
    }
}

fn object_appids(object: &BTreeMap<String, BinaryKvValue>, key: &str) -> Vec<u32> {
    let Some(BinaryKvValue::Object(appids)) = object.get(key) else {
        return Vec::new();
    };
    let mut values = appids
        .values()
        .filter_map(|value| match value {
            BinaryKvValue::I32(value) if *value > 0 => Some(*value as u32),
            BinaryKvValue::U64(value) => Some(*value as u32),
            BinaryKvValue::String(value) => value.parse::<u32>().ok(),
            _ => None,
        })
        .collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    values
}

struct BinaryReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl BinaryReader<'_> {
    fn read_u8(&mut self) -> Result<u8, String> {
        let value = *self
            .data
            .get(self.pos)
            .ok_or("Unexpected end of packageinfo.vdf".to_string())?;
        self.pos += 1;
        Ok(value)
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let bytes = self.read_exact(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let bytes = self.read_exact(4)?;
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let bytes = self.read_exact(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_exact(&mut self, len: usize) -> Result<&[u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or("packageinfo.vdf offset overflow".to_string())?;
        let bytes = self
            .data
            .get(self.pos..end)
            .ok_or("Unexpected end of packageinfo.vdf".to_string())?;
        self.pos = end;
        Ok(bytes)
    }

    fn read_cstring(&mut self) -> Result<String, String> {
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != 0 {
            self.pos += 1;
        }
        if self.pos >= self.data.len() {
            return Err("Unterminated packageinfo.vdf string".to_string());
        }
        let value = String::from_utf8_lossy(&self.data[start..self.pos]).to_string();
        self.pos += 1;
        Ok(value)
    }

    fn read_kv_entries(&mut self) -> Result<BTreeMap<String, BinaryKvValue>, String> {
        let mut object = BTreeMap::new();
        loop {
            let value_type = self.read_u8()?;
            if value_type == 8 {
                return Ok(object);
            }
            let key = self.read_cstring()?;
            let value = match value_type {
                0 => BinaryKvValue::Object(self.read_kv_entries()?),
                1 => BinaryKvValue::String(self.read_cstring()?),
                2 => BinaryKvValue::I32(self.read_i32()?),
                7 => BinaryKvValue::U64(self.read_u64()?),
                other => return Err(format!("Unsupported packageinfo.vdf KV type: {other}")),
            };
            object.insert(key, value);
        }
    }

    fn read_appinfo_kv(&mut self, string_table: &[String]) -> Result<BTreeMap<String, BinaryKvValue>, String> {
        let mut object = BTreeMap::new();
        loop {
            let value_type = self.read_u8()?;
            if value_type == 8 {
                return Ok(object);
            }
            let key = if string_table.is_empty() {
                self.read_cstring()?
            } else {
                let idx = self.read_u32()? as usize;
                string_table
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| format!("Invalid appinfo.vdf string table index: {idx}"))?
            };
            let value = match value_type {
                0 => BinaryKvValue::Object(self.read_appinfo_kv(string_table)?),
                1 => BinaryKvValue::String(self.read_cstring()?),
                2 | 3 | 4 | 6 => BinaryKvValue::I32(self.read_i32()?),
                7 | 10 => BinaryKvValue::U64(self.read_u64()?),
                other => return Err(format!("Unsupported appinfo.vdf KV type: {other}")),
            };
            object.insert(key, value);
        }
    }
}

struct SteamRandomStream {
    idum: i32,
    iy: i32,
    iv: [i32; 32],
}

impl SteamRandomStream {
    fn new() -> Self {
        Self {
            idum: 0,
            iy: 0,
            iv: [0; 32],
        }
    }

    fn set_seed(&mut self, seed: i32) {
        self.idum = if seed < 0 { seed } else { -seed };
        self.iy = 0;
        self.iv = [0; 32];
    }

    fn random_number(&mut self) -> i32 {
        const IA: i32 = 16807;
        const IM: i32 = 2_147_483_647;
        const IQ: i32 = 127_773;
        const IR: i32 = 2_836;
        const NTAB: usize = 32;
        const NDIV: i32 = 1 + (IM - 1) / NTAB as i32;

        if self.idum <= 0 || self.iy == 0 {
            self.idum = if -self.idum < 1 { 1 } else { -self.idum };
            for j in (0..=(NTAB + 7)).rev() {
                let k = self.idum / IQ;
                self.idum = IA * (self.idum - k * IQ) - IR * k;
                if self.idum < 0 {
                    self.idum += IM;
                }
                if j < NTAB {
                    self.iv[j] = self.idum;
                }
            }
            self.iy = self.iv[0];
        }

        let k = self.idum / IQ;
        self.idum = IA * (self.idum - k * IQ) - IR * k;
        if self.idum < 0 {
            self.idum += IM;
        }

        let mut j = self.iy / NDIV;
        if !(0..NTAB as i32).contains(&j) {
            j = (j % NTAB as i32) & 0x7fff_ffff;
        }
        self.iy = self.iv[j as usize];
        self.iv[j as usize] = self.idum;
        self.iy
    }

    fn random_int(&mut self, low: i32, high: i32) -> i32 {
        const MAX_RANDOM_RANGE: u32 = 0x7fff_ffff;
        let range = high - low + 1;
        if range <= 1 || MAX_RANDOM_RANGE < (range - 1) as u32 {
            return low;
        }
        let max_acceptable = MAX_RANDOM_RANGE - ((MAX_RANDOM_RANGE + 1) % range as u32);
        loop {
            let value = self.random_number() as u32;
            if value <= max_acceptable {
                return low + (value % range as u32) as i32;
            }
        }
    }

    fn random_char(&mut self) -> u8 {
        self.random_int(32, 126) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    fn parses_licensecache_package_ids_from_encrypted_protobuf() {
        let mut plaintext = Vec::new();
        write_license(&mut plaintext, 42);
        write_license(&mut plaintext, 99);
        plaintext.extend_from_slice(&[0, 0, 0, 0]);
        let encrypted = decrypt_licensecache(12345, &plaintext);

        assert_eq!(parse_licensecache(&encrypted, 12345).unwrap(), vec![42, 99]);
    }

    #[test]
    fn parses_packageinfo_appids() {
        let data = packageinfo_fixture(42, &[10, 20]);
        let packages = parse_packageinfo(&data).unwrap();

        assert_eq!(packages.get(&42).cloned().unwrap(), vec![10, 20]);
    }

    #[test]
    fn parses_wrapped_packageinfo_appids() {
        let mut data = Vec::new();
        data.extend_from_slice(&PACKAGEINFO_MAGIC_28.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&42u32.to_le_bytes());
        data.extend_from_slice(&[0u8; 20]);
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes()); // v28 token
        start_object(&mut data, "42");
        write_i32(&mut data, "packageid", 42);
        start_object(&mut data, "appids");
        write_i32(&mut data, "0", 10);
        write_i32(&mut data, "1", 20);
        end_object(&mut data);
        end_object(&mut data);
        end_object(&mut data);
        data.extend_from_slice(&0xffff_ffffu32.to_le_bytes());

        let packages = parse_packageinfo(&data).unwrap();
        assert_eq!(packages.get(&42).cloned().unwrap(), vec![10, 20]);
    }

    #[test]
    fn loads_local_license_library_from_steam_directory_fixture() {
        let steam_id3 = "12345";
        let steam_path = temp_steam_dir("local-license");
        let config_dir = steam_path.join("userdata").join(steam_id3).join("config");
        let appcache_dir = steam_path.join("appcache");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&appcache_dir).unwrap();

        let mut license_plaintext = Vec::new();
        write_license(&mut license_plaintext, 42);
        license_plaintext.extend_from_slice(&[0, 0, 0, 0]);
        let encrypted_license = decrypt_licensecache(12345, &license_plaintext);
        fs::write(config_dir.join("licensecache"), encrypted_license).unwrap();
        fs::write(
            appcache_dir.join("packageinfo.vdf"),
            packageinfo_fixture(42, &[10, 20]),
        )
        .unwrap();

        let apps = load_local_license_library(
            steam_path.to_string_lossy().to_string(),
            steam_id3.to_string(),
        )
        .unwrap();

        assert_eq!(
            apps,
            vec![
                LocalLicenseApp {
                    appid: 10,
                    package_id: 42,
                    time_created: 1_700_000_000,
                },
                LocalLicenseApp {
                    appid: 20,
                    package_id: 42,
                    time_created: 1_700_000_000,
                },
            ]
        );

        fs::remove_dir_all(steam_path).unwrap();
    }

    #[test]
    fn loads_manifest_sizes_without_walking_game_or_workshop_files() {
        let steam_path = temp_steam_dir("storage-inventory");
        let steamapps = steam_path.join("steamapps");
        fs::create_dir_all(steamapps.join("common").join("Demo Game")).unwrap();
        fs::create_dir_all(steamapps.join("workshop").join("content").join("42")).unwrap();
        fs::write(
            steamapps.join("appmanifest_42.acf"),
            "\"AppState\"\n{\n\"appid\" \"42\"\n\"installdir\" \"Demo Game\"\n\"SizeOnDisk\" \"101\"\n}",
        )
        .unwrap();
        fs::write(
            steamapps.join("workshop").join("appworkshop_42.acf"),
            "\"AppWorkshop\"\n{\n\"appid\" \"42\"\n\"SizeOnDisk\" \"17\"\n}",
        )
        .unwrap();
        fs::write(
            steamapps.join("common").join("Demo Game").join("game.bin"),
            vec![0_u8; 11],
        )
        .unwrap();
        fs::write(
            steamapps
                .join("workshop")
                .join("content")
                .join("42")
                .join("mod.bin"),
            vec![0_u8; 7],
        )
        .unwrap();

        let inventory = build_storage_inventory(&steam_path.to_string_lossy()).unwrap();
        assert_eq!(inventory.installs.len(), 1);
        assert_eq!(inventory.installs[0].appid, 42);
        assert_eq!(inventory.installs[0].game_bytes, 101);
        assert_eq!(inventory.installs[0].workshop_bytes, 17);
        assert_eq!(inventory.installs[0].total_bytes, 118);
        assert!(!inventory.installs[0].scan_truncated);
        fs::remove_dir_all(steam_path).unwrap();
    }

    #[test]
    fn falls_back_to_directory_sizes_when_manifests_lack_totals() {
        let steam_path = temp_steam_dir("storage-inventory-fallback");
        let steamapps = steam_path.join("steamapps");
        let game_path = steamapps.join("common").join("Demo Game");
        fs::create_dir_all(&game_path).unwrap();
        fs::write(
            steamapps.join("appmanifest_42.acf"),
            "\"AppState\"\n{\n\"appid\" \"42\"\n\"installdir\" \"Demo Game\"\n}",
        )
        .unwrap();
        fs::write(game_path.join("game.bin"), vec![0_u8; 11]).unwrap();

        let inventory = build_storage_inventory(&steam_path.to_string_lossy()).unwrap();
        assert_eq!(inventory.installs[0].game_bytes, 11);
        assert_eq!(inventory.installs[0].total_bytes, 11);
        fs::remove_dir_all(steam_path).unwrap();
    }

    #[test]
    fn scans_deep_directories_without_recursive_calls() {
        let root = temp_steam_dir("deep-storage");
        let mut current = root.clone();
        for _ in 0..256 {
            current = current.join("d");
            fs::create_dir_all(&current).unwrap();
        }
        fs::write(current.join("payload.bin"), vec![0_u8; 23]).unwrap();

        assert_eq!(
            directory_size(&root),
            DirectorySize {
                bytes: 23,
                truncated: false
            }
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_directory_symlinks() {
        use std::os::unix::fs::symlink;

        let root = temp_steam_dir("storage-symlink");
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data").join("payload.bin"), vec![0_u8; 19]).unwrap();
        symlink(&root, root.join("data").join("loop")).unwrap();

        assert_eq!(
            directory_size(&root),
            DirectorySize {
                bytes: 19,
                truncated: false
            }
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finds_installed_appids_across_configured_steam_libraries() {
        let steam_path = temp_steam_dir("installed-library");
        let primary_steamapps = steam_path.join("steamapps");
        let secondary_library = steam_path.join("library-two");
        let secondary_steamapps = secondary_library.join("steamapps");
        fs::create_dir_all(&primary_steamapps).unwrap();
        fs::create_dir_all(&secondary_steamapps).unwrap();

        fs::write(primary_steamapps.join("appmanifest_10.acf"), "manifest").unwrap();
        fs::write(primary_steamapps.join("appmanifest_10.acf.tmp"), "ignored").unwrap();
        fs::write(secondary_steamapps.join("appmanifest_20.acf"), "manifest").unwrap();
        fs::write(primary_steamapps.join("not-a-manifest.acf"), "ignored").unwrap();

        let encoded_library_path = secondary_library.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            primary_steamapps.join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n  \"0\" {{\n    \"path\" \"{encoded_library_path}\"\n  }}\n}}\n"
            ),
        )
        .unwrap();

        let installed = load_installed_library(steam_path.to_string_lossy().into_owned()).unwrap();

        assert_eq!(installed, vec![10, 20]);
        fs::remove_dir_all(steam_path).unwrap();
    }

    #[test]
    fn parses_escaped_vdf_paths() {
        let values = parse_vdf_path_values("  \"path\" \"C:\\\\Games\\\\Steam\"");

        assert_eq!(values, vec!["C:\\Games\\Steam"]);
    }

    #[test]
    fn rejects_a_directory_without_steamapps() {
        let steam_path = temp_steam_dir("not-steam");
        fs::create_dir_all(&steam_path).unwrap();

        assert!(load_installed_library(steam_path.to_string_lossy().into_owned()).is_err());
        fs::remove_dir_all(steam_path).unwrap();
    }

    fn write_license(data: &mut Vec<u8>, package_id: u32) {
        let mut license = Vec::new();
        write_varint_field(&mut license, 1, package_id as u64);
        license.push((2 << 3) | 5);
        license.extend_from_slice(&1_700_000_000u32.to_le_bytes());
        data.push((2 << 3) | 2);
        write_varint(data, license.len() as u64);
        data.extend_from_slice(&license);
    }

    fn write_varint_field(data: &mut Vec<u8>, field: u8, value: u64) {
        data.push(field << 3);
        write_varint(data, value);
    }

    fn write_varint(data: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            data.push((value as u8) | 0x80);
            value >>= 7;
        }
        data.push(value as u8);
    }

    fn packageinfo_fixture(package_id: u32, appids: &[u32]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&PACKAGEINFO_MAGIC_27.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&package_id.to_le_bytes());
        data.extend_from_slice(&[0u8; 20]);
        data.extend_from_slice(&1u32.to_le_bytes());
        write_i32(&mut data, "packageid", package_id as i32);
        write_i32(&mut data, "billingtype", 1);
        start_object(&mut data, "appids");
        for (index, appid) in appids.iter().enumerate() {
            write_i32(&mut data, &index.to_string(), *appid as i32);
        }
        end_object(&mut data);
        end_object(&mut data);
        data.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
        data
    }

    fn start_object(data: &mut Vec<u8>, name: &str) {
        data.push(0);
        data.extend_from_slice(name.as_bytes());
        data.push(0);
    }

    fn end_object(data: &mut Vec<u8>) {
        data.push(8);
    }

    fn write_i32(data: &mut Vec<u8>, key: &str, value: i32) {
        data.push(2);
        data.extend_from_slice(key.as_bytes());
        data.push(0);
        data.extend_from_slice(&value.to_le_bytes());
    }

    fn temp_steam_dir(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "repressurizer-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn loads_local_app_names_from_manifests_and_appinfo_v29() {
        let steam_path = temp_steam_dir("local-app-names");
        let steamapps = steam_path.join("steamapps");
        let appcache = steam_path.join("appcache");
        fs::create_dir_all(&steamapps).unwrap();
        fs::create_dir_all(&appcache).unwrap();

        fs::write(
            steamapps.join("appmanifest_42.acf"),
            "\"AppState\"\n{\n  \"appid\" \"42\"\n  \"name\" \"Installed From Manifest\"\n}\n",
        )
        .unwrap();

        // Build an appinfo.vdf v29 fixture with string table for appid 1368430
        let mut entry_kv = Vec::new();
        entry_kv.push(0); // Object: common (string table index 0)
        entry_kv.extend_from_slice(&0u32.to_le_bytes());
        entry_kv.push(1); // String: name (string table index 1)
        entry_kv.extend_from_slice(&1u32.to_le_bytes());
        entry_kv.extend_from_slice(b"From AppInfo Cache\0");
        entry_kv.push(8); // end common
        entry_kv.push(8); // end root

        let mut appinfo = Vec::new();
        appinfo.extend_from_slice(&APPINFO_MAGIC_29.to_le_bytes());
        appinfo.extend_from_slice(&1u32.to_le_bytes()); // universe
        let header_offset_pos = appinfo.len();
        appinfo.extend_from_slice(&0u64.to_le_bytes()); // placeholder string_table_offset

        let entry_size = (40 + 20 + entry_kv.len()) as u32;
        appinfo.extend_from_slice(&1368430u32.to_le_bytes());
        appinfo.extend_from_slice(&entry_size.to_le_bytes());
        appinfo.extend_from_slice(&[0u8; 40]); // info_state..change_number
        appinfo.extend_from_slice(&[0u8; 20]); // binary_sha1
        appinfo.extend_from_slice(&entry_kv);
        appinfo.extend_from_slice(&0u32.to_le_bytes()); // end of entries

        let string_table_offset = appinfo.len() as u64;
        appinfo[header_offset_pos..header_offset_pos + 8]
            .copy_from_slice(&string_table_offset.to_le_bytes());
        appinfo.extend_from_slice(&2u32.to_le_bytes()); // 2 strings
        appinfo.extend_from_slice(b"common\0name\0");

        fs::write(appcache.join("appinfo.vdf"), &appinfo).unwrap();

        let resolved = load_local_app_names(
            steam_path.to_string_lossy().to_string(),
            vec![42, 1368430, 999999],
        )
        .unwrap();

        assert_eq!(
            resolved,
            vec![
                LocalAppName {
                    appid: 42,
                    name: "Installed From Manifest".to_string(),
                },
                LocalAppName {
                    appid: 1368430,
                    name: "From AppInfo Cache".to_string(),
                },
            ]
        );

        fs::remove_dir_all(steam_path).unwrap();
    }

    #[test]
    fn loads_local_app_names_from_sharded_appinfo_v42() {
        let steam_path = temp_steam_dir("sharded-appinfo");
        let sharded_dir = steam_path.join("appcache").join("appinfo");
        fs::create_dir_all(&sharded_dir).unwrap();

        let appid = 1368430u32;
        let bucket = 0xdau8;
        let strings = b"appinfo\0common\0name\0";

        let mut entry = Vec::new();
        entry.extend_from_slice(&[0u8; 20]); // binary_sha1
        entry.push(0); // Object: appinfo (0)
        entry.extend_from_slice(&0u32.to_le_bytes());
        entry.push(0); // Object: common (1)
        entry.extend_from_slice(&1u32.to_le_bytes());
        entry.push(1); // String: name (2)
        entry.extend_from_slice(&2u32.to_le_bytes());
        entry.extend_from_slice(b"Streets Of Kamurocho\0");
        entry.push(8);
        entry.push(8);
        entry.push(8);

        let dir_start = 40u32;
        let dir_size = 80u32;
        let str_count = 3u32;
        let str_size = strings.len() as u32;
        let data_size = entry.len() as u32;

        let mut buf = Vec::new();
        buf.extend_from_slice(&APPINFO_MAGIC_42.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&u32::from(bucket).to_le_bytes());
        buf.extend_from_slice(&256u32.to_le_bytes());
        buf.extend_from_slice(&dir_start.to_le_bytes());
        buf.extend_from_slice(&dir_size.to_le_bytes());
        buf.extend_from_slice(&str_count.to_le_bytes());
        buf.extend_from_slice(&str_size.to_le_bytes());
        buf.extend_from_slice(&data_size.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // pad to 40 bytes

        // 80-byte directory entry
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&appid.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // rel_offset
        buf.extend_from_slice(&data_size.to_le_bytes());
        buf.extend_from_slice(&[0u8; 64]);

        buf.extend_from_slice(&0u32.to_le_bytes()); // 4-byte gap before string table
        buf.extend_from_slice(strings);
        buf.extend_from_slice(&entry);

        fs::write(sharded_dir.join(format!("appinfo_{bucket:02x}.vdf")), &buf).unwrap();

        let resolved = load_local_app_names(
            steam_path.to_string_lossy().to_string(),
            vec![u64::from(appid)],
        )
        .unwrap();

        assert_eq!(
            resolved,
            vec![LocalAppName {
                appid: u64::from(appid),
                name: "Streets Of Kamurocho".to_string(),
            }]
        );

        fs::remove_dir_all(steam_path).unwrap();
    }
}
