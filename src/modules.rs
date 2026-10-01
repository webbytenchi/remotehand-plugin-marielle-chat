use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use zip::ZipArchive;

pub const MODULE_API_VERSION: u32 = 1;
pub const HOST_VERSION: &str = "0.2.0";
pub const MAX_MODULE_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_MODULE_HOOK_TEXT_CHARS: usize = 400_000;
pub const MAX_TOOL_ITERATIONS: usize = 8;

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXTRACTED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PACKAGE_ENTRIES: usize = 256;
const MODULE_CALL_TIMEOUT_SECS: u64 = 15;

pub const KNOWN_PERMISSIONS: &[&str] = &[
    "messages.inspect",
    "messages.transform",
    "responses.intercept",
    "provider.continue",
    "jobs.execute",
    "memory.read",
    "memory.write",
    "network.fetch",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleRuntime {
    pub kind: String,
    pub entrypoints: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub min_marielle_version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub runtime: ModuleRuntime,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub min_marielle_version: String,
    pub description: String,
    pub permissions: Vec<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct InstalledModule {
    pub manifest: ModuleManifest,
    pub directory: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleHello {
    #[serde(rename = "type")]
    message_type: String,
    module_id: String,
    api_version: u32,
    module_version: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModuleHostEnvironment {
    platform: String,
    os: String,
    architecture: String,
    shell: String,
    working_directory: String,
    home_directory: String,
    temp_directory: String,
    path_separator: String,
    hostname: String,
    detected_cli_tools: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModuleHostReady<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    module_id: &'a str,
    api_version: u32,
    granted_permissions: &'a [String],
    environment: &'a ModuleHostEnvironment,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModuleHostRequest<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    request_id: u64,
    method: &'a str,
    params: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleResponse {
    #[serde(rename = "type")]
    message_type: String,
    request_id: u64,
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: String,
}

fn valid_module_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')
        })
}

fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_')
        })
}

