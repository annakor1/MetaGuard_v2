use crate::make_tag;
use little_exif::endian::Endian;
use little_exif::exif_tag::ExifTag;
use little_exif::exif_tag_format::ExifTagFormat;
use little_exif::ifd::ExifTagGroup;
use metaguard_core::{AppError, DeleteScope, FileProbe, Tag, TagChange, WriteReport};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::OnceLock;

type Catalog = HashMap<String, (u16, ExifTagGroup)>;

/// Catalog is derived from the library, not from a hand-written list of fields.
fn catalog() -> &'static Catalog {
    static CAT: OnceLock<Catalog> = OnceLock::new();
    CAT.get_or_init(|| {
        let mut map = Catalog::new();
        for group in [
            ExifTagGroup::GENERIC,
            ExifTagGroup::EXIF,
            ExifTagGroup::GPS,
            ExifTagGroup::INTEROP,
        ] {
            for hex in 0u16..=u16::MAX {
                if let Ok(tag) = ExifTag::from_u16(hex, &group) {
                    // Structural offset/data tags are managed by the library
                    // and must not be offered as user-editable metadata.
                    if !tag.is_writable() {
                        continue;
                    }
                    let name = format!("{tag:?}")
                        .split('(')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if !name.is_empty() {
                        map.entry(name).or_insert((hex, group));
                    }
                }
            }
        }
        map
    })
}

pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let mut tags = Vec::new();
    let is_tiff = probe.header.starts_with(b"II*\0") || probe.header.starts_with(b"MM\0*");
    let writable_tag = |name: &str| {
        writable(name) && !(is_tiff && is_tiff_structural(name))
    };

    // EXIF (JPEG/TIFF/PNG/WebP when present)
    let file = File::open(&probe.path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut reader = BufReader::new(file);
    let mut exif_read = false;
    if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
        exif_read = true;
        for field in exif.fields() {
            let name = field.tag.to_string();
            let group = if name.starts_with("GPS") { "GPS" } else { "EXIF" };
            let mut value = field.display_value().with_unit(&exif).to_string();
            // kamadak-exif renders ASCII text values with surrounding quotes; strip them
            // so the tag value matches the original string and writes round-trip.
            if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
                value = value[1..value.len() - 1].to_string();
            }
            tags.push(make_tag(group, &name, value, writable_tag(&name)));
        }
    }
    // little_exif stores PNG EXIF in a zTXt "Raw profile type exif" chunk that
    // kamadak-exif does not parse. Fall back to little_exif so PNG metadata
    // written by our engine is visible again on reload.
    if !exif_read {
        for mut tag in read_with_little_exif(&probe.path) {
            if !writable_tag(&tag.key.name) {
                tag.writable = false;
            }
            tags.push(tag);
        }
    }

    // PNG text chunks (tEXt/iTXt/zTXt) - read-only metadata.
    if let Ok(png_tags) = read_png_text_chunks(&probe.path) {
        tags.extend(png_tags);
    }

    // Generic file/container markers (read-only) to surface more metadata.
    if let Ok(extra) = read_generic_image_markers(&probe.path) {
        for (group, name, value) in extra {
            // avoid duplicates by name+value in same group
            if !tags.iter().any(|t| t.key.group.as_str() == group && t.key.name == name && t.value.display() == value) {
                tags.push(make_tag(&group, &name, value, false));
            }
        }
    }

    Ok(tags)
}

fn writable(name: &str) -> bool {
    if matches!(
        name,
        "ExifOffset" | "GPSInfo" | "InteropOffset"
    ) {
        return false;
    }
    catalog().contains_key(name)
}

fn is_tiff_structural(name: &str) -> bool {
    matches!(
        name,
        "ImageWidth"
            | "ImageLength"
            | "BitsPerSample"
            | "Compression"
            | "PhotometricInterpretation"
            | "StripOffsets"
            | "SamplesPerPixel"
            | "RowsPerStrip"
            | "StripByteCounts"
            | "PlanarConfiguration"
            | "XResolution"
            | "YResolution"
            | "ResolutionUnit"
            | "ColorMap"
            | "TileWidth"
            | "TileLength"
            | "TileOffsets"
            | "TileByteCounts"
            | "ExtraSamples"
            | "SampleFormat"
            | "Predictor"
            | "JPEGTables"
            | "YCbCrSubSampling"
            | "ThumbnailOffset"
            | "ThumbnailLength"
    )
}

