use crate::{
    AppError, Result, Workspace,
    document::{Document, Paragraph},
    edit,
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use opentool_rust::{Tool, ToolError};
use rand::RngCore;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct WordTool {
    inner: Arc<Inner>,
}
struct Inner {
    workspace: Arc<Workspace>,
    docs: Mutex<HashMap<String, Arc<Mutex<Document>>>>,
    tasks: Arc<tokio::sync::Semaphore>,
}

impl WordTool {
    pub fn new(workspace: Workspace) -> Self {
        Self {
            inner: Arc::new(Inner {
                workspace: Arc::new(workspace),
                docs: Mutex::new(HashMap::new()),
                tasks: Arc::new(tokio::sync::Semaphore::new(8)),
            }),
        }
    }
    pub fn execute(&self, method: &str, params: Value) -> Result<Value> {
        self.inner.call(method, params)
    }
    pub(crate) fn description(&self) -> Value {
        tool_description()
    }
}

#[async_trait]
impl Tool for WordTool {
    async fn call(&self, method: &str, params: Value) -> std::result::Result<Value, ToolError> {
        let permit = self
            .inner
            .tasks
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ToolError::execution("worker pool is shutting down"))?;
        let this = self.clone();
        let method = method.to_owned();
        tokio::task::spawn_blocking(move || this.execute(&method, params))
            .await
            .map_err(|e| {
                ToolError::execution(format!("WORDERR|-32603|INTERNAL|worker failed: {e}"))
            })?
            .map_err(|e| ToolError::execution(format!("WORDERR|{}|{}|{}", e.code(), e.name(), e)))
            .inspect(|_| drop(permit))
    }
    fn load(&self) -> std::result::Result<Value, ToolError> {
        Ok(self.description())
    }
}

