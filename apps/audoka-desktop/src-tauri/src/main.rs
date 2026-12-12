#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use audoka_backup::projects::{
    capture_project_image, create_new_managed_project, default_local_image_repo,
    list_project_revisions, load_managed_projects, preflight_managed_project,
    register_existing_project, remove_managed_project, resolve_project_als_path,
    ProjectCaptureSummary, ProjectRevisionItem,
};
use audoka_backup::{
    collect_studio_lock, list_snapshots, restore_studio_from_snapshot, run_snapshot, BackupConfig,
    ResticSnapshotInfo, RestoreSummary, SnapshotSummary,
};
use audoka_core::{
    build_audit_report, host_cpu_arch, verify_lock_against_installed, AudokaLock, CpuArch,
    InstalledPlugin, ManagedProject, PluginMismatch, PortabilityClass, ProjectPreflightReport,
    UncollectedSampleWarning, VerifyReport,
};
use audoka_daw::{
    default_ableton_projects_root, is_ableton_running, launch_ableton,
    refresh_macos_audio_unit_cache,
};
use audoka_scanner::scan_default_plugins_with_options;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use tauri::{Emitter, WindowEvent};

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

#[derive(Serialize)]
struct DefaultPathsDto {
    lock_default: String,
    restore_default: String,
    projects_parent_default: String,
    local_vault_default: String,
}

#[derive(Serialize, Clone)]
struct SessionEndedEvent {
    project_id: String,
    project_name: String,
    auto_captured: bool,
    message: String,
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
async fn get_default_paths() -> Result<DefaultPathsDto, String> {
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
    let projects_parent_default = default_ableton_projects_root()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .display()
        .to_string();
    let local_vault_default = default_local_image_repo().display().to_string();

    Ok(DefaultPathsDto {
        lock_default,
        restore_default,
        projects_parent_default,
        local_vault_default,
    })
}

#[tauri::command]
async fn list_managed_projects() -> Result<Vec<ManagedProject>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        load_managed_projects().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn create_project(
    parent_dir: String,
    project_name: String,
) -> Result<ManagedProject, String> {
    tauri::async_runtime::spawn_blocking(move || {
        create_new_managed_project(&PathBuf::from(parent_dir.trim()), &project_name)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn import_project_path(path: String) -> Result<ManagedProject, String> {
    tauri::async_runtime::spawn_blocking(move || {
        register_existing_project(&PathBuf::from(path.trim())).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_managed_project(project_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        remove_managed_project(&project_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn preflight_project(project_id: String) -> Result<ProjectPreflightReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let projects = load_managed_projects().map_err(|e| e.to_string())?;
        let proj = projects
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("Project '{}' not found", project_id))?;
        preflight_managed_project(&proj).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn launch_project_session(
    app: tauri::AppHandle,
    project_id: String,
    repo: String,
    password: String,
) -> Result<String, String> {
    let mut projects = load_managed_projects().map_err(|e| e.to_string())?;
    let proj = projects
        .iter_mut()
        .find(|p| p.id == project_id)
        .ok_or_else(|| format!("Project '{}' not found", project_id))?;
    let als_opt = resolve_project_als_path(proj);
    let proj_name = proj.name.clone();
    let proj_id_clone = proj.id.clone();

    let launched_app = tauri::async_runtime::spawn_blocking(move || {
        launch_ableton(als_opt.as_deref()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    // Background session watcher: zero disk I/O while Ableton is running, auto-captures on exit.
    let repo_trimmed = repo.trim().to_string();
    std::thread::spawn(move || {
        let mut seen_running = false;
        for _ in 0..20 {
            if is_ableton_running() {
                seen_running = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        if !seen_running {
            return;
        }
        while is_ableton_running() {
            std::thread::sleep(Duration::from_secs(2));
        }

        // Ableton has exited: run automatic project image capture if vault credentials exist
        let (auto_captured, message) = if !repo_trimmed.is_empty() && !password.is_empty() {
            let cfg = BackupConfig {
                repository: repo_trimmed,
                password,
                extra_sample_dirs: vec![],
            };
            match capture_project_image(&cfg, &proj_id_clone, false) {
                Ok(sum) => (
                    true,
                    format!(
                        "Auto-captured {} ({}) with {} plugins and {} external samples.",
                        sum.project_name,
                        sum.revision_tag,
                        sum.plugins_containerized,
                        sum.external_samples_captured
                    ),
                ),
                Err(e) => (false, format!("Auto-capture skipped: {}", e)),
            }
        } else {
            (
                false,
                "Ableton Live closed. Set a Vault repository and passphrase to enable auto-capture on exit.".to_string(),
            )
        };

        let _ = app.emit(
            "audoka-session-ended",
            SessionEndedEvent {
                project_id: proj_id_clone,
                project_name: proj_name,
                auto_captured,
                message,
            },
        );
    });

    Ok(format!("Launched {}", launched_app))
}

#[tauri::command]
async fn capture_project_now(
    project_id: String,
    repo: String,
    password: String,
    dry_run: bool,
) -> Result<ProjectCaptureSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repo_trimmed = repo.trim().to_string();
        if repo_trimmed.is_empty() || password.is_empty() {
            return Err("Vault repository and passphrase are required.".to_string());
        }
        let cfg = BackupConfig {
            repository: repo_trimmed,
            password,
            extra_sample_dirs: vec![],
        };
        capture_project_image(&cfg, &project_id, dry_run).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn fetch_project_revisions(
    project_id: String,
    repo: String,
    password: String,
) -> Result<Vec<ProjectRevisionItem>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repo_trimmed = repo.trim().to_string();
        if repo_trimmed.is_empty() || password.is_empty() {
            return Err("Vault repository and passphrase are required.".to_string());
        }
        let cfg = BackupConfig {
            repository: repo_trimmed,
            password,
            extra_sample_dirs: vec![],
        };
        list_project_revisions(&cfg, &project_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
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
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                let str_paths: Vec<String> = paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                let _ = window.emit("audoka-files-dropped", str_paths);
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_default_paths,
            list_managed_projects,
            create_project,
            import_project_path,
            delete_managed_project,
            preflight_project,
            launch_project_session,
            capture_project_now,
            fetch_project_revisions,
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