fn tag_from_name(name: &str, value: &str) -> Option<ExifTag> {
    let (hex, group) = *catalog().get(name)?;
    let template = ExifTag::from_u16(hex, &group).ok()?;
    let format = template.format();
    let normalized = normalize_value(name, format, value);
    let raw = encode_value(format, &normalized)?;
    ExifTag::from_u16_with_data(hex, &format, &raw, &Endian::Little, &group).ok()
}

fn read_with_little_exif(path: &Path) -> Vec<Tag> {
    let Ok(metadata) = little_exif::metadata::Metadata::new_from_path(path) else {
        return Vec::new();
    };
    let endian = metadata.get_endian();
    let mut tags = Vec::new();
    for ifd in metadata.get_ifds() {
        for tag in ifd.get_tags() {
            let debug = format!("{tag:?}");
            let name = debug.split('(').next().unwrap_or("").to_string();
            if name.is_empty() || name.starts_with("Unknown") {
                continue;
            }
            let format = tag.format();
            let raw = tag.value_as_u8_vec(&endian);
            let value = format_little_value(format, &raw, &endian);
            if value.is_empty() {
                continue;
            }
            let group = if name.starts_with("GPS") { "GPS" } else { "EXIF" };
            let is_writable = tag.is_writable() && writable(&name);
            tags.push(make_tag(group, &name, value, is_writable));
        }
    }
    tags
}

