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
override DAGGER_SETTING_NAMES := _EXPERIMENTAL_DAGGER_RUNNER_HOST DOCKER_HOST DAGGER_ENGINE_SLOTS LANE_CACHE_BUST GATE_CARGO_JOBS GATE_LANES GATE_VERIFY_MINUTES VERIFY_REPORT_ALL GITVANE_ACCOUNT_RELAY_URL_BUILD GITVANE_NIX_CACHE_URL GITVANE_NIX_CACHE_KEY
override SPACE_MARK := @SP@
override FACT_PREFIX := FACT.
override GATE_SETTINGS := $(shell python3 $(GATE_SCRIPT) settings --silence-seconds $(call shell-quote,$(parse-silence)) --space-mark $(SPACE_MARK) $(if $(wildcard .git $(DAGGER_ENV_FILES)),--dagger-names $(DAGGER_SETTING_NAMES)) $(if $(wildcard .git),--git-paths))
override gate-fact = $(subst $(SPACE_MARK), ,$(patsubst $(FACT_PREFIX)$(1)=%,%,$(filter $(FACT_PREFIX)$(1)=%,$(GATE_SETTINGS))))
ifeq ($(call gate-fact,OK),)
$(error Cannot resolve gate settings)
endif
override DAGGER_SETTINGS := $(filter-out $(FACT_PREFIX)%,$(GATE_SETTINGS))
override read-dagger-var = $(patsubst $(1)=%,%,$(filter $(1)=%,$(DAGGER_SETTINGS)))

