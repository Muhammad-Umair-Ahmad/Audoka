use audoka_core::{CpuArch, InstalledPlugin, PluginFormat, PortabilityClass};
use plist::Value;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use thiserror::Error;
use walkdir::WalkDir;

#[derive(Debug, Error)]
pub enum ScannerError {
    #[error("failed to read directory {path}: {source}")]
    ReadDir {
        path: PathBuf,
        source: std::io::Error,
    },
}

#[derive(Debug, Clone)]
pub struct ScanSearchRoot {
    pub path: PathBuf,
    pub format: PluginFormat,
}

/// Returns the standard macOS plugin directories (system-wide + per-user).
pub fn default_macos_scan_roots() -> Vec<ScanSearchRoot> {
    let mut roots = vec![
        ScanSearchRoot {
            path: PathBuf::from("/Library/Audio/Plug-Ins/VST3"),
            format: PluginFormat::Vst3,
        },
        ScanSearchRoot {
            path: PathBuf::from("/Library/Audio/Plug-Ins/Components"),
            format: PluginFormat::Au,
        },
        ScanSearchRoot {
            path: PathBuf::from("/Library/Audio/Plug-Ins/CLAP"),
            format: PluginFormat::Clap,
        },
        ScanSearchRoot {
            path: PathBuf::from("/Library/Audio/Plug-Ins/VST"),
            format: PluginFormat::Vst2,
        },
    ];

    if let Some(home) = dirs::home_dir() {
        let user_base = home.join("Library/Audio/Plug-Ins");
        roots.push(ScanSearchRoot {
            path: user_base.join("VST3"),
            format: PluginFormat::Vst3,
        });
        roots.push(ScanSearchRoot {
            path: user_base.join("Components"),
            format: PluginFormat::Au,
        });
        roots.push(ScanSearchRoot {
            path: user_base.join("CLAP"),
            format: PluginFormat::Clap,
        });
        roots.push(ScanSearchRoot {
            path: user_base.join("VST"),
            format: PluginFormat::Vst2,
        });
    }

    roots
}

pub fn scan_default_plugins() -> Vec<InstalledPlugin> {
    scan_default_plugins_with_options(false)
}

pub fn scan_default_plugins_with_options(compute_sha256: bool) -> Vec<InstalledPlugin> {
    #[cfg(target_os = "macos")]
    let roots = default_macos_scan_roots();
    #[cfg(not(target_os = "macos"))]
    let roots: Vec<ScanSearchRoot> = Vec::new();

    scan_plugins_in_roots(&roots, compute_sha256)
}

pub fn scan_plugins_in_roots(
    roots: &[ScanSearchRoot],
    compute_sha256: bool,
) -> Vec<InstalledPlugin> {
    let mut candidate_bundles: Vec<(PathBuf, PluginFormat)> = Vec::new();
    let mut seen_paths = HashSet::new();

    for root in roots {
        if !root.path.exists() {
            continue;
        }
        let expected_ext = match root.format {
            PluginFormat::Vst3 => "vst3",
            PluginFormat::Au => "component",
            PluginFormat::Clap => "clap",
            PluginFormat::Vst2 => "vst",
        };

        let mut iter = WalkDir::new(&root.path).follow_links(true).into_iter();
        while let Some(entry_res) = iter.next() {
            let Ok(entry) = entry_res else { continue };
            let path = entry.path();
            if path == root.path {
                continue;
            }
            let ext_matches = path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case(expected_ext))
                .unwrap_or(false);

            if ext_matches && seen_paths.insert(path.to_path_buf()) {
                candidate_bundles.push((path.to_path_buf(), root.format));
                if entry.file_type().is_dir() {
                    iter.skip_current_dir();
                }
            }
        }
    }

    let mut plugins: Vec<InstalledPlugin> = candidate_bundles
        .par_iter()
        .flat_map(|(path, format)| inspect_plugin_bundle(path, *format, compute_sha256))
        .collect();

    plugins.sort_by_cached_key(|p| p.name.to_ascii_lowercase());
    plugins
}

