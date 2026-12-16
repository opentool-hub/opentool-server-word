use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use opentool_server_word::{WordTool, Workspace, router, router_with_config, tool_description};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Read, path::Path};
use tower::ServiceExt;
use zip::ZipArchive;

fn workspace() -> (tempfile::TempDir, WordTool) {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    (dir, WordTool::new(ws))
}

fn call(tool: &WordTool, method: &str, params: Value) -> Value {
    tool.execute(method, params)
        .unwrap_or_else(|e| panic!("{method} failed: {e}"))
}

#[cfg(windows)]
#[test]
fn windows_case_alias_save_keeps_external_modification_protection() {
    let (dir, tool) = workspace();
    install_fixture("plain", dir.path());
    let doc = call(&tool, "word_open", json!({"path":"plain.docx"}));
    let id = doc["document_id"].as_str().unwrap();
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":0,"action":"append","text":"our edit"}),
    );
    fs::write(dir.path().join("plain.docx"), b"external modification").unwrap();
    let error = tool
        .execute(
            "word_save",
            json!({"document_id":id,"path":"PLAIN.DOCX","overwrite":true}),
        )
        .unwrap_err();
    assert!(matches!(error, opentool_server_word::AppError::FileChanged));
    assert_eq!(
        fs::read(dir.path().join("plain.docx")).unwrap(),
        b"external modification"
    );
}

fn install_fixture(source: &str, dir: &Path) {
    fs::copy(
        format!("tests/fixtures/{source}.docx"),
        dir.join(format!("{source}.docx")),
    )
    .unwrap();
}

fn parts(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let file = fs::File::open(path).unwrap();
    let mut zip = ZipArchive::new(file).unwrap();
    let mut result = BTreeMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        result.insert(entry.name().unwrap().into_owned(), data);
    }
    result
}

#[test]
fn new_document_page_settings_survive_edits_save_and_reopen() {
    let (dir, tool) = workspace();
    let created = call(&tool, "word_create", json!({"path":"new-page.docx"}));
    let id = created["document_id"].as_str().unwrap();
    let info = call(&tool, "word_info", json!({"document_id":id}));
    assert_eq!(info["section_count"], 1);
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":0,"action":"append","text":"Page settings 42"}),
    );
    call(
        &tool,
        "word_page",
        json!({"document_id":id,"expected_revision":1,"section_index":0,"orientation":"landscape","margin_left_mm":20}),
    );
    call(&tool, "word_save", json!({"document_id":id}));
    call(&tool, "word_close", json!({"document_id":id}));
    let opened = call(&tool, "word_open", json!({"path":"new-page.docx"}));
    let info = call(
        &tool,
        "word_info",
        json!({"document_id":opened["document_id"]}),
    );
    assert_eq!(info["section_count"], 1);
    assert!(info["sections"][0].to_string().contains("landscape"));
    let xml =
        String::from_utf8(parts(&dir.path().join("new-page.docx"))["word/document.xml"].clone())
            .unwrap();
    assert!(xml.contains("w:orient=\"landscape\""));
    assert!(xml.contains("w:left=\"1134\""));
    assert!(xml.contains("Page settings 42"));
}

#[test]
fn seven_docx_fixtures_keep_every_unmodified_package_part() {
    for name in [
        "plain",
        "headings",
        "table",
        "image",
        "header_footer",
        "complex_styles",
        "cross_run",
    ] {
        let (dir, tool) = workspace();
        install_fixture(name, dir.path());
        let path = dir.path().join(format!("{name}.docx"));
        let before = parts(&path);
        let opened = call(
            &tool,
            "word_open",
            json!({"path":format!("{name}.docx"),"mode":"edit"}),
        );
        let id = opened["document_id"].as_str().unwrap();
        let validation = call(&tool, "word_validate", json!({"document_id":id}));
        assert_eq!(validation["valid"], true, "fixture: {name}");
        let search = call(
            &tool,
            "word_search",
            json!({"document_id":id,"query":"TARGET"}),
        );
        assert_eq!(search["count"], 1, "fixture: {name}");
        call(
            &tool,
            "word_replace",
            json!({"document_id":id,"expected_revision":0,"scope":"document","mode":"all","find":"TARGET","replace":"AGENT-EDIT"}),
        );
        call(&tool, "word_save", json!({"document_id":id}));
        let after = parts(&path);
        assert_eq!(
            before.keys().collect::<Vec<_>>(),
            after.keys().collect::<Vec<_>>(),
            "part list changed: {name}"
        );
        for (part, original) in &before {
            if part != "word/document.xml" {
                assert_eq!(
                    after[part], *original,
                    "unmodified part changed: {name}/{part}"
                );
            }
        }
        let xml = String::from_utf8(after["word/document.xml"].clone()).unwrap();
        assert!(xml.contains("AGENT-EDIT"), "target was not edited: {name}");
        assert!(!xml.contains("TARGET"), "target remains: {name}");
    }
}

