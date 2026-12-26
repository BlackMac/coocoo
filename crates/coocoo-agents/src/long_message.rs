//! Messages too long for the model's context (a pasted server log of several MB) are saved to a
//! file in the agent's directory; the agent gets the path with the text's beginning and end, and
//! reads or searches the rest with its tools. Sent whole, such a message overflows the context,
//! and omp's compaction cannot shrink a turn that is too large on its own.

use std::path::Path;
use std::sync::Arc;

use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiError, ApiResult, ItemKind};

use crate::Agents;
use crate::state::Agent;

/// Longer messages (bytes, about 50 000 tokens) go to a file.
const LIMIT: usize = 200_000;
/// Bytes of the beginning and of the end the agent gets inline.
const EXCERPT: usize = 4_000;

/// Up to `max` bytes from the start (`from_end`: the end) of `s`, cut at a char boundary.
fn cut(s: &str, max: usize, from_end: bool) -> &str {
    if s.len() <= max {
        return s;
    }
    if from_end {
        let mut i = s.len() - max;
        while !s.is_char_boundary(i) {
            i += 1;
        }
        &s[i..]
    } else {
        let mut i = max;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        &s[..i]
    }
}

fn megabytes(bytes: usize) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// What the agent gets instead of `message`, which is saved at `path`.
fn excerpt(message: &str, path: &Path) -> String {
    let head = cut(message, EXCERPT, false);
    let tail = cut(&message[head.len()..], EXCERPT, true);
    let omitted = message.len() - head.len() - tail.len();
    format!(
        "[Coocoo: this message is {} ({} lines), too long to send whole, so it is saved in full at `{}`. Its beginning and end follow; read or search the file for the rest.]\n\n{head}\n\n[… {omitted} bytes omitted …]\n\n{tail}",
        megabytes(message.len()),
        message.lines().count(),
        path.display(),
    )
}

/// Save `message`, which `agent` did not get and the chat does not show whole (blocking); where.
pub(crate) fn keep(agent: &Agent, message: &str) -> std::io::Result<std::path::PathBuf> {
    let dir = agent.dir.join("messages");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.txt", coocoo_proto::util::new_id()));
    std::fs::write(&path, message)?;
    Ok(path)
}

impl Agents {
    /// `message`, or for an over-long one the excerpt pointing to the file it was saved to.
    pub(crate) async fn shorten_long_message(&self, agent: &Arc<Agent>, message: String) -> ApiResult<String> {
        if message.len() <= LIMIT {
            return Ok(message);
        }
        let dir = agent.dir.join("messages");
        let path = dir.join(format!("{}.txt", now_ms()));
        let saved = async {
            tokio::fs::create_dir_all(&dir).await?;
            tokio::fs::write(&path, &message).await
        };
        saved
            .await
            .map_err(|e| ApiError::internal(format!("the message is {} and could not be saved to a file: {e}", megabytes(message.len()))))?;
        self.push_item(
            agent,
            ItemKind::Notice,
            format!("Message of {} saved to {}; the agent got its beginning and end and reads the rest from the file", megabytes(message.len()), path.display()),
        )
        .await;
        Ok(excerpt(&message, &path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_keeps_beginning_and_end_at_char_boundaries() {
        // Multi-byte chars straddle both cut points.
        let message = format!("{}{}{}", "ä".repeat(EXCERPT), "x".repeat(LIMIT), "ö".repeat(EXCERPT));
        let text = excerpt(&message, Path::new("/m/1.txt"));
        assert!(text.contains("`/m/1.txt`"));
        assert!(text.contains(&"ä".repeat(EXCERPT / 2)) && text.contains(&"ö".repeat(EXCERPT / 2)));
        assert!(!text.contains(&"x".repeat(10)), "the middle is left out");
        assert!(text.len() < 3 * EXCERPT);
    }

    #[test]
    fn text_barely_over_one_excerpt_is_not_repeated() {
        let message = "7".repeat(EXCERPT + 10);
        let text = excerpt(&message, Path::new("/m/1.txt"));
        let body = &text[text.find("]\n\n").unwrap()..];
        assert_eq!(body.matches('7').count(), EXCERPT + 10, "beginning and end overlap");
    }
}
