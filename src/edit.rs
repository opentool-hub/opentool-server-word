use crate::{
    AppError, Result,
    document::{Chunk, Paragraph},
};
use quick_xml::{events::Event, name::ResolveResult, reader::NsReader};
use serde_json::Value;

const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

pub fn replace_text(
    xml: &str,
    p: &Paragraph,
    find: &str,
    replacement: &str,
    all: bool,
) -> Result<(String, usize)> {
    replace_text_inner(xml, p, find, replacement, all, None)
}

pub fn replace_text_at_offset(
    xml: &str,
    p: &Paragraph,
    find: &str,
    replacement: &str,
    offset: usize,
) -> Result<(String, usize)> {
    replace_text_inner(xml, p, find, replacement, false, Some(offset))
}

fn replace_text_inner(
    xml: &str,
    p: &Paragraph,
    find: &str,
    replacement: &str,
    all: bool,
    target_offset: Option<usize>,
) -> Result<(String, usize)> {
    if find.is_empty() {
        return Err(AppError::InvalidParams("find must not be empty".into()));
    }
    if p.blocked {
        return Err(AppError::Unsupported(
            "the target paragraph contains a field, revision, or content control".into(),
        ));
    }
    let mut values: Vec<String> = p.nodes.iter().map(|n| n.text.clone()).collect();
    let mut count = 0usize;
    let mut segment = Vec::new();
    let apply = |ids: &[usize],
                 values: &mut Vec<String>,
                 count: &mut usize,
                 segment_start: usize|
     -> Result<bool> {
        if ids.is_empty() {
            return Ok(false);
        }
        let joined: String = ids.iter().map(|i| values[*i].as_str()).collect();
        let hits: Vec<std::ops::Range<usize>> = if let Some(offset) = target_offset {
            let find_len = find.chars().count();
            let segment_len = joined.chars().count();
            if offset < segment_start
                || offset.saturating_add(find_len) > segment_start.saturating_add(segment_len)
            {
                Vec::new()
            } else {
                let local_offset = offset - segment_start;
                let byte_offset = joined
                    .char_indices()
                    .nth(local_offset)
                    .map(|(i, _)| i)
                    .unwrap_or(joined.len());
                if joined
                    .get(byte_offset..)
                    .is_some_and(|tail| tail.starts_with(find))
                {
                    std::iter::once(byte_offset..byte_offset + find.len()).collect()
                } else {
                    return Err(AppError::StaleLocator(
                        "match_offset no longer points to the requested text".into(),
                    ));
                }
            }
        } else {
            joined
                .match_indices(find)
                .map(|(s, m)| s..s + m.len())
                .collect()
        };
        if hits.is_empty() {
            return Ok(false);
        }
        let hits = if all {
            hits
        } else {
            hits.into_iter().take(1).collect()
        };
        let spans: Vec<_> = {
            let mut at = 0;
            ids.iter()
                .map(|i| {
                    let s = at;
                    at += values[*i].len();
                    s..at
                })
                .collect()
        };
        let mut out = vec![String::new(); ids.len()];
        let copy = |out: &mut Vec<String>, range: std::ops::Range<usize>| {
            for (k, s) in spans.iter().enumerate() {
                let a = s.start.max(range.start);
                let b = s.end.min(range.end);
                if a < b {
                    out[k].push_str(&joined[a..b]);
                }
            }
        };
        let mut pos = 0;
        for hit in &hits {
            copy(&mut out, pos..hit.start);
            let k = spans
                .iter()
                .position(|s| s.contains(&hit.start))
                .ok_or_else(|| AppError::Internal("text range has no Run".into()))?;
            out[k].push_str(replacement);
            pos = hit.end;
        }
        copy(&mut out, pos..joined.len());
        for (k, id) in ids.iter().enumerate() {
            values[*id] = std::mem::take(&mut out[k]);
        }
        *count += hits.len();
        Ok(true)
    };
    let mut scalar_offset = 0usize;
    let mut segment_start = 0usize;
    for c in &p.chunks {
        match c {
            Chunk::Text(i) => {
                segment.push(*i);
                scalar_offset += values[*i].chars().count();
            }
            Chunk::Barrier(_) => {
                if apply(&segment, &mut values, &mut count, segment_start)? && !all {
                    break;
                }
                segment.clear();
                if let Chunk::Barrier(value) = c {
                    scalar_offset += value.chars().count();
                }
                segment_start = scalar_offset;
            }
        }
    }
    if all || count == 0 {
        apply(&segment, &mut values, &mut count, segment_start)?;
    }
    if count == 0 {
        if target_offset.is_some() {
            return Err(AppError::StaleLocator(
                "match_offset does not identify the requested text".into(),
            ));
        }
        return Ok((xml.to_string(), 0));
    }
    let mut out = xml.to_string();
    for (node, value) in p.nodes.iter().zip(values).rev() {
        if node.text != value {
            let whole = xml
                .get(node.start..node.end)
                .ok_or_else(|| AppError::Internal("invalid Word text span".into()))?;
            let gt = whole
                .find('>')
                .ok_or_else(|| AppError::InvalidDocx("invalid w:t start tag".into()))?;
            let start = &whole[..=gt];
            let qname = start
                .strip_prefix('<')
                .unwrap_or("")
                .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .next()
                .unwrap_or("");
            if qname.is_empty() {
                return Err(AppError::InvalidDocx("invalid w:t element name".into()));
            }
            let close = format!("</{qname}>");
            if !whole.ends_with(&close) {
                return Err(AppError::Unsupported(
                    "text element has unsupported nested markup".into(),
                ));
            }
            let mut opening = start.to_string();
            if value.trim() != value && !opening.contains("xml:space=") {
                opening.insert_str(opening.len() - 1, " xml:space=\"preserve\"");
            }
            let replacement_xml =
                format!("{}{}{}", opening, quick_xml::escape::escape(&value), close);
            out.replace_range(node.start..node.end, &replacement_xml);
        }
    }
    Ok((out, count))
}