DAGGER_ENGINE := $(if $(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(_EXPERIMENTAL_DAGGER_RUNNER_HOST),$(call read-dagger-var,_EXPERIMENTAL_DAGGER_RUNNER_HOST))
DAGGER_DOCKER_HOST := $(if $(DOCKER_HOST),$(DOCKER_HOST),$(call read-dagger-var,DOCKER_HOST))
DAGGER_ENGINE_SLOTS := $(if $(filter environment command line,$(origin DAGGER_ENGINE_SLOTS)),$(DAGGER_ENGINE_SLOTS),$(call read-dagger-var,DAGGER_ENGINE_SLOTS))
ifneq ($(DAGGER_ENGINE_SLOTS),)
export DAGGER_ENGINE_SLOTS
endif
DAGGER_CACHE_SLOT ?=
ifneq ($(DAGGER_ENGINE_ID),)
override DAGGER_ENGINE := $(_EXPERIMENTAL_DAGGER_RUNNER_HOST)
endif
override BROKER_RELEASE_TARGETS := gpui-macos-binary gpui-linux-binary gpui-bundle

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
override GATE_STATE = $(shell python3 $(GATE_SCRIPT) gate-state --silence-seconds $(call shell-quote,$(parse-silence)) --space-mark $(SPACE_MARK) --engine $(call shell-quote,$(DAGGER_ENGINE)) --docker-host $(call shell-quote,$(DAGGER_DOCKER_HOST)) --cache-slot $(call shell-quote,$(DAGGER_CACHE_SLOT)) $(if $(filter $(BROKER_RELEASE_TARGETS),$(MAKECMDGOALS)),--lease,$(if $(filter command line,$(origin DAGGER_ENGINE)),,--lease)))
override gate-state = $(subst $(SPACE_MARK), ,$(patsubst $(FACT_PREFIX)$(1)=%,%,$(filter $(FACT_PREFIX)$(1)=%,$(GATE_STATE))))
override GATE_LOCK = $(call gate-state,LOCK)
override GATE_EVIDENCE_LOCK = $(or $(call gate-fact,EVIDENCE_LOCK),$(error Cannot resolve Git path gate.evidence.lock))
override GATE_RAW_LOG = $(or $(call gate-fact,RAW_LOG),$(error Cannot resolve Git path gate.raw.log))
override GATE_LOG := .gate.log
override GATE_SHA := .gate.sha
override GATE_FAST_LOG := .gate.fast.log
override GATE_FAST_SHA := .gate.fast.sha
override GATE_FAST_LANES := .gate.fast.lanes
TE_GATE_LOCK_WAIT ?= 0
export TE_GATE_LOCK_WAIT
override GATE_CARGO_JOBS := $(call read-dagger-var,GATE_CARGO_JOBS)
override GATE_LANES := $(call read-dagger-var,GATE_LANES)
override digits-only = $(if $(subst 0,,$(subst 1,,$(subst 2,,$(subst 3,,$(subst 4,,$(subst 5,,$(subst 6,,$(subst 7,,$(subst 8,,$(subst 9,,$(1))))))))))),,x)
override positive-integer = $(and $(filter 1,$(words $(1))),$(filter-out 0%,$(1)),$(call digits-only,$(1)))
override GATE_VERIFY_MINUTES := $(if $(filter command line,$(origin GATE_VERIFY_MINUTES)),$(if $(call positive-integer,$(GATE_VERIFY_MINUTES)),$(GATE_VERIFY_MINUTES),__INVALID_DAGGER_VAR__),$(call read-dagger-var,GATE_VERIFY_MINUTES))
override VERIFY_REPORT_ALL := $(call read-dagger-var,VERIFY_REPORT_ALL)
override ACCOUNT_RELAY_URL := $(or $(GITVANE_ACCOUNT_RELAY_URL_BUILD),$(call read-dagger-var,GITVANE_ACCOUNT_RELAY_URL_BUILD))
override ACCOUNT_RELAY_URL_ARG := $(if $(ACCOUNT_RELAY_URL),--account-relay-url=$(call shell-quote,$(ACCOUNT_RELAY_URL)),)
override GITVANE_NIX_CACHE_URL := $(or $(GITVANE_NIX_CACHE_URL),$(call read-dagger-var,GITVANE_NIX_CACHE_URL))
override GITVANE_NIX_CACHE_KEY := $(or $(GITVANE_NIX_CACHE_KEY),$(call read-dagger-var,GITVANE_NIX_CACHE_KEY))
override NIX_CACHE := $(if $(GITVANE_NIX_CACHE_URL),$(GITVANE_NIX_CACHE_URL) $(GITVANE_NIX_CACHE_KEY),)
override NIX_CACHE_ARG := $(if $(NIX_CACHE),--nix-cache=$(call shell-quote,$(NIX_CACHE)),)
override RELEASE_TAG_ARG := $(if $(GITVANE_RELEASE_TAG),--release-tag=$(call shell-quote,$(GITVANE_RELEASE_TAG)),)
override GATE_REPORT_ALL_ARG := $(if $(filter 1,$(VERIFY_REPORT_ALL)),--report-all=true,)
override CARGO_JOBS_ARG = $(if $(GATE_CARGO_JOBS),--cargo-jobs="$(GATE_CARGO_JOBS)",)
override GATE_SIZING_ARGS = $(CARGO_JOBS_ARG) $(if $(GATE_LANES),--lane-concurrency="$(GATE_LANES)",) $(if $(GATE_VERIFY_MINUTES),--verify-minutes=$(call shell-quote,$(GATE_VERIFY_MINUTES)),)
ifneq ($(findstring __INVALID_DAGGER_VAR__,$(DAGGER_ENGINE) $(DAGGER_DOCKER_HOST) $(GATE_CARGO_JOBS) $(GATE_LANES) $(GATE_VERIFY_MINUTES) $(LANE_CACHE_BUST) $(VERIFY_REPORT_ALL) $(ACCOUNT_RELAY_URL) $(GITVANE_NIX_CACHE_URL) $(GITVANE_NIX_CACHE_KEY))$(filter-out $(addsuffix =%,$(DAGGER_SETTING_NAMES)) __MISSING_DAGGER_MAIN_WORKTREE__,$(DAGGER_SETTINGS)),)
$(error Invalid .env.dagger assignment)
endif
ifneq ($(filter __MISSING_DAGGER_MAIN_WORKTREE__,$(DAGGER_SETTINGS)),)
$(error Dagger main worktree is unavailable)
endif
ifneq ($(filter-out 0 1,$(VERIFY_REPORT_ALL)),)
$(error VERIFY_REPORT_ALL must be 0 or 1)
endif

override GATED_TARGETS := install-cli build-cli fmt lint lint-macos test generate-cargo-lockfile generate-lore-lockfile lore-helper lore-helper-binary lore-server-proof generate-license-notices test-store-sql lint-musl test-history-index test-package soak test-review-integration test-review-scale test-watch-recovery test-lease-contracts test-review-contracts test-daemon-lifecycle test-musl-daemon test-daemon-bootstrap-contract test-runtime-ownership test-owned-worker test-cargo-snapshot license-audit test-ci test-ci-tools guest-image guest-image-sources sidecars nix-package nix-cache-fetch test-nix test-e2e-auto-fast-fixtures test-e2e-auto-scale-fixture test-e2e-driver-fast test-e2e-driver-incus verify-fast verify _ci-failure-session _ci-inspect-failure-session build-daemon bench-history-index-range remote-live-testbin microvm-measurement-testbin microvm-measurement-macos-testbin build-e2e-fixtures gpui-macos-binary gpui-linux-binary gpui-bundle gpui-macos-dmg companion-ios-lib
override LEASE_WRAP :=
override GATE_WRAP :=
override GATE_HELD :=
override GATE_LOCK_OWNER := $(GATE_LOCK_OWNER)
ifneq ($(filter $(GATED_TARGETS),$(MAKECMDGOALS)),)
override GATE_STATE := $(GATE_STATE)
ifeq ($(call gate-state,OK),)
$(error Invalid gate lock or broker lease settings)
endif
override LEASE_WRAP := $(call gate-state,LEASE)
override GATE_EVIDENCE_LOCK := $(GATE_EVIDENCE_LOCK)
override GATE_HELD := $(if $(LEASE_WRAP)$(GATE_LOCK_OWNER),$(if $(LEASE_WRAP),,$(shell $(GATE_PRECOMMAND) python3 $(GATE_SCRIPT) lock-held --lock "$(GATE_LOCK)" --evidence-lock "$(GATE_EVIDENCE_LOCK)" && echo held)))
ifeq ($(LEASE_WRAP)$(GATE_HELD),)
override GATE_WRAP := 1
endif
ifneq ($(GATE_HELD),)
override GATE_PRECOMMAND :=
endif
endif

ifeq ($(LEASE_WRAP),yes)
.PHONY: $(MAKECMDGOALS) lease-wrapped
$(MAKECMDGOALS): lease-wrapped
lease-wrapped:
	@python3 $(GATE_SCRIPT) lease-exec --goal "$(MAKECMDGOALS)"
else ifeq ($(GATE_WRAP),1)
.PHONY: $(MAKECMDGOALS) gate-wrapped
$(MAKECMDGOALS): gate-wrapped
gate-wrapped:
	@python3 $(GATE_SCRIPT) locked-shell --lock "$(GATE_LOCK)" --evidence-lock "$(GATE_EVIDENCE_LOCK)" --wait "$${TE_GATE_LOCK_WAIT}" --goal "$(MAKECMDGOALS)" --log "$(if $(filter verify-fast,$(MAKECMDGOALS)),$(GATE_FAST_LOG),$(GATE_LOG))" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- -eu -o pipefail -c '$(MAKE) --no-print-directory $(MAKECMDGOALS)'
else
.PHONY: fmt lint test verify-fast verify generate-cargo-lockfile generate-license-notices lint-musl

.PHONY: submodules
$(GATED_TARGETS): | submodules
submodules:
	$(GATE_PRECOMMAND) git submodule update --init

.PHONY: repin
repin:
	$(GATE_PRECOMMAND) python3 tools/ci/repin.py

fmt:
	$(DAGGER_RUN) fmt --source=. export --path=.

override GATE_HOST_OS := $(call gate-fact,HOST_OS)
override GATE_HOST_ARCH := $(call gate-fact,HOST_ARCH)
CLI_HOST_OS ?= $(GATE_HOST_OS)
CLI_HOST_ARCH ?= $(GATE_HOST_ARCH)
CLI_HOST_TARGET = $(if $(filter Darwin,$(CLI_HOST_OS)),aarch64-apple-darwin,$(if $(filter Linux,$(CLI_HOST_OS)),$(if $(filter x86_64 amd64,$(CLI_HOST_ARCH)),x86_64-unknown-linux-gnu,$(if $(filter aarch64 arm64,$(CLI_HOST_ARCH)),aarch64-unknown-linux-gnu,)),))
CLI_TARGET ?= $(CLI_HOST_TARGET)
export MACOS_SDK
export CLI_TARGET
CLI_INSTALL_DIR ?= $(HOME)/.local/bin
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
		aarch64-apple-darwin) test -z "$(CLI_DEV_GUEST_PINS)" || { echo 'build-cli: CLI_DEV_GUEST_PINS supports Linux targets only' >&2; exit 1; }; \
			sdk="$${MACOS_SDK:-}"; \
			if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
			test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'build-cli: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
			set -- cli-build --source=. --macos-sdk="$$sdk" --build-commit="$$revision" $(ACCOUNT_RELAY_URL_ARG) ;; \
		x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu|x86_64-unknown-linux-musl|aarch64-unknown-linux-musl) \
			set -- cli-build-linux --source=. --target="$$target" --build-commit="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(if $(CLI_DEV_GUEST_PINS),--dev-guest-pins="$(CLI_DEV_GUEST_PINS)") ;; \
		*) echo "build-cli: unsupported CLI_TARGET $$target" >&2; exit 1 ;; \
	esac; \
	$(GATE_PRECOMMAND) mkdir -p "dist/cli/$$target"; \
	temporary=$$($(GATE_PRECOMMAND) mktemp -d "dist/cli/$$target/.bundle.XXXXXX"); \
	$(DAGGER_RUN) "$$@" export --path="$$temporary"; \
	failed="dist/cli/$$target/.failed-bundle"; \
	if ! $(GATE_PRECOMMAND) python3 tools/ci/install_cli.py "$$temporary" "dist/cli/$$target"; then \
		$(GATE_PRECOMMAND) rm -rf "$$failed"; $(GATE_PRECOMMAND) mv "$$temporary" "$$failed"; temporary=; \
		echo "build-cli: install failed, bundle kept; rerun: python3 tools/ci/install_cli.py $$failed dist/cli/$$target" >&2; exit 1; \
	fi; \
	$(GATE_PRECOMMAND) rm -rf "$$failed"; \
	echo "CLI exported to dist/cli/$$target"

