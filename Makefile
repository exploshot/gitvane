override SHELL := bash
override .SHELLFLAGS := -eu -o pipefail -c
override MAKE := make
ifeq ($(origin MAKECMDGOALS),command line)
$(error MAKECMDGOALS cannot be overridden)
endif
override MAKECMDGOALS := $(MAKECMDGOALS)

override GATE_SCRIPT := tools/ci/gate.py
override GATE_SILENCE_DEFAULT_SECONDS := 1000
GATE_SILENCE_SECONDS ?= $(GATE_SILENCE_DEFAULT_SECONDS)
export GATE_SILENCE_SECONDS
override shell-quote = '$(subst ','\'',$(1))'
override parse-silence = $(if $(filter file,$(origin GATE_SILENCE_SECONDS)),$(value GATE_SILENCE_DEFAULT_SECONDS),$(value GATE_SILENCE_SECONDS))
override GATE_PRECOMMAND := python3 tools/ci/gate.py precommand --label make-recipe --silence-seconds $(call shell-quote,$(parse-silence)) --

override DAGGER_ENV_FILES := .env.dagger .env.dagger.local
override DAGGER_SETTING_NAMES := _EXPERIMENTAL_DAGGER_RUNNER_HOST DOCKER_HOST LANE_CACHE_BUST GATE_CARGO_JOBS GATE_LANES VERIFY_REPORT_ALL
override DAGGER_SETTINGS := $(if $(wildcard .git $(DAGGER_ENV_FILES)),$(strip $(shell python3 tools/ci/gate.py precommand --label dagger-settings --sentinel __INVALID_DAGGER_VAR__ --silence-seconds $(call shell-quote,$(parse-silence)) -- python3 tools/ci/read_dagger_var.py --settings $(DAGGER_SETTING_NAMES) -- $(DAGGER_ENV_FILES))))
override read-dagger-var = $(patsubst $(1)=%,%,$(filter $(1)=%,$(DAGGER_SETTINGS)))
override GATE_PATH_RESULT :=
override git-path = $(eval override GATE_PATH_RESULT := $(strip $(shell python3 tools/ci/gate.py precommand --label git-path --sentinel __INVALID_GIT_PATH__ --silence-seconds $(call shell-quote,$(parse-silence)) -- git rev-parse --git-path "$(1)")))$(if $(filter __INVALID_GIT_PATH__,$(GATE_PATH_RESULT)),$(error Cannot resolve Git path $(1)),$(if $(GATE_PATH_RESULT),$(GATE_PATH_RESULT),$(error Empty Git path $(1))))

