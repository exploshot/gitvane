SHELL := bash
.SHELLFLAGS := -eu -o pipefail -c

DAGGER_ENV_FILES := .env.dagger .env.dagger.local
read-dagger-var = $(strip $(shell python3 tools/ci/read_dagger_var.py "$(1)" $(DAGGER_ENV_FILES)))

DAGGER_ENGINE := $(if $(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(call read-dagger-var,_EXPERIMENTAL_DAGGER_RUNNER_HOST))
DAGGER_DOCKER_HOST := $(if $(DOCKER_HOST),$(DOCKER_HOST),$(call read-dagger-var,DOCKER_HOST))

DAGGER_ENGINE_OPTIONAL :=
ifeq ($(origin DAGGER_ENGINE),command line)
DAGGER_ENGINE_OPTIONAL := yes
endif
ifeq ($(origin DAGGER_RUN),command line)
DAGGER_ENGINE_OPTIONAL := yes
endif

ifeq ($(DAGGER_ENGINE),)
DAGGER_LOCAL_DEFAULT := yes
ifeq ($(DAGGER_ENGINE_OPTIONAL),)
DAGGER_VERSION := $(strip $(shell sed -n 's/^[[:space:]]*daggerVersion = "\([^"]*\)";[[:space:]]*$$/\1/p' flake.nix))
ifeq ($(DAGGER_VERSION),)
$(error unable to read daggerVersion from flake.nix)
endif
DAGGER_ENGINE := docker-image://registry.dagger.io/engine:v$(DAGGER_VERSION)
endif
endif

export _EXPERIMENTAL_DAGGER_RUNNER_HOST := $(DAGGER_ENGINE)
ifeq ($(DAGGER_LOCAL_DEFAULT),yes)
ifneq ($(findstring environment,$(origin DOCKER_HOST)),)
export DOCKER_HOST
else
unexport DOCKER_HOST
DAGGER_DOCKER_HOST :=
endif
else ifneq ($(DAGGER_DOCKER_HOST),)
export DOCKER_HOST := $(DAGGER_DOCKER_HOST)
endif

DAGGER_PREFLIGHT := $(if $(DAGGER_LOCAL_DEFAULT),docker info >/dev/null 2>&1 || { printf '%s\n' 'Docker is unavailable; start Docker or name an engine in .env.dagger.local.' >&2; exit 1; }; )
DAGGER_CALL := nix develop --command dagger call --progress plain
GATE_SILENCE_DEFAULT_SECONDS := 1500
GATE_SILENCE_SECONDS ?= $(GATE_SILENCE_DEFAULT_SECONDS)
DAGGER_RUN := $(DAGGER_PREFLIGHT)python3 tools/ci/gate.py lane --silence-seconds "$(GATE_SILENCE_SECONDS)" -- $(DAGGER_CALL) -m ci
WATCH_DAGGER_CALL := $(DAGGER_PREFLIGHT)python3 tools/ci/gate.py lane --silence-seconds "$(GATE_SILENCE_SECONDS)" -- $(DAGGER_CALL)
GATE_DAGGER_RUN := $(if $(filter command line,$(origin DAGGER_RUN)),$(DAGGER_RUN),$(DAGGER_CALL) -m ci)
LANE_CACHE_BUST ?=
LANE_RUN_ID := $(if $(LANE_CACHE_BUST),$(shell python3 -c 'import uuid; print(uuid.uuid4())'),)
GATE_LOCK := $(shell git rev-parse --git-path gate.lock)
GATE_RAW_LOG := $(shell git rev-parse --git-path gate.raw.log)
TE_GATE_LOCK_WAIT ?= 0
GATE_LOCK_TOKEN := $(if $(GATE_LOCK_TOKEN),$(GATE_LOCK_TOKEN),$(shell python3 -c "import secrets; print(secrets.token_hex(16))"))
export GATE_LOCK_TOKEN
GATE_CARGO_JOBS ?= $(call read-dagger-var,GATE_CARGO_JOBS)
GATE_LANES ?= $(call read-dagger-var,GATE_LANES)
VERIFY_REPORT_ALL ?= 0
GATE_REPORT_ALL_ARG := $(if $(filter 1,$(VERIFY_REPORT_ALL)),--report-all=true,)
GATE_SIZING_ARGS = $(if $(GATE_CARGO_JOBS),--cargo-jobs="$(GATE_CARGO_JOBS)",) $(if $(GATE_LANES),--lane-concurrency="$(GATE_LANES)",)
ifneq ($(findstring __INVALID_DAGGER_VAR__,$(DAGGER_ENGINE) $(DAGGER_DOCKER_HOST) $(GATE_CARGO_JOBS) $(GATE_LANES)),)
$(error Invalid .env.dagger assignment)
endif
ifneq ($(findstring __MISSING_DAGGER_MAIN_WORKTREE__,$(DAGGER_ENGINE) $(DAGGER_DOCKER_HOST) $(GATE_CARGO_JOBS) $(GATE_LANES)),)
$(error Dagger main worktree is unavailable)
endif
ifneq ($(filter-out 0 1,$(VERIFY_REPORT_ALL)),)
$(error VERIFY_REPORT_ALL must be 0 or 1)
endif

.PHONY: fmt lint test test-fe verify-fast verify generate-types check-ipc-bindings capture-ipc-bindings-contract generate-lockfile generate-web-lockfile generate-cargo-lockfile lint-musl typecheck lint-fe gate-lock-acquire gate-lock-release test-repository-leases build _tauri-build _tauri-macos-experimental-build

.PHONY: repin
repin:
	python3 tools/ci/repin.py

fmt:
	$(DAGGER_RUN) fmt --source=. export --path=.

CLI_HOST_OS := $(shell uname -s)
CLI_HOST_ARCH := $(shell uname -m)
ifeq ($(CLI_HOST_OS),Darwin)
CLI_HOST_TARGET := aarch64-apple-darwin
else ifeq ($(CLI_HOST_OS),Linux)
ifneq ($(filter x86_64 amd64,$(CLI_HOST_ARCH)),)
CLI_HOST_TARGET := x86_64-unknown-linux-gnu
else ifneq ($(filter aarch64 arm64,$(CLI_HOST_ARCH)),)
CLI_HOST_TARGET := aarch64-unknown-linux-gnu
endif
endif
CLI_TARGET ?= $(CLI_HOST_TARGET)
export MACOS_SDK
export CLI_TARGET
CLI_INSTALL_DIR ?= ../ngg-tools
export CLI_INSTALL_DIR
.PHONY: print-cli-target
print-cli-target:
	@printf '%s\n' "$${CLI_TARGET:-}"

.PHONY: build-cli
build-cli: gate-lock-acquire
	@set -eu; temporary=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		if [ -n "$$temporary" ]; then rm -rf "$$temporary" || status=1; fi; \
		python3 tools/ci/gate.py release --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN" || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	target="$${CLI_TARGET:-}"; \
	test -n "$$target" || { echo 'build-cli: no CLI_TARGET for this host; pass CLI_TARGET explicitly' >&2; exit 1; }; \
	case "$$target" in \
		aarch64-apple-darwin) sdk="$${MACOS_SDK:-}"; \
			if [ -z "$$sdk" ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path); fi; \
			test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'build-cli: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
			set -- cli-build --source=. --macos-sdk="$$sdk" ;; \
		x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu) \
			set -- cli-build-linux --source=. --target="$$target" ;; \
		*) echo "build-cli: unsupported CLI_TARGET $$target" >&2; exit 1 ;; \
	esac; \
	mkdir -p "dist/cli/$$target"; \
	temporary=$$(mktemp -d "dist/cli/$$target/.bundle.XXXXXX"); \
	$(DAGGER_RUN) "$$@" export --path="$$temporary"; \
	python3 tools/ci/install_cli.py "$$temporary" "dist/cli/$$target"; \
	echo "CLI exported to dist/cli/$$target"