CLI_FIRST_START = $(if $(filter $(CLI_HOST_TARGET),$(CLI_TARGET)),--start)
override define INSTALL_CLI
	@$(GATE_PRECOMMAND) python3 tools/ci/install_cli.py $(CLI_FIRST_START) "$(1)" "$$CLI_INSTALL_DIR" && \
		test -L "$$CLI_INSTALL_DIR/gv" && test -L "$$CLI_INSTALL_DIR/gitvane-structural-helper" || \
		{ echo "$@: failed, bundle kept; rerun: python3 tools/ci/install_cli.py $(CLI_FIRST_START) $(1) $$CLI_INSTALL_DIR" >&2; exit 1; }
endef

.PHONY: install-cli install-cli-from-app
install-cli: build-cli
	$(call INSTALL_CLI,dist/cli/$$CLI_TARGET)

install-cli-from-app:
	$(call INSTALL_CLI,dist/gpui-macos/cli)

lint:
	$(DAGGER_RUN) fmt-check --source=.
	$(DAGGER_RUN) clippy --source=.
	$(DAGGER_RUN) musl-clippy --source=.

test:
	$(DAGGER_RUN) test --source=.

override define export-lockfile
	@temporary=$$($(GATE_PRECOMMAND) mktemp "$(dir $(1)).$(notdir $(1)).XXXXXX"); \
	trap '$(GATE_PRECOMMAND) rm -f "$$temporary"' EXIT; \
	$(DAGGER_RUN) $(2) --source=. export --path="$$temporary" || { echo "$(1): generation or validation failed" >&2; exit 1; }; \
	test -s "$$temporary" || { echo "$(1): export produced no nonempty lockfile" >&2; exit 1; }; \
	$(GATE_PRECOMMAND) mv "$$temporary" "$(1)"