DAGGER_ENGINE := $(if $(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(call read-dagger-var,_EXPERIMENTAL_DAGGER_RUNNER_HOST))
DAGGER_DOCKER_HOST := $(if $(DOCKER_HOST),$(DOCKER_HOST),$(call read-dagger-var,DOCKER_HOST))
DAGGER_CACHE_SLOT ?=

override DAGGER_ENGINE_OPTIONAL :=
override DAGGER_LOCAL_DEFAULT :=
override DAGGER_VERSION :=
ifeq ($(origin DAGGER_ENGINE),command line)
override DAGGER_ENGINE_OPTIONAL := yes
endif
export DAGGER_ENGINE_OPTIONAL
ifeq ($(DAGGER_ENGINE),)
override DAGGER_LOCAL_DEFAULT := yes
ifeq ($(DAGGER_ENGINE_OPTIONAL),)
override DAGGER_VERSION := $(strip $(shell $(GATE_PRECOMMAND) sed -n 's/^[[:space:]]*daggerVersion = "\([^"]*\)";[[:space:]]*$$/\1/p' flake.nix))
ifeq ($(DAGGER_VERSION),)
$(error unable to read daggerVersion from flake.nix)
endif
override DAGGER_ENGINE := docker-image://registry.dagger.io/engine:v$(DAGGER_VERSION)
endif
endif

override _EXPERIMENTAL_DAGGER_RUNNER_HOST := $(DAGGER_ENGINE)
export _EXPERIMENTAL_DAGGER_RUNNER_HOST
ifeq ($(DAGGER_LOCAL_DEFAULT),yes)
ifeq ($(origin DAGGER_DOCKER_HOST),command line)
else ifneq ($(filter environment command line,$(origin DOCKER_HOST)),)
override DAGGER_DOCKER_HOST := $(DOCKER_HOST)
else
override DAGGER_DOCKER_HOST :=
endif
endif
override DOCKER_HOST := $(DAGGER_DOCKER_HOST)
ifneq ($(DOCKER_HOST),)
export DOCKER_HOST
else
unexport DOCKER_HOST
endif

override DAGGER_PREFLIGHT :=
override DAGGER_DEV_SHELL := nix develop --command
override DAGGER_CALL := dagger call --progress plain
override DAGGER_CACHE_SLOT_ARG = $(if $(DAGGER_CACHE_SLOT), --cache-slot=$(call shell-quote,$(DAGGER_CACHE_SLOT)),)
override DAGGER_RUN := python3 $(GATE_SCRIPT) lane --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(DAGGER_CALL) -m ci$(DAGGER_CACHE_SLOT_ARG)
override WATCH_DAGGER_CALL := python3 $(GATE_SCRIPT) lane --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(DAGGER_CALL)
override GATE_DAGGER_RUN := $(DAGGER_CALL) -m ci$(DAGGER_CACHE_SLOT_ARG)
override LANE_CACHE_BUST := $(call read-dagger-var,LANE_CACHE_BUST)
override LANE_RUN_ID := $(if $(LANE_CACHE_BUST),$(shell $(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())'),)
override GATE_LOCK = $(strip $(shell python3 tools/ci/gate.py precommand --label lock-path --silence-seconds $(call shell-quote,$(parse-silence)) -- python3 $(GATE_SCRIPT) lock-path --engine $(call shell-quote,$(DAGGER_ENGINE)) --docker-host $(call shell-quote,$(DAGGER_DOCKER_HOST)) --cache-slot $(call shell-quote,$(DAGGER_CACHE_SLOT))))
override GATE_EVIDENCE_LOCK = $(call git-path,gate.evidence.lock)
override GATE_RAW_LOG = $(call git-path,gate.raw.log)
override GATE_LOG := .gate.log
override GATE_SHA := .gate.sha
override GATE_FAST_LOG := .gate.fast.log
override GATE_FAST_SHA := .gate.fast.sha
TE_GATE_LOCK_WAIT ?= 0
export TE_GATE_LOCK_WAIT
override GATE_CARGO_JOBS := $(call read-dagger-var,GATE_CARGO_JOBS)
override GATE_LANES := $(call read-dagger-var,GATE_LANES)
override VERIFY_REPORT_ALL := $(call read-dagger-var,VERIFY_REPORT_ALL)
override GATE_REPORT_ALL_ARG := $(if $(filter 1,$(VERIFY_REPORT_ALL)),--report-all=true,)
override LANE_PACKAGE := $(LANE_PACKAGE)
override LANE_TESTS := $(LANE_TESTS)
override GATE_LANE_ARGS = $(if $(or $(LANE_PACKAGE),$(LANE_TESTS)),--lane-package="$(LANE_PACKAGE)" --lane-tests="$(LANE_TESTS)",)
override GATE_SIZING_ARGS = $(if $(GATE_CARGO_JOBS),--cargo-jobs="$(GATE_CARGO_JOBS)",) $(if $(GATE_LANES),--lane-concurrency="$(GATE_LANES)",)
ifneq ($(findstring __INVALID_DAGGER_VAR__,$(DAGGER_ENGINE) $(DAGGER_DOCKER_HOST) $(GATE_CARGO_JOBS) $(GATE_LANES) $(LANE_CACHE_BUST) $(VERIFY_REPORT_ALL))$(filter-out $(addsuffix =%,$(DAGGER_SETTING_NAMES)) __MISSING_DAGGER_MAIN_WORKTREE__,$(DAGGER_SETTINGS)),)
$(error Invalid .env.dagger assignment)
endif
ifneq ($(filter __MISSING_DAGGER_MAIN_WORKTREE__,$(DAGGER_SETTINGS)),)
$(error Dagger main worktree is unavailable)
endif
ifneq ($(filter-out 0 1,$(VERIFY_REPORT_ALL)),)
$(error VERIFY_REPORT_ALL must be 0 or 1)
endif

override GATED_TARGETS := install-cli build-cli fmt lint test generate-types check-ipc-bindings capture-ipc-bindings-contract generate-lockfile generate-web-lockfile generate-cargo-lockfile generate-license-notices test-store-sql lint-musl generate-tauri-mcp-lockfile generate-tauri-mcp-cargo-lockfile test-tauri-mcp check-tauri-mcp test-history-index test-package soak test-review-integration test-review-scale test-tauri-wdio test-watch-recovery test-lease-contracts test-repository-leases test-review-contracts test-daemon-lifecycle test-daemon-bootstrap-contract test-runtime-ownership measure-restack-representative measure-restack-renames test-owned-worker test-fe test-cargo-snapshot license-audit test-ci guest-image sidecars nix-package test-e2e-auto-fast-fixtures test-e2e-auto-fast test-e2e-auto-scale-fixture test-e2e-driver-fast test-e2e-driver-incus typecheck lint-fe verify-fast verify test-youtrack test-hooks test-agentq test-agentq-web _ci-failure-session _ci-inspect-failure-session build-daemon bench-history-index-range remote-live-testbin microvm-measurement-testbin microvm-measurement-macos-testbin build-e2e-fixtures build tauri-build _tauri-build tauri-macos-experimental-build _tauri-macos-experimental-build tauri-bundle gpui-macos-binary gpui-linux-binary
override GATE_WRAP :=
ifneq ($(filter $(GATED_TARGETS),$(MAKECMDGOALS)),)
ifneq ($(shell $(GATE_PRECOMMAND) python3 $(GATE_SCRIPT) lock-held --lock "$(GATE_LOCK)" --evidence-lock "$(GATE_EVIDENCE_LOCK)" && echo held),held)
override GATE_WRAP := 1
endif
endif

ifeq ($(GATE_WRAP),1)
.PHONY: $(MAKECMDGOALS) gate-wrapped
$(MAKECMDGOALS): gate-wrapped
gate-wrapped:
	@python3 $(GATE_SCRIPT) locked-shell --lock "$(GATE_LOCK)" --evidence-lock "$(GATE_EVIDENCE_LOCK)" --wait "$${TE_GATE_LOCK_WAIT}" --goal "$(MAKECMDGOALS)" --log "$(if $(filter verify-fast,$(MAKECMDGOALS)),$(GATE_FAST_LOG),$(GATE_LOG))" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- -eu -o pipefail -c '$(MAKE) --no-print-directory $(MAKECMDGOALS)'
else
.PHONY: fmt lint test test-fe verify-fast verify generate-types check-ipc-bindings capture-ipc-bindings-contract generate-lockfile generate-web-lockfile generate-cargo-lockfile generate-license-notices lint-musl typecheck lint-fe test-repository-leases build _tauri-build _tauri-macos-experimental-build

.PHONY: submodules
$(GATED_TARGETS): | submodules
submodules:
	$(GATE_PRECOMMAND) git submodule update --init

.PHONY: repin
repin:
	$(GATE_PRECOMMAND) python3 tools/ci/repin.py

fmt:
	$(DAGGER_RUN) fmt --source=. export --path=.

override GATE_HOST_OS := $(shell $(GATE_PRECOMMAND) uname -s)
override GATE_HOST_ARCH := $(shell $(GATE_PRECOMMAND) uname -m)
CLI_HOST_OS ?= $(GATE_HOST_OS)
CLI_HOST_ARCH ?= $(GATE_HOST_ARCH)
CLI_HOST_TARGET = $(if $(filter Darwin,$(CLI_HOST_OS)),aarch64-apple-darwin,$(if $(filter Linux,$(CLI_HOST_OS)),$(if $(filter x86_64 amd64,$(CLI_HOST_ARCH)),x86_64-unknown-linux-gnu,$(if $(filter aarch64 arm64,$(CLI_HOST_ARCH)),aarch64-unknown-linux-gnu,)),))
CLI_TARGET ?= $(CLI_HOST_TARGET)
export MACOS_SDK
export CLI_TARGET
CLI_INSTALL_DIR ?= ../ngg-tools
export CLI_INSTALL_DIR
.PHONY: print-cli-target
print-cli-target:
	@printf '%s\n' "$${CLI_TARGET:-}"

.PHONY: build-cli
build-cli:
	@set -eu; temporary=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		if [ -n "$$temporary" ]; then $(GATE_PRECOMMAND) rm -rf "$$temporary" || status=1; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	target="$${CLI_TARGET:-}"; \
	test -n "$$target" || { echo 'build-cli: no CLI_TARGET for this host; pass CLI_TARGET explicitly' >&2; exit 1; }; \
	status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || { echo 'build-cli: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'build-cli: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'build-cli: HEAD must be a full commit ID' >&2; exit 1; }; \
	case "$$target" in \
		aarch64-apple-darwin) sdk="$${MACOS_SDK:-}"; \
			if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
			test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'build-cli: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
			set -- cli-build --source=. --macos-sdk="$$sdk" --build-commit="$$revision" ;; \
		x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu|x86_64-unknown-linux-musl|aarch64-unknown-linux-musl) \
			set -- cli-build-linux --source=. --target="$$target" --build-commit="$$revision" ;; \
		*) echo "build-cli: unsupported CLI_TARGET $$target" >&2; exit 1 ;; \
	esac; \
	$(GATE_PRECOMMAND) mkdir -p "dist/cli/$$target"; \
	temporary=$$($(GATE_PRECOMMAND) mktemp -d "dist/cli/$$target/.bundle.XXXXXX"); \
	$(DAGGER_RUN) "$$@" export --path="$$temporary"; \
	$(GATE_PRECOMMAND) python3 tools/ci/install_cli.py "$$temporary" "dist/cli/$$target"; \
	echo "CLI exported to dist/cli/$$target"