.PHONY: install-cli
install-cli: build-cli
	@python3 tools/ci/install_cli.py "dist/cli/$$CLI_TARGET" "$$CLI_INSTALL_DIR" && \
		test -L "$$CLI_INSTALL_DIR/gv" && test -L "$$CLI_INSTALL_DIR/gitvane-structural-helper"

lint:
	$(DAGGER_RUN) fmt-check --source=.
	$(DAGGER_RUN) clippy --source=.
	$(DAGGER_RUN) musl-clippy --source=.

test:
	$(DAGGER_RUN) test --source=.
	$(DAGGER_RUN) vitest --source=.

generate-types:
	$(DAGGER_RUN) generate-types --source=. export --path=src/types/generated

check-ipc-bindings:
	$(DAGGER_RUN) check-ipc-bindings --source=.

IPC_BINDINGS_CONTRACT := tools/ci/contracts/ipc-bindings-v1.json

capture-ipc-bindings-contract:
	@set -eu; \
	test "$(origin DAGGER_RUN)" != "command line" || test "$(origin DAGGER_CALL)" = "command line" || { echo "capture-ipc-bindings-contract: DAGGER_RUN override requires a DAGGER_CALL override" >&2; exit 1; }; \
	temporary=; baseline_source=; baseline_export=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		if [ -n "$$temporary" ]; then rm -f "$$temporary" || status=1; fi; \
		if [ -n "$$baseline_export" ]; then rm -rf "$$baseline_export" || status=1; fi; \
		if [ -n "$$baseline_source" ]; then rm -rf "$$baseline_source" || status=1; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	baseline="$${IPC_BASELINE_COMMIT:-}"; \
	test -n "$$baseline" || { echo "capture-ipc-bindings-contract: IPC_BASELINE_COMMIT is required" >&2; exit 1; }; \
	resolved=$$(git rev-parse "$$baseline^{commit}"); \
	test "$$baseline" = "$$resolved" || { echo "capture-ipc-bindings-contract: baseline must be a full commit SHA" >&2; exit 1; }; \
	git merge-base --is-ancestor "$$baseline" HEAD || { echo "capture-ipc-bindings-contract: baseline must be an ancestor of HEAD" >&2; exit 1; }; \
	status=$$(git status --porcelain=v1 --untracked-files=all); \
	test -z "$$status" || { echo "capture-ipc-bindings-contract: worktree must be pristine" >&2; exit 1; }; \
	ticket="$${IPC_REBASELINE_TICKET:-}"; \
	manifest_commit="$$baseline"; rebaseline_argument=; \
	if [ -n "$$ticket" ]; then \
		printf '%s' "$$ticket" | grep -Eq '^NGG-[1-9][0-9]*$$' || { echo "capture-ipc-bindings-contract: IPC_REBASELINE_TICKET must name a YouTrack issue such as NGG-323" >&2; exit 1; }; \
		manifest_commit=$$(git rev-parse 'HEAD^{commit}'); \
		rebaseline_argument="--rebaseline-ticket=$$ticket"; \
		echo "capture-ipc-bindings-contract: $$ticket declares an intentional IPC change; rebaselining $$baseline to $$manifest_commit"; \
	fi; \
	workspace=$$(pwd -P); \
	baseline_source=$$(mktemp -d "$${TMPDIR:-/tmp}/ngg-ipc-baseline.XXXXXX"); \
	baseline_export=$$(mktemp -d "$${TMPDIR:-/tmp}/ngg-ipc-export.XXXXXX"); \
	git archive "$$baseline" | tar -x -C "$$baseline_source"; \
	$(WATCH_DAGGER_CALL) -m "$$baseline_source/ci" generate-types --source="$$baseline_source" export --path="$$baseline_export/generated"; \
	baseline_bindings="$$baseline_export/generated/bindings.ts"; \
	test -f "$$baseline_bindings" && test ! -L "$$baseline_bindings" && test -s "$$baseline_bindings" || { echo "capture-ipc-bindings-contract: baseline generation produced no regular bindings file" >&2; exit 1; }; \
	temporary=$$(mktemp "$$workspace/.gate.ipc-bindings-v1.XXXXXX"); \
	$(WATCH_DAGGER_CALL) -m "$$workspace/ci" ipc-bindings-contract --source="$$workspace" --baseline-bindings="$$baseline_bindings" --baseline-commit="$$manifest_commit" $$rebaseline_argument export --path="$$temporary"; \
	test -s "$$temporary" || { echo "capture-ipc-bindings-contract: capture produced no manifest" >&2; exit 1; }; \
	mv "$$temporary" "$(IPC_BINDINGS_CONTRACT)"; temporary=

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

