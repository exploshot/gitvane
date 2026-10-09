# React source mapping in application previews

The React adapter is optional. The whole application remains available for manual navigation when mapping is absent, unsupported or unavailable. It reads development metadata from mounted React DOM fibers in the isolated preview webview. It does not render components outside their application, rewrite component files, or modify the active checkout. The webview injection is confined to the preview session and is not part of a project production build.

| Application | React | Build | Mapping evidence | Status |
|---|---|---|---|---|
| Vite with `@vitejs/plugin-react` | 18 | Development client | `jsx-dev-runtime` `_debugSource` | Adapter fixture and protocol tests |
| Vite with `@vitejs/plugin-react` | 19 | Development client | `jsx-dev-runtime` `_debugStack` | Vite 19 fixture and protocol test; live run pending |
| Next.js pages router | 19 | Development client after hydration | Same mounted client fiber metadata | Next 19 fixture; live run pending |
| Next.js app router client components | 19 | Development client after hydration | Same mounted client fiber metadata | Next 19 fixture; live run pending |
| Next.js pages or app router client components | 18 | Development client after hydration | React 18 metadata path | Next 18 fixture; live run pending |
| Next.js server-only components | 18 or 19 | Server render | No mounted client fiber | Unsupported for source mapping; manual preview |
| Any production build or missing metadata | 18 or 19 | Production or metadata-free | No reliable development source location | Unsupported for source mapping; manual preview |

The adapter reports only mounted DOM regions whose source location matches a changed path in the reviewed revision. Multiple instances, fragments and portal content produce separate regions. Commits rescan all roots, so unmounted instances disappear and rerendered instances retain their identity. Focusing scrolls to and outlines the actual DOM element; React state, context and router stay in the running application. A region without source metadata, including a server-only component or an SSR gap before hydration, is not claimed as mapped.

The browser receives loaded changed-file paths at webview opening, validated against the isolated revision snapshot. Source metadata must match a revision-relative manifest path exactly after stripping the known guest `/scratch/`, preview origin, or Next client bundle prefix. Files loaded by later PR pagination require reopening the preview webview before they can be mapped. Messages carry session, revision and document epoch and pass the common adapter validator before the UI can display or focus an instance. The adapter does not infer routes from file names; route candidates remain empty until a framework can provide runtime evidence of a navigable route. Mapping is capped at 256 changed source paths, 256 regions and 10,000 visited fibers per document; exceeding a cap leaves manual preview available.

`gv --json preview sources <revision-root> --changed-path <path>` reads the same revision manifest validator as the GUI. Its result reports `ready` with validated paths or `unavailable` when the revision or source path cannot be used. Repository and remote selectors also report unavailable because this read uses the explicit revision root. It does not inspect live browser mounts.

Fixtures are in `src/components/organisms/__tests__/fixtures/preview/`. The Vite fixture contains two stateful counter instances. The Next fixture contains pages and app router client counter usages and a server-only page. The adapter tests exercise the fiber metadata shapes and bridge; these fixtures have not been started in a microVM under the current command restrictions, so browser and hydration compatibility remain unverified.

React 19 development elements carry `_debugStack` into fibers in [React 19.1.1's reconciler source](https://github.com/facebook/react/blob/v19.1.1/packages/react-reconciler/src/ReactFiber.js). Vite's React plugin selects the development JSX runtime in [its plugin implementation](https://github.com/vitejs/vite-plugin-react/blob/main/packages/plugin-react/src/index.ts).
