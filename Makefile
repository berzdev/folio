# folio developer shortcuts. `make help` lists them.
# worker tests use worker/.venv when it exists (python3 -m venv worker/.venv; pip install -r worker/requirements.txt pytest)
WORKER_PY ?= $(if $(wildcard worker/.venv/bin/python),.venv/bin/python,python3)

.PHONY: help web daemon build dev mock test lint release package clean

help:
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  make %-9s %s\n", $$1, $$2}'

web: ## build the web UI into web/dist (embedded into the daemon)
	npm --prefix web ci
	npm --prefix web run build

daemon: ## build the daemon (release)
	cargo build --release

build: web daemon ## build everything

dev: ## run the daemon against real hardware with a local data dir
	cargo run -- --data-dir ./data --worker ./worker/folio_worker.py

mock: web ## whole app with a fake scanner, no hardware needed (http://localhost:8470)
	npm --prefix web run mock

test: ## all tests: rust, worker, web type-check
	cargo test
	cd worker && $(WORKER_PY) -m pytest -q
	npm --prefix web run check

lint: ## rustfmt + clippy (as in CI)
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

release: build ## tarball with binary + worker + packaging + docs in dist/
	$(MAKE) package

package: ## pack an already built foliod + web UI into dist/folio-<version>-linux-<arch>.tar.gz
	rm -rf dist/folio && mkdir -p dist/folio
	cp $${CARGO_TARGET_DIR:-target}/release/foliod dist/folio/
	cp -r worker packaging docs README.md LICENSE dist/folio/
	python3 tools/third_party_licenses.py dist/folio/THIRD_PARTY_LICENSES.md
	rm -rf dist/folio/worker/.venv dist/folio/worker/tests dist/folio/worker/.pytest_cache
	find dist/folio -name __pycache__ -prune -exec rm -rf {} +
	tar -C dist --owner=0 --group=0 -czf dist/folio-$$(cargo pkgid -p foliod | sed 's/.*[#@]//')-linux-$$(uname -m).tar.gz folio
	@ls -la dist/*.tar.gz

clean: ## remove build output (target/, web/dist, dist/)
	cargo clean
	rm -rf web/dist dist
