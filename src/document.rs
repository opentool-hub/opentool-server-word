use crate::{
    AppError, Result,
    workspace::{Fingerprint, MAX_FILE_BYTES, Workspace},
};
use quick_xml::{events::Event, name::ResolveResult, reader::NsReader};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CONTENT_TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const WP_DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const DRAWINGML: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const MAX_EXPANDED_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PART_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;

#[derive(Clone, Debug)]
pub struct TextNode {
    pub start: usize,
    pub end: usize,
    pub text: String,
}
#[derive(Clone, Debug)]
pub enum Chunk {
    Text(usize),
    Barrier(String),
}
#[derive(Clone, Debug)]
pub struct Paragraph {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub nodes: Vec<TextNode>,
    pub chunks: Vec<Chunk>,
    pub style: Option<String>,
    pub outline: Option<u8>,
    pub blocked: bool,
    pub table_cell: Option<(usize, usize, usize)>,
    pub hash: String,
}
#[derive(Clone, Debug)]
pub struct Table {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub rows: Vec<Vec<String>>,
    pub row_spans: Vec<(usize, usize)>,
    pub cell_spans: Vec<Vec<(usize, usize)>>,
}
#[derive(Clone, Debug)]
pub struct Image {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub relationship_id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Locator {
    pub document_id: String,
    pub revision: u64,
    pub kind: String,
    pub part: String,
    pub index: usize,
    pub fingerprint: String,
    pub path: Vec<PathStep>,
}
#[derive(Clone, Debug, Serialize)]
pub struct PathStep {
    pub kind: String,
    pub index: usize,
}
#[derive(Clone, Debug, Default)]
pub struct PartIndex {
    pub paragraphs: Vec<Paragraph>,
    pub tables: Vec<Table>,
    pub images: Vec<Image>,
    pub sections: Vec<serde_json::Value>,
    pub width_prefix: String,
}

#[derive(Clone)]
pub struct Document {
    pub id: String,
    pub path: String,
    pub parts: BTreeMap<String, Vec<u8>>,
    pub original: Option<Vec<u8>>,
    pub baseline: Option<Fingerprint>,
    pub revision: u64,
    pub dirty: bool,
    pub read_only: bool,
    pub overwrite: bool,
    pub created: bool,
}

impl Document {
    pub fn open(id: String, path: &str, workspace: &Workspace, read_only: bool) -> Result<Self> {
        require_docx_path(path)?;
        let (bytes, baseline) = workspace.read(path)?;
        let parts = unpack(&bytes)?;
        let doc = Self {
            id,
            path: path.into(),
            parts,
            original: Some(bytes),
            baseline: Some(baseline),
            revision: 0,
            dirty: false,
            read_only,
            overwrite: false,
            created: false,
        };
        doc.validate_basic()?;
        Ok(doc)
    }

    pub fn from_bytes(id: String, path: &str, bytes: Vec<u8>) -> Result<Self> {
        require_docx_path(path)?;
        let parts = unpack(&bytes)?;
        let doc = Self {
            id,
            path: path.into(),
            parts,
            original: Some(bytes),
            baseline: None,
            revision: 0,
            dirty: false,
            read_only: true,
            overwrite: false,
            created: false,
        };
        doc.validate_basic()?;
        Ok(doc)
    }

    pub fn create(
        id: String,
        path: &str,
        title: Option<&str>,
        author: Option<&str>,
        overwrite: bool,
    ) -> Result<Self> {
        require_docx_path(path)?;
        let mut writer = office_oxide::docx::write::DocxWriter::new();
        writer.add_paragraph("");
        writer.set_section_props(
            Some(office_oxide::ir::PageSetup::default()),
            None,
            office_oxide::ir::SectionBreakType::Continuous,
        );
        let mut cursor = Cursor::new(Vec::new());
        writer
            .write_to(&mut cursor)
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        let parts = unpack(&cursor.into_inner())?;
        let mut doc = Self {
            id,
            path: path.into(),
            parts,
            original: None,
            baseline: None,
            revision: 0,
            dirty: true,
            read_only: false,
            overwrite,
            created: true,
        };
        if title.is_some() || author.is_some() {
            doc.set_properties(title, author, None, None, None)?;
        }
        Ok(doc)
    }

    pub fn save(
        &mut self,
        workspace: &Workspace,
        path: Option<&str>,
        overwrite: Option<bool>,
        backup: bool,
    ) -> Result<serde_json::Value> {
        if self.read_only {
            return Err(AppError::Unsupported(
                "document was opened read-only".into(),
            ));
        }
        let target = path.unwrap_or(&self.path);
        workspace.validate_relative(target)?;
        let same = workspace.same_save_target(target, &self.path)?;
        let allow = overwrite.unwrap_or(if same {
            self.baseline.is_some() || (self.created && self.overwrite)
        } else {
            false
        });
        if !self.dirty && same {
            return Ok(
                serde_json::json!({"saved":true,"changed":false,"revision":self.revision,"path":self.path,"sha256":self.baseline.as_ref().map(|f|f.sha256.clone()),"backup_path":null}),
            );
        }
        self.validate_basic()?;
        let bytes = self.pack()?;
        let expected = if same { self.baseline.as_ref() } else { None };
        let (fp, backup_path) = workspace.atomic_write(target, &bytes, allow, expected, backup)?;
        self.path = target.to_string();
        self.baseline = Some(fp.clone());
        self.original = Some(bytes);
        self.dirty = false;
        self.created = false;
        self.overwrite = false;
        Ok(
            serde_json::json!({"saved":true,"changed":true,"revision":self.revision,"path":self.path,"size":fp.len,"sha256":fp.sha256,"backup_path":backup_path}),
        )
    }

