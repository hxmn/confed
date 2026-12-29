use confed_converter::{markdown_to_storage, markdown_to_storage_patched, storage_to_markdown};
use proptest::prelude::*;

use crate::storage_text::{enclose_each, invisible_removed, options};

fn storage_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            4 => "[a-zA-Z0-9 ]{1,8}",
            2 => "[а-яА-Я ]{1,6}",
            1 => Just("&amp;".to_string()),
            1 => Just("&lt;T&gt;".to_string()),
            1 => Just("&nbsp;".to_string()),
            1 => Just("&mdash;".to_string()),
            1 => Just("C:\\tmp".to_string()),
            1 => Just("*not emphasis*".to_string()),
            1 => Just("_x_".to_string()),
            1 => Just("`tick`".to_string()),
            1 => Just("# hash".to_string()),
            1 => Just("[a](b)".to_string()),
            1 => Just("Note:".to_string()),
            1 => Just("(bar)".to_string()),
            1 => Just("注意：".to_string()),
        ],
        1..6,
    )
    .prop_map(|parts| parts.concat())
}

fn inline() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        6 => storage_text(),
        1 => Just("<br/>".to_string()),
        1 => Just("<br>".to_string()),
        1 => storage_text().prop_map(|t| format!("<code>{t}</code>")),
    ];
    leaf.prop_recursive(4, 24, 4, |inner| {
        let run = prop::collection::vec(inner, 1..4).prop_map(|v| v.concat());
        prop_oneof![
            run.clone().prop_map(|t| format!("<strong>{t}</strong>")),
            run.clone().prop_map(|t| format!("<em>{t}</em>")),
            run.clone().prop_map(|t| format!("<u>{t}</u>")),
            run.prop_map(|t| format!("<span style=\"color: red\">{t}</span>")),
        ]
    })
}

fn inline_run() -> impl Strategy<Value = String> {
    prop::collection::vec(inline(), 1..4).prop_map(|v| v.concat())
}

fn block() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        5 => inline_run().prop_map(|t| format!("<p>{t}</p>")),
        2 => (1u8..=6, inline_run()).prop_map(|(l, t)| format!("<h{l}>{t}</h{l}>")),
        1 => Just("<hr/>".to_string()),
        1 => Just("<p></p>".to_string()),
        1 => storage_text().prop_map(|t| format!(
            "<ac:structured-macro ac:name=\"code\"><ac:plain-text-body><![CDATA[{t}]]></ac:plain-text-body></ac:structured-macro>"
        )),
        1 => storage_text().prop_map(|t| format!(
            "<ac:structured-macro ac:name=\"unknown-macro\"><ac:parameter ac:name=\"x\">{t}</ac:parameter></ac:structured-macro>"
        )),
        1 => prop::collection::vec(inline_run(), 1..3).prop_map(|cells| format!(
            "<table><tbody><tr>{}</tr></tbody></table>",
            enclose_each("<td>", &cells, "</td>")
        )),
    ];
    leaf.prop_recursive(3, 16, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inline_run(), 1..4)
                .prop_map(|items| format!("<ul>{}</ul>", enclose_each("<li>", &items, "</li>"))),
            prop::collection::vec(inline_run(), 1..4)
                .prop_map(|items| format!("<ol>{}</ol>", enclose_each("<li>", &items, "</li>"))),
            prop::collection::vec(inner, 1..3)
                .prop_map(|b| format!("<blockquote>{}</blockquote>", b.concat())),
        ]
    })
}

fn storage_doc() -> impl Strategy<Value = String> {
    prop::collection::vec(block(), 1..6).prop_map(|b| b.concat())
}

fn md_line() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            4 => "[a-zA-Z0-9 ]{1,8}",
            2 => "[а-яА-Я ]{1,6}",
            1 => Just("Vec<T>".to_string()),
            1 => Just("a <b".to_string()),
            1 => Just("</u>".to_string()),
            1 => Just("<br>".to_string()),
            1 => Just("<u>x</u>".to_string()),
            1 => Just("C:\\tmp".to_string()),
            1 => Just("\\<T>".to_string()),
            1 => Just("**bold**".to_string()),
            1 => Just("*em*".to_string()),
            1 => Just("`code`".to_string()),
            1 => Just("&amp;".to_string()),
            1 => Just("R&D".to_string()),
            1 => Just("~~del~~".to_string()),
            1 => Just("[link](https://example.com)".to_string()),
        ],
        1..6,
    )
    .prop_map(|parts| parts.join(" ").trim().to_string())
    .prop_filter("a line has text", |l| !l.is_empty() && l != "<br>")
}

fn md_block() -> impl Strategy<Value = String> {
    prop_oneof![
        5 => md_line(),
        2 => (1usize..=6, md_line().prop_filter("no break", |l| !l.contains("<br>")))
            .prop_map(|(l, t)| format!("{} {t}", "#".repeat(l))),
        2 => prop::collection::vec(md_line(), 1..4)
            .prop_map(|items| enclose_each("- ", &items, "\n")),
        1 => prop::collection::vec(md_line(), 1..3)
            .prop_map(|lines| enclose_each("> ", &lines, "\n")),
        1 => md_line().prop_map(|l| format!("```\n{l}\n```")),
    ]
}

fn md_doc() -> impl Strategy<Value = String> {
    prop::collection::vec(md_block(), 1..6)
        .prop_map(|blocks| format!("{}\n", blocks.join("\n\n").trim_end()))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn generated_storage_renders_with_a_valid_block_map(storage in storage_doc()) {
        let c = storage_to_markdown(&storage, &options()).unwrap();
        c.block_map.validate_spans(&storage).unwrap();
        c.block_map.validate_md_spans().unwrap();
    }

    #[test]
    fn an_unedited_page_patches_to_itself(storage in storage_doc()) {
        let c = storage_to_markdown(&storage, &options()).unwrap();
        let out = markdown_to_storage_patched(&storage, &c.block_map, &c.markdown, &c.markdown, &options())
            .unwrap();
        prop_assert_eq!(out, storage);
    }

    #[test]
    fn an_added_paragraph_can_always_be_pushed(storage in storage_doc()) {
        let c = storage_to_markdown(&storage, &options()).unwrap();
        let edited = format!("{}\nФраза 1.\n", c.markdown);
        let out = markdown_to_storage_patched(&storage, &c.block_map, &c.markdown, &edited, &options());
        let out = out.unwrap();
        prop_assert!(out.contains("Фраза 1."));
    }

    #[test]
    fn rendered_markdown_converts_back(storage in storage_doc()) {
        let c = storage_to_markdown(&storage, &options()).unwrap();
        markdown_to_storage(&c.markdown, &options()).unwrap();
    }

    #[test]
    fn any_markdown_converts(md in md_doc()) {
        markdown_to_storage(&md, &options()).unwrap();
    }

    #[test]
    fn written_storage_is_a_fixed_point(md in md_doc()) {
        let first = markdown_to_storage(&md, &options()).unwrap();
        let down = storage_to_markdown(&first, &options()).unwrap();
        let second = markdown_to_storage(&down.markdown, &options()).unwrap();
        prop_assert_eq!(
            invisible_removed(&second),
            invisible_removed(&first),
            "markdown went down as:\n{}",
            down.markdown
        );
    }
}
