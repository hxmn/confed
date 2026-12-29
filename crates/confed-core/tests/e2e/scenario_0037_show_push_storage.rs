use crate::workspace_harness::{both_flavors, Harness};
use confed_api::Flavor;
use confed_core::sync::PushOptions;

#[tokio::test]
async fn a_dry_run_can_show_the_storage_it_would_send() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1002", "Glossary", None, "<p>g</p>");
    h.mock.seed_page("1001", "Source", None, "<p>Text.</p>");
    h.pull().await.unwrap();
    h.edit_body("Source.md", "\nSee [Glossary](Glossary.md).\n")
        .unwrap();
    let sidecar = ".Source/comments.md";
    let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
    h.write(
        sidecar,
        &format!("{existing}\n<!-- confed:new anchor=\"Text.\" -->\nOn [Glossary](Glossary.md).\n"),
    )
    .unwrap();

    let outcome = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                dry_run: true,
                show_storage: true,
                with_comments: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let page = outcome
        .storage
        .iter()
        .find(|p| p.what == "page")
        .expect("the page body");
    assert!(
        page.storage
            .contains(r#"<ri:page ri:content-title="Glossary" />"#),
        "{}",
        page.storage
    );
    let comment = outcome
        .storage
        .iter()
        .find(|p| p.what.starts_with("inline comment"))
        .expect("the comment");
    assert!(
        comment.storage.contains(r#"ri:content-title="Glossary""#),
        "{}",
        comment.storage
    );
    assert!(
        h.mock.mutating_calls().is_empty(),
        "{:?}",
        h.mock.mutating_calls()
    );
}

both_flavors!(
    a_dry_run_names_what_an_edit_will_lose,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "Doc",
            None,
            r#"<p>A <span style="color: red">coloured</span> word.</p><p>Plain.</p>"#,
        );
        h.pull().await.unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md").unwrap().replace("word.", "word, edited."),
        )
        .unwrap();
        let dry = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    dry_run: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(dry.losses.len(), 1, "{:?}", dry.losses);
        assert_eq!(dry.losses[0].what, ["text colour or font"]);
        let line = h
            .read("Doc.md")
            .unwrap()
            .lines()
            .position(|l| l.contains("edited"))
            .unwrap()
            + 1;
        assert_eq!(dry.losses[0].line, line);

        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("word, edited.", "word.")
                .replace("Plain.", "Plain, edited."),
        )
        .unwrap();
        let dry = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    dry_run: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(dry.losses.is_empty(), "{:?}", dry.losses);
    }
);
