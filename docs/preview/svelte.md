# Svelte source mapping in application previews

GitVane copies the selected PR revision into an isolated preview guest. For a
plain Svelte Vite project, the guest copy receives a development-only Vite
plugin. SvelteKit uses its guest-copied `src/app.html` template and `static/`
asset directory. Both load a
DOM observer that reads compiler `__svelte_meta.loc` locations. The active
checkout and production build configuration are untouched.

| Project | Guest setup fixture | Mapping evidence | Live guest verification |
|---|---|---|---|
| Svelte 4 with `@sveltejs/vite-plugin-svelte` | `crates/agents/tests/fixtures/preview_svelte_v4` | Two mounted regions from one component, unmounts and focus are covered with simulated compiler metadata | Not run |
| Svelte 5 with `@sveltejs/vite-plugin-svelte` | `crates/agents/tests/fixtures/preview_svelte_vite5` | Same DOM protocol and simulated metadata coverage | Not run |
| SvelteKit dev with Svelte 5 | `crates/agents/tests/fixtures/preview_svelte_kit5` | Guest `src/app.html` injection is covered; hydrated client regions use the same DOM protocol | Not run |

The browser reports each mounted DOM region with a stable ID, its source file,
line and column. Svelte 4 metadata lines are converted from zero-based values;
Svelte 5 metadata lines are already one-based. Both metadata columns are converted
to one-based values. Multiple regions from the same component remain distinct.
Fragments, portals and shadow roots are found by scanning the live document.
Removed regions are withdrawn after DOM mutations. Focus scrolls to a live
region and draws a temporary overlay without remounting the application, so
context, stores and router state stay in place.

The review panel shows only source paths in the complete changed-file set for
the selected PR revision. A changed Svelte path without a reported client
region is labeled as unreported on the current page. The file may render on
another route. If the current page reports only instances from other files,
the panel says so.
Missing metadata reports an unsupported adapter state; manual browser
navigation remains available. Route hints are not emitted because DOM source
locations do not establish route reachability.

The guest adapter sends messages through the existing preview bridge. The host
checks origin, size, session, revision, document epoch, path containment and
source identity before accepting a message. Stale or malformed messages never
create a mapping.

The adapter only enables for declared Svelte 4 or 5 projects with
`@sveltejs/vite-plugin-svelte`. Plain Vite projects need exactly one
`vite.config.js`, `.mjs`, `.ts` or `.mts`. SvelteKit projects need a conventional
`src/app.html` template; only the isolated guest copy receives the script.
Other projects keep manual preview. Vite's serve-only hook keeps plain Vite
instrumentation out of production builds. The [Svelte compiler](https://svelte.dev/docs/svelte/svelte-compiler)
documents dev-mode output; [Svelte's client runtime](https://github.com/sveltejs/svelte/blob/main/packages/svelte/src/internal/client/dev/elements.js)
assigns `__svelte_meta` to DOM elements. The [Vite Svelte plugin](https://github.com/sveltejs/vite-plugin-svelte/blob/main/docs/config.md)
documents its development compiler settings.