.PHONY: install-cli
install-cli: build-cli
	@$(GATE_PRECOMMAND) python3 tools/ci/install_cli.py "dist/cli/$$CLI_TARGET" "$$CLI_INSTALL_DIR" && \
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
override GITHUB_SCHEMA_SUBMODULE := crates/providers/graphql/octokit
override GITHUB_SCHEMA_FILE := schema.graphql
override GITLINK_OBJECT_TYPE := commit
override IPC_BASELINE_SLOT_CHECK = $(if $(DAGGER_CACHE_SLOT),$(GATE_PRECOMMAND) python3 tools/ci/module_cache_slot.py "$$baseline_source/ci"; ,)

capture-ipc-bindings-contract:
	@set -eu; \
	temporary=; baseline_source=; baseline_export=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		if [ -n "$$temporary" ]; then $(GATE_PRECOMMAND) rm -f "$$temporary" || status=1; fi; \
		if [ -n "$$baseline_export" ]; then $(GATE_PRECOMMAND) rm -rf "$$baseline_export" || status=1; fi; \
		if [ -n "$$baseline_source" ]; then $(GATE_PRECOMMAND) rm -rf "$$baseline_source" || status=1; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	baseline="$${IPC_BASELINE_COMMIT:-}"; \
	test -n "$$baseline" || { echo "capture-ipc-bindings-contract: IPC_BASELINE_COMMIT is required" >&2; exit 1; }; \
	resolved=$$($(GATE_PRECOMMAND) git rev-parse "$$baseline^{commit}"); \
	test "$$baseline" = "$$resolved" || { echo "capture-ipc-bindings-contract: baseline must be a full commit SHA" >&2; exit 1; }; \
	$(GATE_PRECOMMAND) git merge-base --is-ancestor "$$baseline" HEAD || { echo "capture-ipc-bindings-contract: baseline must be an ancestor of HEAD" >&2; exit 1; }; \
	status=$$($(GATE_PRECOMMAND) git status --porcelain=v1 --untracked-files=all); \
	test -z "$$status" || { echo "capture-ipc-bindings-contract: worktree must be pristine" >&2; exit 1; }; \
	ticket="$${IPC_REBASELINE_TICKET:-}"; \
	manifest_commit="$$baseline"; rebaseline_argument=; \
	if [ -n "$$ticket" ]; then \
		[[ "$$ticket" =~ ^NGG-[1-9][0-9]*$$ ]] || { echo "capture-ipc-bindings-contract: IPC_REBASELINE_TICKET must name a YouTrack issue such as NGG-323" >&2; exit 1; }; \
		manifest_commit=$$($(GATE_PRECOMMAND) git rev-parse 'HEAD^{commit}'); \
		rebaseline_argument="--rebaseline-ticket=$$ticket"; \
		echo "capture-ipc-bindings-contract: $$ticket declares an intentional IPC change; rebaselining $$baseline to $$manifest_commit"; \
	fi; \
	workspace=$$(pwd -P); \
	baseline_source=$$($(GATE_PRECOMMAND) mktemp -d "$${TMPDIR:-/tmp}/ngg-ipc-baseline.XXXXXX"); \
	baseline_export=$$($(GATE_PRECOMMAND) mktemp -d "$${TMPDIR:-/tmp}/ngg-ipc-export.XXXXXX"); \
	$(GATE_PRECOMMAND) bash -o pipefail -c 'git archive "$$1" | tar -x -C "$$2"' -- "$$baseline" "$$baseline_source"; \
	schema_link=$$($(GATE_PRECOMMAND) git ls-tree "$$baseline" -- "$(GITHUB_SCHEMA_SUBMODULE)"); \
	if [ -n "$$schema_link" ]; then \
		read -r schema_mode schema_type schema_commit schema_path <<< "$$schema_link"; \
		test "$$schema_type" = "$(GITLINK_OBJECT_TYPE)" || { echo "capture-ipc-bindings-contract: $$schema_path is not a submodule in $$baseline" >&2; exit 1; }; \
		$(GATE_PRECOMMAND) bash -o pipefail -c 'mkdir -p "$$4/$$1" && git -C "$$1" archive "$$2" "$$3" | tar -x -C "$$4/$$1"' -- "$(GITHUB_SCHEMA_SUBMODULE)" "$$schema_commit" "$(GITHUB_SCHEMA_FILE)" "$$baseline_source"; \
	fi; \
	$(IPC_BASELINE_SLOT_CHECK)$(WATCH_DAGGER_CALL) -m "$$baseline_source/ci"$(DAGGER_CACHE_SLOT_ARG) generate-types --source="$$baseline_source" export --path="$$baseline_export/generated"; \
	baseline_bindings="$$baseline_export/generated/bindings.ts"; \
	test -f "$$baseline_bindings" && test ! -L "$$baseline_bindings" && test -s "$$baseline_bindings" || { echo "capture-ipc-bindings-contract: baseline generation produced no regular bindings file" >&2; exit 1; }; \
	temporary=$$($(GATE_PRECOMMAND) mktemp "$$workspace/.gate.ipc-bindings-v1.XXXXXX"); \
	$(WATCH_DAGGER_CALL) -m "$$workspace/ci"$(DAGGER_CACHE_SLOT_ARG) ipc-bindings-contract --source="$$workspace" --baseline-bindings="$$baseline_bindings" --baseline-commit="$$manifest_commit" $$rebaseline_argument export --path="$$temporary"; \
	test -s "$$temporary" || { echo "capture-ipc-bindings-contract: capture produced no manifest" >&2; exit 1; }; \
	$(GATE_PRECOMMAND) mv "$$temporary" "$(IPC_BINDINGS_CONTRACT)"; temporary=

override define export-lockfile
	@temporary=$$($(GATE_PRECOMMAND) mktemp "$(dir $(1)).$(notdir $(1)).XXXXXX"); \
	trap '$(GATE_PRECOMMAND) rm -f "$$temporary"' EXIT; \
	$(DAGGER_RUN) $(2) --source=. export --path="$$temporary" || { echo "$(1): generation or validation failed" >&2; exit 1; }; \
	test -s "$$temporary" || { echo "$(1): export produced no nonempty lockfile" >&2; exit 1; }; \
	$(GATE_PRECOMMAND) mv "$$temporary" "$(1)"
endef

generate-lockfile:
	$(call export-lockfile,pnpm-lock.yaml,lock)

generate-web-lockfile:
	$(call export-lockfile,tools/agent-queue/web/pnpm-lock.yaml,web-lock)

generate-cargo-lockfile:
	$(call export-lockfile,Cargo.lock,cargo-lock)

generate-license-notices:
	$(call export-lockfile,THIRD_PARTY_NOTICES.txt,license-notices --run-id="$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())')")

.PHONY: test-store-sql
test-store-sql:
	@set -eu; \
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
test-package:
	@set -eu; \
	$(DAGGER_RUN) package-tests --source=. --package-name='$(PACKAGE)' --test-target='$(TEST_TARGET)' --filter='$(FILTER)'

