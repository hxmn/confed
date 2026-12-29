use crate::checker::{report, Raw};
use crate::page_files::{edit, find_named, read};
use crate::site::{run_json, Site};
use crate::test_space::TestSpace;
use serde_json::{json, Value};

#[tokio::test]
#[ignore = "slow"]
async fn editor_elements_survive_an_unrelated_edit() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let raw = Raw::new(&site).unwrap();
    let account = raw.read_account_id().await.unwrap();
    let space_id = raw.read_space_id(&space.key).await.unwrap();
    let adf = editor_page(&account).to_string();
    let id = raw
        .create_page(&space_id, None, "Editor Page", "atlas_doc_format", &adf)
        .await
        .unwrap();
    let before = raw.read_page_adf(&id).await.unwrap();

    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let file = find_named(&ws, "Editor Page.md").unwrap();
    eprintln!("as Markdown:\n{}", read(&file).unwrap());
    edit(&file, "Edit me.", "Edited by confed.").unwrap();
    let pushed = run_json(&site, &ws, &["push"]).unwrap();
    assert_eq!(
        pushed["pushed"].as_array().map(Vec::len),
        Some(1),
        "{pushed}"
    );

    let after = raw.read_page_adf(&id).await.unwrap();
    assert_eq!(
        after["content"][0],
        para("Edited by confed."),
        "the edit arrived"
    );
    let mut expected = before.clone();
    expected["content"][0] = para("Edited by confed.");
    let broken = differing(&expected, &after);
    assert!(
        broken.is_empty(),
        "elements changed by an unrelated edit:\n{}",
        broken.join("\n")
    );

    let status = run_json(&site, &ws, &["status", "--fetch"]).unwrap();
    assert_eq!(status["clean"], json!(true), "{status}");
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn links_survive_an_edit_of_their_paragraph() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let other = TestSpace::create(&site, dir.path()).unwrap();
    let raw = Raw::new(&site).unwrap();
    let account = raw.read_account_id().await.unwrap();
    let space_id = raw.read_space_id(&space.key).await.unwrap();
    let other_id = raw.read_space_id(&other.key).await.unwrap();
    raw.create_page(&space_id, None, "Target Page", "storage", "<p>Target.</p>")
        .await
        .unwrap();
    raw.create_page(
        &other_id,
        None,
        "Elsewhere Page",
        "storage",
        "<p>Elsewhere.</p>",
    )
    .await
    .unwrap();
    let body = format!(
        "<p>Links: <ac:link><ri:page ri:content-title=\"Target Page\" /><ac:plain-text-link-body><![CDATA[the target]]></ac:plain-text-link-body></ac:link>, \
         <ac:link><ri:page ri:space-key=\"{}\" ri:content-title=\"Elsewhere Page\" /></ac:link>, \
         <ac:link><ri:attachment ri:filename=\"notes.txt\" /></ac:link> and \
         <ac:link><ri:user ri:account-id=\"{account}\" /></ac:link>.</p><p>Second paragraph.</p>",
        other.key
    );
    raw.create_page(&space_id, None, "Linking Page", "storage", &body)
        .await
        .unwrap();

    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let file = find_named(&ws, "Linking Page.md").unwrap();
    let sidecar = file.with_file_name(".Linking Page");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("notes.txt"), "notes\n").unwrap();
    run_json(&site, &ws, &["push"]).unwrap();
    eprintln!("as Markdown:\n{}", read(&file).unwrap());
    edit(&file, "Links:", "Links, edited:").unwrap();
    run_json(&site, &ws, &["push"]).unwrap();

    let id = raw
        .find_page(&space_id, "Linking Page")
        .await
        .unwrap()
        .expect("the page")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let stored = raw.read_storage(&id).await.unwrap();
    assert!(
        stored.contains("Links, edited:"),
        "the edit arrived: {stored}"
    );
    assert!(
        stored.contains("ri:content-title=\"Target Page\""),
        "the page link: {stored}"
    );
    assert!(stored.contains("the target"), "its text: {stored}");
    assert!(
        stored.contains(&format!("ri:space-key=\"{}\"", other.key))
            && stored.contains("Elsewhere Page"),
        "the link to another space: {stored}"
    );
    assert!(
        stored.contains("ri:filename=\"notes.txt\""),
        "the attachment link: {stored}"
    );
    assert!(
        stored.contains(&format!("ri:account-id=\"{account}\"")),
        "the mention: {stored}"
    );

    let status = run_json(&site, &ws, &["status", "--fetch"]).unwrap();
    assert_eq!(status["clean"], json!(true), "{status}");
    report();
}

fn text(t: &str) -> Value {
    json!({ "type": "text", "text": t })
}

fn para(t: &str) -> Value {
    json!({ "type": "paragraph", "content": [text(t)] })
}

fn panel(kind: &str) -> Value {
    json!({ "type": "panel", "attrs": { "panelType": kind }, "content": [para(&format!("A {kind} panel."))] })
}

fn layout(widths: &[f64]) -> Value {
    let columns: Vec<Value> = widths
        .iter()
        .enumerate()
        .map(|(i, w)| json!({ "type": "layoutColumn", "attrs": { "width": w }, "content": [para(&format!("Column {}.", i + 1))] }))
        .collect();
    json!({ "type": "layoutSection", "content": columns })
}

