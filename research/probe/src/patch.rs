//! Feasibility spike only: bounded production parsing/locators are NOT implemented.
use quick_xml::{events::Event, name::ResolveResult, reader::NsReader};
use std::{
    io::{Cursor, Read, Write},
    ops::Range,
};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
type Error = Box<dyn std::error::Error>;

#[derive(Debug)]
struct Text {
    tag: Range<usize>,
    content: Range<usize>,
    value: String,
    group: usize,
}

/// Demonstrates namespace-aware text mapping, barriers, and byte-range patches.
pub fn replace(xml: &str, find: &str, replacement: &str) -> Result<(String, usize), Error> {
    if find.is_empty() {
        return Err("empty search".into());
    }
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().check_end_names = true;
    let mut texts = Vec::new();
    let mut group = 0;
    let mut paragraph = false;
    let mut active: Option<(Range<usize>, usize)> = None;
    let mut unsafe_content = false;
    loop {
        let start = reader.buffer_position() as usize;
        let (ns, event) = reader.read_resolved_event()?;
        let is_w = matches!(ns, ResolveResult::Bound(n) if n.as_ref() == W);
        let end = reader.buffer_position() as usize;
        match event {
            Event::DocType(_) => return Err("DTD refused".into()),
            Event::Start(e) | Event::Empty(e) if is_w => match e.local_name().as_ref() {
                "p" => {
                    if paragraph {
                        return Err("nested paragraphs refused".into());
                    }
                    paragraph = true;
                    group += 1;
                }
                "fldChar" | "fldSimple" | "instrText" | "ins" | "del" | "sdt" => {
                    unsafe_content = true
                }
                "tab" | "br" | "cr" | "drawing" | "object" | "hyperlink" => group += 1,
                "t" if paragraph => active = Some((start..end, end)),
                _ => (),
            },
            Event::End(e) if is_w => match e.local_name().as_ref() {
                "p" => {
                    paragraph = false;
                    group += 1;
                }
                "t" => {
                    if let Some((tag, content_start)) = active.take() {
                        let value =
                            quick_xml::escape::unescape(&xml[content_start..start])?.into_owned();
                        texts.push(Text {
                            tag,
                            content: content_start..start,
                            value,
                            group,
                        });
                    }
                }
                "hyperlink" => group += 1,
                _ => (),
            },
            Event::Eof => break,
            _ => (),
        }
    }
    // Deliberately conservative spike: a complex field anywhere refuses this part.
    if unsafe_content {
        return Err("complex content refused".into());
    }
    let mut patches: Vec<(Range<usize>, String)> = Vec::new();
    let mut count = 0;
    let mut begin = 0;
    while begin < texts.len() {
        let mut end = begin + 1;
        while end < texts.len() && texts[end].group == texts[begin].group {
            end += 1;
        }
        let slice = &texts[begin..end];
        let joined: String = slice.iter().map(|t| t.value.as_str()).collect();
        let matches: Vec<_> = joined
            .match_indices(find)
            .map(|(i, s)| i..i + s.len())
            .collect();
        let mut spans = Vec::new();
        let mut at = 0;
        for node in slice {
            spans.push(at..at + node.value.len());
            at += node.value.len();
        }
        let mut values = vec![String::new(); slice.len()];
        let copy = |out: &mut Vec<String>, range: Range<usize>| {
            for (i, span) in spans.iter().enumerate() {
                let a = span.start.max(range.start);
                let b = span.end.min(range.end);
                if a < b {
                    out[i].push_str(&joined[a..b]);
                }
            }
        };
        let mut cursor = 0;
        for m in &matches {
            copy(&mut values, cursor..m.start);
            let i = spans.iter().position(|s| s.contains(&m.start)).unwrap();
            values[i].push_str(replacement);
            cursor = m.end;
        }
        copy(&mut values, cursor..joined.len());
        count += matches.len();
        for (node, value) in slice.iter().zip(values) {
            if node.value == value {
                continue;
            }
            patches.push((
                node.content.clone(),
                quick_xml::escape::escape(&value).into_owned(),
            ));
            if value.trim() != value {
                let tag = &xml[node.tag.clone()];
                if !tag.contains("xml:space=") {
                    patches.push((
                        node.tag.clone(),
                        format!("{} xml:space=\"preserve\">", &tag[..tag.len() - 1]),
                    ));
                } else if !tag.contains("xml:space=\"preserve\"") {
                    return Err("unsupported xml:space spelling in spike".into());
                }
            }
        }
        begin = end;
    }
    patches.sort_by_key(|(r, _)| r.start);
    let mut result = xml.to_owned();
    for (range, value) in patches.into_iter().rev() {
        result.replace_range(range, &value);
    }
    Ok((result, count))
}

pub fn edit_package(
    bytes: &[u8],
    find: &str,
    replacement: &str,
) -> Result<(Vec<u8>, usize), Error> {
    let mut input = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut doc = String::new();
    input
        .by_name("word/document.xml")?
        .read_to_string(&mut doc)?;
    let (edited, count) = replace(&doc, find, replacement)?;
    if count == 0 {
        return Ok((bytes.to_vec(), 0));
    }
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let file = input.by_index(i)?;
        if file.name()? == "word/document.xml" {
            output.start_file(
                file.name()?,
                zip::write::SimpleFileOptions::default().compression_method(file.compression()),
            )?;
            output.write_all(edited.as_bytes())?;
        } else {
            output.raw_copy_file(file)?;
        }
    }
    Ok((output.finish()?.into_inner(), count))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn xml(s: &str) -> String {
        format!(
            "<v:document xmlns:v=\"{}\"><v:body><v:p>{s}</v:p></v:body></v:document>",
            W
        )
    }
    #[test]
    fn across_runs_preserves_markup_and_escapes() {
        let source =
            xml("<v:r><v:rPr><v:b/></v:rPr><v:t>前TA</v:t></v:r><v:r><v:t>RGET 后</v:t></v:r>");
        let (result, n) = replace(&source, "TARGET", "新&amp;").unwrap();
        assert_eq!(n, 1);
        assert!(result.contains("<v:rPr><v:b/></v:rPr>"));
        assert!(result.contains("前新&amp;amp;"));
        assert!(result.contains("xml:space=\"preserve\"> 后"));
    }
    #[test]
    fn tab_is_a_barrier() {
        assert_eq!(
            replace(
                &xml("<v:r><v:t>TA</v:t><v:tab/><v:t>RGET</v:t></v:r>"),
                "TARGET",
                "X"
            )
            .unwrap()
            .1,
            0
        );
    }
    #[test]
    fn fields_are_refused() {
        assert!(
            replace(
                &xml("<v:r><v:fldChar v:fldCharType=\"begin\"/><v:t>TARGET</v:t></v:r>"),
                "TARGET",
                "X"
            )
            .is_err()
        );
    }
    #[test]
    fn empty_search_is_refused() {
        assert!(replace(&xml(""), "", "X").is_err());
    }
    #[test]
    fn repeated_and_entity_matches() {
        let (s, n) = replace(&xml("<v:r><v:t>A&amp;B A&amp;B</v:t></v:r>"), "A&B", "C").unwrap();
        assert_eq!(n, 2);
        assert!(s.contains(">C C</v:t>"));
    }
}