fn parse_release_version(value: &str) -> Option<(u64, u64, u64)> {
    let core = value.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn valid_relative_path(value: &str) -> bool {
    if value.is_empty() || value.len() > 512 {
        return false;
    }
    let path = Path::new(value);
    if path.is_absolute() {
        return false;
    }
    path.components().all(|component| {
        matches!(component, Component::Normal(_))
    })
}

pub fn validate_manifest(manifest: &ModuleManifest) -> Result<(), String> {
    if !valid_module_id(&manifest.id) {
        return Err("module id is invalid".to_string());
    }
    if manifest.name.trim().is_empty() || manifest.name.chars().count() > 120 {
        return Err("module name is invalid".to_string());
    }
    if !valid_version(&manifest.version) {
        return Err("module version is invalid".to_string());
    }
    if manifest.api_version != MODULE_API_VERSION {
        return Err(format!(
            "module API mismatch: module requires {}, Marielle supports {}",
            manifest.api_version, MODULE_API_VERSION
        ));
    }
    let minimum = parse_release_version(&manifest.min_marielle_version)
        .ok_or_else(|| "module minimum Marielle version is invalid".to_string())?;
    let host = parse_release_version(HOST_VERSION)
        .ok_or_else(|| "Marielle host version is invalid".to_string())?;
    if host < minimum {
        return Err(format!(
            "module requires Marielle {} or newer",
            manifest.min_marielle_version
        ));
    }
    if manifest.description.chars().count() > 2000 {
        return Err("module description is too long".to_string());
    }
    if manifest.runtime.kind != "executable" {
        return Err("only executable Marielle modules are supported".to_string());
    }
    if manifest.runtime.entrypoints.is_empty() {
        return Err("module runtime has no entrypoints".to_string());
    }
    for entrypoint in manifest.runtime.entrypoints.values() {
        if !valid_relative_path(entrypoint) {
            return Err("module runtime entrypoint is invalid".to_string());
        }
    }

    let mut unique = HashSet::new();
    for permission in &manifest.permissions {
        if !KNOWN_PERMISSIONS.iter().any(|known| known == permission) {
            return Err(format!("unknown Marielle module permission: {permission}"));
        }
        if !unique.insert(permission) {
            return Err(format!("duplicate Marielle module permission: {permission}"));
        }
    }
    Ok(())
}

pub fn modules_root() -> Result<PathBuf, String> {
    if let Ok(override_path) = env::var("MARIELLE_MODULES_DIR") {
        let path = PathBuf::from(override_path);
        if path.as_os_str().is_empty() {
            return Err("MARIELLE_MODULES_DIR is empty".to_string());
        }
        return Ok(path);
    }

    let exe = env::current_exe().map_err(|error| format!("cannot locate Marielle runtime: {error}"))?;
    let platform_dir = exe
        .parent()
        .ok_or_else(|| "cannot locate Marielle runtime directory".to_string())?;
    let bin_dir = platform_dir
        .parent()
        .ok_or_else(|| "cannot locate Marielle plugin bin directory".to_string())?;
    let plugin_dir = bin_dir
        .parent()
        .ok_or_else(|| "cannot locate Marielle plugin directory".to_string())?;
    let plugins_dir = plugin_dir
        .parent()
        .ok_or_else(|| "cannot locate RemoteHand plugins directory".to_string())?;
    let data_dir = plugins_dir
        .parent()
        .ok_or_else(|| "cannot locate RemoteHand data directory".to_string())?;
    Ok(data_dir.join("marielle-chat").join("modules"))
}

fn read_manifest(path: &Path) -> Result<ModuleManifest, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect module manifest: {error}"))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err("module manifest must be a regular file".to_string());
    }
    if metadata.len() == 0 || metadata.len() > MAX_MANIFEST_BYTES {
        return Err("module manifest size is invalid".to_string());
    }
    let raw = fs::read_to_string(path)
        .map_err(|error| format!("cannot read module manifest: {error}"))?;
    let manifest: ModuleManifest =
        serde_json::from_str(&raw).map_err(|error| format!("module manifest is invalid: {error}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

pub fn load_module(id: &str) -> Result<InstalledModule, String> {
    if !valid_module_id(id) {
        return Err("module id is invalid".to_string());
    }
    let directory = modules_root()?.join(id);
    let manifest = read_manifest(&directory.join("module.json"))?;
    if manifest.id != id {
        return Err("module directory and manifest id do not match".to_string());
    }
    Ok(InstalledModule { manifest, directory })
}

pub fn list_modules(enabled_ids: &HashSet<String>) -> Result<Vec<ModuleInfo>, String> {
    let root = modules_root()?;
    fs::create_dir_all(&root)
        .map_err(|error| format!("cannot create Marielle modules directory: {error}"))?;
    let mut result = Vec::new();
    for entry in fs::read_dir(&root)
        .map_err(|error| format!("cannot read Marielle modules directory: {error}"))?
    {
        let entry = entry.map_err(|error| format!("cannot read Marielle module entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect Marielle module entry: {error}"))?;
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if !valid_module_id(&id) {
            continue;
        }
        let Ok(module) = load_module(&id) else {
            continue;
        };
        result.push(ModuleInfo {
            id: module.manifest.id.clone(),
            name: module.manifest.name.clone(),
            version: module.manifest.version.clone(),
            api_version: module.manifest.api_version,
            min_marielle_version: module.manifest.min_marielle_version.clone(),
            description: module.manifest.description.clone(),
            permissions: module.manifest.permissions.clone(),
            enabled: enabled_ids.contains(&module.manifest.id),
        });
    }
    result.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    Ok(result)
}

fn package_manifest(archive: &mut ZipArchive<File>) -> Result<ModuleManifest, String> {
    let mut found = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("cannot inspect module package: {error}"))?;
        let Some(path) = entry.enclosed_name() else {
            return Err("module package contains an unsafe path".to_string());
        };
        if path == Path::new("module.json") {
            if found.is_some() {
                return Err("module package contains duplicate module.json".to_string());
            }
            found = Some(index);
        }
    }
    let index = found.ok_or_else(|| "module package is missing module.json".to_string())?;
    let mut entry = archive
        .by_index(index)
        .map_err(|error| format!("cannot read module manifest: {error}"))?;
    if entry.size() == 0 || entry.size() > MAX_MANIFEST_BYTES {
        return Err("module manifest size is invalid".to_string());
    }
    let mut raw = String::new();
    entry
        .read_to_string(&mut raw)
        .map_err(|error| format!("cannot read module manifest: {error}"))?;
    let manifest: ModuleManifest =
        serde_json::from_str(&raw).map_err(|error| format!("module manifest is invalid: {error}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

pub fn install_package(package_path: &Path) -> Result<ModuleManifest, String> {
    let metadata = fs::symlink_metadata(package_path)
        .map_err(|error| format!("cannot inspect module package: {error}"))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err("module package must be a regular ZIP file".to_string());
    }
    if metadata.len() == 0 || metadata.len() > MAX_PACKAGE_BYTES {
        return Err("module package size is invalid".to_string());
    }

    let file = File::open(package_path)
        .map_err(|error| format!("cannot open module package: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("module package is not a valid ZIP: {error}"))?;
    if archive.len() == 0 || archive.len() > MAX_PACKAGE_ENTRIES {
        return Err("module package entry count is invalid".to_string());
    }

    let manifest = package_manifest(&mut archive)?;
    let root = modules_root()?;
    fs::create_dir_all(&root)
        .map_err(|error| format!("cannot create Marielle modules directory: {error}"))?;
    let destination = root.join(&manifest.id);
    if destination.exists() {
        return Err(format!(
            "module {} is already installed; uninstall it before installing another copy",
            manifest.id
        ));
    }

    let temporary = root.join(format!(".install-{}-{}", manifest.id, std::process::id()));
    if temporary.exists() {
        fs::remove_dir_all(&temporary)
            .map_err(|error| format!("cannot clear stale module install directory: {error}"))?;
    }
    fs::create_dir(&temporary)
        .map_err(|error| format!("cannot create module install directory: {error}"))?;

    let extracted = (|| -> Result<(), String> {
        let mut total = 0u64;
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|error| format!("cannot read module package entry: {error}"))?;
            let path = entry
                .enclosed_name()
                .ok_or_else(|| "module package contains an unsafe path".to_string())?
                .to_path_buf();

            if let Some(mode) = entry.unix_mode() {
                if mode & 0o170000 == 0o120000 {
                    return Err("module package may not contain symbolic links".to_string());
                }
            }

            total = total
                .checked_add(entry.size())
                .ok_or_else(|| "module package extracted size overflowed".to_string())?;
            if total > MAX_EXTRACTED_BYTES {
                return Err("module package is too large when extracted".to_string());
            }

            let output = temporary.join(&path);
            if entry.is_dir() {
                fs::create_dir_all(&output)
                    .map_err(|error| format!("cannot create module directory: {error}"))?;
                continue;
            }
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create module directory: {error}"))?;
            }
            let mut target = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
                .map_err(|error| format!("cannot create module file: {error}"))?;
            std::io::copy(&mut entry, &mut target)
                .map_err(|error| format!("cannot extract module file: {error}"))?;
        }

        let installed_manifest = read_manifest(&temporary.join("module.json"))?;
        if installed_manifest.id != manifest.id || installed_manifest.version != manifest.version {
            return Err("extracted module manifest does not match package manifest".to_string());
        }
        let entrypoint = entrypoint_path(&InstalledModule {
            manifest: installed_manifest,
            directory: temporary.clone(),
        })?;
        let entry_metadata = fs::symlink_metadata(&entrypoint)
            .map_err(|error| format!("cannot inspect module runtime entrypoint: {error}"))?;
        if !entry_metadata.file_type().is_file() || entry_metadata.file_type().is_symlink() {
            return Err("module runtime entrypoint must be a regular file".to_string());
        }
        Ok(())
    })();

    if let Err(error) = extracted {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }

    fs::rename(&temporary, &destination)
        .map_err(|error| format!("cannot finalize module installation: {error}"))?;
    Ok(manifest)
}

pub fn uninstall_module(id: &str) -> Result<(), String> {
    if !valid_module_id(id) {
        return Err("module id is invalid".to_string());
    }
    let root = modules_root()?;
    let directory = root.join(id);
    if !directory.exists() {
        return Err("module is not installed".to_string());
    }
    let module = load_module(id)?;
    if module.directory != directory {
        return Err("module path validation failed".to_string());
    }
    fs::remove_dir_all(&directory)
        .map_err(|error| format!("cannot uninstall module: {error}"))
}

pub fn has_permission(module: &InstalledModule, permission: &str) -> bool {
    module
        .manifest
        .permissions
        .iter()
        .any(|candidate| candidate == permission)
}

fn platform_key() -> Result<&'static str, String> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => Ok("windows-x86_64"),
        ("linux", "x86_64") => Ok("linux-x86_64"),
        ("linux", "aarch64") => Ok("linux-aarch64"),
        _ => Err(format!(
            "Marielle modules are not supported on {}-{}",
            env::consts::OS,
            env::consts::ARCH
        )),
    }
}

