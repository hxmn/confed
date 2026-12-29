use confed_converter::{markdown_to_storage, pretty, storage_to_markdown, BlockKind, MAX_DEPTH};

use crate::storage_text::options;

fn nested(open: &str, close: &str, depth: usize, inner: &str) -> String {
    format!("{}{inner}{}", open.repeat(depth), close.repeat(depth))
}

#[test]
fn deeply_nested_storage_is_preserved_rather_than_overflowing() {
    for deep in [
        nested("<div>", "</div>", 50_000, "<p>Фраза 1.</p>"),
        nested("<ul><li>", "</li></ul>", 20_000, "item"),
        format!("<p>{}</p>", nested("<strong>", "</strong>", 50_000, "bold")),
        format!(
            "<table><tbody><tr><td>{}</td></tr></tbody></table>",
            nested("<div>", "</div>", 5_000, "x")
        ),
    ] {
        let storage = format!("<p>Before.</p>{deep}<p>After.</p>");
        let c = storage_to_markdown(&storage, &options()).unwrap();
        let kinds: Vec<BlockKind> = c.block_map.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            [
                BlockKind::Paragraph,
                BlockKind::Preserved,
                BlockKind::Paragraph
            ]
        );
        assert!(c.markdown.starts_with("Before.\n"), "{}", &c.markdown[..80]);
        assert!(c.markdown.trim_end().ends_with("After."));

        let fence = c.block_map.block_markdown(1, &c.markdown).unwrap();
        let back = markdown_to_storage(&fence, &options()).unwrap();
        assert_eq!(
            pretty::minify(&back),
            pretty::minify(&deep),
            "kept byte for byte"
        );
    }
}

#[test]
fn nesting_up_to_the_limit_still_renders() {
    let lists = nested("<ul><li>", "</li></ul>", MAX_DEPTH / 2 - 1, "item");
    let c = storage_to_markdown(&lists, &options()).unwrap();
    assert_eq!(c.block_map.blocks[0].kind, BlockKind::List);

    let bold = format!(
        "<p>{}</p>",
        nested("<strong>", "</strong>", MAX_DEPTH - 2, "bold")
    );
    let c = storage_to_markdown(&bold, &options()).unwrap();
    assert_eq!(c.block_map.blocks[0].kind, BlockKind::Paragraph);
}

#[test]
fn deeply_nested_markdown_is_refused_with_its_line() {
    let mut lists = String::new();
    for i in 0..5_000 {
        lists.push_str(&"  ".repeat(i));
        lists.push_str("- x\n");
    }
    for deep in [
        format!("{}x\n", "> ".repeat(50_000)),
        lists,
        format!("{}x{}\n", "*a ".repeat(20_000), " a*".repeat(20_000)),
    ] {
        let md = format!("Fine.\n\n{deep}");
        let err = markdown_to_storage(&md, &options())
            .unwrap_err()
            .to_string();
        assert!(err.contains("line 3"), "{err}");
        assert!(err.contains("levels deep"), "{err}");
    }

    let quotes = format!("{}x\n", "> ".repeat(MAX_DEPTH / 2));
    assert!(
        markdown_to_storage(&quotes, &options()).is_ok(),
        "within the limit"
    );
}

#[test]
fn many_lines_of_unclosed_block_tags_convert() {
    for count in [200, 5_000] {
        let md = "<div>\n".repeat(count);
        let storage = markdown_to_storage(&md, &options()).unwrap();
        assert_eq!(
            storage.matches("&lt;div&gt;").count(),
            count,
            "every tag kept as text"
        );
    }
}

#[test]
fn deeply_nested_details_are_refused() {
    let nested = |n: usize| {
        format!(
            "{}x\n{}",
            "<details><summary>s</summary>\n".repeat(n),
            "</details>\n".repeat(n)
        )
    };
    let err = markdown_to_storage(&nested(5_000), &options())
        .unwrap_err()
        .to_string();
    assert!(err.contains("levels deep"), "{err}");
    assert!(markdown_to_storage(&nested(3), &options()).is_ok());
}
