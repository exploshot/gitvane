# QA harness (NGG-62)

Mounts the REAL application shell (`@/App.vue`) in vitest/jsdom against a
mocked Tauri IPC layer, so a flow can be driven end to end - click, type,
submit - and asserted on user-observable DOM outcomes, not on hand-patched
Pinia state or on exposed component methods called directly.

## Files

- `ipcHarness.ts` - `buildIpcCommands(overrides)`: a `commands` replacement
  typed against `typeof commands` from the GENERATED bindings
  (`src/types/generated/bindings.ts`). Every command not explicitly given a
  fixture resolves to `{status:'error', error:{code:'ipc', message:
  'NGG-62: no fixture registered for IPC command "<name>" ...'}}` - a valid,
  typed value for ANY command's return type (the error branch of
  `Result<T, IpcError>` does not depend on `T`), so an un-fixtured command
  fails loudly and by name instead of returning `undefined` or crashing.
- `invariants.ts` - four reusable assertion helpers, see below.
- `mountApp.ts` - `mountRealApp()`: mounts `App.vue` with a fresh Pinia.
- `__tests__/ipcHarness.spec.ts` - the fixture-coverage test.

## The existing pattern this extends

Every mocking approach already in the tree (`grep -rl "vi.mock('@/types/generated/bindings'" src`)
replaces the `commands` export with a hand-picked, per-spec `vi.fn()`
object (`src/__tests__/appNavigation.spec.ts`,
`src/components/views/__tests__/GcRepositoryView.spec.ts`, and others). This
harness generalizes exactly that pattern into one shared, typed module: the
same `vi.mock('@/types/generated/bindings', () => ({ commands: ... }))` call
still lives in each spec (required - vitest only hoists a `vi.mock` call
that is syntactically present in that file), but the object it returns now
comes from `buildIpcCommands()`, checked against every key of `typeof
commands` instead of an ad hoc subset.

A separate small mocking idiom (`vi.mock('@tauri-apps/api/core', () =>
({isTauri: () => true}))` plus a captured `getCurrentWindow().listen`
callback) already exists in
`src/composables/__tests__/useRepositoryAutoRefresh.remoteSync.spec.ts` and
`useRemoteConnectionsWindow.spec.ts`. The E2E flow spec extends that too,
generalized to support multiple concurrent listeners (the real app
registers more than one), inline in the spec per the same vitest hoisting
constraint.

## How binding drift breaks the harness

`CommandFixtures` is `{ [K in keyof typeof commands]: (...args:
Parameters<commands[K]>) => ReturnType<commands[K]> }` - a full mapped type,
not `Partial`. Consequences, all at `pnpm typecheck` / `vue-tsc` / build
time, not at test-run time:

- A command REMOVED or RENAMED upstream: `DEFAULT_FIXTURES`'s literal for
  that old name becomes an excess property - compile error.
- A command ADDED upstream: `DEFAULT_FIXTURES` is missing a required key -
  compile error, naming the missing property.
- A command's PARAMETER or RETURN shape changes (the exact NGG-62 example:
  `CommitNode.sha` renamed, or `BranchRef.targetSha` retyped): any spec's
  literal override for that command stops structurally matching - compile
  error at that call site.

`src/tests/harness/__tests__/ipcHarness.spec.ts` adds a second, RUNTIME
layer, independent of the type check: it imports the real (unmocked)
`commands` export, asserts its key count against a population floor derived
outside the fixture map, and asserts the fixture map's keys are exactly
that set - plus a negative case that deliberately omits one command and
proves the resulting fixture names it by string, not silently.

## The four reusable invariant helpers (`invariants.ts`)

1. `expectNoClippingAncestor(element, boundary?)` / `findClippingAncestor` -
   walks the element's REAL `parentElement` chain (post-Teleport, as
   rendered) up to `boundary` (default `document.body`), failing if any
   ancestor's class list, inline style, or jsdom-computed style declares
   `overflow: hidden`/`clip`. Nothing about the chain is hardcoded; it is
   discovered at call time from the live DOM.
2. `expectTransientStatusSettles({read, transient, trigger, settle})` -
   drives a real transition and fails, naming the stuck value, if the
   status is still `transient` after `settle()` resolves and a bounded
   number of flush cycles pass. Self-checks that the transient state was
   actually observed first, so it cannot pass vacuously.
3. `expectSurfaceStaysMountedAfterActivation({activate, locate, settle?})` -
   fails if `locate()` is null or disconnected either immediately after
   `activate()` or after `settle()`'s side effects finish.
4. `expectFixtureCoverage(actualNames, fixtureKeys, populationFloor)` - the
   general form of the coverage check above; reusable by any other
   typed-fixture map, not specific to `commands`.