fn inspect_plugin_bundle(
    path: &Path,
    format: PluginFormat,
    compute_sha256: bool,
) -> Vec<InstalledPlugin> {
    let default_name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Unknown".to_string());

    let plist_path = path.join("Contents").join("Info.plist");
    let plist_dict = Value::from_file(&plist_path)
        .ok()
        .and_then(|v| v.into_dictionary());

    let bundle_id = plist_dict
        .as_ref()
        .and_then(|d| d.get("CFBundleIdentifier"))
        .and_then(Value::as_string)
        .map(str::to_string)
        .unwrap_or_default();

    let plist_name = plist_dict
        .as_ref()
        .and_then(|d| {
            d.get("CFBundleDisplayName")
                .or_else(|| d.get("CFBundleName"))
        })
        .and_then(Value::as_string)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let version = plist_dict
        .as_ref()
        .and_then(|d| {
            d.get("CFBundleShortVersionString")
                .or_else(|| d.get("CFBundleVersion"))
        })
        .and_then(Value::as_string)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let executable_name = plist_dict
        .as_ref()
        .and_then(|d| d.get("CFBundleExecutable"))
        .and_then(Value::as_string)
        .map(str::to_string);

    let vendor = infer_vendor_from_bundle_id(&bundle_id);
    let exe_path = find_bundle_executable(path, executable_name.as_deref());
    let arch = exe_path
        .as_deref()
        .map(detect_macho_arch)
        .unwrap_or(CpuArch::Unknown);
    let sha256 = if compute_sha256 {
        exe_path.as_deref().and_then(hash_file_sha256)
    } else {
        None
    };

    if format == PluginFormat::Au {
        let components = extract_au_components_meta(plist_dict.as_ref());
        if !components.is_empty() {
            return components
                .into_iter()
                .map(|(au_id, au_name)| {
                    let resolved_name = au_name
                        .or_else(|| plist_name.clone())
                        .unwrap_or_else(|| default_name.clone());
                    let portability =
                        classify_portability(&resolved_name, &bundle_id, vendor.as_deref(), path);
                    InstalledPlugin {
                        name: resolved_name,
                        format,
                        identifier: au_id.unwrap_or_else(|| bundle_id.clone()),
                        vendor: vendor.clone(),
                        version: version.clone(),
                        arch,
                        path: path.to_path_buf(),
                        sha256: sha256.clone(),
                        portability,
                    }
                })
                .collect();
        }
    }

    let name = plist_name.unwrap_or(default_name);
    let portability = classify_portability(&name, &bundle_id, vendor.as_deref(), path);
    vec![InstalledPlugin {
        name,
        format,
        identifier: bundle_id,
        vendor,
        version,
        arch,
        path: path.to_path_buf(),
        sha256,
        portability,
    }]
}

fn extract_au_components_meta(
    dict: Option<&plist::Dictionary>,
) -> Vec<(Option<String>, Option<String>)> {
    let Some(dict) = dict else {
        return Vec::new();
    };
    let Some(arr) = dict.get("AudioComponents").and_then(Value::as_array) else {
        return Vec::new();
    };

    arr.iter()
        .filter_map(Value::as_dictionary)
        .map(|comp| {
            let comp_type = comp.get("type").and_then(Value::as_string);
            let subtype = comp.get("subtype").and_then(Value::as_string);
            let mfr = comp.get("manufacturer").and_then(Value::as_string);
            let au_name = comp.get("name").and_then(Value::as_string).map(|raw| {
                raw.split_once(':')
                    .map(|(_, right)| right.trim().to_string())
                    .unwrap_or_else(|| raw.trim().to_string())
            });

            let id = match (
                comp_type.and_then(fourcc_to_u32_string),
                subtype.and_then(fourcc_to_u32_string),
                mfr.and_then(fourcc_to_u32_string),
            ) {
                (Some(t), Some(s), Some(m)) => Some(format!("{}:{}:{}", t, s, m)),
                _ => None,
            };

            (id, au_name)
        })
        .collect()
}

/// Converts a 4-character FourCC (e.g. "aumu") into its big-endian u32 decimal string
/// so it matches Ableton's `AuPluginInfo` XML fields.
pub fn fourcc_to_u32_string(code: &str) -> Option<String> {
    let bytes = code.as_bytes();
    if bytes.len() != 4 {
        return None;
    }
    let val = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    Some(val.to_string())
}