fn macro_ext(key: &str, title: &str, params: &Value) -> Value {
    json!({
        "type": "extension",
        "attrs": {
            "extensionType": "com.atlassian.confluence.macro.core",
            "extensionKey": key,
            "parameters": { "macroParams": params, "macroMetadata": { "schemaVersion": { "value": "1" }, "title": title } },
        },
    })
}

fn editor_page(account: &str) -> Value {
    json!({
        "type": "doc",
        "version": 1,
        "content": [
            para("Edit me."),
            panel("info"), panel("note"), panel("warning"), panel("success"), panel("error"),
            {
                "type": "panel",
                "attrs": { "panelType": "custom", "panelIcon": ":rainbow:", "panelIconId": "1f308", "panelIconText": "🌈", "panelColor": "#E6FCFF" },
                "content": [para("A custom panel.")],
            },
            {
                "type": "expand",
                "attrs": { "title": "Details" },
                "content": [para("Inside."), { "type": "nestedExpand", "attrs": { "title": "More" }, "content": [para("Deeper.")] }],
            },
            {
                "type": "decisionList",
                "attrs": { "localId": "d1" },
                "content": [{ "type": "decisionItem", "attrs": { "localId": "d2", "state": "DECIDED" }, "content": [text("Keep storage format.")] }],
            },
            {
                "type": "taskList",
                "attrs": { "localId": "t1" },
                "content": [
                    {
                        "type": "taskItem",
                        "attrs": { "localId": "t2", "state": "TODO" },
                        "content": [
                            text("Write the tests by "),
                            { "type": "date", "attrs": { "timestamp": "1798761600000" } },
                            text(" with "),
                            { "type": "mention", "attrs": { "id": account, "text": "@tester" } },
                        ],
                    },
                    { "type": "taskItem", "attrs": { "localId": "t3", "state": "DONE" }, "content": [text("Plan them.")] },
                ],
            },
            {
                "type": "paragraph",
                "content": [
                    { "type": "status", "attrs": { "text": "In progress", "color": "blue", "localId": "s1" } },
                    text(" and "),
                    { "type": "emoji", "attrs": { "shortName": ":smile:", "id": "1f604", "text": "😄" } },
                    text(" and "),
                    { "type": "inlineCard", "attrs": { "url": "https://example.com/" } },
                ],
            },
            { "type": "blockCard", "attrs": { "url": "https://example.com/docs" } },
            layout(&[50.0, 50.0]),
            layout(&[33.33, 33.33, 33.33]),
            layout(&[33.33, 66.66]),
            {
                "type": "table",
                "attrs": { "isNumberColumnEnabled": true, "layout": "default" },
                "content": [
                    { "type": "tableRow", "content": [
                        { "type": "tableHeader", "attrs": { "colwidth": [200] }, "content": [para("Name")] },
                        { "type": "tableHeader", "attrs": { "colwidth": [300] }, "content": [para("Role")] },
                    ] },
                    { "type": "tableRow", "content": [
                        { "type": "tableHeader", "attrs": { "colwidth": [200] }, "content": [para("Alice Ng")] },
                        { "type": "tableCell", "attrs": { "colwidth": [300] }, "content": [para("Lead")] },
                    ] },
                    { "type": "tableRow", "content": [
                        { "type": "tableCell", "attrs": { "colspan": 2, "colwidth": [200, 300] }, "content": [para("Both columns.")] },
                    ] },
                ],
            },
            { "type": "codeBlock", "attrs": { "language": "rust" }, "content": [text("fn main() {}")] },
            { "type": "blockquote", "content": [para("Quoted.")] },
            { "type": "rule" },
            {
                "type": "mediaSingle",
                "attrs": { "layout": "center", "width": 50 },
                "content": [
                    { "type": "media", "attrs": { "type": "external", "url": "https://example.com/image.png" } },
                    { "type": "caption", "content": [text("A caption.")] },
                ],
            },
            macro_ext("toc", "Table of Contents", &json!({})),
            macro_ext("children", "Children Display", &json!({ "all": { "value": "true" } })),
            macro_ext("anchor", "Anchor", &json!({ "": { "value": "here" } })),
            para("The end."),
        ],
    })
}

// Cloud itself rewrites these keys on any storage write (SPEC-0002#s49)
fn normalized(adf: &Value) -> Value {
    match adf {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| k.as_str() != "localId" && k.as_str() != "_parentId")
                .map(|(k, v)| (k.clone(), normalized(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        other => other.clone(),
    }
}

fn differing(before: &Value, after: &Value) -> Vec<String> {
    let empty = Vec::new();
    let a = before["content"].as_array().unwrap_or(&empty);
    let b = after["content"].as_array().unwrap_or(&empty);
    let mut out = Vec::new();
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).map(normalized), b.get(i).map(normalized));
        if x != y {
            let kind = |v: &Option<Value>| {
                v.as_ref()
                    .map_or("—".to_string(), |v| v["type"].to_string())
            };
            out.push(format!(
                "#{i} {} → {}\n  before: {}\n  after:  {}",
                kind(&x),
                kind(&y),
                x.unwrap_or(Value::Null),
                y.unwrap_or(Value::Null)
            ));
        }
    }
    out
}