endef

generate-cargo-lockfile:
	$(call export-lockfile,Cargo.lock,cargo-lock)

.PHONY: generate-lore-lockfile lore-helper lore-helper-binary lore-server-proof
generate-lore-lockfile:
	$(call export-lockfile,crates/engine/lore-helper/Cargo.lock,cargo-lock --workspace-path=crates/engine/lore-helper)

lore-helper:
	$(DAGGER_RUN) lore-helper --source=. --run-id="$(LANE_RUN_ID)"

lore-server-proof:
	$(DAGGER_RUN) lore-server-proof --source=. --run-id="$(LANE_RUN_ID)"

LORE_HELPER_TARGET ?= aarch64-apple-darwin
lore-helper-binary:
	@set -eu; set --; \
	if [ "$(LORE_HELPER_TARGET)" = aarch64-apple-darwin ]; then \
		sdk="$${MACOS_SDK:-}"; if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
		set -- --macos-sdk="$$sdk"; \
	fi; \
	$(DAGGER_RUN) lore-helper-binary --source=. --target="$(LORE_HELPER_TARGET)" "$$@" export --path="dist/lore-helper/$(LORE_HELPER_TARGET)"; \
	ls -l "dist/lore-helper/$(LORE_HELPER_TARGET)"

generate-license-notices:
	$(call export-lockfile,THIRD_PARTY_NOTICES.txt,license-notices --run-id="$$($(GATE_PRECOMMAND) python3 -c 'import uuid; print(uuid.uuid4())')")

.PHONY: test-store-sql
test-store-sql:
	@set -eu; \
	$(DAGGER_RUN) store-sql-tests --source=.

lint-musl:
	$(DAGGER_RUN) musl-clippy --source=.

.PHONY: lint-macos
lint-macos:
	@set -eu; sdk="$${MACOS_SDK:-}"; if [ -z "$$sdk" ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
	test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'lint-macos: set MACOS_SDK to a complete macOS SDK directory' >&2; exit 1; }; \
	$(DAGGER_RUN) lint-macos --source=. --macos-sdk="$$sdk"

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

.PHONY: test-watch-recovery
test-watch-recovery:
	@set -eu; \
	$(DAGGER_RUN) watch-recovery-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-lease-contracts
test-lease-contracts:
	@set -eu; \
	$(DAGGER_RUN) lease-contracts --source=.

.PHONY: test-review-contracts
test-review-contracts:
	@set -eu; \
	$(DAGGER_RUN) review-contracts --source=.

.PHONY: test-daemon-lifecycle
test-daemon-lifecycle:
	@set -eu; \
	$(DAGGER_RUN) daemon-lifecycle-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-musl-daemon
test-musl-daemon:
	@set -eu; \
	$(DAGGER_RUN) musl-daemon-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-daemon-bootstrap-contract
