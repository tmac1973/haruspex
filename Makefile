# On Windows, force Make to use Git Bash for all recipes so that source,
# POSIX paths, and sh-style syntax work. 8.3 short path avoids the space
# in "Program Files" which Make's CreateProcess can't handle.
ifeq ($(OS),Windows_NT)
SHELL := C:/PROGRA~1/Git/bin/bash.exe
endif

TARGET := $(shell rustc --print host-tuple)
TAURI_ARGS ?=

# ---- Local builds ----

.PHONY: sidecars
sidecars: ## Build sidecar binaries (llama-server, whisper-server, koko)
	./scripts/build-sidecars.sh --target $(TARGET)

.PHONY: ensure-resource-dirs
ensure-resource-dirs:
	@mkdir -p src-tauri/binaries/libs
	@touch src-tauri/binaries/libs/.placeholder
	@if [ ! -f src-tauri/binaries/espeak-ng-data/phontab ]; then \
		mkdir -p src-tauri/binaries/espeak-ng-data/lang/placeholder; \
		touch src-tauri/binaries/espeak-ng-data/.placeholder; \
		touch src-tauri/binaries/espeak-ng-data/lang/.placeholder; \
		touch src-tauri/binaries/espeak-ng-data/lang/placeholder/.placeholder; \
	fi

.PHONY: ensure-ruff
ensure-ruff: ## Download the ruff Python-linter sidecar when missing
	@./scripts/fetch-ruff.sh --target $(TARGET)

.PHONY: ensure-pocket-tts
ensure-pocket-tts: ## Download the Pocket TTS sidecar when missing or its pin changed
	@./scripts/fetch-pocket-tts.sh --target $(TARGET)

.PHONY: ensure-node
ensure-node: ## Download the node + npm sidecar (runs npm-packaged MCP servers) when missing
	@./scripts/fetch-node.sh --target $(TARGET)

.PHONY: ensure-uv
ensure-uv: ## Download the uv sidecar (runs PyPI-packaged MCP servers) when missing
	@./scripts/fetch-uv.sh --target $(TARGET)

.PHONY: ensure-sdcpp
ensure-sdcpp: ## Download the sd-server image sidecar when missing or its pin changed
	@./scripts/fetch-sdcpp.sh --target $(TARGET)

.PHONY: ensure-media
ensure-media: ## Download the media bundle (ffmpeg, ffprobe, melt) when missing or its pin changed
	@./scripts/fetch-media.sh --target $(TARGET)
	@# tauri-build wants every externalBin on disk. When the fetch was skipped,
	@# an empty script stands in; it answers nothing to -version, so the app
	@# uses the one on PATH. Same placeholders as dev-setup.sh.
	@ext=""; case "$(TARGET)" in *windows*) ext=".exe" ;; esac; \
	for name in haruspex-ffmpeg haruspex-ffprobe haruspex-melt; do \
		stub="src-tauri/binaries/$$name-$(TARGET)$$ext"; \
		if [ ! -e "$$stub" ]; then \
			printf '#!/bin/sh\n' > "$$stub"; chmod +x "$$stub"; \
			echo ">> Placeholder: $$stub (it comes from PATH)"; \
		fi; \
	done
	@# tauri.conf.json lists binaries/media/ as a resource.
	@mkdir -p src-tauri/binaries/media

.PHONY: ensure-pdfium
ensure-pdfium: ## Download the PDFium shared library when missing
	@./scripts/fetch-pdfium.sh --target $(TARGET)

.PHONY: ensure-libs-linked
ensure-libs-linked: ## Symlink sidecar shared libs next to the dev binary
	@./scripts/link-sidecar-libs.sh

.PHONY: ensure-node-modules
ensure-node-modules: ## Install npm deps when package-lock.json is newer than the last install
	@# npm ci, not npm install: install rewrites package-lock.json, leaving the
	@# checkout dirty and blocking the next branch switch.
	@if [ ! -d node_modules ] || [ package-lock.json -nt node_modules/.package-lock.json ]; then \
		echo ">> npm dependencies out of date — running npm ci..."; \
		npm ci; \
	else \
		echo ">> npm dependencies up to date"; \
	fi

.PHONY: ensure-web-client
ensure-web-client: ensure-node-modules ## Build the unified SvelteKit SPA (build/) served by Remote control
	@out=build/index.html; \
	if [ ! -f $$out ] || [ -n "$$(find src/routes src/lib package-lock.json -newer $$out -print -quit)" ]; then \
		echo ">> Unified SPA out of date — running npm run build..."; \
		npm run build; \
	else \
		echo ">> Unified SPA up to date"; \
	fi

.PHONY: app
app: ensure-all-sidecars ensure-resource-dirs ## Build the Tauri app, with any sidecars that are missing
	npm ci
ifeq ($(OS),Windows_NT)
	source scripts/msvc-path-fix.sh && npm run tauri build -- --bundles nsis,msi $(TAURI_ARGS)
