use audoka_core::{PluginFormat, ProjectPluginRef, ProjectRecord, ProjectSampleRef};
use flate2::bufread::GzDecoder;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};
use thiserror::Error;
use walkdir::WalkDir;

#[derive(Debug, Error)]
pub enum AlsError {
    #[error("failed to open .als file {path}: {source}")]
    OpenFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to decompress/read .als file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse XML in {path}: {source}")]
    XmlParse {
        path: PathBuf,
        source: quick_xml::Error,
    },
}

/// Discovers `.als` Live Set files under `roots`, ignoring Ableton's auto-`Backup` folders.
pub fn discover_als_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                !(e.file_type().is_dir()
                    && (name == "Backup"
                        || name == "Factory Packs"
                        || name == "User Library"
                        || name.starts_with('.')))
            })
            .filter_map(Result::ok)
        {
            if entry.file_type().is_file() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("als")
                    && seen.insert(path.to_path_buf())
                {
                    found.push(path.to_path_buf());
                }
            }
        }
    }

    found.sort();
    found
}

/// Parses multiple `.als` files in parallel using Rayon.
pub fn parse_als_files_parallel(paths: &[PathBuf]) -> Vec<ProjectRecord> {
    let mut records: Vec<ProjectRecord> = paths
        .par_iter()
        .filter_map(|path| parse_als_file(path).ok())
        .collect();
    records.sort_by(|a, b| a.path.cmp(&b.path));
    records
}