.PHONY: soak
soak:
	@$(GATE_PRECOMMAND) python3 tools/ci/soak.py validate $(call shell-quote,$(SOAK_PACKAGE)) $(call shell-quote,$(SOAK_RUNS)) $(call shell-quote,$(SOAK_FILTER)); \
	run_id=$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())'); \
	$(DAGGER_RUN) soak --source=. --package-name=$(call shell-quote,$(SOAK_PACKAGE)) --filter=$(call shell-quote,$(SOAK_FILTER)) --runs=$(call shell-quote,$(SOAK_RUNS)) --run-id="$$run_id"

.PHONY: test-review-integration
test-review-integration:
	@set -eu; \
	$(DAGGER_RUN) review-integration-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-review-scale
test-review-scale:
	@set -eu; \
	$(DAGGER_RUN) review-scale-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-tauri-wdio
test-tauri-wdio:
	@set -eu; \
	$(DAGGER_RUN) tauri-wdio --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-watch-recovery
test-watch-recovery:
	@set -eu; \
	$(DAGGER_RUN) watch-recovery-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-lease-contracts
test-lease-contracts:
	@set -eu; \
	$(DAGGER_RUN) lease-contracts --source=.

.PHONY: test-repository-leases
test-repository-leases:
	@set -eu; \
	$(DAGGER_RUN) repository-lease-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-review-contracts
test-review-contracts:
	@set -eu; \
	$(DAGGER_RUN) review-contracts --source=.

.PHONY: test-daemon-lifecycle
test-daemon-lifecycle:
	@set -eu; \
	$(DAGGER_RUN) daemon-lifecycle-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-daemon-bootstrap-contract
test-daemon-bootstrap-contract:
	@set -eu; \
	$(DAGGER_RUN) daemon-bootstrap-contract --source=.

.PHONY: test-runtime-ownership
test-runtime-ownership:
	@set -eu; \
	$(DAGGER_RUN) runtime-ownership-tests --source=. --run-id="$(LANE_RUN_ID)"

REPRESENTATIVE_SNAPSHOT ?=
.PHONY: measure-restack-representative
measure-restack-representative:
	@set -eu; \
	test -f "$(REPRESENTATIVE_SNAPSHOT)" || { echo "set REPRESENTATIVE_SNAPSHOT to the approved archive" >&2; exit 1; }; \
	$(DAGGER_RUN) restack-representative-measurement --source=. --snapshot="$(REPRESENTATIVE_SNAPSHOT)" --run-id="$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: measure-restack-renames
measure-restack-renames:
	@set -eu; \
	$(DAGGER_RUN) restack-rename-measurement --source=. --run-id="$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: test-owned-worker
test-owned-worker:
	@set -eu; \
	$(DAGGER_RUN) owned-worker-tests --source=.

test-fe:
	$(DAGGER_RUN) vitest --source=.

.PHONY: test-cargo-snapshot
test-cargo-snapshot:
	@set -eu; \
	$(DAGGER_RUN) cargo-snapshot-tests --source=. --run-id="$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: license-audit
license-audit:
	@set -eu; \
	$(DAGGER_RUN) license-audit --source=. --run-id="$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())')"

.PHONY: test-ci
test-ci:
	$(DAGGER_RUN) ci-tests --source=.

GUEST_IMAGE_ARCH ?=
GUEST_IMAGE_REBUILD ?= false
ifeq ($(origin GUEST_IMAGE_DEV_REGISTRY),undefined)
GUEST_IMAGE_DEV_REGISTRY := $(shell $(GATE_PRECOMMAND) python3 tools/ci/read_guest_registry.py .env.guest-registry)
endif
export GUEST_IMAGE_DEV_REGISTRY
.PHONY: guest-image
guest-image:
	@set -eu; \
	$(GATE_PRECOMMAND) mkdir -p dist/guest-images; \
	$(DAGGER_RUN) guest-image --source=. --arch="$(GUEST_IMAGE_ARCH)" --rebuild="$(GUEST_IMAGE_REBUILD)" export --path="dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)"; \
	$(GATE_PRECOMMAND) python3 nix/verify-guest-kernel.py "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/kernel" "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/kernel.config" "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/kernel.required.config" "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/manifest.json"

GUEST_IMAGE_PINS_FILE ?=
export GUEST_IMAGE_PINS_FILE
GUEST_IMAGE_ARTIFACT ?= base
export GUEST_IMAGE_ARTIFACT
.PHONY: guest-image-install
guest-image-install:
	$(GATE_PRECOMMAND) python3 tools/ci/install_guest_image.py

.PHONY: guest-image-dev-publish guest-image-dev-install
guest-image-dev-publish:
	@GUEST_IMAGE_ARCH="$(GUEST_IMAGE_ARCH)" $(GATE_PRECOMMAND) python3 tools/ci/publish_guest_image_dev.py

guest-image-dev-install:
	@GUEST_IMAGE_TRUST=dev GUEST_IMAGE_PINS_FILE="dist/guest-images/$(GUEST_IMAGE_ARCH)/dev-pins.txt" GUEST_IMAGE_ARTIFACT="$(GUEST_IMAGE_ARTIFACT)" $(GATE_PRECOMMAND) python3 tools/ci/install_guest_image.py

SIDECAR_ARCH ?=
.PHONY: sidecars
sidecars:
	@set -eu; \
	$(GATE_PRECOMMAND) mkdir -p dist/sidecars; \
	$(DAGGER_RUN) sidecar-bundle --source=. --arch="$(SIDECAR_ARCH)" export --path="dist/sidecars/$(if $(SIDECAR_ARCH),$(SIDECAR_ARCH),native)"

NIX_PACKAGE ?=
NIX_PACKAGE_ARCH ?=
.PHONY: nix-package
nix-package:
	@test -n "$(NIX_PACKAGE)" || { echo 'nix-package: set NIX_PACKAGE=<gitvane-daemon|gitvane-gpui>' >&2; exit 1; }
	@$(DAGGER_RUN) nix-package --source=. --package-name="$(NIX_PACKAGE)" --arch="$(NIX_PACKAGE_ARCH)"

