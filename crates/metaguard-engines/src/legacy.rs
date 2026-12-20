use crate::make_tag;
use metaguard_core::{AppError, FileProbe, Tag};
use std::collections::BTreeMap;
use std::io::Read;

/// Legacy Office (OLE/CFB: DOC/XLS/PPT) read-only support.
/// Metadata is parsed dynamically from the OLE property-set streams
/// (`SummaryInformation` and `DocumentSummaryInformation`) instead of using a
/// static list of fields.
pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let mut tags = Vec::new();
    let is_ole = probe
        .header
        .starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    if !is_ole {
        return Ok(tags);
    }

    if let Ok(mut comp) = cfb::open(&probe.path) {
        for stream_name in ["/\u{5}SummaryInformation", "/\u{5}DocumentSummaryInformation"] {
            if let Ok(mut stream) = comp.open_stream(stream_name) {
                let mut data = Vec::new();
                if stream.read_to_end(&mut data).is_ok() {
                    let is_docsummary = stream_name.contains("DocumentSummaryInformation");
                    let props = parse_property_set(&data, is_docsummary);
                    for (name, mut value) in props {
                        if name == "Thumbnail" || name == "Dictionary" {
                            continue;
                        }
                        if name == "CodePage" {
                            value = match value.as_str() {
                                "1251" => "Windows Cyrillic".into(),
                                "1252" => "Windows Latin-1".into(),
                                "65001" => "UTF-8".into(),
                                other => other.to_string(),
                            };
                        }
                        if name == "Security" && value == "0" {
                            value = "None".into();
                        }
                        if name == "AppVersion" && !value.contains('.') {
                            if let Ok(v) = value.parse::<u32>() {
                                let major = v >> 16;
                                let minor = v & 0xFFFF;
                                if major > 0 || minor > 0 {
                                    value = format!("{major}.{minor:04}");
                                }
                            }
                        }
                        tags.push(make_tag("FlashPix", &name, value, false));
                    }
                }
            }
        }

    // FIB metadata from the WordDocument stream (dynamic analysis of the header).
    if let Ok(mut stream) = comp.open_stream("/WordDocument") {
        let mut head = vec![0u8; 64];
        let n = stream.read(&mut head).unwrap_or(0);
        head.truncate(n);
        if head.len() >= 12 && u16::from_le_bytes([head[0], head[1]]) == 0xA5EC {
            let n_fib = u16::from_le_bytes([head[2], head[3]]);
            let lid = u16::from_le_bytes([head[6], head[7]]);
            let flags = u16::from_le_bytes([head[10], head[11]]);
            let identification = match n_fib {
                0..=101 => "Word 4.0",
                102..=104 => "Word 5.0",
                105..=106 => "Word 6.0",
                107..=190 => "Word 6.0/95",
                _ => "Word 8.0",
            };
            tags.push(make_tag("FlashPix", "Identification", identification, false));
            tags.push(make_tag("FlashPix", "LanguageCode", language_name(lid), false));
            let mut doc_flags = Vec::new();
            if flags & 0x0008 != 0 {
                doc_flags.push("Has picture");
            }
            if flags & 0x0200 != 0 {
                doc_flags.push("1Table");
            }
            if flags & 0x1000 != 0 {
                doc_flags.push("ExtChar");
            }
            tags.push(make_tag("FlashPix", "DocFlags", doc_flags.join(", "), false));
            tags.push(make_tag(
                "FlashPix",
                "System",
                if flags & 0x1000 != 0 { "Windows" } else { "Macintosh" },
                false,
            ));
            tags.push(make_tag(
                "FlashPix",
                "Word97",
                if n_fib >= 0x00C1 { "Yes" } else { "No" },
                false,
            ));
        }
    }
    // OLE compound-object user type from the CompObj stream.
    if let Ok(mut stream) = comp.open_stream("/\u{1}CompObj") {
        let mut data = Vec::new();
        if stream.read_to_end(&mut data).is_ok() && data.len() >= 0x20 {
            let len = u32::from_le_bytes([data[0x1c], data[0x1d], data[0x1e], data[0x1f]]) as usize;
            if len > 0 && 0x20 + len <= data.len() {
                let raw = &data[0x20..0x20 + len];
                let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                let (s, _, _) = encoding_rs::WINDOWS_1251.decode(&raw[..end]);
                let text = s.trim().to_string();
                tags.push(make_tag(
                    "FlashPix",
                    "CompObjUserTypeLen",
                    len.to_string(),
                    false,
                ));
                tags.push(make_tag("FlashPix", "CompObjUserType", text, false));
            }
        }
    }
    }

    Ok(tags)
}

