#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum"]
# ///
"""Open the built API documentation, if there is a browser to open it in."""

import webbrowser
from pathlib import Path

from plumbum import local

ROOT = Path(__file__).resolve().parent.parent


def main() -> None:
    target = Path(local.env.get("CARGO_TARGET_DIR", ROOT / "target"))
    index = target / "doc" / "confed" / "index.html"
    if not webbrowser.open(index.as_uri()):
        print(f"no browser found; the docs are at {index}")


if __name__ == "__main__":
    main()
