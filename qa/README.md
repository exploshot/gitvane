# Browser IPC harness (NGG-62)

Run from the Nix dev shell with dependencies and generated bindings supplied by
CI/the orchestrator. This harness does not generate bindings or build Rust.

- `pnpm dev:qa` — http://localhost:5174, real UI with fixture IPC.
- `pnpm dev` — http://localhost:5173, normal development without fixture IPC.

Click Open to load `/qa/gitvane`. In the browser console:

```js
window.__NGG_QA__.log
window.__NGG_QA__.dialogPath = '/qa/another-repository'
window.__NGG_QA__.dialogPath = null
window.__NGG_QA__.fail('get_commit_graph')
window.__NGG_QA__.reset()
```

The log snapshots command/args in invocation order. `fail` rejects that command
with `{ code: 'ipc', message: '...' }` until reset. Reset clears the log and forced
failures and restores the picker path; it does not reset Vue state. Click Open
again to reload. A null picker path simulates cancellation.

For a `dev:qa` smoke check, start with cleared localStorage and click Open.
Run this assertion in the browser console. It waits for the asynchronous
change-token check to reach a final refresh state:

```js
const timeoutMs = 10_000
const pollMs = 50
const deadline = performance.now() + timeoutMs
let workspace
while (performance.now() < deadline) {
  workspace = document.querySelector('[data-ui="repo.workspace"]')
  if (workspace?.dataset.refreshState === 'ready' || workspace?.dataset.refreshState === 'error') break
  await new Promise(resolve => setTimeout(resolve, pollMs))
}
if (!workspace) throw new Error('Repository did not open')
if (workspace.dataset.refreshState !== 'ready') throw new Error(`Refresh did not settle successfully: ${workspace.dataset.refreshState}`)
if (document.querySelector('[data-ui="repo.refresh-retry"]')) throw new Error('Retry refresh appeared after open')
```

Every command registered in `src-tauri/src/lib.rs`'s `collect_commands!` has a
literal fixture; `src/tests/qaIpcMock.spec.ts` proves the two sets match.
`get_commit_graph`, `list_branches` and
`get_repository_status` carry realistic graph/branch/status data; the rest
resolve minimal valid values. A command with no fixture rejects with an
IpcError naming it; mutations have no simulated filesystem effects.

The Vite plugin exists only for `command === 'serve' && mode === 'qa'`.
It inserts the mock module before the app module. Builds, including QA-mode
builds, have no mock import; the mock also requires DEV and QA mode to install.
Keep screenshots and other browser evidence in gitignored `qa/output/`.
