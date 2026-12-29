/// `text` in two at `offset`, a byte offset counted in `text` itself.
pub fn at(text: &str, offset: usize) -> (&str, &str) {
    text.split_at_checked(offset)
        .expect("an offset counted in a text falls between its characters")
}

/// What precedes `tail`, the end of `text`, and that tail.
pub fn tail<'t>(text: &'t str, tail: &str) -> (&'t str, &'t str) {
    at(text, text.len() - tail.len())
}

/// The leading characters that `belong`, and the rest.
pub fn prefix(text: &str, belong: impl Fn(char) -> bool) -> (&str, &str) {
    tail(text, text.trim_start_matches(belong))
}

/// What precedes the trailing characters that `belong`, and those characters.
pub fn suffix(text: &str, belong: impl Fn(char) -> bool) -> (&str, &str) {
    at(text, text.trim_end_matches(belong).len())
}

/// `text` up to the first `mark`, and from it on.
pub fn before<'t>(text: &'t str, mark: &str) -> Option<(&'t str, &'t str)> {
    Some(at(text, text.find(mark)?))
}

/// `text` through the end of the first `mark`, and what follows.
pub fn through<'t>(text: &'t str, mark: &str) -> Option<(&'t str, &'t str)> {
    Some(at(text, text.find(mark)? + mark.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_parts_make_the_text() {
        assert_eq!(prefix("``код`", |c| c == '`'), ("``", "код`"));
        assert_eq!(suffix("код  ", |c| c == ' '), ("код", "  "));
        assert_eq!(before("код -->", "-->"), Some(("код ", "-->")));
        assert_eq!(through("код --> x", "-->"), Some(("код -->", " x")));
        assert_eq!(before("код", "-->"), None);
        assert_eq!(prefix("", |_| true), ("", ""));
    }
}