fn find_bundle_executable(bundle_path: &Path, cf_executable: Option<&str>) -> Option<PathBuf> {
    let macos_dir = bundle_path.join("Contents").join("MacOS");
    if let Some(name) = cf_executable {
        let candidate = macos_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if macos_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&macos_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    if bundle_path.is_file() {
        return Some(bundle_path.to_path_buf());
    }
    None
}

/// Parses Mach-O headers (single-arch 64-bit or FAT universal) to identify arm64 / x86_64 / universal.
pub fn detect_macho_arch(path: &Path) -> CpuArch {
    let Ok(mut f) = File::open(path) else {
        return CpuArch::Unknown;
    };
    let mut buf = [0u8; 4096];
    let Ok(n) = f.read(&mut buf) else {
        return CpuArch::Unknown;
    };
    detect_macho_arch_from_bytes(&buf[..n])
}

pub fn detect_macho_arch_from_bytes(bytes: &[u8]) -> CpuArch {
    if bytes.len() < 8 {
        return CpuArch::Unknown;
    }

    const MH_MAGIC_64_LE: u32 = 0xFEED_FACF;
    const MH_CIGAM_64_BE: u32 = 0xCFFA_EDFE;
    const FAT_MAGIC_BE: u32 = 0xCAFE_BABE;
    const FAT_CIGAM_LE: u32 = 0xBEBA_FECA;
    const CPU_TYPE_X86_64: u32 = 0x0100_0007;
    const CPU_TYPE_ARM64: u32 = 0x0100_000C;

    let magic_be = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let magic_le = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);

    if magic_le == MH_MAGIC_64_LE {
        let cputype = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        return match cputype {
            CPU_TYPE_ARM64 => CpuArch::Arm64,
            CPU_TYPE_X86_64 => CpuArch::X86_64,
            _ => CpuArch::Unknown,
        };
    }
    if magic_be == MH_CIGAM_64_BE {
        let cputype = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        return match cputype {
            CPU_TYPE_ARM64 => CpuArch::Arm64,
            CPU_TYPE_X86_64 => CpuArch::X86_64,
            _ => CpuArch::Unknown,
        };
    }

    if magic_be == FAT_MAGIC_BE || magic_le == FAT_CIGAM_LE {
        let nfat = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        let mut has_arm64 = false;
        let mut has_x86_64 = false;
        for i in 0..nfat.min(16) {
            let offset = 8 + i * 20;
            if offset + 4 > bytes.len() {
                break;
            }
            let cputype = u32::from_be_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]);
            if cputype == CPU_TYPE_ARM64 {
                has_arm64 = true;
            } else if cputype == CPU_TYPE_X86_64 {
                has_x86_64 = true;
            }
        }
        return match (has_arm64, has_x86_64) {
            (true, true) => CpuArch::Universal,
            (true, false) => CpuArch::Arm64,
            (false, true) => CpuArch::X86_64,
            (false, false) => CpuArch::Unknown,
        };
    }

    CpuArch::Unknown
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

pub fn classify_portability(
    name: &str,
    bundle_id: &str,
    vendor: Option<&str>,
    path: &Path,
) -> PortabilityClass {
    let path_str = path.to_string_lossy();
    let vendor_str = vendor.unwrap_or_default();

    let rules: &[(&str, &str)] = &[
        ("waveshell", "Waves Central"),
        ("wavesaudio", "Waves Central"),
        ("native-instruments", "Native Access"),
        ("native instruments", "Native Access"),
        ("kontakt", "Native Access"),
        ("ilok", "iLok / PACE License Manager"),
        ("paceap", "iLok / PACE License Manager"),
        ("uaudio", "UA Connect"),
        ("universal audio", "UA Connect"),
        ("arturia", "Arturia Software Center"),
        ("izotope", "iZotope Product Portal"),
        ("soundtoys", "iLok / Soundtoys Account"),
        ("slatedigital", "Slate Digital Connect / iLok"),
        ("softube", "Softube Central / iLok"),
        ("antares", "Antares Central"),
        ("plugin-alliance", "PA Installation Manager"),
        ("eastwest", "EW Installation Center / iLok"),
        ("ikmultimedia", "IK Product Manager"),
        ("ik multimedia", "IK Product Manager"),
        ("korg", "KORG Software Pass"),
    ];

    for (needle, helper) in rules {
        if contains_ascii_icase(name, needle)
            || contains_ascii_icase(bundle_id, needle)
            || contains_ascii_icase(vendor_str, needle)
            || contains_ascii_icase(&path_str, needle)
        {
            return PortabilityClass::DrmHelper {
                helper_name: (*helper).to_string(),
            };
        }
    }

    if path.join("Contents/Resources/PACE").exists() {
        return PortabilityClass::DrmHelper {
            helper_name: "iLok / PACE License Manager".to_string(),
        };
    }

    PortabilityClass::Portable
}

