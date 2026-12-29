use confed_converter::{
    markdown_to_storage, markdown_to_storage_patched, pretty, storage_fragment_to_markdown,
    storage_to_markdown, BlockKind, ConvertError, ConvertOptions,
};

use crate::corpus;
#[test]
fn preserved_fences_survive_markdown_to_storage() {
    let mut checked = 0usize;
    for f in corpus::load().unwrap() {
        let c = storage_to_markdown(&f.storage, &corpus::options()).unwrap();
        for (i, b) in c.block_map.blocks.iter().enumerate() {
            if b.kind != BlockKind::Preserved {
                continue;
            }
            let md = c.block_map.block_markdown(i, &c.markdown).unwrap();
            let out = markdown_to_storage(&md, &corpus::options())
                .unwrap_or_else(|e| panic!("{} block {i}: {e}", f.name));
            let raw = &f.storage[b.storage_span.0..b.storage_span.1];
            assert_eq!(
                out,
                pretty::format(raw),
                "{}: preserved block {i} was rewritten",
                f.name
            );
            assert_eq!(
                pretty::minify(&out),
                pretty::minify(raw),
                "{}: preserved block {i} did not survive",
                f.name
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 8,
        "corpus should exercise preserved blocks; saw {checked}"
    );
}

#[test]
fn markdown_rendering_is_idempotent() {
    for f in corpus::load().unwrap() {
        let first = storage_to_markdown(&f.storage, &corpus::options()).unwrap();
        let regenerated = markdown_to_storage(&first.markdown, &corpus::options())
            .unwrap_or_else(|e| panic!("{}: {e}", f.name));
        let second = storage_to_markdown(&regenerated, &corpus::options())
            .unwrap_or_else(|e| panic!("{} (second pass): {e}", f.name));
        assert_eq!(
            first.markdown, second.markdown,
            "{}: rendering is not a fixed point\n--- regenerated storage ---\n{}",
            f.name, regenerated
        );
    }
}

#[test]
fn generated_storage_is_always_well_formed() {
    for f in corpus::load().unwrap() {
        let c = storage_to_markdown(&f.storage, &corpus::options()).unwrap();
        markdown_to_storage(&c.markdown, &corpus::options())
            .unwrap_or_else(|e| panic!("{}: {e}", f.name));
    }
}

#[test]
fn a_corrupted_fence_is_refused_with_the_offending_line() {
    let md = "intro paragraph\n\nsecond paragraph\n\n```confluence\n<ac:structured-macro ac:name=\"jira\">\n```\n";
    match markdown_to_storage(md, &ConvertOptions::default()) {
        Err(ConvertError::InvalidPreservedBlock { line, detail }) => {
            assert_eq!(line, 5, "should point at the fence opener");
            assert_ne!(detail, "");
        }
        other => panic!("expected InvalidPreservedBlock, got {other:?}"),
    }
}

#[test]
fn an_edited_but_still_valid_fence_is_accepted() {
    let md = "```confluence\n<ac:structured-macro ac:name=\"jira\"><ac:parameter ac:name=\"key\">PROJ-999</ac:parameter></ac:structured-macro>\n```\n";
    let out = markdown_to_storage(md, &ConvertOptions::default()).unwrap();
    assert!(out.contains("PROJ-999"), "{out}");
}

#[test]
fn deleting_a_fence_deletes_the_macro() {
    let f = corpus::load()
        .unwrap()
        .into_iter()
        .find(|f| f.name == "23-unknown-macros")
        .expect("fixture");
    let c = storage_to_markdown(&f.storage, &corpus::options()).unwrap();
    let victim = c
        .block_map
        .blocks
        .iter()
        .position(|b| b.kind == BlockKind::Preserved)
        .unwrap();
    let mut new_md = String::new();
    for (i, b) in c.block_map.blocks.iter().enumerate() {
        if i == victim {
            continue;
        }
        new_md.push_str(&corpus::block_text(&c.markdown, b));
    }
    let out = markdown_to_storage_patched(
        &f.storage,
        &c.block_map,
        &c.markdown,
        &new_md,
        &corpus::options(),
    )
    .unwrap();
    let raw = &f.storage
        [c.block_map.blocks[victim].storage_span.0..c.block_map.blocks[victim].storage_span.1];
    assert!(!out.contains(raw), "the deleted macro is still there");
}

#[test]
fn comment_fragments_render_without_options() {
    let out =
        storage_fragment_to_markdown("<p>Looks good to me, <strong>ship it</strong>.</p>").unwrap();
    assert_eq!(out, "Looks good to me, **ship it**.\n");
}

#[test]
fn an_edited_note_panel_stays_a_note_panel() {
    let storage = "<ac:structured-macro ac:name=\"note\"><ac:rich-text-body><p>Mind the gap.</p></ac:rich-text-body></ac:structured-macro>\
                   <ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>Good to know.</p></ac:rich-text-body></ac:structured-macro>";
    let c = storage_to_markdown(storage, &corpus::options()).unwrap();
    assert!(
        c.markdown.contains("> [!IMPORTANT]\n> Mind the gap."),
        "{}",
        c.markdown
    );
    assert!(
        c.markdown.contains("> [!NOTE]\n> Good to know."),
        "{}",
        c.markdown
    );

    let edited = c.markdown.replace("Mind the gap.", "Mind the step.");
    let out = markdown_to_storage_patched(
        storage,
        &c.block_map,
        &c.markdown,
        &edited,
        &corpus::options(),
    )
    .unwrap();
    assert!(
        out.contains("ac:name=\"note\"") && out.contains("Mind the step."),
        "{out}"
    );
    assert!(out.contains("ac:name=\"info\""), "{out}");
}
