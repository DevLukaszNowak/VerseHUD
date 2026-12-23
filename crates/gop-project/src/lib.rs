mod archive;
mod document;
mod media;
mod storage;

use document::{Composition, Source};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MIB: usize = 1024 * 1024;
const ARCHIVE: usize = 64 * MIB;
const TOTAL: usize = 128 * MIB;
const COUNT: usize = 128;
const PIXELS: usize = 32_000_000;
const COMPOSITION: &str = "composition.json";
const MANIFEST: &str = "manifest.json";
const PREVIEW: &str = "preview.png";

type Files = BTreeMap<String, Vec<u8>>;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Info {
    pub title: String,
    pub author: String,
    pub license: String,
    pub description: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FileType {
    Json,
    Png,
    Jpeg,
    Ttf,
    Otf,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub size: usize,
    pub sha256: String,
    #[serde(rename = "type")]
    pub file_type: FileType,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub version: [u32; 2],
    pub kind: String,
    pub title: String,
    pub author: String,
    pub license: String,
    pub description: String,
    pub files: Vec<Entry>,
}

#[derive(Debug)]
pub struct Report {
    pub manifest: Manifest,
    pub archive_size: usize,
}

#[derive(Clone, Debug)]
pub struct Asset {
    pub file_type: FileType,
    pub bytes: Arc<[u8]>,
}

#[derive(Debug)]
pub struct Project {
    pub json: String,
    pub assets: BTreeMap<String, Asset>,
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

fn check(valid: bool, message: &'static str) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(invalid(message))
    }
}

fn asset_path(path: &str) -> bool {
    path.strip_prefix("assets/").is_some_and(|s| {
        (1..=255).contains(&s.len())
            && s != "."
            && !s.contains("..")
            && s.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
            })
    })
}

fn path_limit(path: &str) -> Result<usize> {
    match path {
        COMPOSITION | MANIFEST => Ok(MIB),
        PREVIEW => Ok(16 * MIB),
        _ if asset_path(path) => Ok(16 * MIB),
        _ => Err(invalid("invalid package name")),
    }
}

fn references(doc: &Composition) -> BTreeSet<&str> {
    doc.assets.values().map(String::as_str).collect()
}

fn local(dir: &Path, source: Source) -> Result<(Composition, Files)> {
    let root = storage::directory(dir)?;
    let mut json = storage::project_file(&root, COMPOSITION, MIB)?;
    let doc = document::parse(&mut json, source)?;
    check(json.len() <= MIB, "composition too large")?;
    let mut remaining = TOTAL - json.len();
    let mut files = Files::from([(COMPOSITION.to_owned(), json)]);
    for name in references(&doc).into_iter().chain([PREVIEW]) {
        let data = match storage::project_file(&root, name, remaining.min(path_limit(name)?)) {
            Err(e) if name == PREVIEW && e.kind() == ErrorKind::NotFound => continue,
            result => result?,
        };
        check(files.len() < COUNT - 1, "too many project files")?;
        remaining -= data.len();
        files.insert(name.to_owned(), data);
    }
    Ok((doc, files))
}

fn detect(path: &str, bytes: &[u8], pixels: &mut usize) -> Result<FileType> {
    if path == COMPOSITION {
        return Ok(FileType::Json);
    }
    let kind = media::detect(bytes, pixels)?;
    check(
        path != PREVIEW || kind == FileType::Png,
        "expected PNG preview",
    )?;
    Ok(kind)
}

pub fn open(project_dir: impl AsRef<Path>) -> Result<Project> {
    let (doc, files) = local(project_dir.as_ref(), Source::Local)?;
    assemble(doc, files)
}

fn assemble(doc: Composition, mut files: Files) -> Result<Project> {
    let json = String::from_utf8(
        files
            .remove(COMPOSITION)
            .ok_or_else(|| invalid("missing composition"))?,
    )
    .map_err(|_| invalid("invalid UTF-8"))?;
    let mut pixels = PIXELS;
    let mut assets = BTreeMap::new();
    for (name, data) in files {
        if name == MANIFEST {
            continue;
        }
        let file_type = detect(&name, &data, &mut pixels)?;
        let bytes = data.into();
        assets.insert(name, Asset { file_type, bytes });
    }
    let mut project = Project {
        json,
        assets: BTreeMap::new(),
    };
    for (id, name) in doc.assets {
        let asset = assets.get(&name).ok_or_else(|| invalid("missing asset"))?;
        project.assets.insert(id, asset.clone());
    }
    Ok(project)
}

