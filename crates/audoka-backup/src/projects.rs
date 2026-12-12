use crate::{
    ensure_restic_repo_initialized, ensure_tools_ready, is_restic_repo_initialized,
    restic_command, BackupConfig, BackupError, ResticSnapshotInfo,
};
use audoka_als::{discover_als_files, parse_als_file};
use audoka_core::{
    host_cpu_arch, verify_projects_against_installed, AbletonEnvironment, AudokaLock,
    InstalledPlugin, ManagedProject, PortabilityClass, ProjectPreflightReport,
    UncollectedSampleWarning, LOCKFILE_VERSION,
};
use audoka_daw::{
    copy_tree_safe, is_ableton_running, user_audio_presets_dir, AbletonAdapter, DawAdapter,
};
use audoka_scanner::scan_default_plugins_with_options;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectCaptureSummary {
    pub project_id: String,
    pub project_name: String,
    pub revision_tag: String,
    pub paths_included: usize,
    pub plugins_containerized: usize,
    pub external_samples_captured: usize,
    pub dry_run: bool,
    pub raw_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRevisionItem {
    pub id: String,
    pub short_id: String,
    pub time: String,
    pub tags: Vec<String>,
}

pub fn audoka_home_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("AUDOKA_HOME") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".audoka")
}

fn registry_file_path() -> PathBuf {
    audoka_home_dir().join("projects.json")
}

pub fn load_managed_projects() -> Result<Vec<ManagedProject>, BackupError> {
    let path = registry_file_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path).map_err(|source| BackupError::Io {
        path: path.clone(),
        source,
    })?;
    let list: Vec<ManagedProject> =
        serde_json::from_str(&raw).map_err(|e| BackupError::ResticFailed(e.to_string()))?;
    Ok(list)
}

pub fn save_managed_projects(projects: &[ManagedProject]) -> Result<(), BackupError> {
    let path = registry_file_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| BackupError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let body = serde_json::to_string_pretty(projects)
        .map_err(|e| BackupError::ResticFailed(e.to_string()))?;
    std::fs::write(&path, body).map_err(|source| BackupError::Io { path, source })?;
    Ok(())
}

fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

/// Creates a clean new Ableton project directory and registers it in Audoka.
pub fn create_new_managed_project(
    parent_dir: &Path,
    project_name: &str,
) -> Result<ManagedProject, BackupError> {
    let clean_name = project_name.trim();
    if clean_name.is_empty() {
        return Err(BackupError::Io {
            path: parent_dir.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Project name cannot be empty",
            ),
        });
    }

    let folder_name = if clean_name.ends_with("Project") {
        clean_name.to_string()
    } else {
        format!("{} Project", clean_name)
    };
    let project_dir = parent_dir.join(&folder_name);
    std::fs::create_dir_all(project_dir.join("Samples").join("Imported")).map_err(|source| {
        BackupError::Io {
            path: project_dir.clone(),
            source,
        }
    })?;

    register_existing_project(&project_dir)
}

/// Imports an existing `.als` file or Ableton Project directory (e.g. via drag-and-drop).
pub fn register_existing_project(dropped_path: &Path) -> Result<ManagedProject, BackupError> {
    if !dropped_path.exists() {
        return Err(BackupError::Io {
            path: dropped_path.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "Dropped path does not exist"),
        });
    }

    let (project_dir, als_path, display_name) = if dropped_path.is_file() {
        let dir = dropped_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let name = dropped_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string());
        (dir, Some(dropped_path.to_path_buf()), name)
    } else {
        let als_files = discover_als_files(&[dropped_path.to_path_buf()]);
        let primary_als = als_files.into_iter().next();
        let folder_name = dropped_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string());
        let name = folder_name
            .strip_suffix(" Project")
            .unwrap_or(&folder_name)
            .to_string();
        (dropped_path.to_path_buf(), primary_als, name)
    };

    let mut list = load_managed_projects()?;
    if let Some(existing) = list.iter_mut().find(|p| p.project_dir == project_dir) {
        if als_path.is_some() {
            existing.als_path = als_path;
        }
        let updated = existing.clone();
        save_managed_projects(&list)?;
        return Ok(updated);
    }

    let base_id = slugify(&display_name);
    let mut id = base_id.clone();
    let mut suffix = 2u32;
    while list.iter().any(|p| p.id == id) {
        id = format!("{}-{}", base_id, suffix);
        suffix += 1;
    }

    let entry = ManagedProject {
        id,
        name: display_name,
        project_dir,
        als_path,
        created_at: Utc::now(),
        last_captured_at: None,
        revision_count: 0,
    };
    list.push(entry.clone());
    save_managed_projects(&list)?;
    Ok(entry)
}

