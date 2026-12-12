use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const LOCKFILE_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("failed to read lockfile at {path}: {source}")]
    ReadLockfile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to write lockfile at {path}: {source}")]
    WriteLockfile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse lockfile TOML: {0}")]
    ParseLockfile(#[from] toml::de::Error),
    #[error("failed to serialize lockfile TOML: {0}")]
    SerializeLockfile(#[from] toml::ser::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginFormat {
    Au,
    Vst3,
    Vst2,
    Clap,
}

impl std::fmt::Display for PluginFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginFormat::Au => write!(f, "AU"),
            PluginFormat::Vst3 => write!(f, "VST3"),
            PluginFormat::Vst2 => write!(f, "VST2"),
            PluginFormat::Clap => write!(f, "CLAP"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CpuArch {
    Arm64,
    X86_64,
    Universal,
    Unknown,
}

impl CpuArch {
    /// Returns true if an installed binary architecture can run on the expected target architecture.
    pub fn satisfies(self, required: CpuArch) -> bool {
        match (self, required) {
            (CpuArch::Universal, _) => true,
            (_, CpuArch::Unknown) | (CpuArch::Unknown, _) => true,
            (a, b) => a == b,
        }
    }
}

impl std::fmt::Display for CpuArch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CpuArch::Arm64 => write!(f, "arm64"),
            CpuArch::X86_64 => write!(f, "x86_64"),
            CpuArch::Universal => write!(f, "universal"),
            CpuArch::Unknown => write!(f, "unknown"),
        }
    }
}

