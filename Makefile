# confed — common development tasks.
#
# `make` on its own lists the targets. Nothing on GitHub checks a push or a pull
# request, so run `make pre-push` before pushing and `make pre-release` before a tag.

CARGO ?= cargo
MSRV  ?= 1.89.0
BIN   ?= confed

.DEFAULT_GOAL := help

# Every file in a crate's tests/ belongs to one of these three; `make conventions`
# checks that none is left out.
UNIT_TESTS = http cloud dc corpus deep generated golden property roundtrip interrupt sync_properties
E2E_TESTS  = cli admin instance sync_scenarios cross_space
LIVE_TESTS = live live_admin live_cloud live_comments live_converter live_instance live_sync

# ------------------------------------------------------------------- setup --

## setup: install what development needs
setup:
	rustup toolchain install
	@command -v uv >/dev/null \
		|| { echo "uv is not installed: https://docs.astral.sh/uv/"; exit 127; }
	uv python install 3.15
	@command -v cargo-deny >/dev/null || $(CARGO) install --locked cargo-deny

# ---------------------------------------------------------------- building --

## build: compile the workspace in debug mode
build:
	$(CARGO) build --locked --workspace

## release: compile an optimized binary
release:
	$(CARGO) build --locked --workspace --release

## install: install confed from this checkout, with completions for your shell
install:
	$(CARGO) install --path crates/$(BIN) --locked
	scripts/install_completions.py

## run: run confed; pass arguments with ARGS, e.g. `make run ARGS="status --json"`
run:
	$(CARGO) run --locked --bin $(BIN) -- $(ARGS)

# ----------------------------------------------------------------- testing --

## test: the fast unit tests
test:
	$(CARGO) test --locked --workspace --lib --bins

## test-all: every unit test, with each crate's own tests and the doc tests
test-all:
	$(CARGO) test --locked --workspace --lib --bins $(UNIT_TESTS:%=--test %)
	$(CARGO) test --locked --workspace --doc

## e2e: the end-to-end tests, against mocked servers
e2e:
	$(CARGO) test --locked --workspace $(E2E_TESTS:%=--test %)

## e2e-all: every end-to-end test, with the scale and live ones (live needs CONFED_LIVE_CLOUD_*)
e2e-all: e2e test-scale test-live-cloud

## test-scale: time a status over thousands of pages
test-scale:
	$(CARGO) test --locked -p confed-core --test scale -- --ignored --nocapture

## test-one: run tests matching NAME, e.g. `make test-one NAME=reanchor`
test-one:
	@test -n "$(NAME)" || { echo "usage: make test-one NAME=<filter>"; exit 2; }
	$(CARGO) test --locked --workspace -- --nocapture $(NAME)

## test-sync: the end-to-end sync scenarios, run against both Confluence flavors
test-sync:
	$(CARGO) test --locked -p confed-core --test sync_scenarios

## test-cli: drive the real binary against a mocked Confluence server
test-cli:
	$(CARGO) test --locked -p confed --test cli

## test-live-cloud: the live Cloud tests, one at a time (needs CONFED_LIVE_CLOUD_*; docs/scenarios/SCENARIO-0001-live-cloud.md)
test-live-cloud:
	$(CARGO) test --locked -p confed-cloud --test live -- --ignored --test-threads=1 --nocapture
	$(CARGO) test --locked -p confed --test 'live_*' -- --ignored --test-threads=1 --nocapture

## live-sweep: delete the live tests' CFT* spaces older than a day
live-sweep:
	$(CARGO) test --locked -p confed --test live_cloud -- --ignored --exact sweep --nocapture

# ------------------------------------------------------------- correctness --

## format: format the workspace
format:
	$(CARGO) fmt --all

## format-check: fail if anything is unformatted
format-check:
	$(CARGO) fmt --all --check

## lint: clippy over every target with warnings denied, then crate bans, licenses and sources
lint:
	CARGO_BUILD_WARNINGS=deny $(CARGO) clippy --locked --workspace --all-targets --all-features
	$(CARGO) deny --locked check bans licenses sources

## lint-fix: apply the clippy suggestions that can be applied automatically
lint-fix:
	$(CARGO) clippy --fix --locked --workspace --all-targets --all-features --allow-dirty

## docs-build: build the API documentation
docs-build:
	$(CARGO) doc --locked --workspace --no-deps

## docs: build the API documentation and open it if there is a browser
docs: docs-build
	scripts/open_docs.py

## conventions: check the repository against docs/CONVENTIONS.md
conventions:
	scripts/check_conventions.py

## pre-commit: what to run before every commit
pre-commit: format-check conventions

## pre-push: what to run before every push
pre-push: pre-commit lint test

## pre-release: every check; run it before a tag
pre-release: pre-commit lint docs-build test-all e2e-all msrv audit

## changelog: copy CHANGELOG.md into the confed-cli crate, which compiles it in
changelog:
	cp CHANGELOG.md crates/confed-cli/CHANGELOG.md

## msrv: check the workspace still builds on the minimum supported Rust version
msrv:
	@rustup toolchain list | grep -q '^$(MSRV)' \
		|| { echo "installing Rust $(MSRV)…"; rustup toolchain install $(MSRV) --profile minimal; }
	$(CARGO) +$(MSRV) check --locked --workspace --all-targets

## audit: check dependencies for security advisories
audit:
	$(CARGO) deny --locked check advisories

## fuzz: run every converter fuzz target for FUZZ_SECONDS (default 60); needs nightly and cargo-fuzz
FUZZ_SECONDS ?= 60
fuzz:
	@command -v cargo-fuzz >/dev/null \
		|| { echo "cargo-fuzz is not installed: cargo install cargo-fuzz"; exit 127; }
	cd crates/confed-converter && \
		mkdir -p fuzz/corpus/storage fuzz/corpus/markdown && \
		$(CARGO) +nightly fuzz run storage fuzz/corpus/storage fixtures \
			-- -max_total_time=$(FUZZ_SECONDS) && \
		$(CARGO) +nightly fuzz run markdown fuzz/corpus/markdown fuzz/seeds/markdown \
			-- -max_total_time=$(FUZZ_SECONDS)

# ----------------------------------------------------------------- tidying --

## clean: remove build artifacts
clean:
	$(CARGO) clean

## clean-cache: drop the incremental cache only, keeping compiled dependencies
clean-cache:
	rm -rf target/debug/incremental target/release/incremental

## update: update dependencies within their declared version ranges
update:
	$(CARGO) update

# -------------------------------------------------------------------- help --

## help: list the available targets
help:
	@echo "confed — development tasks"
	@echo
	@sed -n 's/^## \([a-z0-9-]*\): \(.*\)/  \1\t\2/p' $(MAKEFILE_LIST) | expand -t 16
	@echo
	@echo "Variables: CARGO=$(CARGO)  MSRV=$(MSRV)  ARGS (for make run)  NAME (for make test-one)"

.PHONY: setup build release install run test test-all e2e e2e-all test-scale test-one test-sync \
        test-cli test-live-cloud live-sweep format format-check lint lint-fix docs docs-build \
        conventions pre-commit pre-push pre-release changelog msrv audit fuzz clean clean-cache \
        update help
