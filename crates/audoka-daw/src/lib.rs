use audoka_core::AbletonEnvironment;
use std::path::{Path, PathBuf};
use thiserror::Error;
use walkdir::WalkDir;

#[derive(Debug, Error)]
pub enum DawError {
    #[error("failed to execute {command}: {source}")]
    CommandFailed {
        command: String,
        source: std::io::Error,
    },
    #[error("failed to copy {from} to {to}: {source}")]
    CopyFailed {
        from: PathBuf,
        to: PathBuf,
        source: std::io::Error,
    },
}

/// Files inside Ableton Preferences that are machine-bound and must NOT be backed up/restored across resets.
pub const EXCLUDED_ABLETON_AUTH_FILES: &[&str] = &["Unlock.cfg", "Unlock.json"];

pub trait DawAdapter {
    fn discover_environment(&self, extra_project_roots: &[PathBuf]) -> AbletonEnvironment;
    fn is_daw_running(&self) -> bool;
}

pub struct AbletonAdapter;

impl DawAdapter for AbletonAdapter {
    fn discover_environment(&self, extra_project_roots: &[PathBuf]) -> AbletonEnvironment {
        let preferences_paths = discover_preferences_paths();
        let installed_versions = discover_ableton_versions(&preferences_paths);
        let user_library_path = default_user_library_path().filter(|p| p.exists());

        let mut projects_roots = Vec::new();
        if let Some(default_proj) = default_ableton_projects_root() {
            if default_proj.exists() {
                projects_roots.push(default_proj);
            }
        }
        for root in extra_project_roots {
            if root.exists() && !projects_roots.contains(root) {
                projects_roots.push(root.clone());
            }
        }

        AbletonEnvironment {
            installed_versions,
            user_library_path,
            preferences_paths,
            projects_roots,
        }
    }

    fn is_daw_running(&self) -> bool {
        is_ableton_running()
    }
}

pub fn is_ableton_running() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("pgrep")
            .args(["-x", "Live"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

pub fn discover_ableton_versions(preferences_paths: &[PathBuf]) -> Vec<String> {
    let mut versions = Vec::new();

    #[cfg(target_os = "macos")]
    {
        let apps = Path::new("/Applications");
        if let Ok(entries) = std::fs::read_dir(apps) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("Ableton Live") && name.ends_with(".app") {
                    versions.push(name.trim_end_matches(".app").to_string());
                }
            }
        }
    }

    for pref_dir in preferences_paths {
        if let Some(parent) = pref_dir.parent() {
            if let Some(name) = parent.file_name().map(|s| s.to_string_lossy().into_owned()) {
                if !versions.contains(&name) {
                    versions.push(name);
                }
            }
        }
    }

    versions.sort();
    versions
}

pub fn default_user_library_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|h| h.join("Music/Ableton/User Library"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub fn default_ableton_projects_root() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|h| h.join("Music/Ableton"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub fn user_audio_presets_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|h| h.join("Library/Audio/Presets"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Finds the newest installed Ableton Live `.app` bundle in `/Applications` on macOS.
pub fn find_ableton_app_bundle() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let apps = Path::new("/Applications");
        let mut found: Vec<PathBuf> = std::fs::read_dir(apps)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| {
                        let s = n.to_string_lossy();
                        s.starts_with("Ableton Live") && s.ends_with(".app")
                    })
                    .unwrap_or(false)
            })
            .collect();
        found.sort();
        found.pop()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Launches Ableton Live natively on macOS, optionally opening a specific `.als` Live Set.
pub fn launch_ableton(project_als: Option<&Path>) -> Result<String, DawError> {
    #[cfg(target_os = "macos")]
    {
        let app_bundle = find_ableton_app_bundle().ok_or_else(|| DawError::CommandFailed {
            command: "open -a Ableton Live".to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "No Ableton Live .app bundle found in /Applications",
            ),
        })?;

        let mut cmd = std::process::Command::new("open");
        cmd.arg("-a").arg(&app_bundle);
        if let Some(als) = project_als {
            if als.exists() {
                cmd.arg(als);
            }
        }
        let out = cmd.output().map_err(|source| DawError::CommandFailed {
            command: format!("open -a {}", app_bundle.display()),
            source,
        })?;
        if !out.status.success() {
            return Err(DawError::CommandFailed {
                command: format!("open -a {}", app_bundle.display()),
                source: std::io::Error::other(
                    String::from_utf8_lossy(&out.stderr).into_owned(),
                ),
            });
        }
        Ok(app_bundle.display().to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = project_als;
        Err(DawError::CommandFailed {
            command: "launch_ableton".to_string(),
            source: std::io::Error::new(std::io::ErrorKind::Unsupported, "macOS only"),
        })
    }
}

