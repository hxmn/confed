# confed: common development tasks. `make` on its own lists them.

CARGO ?= cargo
MSRV  ?= 1.89.0
BIN   ?= confed

.DEFAULT_GOAL := help

# ----------------------------------------------------------------- required --

## setup: install everything development needs
setup:
	rustup toolchain install
	uv python install 3.15
	rustup toolchain install $(MSRV) --profile minimal
	rustup toolchain install nightly --profile minimal
	$(CARGO) install --locked cargo-deny cargo-fuzz

## build: compile the workspace in debug mode
build:
	$(CARGO) build --locked --workspace

## format: format everything
format:
	$(CARGO) fmt --all
	$(CARGO) fmt --manifest-path crates/confed-converter/fuzz/Cargo.toml

## lint: clippy with warnings denied, and the dependency rules of deny.toml
lint:
	CARGO_BUILD_WARNINGS=deny $(CARGO) clippy --locked --workspace --all-targets --all-features
	$(CARGO) deny check bans licenses sources

## test: the fast unit tests
test:
	$(CARGO) test --locked --workspace --lib --bins

## test-all: every unit test, and the documentation's examples
test-all:
	$(CARGO) test --locked --workspace --lib --bins -- --include-ignored
	$(CARGO) test --locked --workspace --doc

## e2e: the fast end-to-end tests
e2e:
	$(CARGO) test --locked --workspace --test e2e

## e2e-all: every end-to-end test
e2e-all:
	$(CARGO) test --locked --workspace --test e2e -- --include-ignored

## check: the pre-commit checks
check: format-check lint conventions

## ci: what a release is checked with; run it before pushing
ci: check docs-build test-all e2e

## run: run confed; pass arguments with ARGS, e.g. `make run ARGS="status --json"`
run:
	$(CARGO) run --locked --bin $(BIN) -- $(ARGS)

## install: install confed and its shell completions from this checkout
install:
	$(CARGO) install --locked --path crates/$(BIN)
	scripts/install_completions.py

## docs: build the API documentation and open it if there is a browser
docs: docs-build
	scripts/open_docs.py

## docs-build: build the API documentation
docs-build:
	CARGO_BUILD_WARNINGS=deny RUSTDOCFLAGS="-D warnings" $(CARGO) doc --locked --workspace --no-deps

# -------------------------------------------------------------------- more --

## release: compile an optimized binary
release:
	$(CARGO) build --locked --workspace --release

## format-check: fail if anything is unformatted
format-check:
	$(CARGO) fmt --all --check
	$(CARGO) fmt --manifest-path crates/confed-converter/fuzz/Cargo.toml --check

## lint-fix: apply the clippy suggestions that can be applied automatically
lint-fix:
	$(CARGO) clippy --locked --fix --workspace --all-targets --all-features --allow-dirty

## test-one: run the tests matching NAME, e.g. `make test-one NAME=reanchor`
test-one:
	$(CARGO) test --locked --workspace -- --nocapture $(NAME)

## test-live-cloud: the live Cloud tests, one at a time (docs/scenarios/SCENARIO-0001-live-cloud.md)
test-live-cloud:
	$(CARGO) test --locked --workspace --test live -- --include-ignored --test-threads=1 --nocapture

## live-sweep: delete the live tests' CFT* spaces older than a day
live-sweep:
	$(CARGO) test --locked -p confed --test live -- --include-ignored --exact leftovers::sweep --nocapture

## conventions: check the repository against docs/CONVENTIONS.md
conventions:
	scripts/check_conventions.py

## msrv: check that the workspace builds on the minimum supported Rust version
msrv:
	$(CARGO) +$(MSRV) check --locked --workspace --all-targets

## audit: check the dependencies for security advisories
audit:
	$(CARGO) deny check advisories

## fuzz: run each converter fuzz target for FUZZ_SECONDS (default 60)
fuzz:
	scripts/fuzz.py --seconds $(or $(FUZZ_SECONDS),60)

## changelog: copy CHANGELOG.md into the confed-cli crate, which compiles it in
changelog:
	cp CHANGELOG.md crates/confed-cli/CHANGELOG.md

## update: update dependencies within their declared version ranges
update:
	$(CARGO) update

## clean: remove build artifacts
clean:
	$(CARGO) clean

## help: list the available targets
help:
	@echo "confed: development tasks"
	@echo
	@sed -n 's/^## \([a-z0-9-]*\): \(.*\)/  \1\t\2/p' $(MAKEFILE_LIST) | expand -t 20
	@echo
	@echo "Variables: CARGO=$(CARGO)  MSRV=$(MSRV)  ARGS (run)  NAME (test-one)  FUZZ_SECONDS (fuzz)"

.PHONY: setup build format lint test test-all e2e e2e-all check ci run install docs docs-build \
        release format-check lint-fix test-one test-live-cloud live-sweep conventions msrv audit fuzz \
        changelog update clean help