#[test]
fn replacement_across_runs_keeps_run_properties_and_checks_revision() {
    let (dir, tool) = workspace();
    install_fixture("cross_run", dir.path());
    let opened = call(&tool, "word_open", json!({"path":"cross_run.docx"}));
    let id = opened["document_id"].as_str().unwrap();
    let result = call(
        &tool,
        "word_replace",
        json!({"document_id":id,"expected_revision":0,"scope":"document","find":"TARGET","replace":"EDITED"}),
    );
    assert_eq!(result["replacements"], 1);
    assert!(tool.execute("word_replace", json!({"document_id":id,"expected_revision":0,"scope":"document","find":"EDITED","replace":"wrong"})).is_err());
    call(
        &tool,
        "word_save",
        json!({"document_id":id,"overwrite":false}),
    );
    let xml =
        String::from_utf8(parts(&dir.path().join("cross_run.docx"))["word/document.xml"].clone())
            .unwrap();
    assert!(xml.contains("<w:b/>") && xml.contains("<w:i/>"));
    assert!(xml.contains("pre EDITED") && xml.contains(" post"));
    assert!(!xml.contains("RGET"));
}

#[test]
fn search_match_offset_targets_a_single_unicode_occurrence() {
    let (_dir, tool) = workspace();
    let created = call(&tool, "word_create", json!({"path":"target-match.docx"}));
    let id = created["document_id"].as_str().unwrap();
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":0,"action":"append","text":"😀 foo foo"}),
    );
    let search = call(
        &tool,
        "word_search",
        json!({"document_id":id,"query":"foo"}),
    );
    let matches = search["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[1]["offset"], 6);
    assert_eq!(matches[1]["length"], 3);
    let changed = call(
        &tool,
        "word_replace",
        json!({"document_id":id,"expected_revision":1,"scope":"paragraph","locator":matches[1]["locator"],"match_offset":6,"find":"foo","replace":""}),
    );
    assert_eq!(changed["replacements"], 1);
    let read = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    );
    assert!(
        read["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["text"] == "😀 foo ")
    );
}

#[test]
fn paragraph_style_page_settings_and_heading_level_are_editable() {
    let (dir, tool) = workspace();
    install_fixture("cross_run", dir.path());
    install_fixture("headings", dir.path());

    let opened = call(&tool, "word_open", json!({"path":"cross_run.docx"}));
    let id = opened["document_id"].as_str().unwrap();
    let paragraph = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"][0]["locator"]
        .clone();
    call(
        &tool,
        "word_style",
        json!({"document_id":id,"expected_revision":0,"locator":paragraph,"font":"Arial","font_size_pt":13,"bold":true,"italic":false,"color":"3366CC","alignment":"center","line_spacing":1.5,"paragraph_before_pt":6,"paragraph_after_pt":8}),
    );
    call(
        &tool,
        "word_page",
        json!({"document_id":id,"expected_revision":1,"section_index":0,"orientation":"landscape","margin_left_mm":20}),
    );
    call(&tool, "word_save", json!({"document_id":id}));
    let xml =
        String::from_utf8(parts(&dir.path().join("cross_run.docx"))["word/document.xml"].clone())
            .unwrap();
    assert!(xml.contains("<w:jc w:val=\"center\"/>"));
    assert!(xml.contains("<w:b w:val=\"1\"/>"));
    assert!(xml.contains("w:ascii=\"Arial\""));
    assert!(xml.contains("w:color=\"3366CC\""));
    assert!(xml.contains("w:orient=\"landscape\""));
    assert_eq!(
        call(&tool, "word_validate", json!({"path":"cross_run.docx"}))["valid"],
        true
    );

    let opened = call(&tool, "word_open", json!({"path":"headings.docx"}));
    let id = opened["document_id"].as_str().unwrap();
    let items = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"]
        .as_array()
        .unwrap()
        .clone();
    let target = items
        .iter()
        .find(|p| p["heading_level"].as_u64() == Some(1))
        .unwrap();
    call(
        &tool,
        "word_heading",
        json!({"document_id":id,"expected_revision":0,"action":"update","locator":target["locator"],"text":"Changed heading","level":3}),
    );
    let updated = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    );
    assert!(
        updated["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| { p["text"] == "Changed heading" && p["heading_level"].as_u64() == Some(3) })
    );
}