.PHONY: test-e2e-auto-fast-fixtures
test-e2e-auto-fast-fixtures:
	@set -eu; \
	test -x dist/e2e/e2e_fixtures || { echo 'Run make build-e2e-fixtures first' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-auto-fast-fixtures --source=. --fixture-bin=dist/e2e/e2e_fixtures

.PHONY: test-e2e-auto-fast
test-e2e-auto-fast: export E2E_APP_BINARY
test-e2e-auto-fast:
	@runner=; forward_signal=; \
	cleanup() { status=$$?; trap '' INT TERM HUP; trap - EXIT; \
		if [ -n "$$runner" ]; then \
			if [ -n "$$forward_signal" ]; then kill -s "$$forward_signal" "$$runner" 2>/dev/null || :; fi; \
			wait "$$runner" || :; \
		fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'forward_signal=TERM; signal_status=130; [ -z "$$runner" ] || exit "$$signal_status"' INT; \
	trap 'forward_signal=TERM; signal_status=143; [ -z "$$runner" ] || exit "$$signal_status"' TERM; \
	trap 'forward_signal=HUP; signal_status=129; [ -z "$$runner" ] || exit "$$signal_status"' HUP; \
	test -x dist/e2e/e2e_fixtures || { echo 'Run make build-e2e-fixtures first' >&2; exit 1; }; \
	test -n "$${E2E_APP_BINARY:-}" && test -x "$$E2E_APP_BINARY" || { echo 'Set E2E_APP_BINARY to a Dagger-built debug QA MCP executable' >&2; exit 1; }; \
	$(GATE_PRECOMMAND) env -u DOCKER_HOST DOCKER_CONTEXT=default python3 -m unittest discover -s tools/e2e -p auto_fast_acceptance.py & runner=$$!; \
	if [ -n "$$forward_signal" ]; then exit "$$signal_status"; fi; \
	status=0; wait "$$runner" || status=$$?; runner=; exit "$$status"

.PHONY: test-e2e-auto-scale-ui
test-e2e-auto-scale-ui:
	@test -n "$(E2E_APP_BINARY)" && test -x "$(E2E_APP_BINARY)" || { echo 'Set E2E_APP_BINARY to a Dagger-built debug QA MCP executable' >&2; exit 1; }
	$(GATE_PRECOMMAND) python3 tools/e2e/auto_scale_ui.py

.PHONY: test-e2e-auto-scale-fixture
test-e2e-auto-scale-fixture:
	@set -eu; \
	test -n "$(INCUS_ENDPOINT)" && test -f "$(E2E_PUBLIC_KEY)" && test -f "$(INCUS_CA)" && test -f "$(INCUS_CERT)" && test -f "$(INCUS_KEY)" && test -n "$(E2E_INCUS_SOURCE)" && test -n "$(E2E_INCUS_FIXTURE_BINARY)" || { echo 'Set Incus credentials, E2E_INCUS_SOURCE and E2E_INCUS_FIXTURE_BINARY' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-auto-scale-fixture --source=. --endpoint="$(INCUS_ENDPOINT)" --public-key="$(E2E_PUBLIC_KEY)" --ca="file:$(INCUS_CA)" --certificate="file:$(INCUS_CERT)" --key="file:$(INCUS_KEY)" --source-path="$(E2E_INCUS_SOURCE)" --fixture-binary="$(E2E_INCUS_FIXTURE_BINARY)"

.PHONY: test-e2e-auto-scale
test-e2e-auto-scale:
	$(GATE_PRECOMMAND) python3 tools/e2e/auto_scale.py

.PHONY: test-e2e-driver-fast test-e2e-driver-incus
test-e2e-driver-fast:
	@set -eu; \
	$(DAGGER_RUN) e-2-e-docker-driver --source=.

test-e2e-driver-incus:
	@set -eu; \
	test -n "$(INCUS_ENDPOINT)" && test -f "$(E2E_PUBLIC_KEY)" && test -f "$(INCUS_CA)" && test -f "$(INCUS_CERT)" && test -f "$(INCUS_KEY)" || { echo 'Set INCUS_ENDPOINT, E2E_PUBLIC_KEY, INCUS_CA, INCUS_CERT and INCUS_KEY' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-incus-driver --source=. --endpoint="$(INCUS_ENDPOINT)" --public-key="$(E2E_PUBLIC_KEY)" --ca="file:$(INCUS_CA)" --certificate="file:$(INCUS_CERT)" --key="file:$(INCUS_KEY)"

typecheck:
	$(DAGGER_RUN) typecheck --source=.

lint-fe:
	$(DAGGER_RUN) eslint --source=.

verify-fast:
	@trap 'status=$$?; trap - EXIT; $(GATE_PRECOMMAND) rm -f "$(GATE_RAW_LOG).fast.verdict" || status=1; exit "$$status"' EXIT; \
	set --; \
	sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ] && [ "$(GATE_HOST_OS)" = Darwin ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
	if [ -n "$$sdk" ]; then \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'verify-fast: MACOS_SDK does not point to a complete macOS SDK directory' >&2; exit 1; }; \
		set -- "--macos-sdk=$$sdk"; \
	fi; \
	$(GATE_PRECOMMAND) rm -f "$(GATE_FAST_LOG)" "$(GATE_FAST_SHA)"; \
	status=$$(python3 tools/ci/gate.py precommand --label git-status --silence-seconds "$${GATE_SILENCE_SECONDS}" -- git status --porcelain --untracked-files=all); \
	if [ -z "$$status" ]; then \
		python3 tools/ci/gate.py verify --fast --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --stream --log "$(GATE_FAST_LOG)" --stamp "$(GATE_FAST_SHA)" --raw "$(GATE_RAW_LOG)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(GATE_DAGGER_RUN) verify --source=. --tests=false --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) $(GATE_LANE_ARGS) "$$@"; \
	else \
		python3 tools/ci/gate.py run --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --stream --log "$(GATE_RAW_LOG).fast.verdict" --raw "$(GATE_RAW_LOG)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(GATE_DAGGER_RUN) verify --source=. --tests=false --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) $(GATE_LANE_ARGS) "$$@"; \
	fi

verify:
	@set -eu; \
	$(GATE_PRECOMMAND) rm -f "$(GATE_LOG)" "$(GATE_SHA)"; \
	set --; \
	sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ] && [ "$(GATE_HOST_OS)" = Darwin ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
	if [ -n "$$sdk" ]; then \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { printf '%s\n' 'GATE RED' 'verify: MACOS_SDK does not point to a complete macOS SDK directory' > .gate.log; echo 'verify: MACOS_SDK does not point to a complete macOS SDK directory' >&2; exit 1; }; \
		set -- "--macos-sdk=$$sdk"; \
	fi; \
	python3 tools/ci/gate.py verify --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --stream --log "$(GATE_LOG)" --stamp "$(GATE_SHA)" --raw "$(GATE_RAW_LOG)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(GATE_DAGGER_RUN) verify --source=. --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) $(GATE_REPORT_ALL_ARG) "$$@"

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
test-agentq-web:
	@set -eu; \
	$(DAGGER_RUN) agentq-web --source=.


.PHONY: test-ci-failure-session _ci-failure-session _ci-inspect-failure-session

test-ci-failure-session:
	$(GATE_PRECOMMAND) python3 tools/ci/probe_failure_session.py

_ci-failure-session:
	@set -eu; \
	$(DAGGER_RUN) failure-session-probe --run-id="$(PROBE_ID)"

_ci-inspect-failure-session:
	@set -eu; \
	$(DAGGER_RUN) inspect-failure-session-probe --run-id="$(PROBE_ID)"

DAEMON_TARGET_X86_64 := x86_64-unknown-linux-musl
DAEMON_TARGET_AARCH64 := aarch64-unknown-linux-musl
DAEMON_TARGET_MACOS := aarch64-apple-darwin
DAEMON_HOST_ARCH = $(GATE_HOST_ARCH)
DAEMON_TARGET ?= $(if $(filter x86_64,$(DAEMON_HOST_ARCH)),$(DAEMON_TARGET_X86_64),$(if $(filter aarch64 arm64,$(DAEMON_HOST_ARCH)),$(DAEMON_TARGET_AARCH64),))
export DAEMON_TARGET

.PHONY: build-daemon
build-daemon:
	@set -eu; \
	case "$${DAEMON_TARGET:-}" in $(DAEMON_TARGET_AARCH64)|$(DAEMON_TARGET_X86_64)|$(DAEMON_TARGET_MACOS)) ;; *) echo "build-daemon: unsupported DAEMON_TARGET (detected host arch: $(DAEMON_HOST_ARCH)); set DAEMON_TARGET to one of: $(DAEMON_TARGET_AARCH64), $(DAEMON_TARGET_X86_64), $(DAEMON_TARGET_MACOS)" >&2; exit 1;; esac; \
	echo "build-daemon: using DAEMON_TARGET=$$DAEMON_TARGET"; \
	build_commit=$$($(GATE_PRECOMMAND) git rev-parse HEAD || true); \
	$(GATE_PRECOMMAND) mkdir -p dist/daemon-bundles; \
	temporary=$$($(GATE_PRECOMMAND) mktemp -d dist/daemon-bundles/.export.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; preserve=0; \
		if [ -e "$$temporary/previous" ] || [ -L "$$temporary/previous" ]; then \
			if [ ! -e "dist/daemon-bundles/$$DAEMON_TARGET" ] && [ ! -L "dist/daemon-bundles/$$DAEMON_TARGET" ]; then \
				if ! $(GATE_PRECOMMAND) mv "$$temporary/previous" "dist/daemon-bundles/$$DAEMON_TARGET"; then preserve=1; status=1; fi; \
			elif [ "$$status" -ne 0 ]; then preserve=1; fi; \
		fi; \
		if [ "$$preserve" -eq 1 ]; then echo "build-daemon: recovery bundle preserved at $$temporary/previous; restore it before retrying" >&2; else $(GATE_PRECOMMAND) rm -rf "$$temporary" || status=1; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	if [ "$$DAEMON_TARGET" = "$(DAEMON_TARGET_MACOS)" ]; then \
		sdk="$${MACOS_SDK:-}"; if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'build-daemon: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
		$(DAGGER_RUN) daemon-macos-build --source=. --macos-sdk="$$sdk" --build-commit="$$build_commit" $(if $(DAEMON_DEV_GUEST_PINS),--dev-guest-pins="$(DAEMON_DEV_GUEST_PINS)") export --path="$$temporary/bundle"; \
	else \
		$(DAGGER_RUN) daemon-build --source=. --target="$$DAEMON_TARGET" --build-commit="$$build_commit" $(if $(DAEMON_DEV_GUEST_PINS),--dev-guest-pins="$(DAEMON_DEV_GUEST_PINS)") export --path="$$temporary/bundle"; \
	fi; \
	test -s "$$temporary/bundle/gitvane-daemon"; \
	test -s "$$temporary/bundle/manifest.json"; \
	if [ -e "dist/daemon-bundles/$$DAEMON_TARGET" ]; then $(GATE_PRECOMMAND) mv "dist/daemon-bundles/$$DAEMON_TARGET" "$$temporary/previous"; fi; \
	$(GATE_PRECOMMAND) mv "$$temporary/bundle" "dist/daemon-bundles/$$DAEMON_TARGET"

export HISTORY_BENCH_RUN_ID HISTORY_BENCH_REVISION
.PHONY: bench-history-index-range
bench-history-index-range:
	@set -eu; \
	test -n "$$HISTORY_BENCH_RUN_ID" && test -n "$$HISTORY_BENCH_REVISION" || exit 2; \
	$(DAGGER_RUN) history-index-range-benchmark --source=. --run-id="$$HISTORY_BENCH_RUN_ID" --revision-label="$$HISTORY_BENCH_REVISION"

export REMOTE_LIVE_TEST
TESTBIN_ARCH ?= native
.PHONY: remote-live-testbin
remote-live-testbin:
	@set -eu; \
	test_name="$${REMOTE_LIVE_TEST:-live_remote}"; \
	$(GATE_PRECOMMAND) mkdir -p dist/live-remote; \
	target="dist/live-remote/$$test_name"; \
	temporary=$$($(GATE_PRECOMMAND) mktemp dist/live-remote/.export.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; $(GATE_PRECOMMAND) rm -f "$$temporary"; \
		if [ "$$status" -ne 0 ]; then $(GATE_PRECOMMAND) rm -f "$$target"; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	$(DAGGER_RUN) remote-live-test-bin --source=. --test-name="$$test_name" --arch="$(TESTBIN_ARCH)" export --path="$$temporary"; \
	test -s "$$temporary"; \
	$(GATE_PRECOMMAND) chmod +x "$$temporary"; \
	$(GATE_PRECOMMAND) mv "$$temporary" "$$target"

.PHONY: microvm-measurement-testbin
microvm-measurement-testbin:
	@set -eu; \
	$(GATE_PRECOMMAND) mkdir -p dist/microvm; \
	target="dist/microvm/agents_integration"; \
	temporary=$$($(GATE_PRECOMMAND) mktemp dist/microvm/.export.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; $(GATE_PRECOMMAND) rm -f "$$temporary"; \
		if [ "$$status" -ne 0 ]; then $(GATE_PRECOMMAND) rm -f "$$target"; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	$(DAGGER_RUN) microvm-measurement-test-bin --source=. --arch="$(TESTBIN_ARCH)" export --path="$$temporary"; \
	test -s "$$temporary"; \
	$(GATE_PRECOMMAND) chmod +x "$$temporary"; \
	$(GATE_PRECOMMAND) mv "$$temporary" "$$target"

.PHONY: microvm-measurement-macos-testbin
microvm-measurement-macos-testbin:
	@set -eu; \
	$(GATE_PRECOMMAND) mkdir -p dist/microvm; \
	target="dist/microvm/agents_integration-macos-arm64"; \
	temporary=$$($(GATE_PRECOMMAND) mktemp dist/microvm/.export-macos.XXXXXX); \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; $(GATE_PRECOMMAND) rm -f "$$temporary"; \
		if [ "$$status" -ne 0 ]; then $(GATE_PRECOMMAND) rm -f "$$target"; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	sdk="$${MACOS_SDK:-}"; if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
	test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'microvm-measurement-macos-testbin: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
	$(DAGGER_RUN) microvm-measurement-macos-test-bin --source=. --macos-sdk="$$sdk" export --path="$$temporary"; \
	test -s "$$temporary"; \
	$(GATE_PRECOMMAND) chmod +x "$$temporary"; \
	$(GATE_PRECOMMAND) mv "$$temporary" "$$target"

.PHONY: build-e2e-fixtures
build-e2e-fixtures:
	@set -eu; \
	temporary=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		if [ -n "$$temporary" ]; then $(GATE_PRECOMMAND) rm -f "$$temporary"; fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	$(GATE_PRECOMMAND) mkdir -p dist/e2e; \
	temporary=$$($(GATE_PRECOMMAND) mktemp dist/e2e/.fixture.XXXXXX); \
	$(DAGGER_RUN) e-2-e-fixture-bin --source=. --arch="$(TESTBIN_ARCH)" export --path="$$temporary"; \
	test -s "$$temporary"; \
	$(GATE_PRECOMMAND) chmod +x "$$temporary"; \
	$(GATE_PRECOMMAND) mv "$$temporary" dist/e2e/e2e_fixtures

.PHONY: run-forge-e2e
run-forge-e2e: export FORGE_E2E_ARGS
run-forge-e2e:
	@$(GATE_PRECOMMAND) python3 tools/e2e/run-forge

.PHONY: remote-vm-up remote-vm-down remote-vm-status
remote-vm-up:
	$(GATE_PRECOMMAND) tools/remote-vm/vm up

remote-vm-down:
	$(GATE_PRECOMMAND) tools/remote-vm/vm down

remote-vm-status:
	$(GATE_PRECOMMAND) tools/remote-vm/vm status

TAURI_LINUX_AARCH64_TARGET := aarch64-unknown-linux-gnu
TAURI_LINUX_X86_64_TARGET := x86_64-unknown-linux-gnu
TAURI_LINUX_TARGETS := $(TAURI_LINUX_AARCH64_TARGET) $(TAURI_LINUX_X86_64_TARGET)
TAURI_MACOS_EXPERIMENTAL_TARGET := aarch64-apple-darwin

TAURI_TARGET_ORIGIN := $(origin TAURI_TARGET)
TAURI_HOST_TARGET = $(if $(filter Darwin,$(CLI_HOST_OS)),$(if $(filter arm64 aarch64,$(CLI_HOST_ARCH)),$(TAURI_MACOS_EXPERIMENTAL_TARGET),),$(if $(filter Linux,$(CLI_HOST_OS)),$(if $(filter x86_64 amd64,$(CLI_HOST_ARCH)),$(TAURI_LINUX_X86_64_TARGET),$(if $(filter aarch64 arm64,$(CLI_HOST_ARCH)),$(TAURI_LINUX_AARCH64_TARGET),)),))
BUILD_TAURI_TARGET = $(if $(filter undefined,$(TAURI_TARGET_ORIGIN)),$(TAURI_HOST_TARGET),$(TAURI_TARGET))
TAURI_TARGET ?= $(TAURI_LINUX_AARCH64_TARGET)
TAURI_QA_MCP ?= false
export TAURI_TARGET TAURI_QA_MCP
BUILD_DAEMON_TARGET = $(if $(filter command line environment,$(firstword $(origin DAEMON_TARGET))),$(DAEMON_TARGET),$(if $(filter $(TAURI_MACOS_EXPERIMENTAL_TARGET),$(BUILD_TAURI_TARGET)),$(DAEMON_TARGET_MACOS),$(if $(filter $(TAURI_LINUX_X86_64_TARGET),$(BUILD_TAURI_TARGET)),$(DAEMON_TARGET_X86_64),$(if $(filter $(TAURI_LINUX_AARCH64_TARGET),$(BUILD_TAURI_TARGET)),$(DAEMON_TARGET_AARCH64),))))
BUILD_TAURI_GOAL = $(if $(filter 1,$(words $(BUILD_TAURI_TARGET))),$(if $(filter $(TAURI_MACOS_EXPERIMENTAL_TARGET),$(BUILD_TAURI_TARGET)),_tauri-macos-experimental-build,$(if $(filter $(TAURI_LINUX_TARGETS),$(BUILD_TAURI_TARGET)),_tauri-build,)),)
.PHONY: build
build:
	@set -eu; \
		test -n "$(BUILD_TAURI_GOAL)" || { echo "build: unsupported host $(CLI_HOST_OS)/$(CLI_HOST_ARCH) or TAURI_TARGET '$(BUILD_TAURI_TARGET)'" >&2; exit 2; }; \
		$(DAGGER_RUN) generate-types --source=. export --path=src/types/generated; \
		TAURI_TARGET="$(BUILD_TAURI_TARGET)"; export TAURI_TARGET; \
		if [ "$(BUILD_TAURI_GOAL)" = _tauri-build ]; then \
			case "$$TAURI_QA_MCP" in true|false) ;; *) echo "TAURI_QA_MCP must be true or false" >&2; exit 2;; esac; \
			variant=release; if [ "$$TAURI_QA_MCP" = true ]; then variant=qa-mcp; fi; \
			$(DAGGER_RUN) tauri-build --source=. --target="$(BUILD_TAURI_TARGET)" --qa-mcp="$(TAURI_QA_MCP)" export --path="dist/tauri/$(BUILD_TAURI_TARGET)/$$variant"; \
		else \
			$(TAURI_MACOS_SCRIPT); \
		fi
	@$(MAKE) --no-print-directory build-daemon DAEMON_TARGET="$(BUILD_DAEMON_TARGET)" DAEMON_HOST_ARCH="$(CLI_HOST_ARCH)"

.PHONY: tauri-build
tauri-build:
	@set -eu; \
		case " $(TAURI_LINUX_TARGETS) " in *" $$TAURI_TARGET "*) ;; *) echo "Unsupported native Tauri target" >&2; exit 2;; esac; \
		case "$$TAURI_QA_MCP" in true|false) ;; *) echo "TAURI_QA_MCP must be true or false" >&2; exit 2;; esac; \
		variant=release; if [ "$$TAURI_QA_MCP" = true ]; then variant=qa-mcp; fi; \
		$(DAGGER_RUN) tauri-build --source=. --target="$(TAURI_TARGET)" --qa-mcp="$(TAURI_QA_MCP)" export --path="dist/tauri/$$TAURI_TARGET/$$variant"