impl Inner {
    fn call(&self, method: &str, p: Value) -> Result<Value> {
        match method {
            "word_create" => self.create(&p),
            "word_open" => self.open(&p),
            "word_close" => self.close(&p),
            "word_info" => self.info(&p),
            "word_read" => self.read(&p),
            "word_search" => self.search(&p),
            "word_replace" => self.replace(&p),
            "word_paragraph" => self.paragraph(&p),
            "word_heading" => self.heading(&p),
            "word_table" => self.table(&p),
            "word_image" => self.image(&p),
            "word_style" => self.style(&p),
            "word_page" => self.page(&p),
            "word_properties" => self.properties(&p),
            "word_save" => self.save(&p),
            "word_validate" => self.validate(&p),
            _ => Err(AppError::NotFound(format!(
                "unknown OpenTool function {method}"
            ))),
        }
    }
    fn session(&self, id: &str) -> Result<Arc<Mutex<Document>>> {
        self.docs
            .lock()
            .map_err(|_| AppError::Internal("session lock poisoned".into()))?
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("unknown document_id {id}")))
    }
    fn insert(&self, doc: Document) -> Result<String> {
        let mut docs = self
            .docs
            .lock()
            .map_err(|_| AppError::Internal("session lock poisoned".into()))?;
        if docs.len() >= 16 {
            return Err(AppError::ResourceLimit(
                "at most 16 open document sessions are allowed".into(),
            ));
        }
        let current: usize = docs
            .values()
            .filter_map(|d| d.lock().ok().map(|x| x.memory_size()))
            .sum();
        if current.saturating_add(doc.memory_size()) > 512 * 1024 * 1024 {
            return Err(AppError::ResourceLimit(
                "open document working copies are limited to 512 MiB total".into(),
            ));
        }
        let id = doc.id.clone();
        docs.insert(id.clone(), Arc::new(Mutex::new(doc)));
        Ok(id)
    }
    fn new_id() -> String {
        let mut b = [0u8; 16];
        rand::rng().fill_bytes(&mut b);
        format!(
            "doc_{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        )
    }
    fn create(&self, p: &Value) -> Result<Value> {
        let path = string(p, "path")?;
        self.workspace.validate_relative(path)?;
        let overwrite = boolean(p, "overwrite", false)?;
        if !overwrite && self.workspace.exists(path)? {
            return Err(AppError::PathDenied("target already exists".into()));
        }
        let doc = Document::create(
            Self::new_id(),
            path,
            opt_str(p, "title")?,
            opt_str(p, "author")?,
            overwrite,
        )?;
        let id = self.insert(doc)?;
        Ok(json!({"document_id":id,"path":path,"revision":0,"dirty":true,"saved":false}))
    }
    fn open(&self, p: &Value) -> Result<Value> {
        let path = string(p, "path")?;
        let mode = p.get("mode").and_then(Value::as_str).unwrap_or("edit");
        if !["edit", "read_only"].contains(&mode) {
            return Err(AppError::InvalidParams(
                "mode must be edit or read_only".into(),
            ));
        }
        let doc = Document::open(Self::new_id(), path, &self.workspace, mode == "read_only")?;
        let issues = doc.validate_basic()?;
        let info = doc.metadata()?;
        let id = self.insert(doc)?;
        Ok(
            json!({"document_id":id,"path":path,"revision":0,"read_only":mode=="read_only","info":info,"diagnostics":issues}),
        )
    }
    fn close(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let discard = boolean(p, "discard", false)?;
        let mut docs = self
            .docs
            .lock()
            .map_err(|_| AppError::Internal("session lock poisoned".into()))?;
        let doc = docs
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("unknown document_id {id}")))?;
        let guard = doc
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        if guard.dirty && !discard {
            return Err(AppError::Unsupported(
                "document has unsaved changes; save it or pass discard:true".into(),
            ));
        }
        drop(guard);
        docs.remove(id);
        Ok(json!({"closed":true,"discarded":discard}))
    }
    fn info(&self, p: &Value) -> Result<Value> {
        let doc = if let Some(id) = p.get("document_id").and_then(Value::as_str) {
            self.session(id)?
        } else {
            let path = string(p, "path")?;
            let d = Document::open(Self::new_id(), path, &self.workspace, true)?;
            let issues = d.validate_basic()?;
            let mut info = d.metadata()?;
            info["diagnostics"] = json!(issues);
            info["document_id"] = json!(d.id);
            return Ok(info);
        };
        let d = doc
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        d.metadata()
    }
    fn read(&self, p: &Value) -> Result<Value> {
        let doc = self.get_or_open(p)?;
        let d = doc
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        let selector = p
            .get("selector")
            .and_then(Value::as_str)
            .unwrap_or("document");
        let format = p.get("format").and_then(Value::as_str).unwrap_or("json");
        if !["json", "markdown"].contains(&format) {
            return Err(AppError::InvalidParams(
                "format must be json or markdown".into(),
            ));
        }
        let idx = d.index()?;
        let mut blocks: Vec<(usize, Value)> = Vec::new();
        let max = number(p, "max_bytes", 250_000)?.clamp(1024, 1_000_000) as usize;
        match selector {
            "document" | "paragraphs" => {
                for para in &idx.paragraphs {
                    if selector == "document" && para.table_cell.is_some() {
                        continue;
                    }
                    blocks.push((para.start, self.paragraph_value(&d, para)?));
                }
                if selector == "document" {
                    for t in &idx.tables {
                        blocks.push((t.start,json!({"kind":"table","index":t.index,"rows":t.rows,"locator":d.locator("word/document.xml","table",t.index,d.revision)?})));
                    }
                }
            }
            "paragraph" => {
                let loc = p
                    .get("locator")
                    .ok_or_else(|| AppError::InvalidParams("locator is required".into()))?;
                let i = d.check_locator(
                    loc,
                    number(p, "expected_revision", d.revision)?,
                    "paragraph",
                )?;
                blocks.push((
                    idx.paragraphs[i].start,
                    self.paragraph_value(&d, &idx.paragraphs[i])?,
                ));
            }
            "heading" => {
                let title = string(p, "title")?;
                let mut found = false;
                for para in &idx.paragraphs {
                    if let Some(end) = heading_level(para)
                        && para.text == title
                    {
                        found = true;
                        blocks.push((para.start, self.paragraph_value(&d, para)?));
                        for next in idx.paragraphs.iter().skip(para.index + 1) {
                            if heading_level(next).is_some_and(|l| l <= end) {
                                break;
                            }
                            blocks.push((next.start, self.paragraph_value(&d, next)?));
                        }
                    }
                }
                if !found {
                    return Err(AppError::NotFound(format!("heading {title:?} not found")));
                }
            }
            "table" => {
                let table_id = number(p, "table_index", 0)? as usize;
                let t = idx
                    .tables
                    .get(table_id)
                    .ok_or_else(|| AppError::NotFound("table index not found".into()))?;
                blocks.push((t.start,json!({"kind":"table","index":t.index,"rows":t.rows,"locator":d.locator("word/document.xml","table",t.index,d.revision)?})));
            }
            _ => {
                return Err(AppError::InvalidParams(
                    "selector must be document, paragraphs, paragraph, heading, or table".into(),
                ));
            }
        }
        blocks = split_long_paragraphs(blocks, max)?;
        blocks.sort_by_key(|x| x.0);
        let limit = number(p, "limit", 100)?.clamp(1, 500) as usize;
        let offset =
            cursor_offset(p, &d.id, d.revision)?.unwrap_or(number(p, "offset", 0)? as usize);
        if offset > blocks.len() {
            return Err(AppError::InvalidParams(
                "offset exceeds result count".into(),
            ));
        }
        let mut out = Vec::new();
        let mut bytes = 0usize;
        for (_, block) in blocks.iter().skip(offset).take(limit) {
            let size = serde_json::to_vec(block)
                .map_err(|e| AppError::Internal(e.to_string()))?
                .len();
            if !out.is_empty() && bytes + size > max {
                break;
            }
            bytes += size;
            out.push(block.clone());
        }
        let next = if offset + out.len() < blocks.len() {
            Some(cursor(&d.id, d.revision, offset + out.len()))
        } else {
            None
        };
        if format == "markdown" {
            let md = out
                .iter()
                .map(render_block)
                .collect::<Vec<_>>()
                .join("\n\n");
            Ok(
                json!({"document_id":d.id,"revision":d.revision,"format":"markdown","content":md,"offset":offset,"returned":out.len(),"next_cursor":next,"diagnostics":[]}),
            )
        } else {
            Ok(
                json!({"document_id":d.id,"revision":d.revision,"format":"json","items":out,"offset":offset,"returned":out.len(),"total":blocks.len(),"next_cursor":next,"diagnostics":[]}),
            )
        }
    }
    fn paragraph_value(&self, d: &Document, p: &Paragraph) -> Result<Value> {
        Ok(
            json!({"kind":if heading_level(p).is_some(){"heading"}else{"paragraph"},"text":p.text,"style":p.style,"heading_level":heading_level(p),"index":p.index,"table_cell":p.table_cell,"editable":!p.blocked,"locator":d.locator("word/document.xml","paragraph",p.index,d.revision)?}),
        )
    }
    fn get_or_open(&self, p: &Value) -> Result<Arc<Mutex<Document>>> {
        if let Some(id) = p.get("document_id").and_then(Value::as_str) {
            self.session(id)
        } else {
            let path = string(p, "path")?;
            let doc = Document::open(Self::new_id(), path, &self.workspace, true)?;
            Ok(Arc::new(Mutex::new(doc)))
        }
    }
    fn search(&self, p: &Value) -> Result<Value> {
        let doc = self.get_or_open(p)?;
        let d = doc
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        let query = string(p, "query")?;
        let context = number(p, "context_chars", 40)?.clamp(0, 200) as usize;
        let idx = d.index()?;
        let mut hits = Vec::new();
        for para in &idx.paragraphs {
            let mut segments = Vec::<(usize, String)>::new();
            let mut segment = String::new();
            let mut global = 0usize;
            for chunk in &para.chunks {
                match chunk {
                    crate::document::Chunk::Text(i) => {
                        if let Some(node) = para.nodes.get(*i) {
                            segment.push_str(&node.text);
                            global += node.text.len();
                        }
                    }
                    crate::document::Chunk::Barrier(value) => {
                        if !segment.is_empty() {
                            segments.push((global - segment.len(), std::mem::take(&mut segment)));
                        }
                        global += value.len();
                    }
                }
            }
            if !segment.is_empty() {
                segments.push((global - segment.len(), segment));
            }
            for (offset, text) in segments {
                let mut from = 0usize;
                while from <= text.len() {
                    let Some(pos) = text[from..].find(query) else {
                        break;
                    };
                    let start = from + pos;
                    let end = start + query.len();
                    let full_start = offset + start;
                    let full_end = offset + end;
                    let scalar_offset = para.text[..full_start].chars().count();
                    let before = para.text[..full_start]
                        .chars()
                        .rev()
                        .take(context)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect::<String>();
                    let after = para.text[full_end..]
                        .chars()
                        .take(context)
                        .collect::<String>();
                    let length = query.chars().count();
                    hits.push(json!({"match_text":query,"paragraph_index":para.index,"offset":scalar_offset,"end_offset":scalar_offset+length,"length":length,"context":format!("{before}{query}{after}"),"editable":!para.blocked,"locator":d.locator("word/document.xml","paragraph",para.index,d.revision)?}));
                    if hits.len() >= 1000 {
                        break;
                    }
                    from = end;
                }
                if hits.len() >= 1000 {
                    break;
                }
            }
            if hits.len() >= 1000 {
                break;
            }
        }
        Ok(
            json!({"document_id":d.id,"revision":d.revision,"query":query,"matches":hits,"count":hits.len(),"truncated":hits.len()==1000}),
        )
    }
    fn replace(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let session = self.session(id)?;
        let mut d = session
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        let expected = number(p, "expected_revision", u64::MAX)?;
        if expected != d.revision {
            return Err(AppError::RevisionConflict {
                expected,
                current: d.revision,
            });
        }
        ensure_editable(&d)?;
        let rules = p
            .get("replacements")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| vec![json!({"find":p.get("find"),"replace":p.get("replace")})]);
        if rules.is_empty() || rules.len() > 100 {
            return Err(AppError::InvalidParams(
                "replacements must contain 1..100 rules".into(),
            ));
        }
        let loc = p.get("locator");
        let mode = p.get("mode").and_then(Value::as_str).unwrap_or("all");
        if !["first", "all"].contains(&mode) {
            return Err(AppError::InvalidParams("mode must be first or all".into()));
        }
        let all = mode == "all";
        let scope = p
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or(if loc.is_some() {
                "paragraph"
            } else {
                "document"
            });
        if !["paragraph", "document"].contains(&scope) {
            return Err(AppError::InvalidParams(
                "scope must be paragraph or document".into(),
            ));
        }
        let match_offset = p
            .get("match_offset")
            .map(|value| {
                value.as_u64().ok_or_else(|| {
                    AppError::InvalidParams("match_offset must be a non-negative integer".into())
                })
            })
            .transpose()?
            .map(|value| value as usize);
        if match_offset.is_some() && (scope != "paragraph" || loc.is_none() || rules.len() != 1) {
            return Err(AppError::InvalidParams(
                "match_offset requires paragraph scope, a locator, and exactly one replacement rule".into(),
            ));
        }
        let mut xml = d.part_text("word/document.xml")?;
        let mut total = 0usize;
        let mut per_rule = Vec::new();
        for rule in rules {
            let find = string(&rule, "find")?;
            let replacement = string_allow_empty(&rule, "replace")?;
            if find.is_empty() {
                return Err(AppError::InvalidParams("find must not be empty".into()));
            }
            let idx = crate::document::scan_document_public(&xml)?;
            let selected: Vec<usize> = if scope == "paragraph" {
                vec![d.check_locator(
                    loc.ok_or_else(|| {
                        AppError::InvalidParams("locator is required for paragraph scope".into())
                    })?,
                    expected,
                    "paragraph",
                )?]
            } else {
                (0..idx.paragraphs.len()).collect()
            };
            let mut count = 0;
            for i in selected {
                let current = crate::document::scan_document_public(&xml)?;
                let Some(para) = current.paragraphs.get(i) else {
                    continue;
                };
                let (changed, n) = if let Some(offset) = match_offset {
                    edit::replace_text_at_offset(&xml, para, find, replacement, offset)?
                } else {
                    edit::replace_text(&xml, para, find, replacement, all)?
                };
                if n > 0 {
                    xml = changed;
                    count += n;
                    if !all {
                        break;
                    }
                }
            }
            if let Some(expected_count) = rule.get("expected_count").and_then(Value::as_u64)
                && count as u64 != expected_count
            {
                return Err(AppError::InvalidParams(format!(
                    "expected {expected_count} replacements, found {count}"
                )));
            }
            per_rule.push(json!({"find":find,"replacement_count":count}));
            total += count;
        }
        if total > 0 {
            d.set_part_text("word/document.xml", xml);
            d.revision += 1;
        }
        Ok(
            json!({"document_id":d.id,"revision":d.revision,"replacements":total,"rules":per_rule,"changed":total>0}),
        )
    }
    fn paragraph(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let session = self.session(id)?;
        let mut d = session
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        check_revision(&d, p)?;
        ensure_editable(&d)?;
        let action = string(p, "action")?;
        let mut xml = d.part_text("word/document.xml")?;
        let idx = d.index()?;
        match action {
            "insert" | "append" => {
                let before = if action == "insert" {
                    let loc = p
                        .get("locator")
                        .ok_or_else(|| AppError::InvalidParams("locator is required".into()))?;
                    Some(d.check_locator(loc, d.revision, "paragraph")?)
                } else {
                    None
                };
                let text = string(p, "text")?;
                xml = edit::insert_paragraph(&xml, &idx, before, text, None)?;
            }
            "update" => {
                let loc = p
                    .get("locator")
                    .ok_or_else(|| AppError::InvalidParams("locator is required".into()))?;
                let i = d.check_locator(loc, d.revision, "paragraph")?;
                let text = string(p, "text")?;
                let para = idx
                    .paragraphs
                    .get(i)
                    .ok_or_else(|| AppError::StaleLocator("paragraph missing".into()))?;
                if para.blocked
                    || para
                        .chunks
                        .iter()
                        .any(|c| matches!(c, crate::document::Chunk::Barrier(_)))
                {
                    return Err(AppError::Unsupported(
                        "cannot replace paragraph containing fields or tabs/breaks".into(),
                    ));
                }
                if para.text.is_empty() {
                    xml = edit::insert_text_into_empty_paragraph(
                        &xml,
                        para,
                        text,
                        &idx.width_prefix,
                    )?;
                } else {
                    let (next, n) = edit::replace_text(&xml, para, &para.text, text, false)?;
                    if n == 0 {
                        return Err(AppError::Internal(
                            "paragraph text did not map to runs".into(),
                        ));
                    }
                    xml = next;
                }
                if let Some(level) = p.get("level") {
                    let updated_index = crate::document::scan_document_public(&xml)?;
                    xml = edit::style_paragraph(
                        &xml,
                        &updated_index,
                        i,
                        &json!({"heading_level":level}),
                    )?;
                }
            }
            "delete" => {
                let loc = p
                    .get("locator")
                    .ok_or_else(|| AppError::InvalidParams("locator is required".into()))?;
                let i = d.check_locator(loc, d.revision, "paragraph")?;
                xml = edit::delete_paragraph(&xml, &idx, i)?;
            }
            "move" => {
                let loc = p
                    .get("locator")
                    .ok_or_else(|| AppError::InvalidParams("locator is required".into()))?;
                let dst = p
                    .get("target")
                    .ok_or_else(|| AppError::InvalidParams("target is required".into()))?;
                let a = d.check_locator(loc, d.revision, "paragraph")?;
                let b = d.check_locator(dst, d.revision, "paragraph")?;
                let after = boolean(p, "after", false)?;
                xml = edit::move_paragraph(&xml, &idx, a, b, after)?;
            }
            _ => {
                return Err(AppError::InvalidParams(
                    "action must be insert, append, update, delete, or move".into(),
                ));
            }
        }
        d.set_part_text("word/document.xml", xml);
        d.revision += 1;
        let updated = d.index()?;
        Ok(
            json!({"document_id":d.id,"revision":d.revision,"paragraph_count":updated.paragraphs.len(),"changed":true}),
        )
    }
    fn heading(&self, p: &Value) -> Result<Value> {
        let action = string(p, "action")?;
        if action == "insert" {
            let level = number(p, "level", 0)?;
            if !(1..=9).contains(&level) {
                return Err(AppError::InvalidParams("heading level must be 1..9".into()));
            }
            let id = string(p, "document_id")?;
            let s = self.session(id)?;
            let mut d = s
                .lock()
                .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
            check_revision(&d, p)?;
            ensure_editable(&d)?;
            let idx = d.index()?;
            let before = if let Some(loc) = p.get("locator") {
                Some(d.check_locator(loc, d.revision, "paragraph")?)
            } else {
                None
            };
            let xml = edit::insert_paragraph(
                &d.part_text("word/document.xml")?,
                &idx,
                before,
                string(p, "text")?,
                Some(&format!("Heading{level}")),
            )?;
            d.set_part_text("word/document.xml", xml);
            d.revision += 1;
            return Ok(json!({"document_id":d.id,"revision":d.revision,"changed":true}));
        }
        if action == "update" {
            let level = number(p, "level", 0)?;
            if !(1..=9).contains(&level) {
                return Err(AppError::InvalidParams("heading level must be 1..9".into()));
            }
        }
        self.paragraph(p)
    }
    fn style(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let s = self.session(id)?;
        let mut d = s
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        check_revision(&d, p)?;
        ensure_editable(&d)?;
        if p.get("action").and_then(Value::as_str).unwrap_or("set") != "set" {
            return Err(AppError::InvalidParams(
                "word_style action must be set".into(),
            ));
        }
        let allowed = [
            "font",
            "font_size_pt",
            "bold",
            "italic",
            "color",
            "alignment",
            "line_spacing",
            "paragraph_before_pt",
            "paragraph_after_pt",
        ];
        for key in p.as_object().into_iter().flat_map(|map| map.keys()) {
            if !["document_id", "expected_revision", "action", "locator"].contains(&key.as_str())
                && !allowed.contains(&key.as_str())
            {
                return Err(AppError::InvalidParams(format!(
                    "unknown style property {key}"
                )));
            }
        }
        let locator = p
            .get("locator")
            .ok_or_else(|| AppError::InvalidParams("paragraph locator is required".into()))?;
        let paragraph_i = d.check_locator(locator, d.revision, "paragraph")?;
        let patch = Value::Object(p.as_object().cloned().unwrap_or_default());
        let xml = edit::style_paragraph(
            &d.part_text("word/document.xml")?,
            &d.index()?,
            paragraph_i,
            &patch,
        )?;
        d.set_part_text("word/document.xml", xml);
        d.revision += 1;
        Ok(json!({"document_id":d.id,"revision":d.revision,"changed":true}))
    }
    fn page(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let s = self.session(id)?;
        let mut d = s
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        check_revision(&d, p)?;
        ensure_editable(&d)?;
        let allowed = [
            "width_mm",
            "height_mm",
            "margin_top_mm",
            "margin_right_mm",
            "margin_bottom_mm",
            "margin_left_mm",
            "orientation",
        ];
        for key in p.as_object().into_iter().flat_map(|map| map.keys()) {
            if ![
                "document_id",
                "expected_revision",
                "locator",
                "section_index",
            ]
            .contains(&key.as_str())
                && !allowed.contains(&key.as_str())
            {
                return Err(AppError::InvalidParams(format!(
                    "unknown page property {key}"
                )));
            }
        }
        let idx = d.index()?;
        let section_i = if let Some(locator) = p.get("locator") {
            d.check_locator(locator, d.revision, "section")?
        } else {
            number(p, "section_index", u64::MAX)? as usize
        };
        let section = idx
            .sections
            .get(section_i)
            .ok_or_else(|| AppError::NotFound("section not found".into()))?;
        let start = section["start"]
            .as_u64()
            .ok_or_else(|| AppError::InvalidDocx("section start is missing".into()))?
            as usize;
        let end = section["end"]
            .as_u64()
            .ok_or_else(|| AppError::InvalidDocx("section end is missing".into()))?
            as usize;
        let patch = Value::Object(p.as_object().cloned().unwrap_or_default());
        let xml = edit::page_section(
            &d.part_text("word/document.xml")?,
            start,
            end,
            &idx.width_prefix,
            &patch,
        )?;
        d.set_part_text("word/document.xml", xml);
        d.revision += 1;
        let section_locator = d.locator("word/document.xml", "section", section_i, d.revision)?;
        Ok(
            json!({"document_id":d.id,"revision":d.revision,"changed":true,"section_locator":section_locator}),
        )
    }
    fn table(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let s = self.session(id)?;
        let mut d = s
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        let action = string(p, "action")?;
        let idx = d.index()?;
        if action == "read" {
            let t = number(p, "table_index", 0)? as usize;
            let table = idx
                .tables
                .get(t)
                .ok_or_else(|| AppError::NotFound("table index not found".into()))?;
            return Ok(
                json!({"document_id":d.id,"revision":d.revision,"table_index":t,"rows":table.rows,"locator":d.locator("word/document.xml","table",t,d.revision)?}),
            );
        }
        check_revision(&d, p)?;
        ensure_editable(&d)?;
        let mut xml = d.part_text("word/document.xml")?;
        let table_i = if action == "create" {
            None
        } else {
            let loc = p
                .get("locator")
                .ok_or_else(|| AppError::InvalidParams("table locator is required".into()))?;
            Some(d.check_locator(loc, d.revision, "table")?)
        };
        match action {
            "create" => {
                let rows = p.get("rows").and_then(Value::as_array).ok_or_else(|| {
                    AppError::InvalidParams("rows must be a non-empty array".into())
                })?;
                let markup = table_markup(rows, &idx.width_prefix)?;
                let at = xml
                    .rfind(&format!(
                        "<{}:sectPr",
                        if idx.width_prefix.is_empty() {
                            "w"
                        } else {
                            &idx.width_prefix
                        }
                    ))
                    .or_else(|| {
                        xml.rfind(&format!(
                            "</{}:body",
                            if idx.width_prefix.is_empty() {
                                "w"
                            } else {
                                &idx.width_prefix
                            }
                        ))
                    })
                    .ok_or_else(|| AppError::InvalidDocx("body end missing".into()))?;
                xml.insert_str(at, &markup);
            }
            "set_cell" => {
                let ti = table_i.unwrap();
                let row = number(p, "row", u64::MAX)? as usize;
                let col = number(p, "column", u64::MAX)? as usize;
                let table = idx
                    .tables
                    .get(ti)
                    .ok_or_else(|| AppError::NotFound("table missing".into()))?;
                if table.rows.get(row).and_then(|r| r.get(col)).is_none() {
                    return Err(AppError::InvalidParams(
                        "row or column is out of range".into(),
                    ));
                }
                let matches: Vec<_> = idx
                    .paragraphs
                    .iter()
                    .filter(|x| x.table_cell == Some((ti, row, col)))
                    .collect();
                if matches.len() != 1 {
                    return Err(AppError::Unsupported(
                        "set_cell requires one plain paragraph in the cell".into(),
                    ));
                }
                let para = matches[0];
                let text = string(p, "text")?;
                if para.blocked
                    || para
                        .chunks
                        .iter()
                        .any(|c| matches!(c, crate::document::Chunk::Barrier(_)))
                {
                    return Err(AppError::Unsupported(
                        "cell contains complex fields or breaks".into(),
                    ));
                }
                if para.text.is_empty() {
                    xml = edit::insert_text_into_empty_paragraph(
                        &xml,
                        para,
                        text,
                        &idx.width_prefix,
                    )?;
                } else {
                    xml = edit::replace_text(&xml, para, &para.text, text, false)?.0;
                }
            }
            "insert_row" | "delete_row" | "insert_column" | "delete_column" => {
                let ti = table_i.unwrap();
                let row = number(p, "row", u64::MAX)? as usize;
                let t = idx
                    .tables
                    .get(ti)
                    .ok_or_else(|| AppError::NotFound("table missing".into()))?;
                let raw = &xml[t.start..t.end];
                let prefix = if idx.width_prefix.is_empty() {
                    "w"
                } else {
                    &idx.width_prefix
                };
                let table_starts = raw.matches(&format!("<{prefix}:tbl>")).count()
                    + raw.matches(&format!("<{prefix}:tbl ")).count();
                if raw.contains("gridSpan")
                    || raw.contains("vMerge")
                    || raw.contains("gridBefore")
                    || raw.contains("gridAfter")
                    || table_starts > 1
                {
                    return Err(AppError::Unsupported(
                        "row/column edits require a simple non-merged table without nested tables"
                            .into(),
                    ));
                }
                let cols = t.rows.first().map(|r| r.len()).unwrap_or(0);
                if cols == 0 || t.rows.iter().any(|row| row.len() != cols) {
                    return Err(AppError::Unsupported("table has no regular grid".into()));
                }
                if action == "insert_row" {
                    if row > t.rows.len() {
                        return Err(AppError::InvalidParams("row index out of range".into()));
                    }
                    let mark = plain_row(&idx.width_prefix, cols);
                    let at = if row < t.row_spans.len() {
                        t.row_spans[row].0
                    } else {
                        t.end - format!("</{prefix}:tbl>").len()
                    };
                    xml.insert_str(at, &mark);
                } else if action == "delete_row" {
                    if t.rows.len() <= 1 {
                        return Err(AppError::Unsupported(
                            "cannot delete the only table row".into(),
                        ));
                    }
                    let span = *t
                        .row_spans
                        .get(row)
                        .ok_or_else(|| AppError::InvalidParams("row index out of range".into()))?;
                    xml.replace_range(span.0..span.1, "");
                } else {
                    let column = number(p, "column", u64::MAX)? as usize;
                    let insert = action == "insert_column";
                    if insert && column > cols || !insert && column >= cols {
                        return Err(AppError::InvalidParams("column index out of range".into()));
                    }
                    if !insert && cols <= 1 {
                        return Err(AppError::Unsupported(
                            "cannot delete the only table column".into(),
                        ));
                    }
                    let grid_spans = empty_element_spans(raw, &format!("{prefix}:gridCol"));
                    if grid_spans.len() != cols {
                        return Err(AppError::Unsupported(
                            "table grid does not match its rows".into(),
                        ));
                    }
                    let mut patches = Vec::<(usize, usize, String)>::new();
                    for (row_index, spans) in t.cell_spans.iter().enumerate() {
                        let cell = *spans
                            .get(column.min(spans.len().saturating_sub(1)))
                            .ok_or_else(|| {
                                AppError::Unsupported("table row has no cell grid".into())
                            })?;
                        if insert {
                            let at = if column < spans.len() {
                                cell.0
                            } else {
                                t.row_spans[row_index].1 - format!("</{prefix}:tr>").len()
                            };
                            patches.push((
                                at,
                                at,
                                format!("<{prefix}:tc><{prefix}:p/></{prefix}:tc>"),
                            ));
                        } else {
                            patches.push((cell.0, cell.1, String::new()));
                        }
                    }
                    let grid_close = raw
                        .rfind(&format!("</{prefix}:tblGrid>"))
                        .ok_or_else(|| AppError::Unsupported("table grid is missing".into()))?;
                    let grid = grid_spans[column.min(grid_spans.len() - 1)];
                    if insert {
                        let at = if column < grid_spans.len() {
                            t.start + grid_spans[column].0
                        } else {
                            t.start + grid_close
                        };
                        let markup = raw
                            .get(grid.0..grid.1)
                            .unwrap_or(&format!("<{prefix}:gridCol {prefix}:w=\"2400\"/>"))
                            .to_string();
                        patches.push((at, at, markup));
                    } else {
                        patches.push((t.start + grid.0, t.start + grid.1, String::new()));
                    }
                    patches.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
                    for (start, end, replacement) in patches {
                        xml.replace_range(start..end, &replacement);
                    }
                }
            }
            _ => {
                return Err(AppError::InvalidParams(
                    "supported table actions: create, read, set_cell, insert_row, delete_row, insert_column, delete_column"
                        .into(),
                ));
            }
        }
        d.set_part_text("word/document.xml", xml);
        d.revision += 1;
        Ok(json!({"document_id":d.id,"revision":d.revision,"changed":true,"diagnostics":[]}))
    }
    fn image(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let s = self.session(id)?;
        let action = string(p, "action")?;
        if action == "inspect" {
            let d = s
                .lock()
                .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
            let idx = d.index()?;
            let mut images = Vec::new();
            for image in &idx.images {
                images.push(json!({"index":image.index,"relationship_id":image.relationship_id,"name":image.name,"description":image.description,"locator":d.locator("word/document.xml","image",image.index,d.revision)?}));
            }
            return Ok(
                json!({"document_id":d.id,"revision":d.revision,"drawing_instances":idx.images.len(),"media_parts":d.parts.keys().filter(|k|k.starts_with("word/media/")).count(),"images":images,"unreferenced_media_retained":true}),
            );
        }
        let mut d = s
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        check_revision(&d, p)?;
        ensure_editable(&d)?;
        let mut candidate = d.clone();
        let mut xml = candidate.part_text("word/document.xml")?;
        if action == "delete" {
            let locator = p
                .get("locator")
                .ok_or_else(|| AppError::InvalidParams("image locator is required".into()))?;
            let image_i = candidate.check_locator(locator, candidate.revision, "image")?;
            let idx = candidate.index()?;
            let image = idx
                .images
                .get(image_i)
                .ok_or_else(|| AppError::StaleLocator("image no longer exists".into()))?;
            xml.replace_range(image.start..image.end, "");
            candidate.set_part_text("word/document.xml", xml);
            candidate.revision += 1;
            candidate.validate_basic()?;
            *d = candidate;
            return Ok(
                json!({"document_id":d.id,"revision":d.revision,"changed":true,"deleted_image_index":image_i,"orphan_media_retained":true}),
            );
        }
        if action != "insert" {
            return Err(AppError::InvalidParams(
                "action must be inspect, insert, or delete".into(),
            ));
        }
        let expected = number(p, "expected_revision", u64::MAX)?;
        let image_path = string(p, "image_path")?;
        let (bytes, _) = self.workspace.read(image_path)?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(AppError::ResourceLimit("image input exceeds 16 MiB".into()));
        }
        let (extension, mime, pixel_width, pixel_height) = image_dimensions(&bytes)?;
        let width = optional_number(p, "width_mm")?;
        let height = optional_number(p, "height_mm")?;
        let (width_mm, height_mm) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * pixel_height as f64 / pixel_width as f64),
            (None, Some(h)) => (h * pixel_width as f64 / pixel_height as f64, h),
            (None, None) => (50.0, 50.0 * pixel_height as f64 / pixel_width as f64),
        };
        if !width_mm.is_finite()
            || !height_mm.is_finite()
            || !(1.0..=500.0).contains(&width_mm)
            || !(1.0..=500.0).contains(&height_mm)
        {
            return Err(AppError::InvalidParams(
                "image dimensions must be between 1 and 500 mm".into(),
            ));
        }
        let alt = opt_str(p, "alt_text")?.unwrap_or("Inserted image");
        let mut idx = candidate.index()?;
        let paragraph_i = if let Some(locator) = p.get("locator") {
            candidate.check_locator(locator, expected, "paragraph")?
        } else {
            xml = edit::insert_paragraph(&xml, &idx, None, "", None)?;
            idx = crate::document::scan_document_public(&xml)?;
            idx.paragraphs.len().checked_sub(1).ok_or_else(|| {
                AppError::InvalidDocx("document body has no place for an image".into())
            })?
        };
        let paragraph = idx
            .paragraphs
            .get(paragraph_i)
            .ok_or_else(|| AppError::StaleLocator("image anchor paragraph is missing".into()))?;
        if paragraph.blocked {
            return Err(AppError::Unsupported("cannot insert an image into a paragraph containing fields, revisions, or content controls".into()));
        }
        let drawing_id = next_docpr_id(&xml)?;
        let (relationship_id, target) = candidate.add_image_part(&bytes, extension, mime)?;
        let cx = (width_mm * 36_000.0).round() as u64;
        let cy = (height_mm * 36_000.0).round() as u64;
        let safe_alt = escape_attribute(alt);
        let safe_name = escape_attribute(target.rsplit('/').next().unwrap_or("image"));
        let drawing = format!(
            "<wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{drawing_id}\" name=\"{safe_name}\" descr=\"{safe_alt}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{drawing_id}\" name=\"{safe_name}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{relationship_id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline>"
        );
        xml = edit::insert_drawing(&xml, &idx, paragraph_i, &drawing)?;
        candidate.set_part_text("word/document.xml", xml);
        candidate.revision += 1;
        candidate.validate_basic()?;
        *d = candidate;
        Ok(
            json!({"document_id":d.id,"revision":d.revision,"changed":true,"relationship_id":relationship_id,"media_target":target,"pixel_width":pixel_width,"pixel_height":pixel_height,"width_mm":width_mm,"height_mm":height_mm}),
        )
    }
    fn properties(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let s = self.session(id)?;
        let mut d = s
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        let action = p.get("action").and_then(Value::as_str).unwrap_or("read");
        if action == "read" {
            let core = d
                .parts
                .get("docProps/core.xml")
                .map(|b| String::from_utf8_lossy(b).to_string())
                .unwrap_or_default();
            return Ok(
                json!({"document_id":d.id,"revision":d.revision,"title":crate::document::local_text_public(&core,"title"),"author":crate::document::local_text_public(&core,"creator"),"subject":crate::document::local_text_public(&core,"subject"),"keywords":crate::document::local_text_public(&core,"keywords"),"description":crate::document::local_text_public(&core,"description")}),
            );
        }
        if action != "update" {
            return Err(AppError::InvalidParams(
                "action must be read or update".into(),
            ));
        }
        check_revision(&d, p)?;
        ensure_editable(&d)?;
        d.set_properties(
            opt_str(p, "title")?,
            opt_str(p, "author")?,
            opt_str(p, "subject")?,
            opt_str(p, "keywords")?,
            opt_str(p, "description")?,
        )?;
        d.revision += 1;
        Ok(json!({"document_id":d.id,"revision":d.revision,"changed":true}))
    }
    fn save(&self, p: &Value) -> Result<Value> {
        let id = string(p, "document_id")?;
        let s = self.session(id)?;
        let mut d = s
            .lock()
            .map_err(|_| AppError::Internal("document lock poisoned".into()))?;
        let target = opt_str(p, "path")?;
        let overwrite = if p.get("overwrite").is_some() {
            Some(boolean(p, "overwrite", false)?)
        } else {
            None
        };
        d.save(
            &self.workspace,
            target,
            overwrite,
            boolean(p, "backup", false)?,
        )
    }
    fn validate(&self, p: &Value) -> Result<Value> {
        let d = if let Some(id) = p.get("document_id").and_then(Value::as_str) {
            self.session(id)?
                .lock()
                .map_err(|_| AppError::Internal("document lock poisoned".into()))?
                .validate_basic()?
        } else {
            let path = string(p, "path")?;
            let (bytes, _) = self.workspace.read(path)?;
            Document::from_bytes(Self::new_id(), path, bytes)?.validate_basic()?
        };
        Ok(
            json!({"valid":true,"checks":{"zip_crc":true,"required_parts":true,"xml_well_formed":true,"internal_relationships":true,"full_ecma376_xsd":false,"visual_rendering":false},"diagnostics":d,"not_checked":["full ECMA-376 XSD validation","Word rendering and pagination"]}),
        )
    }
}

