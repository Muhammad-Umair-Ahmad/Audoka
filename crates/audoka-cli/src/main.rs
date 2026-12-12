use anyhow::{Context, Result};
use audoka_backup::{
    collect_studio_lock, list_snapshots, restore_studio_from_snapshot, run_snapshot, BackupConfig,
};
use audoka_core::{
    build_audit_report, host_cpu_arch, verify_lock_against_installed, AudokaLock, MismatchKind,
    PortabilityClass,
};
use audoka_daw::refresh_macos_audio_unit_cache;
use audoka_scanner::scan_default_plugins_with_options;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "audoka",
    version,
    about = "Ableton Live studio lockfile, encrypted snapshot, and rebuild verifier"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scan Ableton projects and installed plugins; flag uncollected samples, arch issues, and DRM plugins.
    Audit {
        #[arg(long = "projects")]
        projects: Vec<PathBuf>,
        #[arg(long = "out-lock")]
        out_lock: Option<PathBuf>,
        #[arg(long)]
        hash: bool,
        #[arg(long)]
        json: bool,
    },
    /// Create an encrypted, deduplicated snapshot of Projects, User Library, Samples, Preferences, and portable plugins.
    Snapshot {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        password: Option<String>,
        #[arg(long = "projects")]
        projects: Vec<PathBuf>,
        #[arg(long = "extra-samples")]
        extra_samples: Vec<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// List encrypted snapshots in a restic/rclone repository.
    Snapshots {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        password: Option<String>,
    },
    /// Restore a snapshot to a target directory and optionally install portable plugins into user plugin paths.
    Restore {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        password: Option<String>,
        #[arg(long)]
        target: PathBuf,
        #[arg(long, default_value = "latest")]
        snapshot: String,
        #[arg(long)]
        apply_plugins: bool,
    },
    /// Verify the current machine against an audoka.lock file before opening Ableton.
    Verify {
        #[arg(long)]
        lock: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print remaining DRM/helper-app plugin reinstall checklist and optionally refresh macOS AU cache.
    Checklist {
        #[arg(long)]
        lock: PathBuf,
        #[arg(long)]
        refresh_au: bool,
    },
}

fn resolve_password(flag: Option<String>) -> Result<String> {
    if let Some(p) = flag {
        return Ok(p);
    }
    std::env::var("AUDOKA_PASSWORD")
        .context("pass --password or set AUDOKA_PASSWORD environment variable")
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Audit {
            projects,
            out_lock,
            hash,
            json,
        } => {
            let lock = collect_studio_lock(&projects, hash);
            if let Some(ref lock_path) = out_lock {
                lock.save_to_file(lock_path).with_context(|| {
                    format!("failed writing lockfile to {}", lock_path.display())
                })?;
            }
            let report = build_audit_report(&lock);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("AUDOKA STUDIO AUDIT");
                println!("Host: {} ({})", lock.machine_os, lock.machine_arch);
                println!(
                    "Ableton versions: {}",
                    if lock.ableton.installed_versions.is_empty() {
                        "none detected".to_string()
                    } else {
                        lock.ableton.installed_versions.join(", ")
                    }
                );
                println!("Live Sets scanned: {}", report.total_projects);
                println!(
                    "Plugins installed: {} ({} portable, {} DRM/helper)",
                    report.total_plugins_installed,
                    report.portable_plugins_count,
                    report.drm_plugins.len()
                );

                if !report.uncollected_samples.is_empty() {
                    println!(
                        "\nUNCOLLECTED EXTERNAL SAMPLES ({}):",
                        report.uncollected_samples.len()
                    );
                    for w in &report.uncollected_samples {
                        println!("  [WARN] {} -> {}", w.project_name, w.sample_path.display());
                    }
                }

                if !report.broken_project_refs.is_empty() {
                    println!(
                        "\nPROJECT PLUGIN ISSUES ({}):",
                        report.broken_project_refs.len()
                    );
                    for issue in &report.broken_project_refs {
                        println!(
                            "  [ISSUE] {} ({}) -> {:?}",
                            issue.expected_name, issue.expected_format, issue.issue
                        );
                    }
                }

                if !report.drm_plugins.is_empty() {
                    println!("\nDRM / HELPER PLUGINS (REQUIRE REINSTALL ON RESET):");
                    for p in &report.drm_plugins {
                        let helper = match &p.portability {
                            PortabilityClass::DrmHelper { helper_name } => helper_name.as_str(),
                            PortabilityClass::Portable => "Portable",
                        };
                        println!(
                            "  [DRM] {} [{} / {} / {}] -> {}",
                            p.name,
                            p.format,
                            p.version.as_deref().unwrap_or("unknown"),
                            p.arch,
                            helper
                        );
                    }
                }
            }
        }
        Commands::Snapshot {
            repo,
            password,
            projects,
            extra_samples,
            dry_run,
        } => {
            let lock = collect_studio_lock(&projects, false);
            let cfg = BackupConfig {
                repository: repo,
                password: resolve_password(password)?,
                extra_sample_dirs: extra_samples,
            };
            let summary = run_snapshot(&cfg, &lock, dry_run)?;
            println!(
                "Snapshot complete (dry_run={}): {} paths staged, {} portable plugins included.",
                summary.dry_run, summary.files_included_count, summary.portable_plugins_count
            );
        }
        Commands::Snapshots { repo, password } => {
            let cfg = BackupConfig {
                repository: repo,
                password: resolve_password(password)?,
                extra_sample_dirs: vec![],
            };
            let snaps = list_snapshots(&cfg)?;
            if snaps.is_empty() {
                println!("No snapshots found.");
            } else {
                for s in snaps {
                    println!("{}  {}", s.short_id.as_deref().unwrap_or(&s.id), s.time);
                }
            }
        }
        Commands::Restore {
            repo,
            password,
            target,
            snapshot,
            apply_plugins,
        } => {
            let cfg = BackupConfig {
                repository: repo,
                password: resolve_password(password)?,
                extra_sample_dirs: vec![],
            };
            let summary =
                restore_studio_from_snapshot(&cfg, &snapshot, &target, apply_plugins)?;
            println!(
                "Restore finished into {} ({} portable plugins installed):\n{}",
                summary.target_dir.display(),
                summary.portable_plugins_installed,
                summary.raw_output
            );
        }
        Commands::Verify { lock, json } => {
            let expected = AudokaLock::load_from_file(&lock)?;
            let current = scan_default_plugins_with_options(false);
            let report = verify_lock_against_installed(&expected, &current, host_cpu_arch());
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "VERIFICATION: {} matched, {} mismatches",
                    report.matched_plugins,
                    report.mismatches.len()
                );
                for m in &report.mismatches {
                    let detail = match &m.issue {
                        MismatchKind::MissingCompletely => "missing".to_string(),
                        MismatchKind::WrongFormatOnly { available_formats } => {
                            let fmts: Vec<String> =
                                available_formats.iter().map(|f| f.to_string()).collect();
                            format!("wrong format (found {})", fmts.join(", "))
                        }
                        MismatchKind::IncompatibleArch { installed_arch } => {
                            format!("arch mismatch (installed {})", installed_arch)
                        }
                        MismatchKind::VersionMismatch { installed_version } => format!(
                            "version mismatch (expected {:?}, found {:?})",
                            m.expected_version, installed_version
                        ),
                    };
                    println!(
                        "  [MISMATCH] {} ({}) -> {} (projects: {})",
                        m.expected_name,
                        m.expected_format,
                        detail,
                        if m.affected_projects.is_empty() {
                            "none".to_string()
                        } else {
                            m.affected_projects.join(", ")
                        }
                    );
                }
            }
        }
        Commands::Checklist { lock, refresh_au } => {
            if refresh_au {
                let auval_out = refresh_macos_audio_unit_cache()?;
                println!(
                    "Refreshed AudioComponentRegistrar. auval lines: {}",
                    auval_out.lines().count()
                );
            }
            let expected = AudokaLock::load_from_file(&lock)?;
            let current = scan_default_plugins_with_options(false);
            let report = verify_lock_against_installed(&expected, &current, host_cpu_arch());
            if report.remaining_drm_checklist.is_empty() {
                println!("All DRM/helper plugins from lockfile are present.");
            } else {
                println!(
                    "REMAINING DRM PLUGINS TO REINSTALL ({}):",
                    report.remaining_drm_checklist.len()
                );
                for p in &report.remaining_drm_checklist {
                    let helper = match &p.portability {
                        PortabilityClass::DrmHelper { helper_name } => helper_name.as_str(),
                        PortabilityClass::Portable => "Manual",
                    };
                    println!(
                        "  [ ] {} ({} {}) -> install via {}",
                        p.name,
                        p.format,
                        p.version.as_deref().unwrap_or("unknown"),
                        helper
                    );
                }
            }
        }
    }

    Ok(())
}