test-daemon-bootstrap-contract:
	@set -eu; \
	$(DAGGER_RUN) daemon-bootstrap-contract --source=.

.PHONY: test-runtime-ownership
test-runtime-ownership:
	@set -eu; \
	$(DAGGER_RUN) runtime-ownership-tests --source=. --run-id="$(LANE_RUN_ID)"

.PHONY: test-owned-worker
test-owned-worker:
	@set -eu; \
	$(DAGGER_RUN) owned-worker-tests --source=.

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

.PHONY: test-ci-tools
test-ci-tools:
	$(DAGGER_RUN) ci-tool-tests --source=.

GUEST_IMAGE_ARCH ?=
GUEST_IMAGE_BUILD_ID ?=
ifeq ($(origin GUEST_IMAGE_DEV_REGISTRY),undefined)
GUEST_IMAGE_DEV_REGISTRY := $(shell $(GATE_PRECOMMAND) python3 tools/ci/read_guest_registry.py .env.guest-registry)
endif
export GUEST_IMAGE_DEV_REGISTRY
.PHONY: guest-image
guest-image:
	@set -eu; \
	$(GATE_PRECOMMAND) mkdir -p dist/guest-images; \
	$(DAGGER_RUN) guest-image --source=. --arch="$(GUEST_IMAGE_ARCH)" --build-id="$(GUEST_IMAGE_BUILD_ID)" export --path="dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)"; \
	$(GATE_PRECOMMAND) python3 nix/verify-guest-kernel.py "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/kernel" "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/kernel.config" "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/kernel.required.config" "dist/guest-images/$(if $(GUEST_IMAGE_ARCH),$(GUEST_IMAGE_ARCH),native)/base/manifest.json"

.PHONY: guest-image-sources
guest-image-sources:
	@set -eu; \
	$(GATE_PRECOMMAND) mkdir -p dist/guest-sources; \
	$(DAGGER_RUN) guest-image-sources --source=. --build-id="$(GUEST_IMAGE_BUILD_ID)" export --path=dist/guest-sources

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
	@test -n "$(NIX_PACKAGE)" || { echo 'nix-package: set NIX_PACKAGE=<gitvane-daemon|gitvane-gpui|webview-wpe>' >&2; exit 1; }
	@$(DAGGER_RUN) nix-package --source=. --package-name="$(NIX_PACKAGE)" --arch="$(NIX_PACKAGE_ARCH)" $(NIX_CACHE_ARG)

.PHONY: nix-cache-fetch
nix-cache-fetch:
	@test -n "$(GITVANE_NIX_CACHE_URL)" || { echo 'nix-cache-fetch: set GITVANE_NIX_CACHE_URL' >&2; exit 1; }
	@$(DAGGER_RUN) nix-cache-fetch --source=. $(NIX_CACHE_ARG)

.PHONY: test-e2e-auto-fast-fixtures
test-e2e-auto-fast-fixtures:
	@set -eu; \
	test -x dist/e2e/e2e_fixtures || { echo 'Run make build-e2e-fixtures first' >&2; exit 1; }; \
	$(DAGGER_RUN) e-2-e-auto-fast-fixtures --source=. --fixture-bin=dist/e2e/e2e_fixtures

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