    pub fn pack(&self) -> Result<Vec<u8>> {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &self.parts {
            out.start_file(name, opt).map_err(invalid_zip)?;
            out.write_all(data)?;
        }
        out.finish().map(|c| c.into_inner()).map_err(invalid_zip)
    }

    pub fn part_text(&self, name: &str) -> Result<String> {
        let data = self
            .parts
            .get(name)
            .ok_or_else(|| AppError::InvalidDocx(format!("missing {name}")))?;
        String::from_utf8(data.clone())
            .map_err(|_| AppError::Unsupported(format!("non-UTF8 XML part {name}")))
    }
    pub fn memory_size(&self) -> usize {
        self.parts
            .values()
            .map(Vec::len)
            .sum::<usize>()
            .saturating_add(self.original.as_ref().map_or(0, Vec::len))
    }
    pub fn set_part_text(&mut self, name: &str, text: String) {
        self.parts.insert(name.into(), text.into_bytes());
        self.dirty = true;
    }
    pub fn add_image_part(
        &mut self,
        bytes: &[u8],
        extension: &str,
        mime: &str,
    ) -> Result<(String, String)> {
        if !matches!(
            (extension, mime),
            ("png", "image/png") | ("jpg", "image/jpeg")
        ) {
            return Err(AppError::InvalidParams(
                "image type must be PNG or JPEG".into(),
            ));
        }
        let mut serial = 1usize;
        let (media_path, target) = loop {
            let target = format!("media/opentool_image_{serial}.{extension}");
            let path = format!("word/{target}");
            if !self.parts.contains_key(&path) {
                break (path, target);
            }
            serial += 1;
        };
        let mut rel_xml=self.parts.get("word/_rels/document.xml.rels").map(|x|String::from_utf8_lossy(x).into_owned()).unwrap_or_else(||format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"{PKG_REL}\"></Relationships>"));
        let ids = relationship_ids(&rel_xml)?;
        let mut n = 1usize;
        let relationship_id = loop {
            let id = format!("rIdOpenToolImage{n}");
            if !ids.contains(&id) {
                break id;
            }
            n += 1;
        };
        let relationship = format!(
            "<Relationship xmlns=\"{PKG_REL}\" Id=\"{relationship_id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"{target}\"/>"
        );
        rel_xml = insert_before_root_end(&rel_xml, &relationship)?;
        let mut types = String::from_utf8(
            self.parts
                .get("[Content_Types].xml")
                .ok_or_else(|| AppError::InvalidDocx("missing [Content_Types].xml".into()))?
                .clone(),
        )
        .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        if !has_default_extension(&types, extension)? {
            let element = format!(
                "<Default xmlns=\"{CONTENT_TYPES}\" Extension=\"{extension}\" ContentType=\"{mime}\"/>"
            );
            types = insert_before_root_end(&types, &element)?;
        }
        self.parts.insert(media_path, bytes.to_vec());
        self.parts
            .insert("word/_rels/document.xml.rels".into(), rel_xml.into_bytes());
        self.parts
            .insert("[Content_Types].xml".into(), types.into_bytes());
        self.dirty = true;
        Ok((relationship_id, target))
    }
    pub fn index(&self) -> Result<PartIndex> {
        scan_document(&self.part_text("word/document.xml")?)
    }

    pub fn locator(&self, part: &str, kind: &str, index: usize, revision: u64) -> Result<Locator> {
        let raw = self
            .parts
            .get(part)
            .ok_or_else(|| AppError::StaleLocator("target part no longer exists".into()))?;
        let xml = std::str::from_utf8(raw).map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        let idx = scan_document(xml)?;
        let (start, end) =
            match kind {
                "paragraph" => {
                    let p = idx.paragraphs.get(index).ok_or_else(|| {
                        AppError::StaleLocator("paragraph index no longer exists".into())
                    })?;
                    (p.start, p.end)
                }
                "table" => {
                    let t = idx.tables.get(index).ok_or_else(|| {
                        AppError::StaleLocator("table index no longer exists".into())
                    })?;
                    (t.start, t.end)
                }
                "image" => {
                    let image = idx.images.get(index).ok_or_else(|| {
                        AppError::StaleLocator("image index no longer exists".into())
                    })?;
                    (image.start, image.end)
                }
                "section" => {
                    let section = idx.sections.get(index).ok_or_else(|| {
                        AppError::StaleLocator("section index no longer exists".into())
                    })?;
                    (
                        section["start"].as_u64().ok_or_else(|| {
                            AppError::InvalidDocx("section start is missing".into())
                        })? as usize,
                        section["end"]
                            .as_u64()
                            .ok_or_else(|| AppError::InvalidDocx("section end is missing".into()))?
                            as usize,
                    )
                }
                _ => {
                    return Err(AppError::InvalidParams(
                        "locator kind must be paragraph, table, image, or section".into(),
                    ));
                }
            };
        Ok(Locator {
            document_id: self.id.clone(),
            revision,
            kind: kind.into(),
            part: part.into(),
            index,
            fingerprint: format!("{:x}", Sha256::digest(&raw[start..end])),
            path: vec![PathStep {
                kind: kind.into(),
                index,
            }],
        })
    }