fn language_name(lid: u16) -> String {
    match lid {
        0x0419 => "Russian".into(),
        0x0409 => "English (US)".into(),
        0x0407 => "German".into(),
        0x040C => "French".into(),
        other => format!("0x{other:04X}"),
    }
}

fn property_name(id: u32, doc_summary: bool) -> String {
    let name = if !doc_summary {
        match id {
            1 => "CodePage",
            2 => "Title",
            3 => "Subject",
            4 => "Author",
            5 => "Keywords",
            6 => "Comments",
            7 => "Template",
            8 => "LastModifiedBy",
            9 => "RevisionNumber",
            10 => "TotalEditTime",
            11 => "LastPrinted",
            12 => "CreateDate",
            13 => "ModifyDate",
            14 => "Pages",
            15 => "Words",
            16 => "Characters",
            17 => "Thumbnail",
            18 => "Software",
            19 => "Security",
            _ => return format!("Property{id}"),
        }
    } else {
        match id {
            1 => "CodePage",
            2 => "Category",
            3 => "PresentationFormat",
            4 => "Bytes",
            5 => "Lines",
            6 => "Paragraphs",
            7 => "Slides",
            8 => "Notes",
            9 => "HiddenSlides",
            10 => "MMClips",
            11 => "ScaleCrop",
            12 => "HeadingPairs",
            13 => "TitleOfParts",
            14 => "Manager",
            15 => "Company",
            16 => "LinksUpToDate",
            17 => "CharCountWithSpaces",
            19 => "SharedDoc",
            22 => "HyperlinksChanged",
            23 => "AppVersion",
            0 => "Dictionary",
            _ if id >= 0x8000_0000 => return format!("CustomProperty{}", id),
            _ => return format!("Property{id}"),
        }
    };
    name.to_string()
}

const FMTID_SUMMARY: [u8; 16] = [
    0xe0, 0x85, 0x9f, 0xf2, 0xf9, 0x4f, 0x68, 0x10, 0xab, 0x91, 0x08, 0x00, 0x2b, 0x27, 0xb3, 0xd9,
];
const FMTID_DOCSUMMARY: [u8; 16] = [
    0x02, 0xd5, 0xcd, 0xd5, 0x9c, 0x2e, 0x1b, 0x10, 0x93, 0x97, 0x08, 0x00, 0x2b, 0x2c, 0xf9, 0xae,
];
const FMTID_USERDEFINED: [u8; 16] = [
    0x05, 0xd5, 0xcd, 0xd5, 0x9c, 0x2e, 0x1b, 0x10, 0x93, 0x97, 0x08, 0x00, 0x2b, 0x2c, 0xf9, 0xae,
];