verify-fast:
	@list=$$($(GATE_PRECOMMAND) mktemp) || exit 1; trap 'status=$$?; trap - EXIT; $(GATE_PRECOMMAND) rm -f "$(GATE_RAW_LOG).fast.verdict" "$$list" || status=1; exit "$$status"' EXIT; \
	set --; \
	lanes=$$(python3 tools/ci/gate.py precommand --label lane-targets --silence-seconds "$${GATE_SILENCE_SECONDS}" -- python3 tools/ci/touched_lanes.py); \
	if [ -n "$$lanes" ]; then set -- "--lane-targets=$$lanes"; fi; \
	nix_cache=$(call shell-quote,$(NIX_CACHE)); \
	if [ -n "$$nix_cache" ]; then set -- "$$@" "--nix-cache=$$nix_cache"; fi; \
	set -- "$$@" $(GATE_REPORT_ALL_ARG); \
	sdk="$${MACOS_SDK:-}"; \
	if [ -z "$$sdk" ] && [ "$(GATE_HOST_OS)" = Darwin ]; then sdk=$$(python3 tools/ci/gate.py precommand --label macos-sdk --silence-seconds "$${GATE_SILENCE_SECONDS}" -- xcrun --sdk macosx --show-sdk-path); fi; \
	if [ -n "$$sdk" ]; then \
		test -f "$$sdk/usr/include/stdio.h" && test -f "$$sdk/usr/lib/libSystem.tbd" || { echo 'verify-fast: MACOS_SDK does not point to a complete macOS SDK directory' >&2; exit 1; }; \
		set -- "$$@" "--macos-sdk=$$sdk"; \
	fi; \
	$(GATE_PRECOMMAND) rm -f "$(GATE_FAST_LOG)" "$(GATE_FAST_SHA)" "$(GATE_FAST_LANES)"; \
	status=$$(python3 tools/ci/gate.py precommand --label git-status --silence-seconds "$${GATE_SILENCE_SECONDS}" -- git status --porcelain --untracked-files=all); \
	base=$$(python3 tools/ci/gate.py precommand --label merge-base --silence-seconds "$${GATE_SILENCE_SECONDS}" -- git merge-base origin/main HEAD) || { echo 'verify-fast: cannot resolve git merge-base origin/main HEAD' >&2; exit 1; }; \
	python3 tools/ci/gate.py precommand --label changed-paths --silence-seconds "$${GATE_SILENCE_SECONDS}" -- git diff --name-only --no-renames "$$base" > "$$list" || { echo 'verify-fast: cannot list the paths changed since the merge base' >&2; exit 1; }; \
	python3 tools/ci/gate.py precommand --label untracked-paths --silence-seconds "$${GATE_SILENCE_SECONDS}" -- git ls-files --others --exclude-standard >> "$$list" || { echo 'verify-fast: cannot list the untracked paths' >&2; exit 1; }; \
	set -- "$$@" "--changed-paths=$$list"; \
	if [ -z "$$status" ]; then \
		python3 tools/ci/gate.py verify --fast --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --stream --log "$(GATE_FAST_LOG)" --stamp "$(GATE_FAST_SHA)" --raw "$(GATE_RAW_LOG)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(GATE_DAGGER_RUN) verify --source=. --tests=false --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) "$$@"; \
	else \
		python3 tools/ci/gate.py run --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --stream --log "$(GATE_RAW_LOG).fast.verdict" --raw "$(GATE_RAW_LOG)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(GATE_DAGGER_RUN) verify --source=. --tests=false --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) "$$@"; \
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
	python3 tools/ci/gate.py verify --managed --engine "$(DAGGER_ENGINE)" --docker-host "$(DAGGER_DOCKER_HOST)" --stream --log "$(GATE_LOG)" --stamp "$(GATE_SHA)" --raw "$(GATE_RAW_LOG)" --silence-seconds "$${GATE_SILENCE_SECONDS}" -- $(GATE_DAGGER_RUN) verify --source=. --run-id="$(LANE_RUN_ID)" $(GATE_SIZING_ARGS) $(NIX_CACHE_ARG) $(GATE_REPORT_ALL_ARG) "$$@"

.PHONY: test-nix
test-nix:
	$(DAGGER_RUN) nix-tests --source=. --arch="$(NIX_PACKAGE_ARCH)"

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
	status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || { echo 'build-daemon: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'build-daemon: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'build-daemon: HEAD must be a full commit ID' >&2; exit 1; }; \
	case "$${DAEMON_TARGET:-}" in $(DAEMON_TARGET_AARCH64)|$(DAEMON_TARGET_X86_64)|$(DAEMON_TARGET_MACOS)) ;; *) echo "build-daemon: unsupported DAEMON_TARGET (detected host arch: $(DAEMON_HOST_ARCH)); set DAEMON_TARGET to one of: $(DAEMON_TARGET_AARCH64), $(DAEMON_TARGET_X86_64), $(DAEMON_TARGET_MACOS)" >&2; exit 1;; esac; \
	echo "build-daemon: using DAEMON_TARGET=$$DAEMON_TARGET"; \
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
		$(DAGGER_RUN) daemon-macos-build --source=. --macos-sdk="$$sdk" --build-commit="$$revision" $(if $(DAEMON_DEV_GUEST_PINS),--dev-guest-pins="$(DAEMON_DEV_GUEST_PINS)") export --path="$$temporary/bundle"; \
	else \
		$(DAGGER_RUN) daemon-build --source=. --target="$$DAEMON_TARGET" --build-commit="$$revision" $(if $(DAEMON_DEV_GUEST_PINS),--dev-guest-pins="$(DAEMON_DEV_GUEST_PINS)") export --path="$$temporary/bundle"; \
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

.PHONY: macos-sdk-publish
macos-sdk-publish:
	@$(GATE_PRECOMMAND) python3 tools/ci/macos_sdk_artifact.py publish --sdk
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

.PHONY: gpui-macos-binary gpui-linux-binary gpui-bundle gpui-macos-dmg
gpui-macos-binary:
	@$(GPUI_MACOS_PREPARE) $(call GPUI_BINARY_BEGIN,macos) $(DAGGER_RUN) gpui-macos-release-binary --source=. --macos-sdk="$$sdk" --source-revision="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(RELEASE_TAG_ARG) export --path="$$temporary/binary"; \
	app="$$temporary/binary/GitVane.app/Contents/MacOS"; ln "$$app/gitvane-gpui" "$$temporary/binary/"; ln "$$app/gv" "$$app/gitvane-structural-helper" "$$app/gitvane-lore" "$$temporary/binary/cli/"; $(call GPUI_BINARY_END,macos)

