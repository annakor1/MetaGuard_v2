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
        let little = little_name_for(name);
        writable(little) && !(is_tiff && is_tiff_structural(little))
    };

    // EXIF (JPEG/TIFF/PNG/WebP when present)
    let file = File::open(&probe.path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut reader = BufReader::new(file);
    let mut exif_read = false;
    if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
        exif_read = true;
        for field in exif.fields() {
            let raw_name = field.tag.to_string();
            let name = exif_display_name(&raw_name);
            let group = if field.tag.context() == exif::Context::Gps || name.starts_with("GPS") {
                "GPS"
            } else if field.ifd_num == exif::In::THUMBNAIL {
                "IFD1"
            } else {
                "EXIF"
            };
            let value = exif_field_value(&name, &raw_name, field, &exif);
            let is_writable = if raw_name.starts_with("Tag(") {
                group != "IFD1" && !raw_tag_is_structural(&raw_name)
            } else {
                group != "IFD1" && writable_tag(&name) && !readonly_exif_name(&name)
            };
            tags.push(make_tag(group, &name, value, is_writable));
        }
    }
    // little_exif stores PNG EXIF in a zTXt "Raw profile text exif" chunk that
    // kamadak-exif does not parse. Fall back to little_exif so PNG metadata
    // written by our engine is visible again on reload.
    if !exif_read {
        for mut tag in read_with_little_exif(&probe.path) {
            let display = exif_display_name(&tag.key.name);
            tag.key.name = display.clone();
            tag.display_name = display.clone();
            tag.engine_ref = format!("{}:{}", tag.key.group.as_str(), display);
            if !writable_tag(&display) || readonly_exif_name(&display) {
                tag.writable = false;
            }
            tags.push(tag);
        }
    }

    // JPEG container fields (JFIF, SOF, EXIF byte order, encoding).
    if let Ok(extra) = read_jpeg_container_tags(&probe.path) {
        for (group, name, value) in extra {
            tags.push(make_tag(&group, &name, value, false));
        }
    }

    // PNG text chunks (tEXt/iTXt/zTXt) - read-only metadata.
    if let Ok(png_tags) = read_png_text_chunks(&probe.path) {
        tags.extend(png_tags);
    }
    if let Ok(png_extra) = read_png_header_tags(&probe.path) {
        tags.extend(png_extra);
    }

    // Generic file/container markers (read-only) and dynamic XMP fields.
    if let Ok(extra) = read_generic_image_markers(&probe.path) {
        for (group, name, value) in extra {
            if group == "XMP" && name == "Packet" {
                for (xgroup, xname, xvalue) in crate::pdf::parse_xmp_fields(&value) {
                    if !tags.iter().any(|t| {
                        t.key.group.as_str() == xgroup
                            && t.key.name == xname
                            && t.value.display() == xvalue
                    }) {
                        tags.push(make_tag(&xgroup, &xname, xvalue, true));
                    }
                }
                continue;
            }
            if !tags.iter().any(|t| t.key.group.as_str() == group && t.key.name == name && t.value.display() == value) {
                tags.push(make_tag(&group, &name, value, false));
            }
        }
    }

    // Dynamic composites derived from the concrete fields above (same idea as exiftool).
    let composites = build_composites(&tags);
    for (name, value) in composites {
        if !tags.iter().any(|t| t.key.group.as_str() == "Composite" && t.key.name == name) {
            tags.push(make_tag("Composite", &name, value, false));
        }
    }

    // Decode JSON maker-note payloads discovered in the file instead of
    // hiding them behind opaque Tag(Exif, n) values.
    let json_extra = extract_json_fields(&tags);
    for (name, value) in json_extra {
        if !tags.iter().any(|t| t.key.group.as_str() == "JSON" && t.key.name == name && t.value.display() == value) {
            tags.push(make_tag("JSON", &name, value, false));
        }
    }

    let mut deduped: Vec<Tag> = Vec::with_capacity(tags.len());
    for tag in tags {
        if !deduped.iter().any(|t| {
            t.key.group == tag.key.group
                && t.key.name == tag.key.name
                && t.value.display() == tag.value.display()
        }) {
            deduped.push(tag);
        }
    }
    Ok(deduped)
}

fn exif_display_name(raw: &str) -> String {
    match raw {
        "DateTime" => "ModifyDate",
        "DateTimeDigitized" => "CreateDate",
        "ImageLength" => "ImageHeight",
        "PixelXDimension" => "ExifImageWidth",
        "PixelYDimension" => "ExifImageHeight",
        "FocalLengthIn35mmFilm" => "FocalLengthIn35mmFormat",
        "PhotographicSensitivity" => "ISO",
        "ExposureBiasValue" => "ExposureCompensation",
        "InteroperabilityIndex" => "InteropIndex",
        "InteroperabilityVersion" => "InteropVersion",
        "JPEGInterchangeFormat" => "ThumbnailOffset",
        "JPEGInterchangeFormatLength" => "ThumbnailLength",
        "Tag(Exif, 39321)" | "Tag(Tiff, 39321)" => "XiaomiSettings",
        "Tag(Exif, 39424)" | "Tag(Tiff, 39424)" => "XiaomiModel",
        other => other,
    }
    .to_string()
}

/// Convert the human-facing (exiftool-style) tag name back to the canonical
/// name understood by little_exif's catalog. Unknown names are returned as-is.
fn little_name_for(name: &str) -> &str {
    match name {
        "InteropIndex" => "InteroperabilityIndex",
        "InteropVersion" => "InteroperabilityVersion",
        other => other,
    }
}

