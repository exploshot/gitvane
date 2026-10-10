# Vue source mapping in application previews

The Vue adapter uses the development [Vue devtools component events](https://github.com/vuejs/core/blob/main/packages/runtime-core/src/devtools.ts) and the SFC `__file` value emitted by [@vitejs/plugin-vue](https://github.com/vitejs/vite-plugin-vue/blob/main/packages/plugin-vue/src/main.ts). GitVane installs its hook in the isolated preview webview before the guest application loads. No application component, story, store, or router is replaced. The running app keeps its own state.

| Application | Build | Mapping implemented | Evidence limit |
|---|---|---|---|
| Vue 3.4+ with Vite and `@vitejs/plugin-vue` | Development | Mounted SFC instances, including repeated instances, fragments and teleports | Contract and fixture tests are present but have not been run in this worktree. `__file` must resolve beneath the guest project root and satisfy the protocol's ASCII path rules. |
| Nuxt 3 with Vite | Development | Hydrated client SFC instances | The Nuxt fixture and simulated hydration event test have not been run in this worktree. Server-only work and hydration gaps have no client instance to focus. |
| Either application | Production or missing SFC metadata | Unsupported | Manual application navigation remains available. |
| Other Vue versions or frameworks | Any | Unsupported or absent | Manual application navigation remains available. |

The review panel lists only mounted instances whose source path appears in the fully loaded changed-file list for the current PR head. Runtime `__file` metadata identifies the file, not an exact source line; the panel displays only its path. A changed Vue file without a mounted instance is reported as unmapped. This does not prove that the file is server-only; the route may simply be unopened. Route candidates are not emitted because component metadata alone does not prove route reachability. The adapter accepts a relative SFC path or a path beneath `/scratch/`, which is the guest's disposable project directory. The host validates every mapped path against the live revision snapshot and rejects traversal, stale revisions, cross-session messages and malformed payloads.

The adapter is confined to the preview webview and is activated only when the guest app emits development Vue metadata. The guest's production build is not modified. The current fixtures are `src-tauri/tests/fixtures/preview/vue-vite` and `src-tauri/tests/fixtures/preview/vue-nuxt`. The adapter tests exercise the devtools event contract, source mapping, focus and unsupported fallback; native fixture launch has not been executed in this worktree.