    pub fn check_locator(
        &self,
        value: &serde_json::Value,
        expected_revision: u64,
        kind: &str,
    ) -> Result<usize> {
        if expected_revision != self.revision {
            return Err(AppError::RevisionConflict {
                expected: expected_revision,
                current: self.revision,
            });
        }
        let id = value
            .get("document_id")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let revision = value
            .get("revision")
            .and_then(|x| x.as_u64())
            .unwrap_or(u64::MAX);
        let actual_kind = value.get("kind").and_then(|x| x.as_str()).unwrap_or("");
        let part = value.get("part").and_then(|x| x.as_str()).unwrap_or("");
        let index = value
            .get("index")
            .and_then(|x| x.as_u64())
            .unwrap_or(u64::MAX) as usize;
        let fingerprint = value
            .get("fingerprint")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if id != self.id
            || revision != self.revision
            || actual_kind != kind
            || part != "word/document.xml"
        {
            return Err(AppError::StaleLocator(
                "document, revision, kind, or part mismatch; re-read the document".into(),
            ));
        }
        if self.locator(part, kind, index, self.revision)?.fingerprint != fingerprint {
            return Err(AppError::StaleLocator(
                "element content or structure changed; re-read the document".into(),
            ));
        }
        Ok(index)
    }

    pub fn validate_basic(&self) -> Result<Vec<serde_json::Value>> {
        for required in ["[Content_Types].xml", "_rels/.rels", "word/document.xml"] {
            if !self.parts.contains_key(required) {
                return Err(AppError::InvalidDocx(format!(
                    "required part {required} is missing"
                )));
            }
        }
        for (name, bytes) in &self.parts {
            if name.ends_with(".xml") || name.ends_with(".rels") {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| AppError::Unsupported(format!("non-UTF8 XML part {name}")))?;
                let mut r = NsReader::from_str(text);
                loop {
                    match r.read_resolved_event() {
                        Ok((_, Event::DocType(_))) => {
                            return Err(AppError::InvalidDocx(format!(
                                "DTD is forbidden in {name}"
                            )));
                        }
                        Ok((_, Event::Eof)) => break,
                        Ok(_) => {}
                        Err(e) => {
                            return Err(AppError::InvalidDocx(format!(
                                "malformed XML in {name}: {e}"
                            )));
                        }
                    }
                }
            }
        }
        let mut issues = Vec::new();
        for (name, rels) in self
            .parts
            .iter()
            .filter(|(name, _)| name.ends_with(".rels"))
        {
            let source = relationship_source(name)?;
            let s = std::str::from_utf8(rels).map_err(|e| AppError::InvalidDocx(e.to_string()))?;
            for (target, external) in scan_relationship_targets(s)? {
                if external {
                    issues.push(serde_json::json!({"code":"EXTERNAL_RELATIONSHIP","source":source,"target":target}));
                    continue;
                }
                let part = resolve_part(&source, &target)?;
                if !self.parts.contains_key(&part) {
                    return Err(AppError::InvalidDocx(format!(
                        "relationship target {part} from {name} is missing"
                    )));
                }
            }
        }
        Ok(issues)
    }

    pub fn metadata(&self) -> Result<serde_json::Value> {
        let core = self
            .parts
            .get("docProps/core.xml")
            .map(|v| String::from_utf8_lossy(v).to_string())
            .unwrap_or_default();
        let idx = self.index()?;
        let body_paras = idx
            .paragraphs
            .iter()
            .filter(|p| p.table_cell.is_none())
            .count();
        let headers = self
            .parts
            .keys()
            .filter(|k| k.starts_with("word/header") && k.ends_with(".xml"))
            .count();
        let footers = self
            .parts
            .keys()
            .filter(|k| k.starts_with("word/footer") && k.ends_with(".xml"))
            .count();
        let file_size = if self.dirty {
            self.pack()?.len()
        } else {
            self.original.as_ref().map_or(0, Vec::len)
        };
        let mut sections = Vec::new();
        for (index, section) in idx.sections.iter().enumerate() {
            let mut value = section.clone();
            if let Some(object) = value.as_object_mut() {
                object.remove("start");
                object.remove("end");
            }
            value["locator"] = serde_json::to_value(self.locator(
                "word/document.xml",
                "section",
                index,
                self.revision,
            )?)
            .map_err(|e| AppError::Internal(e.to_string()))?;
            sections.push(value);
        }
        Ok(
            serde_json::json!({"title":local_text(&core,"title"),"author":local_text(&core,"creator"),"paragraph_count":body_paras,"paragraph_count_including_tables":idx.paragraphs.len(),"table_count":idx.tables.len(),"image_count":idx.images.len(),"outline":heading_outline(&idx),"sections":sections,"section_count":idx.sections.len(),"header_parts":headers,"footer_parts":footers,"file_size":file_size,"revision":self.revision,"dirty":self.dirty,"capabilities":{"read":true,"search":true,"replace_text":true,"paragraph_basic":true,"heading_basic":true,"table_read":true,"table_edit":true,"table_edit_scope":"regular grid only; merged and nested structures are refused","image_inspect":true,"image_edit":true,"image_edit_scope":"PNG and JPEG insertion; deleting an instance retains orphan package media","style_edit":true,"style_edit_scope":"local paragraph and text-run formatting only","page_edit":true,"header_footer_edit":false,"properties_edit":true,"visual_pagination":false}}),
        )
    }

    pub fn set_properties(
        &mut self,
        title: Option<&str>,
        author: Option<&str>,
        subject: Option<&str>,
        keywords: Option<&str>,
        description: Option<&str>,
    ) -> Result<()> {
        let mut xml = self.parts.get("docProps/core.xml").map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_else(|| "<?xml version=\"1.0\" encoding=\"UTF-8\"?><cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"/>".into());
        for (tag, value) in [
            ("dc:title", title),
            ("dc:creator", author),
            ("dc:subject", subject),
            ("cp:keywords", keywords),
            ("dc:description", description),
        ] {
            if let Some(value) = value {
                if value.len() > 64 * 1024 {
                    return Err(AppError::ResourceLimit("property value too long".into()));
                }
                xml = replace_or_insert(&xml, tag, &quick_xml::escape::escape(value))?;
            }
        }
        self.parts
            .insert("docProps/core.xml".into(), xml.into_bytes());
        let mut ct = self.part_text("[Content_Types].xml")?;
        if !ct.contains("core-properties") {
            ct = insert_before_root_end(
                &ct,
                "<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>",
            )?;
            self.parts
                .insert("[Content_Types].xml".into(), ct.into_bytes());
        }
        let mut rel = self.part_text("_rels/.rels")?;
        if !rel.contains("metadata/core-properties") {
            rel = insert_before_root_end(
                &rel,
                "<Relationship Id=\"rIdWordCore\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>",
            )?;
            self.parts.insert("_rels/.rels".into(), rel.into_bytes());
        }
        self.dirty = true;
        Ok(())
    }
}

