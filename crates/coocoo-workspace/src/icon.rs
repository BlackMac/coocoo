//! Project icons: the favicon, app icon or logo a project keeps at one of the usual places
//! (web `public/`/`static/`, Next.js `app/`, Tauri `src-tauri/icons/`, Flutter `web/`, Android
//! `mipmap-*`, macOS `Bundle/`/`Resources/`, …), in the project root or one directory down
//! (monorepos: `cockpit/public/icons/`). macOS `.icns` files count with any name and are served
//! as one of the PNGs they hold. Without any of these, the app icon of an Xcode asset catalog
//! (`*.xcassets/*.appiconset`) a few directories down is used. Git repositories inside the project
//! are other projects and not searched ([`own_repository`]).

use std::collections::VecDeque;
use std::fs::{File, Metadata};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use base64::Engine;
use coocoo_proto::{ApiError, ApiResult, ProjectIcon};
use serde_json::{Value, json};

/// Directories searched below the root and below each top-level directory, most conventional first.
const DIRS: &[&str] = &[
    "",
    "public",
    "public/icons",
    "static",
    "static/icons",
    "app",
    "src/app",
    "assets",
    "assets/icons",
    "src/assets",
    "src/assets/icons",
    "src",
    "web",
    "web/icons",
    "src-tauri/icons",
    "src/main/res/mipmap-xxxhdpi",
    "app/src/main/res/mipmap-xxxhdpi",
    "resources",
    "Resources",
    "Bundle",
    "build",
    ".github",
    "docs",
];
/// Top-level directories not searched as nested projects (hidden ones are skipped too).
const SKIP: &[&str] = &["node_modules", "target", "vendor", "dist", "build", "Pods", "DerivedData"];
/// File stems, best first: square icons beat logos, which are often wide wordmarks. `.icns` files
/// with other stems (usually the app's name) rank after all of them.
const NAMES: &[&str] = &[
    "favicon",
    "icon",
    "app-icon",
    "apple-touch-icon",
    "apple-icon",
    "icon-192",
    "logo192",
    "128x128",
    "ic_launcher",
    "logo",
];
/// Extensions, best first (vector, then raster, then the `.icns` container).
const EXTS: &[&str] = &["svg", "png", "webp", "ico", "icns"];
/// Larger files are not icons (or not worth sending to every client); larger app icon PNGs (from
/// `.icns` files and asset catalogs) are sent scaled down.
const MAX_BYTES: u64 = 512 * 1024;
/// `.icns` containers: only the headers of their entries are read, so they may be larger.
const MAX_ICNS_BYTES: u64 = 32 * 1024 * 1024;
/// App icon PNGs larger than this (in bytes or pixels) are not decoded for scaling.
const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SOURCE_PX: u32 = 2048;
/// App icon PNGs are picked at this size or the next larger one, and sent scaled down to it when
/// they are larger than `MAX_SERVED_PX` or `MAX_BYTES`.
const ICON_PX: u32 = 128;
const MAX_SERVED_PX: u32 = 256;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Directory levels below the root searched for asset catalogs (`App/Sources/<App>/Resources/`).
const CATALOG_DEPTH: usize = 4;
/// Directory listings the asset catalog search reads at most.
const CATALOG_LISTINGS: usize = 128;
/// Bundles the asset catalog search does not enter.
const CATALOG_SKIP_EXTS: &[&str] =
    &["xcodeproj", "xcworkspace", "app", "framework", "xcframework", "bundle", "lproj", "docc", "playground", "icon"];

/// Best icon file in `dir`, if any. Reads one directory listing per searched place.
pub(crate) async fn find(dir: &Path) -> Option<ProjectIcon> {
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || find_blocking(&dir)).await.ok().flatten()
}

/// (name rank, ext rank, depth, dir rank, top-level directory rank): lowest wins.
type Rank = (usize, usize, usize, usize, usize);
type Best = Option<(Rank, String, i64)>;