fn infer_vendor_from_bundle_id(bundle_id: &str) -> Option<String> {
    let parts: Vec<&str> = bundle_id.split('.').collect();
    if parts.len() >= 2 && (parts[0] == "com" || parts[0] == "org" || parts[0] == "net") {
        Some(parts[1].to_string())
    } else {
        None
    }
}

fn hash_file_sha256(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let count = file.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{:02x}", b);
    }
    Some(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_fourcc_to_u32_decimal() {
        assert_eq!(fourcc_to_u32_string("aumu").as_deref(), Some("1635085685"));
        assert_eq!(fourcc_to_u32_string("ab"), None);
    }

    #[test]
    fn detects_arm64_and_universal_macho_headers() {
        let mut arm64 = vec![0u8; 16];
        arm64[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
        arm64[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes());
        assert_eq!(detect_macho_arch_from_bytes(&arm64), CpuArch::Arm64);

        let mut fat = vec![0u8; 8 + 40];
        fat[0..4].copy_from_slice(&0xCAFE_BABEu32.to_be_bytes());
        fat[4..8].copy_from_slice(&2u32.to_be_bytes());
        fat[8..12].copy_from_slice(&0x0100_0007u32.to_be_bytes());
        fat[28..32].copy_from_slice(&0x0100_000Cu32.to_be_bytes());
        assert_eq!(detect_macho_arch_from_bytes(&fat), CpuArch::Universal);
    }

    #[test]
    fn extracts_multiple_au_components() {
        let mut comp1 = plist::Dictionary::new();
        comp1.insert("type".into(), Value::String("aufx".into()));
        comp1.insert("subtype".into(), Value::String("Cmp1".into()));
        comp1.insert("manufacturer".into(), Value::String("Test".into()));
        comp1.insert("name".into(), Value::String("Vendor: Comp One".into()));

        let mut comp2 = plist::Dictionary::new();
        comp2.insert("type".into(), Value::String("aufx".into()));
        comp2.insert("subtype".into(), Value::String("Cmp2".into()));
        comp2.insert("manufacturer".into(), Value::String("Test".into()));
        comp2.insert("name".into(), Value::String("Vendor: Comp Two".into()));

        let mut root = plist::Dictionary::new();
        root.insert(
            "AudioComponents".into(),
            Value::Array(vec![Value::Dictionary(comp1), Value::Dictionary(comp2)]),
        );

        let metas = extract_au_components_meta(Some(&root));
        assert_eq!(metas.len(), 2);
        assert_eq!(metas[0].1.as_deref(), Some("Comp One"));
        assert_eq!(metas[1].1.as_deref(), Some("Comp Two"));
    }

    #[test]
    fn classifies_drm_vs_portable() {
        assert_eq!(
            classify_portability(
                "Kontakt 7",
                "com.native-instruments.Kontakt7",
                None,
                Path::new("/Library/Audio/Plug-Ins/VST3/Kontakt 7.vst3")
            ),
            PortabilityClass::DrmHelper {
                helper_name: "Native Access".to_string()
            }
        );

        assert_eq!(
            classify_portability(
                "Vital",
                "audio.vital.synth",
                Some("Vital Audio"),
                Path::new("/Library/Audio/Plug-Ins/VST3/Vital.vst3")
            ),
            PortabilityClass::Portable
        );
    }
}