.PHONY: test-store-sql
test-store-sql: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) store-sql-tests --source=.

lint-musl:
	$(DAGGER_RUN) musl-clippy --source=.

generate-tauri-mcp-lockfile:
	$(call export-lockfile,tools/tauri-mcp/pnpm-lock.yaml,tauri-mcp-lock)

generate-tauri-mcp-cargo-lockfile:
	$(call export-lockfile,Cargo.lock,tauri-mcp-cargo-lock)

test-tauri-mcp:
	$(DAGGER_RUN) tauri-mcp-tests --source=.

check-tauri-mcp:
	$(DAGGER_RUN) tauri-mcp-rust --source=.

.PHONY: test-history-index
test-history-index:
	$(DAGGER_RUN) history-index-tests --source=.

.PHONY: test-package
test-package: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) package-tests --source=. --package-name='$(PACKAGE)' --test-target='$(TEST_TARGET)' --filter='$(FILTER)'

.PHONY: test-desktop-leases test-review-integration
test-desktop-leases: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) desktop-leases --source=.

test-review-integration: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) review-integration-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-review-scale
test-review-scale: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) review-scale-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-tauri-wdio
test-tauri-wdio: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) tauri-wdio --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-watch-recovery
test-watch-recovery: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) watch-recovery-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-lease-contracts
test-lease-contracts: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) lease-contracts --source=.

.PHONY: test-repository-leases
test-repository-leases: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) repository-lease-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-review-contracts
test-review-contracts: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) review-contracts --source=.

.PHONY: test-daemon-lifecycle
test-daemon-lifecycle: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) daemon-lifecycle-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-daemon-bootstrap-contract
test-daemon-bootstrap-contract: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) daemon-bootstrap-contract --source=.

.PHONY: test-runtime-ownership
test-runtime-ownership: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) runtime-ownership-tests --source=. --run-id="$(LANE_RUN_ID)"

REPRESENTATIVE_SNAPSHOT ?=
.PHONY: measure-restack-representative
measure-restack-representative: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	test -f "$(REPRESENTATIVE_SNAPSHOT)" || { echo "set REPRESENTATIVE_SNAPSHOT to the approved archive" >&2; exit 1; }; \
	$(DAGGER_RUN) restack-representative-measurement --source=. --snapshot="$(REPRESENTATIVE_SNAPSHOT)" --run-id="$$(python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: measure-restack-renames
measure-restack-renames: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) restack-rename-measurement --source=. --run-id="$$(python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: test-owned-worker
test-owned-worker: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) owned-worker-tests --source=.

test-fe:
	$(DAGGER_RUN) vitest --source=.

.PHONY: test-cargo-snapshot
test-cargo-snapshot: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) cargo-snapshot-tests --source=. --run-id="$$(python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: license-audit
license-audit: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) license-audit --source=. --run-id="$$(python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: test-ci
test-ci:
	$(DAGGER_RUN) ci-tests --source=.

GUEST_IMAGE_ARCH ?=
GUEST_IMAGE_REBUILD ?= false
.PHONY: guest-image
guest-image: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	mkdir -p dist/guest-images; \
	$(DAGGER_RUN) guest-image --source=. --arch="$(GUEST_IMAGE_ARCH)" --rebuild="$(GUEST_IMAGE_REBUILD)" export --path="dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)"

GUEST_IMAGE_PINS_FILE ?=
export GUEST_IMAGE_PINS_FILE
GUEST_IMAGE_ARTIFACT ?= base
export GUEST_IMAGE_ARTIFACT
.PHONY: guest-image-install
guest-image-install:
	python3 tools/ci/install_guest_image.py

