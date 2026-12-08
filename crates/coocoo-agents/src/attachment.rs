//! Files the user attaches to a message (documents, PDFs, Markdown, archives…): the client asks
//! for a fresh path with `agents.attachmentPath`, uploads the file there with `fs.upload`, and
//! puts the path into the message, so the agent reads the file with its own tools. They live in
//! `<agent dir>/files/`, outside the working tree (nothing lands in git), and go with the agent.

use std::io::ErrorKind;
use std::path::Path;

use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiError, ApiResult};

use crate::Agents;
use crate::board::attachment_name;

impl Agents {
    /// A new, empty file in the agent's `files/` directory named after `name`; its path.
    pub(crate) async fn attachment_path(&self, id: &str, name: &str) -> ApiResult<String> {
        let dir = self.get(id)?.dir.join("files");
        // Same safe names as card attachments: no spaces or quotes to trip up a shell command.
        let base = attachment_name(Path::new(name), std::iter::empty());
        let stamp = now_ms();
        tokio::task::spawn_blocking(move || reserve(&dir, stamp, &base)).await.map_err(ApiError::internal)?
    }
}

/// Creates `<dir>/<stamp>-<base>` (with a counter if taken), so the name is ours alone.
fn reserve(dir: &Path, stamp: i64, base: &str) -> ApiResult<String> {
    std::fs::create_dir_all(dir)?;
    for n in 0..100 {
        let name = if n == 0 { format!("{stamp}-{base}") } else { format!("{stamp}-{n}-{base}") };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return path.to_str().map(str::to_owned).ok_or_else(|| ApiError::internal("path is not UTF-8")),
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
        let a = reserve(&dir, 7, "x.pdf").unwrap();
        let b = reserve(&dir, 7, "x.pdf").unwrap();
        assert!(a.ends_with("/7-x.pdf") && b.ends_with("/7-1-x.pdf"), "{a} {b}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
