#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum"]
# ///
"""Check the repository against the parts of docs/CONVENTIONS.md a script can judge."""

import re
import sys
from collections.abc import Iterator
from pathlib import Path

from plumbum import local

ROOT = Path(__file__).resolve().parent.parent
git = local["git"]["-C", str(ROOT)]

PREFIXES = ("is_", "has_", "as_", "to_", "into_", "from_", "with_", "on_", "try_", "set_")
SUFFIXES = ("_mut", "_ref", "_unchecked")
ARCHIVES = {
    "adrs": {"obsolete"}, "plans": {"obsolete"}, "scenarios": {"obsolete"},
    "backlog": {"done", "rejected"}, "choices": {"done"},
}
CHOICE_PARTS = ("Status: ", "Question: ", "Options: ", "Chosen: ", "If changed: ")
VAGUE = {"util", "utils", "helper", "helpers", "common", "misc", "data", "info", "manager"}
# Terms docs/TERMS.md defines that hold a vague word.
VAGUE_TERMS = ("data center", "c data")
WORD_LIMIT = 4
# Doc comments on private functions and items. Lower it as they go; never raise it.
PRIVATE_DOCS = 880
ERROR_MESSAGE = re.compile(
    r'(?:#\[error\(|ConfedError::(?:usage|state|Other|usage_with_hint|state_with_hint)\()'
    r'\s*(?:format!\(\s*)?"((?!Confluence)(?:[^"\\]|\\.|\\\n)*)"'
)
TARGETS = (
    (
        "setup build format lint test test-all e2e e2e-all pre-commit pre-push pre-release run "
        "install docs docs-build"
    ).split()
)
NUMBERED = {
    "adrs": "ADR", "specs": "SPEC", "plans": "PLAN", "scenarios": "SCENARIO", "backlog": "BACKLOG",
    "choices": "CHOICE",
}
COMMIT = re.compile(
    r"(build|chore|ci|docs|feat|fix|perf|refactor|release|revert|style|test)(\([\w./-]+\))?!?: \S"
)
LINK = re.compile(r"\((?:(ADR|SPEC)-(\d{4})(?:#([a-z]\d+))?|https://\S+)\)$")
STRING = re.compile(r'b?r(#+)".*?"\1|b?r"[^"]*"|b?"(?:\\.|[^"\\])*"|b?\'(?:\\.|[^\\\'])\'', re.S)
LEXEME = re.compile(STRING.pattern + r"|//[^\n]*|/\*.*?\*/", re.S)
ITEM = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))? )?(?:default |async |const |unsafe )*"
    r"(fn|struct|enum|const|static|mod|type|trait) (?:mut )?(\w+)", re.M,
)


def main() -> int:
    files = [f for f in git("ls-files", "-co", "--exclude-standard").splitlines() if (ROOT / f).is_file()]
    problems = [
        *check_rust([f for f in files if f.endswith(".rs")]),
        *check_backlog(files),
        *check_docs(files),
        *check_makefile(),
        *check_tests(files),
        *check_toolchain(files),
        *check_scripts(files),
        *check_commits(),
    ]
    print("\n".join(problems) or "conventions: ok")
    return 1 if problems else 0


def words(name: str) -> list[str]:
    if "_" in name or name.islower() or name.isupper():
        name = name.lower().removeprefix("r#")
        name = re.sub(r"^scenario_\d{4}_", "", name)
        name = next((name.removeprefix(p) for p in PREFIXES if name.startswith(p)), name)
        name = next((name.removesuffix(s) for s in SUFFIXES if name.endswith(s)), name)
        return [w for w in name.split("_") if w]
    return [w.lower() for w in re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z0-9]+", name)]


def is_vague(parts: list[str]) -> bool:
    phrase = " ".join(parts)
    for term in VAGUE_TERMS:
        phrase = phrase.replace(term, "")
    return bool(VAGUE & set(phrase.split()))


def blank(match: re.Match[str]) -> str:
    """The match with everything but its line breaks replaced, so offsets hold."""
    return re.sub(r"[^\n]", " ", match[0])