pub fn unpack(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::ResourceLimit(
            "DOCX exceeds compressed size limit".into(),
        ));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
    if archive.len() > MAX_ENTRIES {
        return Err(AppError::ResourceLimit("too many ZIP entries".into()));
    }
    let mut parts = BTreeMap::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let f = archive
            .by_index(i)
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        if f.is_dir() {
            continue;
        }
        let name = f
            .name()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
            .to_string();
        if name.starts_with('/')
            || name.contains('\\')
            || name
                .split('/')
                .any(|c| c == ".." || c == "." || c.is_empty())
        {
            return Err(AppError::InvalidDocx(format!(
                "unsafe ZIP entry name: {name}"
            )));
        }
        if f.size() > MAX_PART_BYTES {
            return Err(AppError::ResourceLimit(format!(
                "ZIP part {name} exceeds per-part limit"
            )));
        }
        total = total
            .checked_add(f.size())
            .ok_or_else(|| AppError::ResourceLimit("expanded ZIP size overflow".into()))?;
        if total > MAX_EXPANDED_BYTES {
            return Err(AppError::ResourceLimit(
                "expanded DOCX exceeds 256 MiB".into(),
            ));
        }
        let declared_size = f.size();
        let mut data = Vec::with_capacity(declared_size as usize);
        f.take(MAX_PART_BYTES + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_PART_BYTES {
            return Err(AppError::ResourceLimit(format!(
                "ZIP part {name} expands beyond the per-part limit"
            )));
        }
        total = total
            .saturating_sub(declared_size)
            .checked_add(data.len() as u64)
            .ok_or_else(|| AppError::ResourceLimit("expanded ZIP size overflow".into()))?;
        if total > MAX_EXPANDED_BYTES {
            return Err(AppError::ResourceLimit(
                "expanded DOCX exceeds 256 MiB".into(),
            ));
        }
        if parts.insert(name.clone(), data).is_some() {
            return Err(AppError::InvalidDocx(format!("duplicate ZIP part {name}")));
        }
    }
    Ok(parts)
}

fn invalid_zip(e: zip::result::ZipError) -> AppError {
    AppError::InvalidDocx(e.to_string())
}

