#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum>=2"]
# ///
"""Run each fuzz target of the converter, starting from its seeds."""

import argparse
import sys
from pathlib import Path

from plumbum import FG, local

CONVERTER = Path(__file__).resolve().parent.parent / "crates/confed-converter"
SEEDS = {"storage": "fixtures", "markdown": "fuzz/seeds/markdown"}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=60, help="how long to run each target")
    seconds = parser.parse_args().seconds
    cargo = local["cargo"]
    with local.cwd(CONVERTER):
        for target, seeds in SEEDS.items():
            corpus = CONVERTER / "fuzz/corpus" / target
            corpus.mkdir(parents=True, exist_ok=True)
            cargo[
                "+nightly", "fuzz", "run", target, str(corpus), seeds, "--", f"-max_total_time={seconds}"
            ] & FG
    return 0


if __name__ == "__main__":
    sys.exit(main())