pub fn insert_paragraph(
    xml: &str,
    index: &crate::document::PartIndex,
    before: Option<usize>,
    text: &str,
    style: Option<&str>,
) -> Result<String> {
    let prefix = if index.width_prefix.is_empty() {
        "w"
    } else {
        &index.width_prefix
    };
    let escaped = quick_xml::escape::escape(text);
    let p = if let Some(style) = style {
        format!(
            "<{prefix}:p><{prefix}:pPr><{prefix}:pStyle {prefix}:val=\"{}\"/></{prefix}:pPr><{prefix}:r><{prefix}:t>{escaped}</{prefix}:t></{prefix}:r></{prefix}:p>",
            quick_xml::escape::escape(style)
        )
    } else {
        format!(
            "<{prefix}:p><{prefix}:r><{prefix}:t>{escaped}</{prefix}:t></{prefix}:r></{prefix}:p>"
        )
    };
    let at = if let Some(i) = before {
        index
            .paragraphs
            .get(i)
            .ok_or_else(|| {
                AppError::StaleLocator("paragraph insertion anchor no longer exists".into())
            })?
            .start
    } else if let Some(i) = xml.rfind(&format!("<{prefix}:sectPr")) {
        i
    } else {
        xml.rfind(&format!("</{prefix}:body"))
            .ok_or_else(|| AppError::InvalidDocx("document body end tag missing".into()))?
    };
    let mut out = xml.to_string();
    out.insert_str(at, &p);
    Ok(out)
}

