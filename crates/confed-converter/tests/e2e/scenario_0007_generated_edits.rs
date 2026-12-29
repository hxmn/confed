use confed_converter::{markdown_to_storage, markdown_to_storage_patched, storage_to_markdown};
use proptest::prelude::*;

use crate::storage_text::{enclose_each, options, shape};

fn edge_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            4 => "[a-z]{1,6}",
            1 => Just("Note:".to_string()),
            1 => Just("(bar)".to_string()),
            1 => Just("注意：".to_string()),
            1 => Just("请阅读".to_string()),
            1 => Just("Фраза".to_string()),
            1 => Just("x, y".to_string()),
        ],
        1..4,
    )
    .prop_map(|parts| parts.join(" "))
}

fn edge_inline() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            3 => edge_text(),
            2 => edge_text().prop_map(|t| format!("<strong>{t}</strong>")),
            2 => edge_text().prop_map(|t| format!("<em>{t}</em>")),
            1 => edge_text().prop_map(|t| format!("<code>{t}</code>")),
        ],
        1..4,
    )
    .prop_map(|parts| parts.concat())
}

fn edge_block() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => edge_inline().prop_map(|t| format!("<p>{t}</p>")),
        2 => (1u8..=4, edge_text(), any::<bool>()).prop_map(|(l, t, hash)| {
            let t = if hash { format!("{t} #") } else { t };
            format!("<h{l}>{t}</h{l}>")
        }),
        2 => (prop::collection::vec(edge_inline(), 1..3), any::<bool>()).prop_map(|(items, boxed)| {
            let items: String = items
                .iter()
                .enumerate()
                .map(|(i, t)| if boxed && i == 0 { format!("<li>[x] {t}</li>") } else { format!("<li>{t}</li>") })
                .collect();
            format!("<ul>{items}</ul>")
        }),
        1 => prop::collection::vec(edge_inline(), 1..3)
            .prop_map(|items| format!("<ol>{}</ol>", enclose_each("<li>", &items, "</li>"))),
        1 => (edge_text(), any::<bool>()).prop_map(|(t, titled)| {
            let title = if titled { "<ac:parameter ac:name=\"title\">Heads up</ac:parameter>" } else { "" };
            format!(
                "<ac:structured-macro ac:name=\"info\">{title}<ac:rich-text-body><p><strong>{t}</strong></p></ac:rich-text-body></ac:structured-macro>"
            )
        }),
        1 => (edge_text(), edge_inline(), edge_inline()).prop_map(|(h, a, b)| format!(
            "<table><tbody><tr><th><p>{h}</p></th><th><p>{h}</p></th></tr><tr><td><p>{a}</p></td><td><p>{b}</p></td></tr></tbody></table>"
        )),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn an_edited_block_keeps_its_text_and_its_elements(block in edge_block()) {
        let c = storage_to_markdown(&block, &options()).unwrap();
        let back = markdown_to_storage(&c.markdown, &options()).unwrap();
        prop_assert_eq!(shape(&back), shape(&block), "markdown:\n{}", c.markdown);
    }

    #[test]
    fn editing_one_block_keeps_the_others_byte_for_byte(
        blocks in prop::collection::vec(edge_block(), 2..5),
        which in any::<prop::sample::Index>(),
    ) {
        let storage = blocks.concat();
        let c = storage_to_markdown(&storage, &options()).unwrap();
        let edit = which.index(c.block_map.blocks.len());
        let (start, end) = c.block_map.blocks[edit].md_span;
        let lines: Vec<&str> = c.markdown.split_inclusive('\n').collect();
        let mut edited = String::new();
        for (i, line) in lines.iter().enumerate() {
            if i == start && start < end && !line.trim().is_empty() && !line.starts_with("```") {
                edited.push_str(line.trim_end_matches('\n'));
                edited.push_str(" zz\n");
            } else {
                edited.push_str(line);
            }
        }
        let out = markdown_to_storage_patched(&storage, &c.block_map, &c.markdown, &edited, &options()).unwrap();
        for (i, block) in c.block_map.blocks.iter().enumerate() {
            if i != edit {
                let raw = &storage[block.storage_span.0..block.storage_span.1];
                prop_assert!(out.contains(raw), "block {} changed:\n{}\n--- out ---\n{}", i, raw, out);
            }
        }
    }
}
