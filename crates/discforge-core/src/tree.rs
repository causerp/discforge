//! Filesystem listing and extraction for every container opticaldiscs can read.
//!
//! This is the file-oriented side of discforge: `list`, folder extraction and
//! ZIP export all use the same traversal so the two outputs stay identical.

use crate::error::{Error, Result};
use crate::progress::{ProgressHandle, ProgressStage, ProgressUnit};
use opticaldiscs::browse::entry::EntryType;
use opticaldiscs::browse::filesystem::Filesystem;
use opticaldiscs::browse::open_disc_filesystem;
use opticaldiscs::detect::DiscImageInfo;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Clone, Debug)]
pub struct TreeEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub symlink_target: Option<String>,
}

fn fs_error(e: opticaldiscs::browse::filesystem::FilesystemError) -> Error {
    Error::Parse(format!("filesystem: {e}"))
}

struct OpenedFs {
    fs: Box<dyn Filesystem>,
    _temp: Option<tempfile::TempDir>,
}

fn open_fs(path: &Path, progress: &ProgressHandle) -> Result<OpenedFs> {
    let info = DiscImageInfo::open(path).map_err(|e| Error::Parse(format!("disc: {e}")))?;
    match open_disc_filesystem(&info) {
        Ok(fs) => Ok(OpenedFs { fs, _temp: None }),
        Err(first) => {
            // A CHD DVD (Wii/GameCube/PS2/Xbox) is a flat 2048 image; opticaldiscs
            // may recognise the CHD but not the nested game filesystem. Extract
            // to a temporary ISO and retry the normal filesystem probe.
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("chd"))
                && let Ok(chd) =
                    libchdman_rs::Chd::open(path.to_str().unwrap_or_default(), false, None)
                && chd.info().map(|i| i.is_dvd).unwrap_or(false)
            {
                let dir = tempfile::tempdir()?;
                let iso = dir.path().join("image.iso");
                let total = chd.logical_bytes();
                let p = progress.clone();
                let cancel = {
                    let p = p.clone();
                    move || p.is_cancelled()
                };
                let mut report = |done: u64| {
                    p.update(
                        ProgressStage::Reading,
                        done,
                        Some(total),
                        ProgressUnit::Bytes,
                    );
                };
                libchdman_rs::dvd::extract_to_iso_cancellable(path, &iso, &mut report, &cancel)
                    .map_err(|e| Error::Parse(format!("CHD DVD extract: {e:?}")))?;
                let info =
                    DiscImageInfo::open(&iso).map_err(|e| Error::Parse(format!("disc: {e}")))?;
                let fs = open_disc_filesystem(&info).map_err(fs_error)?;
                return Ok(OpenedFs {
                    fs,
                    _temp: Some(dir),
                });
            }
            Err(fs_error(first))
        }
    }
}

fn walk(
    fs: &mut dyn Filesystem,
    dir: &opticaldiscs::browse::entry::FileEntry,
    out: &mut Vec<TreeEntry>,
) -> Result<()> {
    let children = fs.list_directory(dir).map_err(fs_error)?;
    for child in children {
        let rel = child.path.trim_start_matches('/').to_string();
        match child.entry_type {
            EntryType::Directory => {
                out.push(TreeEntry {
                    path: rel,
                    is_dir: true,
                    size: 0,
                    symlink_target: None,
                });
                walk(fs, &child, out)?;
            }
            EntryType::File => out.push(TreeEntry {
                path: rel,
                is_dir: false,
                size: child.size,
                symlink_target: child.symlink_target.clone(),
            }),
        }
    }
    Ok(())
}

pub fn list(path: &Path) -> Result<Vec<TreeEntry>> {
    let progress = ProgressHandle::silent();
    let mut opened = open_fs(path, &progress)?;
    let root = opened.fs.root().map_err(fs_error)?;
    let mut out = Vec::new();
    walk(&mut *opened.fs, &root, &mut out)?;
    Ok(out)
}

/// Validate and normalize a disc-relative path. Rejects traversal and absolute
/// prefixes so a hostile image cannot write outside the destination.
fn relative_path(path: &str) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for comp in Path::new(path.trim_start_matches('/')).components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Error::Invalid(format!(
                    "unsafe path in disc filesystem: {path}"
                )));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(Error::Invalid(format!(
            "empty path in disc filesystem: {path}"
        )));
    }
    Ok(out)
}