pub fn delete_paragraph(xml: &str, index: &crate::document::PartIndex, i: usize) -> Result<String> {
    let p = index
        .paragraphs
        .get(i)
        .ok_or_else(|| AppError::StaleLocator("paragraph no longer exists".into()))?;
    if p.blocked {
        return Err(AppError::Unsupported(
            "paragraph contains a field, revision, or content control".into(),
        ));
    }
    if p.table_cell.is_some() {
        let peers = index
            .paragraphs
            .iter()
            .filter(|x| x.table_cell == p.table_cell)
            .count();
        if peers <= 1 {
            return Err(AppError::Unsupported(
                "cannot delete the last paragraph in a table cell".into(),
            ));
        }
    }
    let raw = &xml[p.start..p.end];
    let prefix = if index.width_prefix.is_empty() {
        "w"
    } else {
        &index.width_prefix
    };
    if raw.contains(&format!("<{prefix}:sectPr")) {
        return Err(AppError::Unsupported(
            "cannot delete a paragraph that owns section properties".into(),
        ));
    }
    let mut out = xml.to_string();
    if index.paragraphs.len() == 1 && p.table_cell.is_none() {
        out.replace_range(p.start..p.end, &format!("<{prefix}:p/>"));
    } else {
        out.replace_range(p.start..p.end, "");
    }
    Ok(out)
}

pub fn move_paragraph(
    xml: &str,
    index: &crate::document::PartIndex,
    source: usize,
    target: usize,
    after: bool,
) -> Result<String> {
    let a = index
        .paragraphs
        .get(source)
        .ok_or_else(|| AppError::StaleLocator("source paragraph no longer exists".into()))?;
    let b = index
        .paragraphs
        .get(target)
        .ok_or_else(|| AppError::StaleLocator("target paragraph no longer exists".into()))?;
    if a.blocked || b.blocked {
        return Err(AppError::Unsupported(
            "cannot move paragraphs containing fields, revisions, or content controls".into(),
        ));
    }
    if a.table_cell != b.table_cell {
        return Err(AppError::Unsupported(
            "paragraphs can only move within the same body or table cell".into(),
        ));
    }
    if source == target {
        return Err(AppError::InvalidParams(
            "source and target paragraphs must differ".into(),
        ));
    }
    let snippet = xml[a.start..a.end].to_owned();
    let mut out = xml.to_string();
    out.replace_range(a.start..a.end, "");
    let adjusted = if b.start > a.start {
        b.start - (a.end - a.start)
    } else {
        b.start
    };
    let mut at = adjusted;
    if after {
        let end = b.end - (if b.end > a.start { a.end - a.start } else { 0 });
        at = end;
    }
    out.insert_str(at, &snippet);
    Ok(out)
}

pub fn insert_text_into_empty_paragraph(
    xml: &str,
    p: &Paragraph,
    text: &str,
    prefix: &str,
) -> Result<String> {
    if p.blocked {
        return Err(AppError::Unsupported(
            "paragraph contains a field, revision, or content control".into(),
        ));
    }
    let prefix = if prefix.is_empty() { "w" } else { prefix };
    let run = format!(
        "<{prefix}:r><{prefix}:t>{}</{prefix}:t></{prefix}:r>",
        quick_xml::escape::escape(text)
    );
    let raw = xml
        .get(p.start..p.end)
        .ok_or_else(|| AppError::Internal("paragraph span invalid".into()))?;
    let mut out = xml.to_string();
    if raw.ends_with("/>") {
        let mut replacement = raw.trim_end_matches("/>").to_string();
        replacement.push('>');
        replacement.push_str(&run);
        replacement.push_str(&format!("</{prefix}:p>"));
        out.replace_range(p.start..p.end, &replacement);
    } else {
        let close = format!("</{prefix}:p>");
        let at = p.end - close.len();
        out.insert_str(at, &run);
    }
    Ok(out)
}

