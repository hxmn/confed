#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum"]
# ///
"""Install confed's completions for the shell named by $SHELL."""

from pathlib import Path

from plumbum import local

SHELLS = {
    "bash": ("XDG_DATA_HOME", ".local/share", "bash-completion/completions/confed"),
    "zsh": ("XDG_DATA_HOME", ".local/share", "zsh/site-functions/_confed"),
    "fish": ("XDG_CONFIG_HOME", ".config", "fish/completions/confed.fish"),
}


def main() -> None:
    shell = Path(local.env.get("SHELL", "")).name
    if shell not in SHELLS:
        print(f"no completions installed for {shell or 'this shell'}: see `confed completion --help`")
        return
    variable, default, name = SHELLS[shell]
    path = Path(local.env.get(variable) or Path.home() / default) / name
    cargo = Path(local.env.get("CARGO_HOME") or Path.home() / ".cargo")
    script = local[cargo / "bin" / "confed"]("completion", shell)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(script)
    print(f"installed {path}")
    if shell == "zsh":
        print(f"zsh reads it if {path.parent} is in $fpath before compinit runs")


if __name__ == "__main__":
    main()