gpui-linux-binary:
	@$(call GPUI_BINARY_BEGIN,linux) $(DAGGER_RUN) gpui-linux-release-binary --source=. --source-revision="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(RELEASE_TAG_ARG) export --path="$$temporary/binary"; $(call GPUI_BINARY_END,linux)

GPUI_BUNDLE_TARGET ?= linux
GPUI_BUNDLE_APP ?=
GPUI_BUNDLE_DAEMONS ?=
GPUI_BUNDLE_CLI ?=
GPUI_BUNDLE_LORE ?=

gpui-bundle:
	@set -eu; \
	case "$(GPUI_BUNDLE_TARGET)" in linux|linux-app|linux-cli|macos|macos-app|macos-daemons|macos-daemons-x86_64|macos-daemons-aarch64|lore-helper-linux|lore-helper-macos) ;; *) echo 'gpui-bundle: GPUI_BUNDLE_TARGET must be linux, linux-app, linux-cli, macos, macos-app, macos-daemons, macos-daemons-x86_64, macos-daemons-aarch64, lore-helper-linux or lore-helper-macos' >&2; exit 1;; esac; \
	status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || { echo 'gpui-bundle: source tree must be clean for commit provenance' >&2; exit 1; }; \
	revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
	case "$$revision" in *[!0-9a-f]*|'') echo 'gpui-bundle: HEAD must be a full lowercase commit ID' >&2; exit 1;; esac; \
	test "$${#revision}" -eq 40 || { echo 'gpui-bundle: HEAD must be a full commit ID' >&2; exit 1; }; \
	if [ -n "$${APPLE_APP_STORE_CONNECT_API_KEY:-}" ] && [ -z "$${APPLE_CERTIFICATE:-}" ]; then echo 'gpui-bundle: notarization requires APPLE_CERTIFICATE' >&2; exit 1; fi; \
	$(GATE_PRECOMMAND) mkdir -p dist; \
	temporary=$$($(GATE_PRECOMMAND) mktemp -d dist/.gpui-bundle.XXXXXX); \
	trap '$(GATE_PRECOMMAND) rm -rf "$$temporary"' EXIT; \
	case "$(GPUI_BUNDLE_TARGET)" in \
	linux) \
		if [ -n "$(GPUI_BUNDLE_APP)$(GPUI_BUNDLE_CLI)$(GPUI_BUNDLE_DAEMONS)" ]; then set -- --app="$(GPUI_BUNDLE_APP)" --cli="$(GPUI_BUNDLE_CLI)" --daemons="$(GPUI_BUNDLE_DAEMONS)"; else set --; fi; \
		if [ -n "$(GPUI_BUNDLE_LORE)" ]; then set -- "$$@" --lore="$(GPUI_BUNDLE_LORE)"; fi; \
		$(DAGGER_RUN) gpui-linux-deb --source=. "$$@" --source-revision="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(RELEASE_TAG_ARG) export --path="$$temporary/bundle";; \
	lore-helper-linux) \
		$(DAGGER_RUN) gpui-lore-helper --source=. --target=x86_64-unknown-linux-gnu --source-revision="$$revision" export --path="$$temporary/bundle";; \
	lore-helper-macos) \
		$(GPUI_MACOS_PREPARE) $(DAGGER_RUN) gpui-lore-helper --source=. --target=aarch64-apple-darwin --macos-sdk="$$sdk" --source-revision="$$revision" export --path="$$temporary/bundle";; \
	linux-app) \
		$(DAGGER_RUN) gpui-linux-app --source=. --source-revision="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(RELEASE_TAG_ARG) export --path="$$temporary/bundle";; \
	linux-cli) \
		$(DAGGER_RUN) gpui-linux-cli --source=. --source-revision="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(RELEASE_TAG_ARG) export --path="$$temporary/bundle";; \
	macos-app) \
		$(GPUI_MACOS_PREPARE) $(DAGGER_RUN) gpui-macos-app --source=. --macos-sdk="$$sdk" --source-revision="$$revision" $(ACCOUNT_RELAY_URL_ARG) $(RELEASE_TAG_ARG) export --path="$$temporary/bundle";; \
	macos-daemons*) \
		case "$(GPUI_BUNDLE_TARGET)" in *-x86_64) set -- --target=$(DAEMON_TARGET_X86_64);; *-aarch64) set -- --target=$(DAEMON_TARGET_AARCH64);; *) set --;; esac; \
		$(DAGGER_RUN) gpui-macos-daemons --source=. "$$@" --source-revision="$$revision" export --path="$$temporary/bundle";; \
	macos) \
		if [ -n "$(GPUI_BUNDLE_APP)$(GPUI_BUNDLE_DAEMONS)" ]; then set -- --app="$(GPUI_BUNDLE_APP)" --daemons="$(GPUI_BUNDLE_DAEMONS)"; \
			if [ -n "$(GPUI_BUNDLE_LORE)" ]; then set -- "$$@" --lore="$(GPUI_BUNDLE_LORE)"; else $(GPUI_MACOS_PREPARE) set -- "$$@" --macos-sdk="$$sdk"; fi; \
		else $(GPUI_MACOS_PREPARE) set -- --macos-sdk="$$sdk" $(RELEASE_TAG_ARG); fi; \
		secrets=''; \
		if [ -n "$${APPLE_CERTIFICATE:-}" ]; then secrets='--certificate=env:APPLE_CERTIFICATE --certificate-password=env:APPLE_CERTIFICATE_PASSWORD'; \
			if [ -n "$${APPLE_APP_STORE_CONNECT_API_KEY:-}" ]; then secrets="$$secrets --app-store-connect-api-key=env:APPLE_APP_STORE_CONNECT_API_KEY"; fi; fi; \
		$(DAGGER_RUN) gpui-macos-bundle --source=. "$$@" --source-revision="$$revision" --source-date-epoch="$$($(GATE_PRECOMMAND) git show -s --format=%ct)" $(ACCOUNT_RELAY_URL_ARG) $$secrets export --path="$$temporary/bundle";; \
	esac; \
	test "$$($(GATE_PRECOMMAND) cat "$$temporary/bundle/source-revision.txt")" = "$$revision"; \
	if [ -e "dist/gpui-bundle-$(GPUI_BUNDLE_TARGET)" ]; then $(GATE_PRECOMMAND) mv "dist/gpui-bundle-$(GPUI_BUNDLE_TARGET)" "$$temporary/previous"; fi; \
	$(GATE_PRECOMMAND) mv "$$temporary/bundle" "dist/gpui-bundle-$(GPUI_BUNDLE_TARGET)"; \
	echo "GPUI $(GPUI_BUNDLE_TARGET) bundle exported to dist/gpui-bundle-$(GPUI_BUNDLE_TARGET)"

