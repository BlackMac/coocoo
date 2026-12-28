//! Pictures of posts: checked, measured, and stored without what a camera or program wrote into them
//! (place, device, author, comments).

use coocoo_proto::{ApiError, ApiResult};

use crate::image;

pub(super) const MAX_BYTES: usize = 5 * 1024 * 1024;

pub(super) struct Picture {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub width: u32,
    pub height: u32,
}

/// `bytes` of the file `name` as they are stored; `clean` goes over the text of a drawing (SVG).
pub(super) fn read(name: &str, bytes: Vec<u8>, clean: impl FnOnce(String) -> ApiResult<String>) -> ApiResult<Picture> {
    let bad = |why: &str| ApiError::invalid(format!("not stored: {name} {why}"));
    if bytes.len() > MAX_BYTES {
        return Err(bad("is larger than 5 MiB"));
    }
    if let Some((width, height)) = image::dimensions(&bytes).filter(|(w, h)| *w > 0 && *h > 0) {
        let (ext, bytes) = match &bytes {
            b if b.starts_with(b"\x89PNG") => ("png", png(b)),
            b if b.starts_with(&[0xff, 0xd8]) => ("jpg", jpeg(b)),
            b if b.starts_with(b"RIFF") => ("webp", webp(b)),
            _ => return Err(bad("is a GIF: take a PNG, JPEG, WebP or SVG")),
        };
        // Phones store a picture as the sensor saw it, and beside it how to turn it.
        let bytes = bytes.ok_or_else(|| bad("is damaged"))?;
        let turned = ext == "jpg" && orientation(&bytes).is_some_and(|o| o >= 5);
        let (width, height) = if turned { (height, width) } else { (width, height) };
        return Ok(Picture { bytes, ext, width, height });
    }
    let Some(text) = String::from_utf8(bytes).ok().filter(|t| t.contains("<svg")) else {
        return Err(bad("is no PNG, JPEG, WebP or SVG"));
    };
    let text = clean(text)?;
    let (width, height) = svg_size(&text).unwrap_or((1600, 900));
    Ok(Picture { bytes: text.into_bytes(), ext: "svg", width, height })
}

pub(super) fn mime(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next()? {
        "svg" => Some("image/svg+xml"),
        ext => image::mime(ext),
    }
}

/// Only the chunks that make the picture.
fn png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = bytes.get(..8)?.to_vec();
    let mut at = 8;
    while at < bytes.len() {
        let len = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        let chunk = bytes.get(at..at.checked_add(len)?.checked_add(12)?)?;
        let kind = &chunk[4..8];
        if !matches!(kind, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME") {
            out.extend_from_slice(chunk);
        }
        if kind == b"IEND" {
            return Some(out);
        }
        at += chunk.len();
    }
    None
}

/// A marker and its whole segment.
type Segment<'a> = (u8, &'a [u8]);

/// The segments before the picture data, and where the data begin.
fn segments(bytes: &[u8]) -> Option<(Vec<Segment<'_>>, usize)> {
    let (mut all, mut at) = (Vec::new(), 2);
    loop {
        let start = at;
        if *bytes.get(at)? != 0xff {
            return None;
        }
        while *bytes.get(at)? == 0xff {
            at += 1;
        }
        let marker = bytes[at];
        if marker == 0xda {
            return Some((all, start));
        }
        let len = u16::from_be_bytes(bytes.get(at + 1..at + 3)?.try_into().ok()?) as usize;
        at += 1 + len;
        all.push((marker, bytes.get(start..at)?));
    }
}

/// Without EXIF, XMP, comments and the like; how to turn it stays, and the colours (ICC, Adobe).
fn jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let (all, data) = segments(bytes)?;
    let mut out = vec![0xff, 0xd8];
    if let Some(o) = orientation(bytes).filter(|o| *o != 1) {
        // EXIF with nothing but the orientation.
        out.extend_from_slice(b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0");
        out.extend_from_slice(&[o, 0, 0, 0, 0, 0, 0]);
    }
    for (marker, segment) in all {
        if !matches!(marker, 0xe1 | 0xe3..=0xed | 0xef | 0xfe) {
            out.extend_from_slice(segment);
        }
    }
    // Nothing after the end: some phones append a film or a second picture.
    let rest = &bytes[data..];
    let end = rest.windows(2).position(|w| w == [0xff, 0xd9]).map_or(rest.len(), |at| at + 2);
    out.extend_from_slice(&rest[..end]);
    Some(out)
}