pub fn remove_managed_project(project_id: &str) -> Result<(), BackupError> {
    let mut list = load_managed_projects()?;
    list.retain(|p| p.id != project_id);
    save_managed_projects(&list)
}

/// Refreshes a project's primary `.als` path (useful right after creating a new project and saving in Ableton).
pub fn resolve_project_als_path(project: &mut ManagedProject) -> Option<PathBuf> {
    if let Some(ref p) = project.als_path {
        if p.is_file() {
            return Some(p.clone());
        }
    }
    let found = discover_als_files(&[project.project_dir.clone()])
        .into_iter()
        .next();
    if found.is_some() {
        project.als_path = found.clone();
    }
    found
}

/// Evaluates whether all plugins and samples for a single project are ready on this Mac before launching Ableton.
pub fn preflight_managed_project(
    project: &ManagedProject,
) -> Result<ProjectPreflightReport, BackupError> {
    let mut proj_copy = project.clone();
    let als_opt = resolve_project_als_path(&mut proj_copy);
    let installed = scan_default_plugins_with_options(false);

    let Some(als_path) = als_opt else {
        return Ok(ProjectPreflightReport {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            ready_to_launch: true,
            total_plugins_required: 0,
            matched_plugins_count: 0,
            missing_portable_plugins: vec![],
            missing_drm_or_other: vec![],
            uncollected_samples: vec![],
        });
    };

    let record = parse_als_file(&als_path)
        .map_err(|e| BackupError::ResticFailed(format!("failed parsing .als: {}", e)))?;

    let uncollected_samples: Vec<UncollectedSampleWarning> = record
        .samples
        .iter()
        .filter(|s| s.is_external)
        .map(|s| UncollectedSampleWarning {
            project_name: record.name.clone(),
            project_path: record.path.clone(),
            sample_path: s.path.clone(),
        })
        .collect();

    let total_plugins_required = record.plugins.len();
    let issues =
        verify_projects_against_installed(&[record], &installed, host_cpu_arch());

    let mut missing_portable_plugins = Vec::new();
    let mut missing_drm_or_other = Vec::new();

    for issue in issues {
        let looks_drm = matches!(
            audoka_scanner::classify_portability(
                &issue.expected_name,
                &issue.expected_identifier,
                None,
                Path::new("")
            ),
            PortabilityClass::DrmHelper { .. }
        );
        if looks_drm {
            missing_drm_or_other.push(issue);
        } else {
            missing_portable_plugins.push(issue);
        }
    }

    let matched_plugins_count =
        total_plugins_required.saturating_sub(missing_portable_plugins.len() + missing_drm_or_other.len());
    let ready_to_launch =
        missing_portable_plugins.is_empty() && missing_drm_or_other.is_empty();

    Ok(ProjectPreflightReport {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        ready_to_launch,
        total_plugins_required,
        matched_plugins_count,
        missing_portable_plugins,
        missing_drm_or_other,
        uncollected_samples,
    })
}

