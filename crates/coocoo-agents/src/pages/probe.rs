//! Whether something answers with a page: one plain GET, without cookies, never to another server
//! than the one asked. With the `curl` CLI, as importers fetch (no HTTP/TLS stack in the daemon).

use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

use super::address::Address;
use crate::board::strip_html;
use crate::needs::one_line;

const TIMEOUT: &str = "3";
/// Enough for the head of a page.
const MAX_BYTES: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 3;
const MAX_TITLE: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// Its title, if it has one.
    Page(Option<String>),
    /// It wants a login first.
    Locked,
    /// Something else than a page.
    Other,
    /// Nobody listens there.
    Nobody,
    /// No answer in time, or a broken one.
    Silent,
}

/// `here`: the server is on this computer, where a certificate of its own is fine.
pub(super) async fn ask(address: &Address, here: bool) -> Answer {
    let mut at = address.clone();
    for _ in 0..=MAX_REDIRECTS {
        let (answer, location) = get(&at, here).await;
        let Some(next) = location.and_then(|l| target(&at, &l)) else { return answer };
        if next == at {
            break;
        }
        at = next;
    }
    Answer::Other
}

/// Where a redirect leads, if that is the same server.
fn target(at: &Address, location: &str) -> Option<Address> {
    if location.contains("://") {
        return Address::parse(location).ok().filter(|next| next.same_server(at));
    }
    if location.starts_with("//") {
        return None;
    }
    let path = at.rest.split(['?', '#']).next().unwrap_or("/");
    let rest = if location.starts_with('/') { location.to_owned() } else { format!("{}{location}", &path[..=path.rfind('/').unwrap_or(0)]) };
    Some(Address { rest, ..at.clone() })
}

async fn get(address: &Address, here: bool) -> (Answer, Option<String>) {
    let mut command = tokio::process::Command::new("curl");
    // `-q` first: without the user's settings.
    command.args(["-q", "-sgi", "--noproxy", "*", "--proto", "=http,https", "--max-time", TIMEOUT, "-A", "coocoo", "-H", "Accept: text/html,*/*;q=0.1"]);
    if here {
        command.arg("-k");
    }
    command.args(["--", &address.url()]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let Ok(mut child) = command.spawn() else { return (Answer::Silent, None) };
    let mut raw = Vec::with_capacity(8192);
    if let Some(stdout) = child.stdout.take() {
        let _ = stdout.take(MAX_BYTES as u64).read_to_end(&mut raw).await;
    }
    if raw.is_empty() {
        let code = tokio::time::timeout(Duration::from_secs(1), child.wait()).await.ok().and_then(Result::ok).and_then(|s| s.code());
        // 7: cannot connect.
        return (if code == Some(7) { Answer::Nobody } else { Answer::Silent }, None);
    }
    read(&raw)
}

fn read(raw: &[u8]) -> (Answer, Option<String>) {
    let text = String::from_utf8_lossy(raw);
    let Some((head, body)) = text.split_once("\r\n\r\n").or_else(|| text.split_once("\n\n")) else { return (Answer::Other, None) };
    let mut lines = head.lines();
    let status: u16 = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0);
    let header = |name: &str| head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim());
    let html = header("content-type").is_some_and(|t| t.to_lowercase().starts_with("text/html"));
    match status {
        200..=299 if html => (Answer::Page(title(body)), None),
        300..=399 => (Answer::Other, header("location").map(str::to_owned)),
        401 => (Answer::Locked, None),
        _ => (Answer::Other, None),
    }
}

fn title(html: &str) -> Option<String> {
    // ASCII lower case keeps every byte where it is.
    let low = html.to_ascii_lowercase();
    let from = low.find("<title")?;
    let from = from + low[from..].find('>')? + 1;
    let to = from + low[from..].find("</title")?;
    let title = one_line(&strip_html(&html[from..to]));
    (!title.is_empty()).then(|| coocoo_proto::util::truncate(&title, MAX_TITLE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_page_that_succeeds_counts() {
        let answer = |raw: &str| read(raw.as_bytes()).0;
        let page = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<!doctype html><head><TITLE lang=en>\n Shop &amp; more </TITLE>";
        assert_eq!(answer(page), Answer::Page(Some("Shop & more".to_owned())));
        assert_eq!(answer("HTTP/2 200\r\ncontent-type: text/html\r\n\r\n<p>x"), Answer::Page(None));
        assert_eq!(answer("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}"), Answer::Other);
        assert_eq!(answer("HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\n\r\n<title>x</title>"), Answer::Other);
        assert_eq!(answer("HTTP/1.1 401 Unauthorized\r\nContent-Type: text/html\r\n\r\n"), Answer::Locked);
        assert_eq!(answer("-ERR unknown command"), Answer::Other);
    }

    #[test]
    fn a_redirect_stays_on_its_server() {
        let at = Address::parse("http://localhost:3000/shop/list?x=1").unwrap();
        let to = |l: &str| target(&at, l).map(|a| a.url());
        assert_eq!(to("/login").as_deref(), Some("http://localhost:3000/login"));
        assert_eq!(to("cart").as_deref(), Some("http://localhost:3000/shop/cart"));
        assert_eq!(to("http://localhost:3000/a").as_deref(), Some("http://localhost:3000/a"));
        for elsewhere in ["http://localhost:3001/", "https://localhost:3000/", "https://example.org/", "//example.org/"] {
            assert_eq!(to(elsewhere), None, "{elsewhere}");
        }
    }
}