/// The EXIF orientation (1–8) of a JPEG.
fn orientation(bytes: &[u8]) -> Option<u8> {
    let (all, _) = segments(bytes)?;
    let exif = all.iter().find_map(|(m, s)| (*m == 0xe1).then(|| s.get(4..)?.strip_prefix(b"Exif\0\0")).flatten())?;
    let little = exif.starts_with(b"II");
    let u16_at = |at: usize| {
        let b: [u8; 2] = exif.get(at..at + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let b: [u8; 4] = exif.get(4..8)?.try_into().ok()?;
    let dir = if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as usize;
    let count = u16_at(dir)? as usize;
    let entry = (0..count).map(|n| dir + 2 + n * 12).find(|at| u16_at(*at) == Some(0x0112))?;
    u16_at(entry + 8).filter(|o| (1..=8).contains(o)).map(|o| o as u8)
}

fn webp(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = bytes.get(..12)?.to_vec();
    let mut at = 12;
    while at < bytes.len() {
        let len = u32::from_le_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let end = (at + 8).checked_add(len)?;
        let chunk = bytes.get(at..end)?;
        if !matches!(&chunk[..4], b"EXIF" | b"XMP ") {
            let start = out.len();
            out.extend_from_slice(chunk);
            if &chunk[..4] == b"VP8X" && len > 0 {
                // Says no more that they are there.
                out[start + 8] &= !(0x08 | 0x04);
            }
            if len % 2 == 1 {
                out.push(0);
            }
        }
        at = end + len % 2;
    }
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(out)
}

/// From `viewBox`, else `width` and `height`, of the outermost element.
fn svg_size(text: &str) -> Option<(u32, u32)> {
    let tag = &text[text.find("<svg")?..];
    let tag = &tag[..tag.find('>')?];
    let attr = |name: &str| {
        let at = tag.match_indices(name).map(|(at, _)| at).find(|at| tag[..*at].ends_with(char::is_whitespace))?;
        let value = tag[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next().filter(|q| matches!(q, '"' | '\''))?;
        value[1..].split(quote).next()
    };
    let round = |w: f64, h: f64| (w >= 1.0 && h >= 1.0 && w < 1e5 && h < 1e5).then_some((w.round() as u32, h.round() as u32));
    let boxed = attr("viewBox").and_then(|v| {
        let n: Vec<f64> = v.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect();
        round(*n.get(2)?, *n.get(3)?)
    });
    let px = |name: &str| attr(name)?.trim().trim_end_matches("px").parse::<f64>().ok();
    boxed.or_else(|| round(px("width")?, px("height")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32).to_be_bytes()[..], kind, data, &[0; 4]].concat()
    }

    fn has(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|w| w == part)
    }

    fn stored(bytes: Vec<u8>) -> Picture {
        read("x", bytes, |_| panic!("not a drawing")).unwrap()
    }

    #[test]
    fn png_loses_its_notes() {
        let head = chunk(b"IHDR", &[0, 0, 0, 40, 0, 0, 0, 30, 8, 6, 0, 0, 0]);
        let bytes = [b"\x89PNG\r\n\x1a\n".to_vec(), head, chunk(b"tEXt", b"Author\0Mia"), chunk(b"IDAT", b"pixels"), chunk(b"IEND", b""), b"Mia".to_vec()].concat();
        let p = stored(bytes.clone());
        assert_eq!((p.ext, p.width, p.height), ("png", 40, 30));
        assert!(has(&p.bytes, b"pixels") && !has(&p.bytes, b"Mia"));
        assert!(read("x", bytes[..40].to_vec(), Ok).is_err(), "cut off");
    }

    #[test]
    fn jpeg_keeps_only_how_to_turn_it() {
        // Orientation 6 and a place beside it.
        let exif = [&b"\xff\xe1\x00\x3eExif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0"[..], b"Musterstrasse 1, Musterstadt"].concat();
        assert_eq!(exif.len(), 2 + 0x3e);
        let frame = b"\xff\xc0\x00\x11\x08\x03\xd4\x06\x20\0\0\0\0\0\0\0\0\0\0";
        let bytes = [&b"\xff\xd8"[..], &exif, b"\xff\xfe\x00\x05Mia", frame, b"\xff\xda\x00\x02pixels\xff\xd9", b"film"].concat();
        let p = stored(bytes);
        assert_eq!((p.width, p.height), (980, 1568), "turned");
        assert!(has(&p.bytes, b"pixels") && ![&b"Muster"[..], b"Mia", b"film"].iter().any(|t| has(&p.bytes, t)));
        assert_eq!(orientation(&p.bytes), Some(6));
        assert_eq!(image::dimensions(&p.bytes), Some((1568, 980)), "still a picture");
    }

    #[test]
    fn webp_loses_exif() {
        let part = |kind: &[u8; 4], data: &[u8]| [kind, &(data.len() as u32).to_le_bytes()[..], data, &[0][..data.len() % 2]].concat();
        let body = [part(b"VP8X", &[0x0c, 0, 0, 0, 9, 0, 0, 4, 0, 0]), part(b"VP8 ", b"pixel"), part(b"EXIF", b"Musterstadt")].concat();
        let bytes = [b"RIFF", &(body.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &body].concat();
        let p = stored(bytes);
        assert_eq!((p.width, p.height, p.bytes[20]), (10, 5, 0));
        assert!(has(&p.bytes, b"pixel") && !has(&p.bytes, b"Muster"));
        assert_eq!(u32::from_le_bytes(p.bytes[4..8].try_into().unwrap()) as usize, p.bytes.len() - 8);
    }

    #[test]
    fn drawings_have_a_size_and_go_through_the_check() {
        let p = read("x.svg", b"<svg xmlns='a' viewBox=\"0 0 320 200\"><text>secret</text></svg>".to_vec(), |t| Ok(t.replace("secret", "…"))).unwrap();
        assert_eq!((p.ext, p.width, p.height), ("svg", 320, 200));
        assert!(!has(&p.bytes, b"secret"));
        assert_eq!(svg_size("<svg stroke-width=\"2\" width='40px' height='20'>"), Some((40, 20)));
        assert!(read("x", b"hello".to_vec(), Ok).is_err());
        assert!(read("x", b"GIF89a\x10\x02\x20\x01".to_vec(), Ok).is_err());
    }
}