def closing(code: str, start: int) -> int:
    """The offset just past the bracket that closes the one at `start`."""
    depth = 0
    for at in range(start, len(code)):
        depth += (code[at] in "([{") - (code[at] in ")]}")
        if depth == 0:
            return at + 1
    return len(code)


def top_level(code: str) -> str:
    """The code with everything inside brackets blanked."""
    out, depth = [], 0
    for char in code:
        depth -= char in ")]}"
        out.append(char if depth == 0 or char == "\n" else " ")
        depth += char in "([{"
    return "".join(out)


def names(code: str) -> Iterator[tuple[str, str, int]]:
    """Every declared name, with its kind and offset."""
    for item in ITEM.finditer(code):
        kind, name = item.groups()
        attributes = code[code.rfind("}", 0, item.start()) + 1 : item.start()]
        if kind == "fn" and re.search(r"#\[(tokio::)?test\b[^\n]*(\s*#\[[^\n]*)*\s*$", attributes):
            continue
        yield kind, name, item.start(2)
        if kind not in ("fn", "struct", "enum"):
            continue
        opening = re.compile(r"\(" if kind == "fn" else r"[{;(]").search(code, item.end())
        if not opening or opening[0] == ";" or (kind == "struct" and opening[0] == "("):
            continue
        begin, end = opening.end(), closing(code, opening.start()) - 1
        inner = top_level(code[begin:end])
        pattern = r"(?:^|,)\s*(?:pub\s*)?(?:mut )?(\w+)\s*:(?!:)"
        part = "parameter" if kind == "fn" else "field"
        if kind == "enum":
            pattern, part = r"(?:^|,|\])\s*([A-Z]\w*)", "variant"
        for match in re.finditer(pattern, re.sub(r"\([^)]*\)", blank, inner)):
            yield part, match[1], begin + match.start(1)


def check_rust(files: list[str]) -> Iterator[str]:
    private_docs = 0
    entries = {p.name[:8].rstrip("-"): p.read_text() for p in (ROOT / "docs/adrs").glob("ADR-*")}
    entries |= {p.name[:9]: p.read_text() for p in (ROOT / "docs/specs").glob("SPEC-*")}
    for file in files:
        text = (ROOT / file).read_text()
        comments = [m for m in LEXEME.finditer(text) if m[0].startswith(("//", "/*"))]
        previous = -2
        for comment in comments:
            if re.match(r"//[/!]|/\*[*!]", comment[0]):
                continue
            line = text.count("\n", 0, comment.start()) + 1
            safety = comment[0].startswith("// SAFETY:")
            link = LINK.search(comment[0])
            if line == previous + 1 and not safety:
                yield f"{file}:{line}: a comment is one line (rule 7)"
            elif not safety and not link:
                yield f"{file}:{line}: a comment links to an ADR, a spec or an issue (rule 7)"
            elif link and link[1]:
                document = f"{link[1]}-{link[2]}"
                anchor = f"### {link[3].upper()}\n" if link[3] else ""
                if document not in entries or anchor not in entries[document]:
                    yield f"{file}:{line}: {link[0]} does not exist (rule 7)"
            previous = line
        for number, line in enumerate(text.splitlines(), 1):
            if re.search(r"#\[ignore\b(?! = \"slow\"\])", line) and not line.lstrip().startswith("//"):
                yield f"{file}:{number}: ignored for a reason other than \"slow\" (rule 63)"
            if re.match(r"\s*//[/!] ```.*\bignore\b", line):
                yield f"{file}:{number}: a doc example is `no_run` or `text`, never `ignore` (rule 64)"
            if re.match(r"\s*#!?\[allow\(", line):
                yield f"{file}:{number}: suppress with #[expect] (rule 49)"
            if re.match(r"#!\[(warn|deny|forbid|allow|expect)\(", line):
                yield f"{file}:{number}: lint levels live in Cargo.toml (rule 46)"
        code = LEXEME.sub(blank, text)
        for match in re.finditer(r"\bunsafe\s*\{", code):
            before = text[: match.start()].rstrip().rsplit("\n", 2)[-2:]
            if not any("// SAFETY:" in line for line in before):
                line = text.count("\n", 0, match.start()) + 1
                yield f"{file}:{line}: unsafe without a SAFETY comment (rule 7)"
        for match in ERROR_MESSAGE.finditer(text):
            if match[1].endswith(".") or re.match(r"[A-Z][a-z]", match[1]):
                line = text.count("\n", 0, match.start()) + 1
                yield f"{file}:{line}: an error message is lowercase without a period (rule 44)"
        for kind, name, at in names(code):
            line = code.count("\n", 0, at) + 1
            parts = words(name)
            if len(parts) > WORD_LIMIT:
                yield f"{file}:{line}: {kind} `{name}` has {len(parts)} words (rule 2)"
            if kind not in ("parameter", "field") and is_vague(parts):
                yield f"{file}:{line}: {kind} `{name}` uses a vague word (rule 4)"
        for match in re.finditer(r"\bfn (test_\w+)", code):
            line = code.count("\n", 0, match.start()) + 1
            yield f"{file}:{line}: `{match[1]}` has a test_ prefix (rule 5)"
        private_docs += len(
            re.findall(
                r"^[ \t]*///[^\n]*\n(?:[ \t]*#\[[^\n]*\]\n)*"
                r"[ \t]*(?:async |const |unsafe )*(?:fn|struct|enum|const|static|type|trait|mod) ",
                re.sub(r"^pub trait .*?^\}", "", text, flags=re.M | re.S), re.M,
            )
        )
    if private_docs > PRIVATE_DOCS:
        yield f"{private_docs} doc comments on private items, {PRIVATE_DOCS} allowed (rule 7)"