SIDECAR_ARCH ?=
.PHONY: sidecars
sidecars: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	mkdir -p dist/sidecars; \
	$(DAGGER_RUN) sidecar-bundle --source=. --arch="$(SIDECAR_ARCH)" export --path="dist/sidecars/$(if $(SIDECAR_ARCH),$(SIDECAR_ARCH),native)"

.PHONY: test-e2e-auto-fast-fixtures
test-e2e-auto-fast-fixtures: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	test -x dist/e2e/e2e_fixtures || { echo 'Run make build-e2e-fixtures first' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-auto-fast-fixtures --source=. --fixture-bin=dist/e2e/e2e_fixtures

.PHONY: test-e2e-auto-fast
test-e2e-auto-fast: export E2E_APP_BINARY
test-e2e-auto-fast: gate-lock-acquire
	@runner=; forward_signal=; \
	cleanup() { status=$$?; trap '' INT TERM HUP; trap - EXIT; \
		if [ -n "$$runner" ]; then \
			if [ -n "$$forward_signal" ]; then kill -s "$$forward_signal" "$$runner" 2>/dev/null || :; fi; \
			wait "$$runner" || :; \
		fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'forward_signal=TERM; signal_status=130; [ -z "$$runner" ] || exit "$$signal_status"' INT; \
	trap 'forward_signal=TERM; signal_status=143; [ -z "$$runner" ] || exit "$$signal_status"' TERM; \
	trap 'forward_signal=HUP; signal_status=129; [ -z "$$runner" ] || exit "$$signal_status"' HUP; \
	test -x dist/e2e/e2e_fixtures || { echo 'Run make build-e2e-fixtures first' >&2; exit 1; }; \
	test -n "$${E2E_APP_BINARY:-}" && test -x "$$E2E_APP_BINARY" || { echo 'Set E2E_APP_BINARY to a Dagger-built debug QA MCP executable' >&2; exit 1; }; \
	env -u DOCKER_HOST DOCKER_CONTEXT=default python3 -m unittest discover -s tools/e2e -p auto_fast_acceptance.py & runner=$$!; \
	if [ -n "$$forward_signal" ]; then exit "$$signal_status"; fi; \
	status=0; wait "$$runner" || status=$$?; runner=; exit "$$status"

.PHONY: test-e2e-auto-scale-ui
test-e2e-auto-scale-ui:
	@test -n "$(E2E_APP_BINARY)" && test -x "$(E2E_APP_BINARY)" || { echo 'Set E2E_APP_BINARY to a Dagger-built debug QA MCP executable' >&2; exit 1; }
	python3 tools/e2e/auto_scale_ui.py

.PHONY: test-e2e-auto-scale-fixture
test-e2e-auto-scale-fixture: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	test -n "$(INCUS_ENDPOINT)" && test -f "$(E2E_PUBLIC_KEY)" && test -f "$(INCUS_CA)" && test -f "$(INCUS_CERT)" && test -f "$(INCUS_KEY)" && test -n "$(E2E_INCUS_SOURCE)" && test -n "$(E2E_INCUS_FIXTURE_BINARY)" || { echo 'Set Incus credentials, E2E_INCUS_SOURCE and E2E_INCUS_FIXTURE_BINARY' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-auto-scale-fixture --source=. --endpoint="$(INCUS_ENDPOINT)" --public-key="$(E2E_PUBLIC_KEY)" --ca="file:$(INCUS_CA)" --certificate="file:$(INCUS_CERT)" --key="file:$(INCUS_KEY)" --source-path="$(E2E_INCUS_SOURCE)" --fixture-binary="$(E2E_INCUS_FIXTURE_BINARY)"

.PHONY: test-e2e-auto-scale
test-e2e-auto-scale:
	python3 tools/e2e/auto_scale.py

.PHONY: test-e2e-driver-fast test-e2e-driver-incus
test-e2e-driver-fast: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) e-2-e-docker-driver --source=.

test-e2e-driver-incus: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	test -n "$(INCUS_ENDPOINT)" && test -f "$(E2E_PUBLIC_KEY)" && test -f "$(INCUS_CA)" && test -f "$(INCUS_CERT)" && test -f "$(INCUS_KEY)" || { echo 'Set INCUS_ENDPOINT, E2E_PUBLIC_KEY, INCUS_CA, INCUS_CERT and INCUS_KEY' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-incus-driver --source=. --endpoint="$(INCUS_ENDPOINT)" --public-key="$(E2E_PUBLIC_KEY)" --ca="file:$(INCUS_CA)" --certificate="file:$(INCUS_CERT)" --key="file:$(INCUS_KEY)"

typecheck:
	$(DAGGER_RUN) typecheck --source=.

lint-fe:
	$(DAGGER_RUN) eslint --source=.

gate-lock-acquire:
	@[ -n "$(DAGGER_ENGINE_OPTIONAL)" ] || command -v nix >/dev/null || { echo "gate-lock: nix not found, cannot pin the Dagger engine" >&2; exit 1; }
	@waited=0; absent_failures=0; max_absent_failures=2; \
	while :; do \
		mkdir_status=0; mkdir_error=$$(mkdir "$(GATE_LOCK)" 2>&1) || mkdir_status=$$?; \
		if [ "$$mkdir_status" -eq 0 ]; then \
			python3 tools/ci/gate.py owner --lock "$(GATE_LOCK)" --pid "$$PPID" --token "$$GATE_LOCK_TOKEN" || { rmdir "$(GATE_LOCK)"; exit 1; }; break; \
		fi; \
		if [ -d "$(GATE_LOCK)" ]; then \
			if python3 tools/ci/gate.py stale --lock "$(GATE_LOCK)"; then continue; fi; \
			absent_failures=0; \
		elif [ -e "$(GATE_LOCK)" ] || [ -L "$(GATE_LOCK)" ]; then \
			echo "gate-lock: failed to create lock at $(GATE_LOCK): $$mkdir_error" >&2; \
			exit 1; \
		else \
			absent_failures=$$((absent_failures + 1)); \
			if [ "$$absent_failures" -ge "$$max_absent_failures" ]; then \
				echo "gate-lock: failed to create lock at $(GATE_LOCK): $$mkdir_error" >&2; \
				exit 1; \
			fi; \
			continue; \
		fi; \
		if [ "$$waited" -ge "$(TE_GATE_LOCK_WAIT)" ]; then \
			echo "gate-lock: another build/verification owns the lock at $(GATE_LOCK) (busy after $${waited}s, not retrying)" >&2; \
			echo "gate-lock: to wait for it, retry with: TE_GATE_LOCK_WAIT=1800 make $(if $(MAKECMDGOALS),$(MAKECMDGOALS),build-daemon)" >&2; \
			echo "gate-lock: do not delete an active lock" >&2; \
			exit 17; \
		fi; \
		sleep 1; waited=$$((waited + 1)); \
	done

gate-lock-release:
	@python3 tools/ci/gate.py release --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN"

verify-fast: gate-lock-acquire
	@trap 'status=$$?; trap - EXIT; python3 tools/ci/gate.py release --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN" || status=1; rm -f "$(GATE_RAW_LOG).fast.verdict" || status=1; exit "$$status"' EXIT; \
	python3 tools/ci/gate.py preflight --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --log "$(GATE_RAW_LOG).fast.verdict" || exit 1; \
	set --; \
	sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ] && [ "$(CLI_HOST_OS)" = Darwin ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path 2>/dev/null) || sdk=; fi; \
	if [ -n "$$sdk" ]; then \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'verify-fast: MACOS_SDK does not point to a complete macOS SDK directory' >&2; exit 1; }; \
		set -- "--macos-sdk=$$sdk"; \
	fi; \
	rm -f .gate.fast.log .gate.fast.sha; \
	if [ -z "$$(git status --porcelain --untracked-files=all)" ]; then \
		python3 tools/ci/gate.py verify --stream --log .gate.fast.log --stamp .gate.fast.sha --raw "$(GATE_RAW_LOG)" --silence-seconds "$(GATE_SILENCE_SECONDS)" --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN" -- $(GATE_DAGGER_RUN) verify --source=. --tests=false --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) "$$@"; \
	else \
		python3 tools/ci/gate.py run --stream --log "$(GATE_RAW_LOG).fast.verdict" --raw "$(GATE_RAW_LOG)" --silence-seconds "$(GATE_SILENCE_SECONDS)" --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN" -- $(GATE_DAGGER_RUN) verify --source=. --tests=false --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) "$$@"; \
	fi