pub fn insert_drawing(
    xml: &str,
    index: &crate::document::PartIndex,
    paragraph_index: usize,
    drawing: &str,
) -> Result<String> {
    let paragraph = index
        .paragraphs
        .get(paragraph_index)
        .ok_or_else(|| AppError::StaleLocator("image anchor paragraph no longer exists".into()))?;
    let prefix = if index.width_prefix.is_empty() {
        "w"
    } else {
        &index.width_prefix
    };
    let run = format!("<{prefix}:r><{prefix}:drawing>{drawing}</{prefix}:drawing></{prefix}:r>");
    let raw = xml
        .get(paragraph.start..paragraph.end)
        .ok_or_else(|| AppError::Internal("paragraph span invalid".into()))?;
    let mut out = xml.to_owned();
    if raw.ends_with("/>") {
        let opening = raw.trim_end_matches("/>");
        out.replace_range(
            paragraph.start..paragraph.end,
            &format!("{opening}>{run}</{prefix}:p>"),
        );
    } else {
        let close = format!("</{prefix}:p>");
        let at = paragraph
            .end
            .checked_sub(close.len())
            .ok_or_else(|| AppError::InvalidDocx("paragraph end tag is missing".into()))?;
        out.insert_str(at, &run);
    }
    Ok(out)
}

