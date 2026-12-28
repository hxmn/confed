# BACKLOG-0025: Changelog for library renames

Area: Release and distribution.

The next release's changelog must name these renames, which break users of the library
crates (so the minor version goes up); commands and `--json` output are unchanged:

- `confed_api::VersionInfo` is `PageVersion`.
- `confed_api::wire::space_key_from_display_url` is `display_url_space`.
- `confed_cli`'s `Output::from_data` is `from_result`.

`[Unreleased]` stays empty until then: tests check that nothing is newer than the build.
