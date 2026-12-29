//! Files and folders the user attaches to a message (documents, tables, archives…): the client
//! asks for a fresh path with `agents.attachmentPath`, uploads there with `fs.upload`, and puts
//! the path into the message, so the agent reads the file with its own tools. They live in
//! `<agent dir>/files/`, outside the working tree (nothing lands in git), and go with the agent.

use std::io::ErrorKind;
use std::path::Path;

use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiError, ApiResult};

use crate::Agents;
use crate::board::attachment_name;

/// File systems take 255 bytes; stamp, counter and the upload's partial name come on top.
const MAX_NAME: usize = 160;

impl Agents {
    /// A new, empty file (or folder) in the agent's `files/` directory named after `name`; its path.
    pub(crate) async fn attachment_path(&self, id: &str, name: &str, folder: bool) -> ApiResult<String> {
        let dir = self.get(id)?.dir.join("files");
        // Same safe names as card attachments: no spaces or quotes to trip up a shell command.
        let base = shorten(attachment_name(Path::new(name), std::iter::empty()));
        let stamp = now_ms();
        tokio::task::spawn_blocking(move || reserve(&dir, stamp, &base, folder)).await.map_err(ApiError::internal)?
    }
}

/// An (ASCII) name of at most [`MAX_NAME`] bytes that keeps its extension.
fn shorten(name: String) -> String {
    if name.len() <= MAX_NAME {
        return name;
    }
    let ext = name.rfind('.').map(|i| &name[i..]).filter(|ext| ext.len() <= 16).unwrap_or_default();
    format!("{}{ext}", &name[..MAX_NAME - ext.len()])
}

/// Creates `<dir>/<stamp>-<base>` (with a counter if taken), so the name is ours alone.
fn reserve(dir: &Path, stamp: i64, base: &str, folder: bool) -> ApiResult<String> {
    std::fs::create_dir_all(dir)?;
    for n in 0..100 {
        let name = if n == 0 { format!("{stamp}-{base}") } else { format!("{stamp}-{n}-{base}") };
        let path = dir.join(name);
        let made = if folder { std::fs::create_dir(&path) } else { std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map(drop) };
        match made {
            Ok(()) => return path.to_str().map(str::to_owned).ok_or_else(|| ApiError::internal("path is not UTF-8")),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict("no free attachment name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserves_unique_paths() {
        let dir = std::env::temp_dir().join(format!("coocoo-attach-{}", coocoo_proto::util::new_id()));
        let a = reserve(&dir, 7, "x.pdf", false).unwrap();
        let b = reserve(&dir, 7, "x.pdf", true).unwrap();
        assert!(a.ends_with("/7-x.pdf") && b.ends_with("/7-1-x.pdf"), "{a} {b}");
        assert!(Path::new(&a).is_file() && Path::new(&b).is_dir());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn long_names_keep_their_extension() {
        let long = shorten(format!("{}.xlsx", "x".repeat(250)));
        assert!(long.len() == MAX_NAME && long.ends_with("x.xlsx"), "{long}");
        assert_eq!(shorten("a.b".to_owned()), "a.b");
    }
}