pub fn style_paragraph(
    xml: &str,
    index: &crate::document::PartIndex,
    paragraph_index: usize,
    patch: &Value,
) -> Result<String> {
    let paragraph = index
        .paragraphs
        .get(paragraph_index)
        .ok_or_else(|| AppError::StaleLocator("paragraph no longer exists".into()))?;
    if paragraph.blocked {
        return Err(AppError::Unsupported(
            "cannot style a paragraph containing fields, revisions, or content controls".into(),
        ));
    }
    let prefix = if index.width_prefix.is_empty() {
        "w"
    } else {
        &index.width_prefix
    };
    let mut raw = xml
        .get(paragraph.start..paragraph.end)
        .ok_or_else(|| AppError::Internal("paragraph span is invalid".into()))?
        .to_owned();
    let mut paragraph_attrs = Vec::<(String, String)>::new();
    if let Some(value) = patch.get("alignment") {
        let value = value
            .as_str()
            .ok_or_else(|| AppError::InvalidParams("alignment must be a string".into()))?;
        if !["left", "center", "right", "justify", "start", "end"].contains(&value) {
            return Err(AppError::InvalidParams(
                "alignment must be left, center, right, justify, start, or end".into(),
            ));
        }
        set_child_attrs(
            &mut raw,
            prefix,
            "pPr",
            "jc",
            &[("val".into(), value.into())],
        )?;
    }
    if let Some(level) = patch.get("heading_level") {
        let level = level
            .as_u64()
            .ok_or_else(|| AppError::InvalidParams("heading_level must be an integer".into()))?;
        if !(1..=9).contains(&level) {
            return Err(AppError::InvalidParams("heading_level must be 1..9".into()));
        }
        set_child_attrs(
            &mut raw,
            prefix,
            "pPr",
            "pStyle",
            &[("val".into(), format!("Heading{level}"))],
        )?;
    }
    for (field, attribute) in [
        ("paragraph_before_pt", "before"),
        ("paragraph_after_pt", "after"),
    ] {
        if let Some(value) = patch.get(field) {
            let points = value
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 1584.0)
                .ok_or_else(|| {
                    AppError::InvalidParams(format!("{field} must be a number from 0 to 1584"))
                })?;
            paragraph_attrs.push((
                attribute.into(),
                format!("{}", (points * 20.0).round() as u64),
            ));
        }
    }
    if let Some(value) = patch.get("line_spacing") {
        let multiplier = value
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.5 && *v <= 5.0)
            .ok_or_else(|| {
                AppError::InvalidParams("line_spacing must be a multiplier from 0.5 to 5".into())
            })?;
        paragraph_attrs.push((
            "line".into(),
            format!("{}", (multiplier * 240.0).round() as u64),
        ));
        paragraph_attrs.push(("lineRule".into(), "auto".into()));
    }
    if !paragraph_attrs.is_empty() {
        set_child_attrs(&mut raw, prefix, "pPr", "spacing", &paragraph_attrs)?;
    }
    let mut run_attrs = Vec::<(String, String)>::new();
    if let Some(font) = patch.get("font") {
        let font = font
            .as_str()
            .filter(|x| !x.is_empty())
            .ok_or_else(|| AppError::InvalidParams("font must be a non-empty string".into()))?;
        run_attrs.extend([
            ("ascii".into(), font.into()),
            ("hAnsi".into(), font.into()),
            ("eastAsia".into(), font.into()),
        ]);
    }
    if let Some(value) = patch.get("font_size_pt") {
        let pt = value
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 1.0 && *v <= 200.0)
            .ok_or_else(|| {
                AppError::InvalidParams("font_size_pt must be between 1 and 200".into())
            })?;
        let half = format!("{}", (pt * 2.0).round() as u64);
        run_attrs.push(("sz".into(), half.clone()));
        run_attrs.push(("szCs".into(), half));
    }
    if let Some(value) = patch.get("color") {
        let color = value
            .as_str()
            .filter(|x| x.len() == 6 && x.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| {
                AppError::InvalidParams("color must be a six-digit RGB hex string".into())
            })?;
        run_attrs.push(("color".into(), color.to_ascii_uppercase()));
    }
    let bold = patch
        .get("bold")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| AppError::InvalidParams("bold must be a boolean".into()))
        })
        .transpose()?;
    let italic = patch
        .get("italic")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| AppError::InvalidParams("italic must be a boolean".into()))
        })
        .transpose()?;
    if !run_attrs.is_empty() || bold.is_some() || italic.is_some() {
        let spans = w_element_spans(&raw, "r")?;
        let text_runs: Vec<_> = spans
            .into_iter()
            .filter(|(a, b)| {
                raw.get(*a..*b)
                    .is_some_and(|r| r.contains(&format!("<{prefix}:t")))
            })
            .collect();
        if text_runs.is_empty() {
            return Err(AppError::Unsupported(
                "character styling requires at least one plain text run".into(),
            ));
        }
        for (start, end) in text_runs.into_iter().rev() {
            let mut run = raw[start..end].to_owned();
            if !run_attrs.is_empty() {
                set_child_attrs(
                    &mut run,
                    prefix,
                    "rPr",
                    "rFonts",
                    &run_attrs
                        .iter()
                        .filter(|(k, _)| ["ascii", "hAnsi", "eastAsia"].contains(&k.as_str()))
                        .cloned()
                        .collect::<Vec<_>>(),
                )?;
                set_child_attrs(
                    &mut run,
                    prefix,
                    "rPr",
                    "sz",
                    &run_attrs
                        .iter()
                        .filter(|(k, _)| k == "sz")
                        .cloned()
                        .collect::<Vec<_>>(),
                )?;
                set_child_attrs(
                    &mut run,
                    prefix,
                    "rPr",
                    "szCs",
                    &run_attrs
                        .iter()
                        .filter(|(k, _)| k == "szCs")
                        .cloned()
                        .collect::<Vec<_>>(),
                )?;
                set_child_attrs(
                    &mut run,
                    prefix,
                    "rPr",
                    "color",
                    &run_attrs
                        .iter()
                        .filter(|(k, _)| k == "color")
                        .cloned()
                        .collect::<Vec<_>>(),
                )?;
            }
            if let Some(value) = bold {
                set_child_attrs(
                    &mut run,
                    prefix,
                    "rPr",
                    "b",
                    &[("val".into(), if value { "1" } else { "0" }.into())],
                )?;
            }
            if let Some(value) = italic {
                set_child_attrs(
                    &mut run,
                    prefix,
                    "rPr",
                    "i",
                    &[("val".into(), if value { "1" } else { "0" }.into())],
                )?;
            }
            raw.replace_range(start..end, &run);
        }
    }
    let mut out = xml.to_owned();
    out.replace_range(paragraph.start..paragraph.end, &raw);
    Ok(out)
}

