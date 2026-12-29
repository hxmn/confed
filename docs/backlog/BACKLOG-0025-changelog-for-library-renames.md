# BACKLOG-0025: Changelog for library renames

Area: Release and distribution.

The next release's changelog must name these renames, which break users of the library
crates (so the minor version goes up); commands and `--json` output are unchanged:

- `confed_api::VersionInfo` is `PageVersion`.
- `confed_api::wire::space_key_from_display_url` is `display_url_space`.
- `confed_cli`'s `Output::from_data` is `from_result`.
- `confed_api::CommentActivity` is gone: it was `ContentActivity` by another name.
- `confed_core::worktree::PageStatus` is `PageStanding`, and `sync::MovedPage` is `RefiledPage`.
- `ApiError` and `ConfedError` no longer repeat their cause when displayed: `full_message`
  gives the whole text. `ConfedError` has a new variant, `Failed`.
- `confed_cli`'s `commands::open::run` and `commands::export::run` are no longer `async`.

`[Unreleased]` stays empty until then: tests check that nothing is newer than the build.