#[test]
fn regular_table_rows_and_columns_can_be_edited() {
    let (dir, tool) = workspace();
    install_fixture("table", dir.path());
    let opened = call(&tool, "word_open", json!({"path":"table.docx"}));
    let id = opened["document_id"].as_str().unwrap();
    let read = call(
        &tool,
        "word_table",
        json!({"document_id":id,"action":"read","table_index":0}),
    );
    assert_eq!(
        read["rows"].as_array().unwrap()[0]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    call(
        &tool,
        "word_table",
        json!({"document_id":id,"expected_revision":0,"action":"insert_column","locator":read["locator"],"column":1}),
    );
    let read = call(
        &tool,
        "word_table",
        json!({"document_id":id,"action":"read","table_index":0}),
    );
    assert_eq!(
        read["rows"].as_array().unwrap()[0]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    call(
        &tool,
        "word_table",
        json!({"document_id":id,"expected_revision":1,"action":"delete_column","locator":read["locator"],"column":1}),
    );
    let read = call(
        &tool,
        "word_table",
        json!({"document_id":id,"action":"read","table_index":0}),
    );
    assert_eq!(
        read["rows"].as_array().unwrap()[0]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    call(
        &tool,
        "word_table",
        json!({"document_id":id,"expected_revision":2,"action":"insert_row","locator":read["locator"],"row":1}),
    );
    let read = call(
        &tool,
        "word_table",
        json!({"document_id":id,"action":"read","table_index":0}),
    );
    assert_eq!(read["rows"].as_array().unwrap().len(), 2);
    call(
        &tool,
        "word_table",
        json!({"document_id":id,"expected_revision":3,"action":"delete_row","locator":read["locator"],"row":1}),
    );
    call(&tool, "word_save", json!({"document_id":id}));
    let checked = call(&tool, "word_validate", json!({"path":"table.docx"}));
    assert_eq!(checked["valid"], true);
    assert!(dir.path().join("table.docx").exists());
}

#[test]
fn table_creation_and_cell_updates_persist() {
    let (dir, tool) = workspace();
    let created = call(&tool, "word_create", json!({"path":"new-table.docx"}));
    let id = created["document_id"].as_str().unwrap();
    call(
        &tool,
        "word_table",
        json!({"document_id":id,"expected_revision":0,"action":"create","rows":[["A","B"],["C","D"]]}),
    );
    let table = call(
        &tool,
        "word_table",
        json!({"document_id":id,"action":"read","table_index":0}),
    );
    assert_eq!(table["rows"][0][1], "B");
    call(
        &tool,
        "word_table",
        json!({"document_id":id,"expected_revision":1,"action":"set_cell","locator":table["locator"],"row":1,"column":0,"text":"Changed"}),
    );
    let table = call(
        &tool,
        "word_table",
        json!({"document_id":id,"action":"read","table_index":0}),
    );
    assert_eq!(table["rows"][1][0], "Changed");
    call(&tool, "word_save", json!({"document_id":id}));
    assert_eq!(
        call(&tool, "word_validate", json!({"path":"new-table.docx"}))["valid"],
        true
    );
    assert!(dir.path().join("new-table.docx").is_file());
}

#[test]
fn png_image_insertion_and_instance_deletion_preserve_package_relationships() {
    let (dir, tool) = workspace();
    install_fixture("plain", dir.path());
    fs::copy("tests/fixtures/tiny.png", dir.path().join("tiny.png")).unwrap();
    let opened = call(&tool, "word_open", json!({"path":"plain.docx"}));
    let id = opened["document_id"].as_str().unwrap();
    let paragraph = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"][0]["locator"]
        .clone();
    let inserted = call(
        &tool,
        "word_image",
        json!({"document_id":id,"expected_revision":0,"action":"insert","image_path":"tiny.png","locator":paragraph,"width_mm":25.4,"alt_text":"one pixel"}),
    );
    assert_eq!(inserted["changed"], true);
    let inspection = call(
        &tool,
        "word_image",
        json!({"document_id":id,"action":"inspect"}),
    );
    assert_eq!(inspection["drawing_instances"], 1);
    assert_eq!(inspection["images"][0]["description"], "one pixel");
    call(
        &tool,
        "word_image",
        json!({"document_id":id,"expected_revision":1,"action":"delete","locator":inspection["images"][0]["locator"]}),
    );
    let after = call(
        &tool,
        "word_image",
        json!({"document_id":id,"action":"inspect"}),
    );
    assert_eq!(after["drawing_instances"], 0);
    call(&tool, "word_save", json!({"document_id":id}));
    let output = parts(&dir.path().join("plain.docx"));
    assert!(
        output
            .keys()
            .any(|k| k.starts_with("word/media/opentool_image_"))
    );
    assert!(
        String::from_utf8(output["word/_rels/document.xml.rels"].clone())
            .unwrap()
            .contains("opentool_image_1.png")
    );
    assert_eq!(
        call(&tool, "word_validate", json!({"path":"plain.docx"}))["valid"],
        true
    );
}

#[test]
fn generated_documents_support_read_write_save_and_close() {
    let (dir, tool) = workspace();
    let created = call(
        &tool,
        "word_create",
        json!({"path":"created.docx","title":"Hello","author":"Agent"}),
    );
    let id = created["document_id"].as_str().unwrap();
    let added = call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":0,"action":"append","text":"A paragraph."}),
    );
    let revision = added["revision"].as_u64().unwrap();
    let read = call(
        &tool,
        "word_read",
        json!({"document_id":id,"format":"markdown","max_bytes":1024}),
    );
    assert!(read["content"].as_str().unwrap().contains("A paragraph."));
    call(&tool, "word_save", json!({"document_id":id}));
    let reopened = call(
        &tool,
        "word_open",
        json!({"path":"created.docx","mode":"read_only"}),
    );
    assert_eq!(reopened["info"]["title"], "Hello");
    assert!(revision > 0);
    let dirty = call(&tool, "word_create", json!({"path":"scratch.docx"}));
    assert!(
        tool.execute(
            "word_close",
            json!({"document_id":dirty["document_id"],"discard":false})
        )
        .is_err()
    );
    call(
        &tool,
        "word_close",
        json!({"document_id":dirty["document_id"],"discard":true}),
    );
    assert!(dir.path().join("created.docx").exists());

    let late = call(&tool, "word_create", json!({"path":"late-file.docx"}));
    fs::write(dir.path().join("late-file.docx"), b"external file").unwrap();
    assert!(
        tool.execute("word_save", json!({"document_id":late["document_id"]}))
            .is_err()
    );
    assert_eq!(
        fs::read(dir.path().join("late-file.docx")).unwrap(),
        b"external file"
    );
}

#[test]
fn paragraph_insert_update_move_delete_and_heading_lifecycle_work() {
    let (dir, tool) = workspace();
    let created = call(&tool, "word_create", json!({"path":"paragraphs.docx"}));
    let id = created["document_id"].as_str().unwrap();
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":0,"action":"append","text":"first"}),
    );
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":1,"action":"append","text":"second"}),
    );
    let items = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"]
        .as_array()
        .unwrap()
        .clone();
    let first = items.iter().find(|item| item["text"] == "first").unwrap();
    let second = items.iter().find(|item| item["text"] == "second").unwrap();
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":2,"action":"move","locator":first["locator"],"target":second["locator"],"after":true}),
    );
    let items = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"]
        .as_array()
        .unwrap()
        .clone();
    let first = items.iter().find(|item| item["text"] == "first").unwrap();
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":3,"action":"update","locator":first["locator"],"text":"updated"}),
    );
    let items = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"]
        .as_array()
        .unwrap()
        .clone();
    let second = items.iter().find(|item| item["text"] == "second").unwrap();
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":4,"action":"delete","locator":second["locator"]}),
    );
    call(
        &tool,
        "word_heading",
        json!({"document_id":id,"expected_revision":5,"action":"insert","level":2,"text":"Temporary heading"}),
    );
    let items = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    )["items"]
        .as_array()
        .unwrap()
        .clone();
    let heading = items
        .iter()
        .find(|item| item["text"] == "Temporary heading")
        .unwrap();
    assert_eq!(heading["heading_level"], 2);
    call(
        &tool,
        "word_heading",
        json!({"document_id":id,"expected_revision":6,"action":"delete","locator":heading["locator"]}),
    );
    let items = call(
        &tool,
        "word_read",
        json!({"document_id":id,"selector":"paragraphs"}),
    );
    assert!(
        items["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "updated")
    );
    assert!(
        !items["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "second" || item["text"] == "Temporary heading")
    );
    call(&tool, "word_save", json!({"document_id":id}));
    assert_eq!(
        call(&tool, "word_validate", json!({"path":"paragraphs.docx"}))["valid"],
        true
    );
    assert!(dir.path().join("paragraphs.docx").is_file());
}

#[test]
fn long_paragraph_read_is_split_under_the_requested_output_budget() {
    let (_dir, tool) = workspace();
    let created = call(&tool, "word_create", json!({"path":"long.docx"}));
    let id = created["document_id"].as_str().unwrap();
    let text = "abcdefghij".repeat(2500);
    call(
        &tool,
        "word_paragraph",
        json!({"document_id":id,"expected_revision":0,"action":"append","text":text}),
    );
    let page = call(
        &tool,
        "word_read",
        json!({"document_id":id,"max_bytes":1024,"limit":500}),
    );
    assert!(page["items"].as_array().unwrap().len() > 1);
    for item in page["items"].as_array().unwrap() {
        assert!(serde_json::to_vec(item).unwrap().len() <= 1024);
    }
    let mut pages = 1;
    let mut cursor = page["next_cursor"].as_str().map(str::to_owned);
    while let Some(next) = cursor {
        let current = call(
            &tool,
            "word_read",
            json!({"document_id":id,"max_bytes":1024,"limit":500,"cursor":next}),
        );
        for item in current["items"].as_array().unwrap() {
            assert!(serde_json::to_vec(item).unwrap().len() <= 1024);
        }
        pages += 1;
        cursor = current["next_cursor"].as_str().map(str::to_owned);
        assert!(pages < 300, "pagination did not advance");
    }
    assert!(pages >= 1);
}

#[tokio::test]
async fn exposes_open_tool_1000_load_and_json_rpc_envelopes() {
    let (_dir, tool) = workspace();
    let app = router(tool);
    let load = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/opentool/load")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(load.status(), StatusCode::OK);
    let spec: Value =
        serde_json::from_slice(&load.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(spec["opentool"], "1.0.0");
    assert!(
        spec["functions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["name"].as_str().unwrap().contains('_'))
    );
    assert_eq!(
        tool_description()["functions"].as_array().unwrap().len(),
        spec["functions"].as_array().unwrap().len()
    );
    let request =
        json!({"jsonrpc":"2.0","method":"word_create","params":{"path":"rpc.docx"},"id":"req-7"});
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/opentool/call")
                .header("content-type", "application/json")
                .body(Body::from(request.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["id"], "req-7");
    assert!(body["error"].is_null());
    assert!(body["result"]["document_id"].as_str().is_some());
}

#[tokio::test]
async fn daemon_injected_api_keys_protect_all_protocol_endpoints() {
    let (_dir, tool) = workspace();
    let app = router_with_config(tool, "0.1.0", vec!["daemon-secret".to_owned()]);

    for uri in ["/opentool/version", "/opentool/load"] {
        let unauthenticated = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    }

    let version = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/opentool/version")
                .header("authorization", "Bearer daemon-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(version.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&version.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["version"], "0.1.0");

    let load = app
        .oneshot(
            Request::builder()
                .uri("/opentool/load")
                .header("authorization", "Bearer daemon-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(load.status(), StatusCode::OK);
}