pub fn page_section(
    xml: &str,
    section_start: usize,
    section_end: usize,
    prefix: &str,
    patch: &Value,
) -> Result<String> {
    let prefix = if prefix.is_empty() { "w" } else { prefix };
    let mut raw = xml
        .get(section_start..section_end)
        .ok_or_else(|| AppError::StaleLocator("section span is invalid".into()))?
        .to_owned();
    let existing = w_element_spans(&raw, "pgSz")?
        .first()
        .and_then(|(a, b)| raw.get(*a..*b).map(str::to_owned));
    let mut current_w = 11906u64;
    let mut current_h = 16838u64;
    let mut current_orientation = None;
    if let Some(element) = existing {
        for (name, dest) in [("w", &mut current_w), ("h", &mut current_h)] {
            if let Some(value) = element_attribute(&element, name)?
                && let Ok(v) = value.parse()
            {
                *dest = v;
            }
        }
        current_orientation = element_attribute(&element, "orient")?;
    }
    let mut width = page_mm(patch, "width_mm")?
        .map(|mm| (mm * 56.692913).round() as u64)
        .unwrap_or(current_w);
    let mut height = page_mm(patch, "height_mm")?
        .map(|mm| (mm * 56.692913).round() as u64)
        .unwrap_or(current_h);
    if width == 0 || height == 0 {
        return Err(AppError::InvalidParams(
            "page width and height must be greater than zero".into(),
        ));
    }
    let orientation = patch
        .get("orientation")
        .map(|value| {
            value.as_str().ok_or_else(|| {
                AppError::InvalidParams("orientation must be portrait or landscape".into())
            })
        })
        .transpose()?;
    if let Some(value) = orientation
        && !["portrait", "landscape"].contains(&value)
    {
        return Err(AppError::InvalidParams(
            "orientation must be portrait or landscape".into(),
        ));
    }
    let desired_orientation =
        orientation
            .or(current_orientation.as_deref())
            .unwrap_or(if width > height {
                "landscape"
            } else {
                "portrait"
            });
    if (desired_orientation == "landscape" && width < height)
        || (desired_orientation == "portrait" && width > height)
    {
        std::mem::swap(&mut width, &mut height);
    }
    let mut size = Vec::<(String, String)>::new();
    if patch.get("width_mm").is_some() || patch.get("height_mm").is_some() || orientation.is_some()
    {
        size.push(("w".into(), width.to_string()));
        size.push(("h".into(), height.to_string()));
        if orientation.is_some() {
            size.push(("orient".into(), desired_orientation.into()));
        }
    }
    if !size.is_empty() {
        set_child_attrs(&mut raw, prefix, "sectPr", "pgSz", &size)?;
    }
    let mut margins = Vec::new();
    for (field, attribute) in [
        ("margin_top_mm", "top"),
        ("margin_right_mm", "right"),
        ("margin_bottom_mm", "bottom"),
        ("margin_left_mm", "left"),
    ] {
        if let Some(mm) = page_mm(patch, field)? {
            margins.push((attribute.into(), (mm * 56.692913).round().to_string()));
        }
    }
    if !margins.is_empty() {
        set_child_attrs(&mut raw, prefix, "sectPr", "pgMar", &margins)?;
    }
    let mut out = xml.to_owned();
    out.replace_range(section_start..section_end, &raw);
    Ok(out)
}

fn page_mm(patch: &Value, key: &str) -> Result<Option<f64>> {
    let Some(value) = patch.get(key) else {
        return Ok(None);
    };
    let mm = value
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 558.8)
        .ok_or_else(|| {
            AppError::InvalidParams(format!("{key} must be a number from 0 to 558.8 mm"))
        })?;
    Ok(Some(mm))
}