fn command_on_path(name: &str) -> Option<String> {
    let path = env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            .split(';')
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };

    for directory in env::split_paths(&path) {
        if cfg!(windows) {
            let candidate_path = Path::new(name);
            if candidate_path.extension().is_some() {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    return candidate
                        .file_name()
                        .map(|value| value.to_string_lossy().to_string());
                }
            } else {
                for extension in &extensions {
                    let candidate = directory.join(format!("{name}{extension}"));
                    if candidate.is_file() {
                        return candidate
                            .file_name()
                            .map(|value| value.to_string_lossy().to_string());
                    }
                }
            }
        } else {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn detect_cli_tools() -> Vec<String> {
    const CANDIDATES: &[&str] = &[
        "7z", "cargo", "clang", "cmake", "curl", "docker", "dotnet", "ffmpeg",
        "ffprobe", "gcc", "git", "go", "java", "javac", "kubectl", "make", "node",
        "npm", "npx", "perl", "php", "podman", "powershell", "pwsh", "py", "python",
        "ruby", "rustc", "scp", "sftp", "ssh", "sqlite3", "tar", "terraform", "wget",
        "winget",
    ];
    let mut tools = Vec::new();
    let mut seen = HashSet::new();
    for candidate in CANDIDATES {
        if let Some(found) = command_on_path(candidate) {
            let key = found.to_ascii_lowercase();
            if seen.insert(key) {
                tools.push(found);
            }
        }
    }
    tools.sort_by_key(|value| value.to_ascii_lowercase());
    tools.truncate(64);
    tools
}

fn host_environment() -> ModuleHostEnvironment {
    let home_directory = if cfg!(windows) {
        env::var("USERPROFILE").unwrap_or_default()
    } else {
        env::var("HOME").unwrap_or_default()
    };
    let hostname = if cfg!(windows) {
        env::var("COMPUTERNAME").unwrap_or_default()
    } else {
        env::var("HOSTNAME").unwrap_or_default()
    };
    ModuleHostEnvironment {
        platform: env::consts::OS.to_string(),
        os: match env::consts::OS {
            "windows" => "Windows".to_string(),
            "linux" => "Linux".to_string(),
            other => other.to_string(),
        },
        architecture: env::consts::ARCH.to_string(),
        shell: if cfg!(windows) {
            "powershell.exe".to_string()
        } else {
            "/bin/sh".to_string()
        },
        working_directory: env::current_dir()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default(),
        home_directory,
        temp_directory: env::temp_dir().to_string_lossy().to_string(),
        path_separator: std::path::MAIN_SEPARATOR.to_string(),
        hostname,
        detected_cli_tools: detect_cli_tools(),
    }
}

fn entrypoint_path(module: &InstalledModule) -> Result<PathBuf, String> {
    let key = platform_key()?;
    let relative = module
        .manifest
        .runtime
        .entrypoints
        .get(key)
        .ok_or_else(|| format!("module has no {key} runtime entrypoint"))?;
    if !valid_relative_path(relative) {
        return Err("module runtime entrypoint is invalid".to_string());
    }
    let path = module.directory.join(relative);
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| format!("cannot inspect module runtime entrypoint: {error}"))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err("module runtime entrypoint must be a regular file".to_string());
    }
    Ok(path)
}

fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), String> {
    let payload = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    if payload.is_empty() || payload.len() > MAX_MODULE_FRAME_BYTES {
        return Err("module IPC frame exceeds limit".to_string());
    }
    writer
        .write_all(&(payload.len() as u32).to_le_bytes())
        .map_err(|error| error.to_string())?;
    writer.write_all(&payload).map_err(|error| error.to_string())?;
    writer.flush().map_err(|error| error.to_string())
}

fn read_frame<R: Read>(reader: &mut R) -> Result<Vec<u8>, String> {
    let mut length = [0u8; 4];
    reader
        .read_exact(&mut length)
        .map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => "module closed IPC stream unexpectedly".to_string(),
            _ => error.to_string(),
        })?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_MODULE_FRAME_BYTES {
        return Err(format!("invalid module IPC frame length: {length}"));
    }
    let mut payload = vec![0u8; length];
    reader
        .read_exact(&mut payload)
        .map_err(|error| error.to_string())?;
    Ok(payload)
}

pub fn call_module(
    module: &InstalledModule,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    if method.is_empty() || method.len() > 96 {
        return Err("module hook method is invalid".to_string());
    }
    let entrypoint = entrypoint_path(module)?;
    let mut child = Command::new(entrypoint)
        .current_dir(&module.directory)
        .env_clear()
        .env("MARIELLE_MODULE_ID", &module.manifest.id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot start module {}: {error}", module.manifest.id))?;

    let mut child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| "module IPC stdin is unavailable".to_string())?;
    let mut child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| "module IPC stdout is unavailable".to_string())?;
    let module_id = module.manifest.id.clone();
    let module_version = module.manifest.version.clone();
    let permissions = module.manifest.permissions.clone();
    let environment = host_environment();
    let method_owned = method.to_string();

    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = (|| -> Result<Value, String> {
            let hello_payload = read_frame(&mut child_stdout)?;
            let hello: ModuleHello = serde_json::from_slice(&hello_payload)
                .map_err(|error| format!("invalid module.hello: {error}"))?;
            if hello.message_type != "module.hello"
                || hello.module_id != module_id
                || hello.api_version != MODULE_API_VERSION
                || hello.module_version != module_version
            {
                return Err("module startup contract was rejected".to_string());
            }

            write_frame(
                &mut child_stdin,
                &ModuleHostReady {
                    message_type: "host.ready",
                    module_id: &module_id,
                    api_version: MODULE_API_VERSION,
                    granted_permissions: &permissions,
                    environment: &environment,
                },
            )?;
            write_frame(
                &mut child_stdin,
                &ModuleHostRequest {
                    message_type: "host.request",
                    request_id: 1,
                    method: &method_owned,
                    params,
                },
            )?;

            let response_payload = read_frame(&mut child_stdout)?;
            let response: ModuleResponse = serde_json::from_slice(&response_payload)
                .map_err(|error| format!("invalid module.response: {error}"))?;
            if response.message_type != "module.response" || response.request_id != 1 {
                return Err("module response contract was rejected".to_string());
            }
            if response.ok {
                Ok(response.result)
            } else if response.error.trim().is_empty() {
                Err("module hook failed".to_string())
            } else {
                Err(response.error)
            }
        })();
        let _ = sender.send(result);
    });

    let result = receiver.recv_timeout(Duration::from_secs(MODULE_CALL_TIMEOUT_SECS));
    match result {
        Ok(result) => {
            let _ = child.kill();
            let _ = child.wait();
            result
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(format!(
                "module {} exceeded the {} second hook timeout",
                module.manifest.id, MODULE_CALL_TIMEOUT_SECS
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = child.kill();
            let _ = child.wait();
            Err("module IPC worker terminated unexpectedly".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> ModuleManifest {
        ModuleManifest {
            id: "chat2hand".to_string(),
            name: "Chat2Hand".to_string(),
            version: "0.1.0".to_string(),
            api_version: MODULE_API_VERSION,
            min_marielle_version: "0.2.0".to_string(),
            description: "test".to_string(),
            permissions: vec![
                "messages.inspect".to_string(),
                "messages.transform".to_string(),
            ],
            runtime: ModuleRuntime {
                kind: "executable".to_string(),
                entrypoints: HashMap::from([(
                    "windows-x86_64".to_string(),
                    "bin/windows-x86_64/chat2hand.exe".to_string(),
                )]),
            },
        }
    }

    #[test]
    fn accepts_valid_manifest() {
        assert!(validate_manifest(&manifest()).is_ok());
    }

    #[test]
    fn rejects_unknown_permission() {
        let mut value = manifest();
        value.permissions.push("vault.keys.read".to_string());
        assert!(validate_manifest(&value).is_err());
    }

    #[test]
    fn rejects_duplicate_permissions() {
        let mut value = manifest();
        value.permissions.push("messages.inspect".to_string());
        assert!(validate_manifest(&value).is_err());
    }

    #[test]
    fn rejects_unsafe_entrypoint() {
        let mut value = manifest();
        value.runtime.entrypoints.insert(
            "windows-x86_64".to_string(),
            "../../evil.exe".to_string(),
        );
        assert!(validate_manifest(&value).is_err());
    }

    #[test]
    fn rejects_api_mismatch() {
        let mut value = manifest();
        value.api_version = MODULE_API_VERSION + 1;
        assert!(validate_manifest(&value).is_err());
    }

    #[test]
    fn rejects_future_marielle_requirement() {
        let mut value = manifest();
        value.min_marielle_version = "9.0.0".to_string();
        assert!(validate_manifest(&value).is_err());
    }

    #[test]
    fn host_environment_reports_safe_runtime_context() {
        let environment = host_environment();
        assert_eq!(environment.platform, env::consts::OS);
        assert_eq!(environment.architecture, env::consts::ARCH);
        assert!(!environment.shell.is_empty());
        assert!(!environment.temp_directory.is_empty());
        assert!(!environment.path_separator.is_empty());
        assert!(environment.detected_cli_tools.len() <= 64);
    }

    #[test]
    fn detected_cli_tools_are_sorted_and_unique() {
        let tools = detect_cli_tools();
        let mut sorted = tools.clone();
        sorted.sort_by_key(|value| value.to_ascii_lowercase());
        assert_eq!(tools, sorted);
        let unique: HashSet<_> = tools.iter().map(|value| value.to_ascii_lowercase()).collect();
        assert_eq!(unique.len(), tools.len());
    }
}
