import re


VERSIONED = re.compile(r'-[0-9]')
RECIPE_PREFIXES = ('gcc-wrapper-', 'binutils-wrapper-', 'expand-response-params', 'gitvane-')
RUST_PREFIXES = ('rustc-', 'cargo-', 'rust-', 'clippy-', 'rustfmt-')
# linked into GitVane's static guest programs, so no store path names it
STATIC_LIBRARY_PREFIX = 'musl-'


def uncovered(names, components):
    def covered(name):
        return (name.startswith(RECIPE_PREFIXES) or name.startswith(RUST_PREFIXES)
                or not VERSIONED.search(name)
                or any(name == part or name.startswith(f'{part}-') for part in components))

    if not names or not components:
        raise ValueError('nothing to check for licence texts')
    missing = sorted(name for name in names if not covered(name))
    if not any(part.startswith(STATIC_LIBRARY_PREFIX) for part in components):
        missing.append('musl')
    return missing