pub fn host_cpu_arch() -> CpuArch {
    match std::env::consts::ARCH {
        "aarch64" => CpuArch::Arm64,
        "x86_64" => CpuArch::X86_64,
        _ => CpuArch::Unknown,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortabilityClass {
    Portable,
    DrmHelper { helper_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    pub name: String,
    pub format: PluginFormat,
    pub identifier: String,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub arch: CpuArch,
    pub path: PathBuf,
    pub sha256: Option<String>,
    pub portability: PortabilityClass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPluginRef {
    pub name: String,
    pub format: PluginFormat,
    pub identifier: String,
    pub vendor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSampleRef {
    pub path: PathBuf,
    pub is_external: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub name: String,
    pub path: PathBuf,
    pub ableton_creator: Option<String>,
    pub plugins: Vec<ProjectPluginRef>,
    pub samples: Vec<ProjectSampleRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbletonEnvironment {
    pub installed_versions: Vec<String>,
    pub user_library_path: Option<PathBuf>,
    pub preferences_paths: Vec<PathBuf>,
    pub projects_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudokaLock {
    pub lock_version: u32,
    pub created_at: DateTime<Utc>,
    pub machine_os: String,
    pub machine_arch: CpuArch,
    pub ableton: AbletonEnvironment,
    pub plugins: Vec<InstalledPlugin>,
    pub projects: Vec<ProjectRecord>,
}

impl AudokaLock {
    pub fn to_toml_string(&self) -> Result<String, CoreError> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn from_toml_str(raw: &str) -> Result<Self, CoreError> {
        Ok(toml::from_str(raw)?)
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| CoreError::WriteLockfile {
                path: path.to_path_buf(),
                source,
            })?;
        }
        let body = self.to_toml_string()?;
        std::fs::write(path, body).map_err(|source| CoreError::WriteLockfile {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn load_from_file(path: &Path) -> Result<Self, CoreError> {
        let raw = std::fs::read_to_string(path).map_err(|source| CoreError::ReadLockfile {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UncollectedSampleWarning {
    pub project_name: String,
    pub project_path: PathBuf,
    pub sample_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMismatch {
    pub expected_name: String,
    pub expected_format: PluginFormat,
    pub expected_identifier: String,
    pub expected_version: Option<String>,
    pub expected_arch: CpuArch,
    pub issue: MismatchKind,
    pub affected_projects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MismatchKind {
    MissingCompletely,
    WrongFormatOnly { available_formats: Vec<PluginFormat> },
    IncompatibleArch { installed_arch: CpuArch },
    VersionMismatch { installed_version: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub total_projects: usize,
    pub total_plugins_installed: usize,
    pub portable_plugins_count: usize,
    pub drm_plugins: Vec<InstalledPlugin>,
    pub uncollected_samples: Vec<UncollectedSampleWarning>,
    pub broken_project_refs: Vec<PluginMismatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub matched_plugins: usize,
    pub mismatches: Vec<PluginMismatch>,
    pub remaining_drm_checklist: Vec<InstalledPlugin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedProject {
    pub id: String,
    pub name: String,
    pub project_dir: PathBuf,
    pub als_path: Option<PathBuf>,
    pub created_at: DateTime<Utc>,
    pub last_captured_at: Option<DateTime<Utc>>,
    pub revision_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPreflightReport {
    pub project_id: String,
    pub project_name: String,
    pub ready_to_launch: bool,
    pub total_plugins_required: usize,
    pub matched_plugins_count: usize,
    pub missing_portable_plugins: Vec<PluginMismatch>,
    pub missing_drm_or_other: Vec<PluginMismatch>,
    pub uncollected_samples: Vec<UncollectedSampleWarning>,
}

/// Evaluates the current studio state before reset (audit).
pub fn build_audit_report(lock: &AudokaLock) -> AuditReport {
    let mut uncollected_samples = Vec::new();
    for project in &lock.projects {
        for sample in &project.samples {
            if sample.is_external {
                uncollected_samples.push(UncollectedSampleWarning {
                    project_name: project.name.clone(),
                    project_path: project.path.clone(),
                    sample_path: sample.path.clone(),
                });
            }
        }
    }

    let mut portable_plugins_count = 0usize;
    let mut drm_plugins = Vec::new();
    for plugin in &lock.plugins {
        match &plugin.portability {
            PortabilityClass::Portable => portable_plugins_count += 1,
            PortabilityClass::DrmHelper { .. } => drm_plugins.push(plugin.clone()),
        }
    }

    let broken_project_refs =
        verify_projects_against_installed(&lock.projects, &lock.plugins, lock.machine_arch);

    AuditReport {
        total_projects: lock.projects.len(),
        total_plugins_installed: lock.plugins.len(),
        portable_plugins_count,
        drm_plugins,
        uncollected_samples,
        broken_project_refs,
    }
}

/// Verifies an expected lockfile against currently installed plugins on a restored machine.
pub fn verify_lock_against_installed(
    expected_lock: &AudokaLock,
    current_plugins: &[InstalledPlugin],
    current_host_arch: CpuArch,
) -> VerifyReport {
    let mut matched_plugins = 0usize;
    let mut mismatches = Vec::new();
    let mut remaining_drm_checklist = Vec::new();

    let project_usage = index_project_usage(&expected_lock.projects);
    let index = PluginIndex::new(current_plugins);

    for expected in &expected_lock.plugins {
        let key = plugin_match_key(expected.format, &expected.identifier, &expected.name);
        let affected_projects = project_usage
            .get(&key)
            .or_else(|| {
                project_usage.get(&plugin_match_key(expected.format, "", &expected.name))
            })
            .cloned()
            .unwrap_or_default();

        if let Some(installed) = index.find(
            expected.format,
            &expected.identifier,
            &expected.name,
            expected.vendor.as_deref(),
        ) {
            let required_arch = if expected.arch == CpuArch::Unknown {
                current_host_arch
            } else {
                expected.arch
            };
            if !installed.arch.satisfies(required_arch) {
                mismatches.push(PluginMismatch {
                    expected_name: expected.name.clone(),
                    expected_format: expected.format,
                    expected_identifier: expected.identifier.clone(),
                    expected_version: expected.version.clone(),
                    expected_arch: expected.arch,
                    issue: MismatchKind::IncompatibleArch {
                        installed_arch: installed.arch,
                    },
                    affected_projects,
                });
            } else if expected.version.is_some() && installed.version != expected.version {
                mismatches.push(PluginMismatch {
                    expected_name: expected.name.clone(),
                    expected_format: expected.format,
                    expected_identifier: expected.identifier.clone(),
                    expected_version: expected.version.clone(),
                    expected_arch: expected.arch,
                    issue: MismatchKind::VersionMismatch {
                        installed_version: installed.version.clone(),
                    },
                    affected_projects,
                });
            } else {
                matched_plugins += 1;
            }
        } else {
            let issue = index.resolve_missing_issue(&expected.name, expected.vendor.as_deref());
            if matches!(expected.portability, PortabilityClass::DrmHelper { .. }) {
                remaining_drm_checklist.push(expected.clone());
            }
            mismatches.push(PluginMismatch {
                expected_name: expected.name.clone(),
                expected_format: expected.format,
                expected_identifier: expected.identifier.clone(),
                expected_version: expected.version.clone(),
                expected_arch: expected.arch,
                issue,
                affected_projects,
            });
        }
    }

    VerifyReport {
        matched_plugins,
        mismatches,
        remaining_drm_checklist,
    }
}

pub fn verify_projects_against_installed(
    projects: &[ProjectRecord],
    installed: &[InstalledPlugin],
    host_arch: CpuArch,
) -> Vec<PluginMismatch> {
    let index = PluginIndex::new(installed);
    let mut grouped: HashMap<String, (ProjectPluginRef, Vec<String>)> = HashMap::new();

    for project in projects {
        for pref in &project.plugins {
            let key = plugin_match_key(pref.format, &pref.identifier, &pref.name);
            grouped
                .entry(key)
                .or_insert_with(|| (pref.clone(), Vec::new()))
                .1
                .push(project.name.clone());
        }
    }

    let mut issues = Vec::new();
    for (_key, (pref, affected_projects)) in grouped {
        if let Some(found) = index.find(
            pref.format,
            &pref.identifier,
            &pref.name,
            pref.vendor.as_deref(),
        ) {
            if !found.arch.satisfies(host_arch) {
                issues.push(PluginMismatch {
                    expected_name: pref.name,
                    expected_format: pref.format,
                    expected_identifier: pref.identifier,
                    expected_version: found.version.clone(),
                    expected_arch: host_arch,
                    issue: MismatchKind::IncompatibleArch {
                        installed_arch: found.arch,
                    },
                    affected_projects,
                });
            }
        } else {
            let issue = index.resolve_missing_issue(&pref.name, pref.vendor.as_deref());
            issues.push(PluginMismatch {
                expected_name: pref.name,
                expected_format: pref.format,
                expected_identifier: pref.identifier,
                expected_version: None,
                expected_arch: host_arch,
                issue,
                affected_projects,
            });
        }
    }
    issues
}

struct PluginIndex<'a> {
    by_key: HashMap<String, &'a InstalledPlugin>,
    by_format_name: HashMap<(PluginFormat, String), &'a InstalledPlugin>,
    by_name: HashMap<String, Vec<&'a InstalledPlugin>>,
}

impl<'a> PluginIndex<'a> {
    fn new(plugins: &'a [InstalledPlugin]) -> Self {
        let mut by_key = HashMap::with_capacity(plugins.len());
        let mut by_format_name = HashMap::with_capacity(plugins.len());
        let mut by_name: HashMap<String, Vec<&'a InstalledPlugin>> = HashMap::new();

        for plugin in plugins {
            by_key.insert(
                plugin_match_key(plugin.format, &plugin.identifier, &plugin.name),
                plugin,
            );
            let norm = normalize_name(&plugin.name);
            by_format_name
                .entry((plugin.format, norm.clone()))
                .or_insert(plugin);
            by_name.entry(norm).or_default().push(plugin);

            if let Some(stripped) = strip_vendor_prefix(&plugin.name, plugin.vendor.as_deref()) {
                by_format_name
                    .entry((plugin.format, stripped.clone()))
                    .or_insert(plugin);
                by_name.entry(stripped).or_default().push(plugin);
            }
        }

        Self {
            by_key,
            by_format_name,
            by_name,
        }
    }

    /// Matches by exact (format, identifier) first, then falls back to (format, normalized name)
    /// so `.als` VST3/VST2 numeric UIDs match installed bundles that store `CFBundleIdentifier`.
    fn find(
        &self,
        format: PluginFormat,
        identifier: &str,
        name: &str,
        vendor: Option<&str>,
    ) -> Option<&'a InstalledPlugin> {
        let exact_key = plugin_match_key(format, identifier, name);
        if let Some(found) = self.by_key.get(&exact_key) {
            return Some(found);
        }
        let norm = normalize_name(name);
        if let Some(found) = self.by_format_name.get(&(format, norm)) {
            return Some(found);
        }
        if let Some(stripped) = strip_vendor_prefix(name, vendor) {
            if let Some(found) = self.by_format_name.get(&(format, stripped)) {
                return Some(found);
            }
        }
        None
    }

    fn resolve_missing_issue(&self, name: &str, vendor: Option<&str>) -> MismatchKind {
        let norm = normalize_name(name);
        let candidate = self.by_name.get(&norm).or_else(|| {
            strip_vendor_prefix(name, vendor).and_then(|s| self.by_name.get(&s))
        });

        if let Some(alts) = candidate {
            let mut formats: Vec<PluginFormat> = Vec::new();
            for p in alts {
                if !formats.contains(&p.format) {
                    formats.push(p.format);
                }
            }
            MismatchKind::WrongFormatOnly {
                available_formats: formats,
            }
        } else {
            MismatchKind::MissingCompletely
        }
    }
}

fn index_project_usage(projects: &[ProjectRecord]) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for project in projects {
        for pref in &project.plugins {
            let id_key = plugin_match_key(pref.format, &pref.identifier, &pref.name);
            map.entry(id_key).or_default().push(project.name.clone());
            let name_key = plugin_match_key(pref.format, "", &pref.name);
            map.entry(name_key).or_default().push(project.name.clone());
        }
    }
    map
}

pub fn plugin_match_key(format: PluginFormat, identifier: &str, name: &str) -> String {
    let id_norm = identifier.trim().to_ascii_lowercase();
    if id_norm.is_empty() {
        format!("{}:name:{}", format, normalize_name(name))
    } else {
        format!("{}:id:{}", format, id_norm)
    }
}

fn normalize_name(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

fn strip_vendor_prefix(name: &str, vendor: Option<&str>) -> Option<String> {
    let norm_name = normalize_name(name);
    if let Some(v) = vendor {
        let v_norm = normalize_name(v);
        if !v_norm.is_empty() && norm_name.starts_with(&v_norm) {
            let rest = norm_name[v_norm.len()..]
                .trim_start_matches([' ', '-', ':'])
                .trim();
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plugin(
        name: &str,
        format: PluginFormat,
        id: &str,
        version: &str,
        arch: CpuArch,
        portability: PortabilityClass,
    ) -> InstalledPlugin {
        InstalledPlugin {
            name: name.to_string(),
            format,
            identifier: id.to_string(),
            vendor: Some("FabFilter".to_string()),
            version: Some(version.to_string()),
            arch,
            path: PathBuf::from(format!("/Library/Audio/Plug-Ins/{}.vst3", name)),
            sha256: Some("abc".to_string()),
            portability,
        }
    }

    #[test]
    fn lockfile_roundtrip_toml() {
        let lock = AudokaLock {
            lock_version: LOCKFILE_VERSION,
            created_at: Utc::now(),
            machine_os: "macos".to_string(),
            machine_arch: CpuArch::Arm64,
            ableton: AbletonEnvironment {
                installed_versions: vec!["Live 12.1".to_string()],
                user_library_path: Some(PathBuf::from("/Users/test/Music/Ableton/User Library")),
                preferences_paths: vec![],
                projects_roots: vec![],
            },
            plugins: vec![sample_plugin(
                "Serum",
                PluginFormat::Vst3,
                "com.xfer.serum",
                "1.36b8",
                CpuArch::Universal,
                PortabilityClass::Portable,
            )],
            projects: vec![],
        };

        let toml_text = lock.to_toml_string().expect("serialize lockfile");
        let parsed = AudokaLock::from_toml_str(&toml_text).expect("parse lockfile");
        assert_eq!(parsed.plugins.len(), 1);
        assert_eq!(parsed.plugins[0].name, "Serum");
    }

    #[test]
    fn als_vst3_numeric_uid_matches_bundle_by_format_and_name() {
        let installed = vec![sample_plugin(
            "Pro-Q 3",
            PluginFormat::Vst3,
            "com.fabfilter.Pro-Q.3",
            "3.24",
            CpuArch::Universal,
            PortabilityClass::Portable,
        )];
        let projects = vec![ProjectRecord {
            name: "Track".to_string(),
            path: PathBuf::from("/Music/Track.als"),
            ableton_creator: Some("Ableton Live 12.1".to_string()),
            plugins: vec![ProjectPluginRef {
                name: "FabFilter Pro-Q 3".to_string(),
                format: PluginFormat::Vst3,
                identifier: "100:200:300:400".to_string(),
                vendor: Some("FabFilter".to_string()),
            }],
            samples: vec![],
        }];

        let issues = verify_projects_against_installed(&projects, &installed, CpuArch::Arm64);
        assert!(issues.is_empty(), "expected VST3 project ref to match installed bundle: {:?}", issues);
    }

    #[test]
    fn verify_detects_wrong_format_version_and_drm_missing() {
        let expected = AudokaLock {
            lock_version: LOCKFILE_VERSION,
            created_at: Utc::now(),
            machine_os: "macos".to_string(),
            machine_arch: CpuArch::Arm64,
            ableton: AbletonEnvironment {
                installed_versions: vec![],
                user_library_path: None,
                preferences_paths: vec![],
                projects_roots: vec![],
            },
            plugins: vec![
                sample_plugin(
                    "Pro-Q 3",
                    PluginFormat::Au,
                    "aumu:FQ3p:FabF",
                    "3.24",
                    CpuArch::Arm64,
                    PortabilityClass::Portable,
                ),
                sample_plugin(
                    "Kontakt 7",
                    PluginFormat::Vst3,
                    "com.native-instruments.kontakt7",
                    "7.8.0",
                    CpuArch::Arm64,
                    PortabilityClass::DrmHelper {
                        helper_name: "Native Access".to_string(),
                    },
                ),
                sample_plugin(
                    "ValhallaVintageVerb",
                    PluginFormat::Vst3,
                    "com.valhalladsp.vintageverb",
                    "3.0.0",
                    CpuArch::Universal,
                    PortabilityClass::Portable,
                ),
            ],
            projects: vec![ProjectRecord {
                name: "HitSong".to_string(),
                path: PathBuf::from("/Music/HitSong.als"),
                ableton_creator: Some("Ableton Live 12.1".to_string()),
                plugins: vec![ProjectPluginRef {
                    name: "Pro-Q 3".to_string(),
                    format: PluginFormat::Au,
                    identifier: "aumu:FQ3p:FabF".to_string(),
                    vendor: Some("FabFilter".to_string()),
                }],
                samples: vec![],
            }],
        };

        let current = vec![
            sample_plugin(
                "Pro-Q 3",
                PluginFormat::Vst3,
                "com.fabfilter.Pro-Q.3",
                "3.24",
                CpuArch::Arm64,
                PortabilityClass::Portable,
            ),
            sample_plugin(
                "ValhallaVintageVerb",
                PluginFormat::Vst3,
                "com.valhalladsp.vintageverb",
                "4.0.0",
                CpuArch::Universal,
                PortabilityClass::Portable,
            ),
        ];

        let report = verify_lock_against_installed(&expected, &current, CpuArch::Arm64);
        assert_eq!(report.matched_plugins, 0);
        assert_eq!(report.mismatches.len(), 3);
        assert_eq!(report.remaining_drm_checklist.len(), 1);
        assert_eq!(report.remaining_drm_checklist[0].name, "Kontakt 7");
    }
}