fn format_little_value(format: ExifTagFormat, bytes: &[u8], endian: &Endian) -> String {
    let big = matches!(endian, Endian::Big);
    match format {
        ExifTagFormat::STRING => {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            String::from_utf8_lossy(&bytes[..end]).trim().to_string()
        }
        ExifTagFormat::INT8U => bytes.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", "),
        ExifTagFormat::INT8S => bytes
            .iter()
            .map(|b| (*b as i8).to_string())
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::INT16U => bytes
            .chunks_exact(2)
            .map(|c| {
                let v = if big {
                    u16::from_be_bytes([c[0], c[1]])
                } else {
                    u16::from_le_bytes([c[0], c[1]])
                };
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::INT16S => bytes
            .chunks_exact(2)
            .map(|c| {
                let v = if big {
                    i16::from_be_bytes([c[0], c[1]])
                } else {
                    i16::from_le_bytes([c[0], c[1]])
                };
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::INT32U => bytes
            .chunks_exact(4)
            .map(|c| {
                let v = if big {
                    u32::from_be_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    u32::from_le_bytes([c[0], c[1], c[2], c[3]])
                };
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::INT32S => bytes
            .chunks_exact(4)
            .map(|c| {
                let v = if big {
                    i32::from_be_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    i32::from_le_bytes([c[0], c[1], c[2], c[3]])
                };
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::RATIONAL64U => bytes
            .chunks_exact(8)
            .map(|c| {
                let n = if big {
                    u32::from_be_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    u32::from_le_bytes([c[0], c[1], c[2], c[3]])
                };
                let d = if big {
                    u32::from_be_bytes([c[4], c[5], c[6], c[7]])
                } else {
                    u32::from_le_bytes([c[4], c[5], c[6], c[7]])
                };
                format!("{n}/{d}")
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::RATIONAL64S => bytes
            .chunks_exact(8)
            .map(|c| {
                let n = if big {
                    i32::from_be_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    i32::from_le_bytes([c[0], c[1], c[2], c[3]])
                };
                let d = if big {
                    i32::from_be_bytes([c[4], c[5], c[6], c[7]])
                } else {
                    i32::from_le_bytes([c[4], c[5], c[6], c[7]])
                };
                format!("{n}/{d}")
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::FLOAT => bytes
            .chunks_exact(4)
            .map(|c| {
                let v = if big {
                    f32::from_be_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    f32::from_le_bytes([c[0], c[1], c[2], c[3]])
                };
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::DOUBLE => bytes
            .chunks_exact(8)
            .map(|c| {
                let mut arr = [0u8; 8];
                arr.copy_from_slice(c);
                let v = if big {
                    f64::from_be_bytes(arr)
                } else {
                    f64::from_le_bytes(arr)
                };
                v.to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        ExifTagFormat::UNDEF => {
            if bytes.len() <= 64 && bytes.iter().all(|b| b.is_ascii_graphic() || *b == 0) {
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                String::from_utf8_lossy(&bytes[..end]).trim().to_string()
            } else {
                format!("<binary: {} bytes>", bytes.len())
            }
        }
    }
}

/// Normalize human-readable EXIF values (as shown by kamadak-exif) into the
/// raw representation expected by `encode_value`.
fn normalize_value(name: &str, format: ExifTagFormat, value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let enum_value = match name {
        "ResolutionUnit" => match lower.as_str() {
            s if s.contains("no absolute") || s.contains("none") || s == "1" => Some("1"),
            s if s.contains("inch") => Some("2"),
            s if s.contains("centimeter") || s.contains("cm") => Some("3"),
            _ => None,
        },
        "YCbCrPositioning" => {
            if lower.contains("center") {
                Some("1")
            } else if lower.contains("co-sited") || lower.contains("cosited") {
                Some("2")
            } else {
                None
            }
        }
        "Orientation" => {
            if lower.contains("left") && lower.contains("top") {
                Some("1")
            } else if lower.contains("right") && lower.contains("top") {
                Some("2")
            } else if lower.contains("right") && lower.contains("bottom") {
                Some("3")
            } else if lower.contains("left") && lower.contains("bottom") {
                Some("4")
            } else if lower.contains("left") && lower.contains("top-mirrored") {
                Some("5")
            } else if lower.contains("normal") || lower.contains("horizontal") {
                Some("1")
            } else {
                None
            }
        }
        "Compression" => {
            if lower.contains("uncompressed") || lower.contains("none") {
                Some("1")
            } else if lower.contains("jpeg") {
                Some("6")
            } else if lower.contains("deflate") {
                Some("8")
            } else if lower.contains("packbits") {
                Some("32773")
            } else {
                None
            }
        }
        "PhotometricInterpretation" => match lower.as_str() {
            "white is zero" => Some("0"),
            "black is zero" => Some("1"),
            "rgb" => Some("2"),
            "palette" | "palette color" => Some("3"),
            "transparency mask" => Some("4"),
            "cmyk" => Some("5"),
            "ycbcr" => Some("6"),
            _ => None,
        },
        "PlanarConfiguration" => {
            if lower.contains("chunky") {
                Some("1")
            } else if lower.contains("planar") {
                Some("2")
            } else {
                None
            }
        }
        "ColorSpace" => {
            if lower.contains("srgb") {
                Some("1")
            } else if lower.contains("adobe") {
                Some("2")
            } else if lower.contains("uncalibrated") {
                Some("65535")
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(v) = enum_value {
        return v.to_string();
    }
    if format == ExifTagFormat::STRING || format == ExifTagFormat::UNDEF {
        return trimmed.to_string();
    }
    // Multi-component formats may be edited as comma-separated values.
    let parts: Vec<String> = trimmed
        .split(',')
        .map(|part| first_number_token(part.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    if !parts.is_empty() {
        return parts.join(", ");
    }
    trimmed.to_string()
}

fn first_number_token(input: &str) -> String {
    let trimmed = input.trim();
    let mut out = String::new();
    let mut seen_digit = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() {
            seen_digit = true;
            out.push(ch);
        } else if (ch == '+' || ch == '-') && out.is_empty() {
            out.push(ch);
        } else if ch == '.' || ch == '/' || ch == 'e' || ch == 'E' {
            out.push(ch);
        } else {
            break;
        }
    }
    if seen_digit {
        out
    } else {
        trimmed.to_string()
    }
}

fn dummy_value_for_format(format: ExifTagFormat) -> &'static str {
    match format {
        ExifTagFormat::STRING | ExifTagFormat::UNDEF => "",
        ExifTagFormat::INT8U | ExifTagFormat::INT16U | ExifTagFormat::INT32U
        | ExifTagFormat::INT8S | ExifTagFormat::INT16S | ExifTagFormat::INT32S
        | ExifTagFormat::FLOAT | ExifTagFormat::DOUBLE => "0",
        ExifTagFormat::RATIONAL64U | ExifTagFormat::RATIONAL64S => "0/1",
    }
}

fn tag_for_delete(name: &str) -> Option<ExifTag> {
    let (hex, group) = *catalog().get(name)?;
    let template = ExifTag::from_u16(hex, &group).ok()?;
    let format = template.format();
    let raw = encode_value(format, dummy_value_for_format(format))?;
    ExifTag::from_u16_with_data(hex, &format, &raw, &Endian::Little, &group).ok()
}

fn encode_value(format: ExifTagFormat, value: &str) -> Option<Vec<u8>> {
    let parts: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let single = || parts.first().copied().unwrap_or(value.trim());
    let bytes = match format {
        ExifTagFormat::STRING => {
            let mut b = value.as_bytes().to_vec();
            b.push(0);
            b
        }
        ExifTagFormat::UNDEF => value.as_bytes().to_vec(),
        ExifTagFormat::INT8U => {
            if parts.is_empty() {
                return None;
            }
            parts
                .iter()
                .map(|p| p.parse::<u8>().ok())
                .collect::<Option<Vec<u8>>>()?
        }
        ExifTagFormat::INT16U => {
            if parts.is_empty() {
                return None;
            }
            let mut b = Vec::new();
            for p in parts {
                b.extend_from_slice(&p.parse::<u16>().ok()?.to_le_bytes());
            }
            b
        }
        ExifTagFormat::INT32U => {
            if parts.is_empty() {
                return None;
            }
            let mut b = Vec::new();
            for p in parts {
                b.extend_from_slice(&p.parse::<u32>().ok()?.to_le_bytes());
            }
            b
        }
        ExifTagFormat::INT8S => {
            if parts.is_empty() {
                return None;
            }
            parts
                .iter()
                .map(|p| p.parse::<i8>().ok().map(|v| v as u8))
                .collect::<Option<Vec<u8>>>()?
        }
        ExifTagFormat::INT16S => {
            if parts.is_empty() {
                return None;
            }
            let mut b = Vec::new();
            for p in parts {
                b.extend_from_slice(&p.parse::<i16>().ok()?.to_le_bytes());
            }
            b
        }
        ExifTagFormat::INT32S => {
            if parts.is_empty() {
                return None;
            }
            let mut b = Vec::new();
            for p in parts {
                b.extend_from_slice(&p.parse::<i32>().ok()?.to_le_bytes());
            }
            b
        }
        ExifTagFormat::RATIONAL64U => {
            let parts = if parts.is_empty() { vec![single()] } else { parts };
            let mut b = Vec::new();
            for p in parts {
                let (n, d) = parse_rational(p)?;
                b.extend_from_slice(&(n as u32).to_le_bytes());
                b.extend_from_slice(&(d as u32).to_le_bytes());
            }
            b
        }
        ExifTagFormat::RATIONAL64S => {
            let parts = if parts.is_empty() { vec![single()] } else { parts };
            let mut b = Vec::new();
            for p in parts {
                let (n, d) = parse_rational(p)?;
                b.extend_from_slice(&(n as i32).to_le_bytes());
                b.extend_from_slice(&(d as i32).to_le_bytes());
            }
            b
        }
        ExifTagFormat::FLOAT => {
            let parts = if parts.is_empty() { vec![single()] } else { parts };
            let mut b = Vec::new();
            for p in parts {
                b.extend_from_slice(&p.parse::<f32>().ok()?.to_le_bytes());
            }
            b
        }
        ExifTagFormat::DOUBLE => {
            let parts = if parts.is_empty() { vec![single()] } else { parts };
            let mut b = Vec::new();
            for p in parts {
                b.extend_from_slice(&p.parse::<f64>().ok()?.to_le_bytes());
            }
            b
        }
    };
    Some(bytes)
}

fn parse_rational(value: &str) -> Option<(i64, i64)> {
    let value = value.trim();
    if let Some((n, d)) = value.split_once('/') {
        let n: f64 = n.trim().parse().ok()?;
        let d: f64 = d.trim().parse().ok()?;
        if d == 0.0 {
            return None;
        }
        return Some((n as i64, d as i64));
    }
    if let Ok(v) = value.parse::<i64>() {
        return Some((v, 1));
    }
    if let Ok(v) = value.parse::<f64>() {
        let den = 1_000_000i64;
        return Some(((v * den as f64).round() as i64, den));
    }
    None
}

fn read_png_text_chunks(path: &Path) -> Result<Vec<Tag>, AppError> {
    let data = std::fs::read(path).map_err(|e| AppError::Io(e.to_string()))?;
    if data.len() < 8 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        return Ok(Vec::new());
    }
    let mut tags = Vec::new();
    let mut i = 8usize;
    while i + 12 <= data.len() {
        let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
        let ctype = &data[i + 4..i + 8];
        let data_start = i + 8;
        let data_end = data_start.saturating_add(len);
        if data_end + 4 > data.len() { break; }
        let chunk = &data[data_start..data_end];
        match ctype {
            b"tEXt" => {
                if let Some(nul) = chunk.iter().position(|&b| b == 0) {
                    let key = String::from_utf8_lossy(&chunk[..nul]).to_string();
                    let val = String::from_utf8_lossy(&chunk[nul + 1..]).to_string();
                    if !key.is_empty() {
                        tags.push(make_tag("PNG.Text", &key, val, false));
                    }
                }
            }
            b"iTXt" => {
                // keyword\0compression_flag\0compression_method\0language\0translated_keyword\0text
                if let Some(nul) = chunk.iter().position(|&b| b == 0) {
                    let key = String::from_utf8_lossy(&chunk[..nul]).to_string();
                    let rest = &chunk[nul + 1..];
                    if rest.len() >= 2 {
                        let compressed = rest[0] == 1;
                        // skip compression method (1 byte)
                        let mut p = 2usize;
                        // language tag
                        let lang_end = rest[p..].iter().position(|&b| b == 0).map(|x| p + x).unwrap_or(rest.len());
                        let _lang = String::from_utf8_lossy(&rest[p..lang_end]).to_string();
                        p = (lang_end + 1).min(rest.len());
                        // translated keyword
                        let tr_end = rest[p..].iter().position(|&b| b == 0).map(|x| p + x).unwrap_or(rest.len());
                        p = (tr_end + 1).min(rest.len());
                        let text_bytes = &rest[p..];
                        let val = if compressed {
                            format!("[compressed iTXt, {} bytes]", text_bytes.len())
                        } else {
                            String::from_utf8_lossy(text_bytes).to_string()
                        };
                        if !key.is_empty() {
                            tags.push(make_tag("PNG.Text", &key, val, false));
                        }
                    }
                }
            }
            b"zTXt" => {
                if let Some(nul) = chunk.iter().position(|&b| b == 0) {
                    let key = String::from_utf8_lossy(&chunk[..nul]).to_string();
                    // little_exif stores EXIF here; it is already exposed as
                    // normal EXIF/GPS tags by read_with_little_exif.
                    if key == "Raw profile type exif" {
                        i = data_end + 4;
                        continue;
                    }
                    let val = format!("[compressed zTXt, {} bytes]", chunk.len().saturating_sub(nul + 2));
                    if !key.is_empty() {
                        tags.push(make_tag("PNG.Text", &key, val, false));
                    }
                }
            }
            b"eXIf" => {
                // raw EXIF chunk presence (EXIF tags are parsed by kamadak-exif when possible)
                tags.push(make_tag("PNG", "eXIfChunk", format!("{} bytes", chunk.len()), false));
            }
            b"pHYs" => {
                if chunk.len() == 9 {
                    let x = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    let y = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                    let unit = if chunk[8] == 1 { "pixels per meter" } else { "unknown unit" };
                    tags.push(make_tag("PNG", "PixelDensity", format!("{x} x {y} ({unit})"), false));
                }
            }
            b"tIME" => {
                if chunk.len() == 7 {
                    let year = u16::from_be_bytes([chunk[0], chunk[1]]);
                    let (month, day, hour, minute, second) = (chunk[2], chunk[3], chunk[4], chunk[5], chunk[6]);
                    tags.push(make_tag("PNG", "ModificationTime", format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"), false));
                }
            }
            b"IEND" => break,
            _ => {}
        }
        i = data_end + 4; // skip CRC
    }
    Ok(tags)
}

fn read_generic_image_markers(path: &Path) -> Result<Vec<(String, String, String)>, AppError> {
    let data = std::fs::read(path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut out = Vec::new();
    // JPEG markers: COM (comment), APP1 XMP
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2usize;
        while i + 4 <= data.len() {
            if data[i] != 0xFF { i += 1; continue; }
            // skip fill bytes
            while i < data.len() && data[i] == 0xFF { i += 1; }
            if i >= data.len() { break; }
            let marker = data[i];
            i += 1;
            if marker == 0xD9 || marker == 0xDA { break; } // EOI/SOS
            if (0xD0..=0xD7).contains(&marker) { continue; } // no length
            if i + 2 > data.len() { break; }
            let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
            if seg_len < 2 || i + seg_len > data.len() { break; }
            let payload = &data[i + 2..i + seg_len];
            if marker == 0xFE { // COM
                let text = String::from_utf8_lossy(payload).trim().to_string();
                if !text.is_empty() {
                    out.push(("JPEG".into(), "Comment".into(), text));
                }
            } else if marker == 0xE1 { // APP1
                const XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
                if payload.starts_with(XMP_PREFIX) {
                    let xmp = String::from_utf8_lossy(&payload[XMP_PREFIX.len()..]).to_string();
                    let preview = if xmp.chars().count() > 4000 {
                        let mut s: String = xmp.chars().take(4000).collect();
                        s.push_str("… [truncated]");
                        s
                    } else { xmp };
                    if !preview.trim().is_empty() {
                        out.push(("XMP".into(), "Packet".into(), preview));
                    }
                }
            }
            i += seg_len;
        }
    }
    Ok(out)
}

fn source_value(source: &Path, engine_ref: &str) -> Option<String> {
    let probe = FileProbe {
        path: source.to_path_buf(),
        size: 0,
        header: Vec::new(),
    };
    read(&probe)
        .ok()?
        .into_iter()
        .find(|t| t.engine_ref == engine_ref)
        .map(|t| t.value.display())
}

pub fn write(source: &Path, dest: &Path, changes: &[TagChange]) -> Result<WriteReport, AppError> {
    use little_exif::metadata::Metadata;

    // Always work on a full copy at dest.
    std::fs::copy(source, dest).map_err(|e| AppError::Io(e.to_string()))?;

    let has_delete_all = changes
        .iter()
        .any(|c| matches!(c, TagChange::DeleteAll { .. }));
    if has_delete_all {
        let scope = changes
            .iter()
            .find_map(|c| match c {
                TagChange::DeleteAll { scope } => Some(scope.clone()),
                _ => None,
            })
            .unwrap_or_default();

        if scope.groups.is_empty()
            && scope.preserve.is_empty()
            && !scope.preserve_orientation
            && !scope.preserve_color_profile
        {
            Metadata::file_clear_metadata(dest).map_err(|e| AppError::Io(e.to_string()))?;
            return Ok(WriteReport {
                applied: 1,
                warnings: Vec::new(),
            });
        }

        // Selective delete: remove matching tags but keep preserved ones.
        let mut metadata = load_metadata(dest)?;
        remove_except(&mut metadata, &scope);
        metadata
            .write_to_file(dest)
            .map_err(|e| AppError::Io(e.to_string()))?;
        return Ok(WriteReport {
            applied: 1,
            warnings: Vec::new(),
        });
    }

    let mut metadata = load_metadata(dest)?;
    let mut applied = 0usize;
    for change in changes {
        match change {
            TagChange::Set { engine_ref, value } => {
                let name = tag_name(engine_ref);
                let tag = tag_from_name(name, value).ok_or_else(|| {
                    if catalog().contains_key(name) {
                        AppError::Parse(format!("invalid EXIF value for {name}: {value}"))
                    } else {
                        AppError::ReadOnlyFormat
                    }
                })?;
                metadata.set_tag(tag);
                applied += 1;
            }
            TagChange::Delete { engine_ref } => {
                let name = tag_name(engine_ref);
                let tag = tag_for_delete(name).ok_or(AppError::ReadOnlyFormat)?;
                metadata.remove_tag(tag);
                applied += 1;
            }
            TagChange::SetCustom { name, value, .. } => {
                let tag = tag_from_name(name, value)
                    .ok_or_else(|| AppError::Parse(format!("unsupported EXIF field: {name}")))?;
                metadata.set_tag(tag);
                applied += 1;
            }
            TagChange::Rename {
                engine_ref,
                new_name,
            } => {
                let old_name = tag_name(engine_ref);
                let value = source_value(source, engine_ref)
                    .ok_or_else(|| AppError::Parse(format!("field not found: {engine_ref}")))?;
                let new_tag = tag_from_name(new_name, &value).ok_or_else(|| {
                    AppError::Parse(format!("unsupported target EXIF field: {new_name}"))
                })?;
                let old_tag =
                    tag_for_delete(old_name).ok_or(AppError::ReadOnlyFormat)?;
                metadata.set_tag(new_tag);
                metadata.remove_tag(old_tag);
                applied += 1;
            }
            TagChange::DeleteAll { .. } => {}
        }
    }
    metadata
        .write_to_file(dest)
        .map_err(|e| AppError::Io(e.to_string()))?;
    Ok(WriteReport {
        applied,
        warnings: Vec::new(),
    })
}

fn tag_name(engine_ref: &str) -> &str {
    engine_ref
        .split_once(':')
        .map(|(_, n)| n)
        .unwrap_or(engine_ref)
}

fn load_metadata(path: &Path) -> Result<little_exif::metadata::Metadata, AppError> {
    let mut metadata = match little_exif::metadata::Metadata::new_from_path(path) {
        Ok(metadata) => metadata,
        Err(e) => {
            // A valid image without an EXIF block has no metadata yet; start
            // from an empty container so adding a first tag works (PNG/WebP).
            let msg = e.to_string().to_ascii_lowercase();
            if msg.contains("no metadata")
                || msg.contains("no exif")
                || msg.contains("expected first chunk")
                || msg.contains("not found")
            {
                little_exif::metadata::Metadata::new()
            } else {
                return Err(AppError::Parse(e.to_string()));
            }
        }
    };
    // little_exif refuses to serialize TIFFs without resolution tags; supply
    // standard defaults only when the TIFF lacks them entirely.
    let is_tiff = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff"))
        .unwrap_or(false);
    if is_tiff {
        for (name, value) in [
            ("XResolution", "72/1"),
            ("YResolution", "72/1"),
            ("ResolutionUnit", "2"),
        ] {
            if let Some((hex, group)) = catalog().get(name).copied() {
                if metadata.get_tag_by_hex(hex, Some(group)).count() == 0 {
                    if let Some(tag) = tag_from_name(name, value) {
                        metadata.set_tag(tag);
                    }
                }
            }
        }
    }
    Ok(metadata)
}

fn remove_except(metadata: &mut little_exif::metadata::Metadata, scope: &DeleteScope) {
    let keep = |name: &str| {
        scope.preserve.iter().any(|p| p.eq_ignore_ascii_case(name))
            || (scope.preserve_orientation && name.eq_ignore_ascii_case("Orientation"))
            || (scope.preserve_color_profile && name.to_ascii_lowercase().contains("color"))
    };
    let mut remove = Vec::new();
    for ifd in metadata.get_ifds() {
        for tag in ifd.get_tags() {
            let name = format!("{:?}", tag);
            let name = name.split('(').next().unwrap_or("");
            if !keep(name) {
                remove.push(tag.clone());
            }
        }
    }
    for tag in remove {
        metadata.remove_tag(tag);
    }
}