pub fn discover_preferences_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();

    #[cfg(target_os = "macos")]
    let base = dirs::home_dir().map(|h| h.join("Library/Preferences/Ableton"));
    #[cfg(not(target_os = "macos"))]
    let base: Option<PathBuf> = None;

    let Some(base) = base else {
        return out;
    };
    if !base.is_dir() {
        return out;
    }

    if let Ok(entries) = std::fs::read_dir(&base) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let prefs = p.join("Preferences");
                if prefs.is_dir() {
                    out.push(prefs);
                } else {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

pub fn is_excluded_ableton_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    EXCLUDED_ABLETON_AUTH_FILES
        .iter()
        .any(|excluded| name.eq_ignore_ascii_case(excluded))
}

/// Recursively copies files, directories, and POSIX symlinks while skipping machine-bound Ableton auth files.
pub fn copy_tree_safe(src: &Path, dst: &Path) -> Result<usize, DawError> {
    if !src.exists() {
        return Ok(0);
    }
    let mut copied = 0usize;
    for entry in WalkDir::new(src).follow_links(false).into_iter().filter_map(Result::ok) {
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(src) else {
            continue;
        };
        if is_excluded_ableton_file(path) {
            continue;
        }
        let target = dst.join(rel);
        let ft = entry.file_type();
        if ft.is_symlink() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|source| DawError::CopyFailed {
                    from: path.to_path_buf(),
                    to: target.clone(),
                    source,
                })?;
            }
            if target.exists() || target.symlink_metadata().is_ok() {
                let _ = std::fs::remove_file(&target);
            }
            let link_dest = std::fs::read_link(path).map_err(|source| DawError::CopyFailed {
                from: path.to_path_buf(),
                to: target.clone(),
                source,
            })?;
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&link_dest, &target).map_err(|source| {
                    DawError::CopyFailed {
                        from: path.to_path_buf(),
                        to: target,
                        source,
                    }
                })?;
            }
            copied += 1;
        } else if ft.is_dir() {
            std::fs::create_dir_all(&target).map_err(|source| DawError::CopyFailed {
                from: path.to_path_buf(),
                to: target.clone(),
                source,
            })?;
        } else if ft.is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|source| DawError::CopyFailed {
                    from: path.to_path_buf(),
                    to: target.clone(),
                    source,
                })?;
            }
            std::fs::copy(path, &target).map_err(|source| DawError::CopyFailed {
                from: path.to_path_buf(),
                to: target,
                source,
            })?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Refreshes macOS AudioComponentRegistrar cache and returns `auval -al` output summary.
pub fn refresh_macos_audio_unit_cache() -> Result<String, DawError> {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("killall")
            .args(["-9", "AudioComponentRegistrar"])
            .output();

        let output = std::process::Command::new("auval")
            .args(["-al"])
            .output()
            .map_err(|source| DawError::CommandFailed {
                command: "auval -al".to_string(),
                source,
            })?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("AudioUnit cache refresh is only applicable on macOS.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_machine_bound_unlock_files() {
        assert!(is_excluded_ableton_file(Path::new("/tmp/Unlock.cfg")));
        assert!(is_excluded_ableton_file(Path::new("/tmp/Unlock.json")));
        assert!(!is_excluded_ableton_file(Path::new("/tmp/Preferences.cfg")));
        assert!(!is_excluded_ableton_file(Path::new("/tmp/Options.txt")));
    }

    #[test]
    fn safe_copy_skips_unlock_files_and_preserves_symlinks() {
        let base = std::env::temp_dir().join("audoka_daw_copy_test");
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("Preferences.cfg"), b"ok").unwrap();
        std::fs::write(src.join("Unlock.cfg"), b"secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("Preferences.cfg", src.join("Current")).unwrap();

        let count = copy_tree_safe(&src, &dst).expect("copy tree");
        assert!(count >= 1);
        assert!(dst.join("Preferences.cfg").exists());
        assert!(!dst.join("Unlock.cfg").exists());
        #[cfg(unix)]
        assert!(dst.join("Current").symlink_metadata().unwrap().file_type().is_symlink());

        let _ = std::fs::remove_dir_all(&base);
    }
}