fn find_blocking(root: &Path) -> Option<ProjectIcon> {
    let mut best: Best = None;
    let mut children = search(root, "", (0, 0), &mut best);
    children.retain(|n| !n.starts_with('.') && !SKIP.contains(&n.as_str()));
    children.sort_unstable();
    for (i, child) in children.iter().enumerate() {
        search(root, child, (1, i), &mut best);
    }
    match best {
        Some((_, path, modified)) => Some(ProjectIcon { path, modified }),
        None => find_app_icon_set(root),
    }
}

/// Whether `dir`, below the project root, is a git repository of its own: a folder that merely
/// collects projects must not get one of their icons. A submodule has a `.git` file instead and
/// belongs to the project.
fn own_repository(dir: &Path) -> bool {
    dir.join(".git").is_dir()
}

/// Considers the icon files at the `DIRS` places below `root/base` (only those whose first
/// directory exists and is no repository of its own); returns the directories (and symlinks)
/// directly in `root/base`, without such repositories.
fn search(root: &Path, base: &str, (depth, base_rank): (usize, usize), best: &mut Best) -> Vec<String> {
    let mut subdirs = Vec::new();
    for (dir_rank, sub) in DIRS.iter().enumerate() {
        // `""` comes first and fills `subdirs`.
        if let Some(top) = sub.split('/').next().filter(|t| !t.is_empty())
            && !subdirs.iter().any(|d| d == top)
        {
            continue;
        }
        let rel = join(base, sub);
        let Ok(entries) = std::fs::read_dir(root.join(&rel)) else { continue };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else { continue };
            if sub.is_empty() && entry.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()) && !own_repository(&entry.path()) {
                subdirs.push(file_name.to_owned());
            }
            let lower = file_name.to_ascii_lowercase();
            let Some((stem, ext)) = lower.rsplit_once('.') else { continue };
            let Some(ext_rank) = EXTS.iter().position(|e| *e == ext) else { continue };
            let icns = ext == "icns";
            let name_rank = match NAMES.iter().position(|n| *n == stem) {
                Some(rank) => rank,
                None if icns => NAMES.len(),
                None => continue,
            };
            let rank = (name_rank, ext_rank, depth, dir_rank, base_rank);
            let path = join(&rel, file_name);
            // Equal ranks (several `.icns` files in one place): the first name wins.
            if best.as_ref().is_some_and(|(r, p, _)| (r, p.as_str()) <= (&rank, path.as_str())) {
                continue;
            }
            // Follows symlinks; skips directories, empty and oversized files and `.icns` files
            // without a usable PNG.
            let Ok(meta) = std::fs::metadata(entry.path()) else { continue };
            let max = if icns { MAX_ICNS_BYTES } else { MAX_BYTES };
            if !meta.is_file() || meta.len() == 0 || meta.len() > max {
                continue;
            }
            if icns && !matches!(icns_png(&entry.path()), Ok(Some(_))) {
                continue;
            }
            *best = Some((rank, path, modified_ms(&meta)));
        }
    }
    subdirs
}

fn join(base: &str, name: &str) -> String {
    match (base, name) {
        ("", s) | (s, "") => s.to_owned(),
        (b, s) => format!("{b}/{s}"),
    }
}