fn set_child_attrs(
    parent: &mut String,
    prefix: &str,
    parent_name: &str,
    child_name: &str,
    attributes: &[(String, String)],
) -> Result<()> {
    if attributes.is_empty() {
        return Ok(());
    }
    let container_qname = format!("{prefix}:{parent_name}");
    let child_qname = format!("{prefix}:{child_name}");
    let root_container = parent_name == "sectPr";
    let span = if root_container {
        Some((0, parent.len()))
    } else {
        w_element_spans(parent, parent_name)?.into_iter().next()
    };
    if let Some((start, end)) = span {
        let mut container = parent[start..end].to_owned();
        let child = w_element_spans(&container, child_name)?;
        if let Some((s, e)) = child.first().copied() {
            let old = container[s..e].to_owned();
            let replacement = merge_element_attributes(&old, &child_qname, attributes)?;
            container.replace_range(s..e, &replacement);
        } else if container.trim_end().ends_with("/>") {
            let opened = container.trim_end().trim_end_matches("/>").to_owned();
            container = format!(
                "{opened}>{}</{container_qname}>",
                element_markup(&child_qname, attributes)
            );
        } else {
            let close = format!("</{container_qname}>");
            let at = container.rfind(&close).ok_or_else(|| {
                AppError::InvalidDocx(format!("{container_qname} close tag missing"))
            })?;
            container.insert_str(at, &element_markup(&child_qname, attributes));
        }
        parent.replace_range(start..end, &container);
        return Ok(());
    }
    let outer = match parent_name {
        "pPr" => "p",
        "rPr" => "r",
        _ => {
            return Err(AppError::InvalidDocx(format!(
                "missing {container_qname} container"
            )));
        }
    };
    let outer_qname = format!("{prefix}:{outer}");
    let open = parent
        .find(&format!("<{outer_qname}"))
        .ok_or_else(|| AppError::InvalidDocx(format!("{outer_qname} opening tag missing")))?;
    let open_end = parent[open..]
        .find('>')
        .map(|n| open + n + 1)
        .ok_or_else(|| AppError::InvalidDocx(format!("{outer_qname} opening tag malformed")))?;
    let child = element_markup(&child_qname, attributes);
    if parent[open..open_end].trim_end().ends_with("/>") {
        let old = parent[open..open_end]
            .trim_end()
            .trim_end_matches("/>")
            .to_owned();
        parent.replace_range(
            open..open_end,
            &format!("{old}><{container_qname}>{child}</{container_qname}></{outer_qname}>"),
        );
    } else {
        parent.insert_str(
            open_end,
            &format!("<{container_qname}>{child}</{container_qname}>"),
        );
    }
    Ok(())
}
fn element_markup(qname: &str, attributes: &[(String, String)]) -> String {
    let prefix = qname.split(':').next().unwrap_or("w");
    let attrs = attributes
        .iter()
        .map(|(k, v)| format!(" {prefix}:{k}=\"{}\"", escape_attr(v)))
        .collect::<String>();
    format!("<{qname}{attrs}/>")
}
fn merge_element_attributes(
    old: &str,
    qname: &str,
    attributes: &[(String, String)],
) -> Result<String> {
    let mut reader = NsReader::from_str(old);
    let mut found = Vec::<(String, String)>::new();
    loop {
        match reader
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
        {
            (_, Event::Start(element)) | (_, Event::Empty(element)) => {
                for attribute in element.attributes().with_checks(false) {
                    let attribute = attribute.map_err(|e| AppError::InvalidDocx(e.to_string()))?;
                    let key = attribute.key.as_ref().to_owned();
                    let local = key.rsplit(':').next().unwrap_or(&key);
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map_err(|e| AppError::InvalidDocx(e.to_string()))?
                        .into_owned();
                    if let Some((_, replacement)) =
                        attributes.iter().find(|(candidate, _)| candidate == local)
                    {
                        found.push((
                            format!("{}:{local}", qname.split(':').next().unwrap_or("w")),
                            replacement.clone(),
                        ));
                    } else {
                        found.push((key, value));
                    }
                }
            }
            (_, Event::Eof) => break,
            _ => (),
        }
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|(key, _)| seen.insert(key.rsplit(':').next().unwrap_or(key).to_owned()));
    for (key, value) in attributes {
        if !seen.contains(key) {
            found.push((
                format!("{}:{key}", qname.split(':').next().unwrap_or("w")),
                value.clone(),
            ));
        }
    }
    let open_end = old
        .find('>')
        .ok_or_else(|| AppError::InvalidDocx("malformed property element".into()))?;
    let opening = &old[..=open_end];
    let self_closing = opening.trim_end().ends_with("/>");
    let rendered = format!(
        "<{qname}{}{}",
        found
            .iter()
            .map(|(key, value)| format!(" {key}=\"{}\"", escape_attr(value)))
            .collect::<String>(),
        if self_closing { "/>" } else { ">" }
    );
    if self_closing {
        return Ok(rendered);
    }
    let close = format!("</{qname}>");
    let inner = old
        .get(open_end + 1..old.len().saturating_sub(close.len()))
        .ok_or_else(|| AppError::InvalidDocx("malformed property content".into()))?;
    if inner.contains('<') {
        return Err(AppError::Unsupported(
            "cannot update a property element containing nested markup".into(),
        ));
    }
    Ok(format!("{rendered}{inner}{close}"))
}
fn element_attribute(element: &str, name: &str) -> Result<Option<String>> {
    let mut r = NsReader::from_str(element);
    loop {
        match r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
        {
            (_, Event::Start(e)) | (_, Event::Empty(e)) => {
                return Ok(e
                    .attributes()
                    .with_checks(false)
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == name)
                    .and_then(|a| {
                        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .ok()
                            .map(|v| v.into_owned())
                    }));
            }
            (_, Event::Eof) => return Ok(None),
            _ => (),
        }
    }
}
fn escape_attr(value: &str) -> String {
    quick_xml::escape::escape(value)
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn w_element_spans(xml: &str, wanted: &str) -> Result<Vec<(usize, usize)>> {
    let mut r = NsReader::from_str(xml);
    let mut starts = Vec::new();
    let mut spans = Vec::new();
    let expected_prefix = first_element_prefix(xml);
    loop {
        let start = r.buffer_position() as usize;
        let (ns, event) = r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        let is_w = matches!(&ns, ResolveResult::Bound(uri) if uri.as_ref() == WORD_NS)
            || (matches!(ns, ResolveResult::Unbound)
                && event_prefix(&event).as_deref() == expected_prefix.as_deref())
            || matches!(&ns, ResolveResult::Unknown(prefix) if Some(prefix.as_bytes()) == expected_prefix.as_deref());
        drop(ns);
        let end = r.buffer_position() as usize;
        match event {
            Event::Start(e) if is_w && e.local_name().as_ref() == wanted => starts.push(start),
            Event::End(e) if is_w && e.local_name().as_ref() == wanted => {
                if let Some(open) = starts.pop() {
                    spans.push((open, end));
                }
            }
            Event::Empty(e) if is_w && e.local_name().as_ref() == wanted => {
                spans.push((start, end))
            }
            Event::Eof => break,
            _ => (),
        }
    }
    spans.sort_by_key(|(start, _)| *start);
    Ok(spans)
}

fn first_element_prefix(xml: &str) -> Option<Vec<u8>> {
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if rest.starts_with('?') || rest.starts_with('!') || rest.starts_with('/') {
            continue;
        }
        let end = rest.find(['>', '/', ' ', '\t', '\r', '\n'])?;
        let name = &rest[..end];
        return name
            .split_once(':')
            .map(|(prefix, _)| prefix.as_bytes().to_vec());
    }
    None
}

fn event_prefix(event: &Event<'_>) -> Option<Vec<u8>> {
    let name = match event {
        Event::Start(element) | Event::Empty(element) => element.name(),
        Event::End(element) => element.name(),
        _ => return None,
    };
    name.prefix()
        .map(|prefix| prefix.as_ref().as_bytes().to_vec())
}