verify: gate-lock-acquire
	@trap 'python3 tools/ci/gate.py release --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN"' EXIT; \
	rm -f .gate.log .gate.sha; \
	python3 tools/ci/gate.py preflight --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --log .gate.log || exit 1; \
	set --; \
	sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ] && [ "$(CLI_HOST_OS)" = Darwin ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path 2>/dev/null) || sdk=; fi; \
	if [ -n "$$sdk" ]; then \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { printf '%s\n' 'GATE RED' 'verify: MACOS_SDK does not point to a complete macOS SDK directory' > .gate.log; echo 'verify: MACOS_SDK does not point to a complete macOS SDK directory' >&2; exit 1; }; \
		set -- "--macos-sdk=$$sdk"; \
	fi; \
	python3 tools/ci/gate.py verify --stream --log .gate.log --stamp .gate.sha --raw "$(GATE_RAW_LOG)" --silence-seconds "$(GATE_SILENCE_SECONDS)" --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN" -- $(GATE_DAGGER_RUN) verify --source=. --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) $(GATE_REPORT_ALL_ARG) "$$@"

.PHONY: test-youtrack
test-youtrack:
	$(DAGGER_RUN) youtrack-tests --source=.

.PHONY: test-hooks
test-hooks:
	$(DAGGER_RUN) hook-tests --source=.

.PHONY: test-agentq
test-agentq:
	$(DAGGER_RUN) agentq-tests --source=.

.PHONY: test-agentq-web
test-agentq-web: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) agentq-web --source=.


.PHONY: test-ci-failure-session _ci-failure-session _ci-inspect-failure-session

test-ci-failure-session:
	python3 tools/ci/probe_failure_session.py

_ci-failure-session: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) failure-session-probe --run-id="$(PROBE_ID)"

_ci-inspect-failure-session: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	$(DAGGER_RUN) inspect-failure-session-probe --run-id="$(PROBE_ID)"

DAEMON_TARGET_X86_64 := x86_64-unknown-linux-musl
DAEMON_TARGET_AARCH64 := aarch64-unknown-linux-musl
DAEMON_TARGET_MACOS := aarch64-apple-darwin
DAEMON_HOST_ARCH := $(shell uname -m)
DAEMON_TARGET ?= $(if $(filter x86_64,$(DAEMON_HOST_ARCH)),$(DAEMON_TARGET_X86_64),$(if $(filter aarch64 arm64,$(DAEMON_HOST_ARCH)),$(DAEMON_TARGET_AARCH64),))
export DAEMON_TARGET