fn modified_ms(meta: &Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

/// Width and height from the start of a PNG (signature and `IHDR`), if it is one of a size worth
/// decoding.
fn png_size(head: &[u8]) -> Option<(u32, u32)> {
    if head.len() < 24 || &head[..8] != PNG_SIGNATURE || &head[12..16] != b"IHDR" {
        return None;
    }
    let (w, h) = (be32(&head[16..20]), be32(&head[20..24]));
    (w > 0 && h > 0 && w <= MAX_SOURCE_PX && h <= MAX_SOURCE_PX).then_some((w, h))
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Lower is better: the smallest image of at least `ICON_PX`, else the largest smaller one.
fn size_rank((w, h): (u32, u32)) -> (bool, u32) {
    let side = w.max(h);
    if side >= ICON_PX { (false, side) } else { (true, u32::MAX - side) }
}

/// The embedded PNG of an `.icns` file that `size_rank` prefers, as (offset, length). `None` for
/// files that hold no PNG (old bitmap formats, JPEG 2000) or are no `.icns`; a damaged or
/// truncated file ends the entries at the first one that does not fit.
fn icns_png(path: &Path) -> std::io::Result<Option<(u64, u64)>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = [0u8; 8];
    if len < 8 {
        return Ok(None);
    }
    file.read_exact(&mut head)?;
    if &head[..4] != b"icns" {
        return Ok(None);
    }
    let end = u64::from(be32(&head[4..])).min(len);
    let mut best: Option<((bool, u32), u64, u64)> = None;
    let mut pos = 8;
    while pos + 8 <= end {
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut head)?;
        let size = u64::from(be32(&head[4..]));
        if size < 8 || pos + size > end {
            break;
        }
        let data_len = size - 8;
        if (24..=MAX_SOURCE_BYTES).contains(&data_len) {
            let mut png = [0u8; 24];
            file.read_exact(&mut png)?;
            if let Some(dims) = png_size(&png) {
                let rank = size_rank(dims);
                if best.is_none_or(|(r, ..)| rank < r) {
                    best = Some((rank, pos + 8, data_len));
                }
            }
        }
        pos += size;
    }
    Ok(best.map(|(_, offset, len)| (offset, len)))
}

/// The app icon of the shallowest Xcode asset catalog (`*.xcassets`) up to `CATALOG_DEPTH`
/// directories below the root, breadth first by name, reading at most `CATALOG_LISTINGS`
/// directories. Hidden directories, `SKIP` names, bundles and repositories of their own are not
/// entered.
fn find_app_icon_set(root: &Path) -> Option<ProjectIcon> {
    let mut queue = VecDeque::from([(String::new(), 0)]);
    let mut listings = 0;
    while listings < CATALOG_LISTINGS
        && let Some((rel, depth)) = queue.pop_front()
    {
        listings += 1;
        let Ok(entries) = std::fs::read_dir(root.join(&rel)) else { continue };
        let mut dirs: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.') && !SKIP.contains(&n.as_str()))
            .collect();
        dirs.sort_unstable();
        for name in dirs {
            let child = join(&rel, &name);
            match name.rsplit_once('.').map(|(_, ext)| ext) {
                Some("xcassets") => {
                    if let Some(icon) = catalog_icon(root, &child) {
                        return Some(icon);
                    }
                }
                Some(ext) if CATALOG_SKIP_EXTS.contains(&ext) => {}
                _ if depth < CATALOG_DEPTH && !own_repository(&root.join(&child)) => queue.push_back((child, depth + 1)),
                _ => {}
            }
        }
    }
    None
}

/// The icon of the catalog's `AppIcon.appiconset`, else of its other icon sets by name.
fn catalog_icon(root: &Path, catalog: &str) -> Option<ProjectIcon> {
    let mut sets: Vec<String> = std::fs::read_dir(root.join(catalog))
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".appiconset"))
        .collect();
    sets.sort_unstable_by(|a, b| (a != "AppIcon.appiconset").cmp(&(b != "AppIcon.appiconset")).then(a.cmp(b)));
    sets.iter().find_map(|set| icon_set_png(root, &format!("{catalog}/{set}")))
}

