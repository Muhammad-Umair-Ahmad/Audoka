pub mod projects;

use audoka_als::{discover_als_files, parse_als_files_parallel};
use audoka_core::{
    host_cpu_arch, AudokaLock, InstalledPlugin, PluginFormat, PortabilityClass, LOCKFILE_VERSION,
};
use audoka_daw::{copy_tree_safe, is_ableton_running, AbletonAdapter, DawAdapter};
use audoka_scanner::scan_default_plugins_with_options;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("Ableton Live is currently running; close Ableton before running snapshot or restore")]
    AbletonRunning,
    #[error("required binary `{0}` was not found in PATH")]
    MissingBinary(&'static str),
    #[error("restic command failed: {0}")]
    ResticFailed(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("lockfile error: {0}")]
    Core(#[from] audoka_core::CoreError),
    #[error("DAW adapter error: {0}")]
    Daw(#[from] audoka_daw::DawError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupConfig {
    /// Restic repository URI (e.g. `/Volumes/SSD/audoka-repo` or `rclone:gdrive:audoka-vault`).
    pub repository: String,
    /// Repository encryption passphrase.
    pub password: String,
    /// Optional extra sample directories outside Ableton User Library / Projects.
    pub extra_sample_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub files_included_count: usize,
    pub portable_plugins_count: usize,
    pub dry_run: bool,
    pub raw_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub target_dir: PathBuf,
    pub portable_plugins_installed: usize,
    pub raw_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResticSnapshotInfo {
    pub id: String,
    pub short_id: Option<String>,
    pub time: String,
    pub hostname: Option<String>,
    pub paths: Option<Vec<String>>,
}

/// Shared studio discovery helper used by both CLI and desktop app.
pub fn collect_studio_lock(extra_project_roots: &[PathBuf], compute_sha256: bool) -> AudokaLock {
    let adapter = AbletonAdapter;
    let ableton = adapter.discover_environment(extra_project_roots);
    let plugins = scan_default_plugins_with_options(compute_sha256);
    let als_files = discover_als_files(&ableton.projects_roots);
    let projects = parse_als_files_parallel(&als_files);

    AudokaLock {
        lock_version: LOCKFILE_VERSION,
        created_at: Utc::now(),
        machine_os: std::env::consts::OS.to_string(),
        machine_arch: host_cpu_arch(),
        ableton,
        plugins,
        projects,
    }
}

pub fn check_tool_available(bin: &'static str) -> Result<(), BackupError> {
    let status = Command::new(bin).arg("version").output();
    match status {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err(BackupError::MissingBinary(bin)),
    }
}

pub(crate) fn ensure_tools_ready(cfg: &BackupConfig) -> Result<(), BackupError> {
    check_tool_available("restic")?;
    if cfg.repository.trim().starts_with("rclone:") {
        check_tool_available("rclone")?;
    }
    Ok(())
}

pub(crate) fn restic_command(cfg: &BackupConfig) -> Command {
    let mut cmd = Command::new("restic");
    cmd.env("RESTIC_REPOSITORY", cfg.repository.trim())
        .env("RESTIC_PASSWORD", &cfg.password);
    cmd
}

/// Builds the list of filesystem paths to include in a restic snapshot, staging
/// `audoka.lock` and sanitized Ableton preferences (excluding `Unlock.cfg`/`Unlock.json`).
pub fn prepare_snapshot_manifest_paths(
    lock: &AudokaLock,
    extra_sample_dirs: &[PathBuf],
    staging_dir: &Path,
) -> Result<Vec<PathBuf>, BackupError> {
    if staging_dir.exists() {
        std::fs::remove_dir_all(staging_dir).map_err(|source| BackupError::Io {
            path: staging_dir.to_path_buf(),
            source,
        })?;
    }
    std::fs::create_dir_all(staging_dir).map_err(|source| BackupError::Io {
        path: staging_dir.to_path_buf(),
        source,
    })?;

    let mut include_paths = Vec::new();

    let lock_path = staging_dir.join("audoka.lock");
    lock.save_to_file(&lock_path)?;
    include_paths.push(lock_path);

    let prefs_stage = staging_dir.join("ableton_preferences");
    for pref_dir in &lock.ableton.preferences_paths {
        let folder_name = pref_dir
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Live".to_string());
        let target = prefs_stage.join(folder_name);
        copy_tree_safe(pref_dir, &target)?;
    }
    if prefs_stage.exists() {
        include_paths.push(prefs_stage);
    }

    if let Some(ul) = &lock.ableton.user_library_path {
        if ul.exists() {
            include_paths.push(ul.clone());
        }
    }
    for proj_root in &lock.ableton.projects_roots {
        if proj_root.exists() {
            include_paths.push(proj_root.clone());
        }
    }

    for sample_dir in extra_sample_dirs {
        if sample_dir.exists() {
            include_paths.push(sample_dir.clone());
        }
    }

    for plugin in &lock.plugins {
        if matches!(plugin.portability, PortabilityClass::Portable) && plugin.path.exists() {
            include_paths.push(plugin.path.clone());
        }
    }

    Ok(include_paths)
}

pub fn run_snapshot(
    cfg: &BackupConfig,
    lock: &AudokaLock,
    dry_run: bool,
) -> Result<SnapshotSummary, BackupError> {
    if is_ableton_running() {
        return Err(BackupError::AbletonRunning);
    }
    ensure_tools_ready(cfg)?;

    let staging_dir = default_staging_dir();
    let paths = prepare_snapshot_manifest_paths(lock, &cfg.extra_sample_dirs, &staging_dir)?;
    let portable_plugins_count = lock
        .plugins
        .iter()
        .filter(|p| matches!(p.portability, PortabilityClass::Portable))
        .count();

    if dry_run {
        if !is_restic_repo_initialized(cfg)? {
            return Ok(SnapshotSummary {
                files_included_count: paths.len(),
                portable_plugins_count,
                dry_run: true,
                raw_output: format!(
                    "Dry run complete: {} paths staged ({} portable plugins). Repository at '{}' is not initialized yet and will be initialized on first real snapshot.",
                    paths.len(),
                    portable_plugins_count,
                    cfg.repository
                ),
            });
        }
    } else {
        ensure_restic_repo_initialized(cfg)?;
    }

    let files_from_path = staging_dir.join("files_from.txt");
    let files_from_body = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&files_from_path, files_from_body).map_err(|source| BackupError::Io {
        path: files_from_path.clone(),
        source,
    })?;

    let mut cmd = restic_command(cfg);
    cmd.arg("backup")
        .arg("--files-from")
        .arg(&files_from_path)
        .arg("--tag")
        .arg("audoka")
        .arg("--json");

    if dry_run {
        cmd.arg("--dry-run");
    }

    let output = cmd.output().map_err(|source| BackupError::Io {
        path: PathBuf::from("restic"),
        source,
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(BackupError::ResticFailed(stderr));
    }

    Ok(SnapshotSummary {
        files_included_count: paths.len(),
        portable_plugins_count,
        dry_run,
        raw_output: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
}

pub fn list_snapshots(cfg: &BackupConfig) -> Result<Vec<ResticSnapshotInfo>, BackupError> {
    ensure_tools_ready(cfg)?;

    let output = restic_command(cfg)
        .args(["snapshots", "--json"])
        .output()
        .map_err(|source| BackupError::Io {
            path: PathBuf::from("restic"),
            source,
        })?;

    if !output.status.success() {
        return Err(BackupError::ResticFailed(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }

    let snaps: Vec<ResticSnapshotInfo> = serde_json::from_slice(&output.stdout)
        .map_err(|e| BackupError::ResticFailed(e.to_string()))?;
    Ok(snaps)
}

pub fn restore_snapshot(
    cfg: &BackupConfig,
    snapshot_id: &str,
    target_dir: &Path,
) -> Result<String, BackupError> {
    if is_ableton_running() {
        return Err(BackupError::AbletonRunning);
    }
    ensure_tools_ready(cfg)?;

    std::fs::create_dir_all(target_dir).map_err(|source| BackupError::Io {
        path: target_dir.to_path_buf(),
        source,
    })?;

    let output = restic_command(cfg)
        .args(["restore", snapshot_id, "--target"])
        .arg(target_dir)
        .output()
        .map_err(|source| BackupError::Io {
            path: PathBuf::from("restic"),
            source,
        })?;

    if !output.status.success() {
        return Err(BackupError::ResticFailed(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Restores a snapshot and optionally copies portable plugins into per-user plugin folders.
pub fn restore_studio_from_snapshot(
    cfg: &BackupConfig,
    snapshot_id: &str,
    target_dir: &Path,
    apply_portable_plugins: bool,
) -> Result<RestoreSummary, BackupError> {
    let raw_output = restore_snapshot(cfg, snapshot_id, target_dir)?;
    let mut portable_plugins_installed = 0usize;

    if apply_portable_plugins {
        if let Some(lock_path) = find_restored_lockfile(target_dir) {
            if let Ok(lock) = AudokaLock::load_from_file(&lock_path) {
                for plugin in &lock.plugins {
                    if matches!(plugin.portability, PortabilityClass::Portable) {
                        let rel = plugin
                            .path
                            .strip_prefix("/")
                            .unwrap_or(plugin.path.as_path());
                        let restored_src = target_dir.join(rel);
                        if restored_src.exists()
                            && install_restored_portable_plugin(&restored_src, plugin).is_ok()
                        {
                            portable_plugins_installed += 1;
                        }
                    }
                }
            }
        }
    }

    Ok(RestoreSummary {
        target_dir: target_dir.to_path_buf(),
        portable_plugins_installed,
        raw_output,
    })
}

fn find_restored_lockfile(target_dir: &Path) -> Option<PathBuf> {
    for candidate in [
        target_dir.join("audoka.lock"),
        default_staging_dir().join("audoka.lock"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(home) = dirs::home_dir() {
        let rel_home = home.strip_prefix("/").unwrap_or(home.as_path());
        let nested = target_dir
            .join(rel_home)
            .join(".audoka/staging/audoka.lock");
        if nested.is_file() {
            return Some(nested);
        }
    }
    None
}

/// Returns the non-privileged user-level target folder for restoring portable plugins safely without `sudo`.
pub fn user_plugin_restore_dir(format: PluginFormat) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let base = dirs::home_dir()?.join("Library/Audio/Plug-Ins");
        match format {
            PluginFormat::Vst3 => Some(base.join("VST3")),
            PluginFormat::Au => Some(base.join("Components")),
            PluginFormat::Clap => Some(base.join("CLAP")),
            PluginFormat::Vst2 => Some(base.join("VST")),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = format;
        None
    }
}

pub fn install_restored_portable_plugin(
    restored_bundle: &Path,
    plugin: &InstalledPlugin,
) -> Result<PathBuf, BackupError> {
    let dest_root = user_plugin_restore_dir(plugin.format).ok_or_else(|| BackupError::Io {
        path: restored_bundle.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "unsupported OS plugin format",
        ),
    })?;
    let file_name = restored_bundle
        .file_name()
        .ok_or_else(|| BackupError::Io {
            path: restored_bundle.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing file name"),
        })?;
    let dest = dest_root.join(file_name);
    copy_tree_safe(restored_bundle, &dest)?;
    Ok(dest)
}

pub(crate) fn is_restic_repo_initialized(cfg: &BackupConfig) -> Result<bool, BackupError> {
    let check = restic_command(cfg)
        .args(["cat", "config"])
        .output()
        .map_err(|source| BackupError::Io {
            path: PathBuf::from("restic"),
            source,
        })?;
    Ok(check.status.success())
}

pub(crate) fn ensure_restic_repo_initialized(cfg: &BackupConfig) -> Result<(), BackupError> {
    if is_restic_repo_initialized(cfg)? {
        return Ok(());
    }

    let init = restic_command(cfg)
        .arg("init")
        .output()
        .map_err(|source| BackupError::Io {
            path: PathBuf::from("restic"),
            source,
        })?;

    if !init.status.success() {
        return Err(BackupError::ResticFailed(
            String::from_utf8_lossy(&init.stderr).into_owned(),
        ));
    }

    Ok(())
}

fn default_staging_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("AUDOKA_STAGING_DIR") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".audoka")
        .join("staging")
}

#[cfg(test)]
mod tests {
    use super::*;
    use audoka_core::{AbletonEnvironment, CpuArch};

    #[test]
    fn stages_lockfile_and_skips_unlock_files() {
        let base = std::env::temp_dir().join("audoka_backup_staging_test");
        let _ = std::fs::remove_dir_all(&base);
        let prefs_src = base.join("Live 12.1").join("Preferences");
        let ul_src = base.join("User Library");
        let plugin_src = base.join("Vital.vst3");
        let staging = base.join("staging");

        std::fs::create_dir_all(&prefs_src).unwrap();
        std::fs::create_dir_all(&ul_src).unwrap();
        std::fs::create_dir_all(&plugin_src).unwrap();

        std::fs::write(prefs_src.join("Preferences.cfg"), b"ok").unwrap();
        std::fs::write(prefs_src.join("Unlock.json"), b"machine-bound").unwrap();
        std::fs::write(ul_src.join("Default.adv"), b"preset").unwrap();

        let lock = AudokaLock {
            lock_version: LOCKFILE_VERSION,
            created_at: Utc::now(),
            machine_os: "macos".to_string(),
            machine_arch: CpuArch::Arm64,
            ableton: AbletonEnvironment {
                installed_versions: vec!["Live 12.1".to_string()],
                user_library_path: Some(ul_src.clone()),
                preferences_paths: vec![prefs_src.clone()],
                projects_roots: vec![],
            },
            plugins: vec![InstalledPlugin {
                name: "Vital".to_string(),
                format: PluginFormat::Vst3,
                identifier: "audio.vital.synth".to_string(),
                vendor: Some("Vital".to_string()),
                version: Some("1.5.5".to_string()),
                arch: CpuArch::Universal,
                path: plugin_src.clone(),
                sha256: None,
                portability: PortabilityClass::Portable,
            }],
            projects: vec![],
        };

        let paths = prepare_snapshot_manifest_paths(&lock, &[], &staging).expect("stage");
        assert!(staging.join("audoka.lock").exists());
        assert!(staging.join("ableton_preferences/Live 12.1/Preferences.cfg").exists());
        assert!(!staging.join("ableton_preferences/Live 12.1/Unlock.json").exists());
        assert!(paths.contains(&ul_src));
        assert!(paths.contains(&plugin_src));

        let _ = std::fs::remove_dir_all(&base);
    }
}
