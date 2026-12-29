use confed_converter::ConvertOptions;

pub fn options() -> ConvertOptions {
    ConvertOptions {
        attachment_dir: ".page".into(),
        ..Default::default()
    }
}

pub fn enclose_each(open: &str, texts: &[String], close: &str) -> String {
    texts.iter().flat_map(|text| [open, text, close]).collect()
}

pub fn invisible_removed(storage: &str) -> String {
    let mut text = collapse_spaces(storage);
    loop {
        let before = text.clone();
        for (from, to) in [
            ("<br /> ", "<br />"),
            ("<br/> ", "<br/>"),
            (" </", "</"),
            ("<br /></", "</"),
            ("<br/></", "</"),
            ("<p></p>", ""),
        ] {
            text = text.replace(from, to);
        }
        if text == before {
            return text;
        }
    }
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = if c == '\n' { ' ' } else { c };
        if c == ' ' && out.ends_with(' ') {
            continue;
        }
        out.push(c);
    }
    out
}

pub fn shape(storage: &str) -> String {
    let mut out = String::new();
    let mut rest = storage;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + close];
        let (slash, tag_body) = match tag.strip_prefix('/') {
            Some(rest) => ("/", rest),
            None => ("", tag),
        };
        let name: String = format!(
            "{slash}{}",
            tag_body
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != '/')
                .collect::<String>()
        );
        let named = tag
            .split("ac:name=\"")
            .nth(1)
            .and_then(|r| r.split('"').next());
        let closing = tag.ends_with('/');
        out.push('<');
        out.push_str(&name);
        if let Some(n) = named {
            out.push(' ');
            out.push_str(n);
        }
        if closing {
            out.push('/');
        }
        out.push('>');
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    let mut out = collapse_spaces(&out).replace("> ", ">").replace(" <", "<");
    for tag in ["strong", "em", "code"] {
        out = out.replace(&format!("</{tag}><{tag}>"), "");
    }
    out
}