/// The PNG of an icon set that `size_rank` prefers among the images its `Contents.json` names
/// without `appearances` (dark and tinted variants have them), or among all its PNGs when it has
/// no readable `Contents.json`.
fn icon_set_png(root: &Path, set: &str) -> Option<ProjectIcon> {
    let dir = root.join(set);
    let contents = std::fs::read(dir.join("Contents.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let files: Vec<String> = match contents {
        Some(contents) => contents["images"]
            .as_array()?
            .iter()
            .filter(|image| image.get("appearances").is_none())
            .filter_map(|image| image["filename"].as_str().map(str::to_owned))
            .collect(),
        None => std::fs::read_dir(&dir).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect(),
    };
    let mut best: Option<((bool, u32), String, i64)> = None;
    for name in files {
        if name.contains('/') || !name.to_ascii_lowercase().ends_with(".png") {
            continue;
        }
        let Some((dims, meta)) = png_file(&dir.join(&name)) else { continue };
        let rank = size_rank(dims);
        if best.as_ref().is_none_or(|(r, ..)| rank < *r) {
            best = Some((rank, name, modified_ms(&meta)));
        }
    }
    best.map(|(_, name, modified)| ProjectIcon { path: format!("{set}/{name}"), modified })
}

/// Size of a PNG file small enough to be decoded.
fn png_file(path: &Path) -> Option<((u32, u32), Metadata)> {
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let mut head = [0u8; 24];
    file.read_exact(&mut head).ok()?;
    Some((png_size(&head)?, meta))
}

/// `projects.icon`: the detected file as `{ mime, data }` (base64). `.icns` files and asset
/// catalog icons are sent as a PNG of at most `MAX_SERVED_PX` (else scaled to `ICON_PX`).
pub(crate) async fn read(root: &Path, icon: &ProjectIcon) -> ApiResult<Value> {
    let path = root.join(&icon.path);
    let ext = icon.path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let (mime, bytes) = match ext.as_deref() {
        Some("icns") => ("image/png", blocking(move || icns_image(&path)).await?),
        Some("png") if icon.path.contains(".appiconset/") => ("image/png", blocking(move || icon_set_image(&path)).await?),
        Some(ext) => {
            let mime = match ext {
                "svg" => "image/svg+xml",
                "png" => "image/png",
                "webp" => "image/webp",
                "ico" => "image/x-icon",
                _ => return Err(ApiError::internal(format!("unexpected icon file {}", icon.path))),
            };
            let bytes = tokio::fs::read(&path).await?;
            if bytes.len() as u64 > MAX_BYTES {
                return Err(ApiError::conflict(format!("{} grew larger than {MAX_BYTES} bytes", icon.path)));
            }
            (mime, bytes)
        }
        None => return Err(ApiError::internal(format!("unexpected icon file {}", icon.path))),
    };
    Ok(json!({ "mime": mime, "data": base64::engine::general_purpose::STANDARD.encode(bytes) }))
}

async fn blocking(f: impl FnOnce() -> ApiResult<Vec<u8>> + Send + 'static) -> ApiResult<Vec<u8>> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?
}

fn icns_image(path: &Path) -> ApiResult<Vec<u8>> {
    let Some((offset, len)) = icns_png(path)? else {
        return Err(ApiError::conflict(format!("{} holds no PNG image any more", path.display())));
    };
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes)?;
    served_png(bytes)
}

fn icon_set_image(path: &Path) -> ApiResult<Vec<u8>> {
    if std::fs::metadata(path)?.len() > MAX_SOURCE_BYTES {
        return Err(ApiError::conflict(format!("{} grew larger than {MAX_SOURCE_BYTES} bytes", path.display())));
    }
    served_png(std::fs::read(path)?)
}

/// The PNG as it is when it is small enough, else scaled down to `ICON_PX`.
fn served_png(bytes: Vec<u8>) -> ApiResult<Vec<u8>> {
    let (w, h) = png_size(&bytes).ok_or_else(|| ApiError::conflict("the icon is no PNG image of a usable size"))?;
    if w.max(h) <= MAX_SERVED_PX && bytes.len() as u64 <= MAX_BYTES {
        return Ok(bytes);
    }
    scale_png(&bytes, ICON_PX).map_err(|e| ApiError::conflict(format!("cannot scale the icon: {e}")))
}