def check_backlog(files: list[str]) -> Iterator[str]:
    for file in files:
        if not re.search(r"\.(rs|py|toml|yml)$|Makefile$", file) or file == "scripts/check_conventions.py":
            continue
        for number, line in enumerate((ROOT / file).read_text().splitlines(), 1):
            if re.search(r"(#|//).*\b(TODO|FIXME)\b", line):
                yield f"{file}:{number}: TODO and FIXME go in docs/backlog (rule 39)"


def check_docs(files: list[str]) -> Iterator[str]:
    for required in ("docs/TERMS.md", "docs/CONVENTIONS.md"):
        if required not in files:
            yield f"{required} is missing"
    if "docs/CONVENTIONS.md" not in (ROOT / "AGENTS.md").read_text():
        yield "AGENTS.md does not refer to docs/CONVENTIONS.md"
    seen: dict[str, str] = {}
    for file in files:
        parts = file.split("/")
        if parts[0] != "docs" or len(parts) < 3 or parts[1] not in NUMBERED or parts[-1] == "README.md":
            continue
        kind = NUMBERED[parts[1]]
        folders = [f for f in parts[2:-1] if f not in ARCHIVES.get(parts[1], ())]
        if parts[1] == "backlog" and folders:
            kind += "-" + re.escape(folders.pop(0).upper())
        if folders:
            yield f"{file}: {folders[0]}/ is not a folder docs/{parts[1]} has (rules 33-41)"
        match = re.fullmatch(rf"({kind}-(?!0000)\d{{4}})-[a-z0-9]+(-[a-z0-9]+)*\.md", parts[-1])
        if not match:
            yield f"{file}: not named {kind}-0000-summary.md (rules 33-41)"
        elif match[1] in seen:
            yield f"{file}: {match[1]} is taken by {seen[match[1]]} (rule 40)"
        else:
            seen[match[1]] = file
        if parts[1] == "choices":
            yield from check_choice(file)
    for file in files:
        if not file.endswith(".md") or not file.startswith(("docs/", "README", "AGENTS")):
            continue
        prose = re.sub(r"```.*?```|`[^`\n]*`", "", (ROOT / file).read_text(), flags=re.S)
        for link in re.findall(r"\]\((?!https?:|mailto:|#|<)([^)#\s]+)", prose):
            if not ((ROOT / file).parent / link).exists():
                yield f"{file}: links to {link}, which does not exist"