fn parse_property_set(data: &[u8], doc_summary: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if data.len() < 48 {
        return out;
    }
    let u16_at = |off: usize| -> u16 {
        u16::from_le_bytes([data[off], data[off + 1]])
    };
    let u32_at = |off: usize| -> u32 {
        u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
    };
    let _byte_order = u16_at(0);
    let _version = u16_at(2);
    let num_sets = u32_at(24) as usize;
    if num_sets == 0 || num_sets > 8 {
        return out;
    }
    let expected = if doc_summary { FMTID_DOCSUMMARY } else { FMTID_SUMMARY };
    let mut sections: Vec<([u8; 16], usize)> = Vec::new();
    for i in 0..num_sets {
        let base = 28 + i * 20;
        if base + 20 > data.len() {
            break;
        }
        let mut fmtid = [0u8; 16];
        fmtid.copy_from_slice(&data[base..base + 16]);
        sections.push((fmtid, u32_at(base + 16) as usize));
    }
    let matched: Vec<([u8; 16], usize)> = sections
        .iter()
        .copied()
        .filter(|(fmtid, _)| fmtid == &expected || (doc_summary && fmtid == &FMTID_USERDEFINED))
        .collect();
    let sections_to_parse = if matched.is_empty() {
        sections.into_iter().take(1).collect()
    } else {
        matched
    };
    for (fmtid, section_offset) in sections_to_parse {
        if section_offset + 8 > data.len() {
            continue;
        }
        let section_size = u32_at(section_offset) as usize;
        let num_props = u32_at(section_offset + 4) as usize;
        if num_props > 4096 {
            continue;
        }
        let mut entries = Vec::new();
        for i in 0..num_props {
            let off = section_offset + 8 + i * 8;
            if off + 8 > data.len() {
                break;
            }
            entries.push((u32_at(off), u32_at(off + 4) as usize));
        }
        let mut codepage: u16 = 1252;
        for (id, rel) in &entries {
            if *id == 1 {
                let pos = section_offset + *rel;
                if pos + 6 <= data.len() && u32_at(pos) == 2 {
                    codepage = u16_at(pos + 4);
                }
            }
        }
        // Custom-property dictionary (property id 0) maps custom PIDs to names.
        let mut custom_names: BTreeMap<u32, String> = BTreeMap::new();
        let is_custom = fmtid == FMTID_USERDEFINED;
        if is_custom {
            if let Some((_, rel)) = entries.iter().find(|(id, _)| *id == 0) {
                let pos = section_offset + *rel;
                if pos + 4 <= data.len() {
                    let count = u32_at(pos) as usize;
                    let mut cur = pos + 4;
                    for _ in 0..count.min(1024) {
                        if cur + 8 > data.len() {
                            break;
                        }
                        let pid = u32_at(cur);
                        let len = u32_at(cur + 4) as usize;
                        cur += 8;
                        if cur + len > data.len() {
                            break;
                        }
                        let name = decode_codepage(&data[cur..cur + len], codepage);
                        custom_names.insert(pid, name);
                        cur += (len + 3) & !3;
                    }
                }
            }
        }
        for (id, rel) in entries {
            let pos = section_offset + rel;
            if pos + 4 > data.len() {
                continue;
            }
            if id == 0 && is_custom {
                continue;
            }
            let name = if is_custom {
                custom_names
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("CustomProperty{id}"))
            } else {
                property_name(id, doc_summary)
            };
            if let Some(value) = decode_value(data, pos, codepage, id) {
                out.push((name, value));
            }
        }
        if section_offset + section_size > data.len() {
            // Malformed size should not stop parsing already decoded values.
        }
    }
    out
}