fn scan_document(xml: &str) -> Result<PartIndex> {
    let mut out = PartIndex::default();
    let mut r = NsReader::from_str(xml);
    r.config_mut().check_end_names = true;
    let mut p: Option<Paragraph> = None;
    let mut active_image: Option<Image> = None;
    let mut active: Option<(usize, usize)> = None;
    let mut active_text = String::new();
    let mut table_stack: Vec<(usize, usize)> = Vec::new();
    let mut row_idx: Vec<usize> = Vec::new();
    let mut cell_idx: Vec<usize> = Vec::new();
    loop {
        let start = r.buffer_position() as usize;
        let (ns, event) = r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        let is_w = matches!(&ns,ResolveResult::Bound(uri) if uri.as_ref()==W);
        let is_wp = matches!(&ns,ResolveResult::Bound(uri) if uri.as_ref()==WP_DRAWING);
        let is_a = matches!(&ns,ResolveResult::Bound(uri) if uri.as_ref()==DRAWINGML);
        drop(ns);
        let end = r.buffer_position() as usize;
        match event {
            Event::DocType(_) => return Err(AppError::InvalidDocx("DTD is forbidden".into())),
            Event::Start(e) => {
                let local = e.local_name();
                let local = local.as_ref();
                if is_wp
                    && local == "docPr"
                    && let Some(image) = active_image.as_mut()
                {
                    image.name = attribute(&e, "name");
                    image.description = attribute(&e, "descr");
                }
                if is_a
                    && local == "blip"
                    && let Some(image) = active_image.as_mut()
                {
                    image.relationship_id = attribute(&e, "embed");
                }
                if is_w {
                    match local {
                        "p" => {
                            let cell = table_stack.last().map(|(ti, _)| {
                                (
                                    *ti,
                                    *row_idx.last().unwrap_or(&0),
                                    *cell_idx.last().unwrap_or(&0),
                                )
                            });
                            p = Some(Paragraph {
                                index: out.paragraphs.len(),
                                start,
                                end,
                                text: String::new(),
                                nodes: Vec::new(),
                                chunks: Vec::new(),
                                style: None,
                                outline: None,
                                blocked: false,
                                table_cell: cell,
                                hash: String::new(),
                            });
                        }
                        "tbl" => {
                            let idx = out.tables.len();
                            out.tables.push(Table {
                                index: idx,
                                start,
                                end,
                                rows: Vec::new(),
                                row_spans: Vec::new(),
                                cell_spans: Vec::new(),
                            });
                            table_stack.push((idx, 0));
                            row_idx.push(0);
                            cell_idx.push(0);
                        }
                        "tr" => {
                            if let Some((ti, _)) = table_stack.last() {
                                let table = &mut out.tables[*ti];
                                table.rows.push(Vec::new());
                                table.row_spans.push((start, end));
                                table.cell_spans.push(Vec::new());
                                if let Some(last) = table_stack.last_mut() {
                                    last.1 = table.rows.len() - 1;
                                }
                                if let Some(x) = row_idx.last_mut() {
                                    *x = table.rows.len() - 1;
                                }
                                if let Some(x) = cell_idx.last_mut() {
                                    *x = 0;
                                }
                            }
                        }
                        "tc" => {
                            if let Some((ti, row)) = table_stack.last() {
                                let table = &mut out.tables[*ti];
                                while table.rows.len() <= *row {
                                    table.rows.push(Vec::new());
                                    table.row_spans.push((start, end));
                                }
                                let col = table.rows[*row].len();
                                table.rows[*row].push(String::new());
                                table.cell_spans[*row].push((start, end));
                                if let Some(x) = cell_idx.last_mut() {
                                    *x = col;
                                }
                            }
                        }
                        "pStyle" => {
                            if let Some(p) = p.as_mut() {
                                p.style = attribute(&e, "val");
                            }
                        }
                        "outlineLvl" => {
                            if let Some(p) = p.as_mut() {
                                p.outline = attribute(&e, "val")
                                    .and_then(|x| x.parse::<u8>().ok())
                                    .map(|x| x.saturating_add(1));
                            }
                        }
                        "tab" => append_barrier(&mut p, "\t"),
                        "br" | "cr" => append_barrier(&mut p, "\n"),
                        "fldChar" | "fldSimple" | "instrText" | "del" | "ins" | "sdt" => {
                            if let Some(p) = p.as_mut() {
                                p.blocked = true;
                            }
                        }
                        "drawing" => {
                            active_image = Some(Image {
                                index: out.images.len(),
                                start,
                                end,
                                relationship_id: None,
                                name: None,
                                description: None,
                            });
                            append_barrier(&mut p, "\u{fffc}");
                        }
                        "hyperlink" => append_barrier(&mut p, ""),
                        "t" => {
                            if p.is_some() {
                                active = Some((start, end));
                                active_text.clear();
                            }
                        }
                        _ => (),
                    }
                }
            }
            Event::Empty(e) => {
                let local = e.local_name();
                let local = local.as_ref();
                if is_wp
                    && local == "docPr"
                    && let Some(image) = active_image.as_mut()
                {
                    image.name = attribute_empty(&e, "name");
                    image.description = attribute_empty(&e, "descr");
                }
                if is_a
                    && local == "blip"
                    && let Some(image) = active_image.as_mut()
                {
                    image.relationship_id = attribute_empty(&e, "embed");
                }
                if is_w {
                    match local {
                        "p" => {
                            let cell = table_stack.last().map(|(ti, _)| {
                                (
                                    *ti,
                                    *row_idx.last().unwrap_or(&0),
                                    *cell_idx.last().unwrap_or(&0),
                                )
                            });
                            out.paragraphs.push(Paragraph {
                                index: out.paragraphs.len(),
                                start,
                                end,
                                text: String::new(),
                                nodes: Vec::new(),
                                chunks: Vec::new(),
                                style: None,
                                outline: None,
                                blocked: false,
                                table_cell: cell,
                                hash: format!("{:x}", Sha256::digest(&xml[start..end])),
                            });
                        }
                        "pStyle" => {
                            if let Some(p) = p.as_mut() {
                                p.style = attribute_empty(&e, "val");
                            }
                        }
                        "outlineLvl" => {
                            if let Some(p) = p.as_mut() {
                                p.outline = attribute_empty(&e, "val")
                                    .and_then(|x| x.parse::<u8>().ok())
                                    .map(|x| x.saturating_add(1));
                            }
                        }
                        "fldChar" | "fldSimple" | "instrText" | "del" | "ins" | "sdt" => {
                            if let Some(p) = p.as_mut() {
                                p.blocked = true;
                            }
                        }
                        "tab" => append_barrier(&mut p, "\t"),
                        "br" | "cr" => append_barrier(&mut p, "\n"),
                        "drawing" => {
                            out.images.push(Image {
                                index: out.images.len(),
                                start,
                                end,
                                relationship_id: None,
                                name: None,
                                description: None,
                            });
                            append_barrier(&mut p, "\u{fffc}");
                        }
                        _ => (),
                    }
                }
            }
            Event::Text(e) => {
                if active.is_some() {
                    let raw = e.xml10_content();
                    active_text.push_str(
                        &quick_xml::escape::unescape(&raw)
                            .map_err(|e| AppError::InvalidDocx(e.to_string()))?,
                    );
                }
            }
            Event::CData(e) => {
                if active.is_some() {
                    active_text.push_str(&e.xml_content(quick_xml::XmlVersion::Explicit1_0));
                }
            }
            Event::GeneralRef(e) => {
                if active.is_some() {
                    let name = e.as_ref();
                    let value = match name {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => {
                            return Err(AppError::InvalidDocx(
                                "unresolved XML entity reference".into(),
                            ));
                        }
                    };
                    active_text.push(value);
                }
            }
            Event::End(e) => {
                let n = e.local_name();
                let n = n.as_ref();
                if is_w {
                    match n {
                        "t" => {
                            if let Some((s, _tag_end)) = active.take() {
                                let ni = p.as_ref().map(|x| x.nodes.len()).unwrap_or(0);
                                let node = TextNode {
                                    start: s,
                                    end,
                                    text: active_text.clone(),
                                };
                                if let Some(p) = p.as_mut() {
                                    p.text.push_str(&node.text);
                                    p.chunks.push(Chunk::Text(ni));
                                    p.nodes.push(node);
                                    if let Some((ti, row, col)) = p.table_cell
                                        && let Some(c) = out
                                            .tables
                                            .get_mut(ti)
                                            .and_then(|t| t.rows.get_mut(row))
                                            .and_then(|r| r.get_mut(col))
                                    {
                                        c.push_str(&active_text);
                                    }
                                }
                            }
                        }
                        "p" => {
                            if let Some(mut p) = p.take() {
                                p.end = end;
                                let raw = xml.get(p.start..p.end).unwrap_or("");
                                p.hash = format!("{:x}", Sha256::digest(raw));
                                out.paragraphs.push(p);
                            }
                        }
                        "tr" => {
                            if let Some((ti, row)) = table_stack.last()
                                && let Some(span) = out.tables[*ti].row_spans.get_mut(*row)
                            {
                                span.1 = end;
                            }
                        }
                        "tc" => {
                            if let Some((ti, row)) = table_stack.last()
                                && let Some(cell) = out.tables[*ti]
                                    .cell_spans
                                    .get_mut(*row)
                                    .and_then(|cells| cells.get_mut(*cell_idx.last().unwrap_or(&0)))
                            {
                                cell.1 = end;
                            }
                        }
                        "hyperlink" => append_barrier(&mut p, ""),
                        "drawing" => {
                            if let Some(mut image) = active_image.take() {
                                image.end = end;
                                out.images.push(image);
                            }
                        }
                        "tbl" => {
                            if let Some((ti, _)) = table_stack.pop() {
                                out.tables[ti].end = end;
                                row_idx.pop();
                                cell_idx.pop();
                            }
                        }
                        _ => (),
                    }
                }
            }
            Event::Eof => break,
            _ => (),
        }
    }
    out.width_prefix = xml_prefix_for_w(xml);
    out.sections = scan_sections(xml)?;
    Ok(out)
}