fn entries(files: &Files) -> Result<Vec<Entry>> {
    let mut pixels = PIXELS;
    files
        .iter()
        .map(|(name, data)| {
            Ok(Entry {
                path: name.clone(),
                size: data.len(),
                file_type: detect(name, data, &mut pixels)?,
                sha256: format!("{:x}", Sha256::digest(data)),
            })
        })
        .collect()
}

pub fn export(
    project_dir: impl AsRef<Path>,
    target: impl AsRef<Path>,
    info: &Info,
) -> Result<Report> {
    let (doc, mut files) = local(project_dir.as_ref(), Source::Export)?;
    check(
        !document::has_path(&serde_json::to_value(info)?),
        "absolute path in metadata",
    )?;
    let manifest = Manifest {
        format: "gop-package".into(),
        version: [1, 0],
        kind: doc.kind,
        title: info.title.clone(),
        author: info.author.clone(),
        license: info.license.clone(),
        description: info.description.clone(),
        files: entries(&files)?,
    };
    let data = serde_json::to_vec(&manifest)?;
    check(
        data.len() <= MIB && files.values().map(Vec::len).sum::<usize>() + data.len() <= TOTAL,
        "package too large",
    )?;
    files.insert(MANIFEST.into(), data);
    let bytes = archive::pack(&files)?;
    storage::publish(target.as_ref(), &bytes)?;
    Ok(Report {
        manifest,
        archive_size: bytes.len(),
    })
}

fn verify(path: &Path) -> Result<(Manifest, Files)> {
    let mut files = archive::unpack(&storage::archive(path)?)?;
    let data = files
        .remove(MANIFEST)
        .ok_or_else(|| invalid("missing manifest"))?;
    let value = document::json(&data)?;
    check(!document::has_path(&value), "absolute path in manifest")?;
    let mut manifest: Manifest = serde_json::from_value(value)?;
    check(
        manifest.format == "gop-package" && manifest.version == [1, 0],
        "unsupported manifest",
    )?;
    let doc = document::parse(
        files
            .get_mut(COMPOSITION)
            .ok_or_else(|| invalid("missing composition"))?,
        Source::Package,
    )?;
    check(manifest.kind == doc.kind, "composition kind mismatch")?;
    let paths = references(&doc);
    check(
        paths.iter().all(|name| files.contains_key(*name))
            && files.keys().all(|name| {
                matches!(name.as_str(), COMPOSITION | PREVIEW) || paths.contains(name.as_str())
            }),
        "asset set mismatch",
    )?;
    manifest.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    check(
        manifest.files == entries(&files)?,
        "manifest mismatch (SHA-256 verifies integrity only, not authorship)",
    )?;
    Ok((manifest, files))
}

pub fn inspect(archive: impl AsRef<Path>) -> Result<Manifest> {
    Ok(verify(archive.as_ref())?.0)
}

pub fn import(archive: impl AsRef<Path>, library_dir: impl AsRef<Path>) -> Result<PathBuf> {
    import_checked(archive, library_dir, |_| Ok(()))
}

/// Installs the project only if the caller accepts its content.
pub fn import_checked(
    archive: impl AsRef<Path>,
    library_dir: impl AsRef<Path>,
    accept: impl FnOnce(&Project) -> Result<()>,
) -> Result<PathBuf> {
    let (manifest, files) = verify(archive.as_ref())?;
    let mut json = files
        .get(COMPOSITION)
        .cloned()
        .ok_or_else(|| invalid("missing composition"))?;
    let doc = document::parse(&mut json, Source::Package)?;
    accept(&assemble(doc, files.clone())?)?;
    storage::install(library_dir.as_ref(), &manifest.title, files)
}