pub fn tool_description() -> Value {
    fn prop(name: &str, kind: &str, desc: &str, required: bool) -> Value {
        let schema = match kind {
            "object" => json!({"type":kind,"description":desc,"properties":{},"required":[]}),
            "array" => {
                json!({"type":kind,"description":desc,"items":{"type":"object","description":"Array item"}})
            }
            _ => json!({"type":kind,"description":desc}),
        };
        json!({"name":name,"description":desc,"required":required,"schema":schema})
    }
    fn enum_prop(name: &str, desc: &str, required: bool, values: &[&str]) -> Value {
        json!({"name":name,"description":desc,"required":required,"schema":{"type":"string","description":desc,"enum":values}})
    }
    fn schema(kind: &str, props: Value, required: Vec<&str>) -> Value {
        json!({"type":kind,"properties":props,"required":required})
    }
    let common = || json!({"document_id":{"type":"string"},"expected_revision":{"type":"integer"}});
    let mut functions = Vec::new();
    let mut add = |name: &str, description: &str, props: Vec<Value>, returns: Value| {
        functions.push(json!({"name":name,"description":description,"parameters":props,"return":{"name":"result","description":"Operation result","schema":returns}}));
    };
    let obj = |fields: Value, required: Vec<&str>| schema("object", fields, required);
    add(
        "word_create",
        "Create a DOCX working copy in OPENTOOL_WORKSPACE.",
        vec![
            prop(
                "path",
                "string",
                "Relative workspace path ending in .docx",
                true,
            ),
            prop("title", "string", "Document title", false),
            prop("author", "string", "Document author", false),
            prop(
                "overwrite",
                "boolean",
                "Allow replacement when explicitly saving",
                false,
            ),
        ],
        obj(
            json!({"document_id":{"type":"string"},"revision":{"type":"integer"}}),
            vec!["document_id", "revision"],
        ),
    );
    add(
        "word_open",
        "Open a DOCX in a working session.",
        vec![
            prop("path", "string", "Relative workspace path", true),
            enum_prop("mode", "Open mode", false, &["edit", "read_only"]),
        ],
        obj(common(), vec!["document_id", "revision"]),
    );
    add(
        "word_close",
        "Close a session; dirty sessions require discard=true.",
        vec![
            prop("document_id", "string", "Session ID", true),
            prop(
                "discard",
                "boolean",
                "Discard unsaved working changes",
                false,
            ),
        ],
        obj(json!({"closed":{"type":"boolean"}}), vec!["closed"]),
    );
    add(
        "word_info",
        "Read core properties, counts, outline, and capabilities.",
        vec![
            prop("document_id", "string", "Session ID", false),
            prop(
                "path",
                "string",
                "Relative path, for one-shot read-only info",
                false,
            ),
        ],
        obj(
            json!({"paragraph_count":{"type":"integer"},"table_count":{"type":"integer"},"image_count":{"type":"integer"}}),
            vec!["paragraph_count", "table_count", "image_count"],
        ),
    );
    add(
        "word_read",
        "Read document blocks with JSON or Markdown output and pagination.",
        vec![
            prop("document_id", "string", "Session ID", false),
            prop("path", "string", "Relative path for a one-shot read", false),
            prop(
                "selector",
                "string",
                "document, paragraphs, paragraph, heading, or table",
                false,
            ),
            enum_prop("format", "Output format", false, &["json", "markdown"]),
            prop("limit", "integer", "Maximum blocks, at most 500", false),
            prop("offset", "integer", "Start block index", false),
            prop("max_bytes", "integer", "Output budget", false),
            prop("locator", "object", "Paragraph locator", false),
            prop("expected_revision", "integer", "Session revision", false),
            prop("title", "string", "Heading title", false),
            prop("table_index", "integer", "Table index", false),
        ],
        obj(
            json!({"items":{"type":"array","items":{"type":"object"}},"next_cursor":{"type":"string"}}),
            vec!["items"],
        ),
    );
    add(
        "word_search",
        "Search visible text without crossing paragraph or tab boundaries.",
        vec![
            prop("document_id", "string", "Session ID", false),
            prop("path", "string", "Relative workspace path", false),
            prop(
                "query",
                "string",
                "Literal case-sensitive search text",
                true,
            ),
            prop("context_chars", "integer", "Context characters", false),
        ],
        obj(
            json!({"matches":{"type":"array","items":{"type":"object"}}}),
            vec!["matches"],
        ),
    );
    add(
        "word_replace",
        "Replace text inside a paragraph or across the document. Batch changes commit together.",
        vec![
            prop("document_id", "string", "Session ID", true),
            prop("expected_revision", "integer", "Expected revision", true),
            prop(
                "locator",
                "object",
                "Paragraph locator for paragraph scope",
                false,
            ),
            enum_prop(
                "scope",
                "Replacement scope",
                false,
                &["paragraph", "document"],
            ),
            enum_prop("mode", "first or all matches", false, &["first", "all"]),
            prop("find", "string", "Text to replace", false),
            prop("replace", "string", "Replacement text", false),
            prop(
                "match_offset",
                "integer",
                "Zero-based Unicode character offset from word_search; targets one match in the paragraph",
                false,
            ),
            {
                let mut v = prop("replacements", "array", "Batch replacement rules", false);
                v["schema"]["items"] = json!({"type":"object","description":"Replacement rule","properties":{"find":{"type":"string"},"replace":{"type":"string"},"expected_count":{"type":"integer"}},"required":["find","replace"]});
                v
            },
        ],
        obj(
            json!({"replacements":{"type":"integer"},"revision":{"type":"integer"}}),
            vec!["replacements", "revision"],
        ),
    );
    for (name, desc) in [
        (
            "word_paragraph",
            "Insert, append, update, delete, or move a paragraph.",
        ),
        ("word_heading", "Insert, update, or delete a heading."),
        (
            "word_table",
            "Create/read a basic table, set a cell, or insert/delete a row.",
        ),
    ] {
        let actions: &[&str] = match name {
            "word_paragraph" => &["insert", "append", "update", "delete", "move"],
            "word_heading" => &["insert", "update", "delete"],
            _ => &[
                "create",
                "read",
                "set_cell",
                "insert_row",
                "delete_row",
                "insert_column",
                "delete_column",
            ],
        };
        add(
            name,
            desc,
            vec![
                prop("document_id", "string", "Session ID", true),
                prop(
                    "expected_revision",
                    "integer",
                    "Expected revision for changes",
                    name != "word_table",
                ),
                enum_prop("action", "Operation", true, actions),
                prop("locator", "object", "Structured locator", false),
                prop("target", "object", "Move target locator", false),
                prop("text", "string", "Text value", false),
                prop("level", "integer", "Heading level 1..9", false),
                prop("table_index", "integer", "Table index", false),
                prop("row", "integer", "Row index", false),
                prop("column", "integer", "Column index", false),
                {
                    let mut v = prop(
                        "rows",
                        "array",
                        "Rows of cell text, all rows must have equal width",
                        false,
                    );
                    v["schema"]["items"] = json!({"type":"array","items":{"type":"string"}});
                    v
                },
            ],
            obj(
                if name == "word_table" {
                    json!({"document_id":{"type":"string"},"revision":{"type":"integer"},"changed":{"type":"boolean"},"rows":{"type":"array","items":{"type":"array","items":{"type":"string"}}}})
                } else {
                    json!({"document_id":{"type":"string"},"revision":{"type":"integer"},"changed":{"type":"boolean"}})
                },
                vec!["document_id", "revision"],
            ),
        );
    }
    add(
        "word_image",
        "Inspect image references, insert PNG/JPEG images, or delete one drawing instance. Deletion retains package media and relationships.",
        vec![
            prop("document_id", "string", "Session ID", true),
            enum_prop(
                "action",
                "Image operation",
                true,
                &["inspect", "insert", "delete"],
            ),
            prop(
                "expected_revision",
                "integer",
                "Required for insert and delete",
                false,
            ),
            prop(
                "locator",
                "object",
                "Paragraph locator for insert or image locator for delete",
                false,
            ),
            prop(
                "image_path",
                "string",
                "Workspace relative PNG or JPEG file path",
                false,
            ),
            prop(
                "width_mm",
                "number",
                "Optional displayed width in millimeters",
                false,
            ),
            prop(
                "height_mm",
                "number",
                "Optional displayed height in millimeters",
                false,
            ),
            prop("alt_text", "string", "Accessible description", false),
        ],
        obj(
            json!({"document_id":{"type":"string"},"revision":{"type":"integer"},"changed":{"type":"boolean"},"images":{"type":"array","items":{"type":"object"}}}),
            vec!["document_id"],
        ),
    );
    add(
        "word_style",
        "Apply local paragraph and text-run formatting while leaving unrelated runs and style definitions intact.",
        vec![
            prop("document_id", "string", "Session ID", true),
            prop(
                "expected_revision",
                "integer",
                "Expected session revision",
                true,
            ),
            prop("locator", "object", "Paragraph locator", true),
            enum_prop("action", "Operation", false, &["set"]),
            prop("font", "string", "Font family for text runs", false),
            prop("font_size_pt", "number", "Text size in points", false),
            prop("bold", "boolean", "Set or clear bold", false),
            prop("italic", "boolean", "Set or clear italic", false),
            prop("color", "string", "Six-digit RGB color", false),
            enum_prop(
                "alignment",
                "Paragraph alignment",
                false,
                &["left", "center", "right", "justify", "start", "end"],
            ),
            prop(
                "line_spacing",
                "number",
                "Line spacing multiplier, 0.5 to 5",
                false,
            ),
            prop(
                "paragraph_before_pt",
                "number",
                "Space before paragraph in points",
                false,
            ),
            prop(
                "paragraph_after_pt",
                "number",
                "Space after paragraph in points",
                false,
            ),
        ],
        obj(
            json!({"document_id":{"type":"string"},"revision":{"type":"integer"},"changed":{"type":"boolean"}}),
            vec!["document_id", "revision", "changed"],
        ),
    );
    add(
        "word_page",
        "Update page dimensions, margins, and orientation for one section in millimeters.",
        vec![
            prop("document_id", "string", "Session ID", true),
            prop(
                "expected_revision",
                "integer",
                "Expected session revision",
                true,
            ),
            prop("locator", "object", "Section locator from word_info", false),
            prop(
                "section_index",
                "integer",
                "Section index when a locator is not supplied",
                false,
            ),
            prop("width_mm", "number", "Page width in millimeters", false),
            prop("height_mm", "number", "Page height in millimeters", false),
            enum_prop(
                "orientation",
                "portrait or landscape",
                false,
                &["portrait", "landscape"],
            ),
            prop(
                "margin_top_mm",
                "number",
                "Top margin in millimeters",
                false,
            ),
            prop(
                "margin_right_mm",
                "number",
                "Right margin in millimeters",
                false,
            ),
            prop(
                "margin_bottom_mm",
                "number",
                "Bottom margin in millimeters",
                false,
            ),
            prop(
                "margin_left_mm",
                "number",
                "Left margin in millimeters",
                false,
            ),
        ],
        obj(
            json!({"document_id":{"type":"string"},"revision":{"type":"integer"},"changed":{"type":"boolean"},"section_locator":{"type":"object","properties":{}}}),
            vec!["document_id", "revision", "changed", "section_locator"],
        ),
    );
    add(
        "word_properties",
        "Read or update title, author, subject, keywords, and description.",
        vec![
            prop("document_id", "string", "Session ID", true),
            enum_prop("action", "read or update", false, &["read", "update"]),
            prop(
                "expected_revision",
                "integer",
                "Expected revision for updates",
                false,
            ),
            prop("title", "string", "Title", false),
            prop("author", "string", "Author", false),
            prop("subject", "string", "Subject", false),
            prop("keywords", "string", "Keywords", false),
            prop("description", "string", "Description", false),
        ],
        obj(
            json!({"document_id":{"type":"string"},"revision":{"type":"integer"},"changed":{"type":"boolean"},"title":{"type":"string"},"author":{"type":"string"},"subject":{"type":"string"},"keywords":{"type":"string"},"description":{"type":"string"}}),
            vec!["document_id", "revision"],
        ),
    );
    add(
        "word_save",
        "Save the working copy, optionally to a new path with a backup.",
        vec![
            prop("document_id", "string", "Session ID", true),
            prop("path", "string", "Optional destination path", false),
            prop(
                "overwrite",
                "boolean",
                "Permit overwriting an existing target",
                false,
            ),
            prop(
                "backup",
                "boolean",
                "Write a backup of an existing target",
                false,
            ),
        ],
        obj(
            json!({"saved":{"type":"boolean"},"sha256":{"type":"string"}}),
            vec!["saved"],
        ),
    );
    add(
        "word_validate",
        "Validate ZIP, OPC references, and XML. Full schema and visual checks are not included.",
        vec![
            prop("document_id", "string", "Session ID", false),
            prop("path", "string", "Relative workspace path", false),
        ],
        obj(
            json!({"valid":{"type":"boolean"},"diagnostics":{"type":"array","items":{"type":"object"}}}),
            vec!["valid", "diagnostics"],
        ),
    );
    json!({"opentool":"1.0.0","info":{"title":"Word OpenTool Server","description":"Create, read, edit, validate, and save DOCX documents in a restricted workspace.","version":env!("CARGO_PKG_VERSION")},"functions":functions})
}