fn readonly_exif_name(name: &str) -> bool {
    matches!(
        name,
        "ThumbnailOffset"
            | "ThumbnailLength"
            | "ExifOffset"
            | "GPSInfo"
            | "InteropOffset"
            | "JPEGInterchangeFormat"
            | "JPEGInterchangeFormatLength"
    )
}

fn exif_field_value(
    display_name: &str,
    raw_name: &str,
    field: &exif::Field,
    exif: &exif::Exif,
) -> String {
    // Preserve full raw maker-note JSON payloads; kamadak's generic display
    // truncates and escapes them.
    if raw_name.starts_with("Tag(") {
        match &field.value {
            exif::Value::Undefined(bytes, _) => {
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                let s = String::from_utf8_lossy(&bytes[..end]).to_string();
                return s.trim().to_string();
            }
            exif::Value::Ascii(parts) => {
                return parts
                    .iter()
                    .map(|p| String::from_utf8_lossy(p).to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
            }
            _ => {}
        }
    }

    if let exif::Value::Ascii(parts) = &field.value {
        let values: Vec<String> = parts
            .iter()
            .map(|p| String::from_utf8_lossy(p).trim_matches('\0').trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
        return values.join(", ");
    }

    if let Some(v) = enum_value_label(display_name, field) {
        return v;
    }

    let mut value = field.display_value().with_unit(exif).to_string();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value = value[1..value.len() - 1].to_string();
    }
    if matches!(
        display_name,
        "ModifyDate" | "CreateDate" | "DateTimeOriginal"
    ) {
        value = exif_date_value(&value);
    }
    if matches!(display_name, "GPSLatitude" | "GPSLongitude") {
        // exiftool keeps the hemisphere in the *Ref tag, not in the coordinate.
        for suffix in [" N", " S", " E", " W"] {
            if let Some(stripped) = value.strip_suffix(suffix) {
                value = stripped.to_string();
                break;
            }
        }
    }
    value
}

fn exif_date_value(v: &str) -> String {
    let t = v.trim();
    if t.len() >= 19
        && t.as_bytes().get(4) == Some(&b'-')
        && t.as_bytes().get(7) == Some(&b'-')
    {
        let mut out = t.to_string();
        out.replace_range(4..5, ":");
        out.replace_range(7..8, ":");
        return out;
    }
    t.to_string()
}

fn enum_value_label(name: &str, field: &exif::Field) -> Option<String> {
    let raw = field.value.get_uint(0)?;
    let label = match name {
        "Orientation" => Some(match raw {
            1 => "Horizontal (normal)".to_string(),
            2 => "Mirror horizontal".to_string(),
            3 => "Rotate 180".to_string(),
            4 => "Mirror vertical".to_string(),
            5 => "Mirror horizontal and rotate 270 CW".to_string(),
            6 => "Rotate 90 CW".to_string(),
            7 => "Mirror horizontal and rotate 90 CW".to_string(),
            8 => "Rotate 270 CW".to_string(),
            other => other.to_string(),
        }),
        "ResolutionUnit" => Some(match raw {
            1 => "None".to_string(),
            2 => "inches".to_string(),
            3 => "cm".to_string(),
            other => other.to_string(),
        }),
        "YCbCrPositioning" => Some(match raw {
            1 => "Centered".to_string(),
            2 => "Co-sited".to_string(),
            other => other.to_string(),
        }),
        "LightSource" => Some(match raw {
            0 => "Unknown".to_string(),
            1 => "Daylight".to_string(),
            2 => "Fluorescent".to_string(),
            3 => "Tungsten (Incandescent)".to_string(),
            4 => "Flash".to_string(),
            9 => "Fine Weather".to_string(),
            10 => "Cloudy".to_string(),
            11 => "Shade".to_string(),
            12 => "Daylight Fluorescent".to_string(),
            13 => "Day White Fluorescent".to_string(),
            14 => "Cool White Fluorescent".to_string(),
            15 => "White Fluorescent".to_string(),
            17 => "Standard Light A".to_string(),
            18 => "Standard Light B".to_string(),
            19 => "Standard Light C".to_string(),
            20 => "D55".to_string(),
            21 => "D65".to_string(),
            22 => "D75".to_string(),
            23 => "D50".to_string(),
            24 => "ISO Studio Tungsten".to_string(),
            255 => "Other".to_string(),
            other => other.to_string(),
        }),
        "ExposureProgram" => Some(match raw {
            0 => "Not Defined".to_string(),
            1 => "Manual".to_string(),
            2 => "Program AE".to_string(),
            3 => "Aperture-priority AE".to_string(),
            4 => "Shutter speed priority AE".to_string(),
            5 => "Creative (Slow speed)".to_string(),
            6 => "Action".to_string(),
            7 => "Portrait".to_string(),
            8 => "Landscape".to_string(),
            other => other.to_string(),
        }),
        "ExposureMode" => Some(match raw {
            0 => "Auto".to_string(),
            1 => "Manual".to_string(),
            2 => "Auto bracket".to_string(),
            other => other.to_string(),
        }),
        "WhiteBalance" => Some(match raw {
            0 => "Auto".to_string(),
            1 => "Manual".to_string(),
            other => other.to_string(),
        }),
        "MeteringMode" => Some(match raw {
            0 => "Unknown".to_string(),
            1 => "Average".to_string(),
            2 => "Center-weighted average".to_string(),
            3 => "Spot".to_string(),
            4 => "Multi-spot".to_string(),
            5 => "Multi-segment".to_string(),
            6 => "Partial".to_string(),
            255 => "Other".to_string(),
            other => other.to_string(),
        }),
        "SceneCaptureType" => Some(match raw {
            0 => "Standard".to_string(),
            1 => "Landscape".to_string(),
            2 => "Portrait".to_string(),
            3 => "Night".to_string(),
            other => other.to_string(),
        }),
        "SensitivityType" => Some(match raw {
            0 => "Unknown".to_string(),
            1 => "Standard Output Sensitivity".to_string(),
            2 => "Recommended Exposure Index".to_string(),
            3 => "ISO Speed".to_string(),
            4 => "Standard Output Sensitivity and Recommended Exposure Index".to_string(),
            5 => "Standard Output Sensitivity and ISO Speed".to_string(),
            6 => "Recommended Exposure Index and ISO Speed".to_string(),
            7 => "Standard Output Sensitivity, Recommended Exposure Index and ISO Speed".to_string(),
            other => other.to_string(),
        }),
        "Flash" => Some(flash_label(raw)),
        "ColorSpace" => Some(match raw {
            1 => "sRGB".to_string(),
            2 => "Adobe RGB".to_string(),
            0xffff => "Uncalibrated".to_string(),
            other => other.to_string(),
        }),
        "Compression" => Some(match raw {
            1 => "Uncompressed".to_string(),
            6 => "JPEG (old-style)".to_string(),
            7 => "JPEG".to_string(),
            other => other.to_string(),
        }),
        _ => None,
    };
    label
}

fn flash_label(raw: u32) -> String {
    let mut parts: Vec<&str> = Vec::new();
    match (raw >> 3) & 3 {
        1 => parts.push("On"),
        2 => parts.push("Off"),
        3 => parts.push("Auto"),
        _ => {}
    }
    parts.push(if raw & 1 == 1 { "Fired" } else { "Not fired" });
    match (raw >> 1) & 3 {
        2 => parts.push("Return not detected"),
        3 => parts.push("Return detected"),
        _ => {}
    }
    if raw & 0x20 != 0 {
        parts.push("No flash function");
    }
    if raw & 0x40 != 0 {
        parts.push("Red-eye reduction");
    }
    parts.join(", ")
}

fn read_jpeg_container_tags(path: &Path) -> Result<Vec<(String, String, String)>, AppError> {
    let data = std::fs::read(path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut out = Vec::new();
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Ok(out);
    }
    let mut i = 2usize;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        let payload = &data[i + 2..i + seg_len];
        match marker {
            0xE0 if payload.starts_with(b"JFIF\0") && payload.len() >= 14 => {
                let major = payload[5];
                let minor = payload[6];
                let units = payload[7];
                let xd = u16::from_be_bytes([payload[8], payload[9]]);
                let yd = u16::from_be_bytes([payload[10], payload[11]]);
                out.push((
                    "JFIF".into(),
                    "JFIFVersion".into(),
                    format!("{major}.{minor:02}"),
                ));
                out.push((
                    "JFIF".into(),
                    "ResolutionUnit".into(),
                    match units {
                        1 => "inches".into(),
                        2 => "cm".into(),
                        _ => "None".into(),
                    },
                ));
                out.push(("JFIF".into(), "XResolution".into(), xd.to_string()));
                out.push(("JFIF".into(), "YResolution".into(), yd.to_string()));
            }
            0xE1 if payload.starts_with(b"Exif\0\0") && payload.len() >= 8 => {
                let order = match &payload[6..8] {
                    b"II" => "Little-endian (Intel, II)",
                    b"MM" => "Big-endian (Motorola, MM)",
                    _ => "Unknown",
                };
                out.push(("File".into(), "ExifByteOrder".into(), order.into()));
            }
            0xFE => {
                let text = String::from_utf8_lossy(payload).trim().to_string();
                if !text.is_empty() {
                    out.push(("JPEG".into(), "Comment".into(), text));
                }
            }
            m if is_sof_marker(m) && payload.len() >= 6 => {
                let precision = payload[0];
                let height = u16::from_be_bytes([payload[1], payload[2]]);
                let width = u16::from_be_bytes([payload[3], payload[4]]);
                let comps = payload[5];
                out.push(("File".into(), "ImageWidth".into(), width.to_string()));
                out.push(("File".into(), "ImageHeight".into(), height.to_string()));
                out.push(("File".into(), "BitsPerSample".into(), precision.to_string()));
                out.push(("File".into(), "ColorComponents".into(), comps.to_string()));
                let encoding = match m {
                    0xC0 | 0xC1 => "Baseline DCT, Huffman coding",
                    0xC2 => "Progressive DCT, Huffman coding",
                    0xC3 => "Lossless, Huffman coding",
                    0xC5 | 0xC6 => "Differential sequential DCT, Huffman coding",
                    0xC7 => "Differential lossless, Huffman coding",
                    0xC9 | 0xCA => "Extended sequential DCT, Arithmetic coding",
                    0xCB => "Lossless, Arithmetic coding",
                    _ => "Unknown",
                };
                out.push(("File".into(), "EncodingProcess".into(), encoding.into()));
                if comps >= 3 && payload.len() >= 6 + comps as usize * 3 {
                    let hv = |idx: usize| -> (u8, u8) {
                        let b = payload[6 + idx * 3 + 1];
                        ((b >> 4) & 0xF, b & 0xF)
                    };
                    let (h0, v0) = hv(0);
                    let (h1, v1) = hv(1);
                    let (h2, v2) = hv(2);
                    if h0 == v0 && h0 == 1 && h1 == 1 && h2 == 1 {
                        out.push(("File".into(), "YCbCrSubSampling".into(), "YCbCr4:4:4 (1 1)".into()));
                    } else if h0 == 2 && v0 == 1 && h1 == 1 && v1 == 1 && h2 == 1 && v2 == 1 {
                        out.push(("File".into(), "YCbCrSubSampling".into(), "YCbCr4:2:2 (2 1)".into()));
                    } else if h0 == 2 && v0 == 2 && h1 == 1 && v1 == 1 && h2 == 1 && v2 == 1 {
                        out.push(("File".into(), "YCbCrSubSampling".into(), "YCbCr4:2:0 (2 2)".into()));
                    }
                }
            }
            _ => {}
        }
        i += seg_len;
    }
    Ok(out)
}