_tauri-build:
	@set -eu; \
	case " $(TAURI_LINUX_TARGETS) " in *" $$TAURI_TARGET "*) ;; *) echo "Unsupported native Tauri target" >&2; exit 2;; esac; \
	case "$$TAURI_QA_MCP" in true|false) ;; *) echo "TAURI_QA_MCP must be true or false" >&2; exit 2;; esac; \
	variant=release; if [ "$$TAURI_QA_MCP" = true ]; then variant=qa-mcp; fi; \
	$(DAGGER_RUN) tauri-build --source=. --target="$(TAURI_TARGET)" --qa-mcp="$(TAURI_QA_MCP)" export --path="dist/tauri/$$TAURI_TARGET/$$variant"

override define TAURI_MACOS_SCRIPT
set -eu; temporary=; destination=; \
cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
	preserve=0; \
	if [ -n "$$temporary" ] && { [ -e "$$temporary/previous" ] || [ -L "$$temporary/previous" ]; }; then \
		if [ ! -e "$$destination" ] && [ ! -L "$$destination" ]; then \
			if ! $(GATE_PRECOMMAND) mv "$$temporary/previous" "$$destination"; then preserve=1; status=1; fi; \
		elif [ "$$status" -ne 0 ]; then preserve=1; fi; \
	fi; \
	if [ -n "$$temporary" ]; then \
		if [ "$$preserve" -eq 1 ]; then echo "tauri-macos-experimental-build: recovery artifact preserved at $$temporary/previous; restore it before retrying" >&2; \
		else $(GATE_PRECOMMAND) rm -rf "$$temporary" || status=1; fi; \
	fi; \
	exit "$$status"; }; \
trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
case "$$TAURI_QA_MCP" in true|false) ;; *) echo "TAURI_QA_MCP must be true or false" >&2; exit 2;; esac; \
sdk="$${MACOS_SDK:-}"; \
if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'tauri-macos-experimental-build: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || { echo 'tauri-macos-experimental-build: source tree must be clean for commit provenance' >&2; exit 1; }; \
revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
case "$$revision" in *[!0-9a-f]*|'') echo 'tauri-macos-experimental-build: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
test "$${#revision}" -eq 40 || { echo 'tauri-macos-experimental-build: HEAD must be a full commit ID' >&2; exit 1; }; \
variant=release; if [ "$$TAURI_QA_MCP" = true ]; then variant=qa-mcp; fi; \
destination="dist/tauri-experimental/$(TAURI_MACOS_EXPERIMENTAL_TARGET)/$$variant"; \
$(GATE_PRECOMMAND) mkdir -p "$$($(GATE_PRECOMMAND) dirname "$$destination")"; \
temporary=$$($(GATE_PRECOMMAND) mktemp -d "$$($(GATE_PRECOMMAND) dirname "$$destination")/.export.XXXXXX"); \
$(DAGGER_RUN) tauri-macos-experimental-build --source=. --macos-sdk="$$sdk" --qa-mcp="$(TAURI_QA_MCP)" --source-revision="$$revision" export --path="$$temporary/bundle"; \
test -s "$$temporary/bundle/ngg"; \
test -x "$$temporary/bundle/ngg"; \
test "$$($(GATE_PRECOMMAND) cat "$$temporary/bundle/source-revision.txt")" = "$$revision"; \
if [ -e "$$destination" ] || [ -L "$$destination" ]; then $(GATE_PRECOMMAND) mv "$$destination" "$$temporary/previous"; fi; \
$(GATE_PRECOMMAND) mv "$$temporary/bundle" "$$destination"; \
echo "Experimental macOS Tauri executable exported to $$destination/ngg"
endef

