SHELL := /bin/bash
.SHELLFLAGS := -eu -o pipefail -c

DAGGER_ENGINE_REMOTE := tcp://internal-host.example:1234
DAGGER_ENGINE := $(if $(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(DAGGER_ENGINE_REMOTE))
export _EXPERIMENTAL_DAGGER_RUNNER_HOST := $(DAGGER_ENGINE)

DAGGER_RUN := nix develop --command dagger call --progress plain -m ci
GATE_LOCK := $(shell git rev-parse --git-path gate.lock)
GATE_RAW_LOG := $(shell git rev-parse --git-path gate.raw.log)
TE_GATE_LOCK_WAIT ?= 0

.PHONY: fmt lint test test-fe verify-fast verify generate-types generate-lockfile generate-web-lockfile generate-cargo-lockfile typecheck lint-fe gate-lock-acquire gate-lock-release

fmt:
	$(DAGGER_RUN) fmt --source=. export --path=.

lint:
	$(DAGGER_RUN) fmt-check --source=.
	$(DAGGER_RUN) clippy --source=.

test:
	$(DAGGER_RUN) test --source=.
	$(DAGGER_RUN) vitest --source=.

generate-types:
	$(DAGGER_RUN) generate-types --source=. export --path=src/types/generated

define export-lockfile
	@temporary=$$(mktemp "$(dir $(1)).$(notdir $(1)).XXXXXX"); \
	trap 'rm -f "$$temporary"' EXIT; \
	$(DAGGER_RUN) $(2) --source=. export --path="$$temporary" || { echo "$(1): generation or validation failed" >&2; exit 1; }; \
	test -s "$$temporary" || { echo "$(1): export produced no nonempty lockfile" >&2; exit 1; }; \
	mv "$$temporary" "$(1)"
endef

generate-lockfile:
	$(call export-lockfile,pnpm-lock.yaml,lock)

generate-web-lockfile:
	$(call export-lockfile,tools/agent-queue/web/pnpm-lock.yaml,web-lock)

generate-cargo-lockfile:
	$(call export-lockfile,Cargo.lock,cargo-lock)

generate-tauri-mcp-lockfile:
	$(call export-lockfile,tools/tauri-mcp/pnpm-lock.yaml,tauri-mcp-lock)

generate-tauri-mcp-cargo-lockfile:
	$(call export-lockfile,Cargo.lock,tauri-mcp-cargo-lock)

test-tauri-mcp:
	$(DAGGER_RUN) tauri-mcp-tests --source=.

check-tauri-mcp:
	$(DAGGER_RUN) tauri-mcp-rust --source=.

test-fe:
	$(DAGGER_RUN) vitest --source=.

typecheck:
	$(DAGGER_RUN) typecheck --source=.

lint-fe:
	$(DAGGER_RUN) eslint --source=.

gate-lock-acquire:
	@command -v nix >/dev/null || { echo "gate-lock: nix not found, cannot pin the Dagger engine" >&2; exit 1; }
	@waited=0; \
	until mkdir "$(GATE_LOCK)" 2>/dev/null; do \
		if [ "$$waited" -ge "$(TE_GATE_LOCK_WAIT)" ]; then \
			echo "gate-lock: busy after $${waited}s, not retrying" >&2; \
			exit 17; \
		fi; \
		sleep 1; waited=$$((waited + 1)); \
	done

gate-lock-release:
	@rmdir "$(GATE_LOCK)" 2>/dev/null || true

verify-fast: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) verify --source=. --tests=false

verify: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	if [ -n "$$(git status --porcelain)" ]; then \
		echo "verify refuses a dirty tree: commit or stash first" >&2; \
		exit 1; \
	fi; \
	rm -f .gate.log .gate.sha; \
	if $(DAGGER_RUN) verify --source=. > "$(GATE_RAW_LOG)" 2>&1; then \
		{ echo "GATE GREEN"; echo "failing tests: none"; cat "$(GATE_RAW_LOG)"; } > .gate.log; \
		rm -f "$(GATE_RAW_LOG)"; \
		git rev-parse HEAD > .gate.sha; \
		echo "GATE GREEN"; \
	else \
		{ echo "GATE RED"; echo "failing tests:"; grep -E "FAILED|^FAIL |Error: exit code:" "$(GATE_RAW_LOG)" || echo "  (see log below)"; echo "---"; cat "$(GATE_RAW_LOG)"; } > .gate.log; \
		rm -f "$(GATE_RAW_LOG)"; \
		echo "GATE RED"; \
		exit 1; \
	fi

.PHONY: test-youtrack
test-youtrack:
	$(DAGGER_RUN) youtrack-tests --source=.

.PHONY: test-agentq
test-agentq:
	$(DAGGER_RUN) agentq-tests --source=.

.PHONY: test-agentq-web
test-agentq-web: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) agentq-web --source=.