/// Decodes a PNG and encodes it as RGBA, its longer side box-filtered down to `size` (at most).
fn scale_png(bytes: &[u8], size: u32) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("image too large")?];
    let frame = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h, line) = (frame.width as usize, frame.height as usize, frame.line_size);
    let channels = frame.color_type.samples();
    let pixel = |x: usize, y: usize| -> [u64; 4] {
        let p = &buf[y * line + x * channels..];
        let c = |i: usize| u64::from(p[i]);
        match channels {
            1 => [c(0), c(0), c(0), 255],
            2 => [c(0), c(0), c(0), c(1)],
            3 => [c(0), c(1), c(2), 255],
            _ => [c(0), c(1), c(2), c(3)],
        }
    };
    let side = (size as usize).min(w.max(h));
    let (tw, th) = if w >= h { (side, (h * side / w).max(1)) } else { ((w * side / h).max(1), side) };
    let mut out = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, (ty + 1) * h / th);
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, (tx + 1) * w / tw);
            // Colours weighted by alpha, so transparent pixels do not darken the edges.
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let [r, g, b, a] = pixel(x, y);
                    sum[0] += r * a;
                    sum[1] += g * a;
                    sum[2] += b * a;
                    sum[3] += a;
                }
            }
            let (n, a) = (((x1 - x0) * (y1 - y0)) as u64, sum[3]);
            if a == 0 {
                out.extend([0; 4]);
            } else {
                out.extend([0, 1, 2].map(|i| ((sum[i] + a / 2) / a) as u8));
                out.push(((a + n / 2) / n) as u8);
            }
        }
    }
    let mut png_out = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_out, tw as u32, th as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&out).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(png_out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_root() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("coocoo-icon-{}", coocoo_proto::util::new_id()))
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn project(files: &[&str]) -> std::path::PathBuf {
        let root = new_root();
        for f in files {
            put(&root, f, b"x");
        }
        root
    }

    fn found(files: &[&str]) -> Option<String> {
        let root = project(files);
        let icon = find_blocking(&root).map(|i| i.path);
        std::fs::remove_dir_all(root).ok();
        icon
    }

    /// A `side`×`side` RGBA PNG; `noise` makes it compress badly (large files).
    fn png(side: u32, noise: bool) -> Vec<u8> {
        let mut seed = 0x2545_f491_u32;
        let pixels: Vec<u8> = (0..side * side * 4)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                if noise { (seed >> 16) as u8 } else { (i % 251) as u8 }
            })
            .collect();
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, side, side);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        out
    }

    fn icns(entries: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = b"icns\0\0\0\0".to_vec();
        for (kind, data) in entries {
            out.extend_from_slice(*kind);
            out.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
            out.extend_from_slice(data);
        }
        let len = (out.len() as u32).to_be_bytes();
        out[4..8].copy_from_slice(&len);
        out
    }

    /// Detected path and the size of the PNG `projects.icon` serves for it.
    async fn detect(root: &Path) -> Option<(String, (u32, u32))> {
        let icon = find_blocking(root)?;
        let served = read(root, &icon).await.unwrap();
        assert_eq!(served["mime"], "image/png");
        let bytes = base64::engine::general_purpose::STANDARD.decode(served["data"].as_str().unwrap()).unwrap();
        Some((icon.path, png_size(&bytes).unwrap()))
    }

    #[test]
    fn picks_icons_over_logos_and_vector_over_raster() {
        assert_eq!(found(&["docs/logo.svg", "public/favicon.ico"]).as_deref(), Some("public/favicon.ico"));
        assert_eq!(found(&["public/favicon.ico", "static/favicon.svg"]).as_deref(), Some("static/favicon.svg"));
        assert_eq!(found(&["src-tauri/icons/icon.svg", "src-tauri/icons/128x128.png"]).as_deref(), Some("src-tauri/icons/icon.svg"));
        assert_eq!(found(&["README.md", "logo.png"]).as_deref(), Some("logo.png"));
    }

    #[test]
    fn root_wins_ties_and_case_is_ignored() {
        assert_eq!(found(&["public/favicon.png", "Favicon.PNG"]).as_deref(), Some("Favicon.PNG"));
    }

    #[test]
    fn searches_one_level_down_after_the_root() {
        assert_eq!(found(&["cockpit/public/icons/icon.svg", "README.md"]).as_deref(), Some("cockpit/public/icons/icon.svg"));
        assert_eq!(
            found(&["android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.png", "ios/Icon1024.png"]).as_deref(),
            Some("android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.png")
        );
        assert_eq!(found(&["web/public/favicon.svg", "favicon.svg"]).as_deref(), Some("favicon.svg"));
        assert_eq!(found(&["b/public/favicon.png", "a/public/favicon.png"]).as_deref(), Some("a/public/favicon.png"));
        assert_eq!(found(&["node_modules/favicon.svg", ".hidden/favicon.svg", "a/x/favicon.svg"]), None);
    }

    #[test]
    fn other_repositories_inside_are_not_searched() {
        // A folder that collects projects, one of them named like a searched place.
        assert_eq!(found(&["VoltPlan/.git/HEAD", "VoltPlan/public/favicon.svg", "web/.git/HEAD", "web/favicon.svg"]), None);
        // A monorepo's subfolder and a submodule (`.git` file) belong to the project.
        let mixed = ["other/.git/HEAD", "other/favicon.svg", ".git/HEAD"];
        assert_eq!(found(&[&mixed[..], &["ui/public/favicon.png"]].concat()).as_deref(), Some("ui/public/favicon.png"));
        assert_eq!(found(&[&mixed[..], &["sub/.git", "sub/public/favicon.png"]].concat()).as_deref(), Some("sub/public/favicon.png"));

        // The same for asset catalogs, at any depth.
        let catalog = |marker: &str| {
            let root = project(&[".git/HEAD", marker]);
            put(&root, "apps/ios/Assets.xcassets/AppIcon.appiconset/Icon.png", &png(32, false));
            let icon = find_blocking(&root).map(|i| i.path);
            std::fs::remove_dir_all(root).ok();
            icon
        };
        assert_eq!(catalog("apps/ios/.git/HEAD"), None);
        for belongs in ["apps/ios/.git", "apps/ios/README.md"] {
            assert_eq!(catalog(belongs).as_deref(), Some("apps/ios/Assets.xcassets/AppIcon.appiconset/Icon.png"), "{belongs}");
        }
    }

    #[test]
    fn nothing_and_non_files() {
        assert_eq!(found(&["src/main.rs"]), None);
        let root = project(&["src/main.rs"]);
        std::fs::create_dir_all(root.join("icon.png")).unwrap();
        std::fs::write(root.join("favicon.ico"), b"").unwrap();
        assert_eq!(find_blocking(&root), None);
        std::fs::remove_dir_all(root).ok();
    }

    #[tokio::test]
    async fn macos_app_bundle_icns() {
        // The lommy.ai layout: the `.icns` in `App/Bundle/`, its 16 px template, a build copy and
        // state avatars that are no app icon.
        let root = project(&["App/Bundle/lommy-16.png", "App/Sources/LommyAI/Resources/Avatar/idle.svg", "README.md"]);
        let file = icns(&[(b"TOC ", vec![0; 16]), (b"ic10", png(512, false)), (b"ic07", png(128, false)), (b"ic11", png(32, false))]);
        put(&root, "App/Bundle/LommyAI.icns", &file);
        put(&root, "build/Lommy AI.app/Contents/Resources/LommyAI.icns", &file);
        assert_eq!(detect(&root).await, Some(("App/Bundle/LommyAI.icns".into(), (128, 128))));
        std::fs::remove_dir_all(root).ok();

        // Only a 512 px image: sent scaled down.
        let root = new_root();
        put(&root, "Resources/AppIcon.icns", &icns(&[(b"ic10", png(512, false))]));
        assert_eq!(detect(&root).await, Some(("Resources/AppIcon.icns".into(), (128, 128))));
        std::fs::remove_dir_all(root).ok();

        // Only smaller ones: the largest.
        let root = new_root();
        put(&root, "My App.icns", &icns(&[(b"icp4", png(16, false)), (b"ic12", png(64, false)), (b"ic11", png(32, false))]));
        assert_eq!(detect(&root).await, Some(("My App.icns".into(), (64, 64))));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn icns_ranking() {
        let ok = icns(&[(b"ic07", png(128, false))]);
        let with = |files: &[&str], icns_files: &[&str]| {
            let root = project(files);
            for f in icns_files {
                put(&root, f, &ok);
            }
            let icon = find_blocking(&root).map(|i| i.path);
            std::fs::remove_dir_all(root).ok();
            icon
        };
        // App-named `.icns` files rank after every known name, `icon.icns` after `icon.png`.
        assert_eq!(with(&["docs/logo.svg"], &["Resources/App.icns"]).as_deref(), Some("docs/logo.svg"));
        assert_eq!(with(&["src-tauri/icons/icon.png"], &["src-tauri/icons/icon.icns"]).as_deref(), Some("src-tauri/icons/icon.png"));
        assert_eq!(with(&["docs/logo.svg"], &["icon.icns"]).as_deref(), Some("icon.icns"));
        // Several in one place: by name; the root before one directory down.
        assert_eq!(with(&[], &["Bundle/Zed.icns", "Bundle/Alpha.icns"]).as_deref(), Some("Bundle/Alpha.icns"));
        assert_eq!(with(&[], &["App/Bundle/App.icns", "Bundle/App.icns"]).as_deref(), Some("Bundle/App.icns"));
        // Too deep or in skipped directories.
        assert_eq!(with(&[], &["build/X.app/Contents/Resources/X.icns", "a/b/c/X.icns"]), None);
    }

    #[test]
    fn damaged_icns_files_fall_back() {
        // A damaged `A.icns` loses to a good `B.icns` (it would win by name) and to an asset
        // catalog icon (ranked after every `.icns`).
        let check = |bytes: &[u8]| {
            let root = new_root();
            put(&root, "Bundle/A.icns", bytes);
            let alone = find_blocking(&root).map(|i| i.path);
            put(&root, "Assets.xcassets/AppIcon.appiconset/Icon.png", &png(32, false));
            let catalog = find_blocking(&root).map(|i| i.path);
            put(&root, "Bundle/B.icns", &icns(&[(b"ic07", png(32, false))]));
            let icns = find_blocking(&root).map(|i| i.path);
            std::fs::remove_dir_all(root).ok();
            match (alone, catalog.as_deref(), icns.as_deref()) {
                (None, Some("Assets.xcassets/AppIcon.appiconset/Icon.png"), Some("Bundle/B.icns")) => None,
                (alone, ..) => alone,
            }
        };
        let full = icns(&[(b"ic07", png(128, false)), (b"ic08", png(256, false))]);
        // Old bitmaps and JPEG 2000 only, no magic, too short, a zero entry length, an empty file.
        let jp2 = [b"\0\0\0\x0cjP  \r\n\x87\n".as_slice(), &[0; 32]].concat();
        assert_eq!(check(&icns(&[(b"is32", vec![1; 300]), (b"ic08", jp2)])), None);
        assert_eq!(check(&full[4..]), None);
        assert_eq!(check(b"icns\0\0"), None);
        let mut zero = full.clone();
        zero[12..16].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(check(&zero), None);
        assert_eq!(check(b""), None);
        // A PNG entry with a broken `IHDR`; truncated within the first entry.
        let mut broken = icns(&[(b"ic07", png(128, false))]);
        broken[8 + 8 + 12..8 + 8 + 16].copy_from_slice(b"XXXX");
        assert_eq!(check(&broken), None);
        assert_eq!(check(&full[..40]), None);
        // Truncated within the second entry: the first still counts.
        let cut = icns(&[(b"ic07", png(128, false))]).len() + 20;
        assert_eq!(check(&full[..cut]).as_deref(), Some("Bundle/A.icns"));
        let root = new_root();
        put(&root, "Bundle/App.icns", &full[..cut]);
        let icon = find_blocking(&root).unwrap();
        assert!(tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(read(&root, &icon)).is_ok());
        std::fs::remove_dir_all(root).ok();
    }

    fn contents(images: &[(&str, bool)]) -> Vec<u8> {
        let images: Vec<Value> = images
            .iter()
            .map(|(name, dark)| {
                let mut image = json!({ "filename": name, "idiom": "universal", "platform": "ios", "size": "1024x1024" });
                if *dark {
                    image["appearances"] = json!([{ "appearance": "luminosity", "value": "dark" }]);
                }
                image
            })
            .collect();
        serde_json::to_vec(&json!({ "images": images, "info": { "author": "xcode", "version": 1 } })).unwrap()
    }

    #[tokio::test]
    async fn xcode_app_icon_sets() {
        // Flutter/iOS: one large 1024 px PNG (over `MAX_BYTES`) and a dark variant.
        let root = project(&["ios/Runner/AppDelegate.swift"]);
        let set = "ios/Runner/Assets.xcassets/AppIcon.appiconset";
        put(&root, &format!("{set}/Contents.json"), &contents(&[("Dark.png", true), ("Icon1024.png", false)]));
        let big = png(600, true);
        assert!(big.len() as u64 > MAX_BYTES);
        put(&root, &format!("{set}/Icon1024.png"), &big);
        put(&root, &format!("{set}/Dark.png"), &png(64, false));
        assert_eq!(detect(&root).await, Some((format!("{set}/Icon1024.png"), (128, 128))));
        // Ranked after every other icon, `.icns` included.
        put(&root, "Bundle/Runner.icns", &icns(&[(b"ic07", png(128, false))]));
        assert_eq!(find_blocking(&root).unwrap().path, "Bundle/Runner.icns");
        put(&root, "docs/logo.svg", b"x");
        assert_eq!(find_blocking(&root).unwrap().path, "docs/logo.svg");
        std::fs::remove_dir_all(root).ok();

        // Deep Swift package layout, several sizes, without `Contents.json`, `AppIcon` first.
        let root = new_root();
        let set = "App/Sources/Lommy/Resources/Assets.xcassets/AppIcon.appiconset";
        for side in [16, 64, 256, 180] {
            put(&root, &format!("{set}/icon_{side}.png"), &png(side, false));
        }
        put(&root, "App/Sources/Lommy/Resources/Assets.xcassets/AAA.appiconset/a.png", &png(128, false));
        assert_eq!(detect(&root).await, Some((format!("{set}/icon_180.png"), (180, 180))));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn app_icon_set_limits() {
        let at = |catalog: &str| {
            let root = new_root();
            put(&root, &format!("{catalog}/AppIcon.appiconset/Icon.png"), &png(32, false));
            let icon = find_blocking(&root).map(|i| i.path);
            std::fs::remove_dir_all(root).ok();
            icon
        };
        assert_eq!(at("Assets.xcassets").as_deref(), Some("Assets.xcassets/AppIcon.appiconset/Icon.png"));
        assert_eq!(at("a/b/c/d/Assets.xcassets").as_deref(), Some("a/b/c/d/Assets.xcassets/AppIcon.appiconset/Icon.png"));
        assert_eq!(at("a/b/c/d/e/Assets.xcassets"), None);
        assert_eq!(at("build/Assets.xcassets"), None);
        assert_eq!(at(".hidden/Assets.xcassets"), None);
        assert_eq!(at("X.xcodeproj/Assets.xcassets"), None);

        // Dark only, non-PNG and broken files: nothing.
        let root = new_root();
        let set = "Assets.xcassets/AppIcon.appiconset";
        put(&root, &format!("{set}/Contents.json"), &contents(&[("Dark.png", true), ("Icon.jpg", false), ("Broken.png", false)]));
        put(&root, &format!("{set}/Dark.png"), &png(64, false));
        put(&root, &format!("{set}/Icon.jpg"), b"x");
        put(&root, &format!("{set}/Broken.png"), &png(64, false)[..20]);
        assert_eq!(find_blocking(&root), None);
        std::fs::remove_dir_all(root).ok();
    }
}
