//! `fs.*`: directory browsing (the "add project" picker, an agent's Files panel) and file
//! transfer in chunks over the WebSocket, so it works the same for peers (`fs.read`,
//! `fs.upload`, `fs.uploadCancel`).

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use coocoo_proto::{ApiError, ApiResult, FsEntry};
use serde::{Deserialize, Serialize};

/// Largest chunk `fs.read` returns and `fs.upload` accepts (decoded bytes). Base64 makes the
/// frame ~5.4 MiB, well under the 16 MiB WebSocket frame limit of daemons and peer links.
const MAX_CHUNK: usize = 4 << 20;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub entries: Vec<FsEntry>,
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Expand a leading `~`; relative paths are taken relative to the home directory.
pub(crate) fn expand(path: &str) -> PathBuf {
    let path = path.trim();
    let expanded = if path.is_empty() || path == "~" {
        home()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(path)
    };
    if expanded.is_absolute() { expanded } else { home().join(expanded) }
}

/// An io error with the path it concerns.
fn io_err(err: std::io::Error, path: &Path) -> ApiError {
    let mut e = ApiError::from(err);
    e.message = format!("{}: {}", path.display(), e.message);
    e
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> ApiResult<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?
}

/// List a directory: directories first, then files, each case-insensitively by name; hidden
/// (dot) entries only with `hidden`.
pub(crate) async fn list(path: Option<&str>, hidden: bool) -> ApiResult<Listing> {
    let dir = expand(path.unwrap_or(""));
    blocking(move || list_blocking(&dir, hidden)).await
}

fn list_blocking(dir: &Path, hidden: bool) -> ApiResult<Listing> {
    let dir = std::fs::canonicalize(dir).map_err(|_| ApiError::not_found(format!("directory {}", dir.display())))?;
    if !dir.is_dir() {
        return Err(ApiError::invalid(format!("{} is not a directory", dir.display())));
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| io_err(e, &dir))?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        // Follow symlinks so linked directories are browsable.
        let meta = std::fs::metadata(&path).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let is_git = is_dir && path.join(".git").exists();
        let size = meta.as_ref().filter(|m| m.is_file()).map(|m| m.len());
        let modified = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok());
        entries.push(FsEntry { name, path: path.to_string_lossy().into_owned(), is_dir, is_git, size, modified });
    }
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase(), e.name.clone()));
    Ok(Listing {
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
        path: dir.to_string_lossy().into_owned(),
        entries,
    })
}

#[derive(Debug, Serialize)]
pub(crate) struct Chunk {
    /// Base64.
    data: String,
    /// The file's size now; a client reading in chunks sees a file that changed meanwhile.
    size: u64,
}

/// Up to `length` (≤ [`MAX_CHUNK`]) bytes of a file from `offset`; empty at or past its end.
pub(crate) async fn read(path: &str, offset: u64, length: Option<usize>) -> ApiResult<Chunk> {
    let path = expand(path);
    let length = length.unwrap_or(MAX_CHUNK).clamp(1, MAX_CHUNK);
    blocking(move || {
        let mut file = File::open(&path).map_err(|e| io_err(e, &path))?;
        let meta = file.metadata().map_err(|e| io_err(e, &path))?;
        if !meta.is_file() {
            return Err(ApiError::invalid(format!("{} is not a file", path.display())));
        }
        let size = meta.len();
        let start = offset.min(size);
        file.seek(SeekFrom::Start(start)).map_err(|e| io_err(e, &path))?;
        let mut buf = Vec::with_capacity(length.min(usize::try_from(size - start).unwrap_or(length)));
        file.take(length as u64).read_to_end(&mut buf).map_err(|e| io_err(e, &path))?;
        Ok(Chunk { data: B64.encode(&buf), size })
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UploadParams {
    path: String,
    offset: u64,
    /// Base64, at most [`MAX_CHUNK`] bytes decoded.
    data: String,
    /// The last chunk: the file takes its place.
    #[serde(default)]
    done: bool,
    /// Replace an existing file (else `conflict`).
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct Uploaded {
    /// Bytes received so far.
    size: u64,
}

/// `path` split into its directory and the hidden partial file the chunks go to until the last.
fn upload_paths(path: &str) -> ApiResult<(PathBuf, PathBuf)> {
    let target = expand(path);
    let name = target.file_name().ok_or_else(|| ApiError::invalid(format!("{} names no file", target.display())))?;
    let mut part_name = std::ffi::OsString::from(".");
    part_name.push(name);
    part_name.push(".coocoo-upload");
    let part = target.with_file_name(part_name);
    Ok((target, part))
}

/// Refuses a target that is a directory, or that exists without `overwrite`.
fn check_target(target: &Path, overwrite: bool) -> ApiResult<Option<std::fs::Metadata>> {
    match std::fs::metadata(target) {
        Ok(m) if m.is_dir() => Err(ApiError::conflict(format!("{} is a directory", target.display()))),
        Ok(_) if !overwrite => Err(ApiError::conflict(format!("{} exists", target.display()))),
        Ok(m) => Ok(Some(m)),
        Err(_) => Ok(None),
    }
}

/// Appends one chunk to the partial file (offset 0 starts it anew); the last chunk renames it
/// over `path`, keeping the permissions of a file it replaces.
pub(crate) async fn upload(p: UploadParams) -> ApiResult<Uploaded> {
    let bytes = B64.decode(p.data.as_bytes()).map_err(|e| ApiError::invalid(format!("data is not base64: {e}")))?;
    if bytes.len() > MAX_CHUNK {
        return Err(ApiError::invalid(format!("chunk over {MAX_CHUNK} bytes")));
    }
    let (target, part) = upload_paths(&p.path)?;
    blocking(move || {
        let interrupted = || {
            let name = target.file_name().unwrap_or_default().to_string_lossy();
            ApiError::conflict(format!("the upload of {name} was interrupted; start it again"))
        };
        let mut file = if p.offset == 0 {
            check_target(&target, p.overwrite)?;
            File::create(&part).map_err(|e| io_err(e, &part))?
        } else {
            let file = OpenOptions::new().append(true).open(&part).map_err(|_| interrupted())?;
            if file.metadata().map_err(|e| io_err(e, &part))?.len() != p.offset {
                return Err(interrupted());
            }
            file
        };
        file.write_all(&bytes).map_err(|e| io_err(e, &part))?;
        let size = p.offset + bytes.len() as u64;
        if p.done {
            file.sync_all().map_err(|e| io_err(e, &part))?;
            drop(file);
            // Checked again: the target may have appeared since the first chunk.
            let replaced = match check_target(&target, p.overwrite) {
                Ok(m) => m,
                Err(err) => {
                    let _ = std::fs::remove_file(&part);
                    return Err(err);
                }
            };
            if let Some(m) = replaced {
                std::fs::set_permissions(&part, m.permissions()).map_err(|e| io_err(e, &part))?;
            }
            std::fs::rename(&part, &target).map_err(|e| io_err(e, &target))?;
        }
        Ok(Uploaded { size })
    })
    .await
}

/// Removes the partial file of an upload that is given up.
pub(crate) async fn upload_cancel(path: &str) -> ApiResult<()> {
    let (_, part) = upload_paths(path)?;
    blocking(move || match std::fs::remove_file(&part) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_err(e, &part)),
        _ => Ok(()),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_tilde() {
        let home = home();
        assert_eq!(expand("~"), home);
        assert_eq!(expand("~/x/y"), home.join("x/y"));
        assert_eq!(expand("/abs"), PathBuf::from("/abs"));
        assert_eq!(expand("rel"), home.join("rel"));
    }
}