fn string<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::InvalidParams(format!("{k} must be a non-empty string")))
}
fn string_allow_empty<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::InvalidParams(format!("{k} must be a string")))
}
fn opt_str<'a>(p: &'a Value, k: &str) -> Result<Option<&'a str>> {
    p.get(k)
        .map(|v| {
            v.as_str()
                .map(Some)
                .ok_or_else(|| AppError::InvalidParams(format!("{k} must be a string")))
        })
        .unwrap_or(Ok(None))
}
fn number(p: &Value, k: &str, default: u64) -> Result<u64> {
    match p.get(k) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| AppError::InvalidParams(format!("{k} must be a non-negative integer"))),
    }
}
fn boolean(p: &Value, k: &str, default: bool) -> Result<bool> {
    match p.get(k) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| AppError::InvalidParams(format!("{k} must be a boolean"))),
    }
}
fn ensure_editable(d: &Document) -> Result<()> {
    if d.read_only {
        Err(AppError::Unsupported(
            "document was opened read-only".into(),
        ))
    } else {
        Ok(())
    }
}
fn check_revision(d: &Document, p: &Value) -> Result<()> {
    let expected = number(p, "expected_revision", u64::MAX)?;
    if expected != d.revision {
        Err(AppError::RevisionConflict {
            expected,
            current: d.revision,
        })
    } else {
        Ok(())
    }
}
fn heading_level(p: &Paragraph) -> Option<u8> {
    p.outline
        .or_else(|| {
            p.style
                .as_deref()
                .and_then(|s| s.strip_prefix("Heading"))
                .and_then(|x| x.parse().ok())
        })
        .filter(|x| (1..=9).contains(x))
}
fn optional_number(p: &Value, key: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .map(Some)
            .ok_or_else(|| AppError::InvalidParams(format!("{key} must be a number"))),
    }
}
fn escape_attribute(value: &str) -> String {
    quick_xml::escape::escape(value)
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn image_dimensions(bytes: &[u8]) -> Result<(&'static str, &'static str, u32, u32)> {
    let dimensions = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
        (
            "png",
            "image/png",
            u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
        )
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        let mut at = 2usize;
        let mut found = None;
        while at + 4 <= bytes.len() {
            if bytes[at] != 0xff {
                at += 1;
                continue;
            }
            while at < bytes.len() && bytes[at] == 0xff {
                at += 1;
            }
            if at >= bytes.len() {
                break;
            }
            let marker = bytes[at];
            at += 1;
            if marker == 0xd9 || marker == 0xda {
                break;
            }
            if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
                continue;
            }
            if at + 2 > bytes.len() {
                break;
            }
            let len = u16::from_be_bytes([bytes[at], bytes[at + 1]]) as usize;
            if len < 2 || at + len > bytes.len() {
                break;
            }
            if matches!(
                marker,
                0xc0 | 0xc1
                    | 0xc2
                    | 0xc3
                    | 0xc5
                    | 0xc6
                    | 0xc7
                    | 0xc9
                    | 0xca
                    | 0xcb
                    | 0xcd
                    | 0xce
                    | 0xcf
            ) {
                if len < 7 {
                    break;
                }
                let h = u16::from_be_bytes([bytes[at + 3], bytes[at + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]) as u32;
                found = Some(("jpg", "image/jpeg", w, h));
                break;
            }
            at += len;
        }
        found.ok_or_else(|| AppError::InvalidParams("JPEG dimensions could not be read".into()))?
    } else {
        return Err(AppError::InvalidParams(
            "image input must be a PNG or JPEG file".into(),
        ));
    };
    let (extension, mime, width, height) = dimensions;
    if width == 0
        || height == 0
        || width > 20_000
        || height > 20_000
        || u64::from(width) * u64::from(height) > 100_000_000
    {
        return Err(AppError::ResourceLimit(
            "image pixel dimensions exceed configured limits".into(),
        ));
    }
    Ok((extension, mime, width, height))
}
fn next_docpr_id(xml: &str) -> Result<u32> {
    let mut r = quick_xml::reader::NsReader::from_str(xml);
    let mut max = 0u32;
    loop {
        match r
            .read_resolved_event()
            .map_err(|e| AppError::InvalidDocx(e.to_string()))?
        {
            (quick_xml::name::ResolveResult::Bound(ns), quick_xml::events::Event::Start(e))
            | (quick_xml::name::ResolveResult::Bound(ns), quick_xml::events::Event::Empty(e))
                if ns.as_ref()
                    == "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                    && e.local_name().as_ref() == "docPr" =>
            {
                if let Some(id) = e
                    .attributes()
                    .with_checks(false)
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "id")
                    .and_then(|a| a.value.parse::<u32>().ok())
                {
                    max = max.max(id);
                }
            }
            (_, quick_xml::events::Event::Eof) => break,
            _ => (),
        }
    }
    max.checked_add(1)
        .ok_or_else(|| AppError::ResourceLimit("image identifier range exhausted".into()))
}
fn split_long_paragraphs(
    blocks: Vec<(usize, Value)>,
    max_bytes: usize,
) -> Result<Vec<(usize, Value)>> {
    let mut out = Vec::new();
    for (position, block) in blocks {
        let Some(text) = block.get("text").and_then(Value::as_str) else {
            out.push((position, block));
            continue;
        };
        let size = serde_json::to_vec(&block)
            .map_err(|e| AppError::Internal(e.to_string()))?
            .len();
        if size <= max_bytes {
            out.push((position, block));
            continue;
        }
        let chars: Vec<char> = text.chars().collect();
        let width = (max_bytes / 8).max(32);
        let pieces: Vec<String> = chars
            .chunks(width)
            .map(|chunk| chunk.iter().collect())
            .collect();
        let count = pieces.len();
        for (i, piece) in pieces.into_iter().enumerate() {
            let mut value = block.clone();
            value["text"] = json!(piece);
            value["continuation"] = json!({"segment":i,"segments":count,"start_char":i*width,"end_char":(i*width+value["text"].as_str().unwrap_or("").chars().count()).min(chars.len())});
            let actual = serde_json::to_vec(&value)
                .map_err(|e| AppError::Internal(e.to_string()))?
                .len();
            if actual > max_bytes {
                return Err(AppError::ResourceLimit(
                    "paragraph metadata exceeds the requested read byte budget".into(),
                ));
            }
            out.push((position, value));
        }
    }
    Ok(out)
}
fn cursor(id: &str, revision: u64, offset: usize) -> String {
    URL_SAFE_NO_PAD.encode(format!("{id}:{revision}:{offset}"))
}
fn cursor_offset(p: &Value, id: &str, revision: u64) -> Result<Option<usize>> {
    let Some(raw) = p.get("cursor").and_then(Value::as_str) else {
        return Ok(None);
    };
    let decoded = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| AppError::InvalidParams("invalid cursor".into()))?;
    let s =
        String::from_utf8(decoded).map_err(|_| AppError::InvalidParams("invalid cursor".into()))?;
    let mut f = s.split(':');
    let doc = f.next().unwrap_or("");
    let rev = f
        .next()
        .unwrap_or("")
        .parse::<u64>()
        .map_err(|_| AppError::InvalidParams("invalid cursor".into()))?;
    let offset = f
        .next()
        .unwrap_or("")
        .parse::<usize>()
        .map_err(|_| AppError::InvalidParams("invalid cursor".into()))?;
    if doc != id {
        return Err(AppError::InvalidParams(
            "cursor belongs to another document".into(),
        ));
    }
    if rev != revision {
        return Err(AppError::RevisionConflict {
            expected: rev,
            current: revision,
        });
    }
    Ok(Some(offset))
}
fn render_block(v: &Value) -> String {
    match v.get("kind").and_then(Value::as_str).unwrap_or("") {
        "heading" => format!(
            "{} {}",
            "#".repeat(v["heading_level"].as_u64().unwrap_or(1) as usize),
            v["text"].as_str().unwrap_or("")
        ),
        "table" => v["rows"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .map(|r| {
                        format!(
                            "| {} |",
                            r.as_array()
                                .map(|cells| cells
                                    .iter()
                                    .map(|c| c.as_str().unwrap_or(""))
                                    .collect::<Vec<_>>()
                                    .join(" | "))
                                .unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
        _ => v["text"].as_str().unwrap_or("").to_string(),
    }
}
fn plain_row(prefix: &str, cols: usize) -> String {
    let p = if prefix.is_empty() { "w" } else { prefix };
    format!(
        "<{p}:tr>{}</{p}:tr>",
        (0..cols)
            .map(|_| format!("<{p}:tc><{p}:p/></{p}:tc>"))
            .collect::<String>()
    )
}
fn empty_element_spans(xml: &str, qname: &str) -> Vec<(usize, usize)> {
    let start_tag = format!("<{qname}");
    let close_tag = format!("</{qname}>");
    let mut spans = Vec::new();
    let mut from = 0usize;
    while let Some(relative) = xml[from..].find(&start_tag) {
        let start = from + relative;
        let boundary = xml.as_bytes().get(start + start_tag.len()).copied();
        if boundary
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b':' || b == b'-' || b == b'_')
        {
            from = start + start_tag.len();
            continue;
        }
        let Some(open_end) = xml[start..].find('>').map(|i| start + i + 1) else {
            break;
        };
        let end = if xml[start..open_end].trim_end().ends_with("/>") {
            open_end
        } else if let Some(close) = xml[open_end..].find(&close_tag) {
            open_end + close + close_tag.len()
        } else {
            break;
        };
        spans.push((start, end));
        from = end;
    }
    spans
}
fn table_markup(rows: &[Value], prefix: &str) -> Result<String> {
    if rows.is_empty() || rows.len() > 100 {
        return Err(AppError::InvalidParams(
            "table rows must contain 1..100 rows".into(),
        ));
    }
    let p = if prefix.is_empty() { "w" } else { prefix };
    let first = rows[0]
        .as_array()
        .ok_or_else(|| AppError::InvalidParams("each row must be an array".into()))?;
    if first.is_empty() || first.len() > 50 {
        return Err(AppError::InvalidParams(
            "table columns must contain 1..50 cells".into(),
        ));
    }
    let cols = first.len();
    let mut body = String::new();
    for row in rows {
        let cells = row
            .as_array()
            .ok_or_else(|| AppError::InvalidParams("each row must be an array".into()))?;
        if cells.len() != cols {
            return Err(AppError::InvalidParams(
                "all table rows must have the same number of cells".into(),
            ));
        }
        body.push_str(&format!("<{p}:tr>"));
        for cell in cells {
            let text = cell
                .as_str()
                .ok_or_else(|| AppError::InvalidParams("table cells must be strings".into()))?;
            body.push_str(&format!(
                "<{p}:tc><{p}:p><{p}:r><{p}:t>{}</{p}:t></{p}:r></{p}:p></{p}:tc>",
                quick_xml::escape::escape(text)
            ));
        }
        body.push_str(&format!("</{p}:tr>"));
    }
    Ok(format!(
        "<{p}:tbl><{p}:tblPr/><{p}:tblGrid>{}</{p}:tblGrid>{body}</{p}:tbl>",
        (0..cols)
            .map(|_| format!("<{p}:gridCol {p}:w=\"2400\"/>"))
            .collect::<String>()
    ))
}
