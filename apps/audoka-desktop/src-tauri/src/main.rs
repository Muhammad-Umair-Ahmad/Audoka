#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use audoka_backup::{
    collect_studio_lock, list_snapshots, restore_studio_from_snapshot, run_snapshot, BackupConfig,
    ResticSnapshotInfo, RestoreSummary, SnapshotSummary,
};
use audoka_core::{
    build_audit_report, host_cpu_arch, verify_lock_against_installed, AudokaLock, CpuArch,
    InstalledPlugin, PluginMismatch, PortabilityClass, UncollectedSampleWarning, VerifyReport,
};
use audoka_daw::{is_ableton_running, refresh_macos_audio_unit_cache};
use audoka_scanner::scan_default_plugins_with_options;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize)]
struct ProjectSummaryDto {
    name: String,
    ableton_creator: Option<String>,
    plugins_count: usize,
    external_samples_count: usize,
}

#[derive(Serialize)]
struct StudioAuditSummaryPayload {
    machine_os: String,
    machine_arch: CpuArch,
    ableton_versions: Vec<String>,
    user_library_path: Option<PathBuf>,
    ableton_running: bool,
    total_projects: usize,
    portable_plugins_count: usize,
    drm_plugins_count: usize,
    x86_64_plugins_count: usize,
    projects: Vec<ProjectSummaryDto>,
    plugins: Vec<InstalledPlugin>,
    uncollected_samples: Vec<UncollectedSampleWarning>,
    broken_project_refs: Vec<PluginMismatch>,
}

fn parse_path_list(items: Vec<String>) -> Vec<PathBuf> {
    items
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

#[tauri::command]
async fn get_default_paths() -> Result<(String, String), String> {
    let lock_default = dirs::desktop_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("audoka.lock")
        .display()
        .to_string();
    let restore_default = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("AudokaRestore")
        .display()
        .to_string();
    Ok((lock_default, restore_default))
}

#[tauri::command]
async fn run_studio_audit(
    extra_project_roots: Vec<String>,
) -> Result<StudioAuditSummaryPayload, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let roots = parse_path_list(extra_project_roots);
        let lock = collect_studio_lock(&roots, false);
        let report = build_audit_report(&lock);

        let projects = lock
            .projects
            .iter()
            .map(|p| ProjectSummaryDto {
                name: p.name.clone(),
                ableton_creator: p.ableton_creator.clone(),
                plugins_count: p.plugins.len(),
                external_samples_count: p.samples.iter().filter(|s| s.is_external).count(),
            })
            .collect();

        let drm_plugins_count = lock
            .plugins
            .iter()
            .filter(|p| matches!(p.portability, PortabilityClass::DrmHelper { .. }))
            .count();
        let x86_64_plugins_count = lock
            .plugins
            .iter()
            .filter(|p| p.arch == CpuArch::X86_64)
            .count();

        StudioAuditSummaryPayload {
            machine_os: lock.machine_os,
            machine_arch: lock.machine_arch,
            ableton_versions: lock.ableton.installed_versions,
            user_library_path: lock.ableton.user_library_path,
            ableton_running: is_ableton_running(),
            total_projects: report.total_projects,
            portable_plugins_count: report.portable_plugins_count,
            drm_plugins_count,
            x86_64_plugins_count,
            projects,
            plugins: lock.plugins,
            uncollected_samples: report.uncollected_samples,
            broken_project_refs: report.broken_project_refs,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn export_lockfile(
    out_path: String,
    extra_project_roots: Vec<String>,
    include_sha256: bool,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let trimmed = out_path.trim();
        if trimmed.is_empty() {
            return Err("Lockfile output path cannot be empty.".to_string());
        }
        let roots = parse_path_list(extra_project_roots);
        let lock = collect_studio_lock(&roots, include_sha256);
        let dest = PathBuf::from(trimmed);
        lock.save_to_file(&dest).map_err(|e| e.to_string())?;
        Ok(dest.display().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_backup_snapshot(
    repo: String,
    password: String,
    extra_project_roots: Vec<String>,
    extra_samples: Vec<String>,
    dry_run: bool,
) -> Result<SnapshotSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repo_trimmed = repo.trim().to_string();
        if repo_trimmed.is_empty() {
            return Err("Repository path or rclone remote is required.".to_string());
        }
        if password.is_empty() {
            return Err("Encryption passphrase is required.".to_string());
        }
        let roots = parse_path_list(extra_project_roots);
        let samples = parse_path_list(extra_samples);
        let lock = collect_studio_lock(&roots, false);
        let cfg = BackupConfig {
            repository: repo_trimmed,
            password,
            extra_sample_dirs: samples,
        };
        run_snapshot(&cfg, &lock, dry_run).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn fetch_snapshots(
    repo: String,
    password: String,
) -> Result<Vec<ResticSnapshotInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repo_trimmed = repo.trim().to_string();
        if repo_trimmed.is_empty() || password.is_empty() {
            return Err("Repository and passphrase are required.".to_string());
        }
        let cfg = BackupConfig {
            repository: repo_trimmed,
            password,
            extra_sample_dirs: vec![],
        };
        list_snapshots(&cfg).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn restore_from_snapshot(
    repo: String,
    password: String,
    snapshot_id: String,
    target_dir: String,
    apply_portable_plugins: bool,
) -> Result<RestoreSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repo_trimmed = repo.trim().to_string();
        let target_trimmed = target_dir.trim().to_string();
        if repo_trimmed.is_empty() || password.is_empty() || target_trimmed.is_empty() {
            return Err("Repository, passphrase, and target directory are required.".to_string());
        }
        let cfg = BackupConfig {
            repository: repo_trimmed,
            password,
            extra_sample_dirs: vec![],
        };
        restore_studio_from_snapshot(
            &cfg,
            snapshot_id.trim(),
            &PathBuf::from(target_trimmed),
            apply_portable_plugins,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn verify_against_lockfile(lock_path: String) -> Result<VerifyReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let trimmed = lock_path.trim();
        if trimmed.is_empty() {
            return Err("Lockfile path is required.".to_string());
        }
        let expected =
            AudokaLock::load_from_file(&PathBuf::from(trimmed)).map_err(|e| e.to_string())?;
        let current = scan_default_plugins_with_options(false);
        Ok(verify_lock_against_installed(
            &expected,
            &current,
            host_cpu_arch(),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn refresh_au_cache() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        refresh_macos_audio_unit_cache().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_default_paths,
            run_studio_audit,
            export_lockfile,
            run_backup_snapshot,
            fetch_snapshots,
            restore_from_snapshot,
            verify_against_lockfile,
            refresh_au_cache
        ])
        .run(tauri::generate_context!())
        .expect("error while running Audoka desktop application");
}
