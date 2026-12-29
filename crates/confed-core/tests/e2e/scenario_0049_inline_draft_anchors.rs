use crate::workspace_harness::{both_flavors, Harness, Result};
use confed_api::{CommentKind, ConfluenceClient, Flavor, InlineAnchor, PageId};
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

fn add_draft(h: &Harness, file: &str, anchor: &str, note: &str) -> Result {
    let mut parsed = confed_core::frontmatter::parse(&h.read(file)?, file)?;
    let (before, _) = parsed
        .body
        .split_once(anchor)
        .ok_or_else(|| format!("{anchor:?} not in {file}"))?;
    let start = before.len();
    let line = before.matches('\n').count() + 1;
    parsed.marks.push(confed_converter::Mark {
        id: confed_converter::MarkId::New,
        start,
        end: Some(start + anchor.len()),
        text: anchor.to_string(),
        note: note.to_string(),
        line,
    });
    h.write(file, &parsed.render()?)
}

fn wrapped_text(storage: &str) -> Option<&str> {
    let (_, marker) = storage.split_once("<ac:inline-comment-marker")?;
    let (_, inner) = marker.split_once('>')?;
    let (text, _) = inner.split_once("</ac:inline-comment-marker>")?;
    Some(text)
}

#[tokio::test]
async fn drafts_at_a_paragraph_start_mean_the_whole_anchor() {
    struct Case {
        storage: &'static str,
        anchor: &'static str,
        in_file: &'static str,
    }
    let cases = [
        Case {
            storage: "<p>Welcome to the team.</p>",
            anchor: "Welcome",
            in_file: "W<!--c new t-->elcome<!--/c new--> to the team.",
        },
        Case {
            storage: "<p>Фраза 1.</p><p>Фраза 2.</p><p>Фраза 3.</p>",
            anchor: "Фраза 2",
            in_file: "Ф<!--c new t-->раза 2<!--/c new-->.",
        },
        Case {
            storage: "<p>Фраза 1.</p><p>Фраза 2.</p><p>Фраза 3.</p>",
            anchor: "Фраза 2.",
            in_file: "Ф<!--c new t-->раза 2.<!--/c new-->",
        },
        Case {
            storage: "<p>One line.</p>",
            anchor: "One line.",
            in_file: "O<!--c new t-->ne line.<!--/c new-->",
        },
        Case {
            storage: "<p><strong>bold</strong>text</p>",
            anchor: "text",
            in_file: "**bold**<!--c new t-->text<!--/c new-->",
        },
        Case {
            storage: "<p><strong>bold</strong>text</p>",
            anchor: "bold",
            in_file: "**b<!--c new t-->old**<!--/c new-->text",
        },
    ];
    for flavor in [Flavor::Cloud, Flavor::DataCenter] {
        for case in &cases {
            let mut h = Harness::new(flavor).unwrap();
            h.mock.seed_page("1001", "Page", None, case.storage);
            h.pull().await.unwrap();
            let md_anchor = if case.anchor == "bold" {
                "**bold**"
            } else {
                case.anchor
            };
            add_draft(&h, "Page.md", md_anchor, "t").unwrap();
            let file = h.read("Page.md").unwrap();
            assert!(
                file.contains(case.in_file),
                "{flavor} {:?}: {file}",
                case.anchor
            );

            let plan = h
                .engine
                .plan_push(
                    &h.ws,
                    &PushOptions {
                        with_comments: true,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(
                plan.comment_ops
                    .iter()
                    .any(|op| op.contains(&format!("add inline comment on \"{}\"", case.anchor))),
                "{flavor}: the dry run names {:?}: {:?}",
                case.anchor,
                plan.comment_ops
            );

            let outcome = h.push().await.unwrap();
            assert_eq!(
                outcome.comments_added.len(),
                1,
                "{flavor} {:?}",
                case.anchor
            );
            let posted = h.ws.state().page_comments("1001").unwrap();
            let anchor: InlineAnchor =
                serde_json::from_str(posted.last().unwrap().anchor.as_deref().unwrap()).unwrap();
            assert_eq!(anchor.text, case.anchor, "{flavor}: the selection posted");
            assert_eq!(
                wrapped_text(&h.mock.page_body("1001").unwrap()).unwrap(),
                case.anchor,
                "{flavor}: the text the server wrapped"
            );
            assert_eq!(
                h.status("1001").unwrap(),
                PageState::Unchanged,
                "{flavor} {:?}",
                case.anchor
            );
        }
    }
}

#[tokio::test]
async fn inline_anchors_are_refreshed_when_the_body_changes() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page(
        "1001",
        "Onboarding",
        None,
        "<p>Read this during your first week checklist and then ask questions.</p>",
    );
    h.mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    h.ws.state()
        .set_meta(confed_core::sync::MARKS_MODE_KEY, "off")
        .unwrap();
    h.pull().await.unwrap();

    let stored_anchor = |h: &Harness| -> InlineAnchor {
        let record =
            h.ws.state()
                .page_comments("1001")
                .unwrap()
                .into_iter()
                .find(|c| c.kind == "inline")
                .expect("inline comment");
        serde_json::from_str(record.anchor.as_deref().expect("anchor")).expect("anchor json")
    };
    assert!(
        !stored_anchor(&h).orphaned,
        "the anchor starts out attached"
    );

    let moved = h.read("Onboarding.md").unwrap().replace(
        "Read this during your first week checklist and then ask questions.",
        "A new opening line.\n\nLater: first week checklist.",
    );
    h.write("Onboarding.md", &moved).unwrap();
    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                no_fetch: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("pull");
    assert!(
        !stored_anchor(&h).orphaned,
        "moved text is re-anchored, not orphaned"
    );

    h.write(
        "Onboarding.md",
        &h.read("Onboarding.md")
            .unwrap()
            .replace("Later: first week checklist.", "Nothing relevant here."),
    )
    .unwrap();
    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                no_fetch: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("pull");

    let anchor = stored_anchor(&h);
    assert!(anchor.orphaned, "a vanished anchor is flagged");
    assert_eq!(
        anchor.text, "first week checklist",
        "the original text is kept for a human"
    );
}

both_flavors!(
    a_comment_mark_pasted_from_another_page_is_reported_and_left_out,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1002", "B", None, "<p>First.</p><p>Second.</p>");
        h.pull().await.unwrap();
        let pasted =
            "First, with <!--c 77120 Alice: hi-->pasted text<!--/c 77120--> from elsewhere.";
        h.write("B.md", &h.read("B.md").unwrap().replace("First.", pasted))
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
        assert!(
            dry.warnings.iter().any(|w| w.contains("c 77120")),
            "{:?}",
            dry.warnings
        );

        let push = h.push().await.unwrap();
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert!(
            push.warnings.iter().any(|w| w.contains("c 77120")),
            "{:?}",
            push.warnings
        );
        let body = h.mock.page_body("1002").unwrap();
        assert!(
            !body.contains("77120") && body.contains("pasted text"),
            "{body}"
        );
    }
);

