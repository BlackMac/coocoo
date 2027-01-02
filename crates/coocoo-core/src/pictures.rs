//! `GET /api/picture`: the pictures of the Feed, chats, boards and “Needs you” over HTTP.
//!
//! On the WebSocket one large answer holds up all that come after it, so on a slow connection a few
//! pictures make the whole UI wait. Here they have connections of their own, and the browser keeps them.
//!
//! The route asks the method that has the picture, on this daemon or a linked one, so an older linked
//! daemon needs to know nothing of it. With `width` the answer is a smaller copy, made here.

use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use coocoo_proto::ApiError;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use parking_lot::Mutex;
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::app::App;
use crate::openai::{Fail, authorize, call};

const METHODS: [&str; 6] = ["feed.image", "pages.image", "needs.picture", "agents.image", "boards.cardImage", "boards.attachment"];
/// Of the smaller copies, all together.
const MAX_KEPT: usize = 24 << 20;
/// A picture of so few bytes goes out as it is.
const SMALL_ENOUGH: usize = 48 << 10;
/// Bytes a picture may take while it is made smaller (one of 5K takes 59 MB).
const MAX_DECODED: u64 = 96 << 20;
const QUALITY: u8 = 80;

#[derive(Clone)]
struct Picture {
    mime: String,
    bytes: Bytes,
}

/// The smaller copies made last. The browser keeps them too, so this serves other devices.
pub(crate) struct Pictures {
    /// The latest used at the end.
    kept: Mutex<VecDeque<(String, Picture)>>,
    /// They take CPU and memory: few at a time.
    making: Semaphore,
}

impl Default for Pictures {
    fn default() -> Self {
        Self { kept: Mutex::default(), making: Semaphore::new(2) }
    }
}

impl Pictures {
    fn get(&self, key: &str) -> Option<Picture> {
        let mut kept = self.kept.lock();
        let at = kept.iter().position(|(k, _)| k == key)?;
        let found = kept.remove(at)?;
        let picture = found.1.clone();
        kept.push_back(found);
        Some(picture)
    }