/// Streams and parses a single `.als` file (gzip-compressed or raw XML) into a `ProjectRecord`.
pub fn parse_als_file(path: &Path) -> Result<ProjectRecord, AlsError> {
    let file = File::open(path).map_err(|source| AlsError::OpenFile {
        path: path.to_path_buf(),
        source,
    })?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let prefix = reader.fill_buf().map_err(|source| AlsError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    let is_gzip = prefix.len() >= 2 && prefix[0] == 0x1f && prefix[1] == 0x8b;

    if is_gzip {
        let gz = BufReader::with_capacity(64 * 1024, GzDecoder::new(reader));
        parse_als_reader(path, gz)
    } else {
        parse_als_reader(path, reader)
    }
}

pub fn parse_als_xml_str(path: &Path, xml: &str) -> Result<ProjectRecord, AlsError> {
    parse_als_reader(path, Cursor::new(xml.as_bytes()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelativePathKind {
    ProjectLocal,
    Other(i32),
}

impl RelativePathKind {
    fn from_code(code: i32) -> Self {
        match code {
            3 => RelativePathKind::ProjectLocal,
            other => RelativePathKind::Other(other),
        }
    }
}

#[derive(Debug, Default)]
struct AuBuilder {
    name: Option<String>,
    vendor: Option<String>,
    comp_type: Option<String>,
    comp_subtype: Option<String>,
    comp_mfr: Option<String>,
}

#[derive(Debug, Default)]
struct Vst3Builder {
    name: Option<String>,
    vendor: Option<String>,
    uid_fields: [Option<String>; 4],
    in_uid: bool,
}

#[derive(Debug, Default)]
struct Vst2Builder {
    name: Option<String>,
    unique_id: Option<String>,
}

#[derive(Debug, Default)]
struct SampleBuilder {
    in_file_ref: bool,
    path: Option<String>,
    relative_path: Option<String>,
    relative_path_kind: Option<RelativePathKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveBlock {
    None,
    Au,
    Vst3,
    Vst2,
    SampleRef,
}

struct AlsParserState {
    project_dir: PathBuf,
    project_name: String,
    ableton_creator: Option<String>,
    plugins: Vec<ProjectPluginRef>,
    seen_plugins: HashSet<(PluginFormat, String, String)>,
    samples: Vec<ProjectSampleRef>,
    seen_samples: HashSet<PathBuf>,
    block: ActiveBlock,
    au: AuBuilder,
    vst3: Vst3Builder,
    vst2: Vst2Builder,
    sample: SampleBuilder,
}

impl AlsParserState {
    fn new(path: &Path) -> Self {
        Self {
            project_dir: path.parent().unwrap_or_else(|| Path::new("")).to_path_buf(),
            project_name: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".to_string()),
            ableton_creator: None,
            plugins: Vec::new(),
            seen_plugins: HashSet::new(),
            samples: Vec::new(),
            seen_samples: HashSet::new(),
            block: ActiveBlock::None,
            au: AuBuilder::default(),
            vst3: Vst3Builder::default(),
            vst2: Vst2Builder::default(),
            sample: SampleBuilder::default(),
        }
    }

    fn handle_open(&mut self, e: &BytesStart<'_>) {
        let tag = e.name();
        let tag = tag.as_ref();
        match tag {
            b"Ableton" => {
                if let Some(creator) = attr_value(e, b"Creator") {
                    self.ableton_creator = Some(creator);
                }
            }
            b"AuPluginInfo" => {
                self.block = ActiveBlock::Au;
                self.au = AuBuilder::default();
            }
            b"Vst3PluginInfo" => {
                self.block = ActiveBlock::Vst3;
                self.vst3 = Vst3Builder::default();
            }
            b"VstPluginInfo" => {
                self.block = ActiveBlock::Vst2;
                self.vst2 = Vst2Builder::default();
            }
            b"SampleRef" => {
                self.block = ActiveBlock::SampleRef;
                self.sample = SampleBuilder::default();
            }
            _ => match self.block {
                ActiveBlock::Au => match tag {
                    b"Name" => self.au.name = attr_value(e, b"Value"),
                    b"Manufacturer" => self.au.vendor = attr_value(e, b"Value"),
                    b"ComponentType" => self.au.comp_type = attr_value(e, b"Value"),
                    b"ComponentSubType" => self.au.comp_subtype = attr_value(e, b"Value"),
                    b"ComponentManufacturer" => self.au.comp_mfr = attr_value(e, b"Value"),
                    _ => {}
                },
                ActiveBlock::Vst3 => match tag {
                    b"Name" => self.vst3.name = attr_value(e, b"Value"),
                    b"VendorName" | b"Manufacturer" => self.vst3.vendor = attr_value(e, b"Value"),
                    b"Uid" => self.vst3.in_uid = true,
                    b"Fields.0" if self.vst3.in_uid => {
                        self.vst3.uid_fields[0] = attr_value(e, b"Value")
                    }
                    b"Fields.1" if self.vst3.in_uid => {
                        self.vst3.uid_fields[1] = attr_value(e, b"Value")
                    }
                    b"Fields.2" if self.vst3.in_uid => {
                        self.vst3.uid_fields[2] = attr_value(e, b"Value")
                    }
                    b"Fields.3" if self.vst3.in_uid => {
                        self.vst3.uid_fields[3] = attr_value(e, b"Value")
                    }
                    _ => {}
                },
                ActiveBlock::Vst2 => match tag {
                    b"PlugName" | b"Name" if self.vst2.name.is_none() => {
                        self.vst2.name = attr_value(e, b"Value");
                    }
                    b"UniqueId" => self.vst2.unique_id = attr_value(e, b"Value"),
                    _ => {}
                },
                ActiveBlock::SampleRef => match tag {
                    b"FileRef" => self.sample.in_file_ref = true,
                    b"Path" if self.sample.in_file_ref => {
                        self.sample.path = attr_value(e, b"Value")
                    }
                    b"RelativePath" if self.sample.in_file_ref => {
                        self.sample.relative_path = attr_value(e, b"Value")
                    }
                    b"RelativePathType" if self.sample.in_file_ref => {
                        self.sample.relative_path_kind = attr_value(e, b"Value")
                            .and_then(|v| v.parse::<i32>().ok())
                            .map(RelativePathKind::from_code);
                    }
                    _ => {}
                },
                ActiveBlock::None => {}
            },
        }
    }

    fn handle_end(&mut self, tag: &[u8]) {
        match tag {
            b"AuPluginInfo" if self.block == ActiveBlock::Au => {
                if let Some(name) = self.au.name.take().filter(|s| !s.is_empty()) {
                    let id = format_au_id(
                        self.au.comp_type.as_deref(),
                        self.au.comp_subtype.as_deref(),
                        self.au.comp_mfr.as_deref(),
                    );
                    if self.seen_plugins.insert((PluginFormat::Au, id.clone(), name.clone())) {
                        self.plugins.push(ProjectPluginRef {
                            name,
                            format: PluginFormat::Au,
                            identifier: id,
                            vendor: self.au.vendor.take(),
                        });
                    }
                }
                self.au = AuBuilder::default();
                self.block = ActiveBlock::None;
            }
            b"Vst3PluginInfo" if self.block == ActiveBlock::Vst3 => {
                if let Some(name) = self.vst3.name.take().filter(|s| !s.is_empty()) {
                    let id = format_vst3_uid(&self.vst3.uid_fields);
                    if self
                        .seen_plugins
                        .insert((PluginFormat::Vst3, id.clone(), name.clone()))
                    {
                        self.plugins.push(ProjectPluginRef {
                            name,
                            format: PluginFormat::Vst3,
                            identifier: id,
                            vendor: self.vst3.vendor.take(),
                        });
                    }
                }
                self.vst3 = Vst3Builder::default();
                self.block = ActiveBlock::None;
            }
            b"Uid" if self.block == ActiveBlock::Vst3 => {
                self.vst3.in_uid = false;
            }
            b"VstPluginInfo" if self.block == ActiveBlock::Vst2 => {
                if let Some(name) = self.vst2.name.take().filter(|s| !s.is_empty()) {
                    let id = self.vst2.unique_id.take().unwrap_or_default();
                    if self
                        .seen_plugins
                        .insert((PluginFormat::Vst2, id.clone(), name.clone()))
                    {
                        self.plugins.push(ProjectPluginRef {
                            name,
                            format: PluginFormat::Vst2,
                            identifier: id,
                            vendor: None,
                        });
                    }
                }
                self.vst2 = Vst2Builder::default();
                self.block = ActiveBlock::None;
            }
            b"FileRef" if self.block == ActiveBlock::SampleRef => {
                self.sample.in_file_ref = false;
            }
            b"SampleRef" if self.block == ActiveBlock::SampleRef => {
                if let Some(sample_ref) = finalize_sample(&self.sample, &self.project_dir) {
                    if self.seen_samples.insert(sample_ref.path.clone()) {
                        self.samples.push(sample_ref);
                    }
                }
                self.sample = SampleBuilder::default();
                self.block = ActiveBlock::None;
            }
            _ => {}
        }
    }

    fn finish(self, path: &Path) -> ProjectRecord {
        ProjectRecord {
            name: self.project_name,
            path: path.to_path_buf(),
            ableton_creator: self.ableton_creator,
            plugins: self.plugins,
            samples: self.samples,
        }
    }
}

fn parse_als_reader<R: BufRead>(path: &Path, reader: R) -> Result<ProjectRecord, AlsError> {
    let mut xml_reader = Reader::from_reader(reader);
    let mut state = AlsParserState::new(path);
    let mut buf = Vec::with_capacity(4096);

    loop {
        match xml_reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                state.handle_open(e);
            }
            Ok(Event::End(ref e)) => {
                state.handle_end(e.name().as_ref());
            }
            Ok(Event::Eof) => break,
            Err(source) => {
                return Err(AlsError::XmlParse {
                    path: path.to_path_buf(),
                    source,
                })
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(state.finish(path))
}

fn finalize_sample(sample: &SampleBuilder, project_dir: &Path) -> Option<ProjectSampleRef> {
    let rel_is_project_local = sample.relative_path_kind == Some(RelativePathKind::ProjectLocal)
        && sample
            .relative_path
            .as_deref()
            .map(|r| !r.is_empty() && !r.starts_with(".."))
            .unwrap_or(false);

    if rel_is_project_local {
        let rel = sample.relative_path.as_deref().unwrap_or_default();
        let resolved = if project_dir.as_os_str().is_empty() {
            PathBuf::from(rel)
        } else {
            project_dir.join(rel)
        };
        return Some(ProjectSampleRef {
            path: resolved,
            is_external: false,
        });
    }

    let raw_path = sample
        .path
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| sample.relative_path.as_deref().filter(|s| !s.is_empty()))?;

    let path = PathBuf::from(raw_path);
    let inside_project = if path.is_absolute() {
        !project_dir.as_os_str().is_empty() && path.starts_with(project_dir)
    } else {
        false
    };

    Some(ProjectSampleRef {
        path,
        is_external: !inside_project,
    })
}

fn format_au_id(
    comp_type: Option<&str>,
    comp_subtype: Option<&str>,
    comp_mfr: Option<&str>,
) -> String {
    match (comp_type, comp_subtype, comp_mfr) {
        (Some(t), Some(s), Some(m)) => format!("{}:{}:{}", t, s, m),
        _ => String::new(),
    }
}

fn format_vst3_uid(fields: &[Option<String>; 4]) -> String {
    if fields.iter().all(Option::is_some) {
        format!(
            "{}:{}:{}:{}",
            fields[0].as_deref().unwrap_or_default(),
            fields[1].as_deref().unwrap_or_default(),
            fields[2].as_deref().unwrap_or_default(),
            fields[3].as_deref().unwrap_or_default()
        )
    } else {
        String::new()
    }
}

fn attr_value(e: &BytesStart<'_>, key: &[u8]) -> Option<String> {
    e.attributes()
        .filter_map(Result::ok)
        .find(|a| a.key.as_ref() == key)
        .map(|a| String::from_utf8_lossy(&a.value).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn parses_gzipped_als_plugins_and_samples() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Ableton MajorVersion="5" MinorVersion="12.0_12100" Creator="Ableton Live 12.1">
  <LiveSet>
    <Tracks>
      <MidiTrack>
        <DeviceChain>
          <Devices>
            <AuPluginDevice>
              <PluginDesc>
                <AuPluginInfo>
                  <Name Value="FabFilter Pro-Q 3" />
                  <Manufacturer Value="FabFilter" />
                  <ComponentType Value="1635083896" />
                  <ComponentSubType Value="1179726704" />
                  <ComponentManufacturer Value="1178681926" />
                </AuPluginInfo>
              </PluginDesc>
            </AuPluginDevice>
            <PluginDevice>
              <PluginDesc>
                <Vst3PluginInfo>
                  <Name Value="Serum" />
                  <Uid>
                    <Fields.0 Value="100" />
                    <Fields.1 Value="200" />
                    <Fields.2 Value="300" />
                    <Fields.3 Value="400" />
                  </Uid>
                </Vst3PluginInfo>
              </PluginDesc>
            </PluginDevice>
          </Devices>
        </DeviceChain>
      </MidiTrack>
      <AudioTrack>
        <SampleRef>
          <FileRef>
            <RelativePathType Value="3" />
            <RelativePath Value="Samples/Imported/kick.wav" />
            <Path Value="/Users/me/Music/MySong Project/Samples/Imported/kick.wav" />
          </FileRef>
        </SampleRef>
        <SampleRef>
          <FileRef>
            <RelativePathType Value="6" />
            <Path Value="/Users/me/Downloads/uncollected_snare.wav" />
          </FileRef>
        </SampleRef>
      </AudioTrack>
    </Tracks>
  </LiveSet>
</Ableton>"#;

        let dir = std::env::temp_dir().join("audoka_als_test");
        let project_dir = dir.join("MySong Project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let als_path = project_dir.join("MySong.als");

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(xml.as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();
        std::fs::write(&als_path, compressed).unwrap();

        let record = parse_als_file(&als_path).expect("parse gzipped als");
        assert_eq!(record.ableton_creator.as_deref(), Some("Ableton Live 12.1"));
        assert_eq!(record.plugins.len(), 2);
        assert_eq!(record.plugins[0].format, PluginFormat::Au);
        assert_eq!(record.plugins[0].name, "FabFilter Pro-Q 3");
        assert_eq!(record.plugins[1].format, PluginFormat::Vst3);
        assert_eq!(record.plugins[1].identifier, "100:200:300:400");

        assert_eq!(record.samples.len(), 2);
        assert!(!record.samples[0].is_external);
        assert!(record.samples[1].is_external);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