fn scan_sections(xml: &str) -> Result<Vec<serde_json::Value>> {
    let mut reader = NsReader::from_str(xml);
    let mut sections = Vec::new();
    let mut current: Option<serde_json::Map<String, serde_json::Value>> = None;
    loop {
        let start = reader.buffer_position() as usize;
        let (namespace, event) = reader
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?;
        let is_w = matches!(namespace, ResolveResult::Bound(uri) if uri.as_ref()==W);
        drop(namespace);
        let end = reader.buffer_position() as usize;
        match event {
            Event::Start(element) if is_w => match element.local_name().as_ref() {
                "sectPr" => {
                    let mut section = serde_json::Map::new();
                    section.insert("start".into(), serde_json::json!(start));
                    current = Some(section);
                }
                "pgSz" => {
                    if let Some(section) = current.as_mut() {
                        for (attr_name, key) in [
                            ("w", "width_twips"),
                            ("h", "height_twips"),
                            ("orient", "orientation"),
                        ] {
                            if let Some(value) = attribute(&element, attr_name) {
                                section.insert(key.into(), serde_json::json!(value));
                            }
                        }
                    }
                }
                "pgMar" => {
                    if let Some(section) = current.as_mut() {
                        let mut margins = serde_json::Map::new();
                        for (attr_name, key) in [
                            ("top", "top_twips"),
                            ("right", "right_twips"),
                            ("bottom", "bottom_twips"),
                            ("left", "left_twips"),
                            ("header", "header_twips"),
                            ("footer", "footer_twips"),
                            ("gutter", "gutter_twips"),
                        ] {
                            if let Some(value) =
                                attribute(&element, attr_name).and_then(|v| v.parse::<u64>().ok())
                            {
                                margins.insert(key.into(), serde_json::json!(value));
                            }
                        }
                        section.insert("margins".into(), serde_json::Value::Object(margins));
                    }
                }
                _ => (),
            },
            Event::Empty(element) if is_w => match element.local_name().as_ref() {
                "sectPr" => {
                    let mut section = serde_json::Map::new();
                    section.insert("start".into(), serde_json::json!(start));
                    section.insert("end".into(), serde_json::json!(end));
                    sections.push(serde_json::Value::Object(section));
                }
                "pgSz" => {
                    if let Some(section) = current.as_mut() {
                        for (attr_name, key) in [
                            ("w", "width_twips"),
                            ("h", "height_twips"),
                            ("orient", "orientation"),
                        ] {
                            if let Some(value) = attribute_empty(&element, attr_name) {
                                section.insert(key.into(), serde_json::json!(value));
                            }
                        }
                    }
                }
                "pgMar" => {
                    if let Some(section) = current.as_mut() {
                        let mut margins = serde_json::Map::new();
                        for (attr_name, key) in [
                            ("top", "top_twips"),
                            ("right", "right_twips"),
                            ("bottom", "bottom_twips"),
                            ("left", "left_twips"),
                            ("header", "header_twips"),
                            ("footer", "footer_twips"),
                            ("gutter", "gutter_twips"),
                        ] {
                            if let Some(value) = attribute_empty(&element, attr_name)
                                .and_then(|v| v.parse::<u64>().ok())
                            {
                                margins.insert(key.into(), serde_json::json!(value));
                            }
                        }
                        section.insert("margins".into(), serde_json::Value::Object(margins));
                    }
                }
                _ => (),
            },
            Event::End(element) if is_w && element.local_name().as_ref() == "sectPr" => {
                if let Some(mut section) = current.take() {
                    section.insert("end".into(), serde_json::json!(end));
                    sections.push(serde_json::Value::Object(section));
                }
            }
            Event::Eof => break,
            _ => (),
        }
    }
    Ok(sections)
}