/// Stages and captures a COMPLETE containerized image for a single project:
/// project folder + ALL referenced plugins (portable & DRM) + external samples + plugin presets + Ableton prefs + lockfile.
pub fn capture_project_image(
    cfg: &BackupConfig,
    project_id: &str,
    dry_run: bool,
) -> Result<ProjectCaptureSummary, BackupError> {
    if is_ableton_running() {
        return Err(BackupError::AbletonRunning);
    }
    ensure_tools_ready(cfg)?;

    let mut list = load_managed_projects()?;
    let idx = list
        .iter()
        .position(|p| p.id == project_id)
        .ok_or_else(|| BackupError::ResticFailed(format!("project '{}' not found", project_id)))?;

    let mut project = list[idx].clone();
    let als_opt = resolve_project_als_path(&mut project);

    let staging_dir = audoka_home_dir()
        .join("project-staging")
        .join(&project.id);
    if staging_dir.exists() {
        std::fs::remove_dir_all(&staging_dir).map_err(|source| BackupError::Io {
            path: staging_dir.clone(),
            source,
        })?;
    }
    std::fs::create_dir_all(&staging_dir).map_err(|source| BackupError::Io {
        path: staging_dir.clone(),
        source,
    })?;

    let adapter = AbletonAdapter;
    let ableton_env = adapter.discover_environment(&[project.project_dir.clone()]);
    let installed_plugins = scan_default_plugins_with_options(false);

    let mut include_paths: Vec<PathBuf> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut push_unique = |p: PathBuf| {
        if p.exists() && seen_paths.insert(p.clone()) {
            include_paths.push(p);
        }
    };

    // 1. Project folder itself (includes .als, Samples/, Max for Live .amxd, Ableton Project Info)
    push_unique(project.project_dir.clone());

    // 2. Parse .als to containerize EVERY referenced plugin (portable + DRM!) and EVERY external sample
    let mut external_samples_captured = 0usize;
    let mut matched_plugins_for_lock: Vec<InstalledPlugin> = Vec::new();
    let mut project_records = Vec::new();

    if let Some(ref als_path) = als_opt {
        if let Ok(record) = parse_als_file(als_path) {
            for sample in &record.samples {
                if sample.is_external && sample.path.exists() {
                    push_unique(sample.path.clone());
                    external_samples_captured += 1;
                }
            }

            // Match every referenced plugin (both portable AND DRM!) so EVERYTHING is containerized
            let mut matched_plugin_paths: HashSet<PathBuf> = HashSet::new();
            for pref in &record.plugins {
                let norm_ref = pref.name.trim().to_ascii_lowercase();
                for inst in &installed_plugins {
                    let id_match = !pref.identifier.is_empty()
                        && inst.identifier.eq_ignore_ascii_case(&pref.identifier)
                        && inst.format == pref.format;
                    let name_match = inst.format == pref.format
                        && (inst.name.trim().to_ascii_lowercase() == norm_ref
                            || norm_ref.ends_with(&inst.name.trim().to_ascii_lowercase()));
                    if id_match || name_match {
                        if matched_plugin_paths.insert(inst.path.clone()) {
                            push_unique(inst.path.clone());
                            matched_plugins_for_lock.push(inst.clone());
                        }
                    }
                }
            }

            project_records.push(record);
        }
    }

    // If the project is brand new or had no matched subset yet, still capture User Library + Audio Presets
    if let Some(presets_dir) = user_audio_presets_dir() {
        push_unique(presets_dir);
    }
    if let Some(ul) = &ableton_env.user_library_path {
        push_unique(ul.clone());
    }
    for extra in &cfg.extra_sample_dirs {
        push_unique(extra.clone());
    }

    // 3. Stage sanitized Ableton preferences (skipping Unlock.cfg / Unlock.json)
    let prefs_stage = staging_dir.join("ableton_preferences");
    for pref_dir in &ableton_env.preferences_paths {
        let folder_name = pref_dir
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Live".to_string());
        let target = prefs_stage.join(folder_name);
        copy_tree_safe(pref_dir, &target)?;
    }
    push_unique(prefs_stage);

    // 4. Write per-project audoka.lock inside staging
    let lock = AudokaLock {
        lock_version: LOCKFILE_VERSION,
        created_at: Utc::now(),
        machine_os: std::env::consts::OS.to_string(),
        machine_arch: host_cpu_arch(),
        ableton: AbletonEnvironment {
            installed_versions: ableton_env.installed_versions,
            user_library_path: ableton_env.user_library_path,
            preferences_paths: ableton_env.preferences_paths,
            projects_roots: vec![project.project_dir.clone()],
        },
        plugins: if matched_plugins_for_lock.is_empty() {
            installed_plugins
        } else {
            matched_plugins_for_lock.clone()
        },
        projects: project_records,
    };
    let lock_path = staging_dir.join("audoka.lock");
    lock.save_to_file(&lock_path)?;
    push_unique(lock_path);

    let next_rev = project.revision_count + 1;
    let rev_tag = format!("v{}", next_rev);
    let project_tag = format!("project:{}", project.id);

    if dry_run && !is_restic_repo_initialized(cfg)? {
        return Ok(ProjectCaptureSummary {
            project_id: project.id,
            project_name: project.name,
            revision_tag: rev_tag,
            paths_included: include_paths.len(),
            plugins_containerized: matched_plugins_for_lock.len(),
            external_samples_captured,
            dry_run: true,
            raw_output: format!(
                "Dry run staged {} paths ({} plugins, {} external samples). Repository '{}' will initialize on first real capture.",
                include_paths.len(),
                matched_plugins_for_lock.len(),
                external_samples_captured,
                cfg.repository
            ),
        });
    }

    if !dry_run {
        ensure_restic_repo_initialized(cfg)?;
    }

    let files_from = staging_dir.join("files_from.txt");
    let body = include_paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&files_from, body).map_err(|source| BackupError::Io {
        path: files_from.clone(),
        source,
    })?;

    let mut cmd = restic_command(cfg);
    cmd.arg("backup")
        .arg("--files-from")
        .arg(&files_from)
        .arg("--tag")
        .arg("audoka-project")
        .arg("--tag")
        .arg(&project_tag)
        .arg("--tag")
        .arg(&rev_tag)
        .arg("--json");

    if dry_run {
        cmd.arg("--dry-run");
    }

    let output = cmd.output().map_err(|source| BackupError::Io {
        path: PathBuf::from("restic"),
        source,
    })?;

    if !output.status.success() {
        return Err(BackupError::ResticFailed(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }

    if !dry_run {
        project.revision_count = next_rev;
        project.last_captured_at = Some(Utc::now());
        list[idx] = project.clone();
        save_managed_projects(&list)?;
    }

    Ok(ProjectCaptureSummary {
        project_id: project.id,
        project_name: project.name,
        revision_tag: rev_tag,
        paths_included: include_paths.len(),
        plugins_containerized: matched_plugins_for_lock.len(),
        external_samples_captured,
        dry_run,
        raw_output: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
}

pub fn list_project_revisions(
    cfg: &BackupConfig,
    project_id: &str,
) -> Result<Vec<ProjectRevisionItem>, BackupError> {
    ensure_tools_ready(cfg)?;
    let tag = format!("project:{}", project_id);

    let output = restic_command(cfg)
        .args(["snapshots", "--tag", &tag, "--json"])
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

    #[derive(Deserialize)]
    struct RawSnap {
        id: String,
        short_id: Option<String>,
        time: String,
        tags: Option<Vec<String>>,
    }

    let raw: Vec<RawSnap> = serde_json::from_slice(&output.stdout)
        .map_err(|e| BackupError::ResticFailed(e.to_string()))?;

    let mut items: Vec<ProjectRevisionItem> = raw
        .into_iter()
        .map(|s| ProjectRevisionItem {
            short_id: s.short_id.unwrap_or_else(|| s.id.chars().take(8).collect()),
            id: s.id,
            time: s.time,
            tags: s.tags.unwrap_or_default(),
        })
        .collect();
    items.reverse();
    Ok(items)
}

pub fn default_local_image_repo() -> PathBuf {
    audoka_home_dir().join("vault-repo")
}

#[allow(dead_code)]
fn _keep_snapshot_type(_: ResticSnapshotInfo) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_lists_managed_project_in_isolated_home() {
        let base = std::env::temp_dir().join("audoka_projects_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::env::set_var("AUDOKA_HOME", base.join("home"));

        let created = create_new_managed_project(&base, "Night Drive").expect("create project");
        assert_eq!(created.id, "night-drive");
        assert!(created.project_dir.join("Samples/Imported").is_dir());

        let loaded = load_managed_projects().expect("load registry");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Night Drive");

        remove_managed_project(&created.id).expect("remove");
        assert!(load_managed_projects().unwrap().is_empty());

        std::env::remove_var("AUDOKA_HOME");
        let _ = std::fs::remove_dir_all(&base);
    }
}