fn is_sof_marker(m: u8) -> bool {
    matches!(
        m,
        0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
    )
}

fn read_png_header_tags(path: &Path) -> Result<Vec<Tag>, AppError> {
    let data = std::fs::read(path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut out = Vec::new();
    if data.len() >= 33 && &data[..8] == b"\x89PNG\r\n\x1a\n" && &data[12..16] == b"IHDR" {
        let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        let depth = data[24];
        let color = data[25];
        out.push(make_tag("File", "ImageWidth", w.to_string(), false));
        out.push(make_tag("File", "ImageHeight", h.to_string(), false));
        out.push(make_tag("File", "BitDepth", depth.to_string(), false));
        out.push(make_tag("File", "ColorType", png_color_type(color), false));
    }
    Ok(out)
}

fn png_color_type(c: u8) -> &'static str {
    match c {
        0 => "Grayscale",
        2 => "RGB",
        3 => "Palette",
        4 => "Grayscale with Alpha",
        6 => "RGB with Alpha",
        _ => "Unknown",
    }
}

fn tag_value<'a>(tags: &'a [Tag], group: &str, name: &str) -> Option<&'a str> {
    tags.iter()
        .find(|t| t.key.group.as_str() == group && t.key.name == name)
        .and_then(|t| t.raw_value.as_deref())
}