fn ensure_new(path: &Path, overwrite: bool) -> Result<()> {
    match path.symlink_metadata() {
        Ok(meta) => {
            if !overwrite {
                return Err(Error::Invalid(format!(
                    "refusing to overwrite {} (use --overwrite)",
                    path.display()
                )));
            }
            if meta.is_dir() {
                return Err(Error::Invalid(format!(
                    "refusing to replace directory {} with a file",
                    path.display()
                )));
            }
            std::fs::remove_file(path)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

pub fn extract(
    path: &Path,
    dest: &Path,
    overwrite: bool,
    progress: &ProgressHandle,
) -> Result<u64> {
    let entries = list(path)?;
    let total = entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.size)
        .sum::<u64>();
    progress.update(ProgressStage::Scanning, 0, Some(total), ProgressUnit::Bytes);
    let mut opened = open_fs(path, progress)?;
    let root = opened.fs.root().map_err(fs_error)?;
    fs::create_dir_all(dest)?;
    let mut count = 0u64;
    let mut done = 0u64;
    extract_dir(
        &mut *opened.fs,
        &root,
        dest,
        overwrite,
        &mut count,
        &mut done,
        total,
        progress,
    )?;
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
fn extract_dir(
    fs: &mut dyn Filesystem,
    dir: &opticaldiscs::browse::entry::FileEntry,
    dest: &Path,
    overwrite: bool,
    count: &mut u64,
    done: &mut u64,
    total: u64,
    progress: &ProgressHandle,
) -> Result<()> {
    progress.check_cancelled()?;
    let children = fs.list_directory(dir).map_err(fs_error)?;
    for child in children {
        let rel = relative_path(&child.path)?;
        let target = dest.join(&rel);
        match child.entry_type {
            EntryType::Directory => {
                fs::create_dir_all(&target)?;
                *count += 1;
                extract_dir(fs, &child, dest, overwrite, count, done, total, progress)?;
            }
            EntryType::File => {
                ensure_new(&target, overwrite)?;
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                if let Some(link) = child.symlink_target.as_deref() {
                    make_symlink(link, &target, overwrite)?;
                } else {
                    let mut out = BufWriter::new(File::create(&target)?);
                    copy_file(fs, &child, &mut out, done, total, progress)?;
                }
                *count += 1;
            }
        }
    }
    Ok(())
}

fn copy_file(
    fs: &mut dyn Filesystem,
    entry: &opticaldiscs::browse::entry::FileEntry,
    out: &mut dyn Write,
    done: &mut u64,
    total: u64,
    progress: &ProgressHandle,
) -> Result<()> {
    const CHUNK: usize = 1024 * 1024;
    let mut offset = 0u64;
    while offset < entry.size {
        progress.check_cancelled()?;
        let take = ((entry.size - offset) as usize).min(CHUNK);
        let data = fs.read_file_range(entry, offset, take).map_err(fs_error)?;
        if data.is_empty() {
            break;
        }
        out.write_all(&data)?;
        offset += data.len() as u64;
        *done += data.len() as u64;
        progress.update(
            ProgressStage::Extracting,
            *done,
            Some(total),
            ProgressUnit::Bytes,
        );
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &str, path: &Path, overwrite: bool) -> Result<()> {
    use std::os::unix::fs::symlink;
    if path.exists() || path.symlink_metadata().is_ok() {
        if !overwrite {
            return Err(Error::Invalid(format!(
                "refusing to overwrite {} (use --overwrite)",
                path.display()
            )));
        }
        let _ = fs::remove_file(path);
    }
    symlink(target, path)?;
    Ok(())
}

#[cfg(not(unix))]
fn make_symlink(target: &str, path: &Path, overwrite: bool) -> Result<()> {
    ensure_new(path, overwrite)?;
    std::fs::write(path, target.as_bytes())?;
    Ok(())
}

pub fn write_zip(
    path: &Path,
    zip_path: &Path,
    overwrite: bool,
    progress: &ProgressHandle,
) -> Result<u64> {
    ensure_new(zip_path, overwrite)?;
    let entries = list(path)?;
    let total = entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.size)
        .sum::<u64>();
    progress.update(ProgressStage::Scanning, 0, Some(total), ProgressUnit::Bytes);
    let mut opened = open_fs(path, progress)?;
    let root = opened.fs.root().map_err(fs_error)?;
    let file = File::create(zip_path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644)
        // Blu-ray/dual-layer images routinely exceed 4 GiB; always emit
        // ZIP64 records for file entries so large members are never rejected.
        .large_file(true);
    let dir_options = SimpleFileOptions::default().unix_permissions(0o755);
    let mut count = 0u64;
    let mut done = 0u64;
    zip_dir(
        &mut *opened.fs,
        &root,
        &mut zip,
        options,
        dir_options,
        &mut count,
        &mut done,
        total,
        progress,
    )?;
    progress.update(
        ProgressStage::Zipping,
        total,
        Some(total),
        ProgressUnit::Bytes,
    );
    zip.finish()
        .map_err(|e| Error::Parse(format!("zip: {e}")))?;
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
fn zip_dir(
    fs: &mut dyn Filesystem,
    dir: &opticaldiscs::browse::entry::FileEntry,
    zip: &mut ZipWriter<File>,
    file_options: SimpleFileOptions,
    dir_options: SimpleFileOptions,
    count: &mut u64,
    done: &mut u64,
    total: u64,
    progress: &ProgressHandle,
) -> Result<()> {
    progress.check_cancelled()?;
    let children = fs.list_directory(dir).map_err(fs_error)?;
    for child in children {
        let rel = relative_path(&child.path)?;
        let name = rel.to_string_lossy().replace('\\', "/");
        match child.entry_type {
            EntryType::Directory => {
                zip.add_directory(format!("{name}/"), dir_options)
                    .map_err(|e| Error::Parse(format!("zip directory: {e}")))?;
                *count += 1;
                zip_dir(
                    fs,
                    &child,
                    zip,
                    file_options,
                    dir_options,
                    count,
                    done,
                    total,
                    progress,
                )?;
            }
            EntryType::File => {
                if let Some(link) = child.symlink_target.as_deref() {
                    zip.add_symlink(&name, link, file_options)
                        .map_err(|e| Error::Parse(format!("zip symlink: {e}")))?;
                } else {
                    zip.start_file(&name, file_options)
                        .map_err(|e| Error::Parse(format!("zip file: {e}")))?;
                    copy_file(fs, &child, zip, done, total, progress)?;
                    progress.update(
                        ProgressStage::Zipping,
                        *done,
                        Some(total),
                        ProgressUnit::Bytes,
                    );
                }
                *count += 1;
            }
        }
    }
    Ok(())
}

pub fn print_tree(entries: &[TreeEntry]) {
    for e in entries {
        let suffix = if e.is_dir {
            "/".to_string()
        } else if let Some(link) = &e.symlink_target {
            format!(" -> {link}")
        } else {
            format!("  [{} B]", e.size)
        };
        println!("{}{}", e.path, suffix);
    }
}