    fn keep(&self, key: String, picture: Picture) {
        let mut kept = self.kept.lock();
        kept.retain(|(k, _)| *k != key);
        kept.push_back((key, picture));
        let mut size: usize = kept.iter().map(|(_, p)| p.bytes.len()).sum();
        while size > MAX_KEPT
            && let Some((_, old)) = kept.pop_front()
        {
            size -= old.bytes.len();
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Asked {
    /// Left out: this daemon.
    host: Option<String>,
    method: String,
    /// JSON.
    params: String,
    /// At most so many pixels wide; left out: as it is stored.
    width: Option<u32>,
    /// Tells pictures apart that have the same name one after the other.
    #[serde(default)]
    version: String,
}

pub(crate) async fn serve(State(app): State<Arc<App>>, headers: HeaderMap, Query(asked): Query<Asked>) -> Response {
    let found = match authorize(&app, &headers) {
        Ok(()) => find(&app, asked).await,
        Err(fail) => Err(fail),
    };
    match found {
        Ok(Picture { mime, bytes }) => {
            let headers = [
                (header::CONTENT_TYPE, mime.as_str()),
                // What is stored under a name does not change.
                (header::CACHE_CONTROL, "private, max-age=31536000, immutable"),
                // Nothing kept is shown to who has no token.
                (header::VARY, "Authorization"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                // Drawings (SVG) can carry scripts.
                (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
            ];
            (headers, bytes).into_response()
        }
        Err(fail) => ([(header::CACHE_CONTROL, "no-store")], fail).into_response(),
    }
}

async fn find(app: &Arc<App>, asked: Asked) -> Result<Picture, Fail> {
    let Asked { host, method, params, width, version } = asked;
    if !METHODS.contains(&method.as_str()) {
        return Err(ApiError::invalid(format!("`{method}` has no pictures")).into());
    }
    let key = format!("{} {method} {params} {version} {}", host.as_deref().unwrap_or_default(), width.unwrap_or_default());
    if width.is_some()
        && let Some(kept) = app.pictures.get(&key)
    {
        return Ok(kept);
    }
    #[derive(Deserialize)]
    struct Stored {
        mime: String,
        data: String,
    }
    let params = serde_json::from_str(&params).map_err(ApiError::from)?;
    let Stored { mime, data } = serde_json::from_value(call(app, host.as_deref(), &method, params).await?).map_err(ApiError::internal)?;
    if !mime.starts_with("image/") {
        return Err(ApiError::invalid("that is no picture").into());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(ApiError::internal)?;
    let stored = Picture { mime, bytes: bytes.into() };
    let Some(width) = width else { return Ok(stored) };
    let _making = app.pictures.making.acquire().await.map_err(ApiError::internal)?;
    let bytes = stored.bytes.clone();
    let made = tokio::task::spawn_blocking(move || smaller(&bytes, width.clamp(64, 2048))).await.map_err(ApiError::internal)?;
    let picture = made.unwrap_or(stored);
    app.pictures.keep(key, picture.clone());
    Ok(picture)
}

/// A copy at most `width` wide that takes fewer bytes; `None`: the picture is best sent as it is,
/// also because it moves or cannot be read.
fn smaller(bytes: &[u8], width: u32) -> Option<Picture> {
    if bytes.len() <= SMALL_ENOUGH {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let moves = match reader.format()? {
        ImageFormat::Png => PngDecoder::new(Cursor::new(bytes)).ok()?.is_apng().ok()?,
        ImageFormat::WebP => WebPDecoder::new(Cursor::new(bytes)).ok()?.has_animation(),
        ImageFormat::Jpeg => false,
        _ => true,
    };
    if moves {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let colours = decoder.icc_profile().ok()?.filter(|_| decoder.color_type().has_color());
    let turned = decoder.orientation().ok()?;
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(turned);
    if picture.width() > width {
        // Long pages are cut off where they are shown, so only the width counts.
        picture = picture.resize(width, u32::MAX, FilterType::CatmullRom);
    }
    let mut out = Vec::new();
    let see_through = picture.color().has_alpha() && picture.to_rgba8().pixels().any(|p| p.0[3] < 255);
    let mime = if see_through {
        picture.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).ok()?;
        "image/png"
    } else {
        let mut encoder = JpegEncoder::new_with_quality(&mut out, QUALITY);
        if let Some(colours) = colours {
            image::ImageEncoder::set_icc_profile(&mut encoder, colours).ok()?;
        }
        picture.to_rgb8().write_with_encoder(encoder).ok()?;
        "image/jpeg"
    };
    (out.len() < bytes.len()).then(|| Picture { mime: mime.to_owned(), bytes: out.into() })
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;

    fn png(picture: DynamicImage) -> Vec<u8> {
        let mut out = Vec::new();
        picture.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
        out
    }

    /// Something no format makes small.
    fn noise(x: u32, y: u32) -> u8 {
        (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)).wrapping_mul(2_654_435_761).to_be_bytes()[0]
    }

    #[test]
    fn a_large_picture_gets_narrower_and_lighter() {
        let bytes = png(RgbImage::from_fn(1600, 1000, |x, y| Rgb([noise(x, y), 90, 200])).into());
        let small = smaller(&bytes, 960).unwrap();
        assert_eq!(small.mime, "image/jpeg");
        assert!(small.bytes.len() * 3 < bytes.len(), "{} of {}", small.bytes.len(), bytes.len());
        let read = image::load_from_memory(&small.bytes).unwrap();
        assert_eq!((read.width(), read.height()), (960, 600));
        let narrow = image::load_from_memory(&smaller(&bytes, 2000).unwrap().bytes).unwrap();
        assert_eq!(narrow.width(), 1600, "never larger than it is");
    }

    #[test]
    fn what_shows_the_ground_stays_see_through() {
        let bytes = png(RgbaImage::from_fn(800, 500, |x, y| Rgba([noise(x, y), 90, 200, if x < 400 { 0 } else { 255 }])).into());
        let small = smaller(&bytes, 400).unwrap();
        assert_eq!(small.mime, "image/png");
        let read = image::load_from_memory(&small.bytes).unwrap().to_rgba8();
        assert_eq!((read.width(), read.get_pixel(10, 10).0[3], read.get_pixel(390, 10).0[3]), (400, 0, 255));
    }

    #[test]
    fn a_photo_is_turned_as_it_says() {
        let mut photo = Vec::new();
        RgbImage::from_fn(900, 600, |x, y| Rgb([noise(x, y), 90, 200])).write_with_encoder(JpegEncoder::new_with_quality(&mut photo, 95)).unwrap();
        let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        let bytes = [&photo[..2], exif, &photo[2..]].concat();
        let read = image::load_from_memory(&smaller(&bytes, 300).unwrap().bytes).unwrap();
        assert_eq!((read.width(), read.height()), (300, 450));
    }

    #[test]
    fn what_is_small_or_cannot_be_read_goes_out_as_it_is() {
        assert!(smaller(&png(RgbImage::new(1600, 1000).into()), 960).is_none());
        assert!(smaller(&vec![b'<'; 90_000], 960).is_none(), "a drawing");
        let bytes = png(RgbImage::from_fn(1600, 1000, |x, y| Rgb([noise(x, y), 90, 200])).into());
        assert!(smaller(&bytes[..bytes.len() / 2], 960).is_none(), "cut off");
    }

    #[test]
    fn the_latest_used_are_kept() {
        let pictures = Pictures::default();
        let of = |mb: usize| Picture { mime: "image/jpeg".into(), bytes: vec![0; mb << 20].into() };
        for key in ["a", "b"] {
            pictures.keep(key.into(), of(10));
        }
        assert!(pictures.get("a").is_some());
        pictures.keep("c".into(), of(10));
        assert_eq!(["a", "b", "c"].map(|k| pictures.get(k).is_some()), [true, false, true]);
    }
}