both_flavors!(
    a_lost_body_draft_post_is_not_posted_twice,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Teams", None, "<p>The platform team owns it.</p>");
        h.pull().await.unwrap();
        let file = h.read("Teams.md").unwrap().replace(
            "The platform team owns it.",
            "The <!--c new Still the right team?-->platform team<!--/c new--> owns it.",
        );
        h.write("Teams.md", &file).unwrap();

        h.mock.lose_comment_answers(true);
        let opts = PushOptions {
            with_comments: true,
            ..Default::default()
        };
        let first = h.engine.push(&mut h.ws, &opts).await;
        assert!(
            first.is_err() || !first.as_ref().unwrap().failed.is_empty(),
            "{first:?}"
        );
        h.mock.lose_comment_answers(false);

        let outcome = h.push().await.unwrap();
        assert!(
            h.push().await.unwrap().comments_added.is_empty(),
            "posted once"
        );
        let posted = h.mock.list_comments(&PageId::new("1001")).await.unwrap();
        assert_eq!(posted.len(), 1, "posted once, not twice: {posted:?}");
        let id = posted[0].id.as_str();
        assert_eq!(outcome.comments_added, vec![id.to_string()], "{outcome:?}");
        let file = h.read("Teams.md").unwrap();
        assert!(!file.contains("<!--c new"), "{file}");
        assert!(
            file.contains(&format!("platform team<!--/c {id}-->")),
            "{file}"
        );
    }
);

#[tokio::test]
async fn the_dry_run_describes_sidecar_drafts() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock
        .seed_page("1001", "Page", None, "<p>Фраза 2. Фраза 2.</p>");
    let root = h
        .mock
        .seed_comment("1001", "<p>Root.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    let sidecar = h.read(".Page/comments.md").unwrap()
        + &format!(
            "\n<!-- confed:new anchor=\"Фраза 2.\" occurrence=2 -->\nt\n\
         \n<!-- confed:new reply-to={root} -->\nОк.\n"
        );
    h.write(".Page/comments.md", &sidecar).unwrap();

    let plan = h
        .engine
        .plan_push(
            &h.ws,
            &PushOptions {
                with_comments: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        plan.comment_ops.contains(
            &"1001: add inline comment on \"Фраза 2.\", occurrence 2 (comments.md)".to_string()
        ),
        "{:?}",
        plan.comment_ops
    );
    assert!(
        plan.comment_ops
            .contains(&format!("1001: reply to {root} (3 chars)")),
        "{:?}",
        plan.comment_ops
    );
}
