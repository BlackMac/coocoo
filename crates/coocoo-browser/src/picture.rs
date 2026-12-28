//! A small picture of a page, taken with an empty profile that is gone afterwards: no logins, no
//! cookies, and nothing of it in the profiles of the projects.

use std::path::Path;
use std::time::Duration;

use coocoo_proto::{ApiError, ApiResult};
use serde_json::{Value, json};

use crate::Shared;
use crate::cdp::Cdp;
use crate::chrome::{self, Discovery};

/// Longest a picture may take, the start of Chromium included.
const TIMEOUT: Duration = Duration::from_secs(25);
/// How long the page gets to draw itself. Many never come to rest, so nothing else is waited for.
const DRAW: Duration = Duration::from_secs(4);

/// Chromium and its profile go with it, also when nobody waits any more.
struct Once<'a> {
    pid: u32,
    dir: &'a Path,
}

impl Drop for Once<'_> {
    fn drop(&mut self) {
        chrome::kill_group(self.pid, true);
        let _ = std::fs::remove_dir_all(self.dir);
    }
}

/// JPEG (base64) of the top of `url`, laid out 1000 pixels wide and half as large.
pub(crate) async fn take(shared: &Shared, url: &str) -> ApiResult<Value> {
    let _one = shared.picture.lock().await;
    let dir = shared.root.with_file_name("browser-once");
    let _ = std::fs::remove_dir_all(&dir);
    let exe = Discovery::from_env(shared.config.chrome_path.clone()).find()?;
    let launched = chrome::launch(&exe, &dir, true).await?;
    let once = Once { pid: launched.pid, dir: &dir };
    let mut child = launched.child;
    let taken = tokio::time::timeout(TIMEOUT, shoot(&launched.ws_url, url)).await;
    chrome::kill_group(once.pid, true);
    // Its profile can be removed once nothing writes there any more.
    let _ = child.wait().await;
    drop(once);
    taken.map_err(|_| ApiError::unavailable("the page took too long for a picture"))?
}

async fn shoot(ws_url: &str, url: &str) -> ApiResult<Value> {
    let cdp = Cdp::connect(ws_url, |_, _| {}, || {}).await?;
    cdp.call("Browser.setDownloadBehavior", json!({ "behavior": "deny" }), None).await?;
    let target = cdp.call("Target.createTarget", json!({ "url": "about:blank" }), None).await?;
    let session = cdp.call("Target.attachToTarget", json!({ "targetId": target["targetId"], "flatten": true }), None).await?;
    let session = session["sessionId"].as_str().ok_or_else(|| ApiError::internal("Target.attachToTarget returned no sessionId"))?;
    let page = Some(session);
    cdp.call("Emulation.setDeviceMetricsOverride", json!({ "width": 1000, "height": 640, "deviceScaleFactor": 0.5, "mobile": false }), page).await?;
    let went = cdp.call("Page.navigate", json!({ "url": url }), page).await?;
    if let Some(error) = went["errorText"].as_str() {
        return Err(ApiError::unavailable(format!("the page does not open: {error}")));
    }
    tokio::time::sleep(DRAW).await;
    let shot = cdp.call("Page.captureScreenshot", json!({ "format": "jpeg", "quality": 80 }), page).await?;
    Ok(shot["data"].clone())
}
