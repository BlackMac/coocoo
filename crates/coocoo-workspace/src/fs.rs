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
    /// The directory `path` must stay in; folders missing between the two are created.
    root: Option<String>,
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

/// Longest file name (bytes) that still leaves room for what the partial file's name adds.
const MAX_PART_NAME: usize = 200;

/// Where an upload goes.
#[derive(Debug)]
struct Target {
    path: PathBuf,
    /// The hidden partial file next to it that takes the chunks until the last.
    part: PathBuf,
    /// The folders between `root` and the file, outermost first.
    folders: Vec<PathBuf>,
}

impl Target {
    fn new(path: &str, root: Option<&str>) -> ApiResult<Self> {
        let mut folders = Vec::new();
        let target = match root {
            None => expand(path),
            Some(root) => {
                // Names come from the user's files: taken as they are, but only as names.
                let outside = || ApiError::invalid(format!("{path} is not a file below {root}"));
                let mut at = PathBuf::from(root);
                if !at.is_absolute() {
                    return Err(ApiError::invalid(format!("{root} is not an absolute path")));
                }
                let below = path.strip_prefix(root).ok_or_else(outside)?;
                let below = if root.ends_with(std::path::is_separator) { below } else { below.strip_prefix('/').ok_or_else(outside)? };
                let mut names = below.split('/').peekable();
                while let Some(name) = names.next() {
                    if !is_file_name(name) {
                        return Err(outside());
                    }
                    at.push(name);
                    if names.peek().is_some() {
                        folders.push(at.clone());
                    }
                }
                at
            }
        };
        let name = target.file_name().ok_or_else(|| ApiError::invalid(format!("{} names no file", target.display())))?;
        let mut part_name = std::ffi::OsString::from(".");
        if name.len() <= MAX_PART_NAME {
            part_name.push(name);
        } else {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            name.hash(&mut hasher);
            part_name.push(format!("{:016x}", hasher.finish()));
        }
        part_name.push(".coocoo-upload");
        let part = target.with_file_name(part_name);
        Ok(Self { path: target, part, folders })
    }

    /// Refuses a folder that is a link, as it may lead out of `root`. `create`: makes the missing ones.
    fn check_folders(&self, create: bool) -> ApiResult<()> {
        for folder in &self.folders {
            match std::fs::symlink_metadata(folder) {
                Ok(m) if m.is_dir() => {}
                Ok(m) if m.is_symlink() => return Err(ApiError::conflict(format!("{} is a link, not a folder", folder.display()))),
                Ok(_) => return Err(ApiError::conflict(format!("{} exists and is not a folder", folder.display()))),
                Err(_) if create => std::fs::create_dir(folder).map_err(|e| io_err(e, folder))?,
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// A new partial file. What lies there under its name goes first: a link would lead elsewhere.
    fn create_part(&self) -> ApiResult<File> {
        self.remove_part()?;
        OpenOptions::new().write(true).create_new(true).open(&self.part).map_err(|e| io_err(e, &self.part))
    }

    /// The partial file to go on with; `None` when there is none, or something else in its place.
    fn open_part(&self) -> Option<File> {
        let mut options = OpenOptions::new();
        options.append(true);
        // Never through a link, and without waiting for a reader of a pipe.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        options.open(&self.part).ok().filter(|f| f.metadata().is_ok_and(|m| m.is_file()))
    }

    fn remove_part(&self) -> ApiResult<()> {
        match std::fs::remove_file(&self.part) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_err(e, &self.part)),
            _ => Ok(()),
        }
    }
}

/// Whether `name` is the name of one file or folder on this system, and not a way elsewhere.
fn is_file_name(name: &str) -> bool {
    let reserved = |c: char| c == '\0' || (cfg!(windows) && matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'));
    !matches!(name, "" | "." | "..") && !name.contains(reserved)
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
    let to = Target::new(&p.path, p.root.as_deref())?;
    blocking(move || {
        let (target, part) = (&to.path, &to.part);
        let interrupted = || {
            let name = target.file_name().unwrap_or_default().to_string_lossy();
            ApiError::conflict(format!("the upload of {name} was interrupted; start it again"))
        };
        let mut file = if p.offset == 0 {
            to.check_folders(true)?;
            check_target(target, p.overwrite)?;
            to.create_part()?
        } else {
            to.check_folders(false)?;
            let file = to.open_part().ok_or_else(interrupted)?;
            if file.metadata().map_err(|e| io_err(e, part))?.len() != p.offset {
                return Err(interrupted());
            }
            file
        };
        file.write_all(&bytes).map_err(|e| io_err(e, part))?;
        let size = p.offset + bytes.len() as u64;
        if p.done {
            // Checked again: the target may have appeared since the first chunk.
            let replaced = match check_target(target, p.overwrite) {
                Ok(m) => m,
                Err(err) => {
                    drop(file);
                    let _ = to.remove_part();
                    return Err(err);
                }
            };
            if let Some(m) = replaced {
                file.set_permissions(m.permissions()).map_err(|e| io_err(e, part))?;
            }
            file.sync_all().map_err(|e| io_err(e, part))?;
            drop(file);
            // Replaces a link at the target, too, instead of writing to where it leads.
            std::fs::rename(part, target).map_err(|e| io_err(e, target))?;
        }
        Ok(Uploaded { size })
    })
    .await
}

/// Removes the partial file of an upload that is given up.
pub(crate) async fn upload_cancel(path: &str, root: Option<&str>) -> ApiResult<()> {
    let to = Target::new(path, root)?;
    blocking(move || {
        to.check_folders(false)?;
        to.remove_part()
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

    #[cfg(unix)]
    #[test]
    fn uploads_stay_below_their_root() {
        let at = |path: &str| Target::new(path, Some("/a/b"));
        let odd = at("/a/b/Übersicht März /x\\..\\y ").unwrap();
        assert_eq!(odd.path, PathBuf::from("/a/b/Übersicht März /x\\..\\y "));
        assert_eq!(odd.folders, [PathBuf::from("/a/b/Übersicht März ")]);
        for path in ["/a/b", "/a/b/", "/a/bc", "/a/x", "x", "/a/b/../x", "/a/b/x/../../y", "/a/b//x", "/a/b/./x", "/a/b/x/", "/a/b/x\0"] {
            assert!(at(path).is_err(), "{path:?}");
        }
        assert!(Target::new("b/x", Some("b")).is_err());
        assert!(Target::new("/x", Some("/")).is_ok());
    }
}