.PHONY: build-daemon
build-daemon: gate-lock-acquire
	@set -eu; trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	case "$${DAEMON_TARGET:-}" in $(DAEMON_TARGET_AARCH64)|$(DAEMON_TARGET_X86_64)|$(DAEMON_TARGET_MACOS)) ;; *) echo "build-daemon: unsupported DAEMON_TARGET (detected host arch: $(DAEMON_HOST_ARCH)); set DAEMON_TARGET to one of: $(DAEMON_TARGET_AARCH64), $(DAEMON_TARGET_X86_64), $(DAEMON_TARGET_MACOS)" >&2; exit 1;; esac; \
	echo "build-daemon: using DAEMON_TARGET=$$DAEMON_TARGET"; \
	mkdir -p dist/daemon-bundles; \
	temporary=$$(mktemp -d dist/daemon-bundles/.export.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; preserve=0; \
		if [ -e "$$temporary/previous" ] || [ -L "$$temporary/previous" ]; then \
			if [ ! -e "dist/daemon-bundles/$$DAEMON_TARGET" ] && [ ! -L "dist/daemon-bundles/$$DAEMON_TARGET" ]; then \
				if ! mv "$$temporary/previous" "dist/daemon-bundles/$$DAEMON_TARGET"; then preserve=1; status=1; fi; \
			elif [ "$$status" -ne 0 ]; then preserve=1; fi; \
		fi; \
		if [ "$$preserve" -eq 1 ]; then echo "build-daemon: recovery bundle preserved at $$temporary/previous; restore it before retrying" >&2; else rm -rf "$$temporary" || status=1; fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	if [ "$$DAEMON_TARGET" = "$(DAEMON_TARGET_MACOS)" ]; then \
		sdk="$${MACOS_SDK:-}"; if [ -z "$$sdk" ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path); fi; \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'build-daemon: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
		$(DAGGER_RUN) daemon-macos-build --source=. --macos-sdk="$$sdk" export --path="$$temporary/bundle"; \
	else \
		$(DAGGER_RUN) daemon-build --source=. --target="$$DAEMON_TARGET" export --path="$$temporary/bundle"; \
	fi; \
	test -s "$$temporary/bundle/gitvane-daemon"; \
	test -s "$$temporary/bundle/manifest.json"; \
	if [ -e "dist/daemon-bundles/$$DAEMON_TARGET" ]; then mv "dist/daemon-bundles/$$DAEMON_TARGET" "$$temporary/previous"; fi; \
	mv "$$temporary/bundle" "dist/daemon-bundles/$$DAEMON_TARGET"

export HISTORY_BENCH_RUN_ID HISTORY_BENCH_REVISION
.PHONY: bench-history-index-range
bench-history-index-range: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
	test -n "$$HISTORY_BENCH_RUN_ID" && test -n "$$HISTORY_BENCH_REVISION" || exit 2; \
	$(DAGGER_RUN) history-index-range-benchmark --source=. --run-id="$$HISTORY_BENCH_RUN_ID" --revision-label="$$HISTORY_BENCH_REVISION"

export REMOTE_LIVE_TEST
TESTBIN_ARCH ?= native
.PHONY: remote-live-testbin
remote-live-testbin: gate-lock-acquire
	@set -eu; \
	test_name="$${REMOTE_LIVE_TEST:-live_remote}"; \
	mkdir -p dist/live-remote; \
	target="dist/live-remote/$$test_name"; \
	temporary=$$(mktemp dist/live-remote/.export.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; rm -f "$$temporary"; \
		if [ "$$status" -ne 0 ]; then rm -f "$$target"; fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	$(DAGGER_RUN) remote-live-test-bin --source=. --test-name="$$test_name" --arch="$(TESTBIN_ARCH)" export --path="$$temporary"; \
	test -s "$$temporary"; \
	chmod +x "$$temporary"; \
	mv "$$temporary" "$$target"

.PHONY: microvm-measurement-testbin
microvm-measurement-testbin: gate-lock-acquire
	@set -eu; \
	mkdir -p dist/microvm; \
	target="dist/microvm/agents_integration"; \
	temporary=$$(mktemp dist/microvm/.export.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; rm -f "$$temporary"; \
		if [ "$$status" -ne 0 ]; then rm -f "$$target"; fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	$(DAGGER_RUN) microvm-measurement-test-bin --source=. --arch="$(TESTBIN_ARCH)" export --path="$$temporary"; \
	test -s "$$temporary"; \
	chmod +x "$$temporary"; \
	mv "$$temporary" "$$target"

.PHONY: microvm-measurement-macos-testbin
microvm-measurement-macos-testbin: gate-lock-acquire
	@set -eu; \
	mkdir -p dist/microvm; \
	target="dist/microvm/agents_integration-macos-arm64"; \
	temporary=$$(mktemp dist/microvm/.export-macos.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; rm -f "$$temporary"; \
		if [ "$$status" -ne 0 ]; then rm -f "$$target"; fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	sdk="$${MACOS_SDK:-}"; if [ -z "$$sdk" ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path); fi; \
	test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'microvm-measurement-macos-testbin: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
	$(DAGGER_RUN) microvm-measurement-macos-test-bin --source=. --macos-sdk="$$sdk" export --path="$$temporary"; \
	test -s "$$temporary"; \
	chmod +x "$$temporary"; \
	mv "$$temporary" "$$target"

.PHONY: build-e2e-fixtures
build-e2e-fixtures: gate-lock-acquire
	@set -eu; \
	temporary=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		if [ -n "$$temporary" ]; then rm -f "$$temporary"; fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	mkdir -p dist/e2e; \
	temporary=$$(mktemp dist/e2e/.fixture.XXXXXX); \
	$(DAGGER_RUN) e-2-e-fixture-bin --source=. --arch="$(TESTBIN_ARCH)" export --path="$$temporary"; \
	test -s "$$temporary"; \
	chmod +x "$$temporary"; \
	mv "$$temporary" dist/e2e/e2e_fixtures

.PHONY: run-forge-e2e
run-forge-e2e: export FORGE_E2E_ARGS
run-forge-e2e:
	@python3 tools/e2e/run-forge

.PHONY: remote-vm-up remote-vm-down remote-vm-status
remote-vm-up:
	tools/remote-vm/vm up

remote-vm-down:
	tools/remote-vm/vm down

remote-vm-status:
	tools/remote-vm/vm status

TAURI_LINUX_AARCH64_TARGET := aarch64-unknown-linux-gnu
TAURI_LINUX_X86_64_TARGET := x86_64-unknown-linux-gnu
TAURI_LINUX_TARGETS := $(TAURI_LINUX_AARCH64_TARGET) $(TAURI_LINUX_X86_64_TARGET)
TAURI_MACOS_EXPERIMENTAL_TARGET := aarch64-apple-darwin

ifeq ($(CLI_HOST_OS),Darwin)
ifneq ($(filter arm64 aarch64,$(CLI_HOST_ARCH)),)
TAURI_HOST_TARGET := $(TAURI_MACOS_EXPERIMENTAL_TARGET)
endif
else ifeq ($(CLI_HOST_OS),Linux)
ifneq ($(filter x86_64 amd64,$(CLI_HOST_ARCH)),)
TAURI_HOST_TARGET := $(TAURI_LINUX_X86_64_TARGET)
else ifneq ($(filter aarch64 arm64,$(CLI_HOST_ARCH)),)
TAURI_HOST_TARGET := $(TAURI_LINUX_AARCH64_TARGET)
endif
endif
BUILD_TAURI_TARGET := $(if $(filter undefined,$(origin TAURI_TARGET)),$(TAURI_HOST_TARGET),$(TAURI_TARGET))
TAURI_TARGET ?= $(TAURI_LINUX_AARCH64_TARGET)
TAURI_QA_MCP ?= false
export TAURI_TARGET TAURI_QA_MCP
ifeq ($(BUILD_TAURI_TARGET),$(TAURI_MACOS_EXPERIMENTAL_TARGET))
BUILD_TAURI_GOAL := _tauri-macos-experimental-build
else ifeq ($(BUILD_TAURI_TARGET),$(TAURI_LINUX_AARCH64_TARGET))
BUILD_TAURI_GOAL := _tauri-build
else ifeq ($(BUILD_TAURI_TARGET),$(TAURI_LINUX_X86_64_TARGET))
BUILD_TAURI_GOAL := _tauri-build
endif
ifneq ($(filter build,$(MAKECMDGOALS)),)
ifeq ($(BUILD_TAURI_GOAL),)
$(error build: unsupported host $(CLI_HOST_OS)/$(CLI_HOST_ARCH) or TAURI_TARGET '$(BUILD_TAURI_TARGET)')
endif
endif
.PHONY: build
build: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
		$(MAKE) --no-print-directory generate-types; \
		$(MAKE) --no-print-directory $(BUILD_TAURI_GOAL) TAURI_TARGET="$(BUILD_TAURI_TARGET)"

.PHONY: tauri-build
tauri-build: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
		$(MAKE) --no-print-directory _tauri-build

_tauri-build:
	@set -eu; \
	case " $(TAURI_LINUX_TARGETS) " in *" $$TAURI_TARGET "*) ;; *) echo "Unsupported native Tauri target" >&2; exit 2;; esac; \
	case "$$TAURI_QA_MCP" in true|false) ;; *) echo "TAURI_QA_MCP must be true or false" >&2; exit 2;; esac; \
	variant=release; if [ "$$TAURI_QA_MCP" = true ]; then variant=qa-mcp; fi; \
	$(DAGGER_RUN) tauri-build --source=. --target="$(TAURI_TARGET)" --qa-mcp="$(TAURI_QA_MCP)" export --path="dist/tauri/$$TAURI_TARGET/$$variant"

