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
VAGUE = {"util", "utils", "helper", "helpers", "common", "misc", "data", "info", "manager"}
# Terms docs/TERMS.md defines that hold a vague word.
VAGUE_TERMS = ("data center", "c data")
WORD_LIMIT = 4
# Doc comments on items with no `pub`: the methods of public traits. Never raise it for others.
PRIVATE_DOCS = 70
TARGETS = (
    "setup build format lint test test-all e2e e2e-all check run install docs docs-build".split()
)
NUMBERED = {
    "adrs": "ADR", "specs": "SPEC", "plans": "PLAN", "scenarios": "SCENARIO", "backlog": "BACKLOG",
}
COMMIT = re.compile(
    r"(build|chore|ci|docs|feat|fix|perf|refactor|release|revert|style|test)(\([\w./-]+\))?!?: \S"
)
LINK = re.compile(r"\((?:(ADR|SPEC)-(\d{4})(?:#([a-z]\d+)| §[\d.]+)?|https://\S+)\)$")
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
        *check_makefile(files),
        *check_scenarios(files),
        *check_scripts(files),
        *check_commits(),
    ]
    print("\n".join(problems) or "conventions: ok")
    return 1 if problems else 0


def words(name: str) -> list[str]:
    if "_" in name or name.islower() or name.isupper():
        name = name.lower().removeprefix("r#")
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
        before = max(code.rfind("}", 0, item.start()), code.rfind(";", 0, item.start()))
        if kind == "fn" and re.search(r"#\[(tokio::)?test\b", code[before + 1 : item.start()]):
            continue
        if kind == "mod" and re.match(r"scenario_\d{4}_", name):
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
        code = LEXEME.sub(blank, text)
        for match in re.finditer(r"\bunsafe\s*\{", code):
            before = text[: match.start()].rstrip().rsplit("\n", 2)[-2:]
            if not any("// SAFETY:" in line for line in before):
                line = text.count("\n", 0, match.start()) + 1
                yield f"{file}:{line}: unsafe without a SAFETY comment (rule 7)"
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
                text, re.M,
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
                yield f"{file}:{number}: TODO and FIXME go in docs/backlog (rule 37)"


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
        if parts[1] == "backlog" and len(parts) == 4:
            kind += "-" + re.escape(parts[2].upper())
        match = re.fullmatch(rf"({kind}-(?!0000)\d{{4}})-[a-z0-9]+(-[a-z0-9]+)*\.md", parts[-1])
        if not match:
            yield f"{file}: not named {kind}-0000-summary.md (rules 31-38)"
        elif match[1] in seen:
            yield f"{file}: {match[1]} is taken by {seen[match[1]]} (rule 38)"
        else:
            seen[match[1]] = file
    for file in files:
        if not file.endswith(".md") or not file.startswith(("docs/", "README", "AGENTS")):
            continue
        prose = re.sub(r"```.*?```|`[^`\n]*`", "", (ROOT / file).read_text(), flags=re.S)
        for link in re.findall(r"\]\((?!https?:|mailto:|#|<)([^)#\s]+)", prose):
            if not ((ROOT / file).parent / link).exists():
                yield f"{file}: links to {link}, which does not exist"


def check_makefile(files: list[str]) -> Iterator[str]:
    text = (ROOT / "Makefile").read_text()
    targets = set(re.findall(r"^([a-z][\w-]*):(?!=)", text, re.M))
    phony = set(re.sub(r"\\\n", " ", text).split(".PHONY:", 1)[-1].split("\n", 1)[0].split())
    for target in TARGETS:
        if target not in targets:
            yield f"Makefile: no `{target}` target (rules 12-24)"
    for target in sorted(targets - phony):
        yield f"Makefile: `{target}` is not .PHONY (rule 26)"
    for file in files:
        if re.fullmatch(r"crates/[^/]+/tests/[^/]+\.rs", file):
            yield f"{file}: belongs in tests/e2e/ or tests/live/ (rule 60)"


def check_scenarios(files: list[str]) -> Iterator[str]:
    """Each module of tests/e2e/ is declared, and has its document in docs/scenarios/."""
    documents = {
        match[1]
        for file in files
        if (match := re.fullmatch(r"docs/scenarios/SCENARIO-(\d{4}-[a-z0-9-]+)\.md", file))
    }
    for file in files:
        match = re.fullmatch(r"(crates/[^/]+/tests/(?:e2e|live))/(\w+)\.rs", file)
        if not match or match[2] == "main":
            continue
        folder, module = match.groups()
        declared = [
            text for name in files if name.startswith(folder + "/") and name.endswith(".rs")
            for text in [(ROOT / name).read_text()] if re.search(rf"^(?:pub )?mod {module};", text, re.M)
        ]
        if not declared:
            yield f"{file}: declared by no module, so it never runs (rule 60)"
        name = module.removeprefix("scenario_").replace("_", "-")
        if module.startswith("scenario_") and name not in documents:
            yield f"{file}: docs/scenarios has no SCENARIO-{name}.md (rule 34)"


def check_scripts(files: list[str]) -> Iterator[str]:
    for file in files:
        if not file.startswith("scripts/"):
            continue
        text = (ROOT / file).read_text()
        for wanted in ("#!/usr/bin/env -S uv run --script\n# /// script\n", '">=3.15"', "plumbum"):
            if wanted not in text:
                yield f"{file}: no {wanted.splitlines()[0]} (rule 29)"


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