.PHONY: tauri-macos-experimental-build
tauri-macos-experimental-build:
	@$(TAURI_MACOS_SCRIPT)

_tauri-macos-experimental-build:
	@$(TAURI_MACOS_SCRIPT)

TAURI_BUNDLE_LINUX_TARGETS := aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu
TAURI_BUNDLE_MACOS_TARGETS := aarch64-apple-darwin
.PHONY: macos-sdk-publish
macos-sdk-publish:
	@$(GATE_PRECOMMAND) python3 tools/ci/macos_sdk_artifact.py publish --sdk
export TAURI_BUNDLE_TARGET
.PHONY: tauri-bundle
tauri-bundle:
	@set -eu; temporary=; destination=; \
	cleanup() { status=$$?; trap - EXIT INT TERM HUP; \
		preserve=0; \
		if [ -n "$$temporary" ] && { [ -e "$$temporary/previous" ] || [ -L "$$temporary/previous" ]; }; then \
			if [ ! -e "$$destination" ] && [ ! -L "$$destination" ]; then \
				if ! $(GATE_PRECOMMAND) mv "$$temporary/previous" "$$destination"; then preserve=1; status=1; fi; \
			elif [ "$$status" -ne 0 ]; then preserve=1; fi; \
		fi; \
		if [ -n "$$temporary" ]; then \
			if [ "$$preserve" -eq 1 ]; then echo "tauri-bundle: recovery artifact preserved at $$temporary/previous; restore it before retrying" >&2; \
			else $(GATE_PRECOMMAND) rm -rf "$$temporary" || status=1; fi; \
		fi; \
		exit "$$status"; }; \
	trap cleanup EXIT; trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP; \
	target="$${TAURI_BUNDLE_TARGET:-}"; kind=; \
	for candidate in $(TAURI_BUNDLE_LINUX_TARGETS); do if [ "$$target" = "$$candidate" ]; then kind=linux; fi; done; \
	for candidate in $(TAURI_BUNDLE_MACOS_TARGETS); do if [ "$$target" = "$$candidate" ]; then kind=macos; fi; done; \
	test -n "$$kind" || { echo "tauri-bundle: set TAURI_BUNDLE_TARGET to one of: $(TAURI_BUNDLE_LINUX_TARGETS) $(TAURI_BUNDLE_MACOS_TARGETS)" >&2; exit 2; }; \
	sdk=; \
	if [ "$$kind" = macos ]; then \
		sdk="$${MACOS_SDK:-}"; \
		if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'tauri-bundle: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
	fi; \
	status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || { echo 'tauri-bundle: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'tauri-bundle: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'tauri-bundle: HEAD must be a full commit ID' >&2; exit 1; }; \
	destination="dist/tauri-bundles/$$target"; \
	$(GATE_PRECOMMAND) mkdir -p dist/tauri-bundles; \
	temporary=$$($(GATE_PRECOMMAND) mktemp -d dist/tauri-bundles/.export.XXXXXX); \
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
	test "$$($(GATE_PRECOMMAND) cat "$$temporary/bundle/source-revision.txt")" = "$$revision"; \
	if [ -e "$$destination" ] || [ -L "$$destination" ]; then $(GATE_PRECOMMAND) mv "$$destination" "$$temporary/previous"; fi; \
	$(GATE_PRECOMMAND) mv "$$temporary/bundle" "$$destination"; \
	echo "Tauri $$kind bundle exported to $$destination"

override define GPUI_BINARY_BEGIN
set -eu; \
	status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || { echo 'gpui-$(1)-binary: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'gpui-$(1)-binary: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'gpui-$(1)-binary: HEAD must be a full commit ID' >&2; exit 1; }; \
	$(GATE_PRECOMMAND) mkdir -p dist; \
	temporary=$$($(GATE_PRECOMMAND) mktemp -d dist/.gpui-$(1).XXXXXX); \
	trap '$(GATE_PRECOMMAND) rm -rf "$$temporary"' EXIT;
endef

override define GPUI_BINARY_END
	test -x "$$temporary/binary/gitvane-gpui"; \
	test "$$($(GATE_PRECOMMAND) cat "$$temporary/binary/source-revision.txt")" = "$$revision"; \
	if [ -e "dist/gpui-$(1)" ]; then $(GATE_PRECOMMAND) mv "dist/gpui-$(1)" "$$temporary/previous"; fi; \
	$(GATE_PRECOMMAND) mv "$$temporary/binary" "dist/gpui-$(1)"; \
	echo "GPUI $(1) binary exported to dist/gpui-$(1)"
endef

override define GPUI_MACOS_PREPARE
sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
	test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'gpui-macos-binary: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; };
endef

.PHONY: gpui-macos-binary gpui-linux-binary
gpui-macos-binary:
	@$(GPUI_MACOS_PREPARE) $(call GPUI_BINARY_BEGIN,macos) $(DAGGER_RUN) gpui-macos-release-binary --source=. --macos-sdk="$$sdk" --source-revision="$$revision" export --path="$$temporary/binary"; $(call GPUI_BINARY_END,macos)

gpui-linux-binary:
	@$(call GPUI_BINARY_BEGIN,linux) $(DAGGER_RUN) gpui-linux-release-binary --source=. --source-revision="$$revision" export --path="$$temporary/binary"; $(call GPUI_BINARY_END,linux)

endif