else ifeq ($(shell uname),Darwin)
	npm run tauri build -- $(TAURI_ARGS)
else
	NO_STRIP=1 LD_LIBRARY_PATH=$(CURDIR)/src-tauri/binaries/libs:$(CURDIR)/src-tauri/binaries:$(CURDIR)/src-tauri/binaries/sd-libs npm run tauri build -- --bundles appimage,deb,rpm $(TAURI_ARGS)
endif

.PHONY: release-local
release-local: sidecars app ## Build everything: sidecars + app packages

# ---- CI testing with act ----

.PHONY: act-sidecars
act-sidecars: ## Run the sidecar build workflow locally via act
	act -W .github/workflows/build-sidecars.yml \
		-j build --matrix os:ubuntu-24.04

.PHONY: act-ci
act-ci: ## Run the CI checks workflow locally via act
	act -W .github/workflows/ci.yml

# ---- Dev ----

.PHONY: ensure-sidecars
ensure-sidecars: ## Rebuild sidecars only when missing or their pinned version changed
	@stale=""; \
	for pair in "haruspex-llama-server:LLAMA_CPP_VERSION" "haruspex-whisper-server:WHISPER_CPP_VERSION"; do \
		name=$${pair%%:*}; vf=$${pair##*:}; \
		bin="src-tauri/binaries/$$name-$(TARGET)"; \
		want=$$(cat "$$vf" 2>/dev/null); \
		if [ ! -x "$$bin" ] || [ "$$(cat $$bin.version 2>/dev/null)" != "$$want" ]; then \
			stale="$$stale $$name"; \
		fi; \
	done; \
	if [ ! -x "src-tauri/binaries/haruspex-koko-$(TARGET)" ]; then stale="$$stale koko"; fi; \
	if [ -n "$$stale" ]; then \
		echo ">> Sidecars missing or out of date:$$stale"; \
		echo ">> Running build-sidecars.sh (up-to-date sidecars are skipped)..."; \
		./scripts/build-sidecars.sh --target $(TARGET); \
	else \
		echo ">> Sidecars up to date"; \
	fi

# tauri-build fails when any externalBin is missing, so a new sidecar needs its
# target here. check-sidecar-coverage.mjs fails when one is left out.
.PHONY: ensure-all-sidecars
ensure-all-sidecars: ensure-sidecars ensure-sdcpp ensure-media ensure-pdfium ensure-ruff ensure-pocket-tts ensure-node ensure-uv ## Build or download every sidecar that is missing or out of date

.PHONY: dev
dev: ensure-all-sidecars ensure-node-modules ensure-web-client ensure-libs-linked ## Run the app in dev mode
	GDK_BACKEND=x11 npm run tauri dev; stty sane

# The two check-*.mjs guards mirror the frontend CI job. They used to run ONLY
# in CI, so adding a #[tauri::command] passed every local gate and then failed
# the frontend job on push (src/lib/ipc/commands.ts is generated from the Rust
# command set and goes stale). CI keeps a third guard, the chat<->sandbox
# import-cycle grep, which is inline YAML rather than a script.
.PHONY: check
check: ## Run all checks (lint, format, typecheck, drift guards, test)
	npm run lint
	npm run format:check
	npm run check
	node scripts/check-ipc.mjs
	node scripts/check-constants.mjs
	node scripts/check-sidecar-coverage.mjs
	node --test scripts/gen-ipc-rpc.test.mjs
	node --test scripts/check-rust-cycles.test.mjs
	node scripts/check-rust-cycles.mjs
	npm run test
	cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
	cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core
	cargo clippy --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings
	cargo test --manifest-path src-tauri/Cargo.toml --workspace

.PHONY: fmt
fmt: ## Auto-format all code
	npm run format
	cargo fmt --manifest-path src-tauri/Cargo.toml --all

# ---- Clean ----

.PHONY: clean
clean: ## Remove built sidecars, forcing rebuild on next make sidecars
	rm -f src-tauri/binaries/haruspex-llama-server-*
	rm -f src-tauri/binaries/haruspex-whisper-server-*
	rm -f src-tauri/binaries/haruspex-koko-*
	rm -rf src-tauri/binaries/libs/*.so* src-tauri/binaries/libs/*.dylib src-tauri/binaries/libs/*.dll

.PHONY: clean-all
clean-all: clean ## Remove sidecars + Rust/frontend build artifacts
	rm -rf src-tauri/target
	rm -rf build node_modules

.PHONY: reset-data
reset-data: ## Remove all app data (models, db) for a fresh start
	rm -rf ~/.local/share/com.haruspex.app
	@echo "App data removed. Next launch will start fresh."

# ---- Help ----

.PHONY: help
help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-18s\033[0m %s\n", $$1, $$2}'

.DEFAULT_GOAL := help