fn xml_prefix_for_w(xml: &str) -> String {
    let mut r = NsReader::from_str(xml);
    loop {
        match r.read_resolved_event() {
            Ok((ResolveResult::Bound(ns), Event::Start(e))) if ns.as_ref() == W => {
                let q = e.name();
                return q
                    .as_ref()
                    .split_once(':')
                    .map(|x| x.0.to_owned())
                    .unwrap_or_default();
            }
            Ok((_, Event::Eof)) | Err(_) => return "w".into(),
            _ => (),
        }
    }
}
fn append_barrier(p: &mut Option<Paragraph>, s: &str) {
    if let Some(p) = p.as_mut() {
        p.text.push_str(s);
        p.chunks.push(Chunk::Barrier(s.into()));
    }
}
fn attribute(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes()
        .with_checks(false)
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name)
        .map(|a| a.value.to_string())
}
fn attribute_empty(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    attribute(e, name)
}
pub fn heading_outline(idx: &PartIndex) -> Vec<serde_json::Value> {
    idx.paragraphs
        .iter()
        .filter_map(|p| {
            let named = p
                .style
                .as_deref()
                .and_then(|s| s.strip_prefix("Heading"))
                .and_then(|x| x.parse::<u8>().ok());
            p.outline.or(named).filter(|l| (1..=9).contains(l)).map(
                |level| serde_json::json!({"level":level,"text":p.text,"paragraph_index":p.index}),
            )
        })
        .collect()
}
fn local_text(xml: &str, local: &str) -> Option<String> {
    let mut r = NsReader::from_str(xml);
    let mut found = false;
    let mut value = String::new();
    loop {
        match r.read_resolved_event().ok()? {
            (_, Event::Start(e)) if e.local_name().as_ref() == local => found = true,
            (_, Event::Text(e)) if found => value.push_str(&e.xml10_content()),
            (_, Event::End(e)) if found && e.local_name().as_ref() == local => {
                return Some(quick_xml::escape::unescape(&value).ok()?.into_owned());
            }
            (_, Event::Eof) => return None,
            _ => (),
        }
    }
}
pub fn local_text_public(xml: &str, local: &str) -> Option<String> {
    local_text(xml, local)
}
pub fn scan_document_public(xml: &str) -> Result<PartIndex> {
    scan_document(xml)
}
fn replace_or_insert(xml: &str, tag: &str, value: &str) -> Result<String> {
    let open = format!("<{tag}");
    if let Some(s) = xml.find(&open)
        && let Some(gt) = xml[s..].find('>')
    {
        let body = s + gt + 1;
        if xml[s..body].ends_with("/>") {
            let mut out = xml.to_owned();
            out.replace_range(s..body, &format!("<{tag}>{value}</{tag}>"));
            return Ok(out);
        }
        if let Some(e) = xml[body..].find(&format!("</{tag}>")) {
            let mut out = xml.to_owned();
            out.replace_range(body..body + e, value);
            return Ok(out);
        }
    }
    insert_before_root_end(xml, &format!("<{tag}>{value}</{tag}>"))
}
fn insert_before_root_end(xml: &str, fragment: &str) -> Result<String> {
    if let Some(pos) = xml.rfind("</") {
        let mut out = xml.to_owned();
        out.insert_str(pos, fragment);
        return Ok(out);
    }
    let start = xml
        .find('<')
        .ok_or_else(|| AppError::InvalidDocx("missing XML root element".into()))?;
    let tag_start = if xml[start..].starts_with("<?") {
        xml[start..]
            .find("?>")
            .map(|n| start + n + 2)
            .and_then(|n| xml[n..].find('<').map(|m| n + m))
            .ok_or_else(|| AppError::InvalidDocx("missing XML root element".into()))?
    } else {
        start
    };
    let open_end = xml[tag_start..]
        .find("/>")
        .map(|n| tag_start + n)
        .ok_or_else(|| AppError::InvalidDocx("missing XML root end tag".into()))?;
    let name = xml[tag_start + 1..open_end]
        .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .next()
        .unwrap_or("");
    if name.is_empty() {
        return Err(AppError::InvalidDocx("invalid XML root element".into()));
    }
    let mut out = xml.to_owned();
    out.replace_range(open_end..open_end + 2, &format!(">{fragment}</{name}>"));
    Ok(out)
}
fn scan_relationship_targets(xml: &str) -> Result<Vec<(String, bool)>> {
    let mut r = NsReader::from_str(xml);
    let mut out = Vec::new();
    loop {
        match r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
        {
            (ResolveResult::Bound(ns), Event::Start(e))
            | (ResolveResult::Bound(ns), Event::Empty(e))
                if ns.as_ref() == PKG_REL && e.local_name().as_ref() == "Relationship" =>
            {
                let target = attribute(&e, "Target").unwrap_or_default();
                let ext = attribute(&e, "TargetMode").is_some_and(|x| x == "External");
                if !target.is_empty() {
                    out.push((target, ext));
                }
            }
            (_, Event::Eof) => break,
            _ => (),
        }
    }
    Ok(out)
}
fn relationship_ids(xml: &str) -> Result<Vec<String>> {
    let mut r = NsReader::from_str(xml);
    let mut ids = Vec::new();
    loop {
        match r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
        {
            (ResolveResult::Bound(ns), Event::Start(e))
            | (ResolveResult::Bound(ns), Event::Empty(e))
                if ns.as_ref() == PKG_REL && e.local_name().as_ref() == "Relationship" =>
            {
                if let Some(id) = attribute(&e, "Id") {
                    ids.push(id)
                }
            }
            (_, Event::Eof) => break,
            _ => (),
        }
    }
    Ok(ids)
}
fn has_default_extension(xml: &str, extension: &str) -> Result<bool> {
    let mut r = NsReader::from_str(xml);
    loop {
        match r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
        {
            (ResolveResult::Bound(ns), Event::Start(e))
            | (ResolveResult::Bound(ns), Event::Empty(e))
                if ns.as_ref() == CONTENT_TYPES
                    && e.local_name().as_ref() == "Default"
                    && attribute(&e, "Extension")
                        .is_some_and(|value| value.eq_ignore_ascii_case(extension)) =>
            {
                return Ok(true);
            }
            (_, Event::Eof) => return Ok(false),
            _ => (),
        }
    }
}
fn relationship_source(name: &str) -> Result<String> {
    if name == "_rels/.rels" {
        return Ok(String::new());
    }
    let Some((dir, tail)) = name.rsplit_once("/_rels/") else {
        return Err(AppError::InvalidDocx(format!(
            "invalid relationship part name {name}"
        )));
    };
    let Some(file) = tail.strip_suffix(".rels") else {
        return Err(AppError::InvalidDocx(format!(
            "invalid relationship part name {name}"
        )));
    };
    if file.is_empty() {
        return Err(AppError::InvalidDocx(format!(
            "invalid relationship part name {name}"
        )));
    }
    Ok(format!("{dir}/{file}"))
}
fn require_docx_path(path: &str) -> Result<()> {
    if path.to_ascii_lowercase().ends_with(".docx") {
        Ok(())
    } else {
        Err(AppError::InvalidParams(
            "only .docx files are supported".into(),
        ))
    }
}
fn resolve_part(source: &str, target: &str) -> Result<String> {
    if target.starts_with('/') || target.contains('\\') {
        return Err(AppError::InvalidDocx(
            "absolute relationship target is forbidden".into(),
        ));
    }
    let mut parts: Vec<&str> = source.split('/').collect();
    parts.pop();
    for c in target.split('/') {
        match c {
            "" | "." => (),
            ".." => {
                if parts.pop().is_none() {
                    return Err(AppError::InvalidDocx(
                        "relationship escapes package root".into(),
                    ));
                }
            }
            x => parts.push(x),
        }
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_alternate_prefix_run_text_and_tab() {
        let x = r#"<v:document xmlns:v="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><v:body><v:p><v:pPr><v:pStyle v:val="Heading1"/></v:pPr><v:r><v:t>one</v:t></v:r><v:r><v:t> two</v:t></v:r><v:r><v:tab/></v:r><v:r><v:t>end</v:t></v:r></v:p></v:body></v:document>"#;
        let i = scan_document(x).unwrap();
        assert_eq!(i.paragraphs[0].text, "one two\tend");
        assert_eq!(i.paragraphs[0].style.as_deref(), Some("Heading1"));
    }
    #[test]
    fn field_blocks_only_affected_paragraph() {
        let x = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>"#;
        assert!(scan_document(x).unwrap().paragraphs[0].blocked);
    }
    #[test]
    fn relationship_cannot_escape_package() {
        assert!(resolve_part("word/document.xml", "../../evil.xml").is_err());
    }
}
