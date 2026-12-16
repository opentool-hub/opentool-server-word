use serde_json::{Value, json};
use std::{fs, io::Cursor, path::Path};
mod patch;

fn attempt(f: impl FnOnce() -> Result<Value, Box<dyn std::error::Error>>) -> Value {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => json!({"error": e.to_string()}),
        Err(_) => json!({"error": "panic"}),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args()
        .nth(1)
        .expect("research directory argument");
    let root = Path::new(&root);
    let output = root.join("results/output");
    fs::create_dir_all(&output)?;
    // Generated probe files only; avoid comparing stale outputs after a failed case.
    for entry in fs::read_dir(&output)? {
        let path = entry?.path();
        if path.extension().and_then(|x| x.to_str()) == Some("docx") {
            fs::remove_file(path)?;
        }
    }
    let mut report = serde_json::Map::new();
    let mut files: Vec<_> = fs::read_dir(root.join("fixtures"))?
        .map(|x| x.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        if file.extension().and_then(|x| x.to_str()) != Some("docx") {
            continue;
        }
        let name = file.file_stem().unwrap().to_str().unwrap();
        let bytes = fs::read(&file)?;
        let mut engines = serde_json::Map::new();
        engines.insert(
            "openooxml".into(),
            attempt(|| {
                use betteroffice_docx::{Document, get_paragraph_text};
                let mut doc = Document::open(&bytes)?;
                let before: Vec<_> = doc
                    .paragraphs()
                    .iter()
                    .map(|p| get_paragraph_text(p))
                    .collect();
                fs::write(
                    output.join(format!("{name}.openooxml.noop.docx")),
                    doc.save()?,
                )?;
                let id = doc
                    .paragraphs()
                    .iter()
                    .find(|p| get_paragraph_text(p).contains("TARGET"))
                    .and_then(|p| p.para_id.clone());
                let edit = match id {
                    Some(id) => match doc.replace_paragraph_text(&id, "REPLACED") {
                        Ok(_) => {
                            fs::write(
                                output.join(format!("{name}.openooxml.edit.docx")),
                                doc.save()?,
                            )?;
                            json!({"ok":true})
                        }
                        Err(e) => json!({"error":e.to_string()}),
                    },
                    None => json!({"error":"no target paragraph id"}),
                };
                Ok(json!({"read":true,"text":before,"edit":edit}))
            }),
        );
        engines.insert(
            "office_oxide".into(),
            attempt(|| {
                let doc = office_oxide::Document::open(&file)?;
                let mut edit =
                    office_oxide::docx::edit::EditableDocx::from_reader(Cursor::new(&bytes))?;
                edit.save(output.join(format!("{name}.office_oxide.noop.docx")))?;
                let count = edit.replace_text("TARGET", "REPLACED");
                edit.save(output.join(format!("{name}.office_oxide.edit.docx")))?;
                Ok(json!({"read":true,"text":doc.plain_text(),"replacements":count}))
            }),
        );
        engines.insert(
            "docx_rs".into(),
            attempt(|| {
                let doc = docx_rs::read_docx(&bytes)?;
                let paragraphs = doc.document.children.len();
                doc.pack(fs::File::create(
                    output.join(format!("{name}.docx_rs.noop.docx")),
                )?)?;
                let doc = docx_rs::read_docx(&bytes)?.add_paragraph(
                    docx_rs::Paragraph::new().add_run(docx_rs::Run::new().add_text("APPENDED")),
                );
                doc.pack(fs::File::create(
                    output.join(format!("{name}.docx_rs.edit.docx")),
                )?)?;
                Ok(json!({"read":true,"body_children":paragraphs,"edit":"append paragraph"}))
            }),
        );
        engines.insert(
            "local_patch_spike".into(),
            attempt(|| {
                let (saved, count) = patch::edit_package(&bytes, "TARGET", "REPLACED")?;
                fs::write(
                    output.join(format!("{name}.local_patch_spike.edit.docx")),
                    saved,
                )?;
                let (noop, count_noop) = patch::edit_package(&bytes, "NONEXISTENT", "X")?;
                assert_eq!(count_noop, 0);
                assert_eq!(noop, bytes);
                fs::write(
                    output.join(format!("{name}.local_patch_spike.noop.docx")),
                    noop,
                )?;
                Ok(json!({"replacements":count,"noop_exact":true}))
            }),
        );
        report.insert(name.into(), Value::Object(engines));
    }
    let mut w = office_oxide::docx::write::DocxWriter::new();
    w.add_paragraph("Created from scratch");
    w.save(output.join("created.office_oxide.docx"))?;
    docx_rs::Docx::new()
        .add_paragraph(
            docx_rs::Paragraph::new().add_run(docx_rs::Run::new().add_text("Created from scratch")),
        )
        .pack(fs::File::create(output.join("created.docx_rs.docx"))?)?;
    report.insert("creation".into(), json!({"office_oxide":true,"docx_rs":true,"openooxml":"No public Document::new; use a minimal OPC template"}));
    let sdk_response = opentool_rust::JsonRpcResponse::success(json!({"ok":true}), json!("probe"));
    let sdk_wire = serde_json::to_value(sdk_response)?;
    let sdk_parse = opentool_rust::parse_json_rpc_request(
        br#"{"jsonrpc":"2.0","method":"word_info","params":{},"id":"probe"}"#,
    )
    .is_ok();
    report.insert("protocol".into(), json!({"sdk_accepts_spec_request":sdk_parse,"sdk_success_response":sdk_wire,"matches_spec_jsonrpc":sdk_wire["jsonrpc"]=="2.0","has_error_null":sdk_wire.get("error")==Some(&Value::Null)}));
    fs::write(
        root.join("results/probe.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    println!("Probe completed: {} fixtures", report.len() - 2);
    Ok(())
}