def check_choice(file: str) -> Iterator[str]:
    text = (ROOT / file).read_text()
    for part in CHOICE_PARTS:
        if not re.search(rf"^{part}", text, re.M):
            yield f"{file}: no `{part.strip()}` line (rule 41)"
    status = re.search(r"^Status: (\w+)", text, re.M)
    if status and status[1] not in ("pending", "accepted", "changed"):
        yield f"{file}: `{status[1]}` is not a status (rule 41)"
    if status and (status[1] == "accepted") != ("/done/" in file):
        yield f"{file}: accepted choices, and only those, are in docs/choices/done (rule 41)"


def check_makefile() -> Iterator[str]:
    text = (ROOT / "Makefile").read_text()
    targets = set(re.findall(r"^([a-z][\w-]*):(?!=)", text, re.M))
    phony = set(re.sub(r"\\\n", " ", text).split(".PHONY:", 1)[-1].split("\n", 1)[0].split())
    for target in TARGETS:
        if target not in targets:
            yield f"Makefile: no `{target}` target (rules 12-26)"
    for target in sorted(targets - phony):
        yield f"Makefile: `{target}` is not .PHONY (rule 28)"


def check_tests(files: list[str]) -> Iterator[str]:
    scenarios = {f.split("/")[-1][9:13] for f in files if f.startswith("docs/scenarios/SCENARIO-")}
    for file in files:
        match = re.fullmatch(r"(crates/[^/]+/tests)/(.+)\.rs", file)
        if not match:
            continue
        if not match[2].startswith("e2e/"):
            yield f"{file}: end-to-end tests live in tests/e2e/ (rule 62)"
            continue
        module = match[2].removeprefix("e2e/")
        if module == "main":
            continue
        parent, _, name = module.rpartition("/")
        declaring = ROOT / match[1] / "e2e" / (f"{parent}.rs" if parent else "main.rs")
        if not re.search(rf"^mod {name};$", declaring.read_text(), re.M):
            yield f"{file}: not declared in {declaring.name} (rule 62)"
        scenario = re.match(r"scenario_(\d{4})_", module)
        if scenario and scenario[1] not in scenarios:
            yield f"{file}: no docs/scenarios/SCENARIO-{scenario[1]} (rule 62)"


def check_toolchain(files: list[str]) -> Iterator[str]:
    toolchain = (ROOT / "rust-toolchain.toml").read_text()
    if not re.search(r'^channel = "\d+\.\d+\.\d+"$', toolchain, re.M):
        yield "rust-toolchain.toml: the channel is an exact version (rule 52)"
    for file in files:
        if file.split("/")[-1] in ("rustfmt.toml", ".rustfmt.toml"):
            yield f"{file}: formatting is default rustfmt (rule 51)"
        if re.fullmatch(r"crates/[^/]+/Cargo.toml", file):
            if not re.search(r"^\[lints\]\nworkspace = true$", (ROOT / file).read_text(), re.M):
                yield f"{file}: does not inherit the workspace lints (rule 46)"


def check_scripts(files: list[str]) -> Iterator[str]:
    for file in files:
        if not file.startswith("scripts/"):
            continue
        text = (ROOT / file).read_text()
        for wanted in ("#!/usr/bin/env -S uv run --script\n# /// script\n", '">=3.15"', "plumbum"):
            if wanted not in text:
                yield f"{file}: no {wanted.splitlines()[0]} (rule 31)"


def check_commits() -> Iterator[str]:
    """Commits not pushed yet: history that is out is left as it is."""
    status, base, _ = git["rev-parse", "--verify", "-q", "origin/main"].run(retcode=None)
    if status:
        return
    for line in git("log", "--format=%h %p%x09%s", f"{base.strip()}..HEAD").splitlines():
        hashes, subject = line.split("\t", 1)
        commit, *parents = hashes.split()
        if len(parents) > 1:
            yield f"{commit}: a merge commit (rule 10)"
        elif not COMMIT.match(subject) or len(subject) > 72:
            yield f"{commit}: `{subject}` is not a short Conventional Commit (rules 8-9)"


if __name__ == "__main__":
    sys.exit(main())