fn build_composites(tags: &[Tag]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let width = tag_value(tags, "File", "ImageWidth")
        .or_else(|| tag_value(tags, "EXIF", "ImageWidth"));
    let height = tag_value(tags, "File", "ImageHeight")
        .or_else(|| tag_value(tags, "EXIF", "ImageHeight"));
    if let (Some(w), Some(h)) = (width, height) {
        if let (Ok(wi), Ok(hi)) = (w.parse::<u64>(), h.parse::<u64>()) {
            out.push(("ImageSize".into(), format!("{wi}x{hi}")));
            out.push((
                "Megapixels".into(),
                format!("{:.1}", (wi as f64 * hi as f64) / 1_000_000.0),
            ));
        }
    }
    if let Some(subsec) = tag_value(tags, "EXIF", "SubSecTimeOriginal") {
        if let Some(dt) = tag_value(tags, "EXIF", "DateTimeOriginal") {
            let mut v = format!("{dt}.{subsec}");
            if let Some(off) = tag_value(tags, "EXIF", "OffsetTimeOriginal") {
                v.push_str(off);
            }
            out.push(("SubSecDateTimeOriginal".into(), v));
        }
    }
    if let Some(subsec) = tag_value(tags, "EXIF", "SubSecTimeDigitized") {
        if let Some(dt) = tag_value(tags, "EXIF", "CreateDate") {
            let mut v = format!("{dt}.{subsec}");
            if let Some(off) = tag_value(tags, "EXIF", "OffsetTimeDigitized") {
                v.push_str(off);
            }
            out.push(("SubSecCreateDate".into(), v));
        }
    }
    if let Some(subsec) = tag_value(tags, "EXIF", "SubSecTime") {
        if let Some(dt) = tag_value(tags, "EXIF", "ModifyDate") {
            let mut v = format!("{dt}.{subsec}");
            if let Some(off) = tag_value(tags, "EXIF", "OffsetTime") {
                v.push_str(off);
            }
            out.push(("SubSecModifyDate".into(), v));
        }
    }
    if let (Some(lat), Some(lat_ref)) = (
        tag_value(tags, "GPS", "GPSLatitude"),
        tag_value(tags, "GPS", "GPSLatitudeRef"),
    ) {
        out.push(("GPSLatitude".into(), format!("{lat} {lat_ref}")));
    }
    if let (Some(lon), Some(lon_ref)) = (
        tag_value(tags, "GPS", "GPSLongitude"),
        tag_value(tags, "GPS", "GPSLongitudeRef"),
    ) {
        out.push(("GPSLongitude".into(), format!("{lon} {lon_ref}")));
    }
    let gps_lat = tag_value(tags, "GPS", "GPSLatitude").map(|lat| {
        let r = tag_value(tags, "GPS", "GPSLatitudeRef").unwrap_or("");
        if r.is_empty() { lat.to_string() } else { format!("{lat} {r}") }
    });
    let gps_lon = tag_value(tags, "GPS", "GPSLongitude").map(|lon| {
        let r = tag_value(tags, "GPS", "GPSLongitudeRef").unwrap_or("");
        if r.is_empty() { lon.to_string() } else { format!("{lon} {r}") }
    });
    if let (Some(lat), Some(lon)) = (gps_lat.as_ref(), gps_lon.as_ref()) {
        out.push(("GPSPosition".into(), format!("{lat}, {lon}")));
    }
    if let Some(alt) = tag_value(tags, "GPS", "GPSAltitude") {
        let mut value = alt.to_string();
        if let Some(r) = tag_value(tags, "GPS", "GPSAltitudeRef") {
            if !value.to_ascii_lowercase().contains(r) {
                value = format!("{value} {r}");
            }
        }
        out.push(("GPSAltitude".into(), value));
    }
    if let (Some(date), Some(time)) = (
        tag_value(tags, "GPS", "GPSDateStamp"),
        tag_value(tags, "GPS", "GPSTimeStamp"),
    ) {
        out.push((
            "GPSDateTime".into(),
            format!("{} {time}Z", date.replace('-', ":")),
        ));
    }
    if let Some(fnum) = tag_value(tags, "EXIF", "FNumber") {
        let val = fnum.trim_start_matches("f/").trim_end_matches(" EV");
        out.push(("Aperture".into(), val.to_string()));
    }
    if let Some(exp) = tag_value(tags, "EXIF", "ExposureTime") {
        out.push(("ShutterSpeed".into(), exp.to_string()));
    }
    let focal_mm = tag_value(tags, "EXIF", "FocalLength").and_then(parse_first_number);
    let focal35_mm = tag_value(tags, "EXIF", "FocalLengthIn35mmFormat")
        .and_then(parse_first_number);
    if let (Some(focal), Some(f35)) = (
        tag_value(tags, "EXIF", "FocalLength"),
        tag_value(tags, "EXIF", "FocalLengthIn35mmFormat"),
    ) {
        out.push((
            "FocalLength35efl".into(),
            format!("{focal} (35 mm equivalent: {f35})"),
        ));
    }
    if let (Some(focal), Some(f35)) = (focal_mm, focal35_mm) {
        if focal > 0.0 && f35 > 0.0 {
            let scale = f35 / focal;
            let coc = 0.030 / scale;
            out.push(("ScaleFactor35efl".into(), format!("{scale:.1}")));
            out.push(("CircleOfConfusion".into(), format!("{coc:.3} mm")));
            let fov = 2.0 * (36.0_f64 / (2.0 * f35)).atan().to_degrees();
            out.push(("FOV".into(), format!("{fov:.1} deg")));
            let fnum = tag_value(tags, "EXIF", "FNumber").and_then(parse_first_number);
            if let Some(n) = fnum {
                if n > 0.0 && coc > 0.0 {
                    let hyper = (focal * focal) / (n * coc) + focal;
                    let meters = hyper / 1000.0;
                    if meters >= 1.0 {
                        out.push(("HyperfocalDistance".into(), format!("{meters:.2} m")));
                    } else {
                        out.push((
                            "HyperfocalDistance".into(),
                            format!("{:.0} cm", meters * 100.0),
                        ));
                    }
                }
            }
        }
    }
    let fnum = tag_value(tags, "EXIF", "FNumber").and_then(parse_first_number);
    let exposure = tag_value(tags, "EXIF", "ExposureTime").and_then(parse_time_value);
    let iso = tag_value(tags, "EXIF", "ISO").and_then(parse_first_number);
    if let (Some(n), Some(t), Some(iso)) = (fnum, exposure, iso) {
        if n > 0.0 && t > 0.0 && iso > 0.0 {
            let lv = (n * n / (t * (iso / 100.0))).log2();
            out.push(("LightValue".into(), format!("{lv:.1}")));
        }
    }
    out
}