.PHONY: tauri-macos-experimental-build
tauri-macos-experimental-build: gate-lock-acquire
	@trap '$(MAKE) --no-print-directory gate-lock-release' EXIT; \
		$(MAKE) --no-print-directory _tauri-macos-experimental-build

_tauri-macos-experimental-build:
	@set -eu; temporary=; destination=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		preserve=0; \
		if [ -n "$$temporary" ] && { [ -e "$$temporary/previous" ] || [ -L "$$temporary/previous" ]; }; then \
			if [ ! -e "$$destination" ] && [ ! -L "$$destination" ]; then \
				if ! mv "$$temporary/previous" "$$destination"; then preserve=1; status=1; fi; \
			elif [ "$$status" -ne 0 ]; then preserve=1; fi; \
		fi; \
		if [ -n "$$temporary" ]; then \
			if [ "$$preserve" -eq 1 ]; then echo "tauri-macos-experimental-build: recovery artifact preserved at $$temporary/previous; restore it before retrying" >&2; \
			else rm -rf "$$temporary" || status=1; fi; \
		fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	case "$$TAURI_QA_MCP" in true|false) ;; *) echo "TAURI_QA_MCP must be true or false" >&2; exit 2;; esac; \
	sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path); fi; \
	test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'tauri-macos-experimental-build: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
	status=$$(git status --porcelain); test -z "$$status" || { echo 'tauri-macos-experimental-build: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$(git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'tauri-macos-experimental-build: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'tauri-macos-experimental-build: HEAD must be a full commit ID' >&2; exit 1; }; \
	variant=release; if [ "$$TAURI_QA_MCP" = true ]; then variant=qa-mcp; fi; \
	destination="dist/tauri-experimental/$(TAURI_MACOS_EXPERIMENTAL_TARGET)/$$variant"; \
	mkdir -p "$$(dirname "$$destination")"; \
	temporary=$$(mktemp -d "$$(dirname "$$destination")/.export.XXXXXX"); \
	$(DAGGER_RUN) tauri-macos-experimental-build --source=. --macos-sdk="$$sdk" --qa-mcp="$(TAURI_QA_MCP)" --source-revision="$$revision" export --path="$$temporary/bundle"; \
	test -s "$$temporary/bundle/ngg"; \
	test -x "$$temporary/bundle/ngg"; \
	test "$$(cat "$$temporary/bundle/source-revision.txt")" = "$$revision"; \
	if [ -e "$$destination" ] || [ -L "$$destination" ]; then mv "$$destination" "$$temporary/previous"; fi; \
	mv "$$temporary/bundle" "$$destination"; \
	echo "Experimental macOS Tauri executable exported to $$destination/ngg"