GPUI_APP ?=

gpui-macos-dmg:
	@set -eu; \
	test -f "$(GPUI_APP)/Contents/Info.plist" || { echo 'gpui-macos-dmg: GPUI_APP must be a GitVane.app folder' >&2; exit 1; }; \
	$(DAGGER_RUN) gpui-macos-disk-image --source=. --app="$(GPUI_APP)" --source-date-epoch="$$($(GATE_PRECOMMAND) git show -s --format=%ct)" export --path=dist/gpui-macos-dmg

COMPANION_IOS_PACKAGE ?= companion-client-ffi

.PHONY: companion-ios-lib
companion-ios-lib:
	@set -eu; \
	$(GATE_PRECOMMAND) xcodebuild -version > /dev/null || { echo 'companion-ios-lib: needs a Mac with Xcode' >&2; exit 1; }; \
	revision=$$($(GATE_PRECOMMAND) git rev-parse HEAD); \
	status=$$($(GATE_PRECOMMAND) git status --porcelain); test -z "$$status" || revision="$$revision-dirty"; \
	$(GATE_PRECOMMAND) mkdir -p dist; \
	work=$$($(GATE_PRECOMMAND) mktemp -d dist/.companion-ios.XXXXXX); \
	$(DAGGER_RUN) companion-ios-lib --source=. --package-name=$(call shell-quote,$(COMPANION_IOS_PACKAGE)) export --path="$$work/build"; \
	$(GATE_PRECOMMAND) mkdir "$$work/bundle"; \
	$(GATE_PRECOMMAND) xcodebuild -create-xcframework \
		-library "$$work/build/aarch64-apple-ios/libcompanion_client.a" -headers "$$work/build/headers" \
		-library "$$work/build/aarch64-apple-ios-sim/libcompanion_client.a" -headers "$$work/build/headers" \
		-output "$$work/bundle/GitVaneCompanionClient.xcframework"; \
	$(GATE_PRECOMMAND) cp "$$work/build/companion_client.swift" THIRD_PARTY_NOTICES.txt "$$work/bundle/"; \
	echo "$$revision" > "$$work/bundle/VERSION"; \
	if [ -e dist/companion-ios ]; then $(GATE_PRECOMMAND) mv dist/companion-ios "$$work/previous"; fi; \
	$(GATE_PRECOMMAND) mv "$$work/bundle" dist/companion-ios; \
	echo "iPhone library exported to dist/companion-ios, work files left in $$work"

endif