fn parse_first_number(v: &str) -> Option<f64> {
    extract_numbers(v).first().copied()
}

fn parse_time_value(v: &str) -> Option<f64> {
    let nums = extract_numbers(v);
    if nums.len() >= 2 && v.contains('/') {
        if nums[1] != 0.0 {
            return Some(nums[0] / nums[1]);
        }
    }
    nums.first().copied()
}

fn extract_json_fields(tags: &[Tag]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for tag in tags {
        let mut value = tag.value.display();
        if let Some(marker) = value.find('{') {
            value = value[marker..].to_string();
        }
        let unescaped = value.replace("\\\"", "\"");
        if !unescaped.starts_with('{') {
            continue;
        }
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&unescaped) else {
            continue;
        };
        for (k, v) in map {
            let name = json_field_name(&k);
            let val = match v {
                serde_json::Value::String(s) => s,
                other => other.to_string(),
            };
            if !out.iter().any(|(n, x): &(String, String)| n == &name && x == &val) {
                out.push((name, val));
            }
        }
    }
    out
}

fn json_field_name(key: &str) -> String {
    match key {
        "mirror" => "Mirror".into(),
        "sensorType" => "SensorType".into(),
        "Hdr" => "Hdr".into(),
        "OpMode" => "OpMode".into(),
        "smallPicture" => "SmallPicture".into(),
        "AIScene" => "AIScene".into(),
        "filterId" => "FilterId".into(),
        "zoomMultiple" => "ZoomMultiple".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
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

fn raw_tag_is_structural(name: &str) -> bool {
    matches!(
        parse_raw_tag_name(name).map(|(hex, _)| hex),
        Some(0x8769 | 0x8825 | 0xA005 | 0x0201 | 0x0202 | 0x0111 | 0x0117)
    )
}

fn parse_raw_tag_name(name: &str) -> Option<(u16, ExifTagGroup)> {
    if let Some(inner) = name.strip_prefix("Tag(").and_then(|s| s.strip_suffix(')')) {
        let (ctx, num) = inner.split_once(',')?;
        let hex = num.trim().parse::<u16>().ok()?;
        let group = match ctx.trim() {
            "Tiff" => ExifTagGroup::GENERIC,
            "Exif" => ExifTagGroup::EXIF,
            "Gps" => ExifTagGroup::GPS,
            "Interop" => ExifTagGroup::INTEROP,
            _ => ExifTagGroup::GENERIC,
        };
        return Some((hex, group));
    }
    if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
        if let Ok(v) = u16::from_str_radix(hex, 16) {
            return Some((v, ExifTagGroup::GENERIC));
        }
    }
    None
}

fn find_raw_tag(
    metadata: &little_exif::metadata::Metadata,
    name: &str,
) -> Option<ExifTag> {
    let (hex, group) = parse_raw_tag_name(name)?;
    let mut fallback = None;
    for ifd in metadata.get_ifds() {
        for tag in ifd.get_tags() {
            if tag.as_u16() == hex {
                if tag.get_group() == group {
                    return Some(tag.clone());
                }
                if fallback.is_none() {
                    fallback = Some(tag.clone());
                }
            }
        }
    }
    fallback
}

fn raw_tag_from_metadata(
    metadata: &little_exif::metadata::Metadata,
    name: &str,
    value: Option<&str>,
) -> Option<ExifTag> {
    let (hex, context_group) = parse_raw_tag_name(name)?;
    let original = find_raw_tag(metadata, name);
    let group = original
        .as_ref()
        .map(|t| t.get_group())
        .unwrap_or(context_group);
    let format = original
        .as_ref()
        .map(|t| t.format())
        .unwrap_or(ExifTagFormat::UNDEF);
    let raw = match value {
        Some(v) => encode_value(format, &normalize_value(name, format, v))?,
        None => encode_value(format, dummy_value_for_format(format))?,
    };
    ExifTag::from_u16_with_data(hex, &format, &raw, &Endian::Little, &group).ok()
}

fn tag_from_name(name: &str, value: &str) -> Option<ExifTag> {
    let canonical = little_name_for(name);
    let (hex, group) = *catalog().get(canonical)?;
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

/// Normalize human-readable EXIF values (exiftool/kamadak style) into the
/// raw representation expected by `encode_value`.
fn normalize_value(name: &str, format: ExifTagFormat, value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();

    if name == "Flash" {
        if let Ok(n) = lower.trim().parse::<u32>() {
            return n.to_string();
        }
        if lower.contains("not fired") || lower.contains("did not fire") || lower.starts_with("off") {
            return "0".to_string();
        }
        if lower.contains("fired") {
            return "1".to_string();
        }
    }

    // Date/time fields use ':' separators in EXIF.
    if matches!(name, "ModifyDate" | "CreateDate" | "DateTimeOriginal") {
        return exif_date_value(trimmed).replace('-', ":");
    }

    // GPS coordinate/time values have compound representations.
    if matches!(name, "GPSLatitude" | "GPSLongitude") {
        return normalize_gps_coordinate(name, trimmed);
    }
    if name == "GPSTimeStamp" {
        return normalize_gps_time(trimmed);
    }

    let enum_value: Option<&str> = match name {
        "GPSAltitudeRef" => {
            if lower.contains("below") || lower == "1" {
                Some("1")
            } else if lower.contains("above") || lower == "0" {
                Some("0")
            } else {
                None
            }
        }
        "ResolutionUnit" => {
            if lower.contains("inch") {
                Some("2")
            } else if lower.contains("cm") || lower.contains("centimeter") {
                Some("3")
            } else if lower == "none" || lower == "1" || lower.contains("no absolute") {
                Some("1")
            } else {
                None
            }
        }
        "YCbCrPositioning" => {
            if lower.contains("cosited") || lower.contains("co-sited") {
                Some("2")
            } else if lower.contains("centered") || lower.contains("center") {
                Some("1")
            } else {
                None
            }
        }
        "Orientation" => match lower.as_str() {
            "horizontal (normal)" | "row 0 at top and column 0 at left" | "normal" => Some("1"),
            "mirror horizontal" | "mirror horizontal and rotate 180" => Some("2"),
            "rotate 180" | "row 1 at bottom and column 1 at right" => Some("3"),
            "mirror vertical" | "row 1 at bottom and column 0 at left" => Some("4"),
            "mirror horizontal and rotate 270 cw" | "row 0 at left and column 1 at bottom" => Some("5"),
            "rotate 90 cw" | "row 0 at right and column 0 at top" => Some("6"),
            "mirror horizontal and rotate 90 cw" | "row 1 at right and column 1 at top" => Some("7"),
            "rotate 270 cw" | "row 0 at left and column 1 at top" => Some("8"),
            _ => None,
        },
        "LightSource" => enum_number(&lower, &[
            ("unknown", "0"), ("daylight", "1"), ("fluorescent", "2"),
            ("tungsten", "3"), ("flash", "4"), ("fine weather", "9"),
            ("cloudy", "10"), ("shade", "11"), ("daylight fluorescent", "12"),
            ("day white fluorescent", "13"), ("cool white fluorescent", "14"),
            ("white fluorescent", "15"), ("standard light a", "17"),
            ("standard light b", "18"), ("standard light c", "19"),
            ("d55", "20"), ("d65", "21"), ("d75", "22"), ("d50", "23"),
            ("iso studio tungsten", "24"), ("other", "255"),
        ]),
        "ExposureProgram" => enum_number(&lower, &[
            ("not defined", "0"), ("manual", "1"), ("program ae", "2"),
            ("aperture-priority", "3"), ("shutter speed priority", "4"),
            ("creative", "5"), ("action", "6"), ("portrait", "7"),
            ("landscape", "8"), ("normal program", "2"),
        ]),
        "ExposureMode" => enum_number(&lower, &[
            ("auto exposure", "0"), ("manual exposure", "1"), ("auto bracket", "2"),
            ("auto", "0"), ("manual", "1"),
        ]),
        "WhiteBalance" => enum_number(&lower, &[
            ("auto white balance", "0"), ("manual white balance", "1"),
            ("auto", "0"), ("manual", "1"),
        ]),
        "MeteringMode" => enum_number(&lower, &[
            ("unknown", "0"), ("average", "1"), ("center-weighted", "2"),
            ("spot", "3"), ("multi-spot", "4"), ("multi-segment", "5"),
            ("partial", "6"), ("other", "255"),
        ]),
        "SceneCaptureType" => enum_number(&lower, &[
            ("standard", "0"), ("landscape", "1"), ("portrait", "2"), ("night", "3"),
        ]),
        "SensitivityType" => enum_number(&lower, &[
            ("unknown", "0"), ("standard output", "1"), ("recommended exposure", "2"),
            ("iso speed", "3"), ("and recommended", "4"), ("and iso speed", "5"),
            ("recommended exposure index and iso speed", "6"), ("standard output sensitivity, recommended exposure index and iso speed", "7"),
        ]),
        "ColorSpace" => enum_number(&lower, &[
            ("srgb", "1"), ("adobe", "2"), ("uncalibrated", "65535"),
        ]),
        "Compression" => enum_number(&lower, &[
            ("uncompressed", "1"), ("none", "1"), ("jpeg (old-style)", "6"),
            ("jpeg", "7"), ("jpeg", "6"), ("deflate", "8"), ("packbits", "32773"),
        ]),
        "PlanarConfiguration" => enum_number(&lower, &[("chunky", "1"), ("planar", "2")]),
        "PhotometricInterpretation" => enum_number(&lower, &[
            ("white is zero", "0"), ("black is zero", "1"), ("rgb", "2"),
            ("palette", "3"), ("transparency mask", "4"), ("cmyk", "5"), ("ycbcr", "6"),
        ]),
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
        .map(|part| extract_numeric_token(part.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    if !parts.is_empty() {
        return parts.join(", ");
    }
    trimmed.to_string()
}

fn enum_number(lower: &str, table: &[(&str, &str)]) -> Option<&'static str> {
    // Prefer the longest matching needle so specific labels win.
    let mut best: Option<(&str, &str)> = None;
    for (needle, value) in table.iter().copied() {
        if (lower == needle || lower.contains(needle))
            && best.map(|(n, _)| needle.len() > n.len()).unwrap_or(true)
        {
            best = Some((needle, value));
        }
    }
    best.map(|(_, v)| static_str(v))
}

fn static_str(s: &str) -> &'static str {
    match s {
        "0" => "0", "1" => "1", "2" => "2", "3" => "3", "4" => "4", "5" => "5",
        "6" => "6", "7" => "7", "8" => "8", "9" => "9", "10" => "10",
        "11" => "11", "12" => "12", "13" => "13", "14" => "14", "15" => "15",
        "17" => "17", "18" => "18", "19" => "19", "20" => "20", "21" => "21",
        "22" => "22", "23" => "23", "24" => "24", "254" => "254", "255" => "255",
        "32773" => "32773", "65535" => "65535",
        _ => "0",
    }
}

fn extract_numbers(input: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_digit() || (c == '-' && i + 1 < bytes.len() && (bytes[i + 1] as char).is_ascii_digit()) {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let ch = bytes[i] as char;
                if ch.is_ascii_digit() || ch == '.' {
                    i += 1;
                } else {
                    break;
                }
            }
            if let Ok(n) = input[start..i].parse::<f64>() {
                out.push(n);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn normalize_gps_coordinate(_name: &str, value: &str) -> String {
    let nums = extract_numbers(value);
    let (d, m, s) = if value.to_ascii_lowercase().contains("deg") || nums.len() >= 3 {
        (
            nums.first().copied().unwrap_or(0.0),
            nums.get(1).copied().unwrap_or(0.0),
            nums.get(2).copied().unwrap_or(0.0),
        )
    } else if nums.len() == 1 {
        let v = nums[0].abs();
        let d = v.floor();
        let mf = (v - d) * 60.0;
        let m = mf.floor();
        let s = (mf - m) * 60.0;
        (d, m, s)
    } else if nums.len() == 2 {
        (nums[0], nums[1], 0.0)
    } else {
        (0.0, 0.0, 0.0)
    };
    format!(
        "{}/1, {}/1, {:.6}/1",
        d.round() as i64,
        m.round() as i64,
        s
    )
}

fn normalize_gps_time(value: &str) -> String {
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() >= 2 {
        let mut out = Vec::new();
        for p in parts.iter().take(3) {
            let n = extract_numbers(p).first().copied().unwrap_or(0.0);
            out.push(format!("{}/1", n.round() as i64));
        }
        while out.len() < 3 {
            out.push("0/1".to_string());
        }
        return out.join(", ");
    }
    normalize_gps_coordinate("", value)
}

fn extract_numeric_token(input: &str) -> String {
    let trimmed = input.trim();
    let bytes = trimmed.as_bytes();
    let mut start = None;
    for i in 0..bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_digit()
            || ((c == '+' || c == '-')
                && i + 1 < bytes.len()
                && (bytes[i + 1] as char).is_ascii_digit())
        {
            start = Some(i);
            break;
        }
    }
    let Some(start) = start else {
        return trimmed.to_string();
    };
    let mut out = String::new();
    let mut prev = ' ';
    for ch in trimmed[start..].chars() {
        if ch.is_ascii_digit() || ch == '.' || ch == '/' {
            out.push(ch);
        } else if (ch == 'e' || ch == 'E') && prev.is_ascii_digit() {
            out.push(ch);
        } else if (ch == '+' || ch == '-') && (prev == 'e' || prev == 'E') {
            out.push(ch);
        } else {
            break;
        }
        prev = ch;
    }
    if out.is_empty() {
        trimmed.to_string()
    } else {
        out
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
    let canonical = little_name_for(name);
    let (hex, group) = *catalog().get(canonical)?;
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
                    if !xmp.trim().is_empty() {
                        out.push(("XMP".into(), "Packet".into(), xmp));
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
    let mut xmp_ops: Vec<(String, Option<String>)> = Vec::new();
    for change in changes {
        match change {
            TagChange::Set { engine_ref, value } if engine_ref.starts_with("XMP-") => {
                xmp_ops.push((engine_ref.clone(), Some(value.clone())));
                applied += 1;
            }
            TagChange::Delete { engine_ref } if engine_ref.starts_with("XMP-") => {
                xmp_ops.push((engine_ref.clone(), None));
                applied += 1;
            }
            TagChange::SetCustom { group, name, value } if group.starts_with("XMP-") => {
                xmp_ops.push((format!("{group}:{name}"), Some(value.clone())));
                applied += 1;
            }
            TagChange::Rename { engine_ref, new_name } if engine_ref.starts_with("XMP-") => {
                let value = source_value(source, engine_ref).unwrap_or_default();
                xmp_ops.push((engine_ref.clone(), None));
                let group = engine_ref.split_once(':').map(|(g, _)| g).unwrap_or("XMP");
                xmp_ops.push((format!("{group}:{new_name}"), Some(value)));
                applied += 1;
            }
            TagChange::Set { engine_ref, value } => {
                let name = tag_name(engine_ref);
                if parse_raw_tag_name(name).is_some() {
                    let tag = raw_tag_from_metadata(&metadata, name, Some(value))
                        .ok_or_else(|| AppError::Parse(format!("invalid EXIF value for {name}: {value}")))?;
                    metadata.set_tag(tag);
                    applied += 1;
                    continue;
                }
                let tag = tag_from_name(name, value).ok_or_else(|| {
                    if catalog().contains_key(little_name_for(name)) {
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
                if parse_raw_tag_name(name).is_some() {
                    let tag = find_raw_tag(&metadata, name)
                        .or_else(|| raw_tag_from_metadata(&metadata, name, None))
                        .ok_or(AppError::ReadOnlyFormat)?;
                    metadata.remove_tag(tag);
                    applied += 1;
                    continue;
                }
                let tag = tag_for_delete(name).ok_or(AppError::ReadOnlyFormat)?;
                metadata.remove_tag(tag);
                applied += 1;
            }
            TagChange::SetCustom { name, value, .. } => {
                let tag = if parse_raw_tag_name(name).is_some() {
                    raw_tag_from_metadata(&metadata, name, Some(value))
                } else {
                    tag_from_name(name, value)
                }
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
    if !xmp_ops.is_empty() {
        apply_jpeg_xmp(dest, &xmp_ops)?;
    }
    Ok(WriteReport {
        applied,
        warnings: Vec::new(),
    })
}

fn apply_jpeg_xmp(dest: &Path, ops: &[(String, Option<String>)]) -> Result<(), AppError> {
    let data = std::fs::read(dest).map_err(|e| AppError::Io(e.to_string()))?;
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(AppError::UnsupportedFormat);
    }
    const XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let mut i = 2usize;
    let mut found: Option<(usize, usize, String)> = None;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        let payload = &data[i + 2..i + seg_len];
        if marker == 0xE1 && payload.starts_with(XMP_PREFIX) {
            let xml = String::from_utf8_lossy(&payload[XMP_PREFIX.len()..]).to_string();
            found = Some((i - 2, i + seg_len, xml));
            break;
        }
        i += seg_len;
    }
    let Some((seg_start, seg_end, mut xml)) = found else {
        return Ok(());
    };
    for (engine_ref, value) in ops {
        let (group, name) = match engine_ref.rsplit_once(':') {
            Some((g, n)) => (g, n),
            None => continue,
        };
        let prefix = group.strip_prefix("XMP-").unwrap_or(group);
        xml = crate::pdf::xmp_change_xml(&xml, prefix, name, value.as_deref());
    }
    let mut new_payload = Vec::new();
    new_payload.extend_from_slice(XMP_PREFIX);
    new_payload.extend_from_slice(xml.as_bytes());
    if new_payload.len() + 2 > u16::MAX as usize {
        return Err(AppError::Parse("XMP packet too large for JPEG APP1".into()));
    }
    let mut out = Vec::with_capacity(data.len() + new_payload.len());
    out.extend_from_slice(&data[..seg_start]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&((new_payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&new_payload);
    out.extend_from_slice(&data[seg_end..]);
    std::fs::write(dest, out).map_err(|e| AppError::Io(e.to_string()))?;
    Ok(())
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