fn decode_value(data: &[u8], pos: usize, codepage: u16, id: u32) -> Option<String> {
    let u32_at = |off: usize| -> Option<u32> {
        if off + 4 <= data.len() {
            Some(u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]))
        } else {
            None
        }
    };
    let u16_at = |off: usize| -> Option<u16> {
        if off + 2 <= data.len() {
            Some(u16::from_le_bytes([data[off], data[off + 1]]))
        } else {
            None
        }
    };
    let vt = u32_at(pos)? & 0xFFFF;
    let p = pos + 4;
    match vt {
        2 => {
            let v = u16_at(p)? as i16;
            Some(v.to_string())
        }
        3 => {
            let v = u32_at(p)? as i32;
            Some(v.to_string())
        }
        11 => {
            let v = u16_at(p)? != 0;
            Some(if v { "Yes" } else { "No" }.into())
        }
        18 => Some(u16_at(p)?.to_string()),
        19 => Some(u32_at(p)?.to_string()),
        20 => {
            if p + 8 <= data.len() {
                let mut b = [0u8; 8];
                b.copy_from_slice(&data[p..p + 8]);
                Some(i64::from_le_bytes(b).to_string())
            } else {
                None
            }
        }
        21 => {
            if p + 8 <= data.len() {
                let mut b = [0u8; 8];
                b.copy_from_slice(&data[p..p + 8]);
                Some(u64::from_le_bytes(b).to_string())
            } else {
                None
            }
        }
        30 => {
            let len = u32_at(p)? as usize;
            let start = p + 4;
            let end = start.saturating_add(len).min(data.len());
            let bytes = &data[start..end];
            Some(decode_codepage(bytes, codepage))
        }
        31 => {
            let chars = u32_at(p)? as usize;
            let start = p + 4;
            let byte_len = chars * 2;
            let end = start.saturating_add(byte_len).min(data.len());
            let units: Vec<u16> = data[start..end]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
        }
        64 => {
            if p + 8 <= data.len() {
                let mut b = [0u8; 8];
                b.copy_from_slice(&data[p..p + 8]);
                let ft = u64::from_le_bytes(b);
                if id == 10 {
                    // TotalEditTime is stored as a FILETIME duration.
                    let secs = ft as f64 / 10_000_000.0;
                    let days = secs / 86400.0;
                    if days >= 1.0 {
                        Some(format!("{:.1} days", days))
                    } else if secs >= 3600.0 {
                        Some(format!("{:.1} hours", secs / 3600.0))
                    } else {
                        Some(format!("{:.0} minutes", (secs / 60.0).round()))
                    }
                } else {
                    Some(filetime_to_string(ft))
                }
            } else {
                None
            }
        }
        0x101e => {
            // VT_VECTOR | VT_LPSTR: count followed by inline length-prefixed strings.
            let count = u32_at(p)? as usize;
            let mut cur = p + 4;
            let mut values = Vec::new();
            for _ in 0..count.min(512) {
                let len = u32_at(cur)? as usize;
                let start = cur + 4;
                let end = start.saturating_add(len).min(data.len());
                if end > start {
                    let s = decode_codepage(&data[start..end], codepage);
                    if !s.is_empty() {
                        values.push(s);
                    }
                }
                cur = start + ((len + 3) & !3);
                if cur > data.len() {
                    break;
                }
            }
            Some(values.join(", "))
        }
        0x100c => {
            // VT_VECTOR | VT_VARIANT (HeadingPairs etc.)
            let count = u32_at(p)? as usize;
            let mut cur = p + 4;
            let mut values = Vec::new();
            for _ in 0..count.min(512) {
                let vt = u32_at(cur)? & 0xFFFF;
                cur += 4;
                match vt {
                    2 => {
                        let v = u16_at(cur)? as i16;
                        values.push(v.to_string());
                        cur += 4;
                    }
                    3 => {
                        let v = u32_at(cur)? as i32;
                        values.push(v.to_string());
                        cur += 4;
                    }
                    30 => {
                        let len = u32_at(cur)? as usize;
                        let start = cur + 4;
                        let end = start.saturating_add(len).min(data.len());
                        if end > start {
                            let s = decode_codepage(&data[start..end], codepage);
                            if !s.is_empty() {
                                values.push(s);
                            }
                        }
                        cur = start + ((len + 3) & !3);
                    }
                    31 => {
                        let chars = u32_at(cur)? as usize;
                        let start = cur + 4;
                        let end = start.saturating_add(chars * 2).min(data.len());
                        let units: Vec<u16> = data[start..end]
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect();
                        let s = String::from_utf16_lossy(&units).trim_matches('\0').to_string();
                        if !s.is_empty() {
                            values.push(s);
                        }
                        cur = start + ((chars * 2 + 3) & !3);
                    }
                    _ => break,
                }
                if cur > data.len() {
                    break;
                }
            }
            Some(values.join(", "))
        }
        _ => None,
    }
}

fn decode_codepage(bytes: &[u8], codepage: u16) -> String {
    let bytes = bytes
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    match codepage {
        65001 => String::from_utf8_lossy(&bytes).trim().to_string(),
        1200 => {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units).trim().to_string()
        }
        1251 => {
            let (s, _, _) = encoding_rs::WINDOWS_1251.decode(&bytes);
            s.trim().to_string()
        }
        1252 => {
            let (s, _, _) = encoding_rs::WINDOWS_1252.decode(&bytes);
            s.trim().to_string()
        }
        _ => String::from_utf8_lossy(&bytes).trim().to_string(),
    }
}

fn filetime_to_string(ft: u64) -> String {
    const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
    let secs = (ft / 10_000_000) as i64 - EPOCH_DIFF_SECS;
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let h = sod / 3600;
    let m = (sod % 3600) / 60;
    let s = sod % 60;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i64;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 } as i64;
    let year = y + if mo <= 2 { 1 } else { 0 };
    format!("{year:04}:{mo:02}:{d:02} {h:02}:{m:02}:{s:02}")
}