TAURI_BUNDLE_LINUX_TARGETS := aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu
TAURI_BUNDLE_MACOS_TARGETS := aarch64-apple-darwin x86_64-apple-darwin
export TAURI_BUNDLE_TARGET
.PHONY: tauri-bundle
tauri-bundle: gate-lock-acquire
	@set -eu; temporary=; destination=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		preserve=0; \
		if [ -n "$$temporary" ] && { [ -e "$$temporary/previous" ] || [ -L "$$temporary/previous" ]; }; then \
			if [ ! -e "$$destination" ] && [ ! -L "$$destination" ]; then \
				if ! mv "$$temporary/previous" "$$destination"; then preserve=1; status=1; fi; \
			elif [ "$$status" -ne 0 ]; then preserve=1; fi; \
		fi; \
		if [ -n "$$temporary" ]; then \
			if [ "$$preserve" -eq 1 ]; then echo "tauri-bundle: recovery artifact preserved at $$temporary/previous; restore it before retrying" >&2; \
			else rm -rf "$$temporary" || status=1; fi; \
		fi; \
		$(MAKE) --no-print-directory gate-lock-release || status=1; exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	target="$${TAURI_BUNDLE_TARGET:-}"; kind=; \
	for candidate in $(TAURI_BUNDLE_LINUX_TARGETS); do if [ "$$target" = "$$candidate" ]; then kind=linux; fi; done; \
	for candidate in $(TAURI_BUNDLE_MACOS_TARGETS); do if [ "$$target" = "$$candidate" ]; then kind=macos; fi; done; \
	test -n "$$kind" || { echo "tauri-bundle: set TAURI_BUNDLE_TARGET to one of: $(TAURI_BUNDLE_LINUX_TARGETS) $(TAURI_BUNDLE_MACOS_TARGETS)" >&2; exit 2; }; \
	sdk=; \
	if [ "$$kind" = macos ]; then \
		sdk="$${MACOS_SDK:-}"; \
		if [ -z "$$sdk" ]; then sdk=$$(xcrun --sdk macosx --show-sdk-path); fi; \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'tauri-bundle: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
	fi; \
	status=$$(git status --porcelain); test -z "$$status" || { echo 'tauri-bundle: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$(git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'tauri-bundle: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'tauri-bundle: HEAD must be a full commit ID' >&2; exit 1; }; \
	destination="dist/tauri-bundles/$$target"; \
	mkdir -p dist/tauri-bundles; \
	temporary=$$(mktemp -d dist/tauri-bundles/.export.XXXXXX); \
	if [ "$$kind" = linux ]; then \
		$(DAGGER_RUN) tauri-linux-bundle --source=. --target="$$target" --source-revision="$$revision" export --path="$$temporary/bundle"; \
		set -- "$$temporary"/bundle/*.deb; test "$$#" -eq 1 && test -s "$$1"; \
		set -- "$$temporary"/bundle/*.AppImage; test "$$#" -eq 1 && test -s "$$1"; \
	else \
		$(DAGGER_RUN) tauri-macos-bundle --source=. --macos-sdk="$$sdk" --target="$$target" --source-revision="$$revision" export --path="$$temporary/bundle"; \
		set -- "$$temporary"/bundle/*.app/Contents/MacOS/*; test "$$#" -eq 2; \
		test -x "$$temporary"/bundle/*.app/Contents/MacOS/ngg; \
		test -x "$$temporary"/bundle/*.app/Contents/MacOS/gitvane-structural-helper; \
	fi; \
	test "$$(cat "$$temporary/bundle/source-revision.txt")" = "$$revision"; \
	if [ -e "$$destination" ] || [ -L "$$destination" ]; then mv "$$destination" "$$temporary/previous"; fi; \
	mv "$$temporary/bundle" "$$destination"; \
	echo "Tauri $$kind bundle exported to $$destination"
