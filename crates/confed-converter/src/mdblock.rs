use comrak::nodes::AstNode;
use comrak::{parse_document, Arena, Options};

pub fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.table = true;
    o.extension.strikethrough = true;
    o.extension.tasklist = true;
    // A bare address is text, as Confluence stores it (ADR-0021#d23)
    o.extension.autolink = false;
    o.extension.alerts = true;
    o
}

// The renderer must give a block the same lines (ADR-0021#d1)
pub fn split_blocks(markdown: &str) -> Vec<(usize, usize)> {
    let total = line_count(markdown);
    if total == 0 {
        return Vec::new();
    }
    let arena = Arena::new();
    let root = parse_document(&arena, markdown, &options());
    let mut starts: Vec<usize> = groups(root, markdown)
        .iter()
        .filter_map(|group| group.first())
        .map(|block| block.data.borrow().sourcepos.start.line.saturating_sub(1))
        .collect();
    let Some(first) = starts.first_mut() else {
        return Vec::new();
    };
    *first = 0;
    starts.dedup();
    (0..starts.len())
        .map(|i| (starts[i], starts.get(i + 1).copied().unwrap_or(total)))
        .collect()
}

// A blank line ends an HTML block, so the rest is gathered (ADR-0021#d12)
pub fn groups<'a>(root: &'a AstNode<'a>, markdown: &str) -> Vec<Vec<&'a AstNode<'a>>> {
    let lines: Vec<&str> = markdown.lines().collect();
    let text_of = |node: &'a AstNode<'a>| -> String {
        let pos = node.data.borrow().sourcepos;
        let (start, end) = (
            pos.start.line.saturating_sub(1),
            pos.end.line.min(lines.len()),
        );
        lines
            .get(start..end)
            .map(|l| l.join("\n"))
            .unwrap_or_default()
    };
    let mut out: Vec<Vec<&'a AstNode<'a>>> = Vec::new();
    let mut unclosed = 0usize;
    for child in root.children() {
        let is_html = matches!(
            child.data.borrow().value,
            comrak::nodes::NodeValue::HtmlBlock(_)
        );
        let text = text_of(child);
        let opened = text.matches("<details").count();
        let closed = text.matches("</details>").count();
        match out.last_mut() {
            Some(group) if unclosed > 0 => {
                group.push(child);
                unclosed = (unclosed + opened).saturating_sub(closed);
            }
            _ => {
                out.push(vec![child]);
                if is_html && text.trim_start().starts_with("<details") {
                    unclosed = opened.saturating_sub(closed);
                }
            }
        }
    }
    out
}

pub fn group_text<'a>(group: &[&'a AstNode<'a>], markdown: &str) -> String {
    let (Some(first), Some(last)) = (group.first(), group.last()) else {
        return String::new();
    };
    let first = first.data.borrow().sourcepos.start.line.saturating_sub(1);
    let last = last.data.borrow().sourcepos.end.line;
    markdown
        .lines()
        .skip(first)
        .take(last.saturating_sub(first))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse<'a>(arena: &'a Arena<'a>, markdown: &str) -> &'a AstNode<'a> {
    parse_document(arena, markdown, &options())
}

pub fn line_count(text: &str) -> usize {
    text.split_inclusive('\n').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_contiguous_and_cover_the_document() {
        let md = "# Title\n\npara one\n\n- a\n- b\n";
        assert_eq!(split_blocks(md), vec![(0, 2), (2, 4), (4, 6)]);
    }

    #[test]
    fn fenced_blocks_with_blank_lines_stay_whole() {
        let md = "```rust\nfn a() {\n\n}\n```\n\nafter\n";
        assert_eq!(split_blocks(md), vec![(0, 6), (6, 7)]);
    }

    #[test]
    fn alerts_are_one_block() {
        let md = "> [!NOTE]\n> **T**\n>\n> body\n\nafter\n";
        assert_eq!(split_blocks(md), vec![(0, 5), (5, 6)]);
    }

    #[test]
    fn tables_are_one_block() {
        let md = "| a | b |\n| --- | --- |\n| 1 | 2 |\n\nafter\n";
        assert_eq!(split_blocks(md), vec![(0, 4), (4, 5)]);
    }

    #[test]
    fn alternating_bullets_keep_adjacent_lists_apart() {
        assert_eq!(split_blocks("- a\n\n* b\n"), vec![(0, 2), (2, 3)]);
        assert_eq!(split_blocks("- a\n\n- b\n"), vec![(0, 3)]);
    }

    #[test]
    fn empty_input_has_no_blocks() {
        assert_eq!(split_blocks(""), Vec::<(usize, usize)>::new());
    }

    #[test]
    fn details_with_blank_lines_inside_is_one_block() {
        let md =
            "<details><summary>T</summary>\n\none\n\ntwo\n\n- x\n\nthree\n\n</details>\n\nafter\n";
        assert_eq!(split_blocks(md), vec![(0, 12), (12, 13)]);
    }

    #[test]
    fn details_html_block_is_one_block() {
        let md = "<details><summary>T</summary>\nbody\n</details>\n\nafter\n";
        assert_eq!(split_blocks(md), vec![(0, 4), (4, 5)]);
    }
}