## The flow driven end to end

`__tests__/remoteConnectFlow.e2e.spec.ts`: from the real dashboard, open the
topbar's repository-source menu (invariant 1: the Teleported panel must not
sit inside `[data-ui="repo-source.group"]`, which deliberately keeps its
OWN `overflow-hidden` for its rounded corners - the exact shape of the
NGG-244 regression this guards against generally), click "Connect to
remote..." (invariant 3: the dialog must still be mounted after sshHosts
loads), select a host, fill in path/label, submit, and let the app navigate
into the newly opened remote repository tab. Then simulate a real
`invalidated` remote event arriving over the (mocked) Tauri event channel
and prove the workspace tab's health pill (invariant 2) leaves "Syncing"
once the triggered refresh - held open deterministically via a single
IPC-command-level `mockImplementationOnce`, then resolved by hand - settles,
asserting it lands on "Connected".

## What jsdom can and cannot prove here

**Can prove:** DOM structure and attachment (is this element mounted, is it
connected, is it a descendant of that element, right now, after this async
work); text content and ARIA state; class-list-declared and inline-style
clipping; Pinia/store state reached through real component code paths (not
hand-patched); real async settling of a Vue reactive chain across ticks.

**Cannot prove:** anything requiring actual layout or paint. jsdom performs
no box layout - `getBoundingClientRect`, `offsetWidth/Height`,
`scrollWidth/Height` are always zero (component code that reads them, like
`GcContextMenu.place()`, is not meaningfully exercised here). A "clipped"
element the class-list/computed-style check misses (e.g. clipped purely by
a transform or by being positioned outside an ancestor's box with no
`overflow` property set at all) is invisible to `findClippingAncestor`.
Whether Tailwind's generated utility stylesheet actually parses and matches
in jsdom's CSSOM is UNVERIFIED from this box - no `vitest run` occurred in
this session (see below); the class-list check does not depend on that and
is the load-bearing signal, the computed-style check is defense in depth
only. None of this harness's assertions read pixel geometry, and none
should be added that do.

**The remaining gap belongs to native smoke evidence** (a real Tauri window,
or a CI-built bundle driven by Playwright/WebDriver) - the only way to
observe actual clipping, paint, and 60fps-budget frame timing referenced in
`CLAUDE.md` 2.4's benchmark notes.

## Driving the real built app instead of jsdom (not built this session)

The ticket's eventual aim is `tauri-driver`/WebDriver or Playwright against
a CI-built bundle. What exists already pointing that way:

- `Ci.tauriBuild` in `ci/src/index.ts` (per `CLAUDE.md` 2.1/4) produces a
  build function, though the workflow does not publish cross-platform
  bundles.
- `qa/vite.config.ts`-style dev-only IPC injection already exists for a
  DIFFERENT, browser-driven harness (`qa/ipc-mock.ts`, `vite.config.ts`'s
  `ngg-qa-ipc` plugin, `pnpm dev:qa`) - built for an earlier iteration of
  this same ticket. It mocks at the `window.__TAURI_INTERNALS__.invoke`
  transport layer (a real browser, not jsdom) rather than at the generated
  `commands` module, and is meant to be driven by a human or a browser
  automation tool pointed at `http://localhost:5174`, not by vitest.
- `tools/tauri-mcp/` (`pnpm dev:mcp`) exists in `package.json` but this
  session did not inspect what it drives.

What it would take: (1) a CI-built bundle or `tauri dev` target (native
window, not `pnpm dev:qa`'s browser-only IPC mock, since `tauri-driver` has
no macOS WebDriver support per this ticket's own history - Linux only, or
Playwright against a packaged bundle); (2) a real or fixture-backed IPC
layer on that build (`qa/ipc-mock.ts` is the closest existing piece, but it
is dev-server-only, gated out of `pnpm build`); (3) a driver (WebDriver or
Playwright) that this repo does not yet depend on; (4) running that inside
Dagger per `CLAUDE.md` 5.2/5.3, since it is a build/test surface. None of
this was built or run in this session - out of scope per the brief
("Also report, without building it").

## Nothing in this session was run

No `cargo`, `pnpm`, `vitest`, `tsc`, `eslint`, `dagger`, or `make` command
ran on this host or via the gate (`CLAUDE.md` 5.2). Every claim about types
above (mapped-type completeness, per-command structural checks) is a static
claim about what TypeScript's assignability rules do with the code as
written, not an observed `pnpm typecheck` pass. The two spec files in this
harness (`ipcHarness.spec.ts`, `remoteConnectFlow.e2e.spec.ts`) have never
been executed by `vitest run`.
