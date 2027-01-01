#!/usr/bin/env python3
import ast
import posixpath
import re
import subprocess
import sys
import tomllib

GIT_TIMEOUT = 15
COMMIT_PEEL = "^{commit}"
DEFAULT_REMOTE = "origin/main"
DEFAULT_LOCAL = "HEAD"
PACKAGES_OPTION = "--packages"
CRATES_DIR = "crates"
MANIFEST = "Cargo.toml"
OWN_LOCKFILE = "Cargo.lock"
NIX_LANE_DIRECTORY = "crates/webview-wpe"
NIX_LANE_SOURCES = ("nix/webview-wpe.nix", "nix/wpewebkit.nix", "crates/webview-wire/",
                    "crates/shared-errors/", "Cargo.toml", "rustfmt.toml", "rust-toolchain.toml")
WORKSPACE_MANIFEST = "Cargo.toml"
NIX_LANE_INHERITORS = ("crates/shared-errors", "crates/webview-wire")
INHERITED_TABLES = ("dependencies", "build-dependencies")
ERRORS_DIRECTORY = "crates/shared-errors/"
ERRORS_ROOT = ERRORS_DIRECTORY + "src/lib.rs"
ERRORS_FOR_NIX_LANE = (ERRORS_DIRECTORY + "Cargo.toml", ERRORS_DIRECTORY + "src/webview_helper.rs",
                       ERRORS_DIRECTORY + "src/webview_wire.rs")
NIX_LANE_MARKER = "ebview"
LORE_LANE_DIRECTORY = "crates/engine/lore-helper"
LORE_LANE_SOURCES = ("crates/engine/lore-wire/", "crates/engine/lore/",
                     "crates/shared-errors/src/lore.rs", "rustfmt.toml", "rust-toolchain.toml",
                     "deny.toml")
VM_ONLY_TEST_TARGETS = {("webview-wpe", "page")}
LIB_TARGET = "lib"
CONSOLIDATED_SOURCE = "tools/ci/cargo_test_targets.py"
CONSOLIDATED_REGISTRY = "PACKAGES"
UNBUILT_REGISTRY = "UNBUILT_FEATURE_GATED_TEST_TARGETS"
REQUIRED_FEATURES = "required-features"
LIB_SOURCE = "src/lib.rs"
COVERED_DIRECTORIES = ("src/", "tests/")
CONSOLIDATED_MAIN = re.compile(r'\Atests/([^/]+)/main\.rs\Z')
FLAT_TEST = re.compile(r'\Atests/([^/]+)\.rs\Z')
SUPPORT_DIRECTORIES = {"support", "common"}
MODULE_DECLARATION = re.compile(r'^mod (\w+);$')
PATH_ATTRIBUTE = re.compile(r'^#\[path = "([^"]+)"\]$')
TEST_ATTRIBUTE = re.compile(r'#\[(?:\w+::)*test\b')
CHILD_MODULE = re.compile(r'^\s*(?:pub )?mod \w+;', re.MULTILINE)


def git(*arguments):
    result = subprocess.run(["git", *arguments], capture_output=True, text=True,
                            timeout=GIT_TIMEOUT)
    if result.returncode != 0:
        raise RuntimeError(f"git {' '.join(arguments)}: {result.stderr.strip()}")
    return result.stdout.strip()


def lane_files(name):
    return set(filter(None, git("ls-tree", "-r", "-z", "--name-only", name, "--",
                                CRATES_DIR).split("\0")))


def lane_crate_directory(path, directories):
    owners = [directory for directory in directories if path.startswith(directory + "/")]
    return max(owners, key=len) if owners else None


def inherited_entries(name):
    workspace = tomllib.loads(git("show", f"{name}:{WORKSPACE_MANIFEST}"))["workspace"]
    used = set()
    for directory in NIX_LANE_INHERITORS:
        manifest = tomllib.loads(git("show", f"{name}:{directory}/{MANIFEST}"))
        for table in INHERITED_TABLES:
            used.update(manifest.get(table, {}))
    return (workspace.get("package"),
            {entry: workspace["dependencies"].get(entry) for entry in sorted(used)})


def reaches_nix_lane(base, head, path):
    if not path.startswith(NIX_LANE_SOURCES):
        return False
    if base is None:
        return True
    if path == WORKSPACE_MANIFEST:
        known = lane_files(base)
        return (any(f"{directory}/{MANIFEST}" not in known for directory in NIX_LANE_INHERITORS)
                or inherited_entries(base) != inherited_entries(head))
    if path == ERRORS_ROOT:
        changes = git("diff", "-U0", base, head, "--", path).splitlines()
        return any(line.startswith(("+", "-")) and NIX_LANE_MARKER in line for line in changes)
    return not path.startswith(ERRORS_DIRECTORY) or path in ERRORS_FOR_NIX_LANE


def touched_crate_directories(base, head, files):
    if base is None:
        paths = files
    else:
        paths = filter(None, git("diff", "--no-renames", "-z", "--name-only", base, head,
                                 "--", CRATES_DIR, *NIX_LANE_SOURCES,
                                 *LORE_LANE_SOURCES).split("\0"))
    directories = {path[:-len(MANIFEST) - 1] for path in files
                   if path.endswith("/" + MANIFEST)}
    touched = set()
    for path in paths:
        if NIX_LANE_DIRECTORY in directories and reaches_nix_lane(base, head, path):
            touched.add(NIX_LANE_DIRECTORY)
        if LORE_LANE_DIRECTORY in directories and path.startswith(LORE_LANE_SOURCES):
            touched.add(LORE_LANE_DIRECTORY)
        directory = lane_crate_directory(path, directories)
        if directory is None:
            continue
        inside = path[len(directory) + 1:]
        own_workspace = f"{directory}/{OWN_LOCKFILE}" in files
        if own_workspace or inside == MANIFEST or inside.startswith(COVERED_DIRECTORIES):
            touched.add(directory)
    return touched


def registry_entries(name, registry):
    source = ast.parse(git("show", f"{name}:{CONSOLIDATED_SOURCE}"))
    for node in source.body:
        if isinstance(node, ast.Assign) and any(
                isinstance(target, ast.Name) and target.id == registry
                for target in node.targets):
            return set(ast.literal_eval(node.value))
    raise LookupError(f"{CONSOLIDATED_SOURCE} declares no {registry}")


def consolidated_packages(name):
    return registry_entries(name, CONSOLIDATED_REGISTRY)


def consolidated_modules(name, main, files):
    base = posixpath.dirname(main)
    modules = []
    attributes = []
    for line in git("show", f"{name}:{main}").splitlines():
        if line.startswith("#["):
            attributes.append(line)
            continue
        declared = MODULE_DECLARATION.match(line)
        if declared:
            module = declared.group(1)
            relocated = [PATH_ATTRIBUTE.match(attribute) for attribute in attributes]
            relocated = [match.group(1) for match in relocated if match]
            if relocated:
                source = posixpath.normpath(posixpath.join(base, relocated[0]))
            elif f"{base}/{module}.rs" in files:
                source = f"{base}/{module}.rs"
            else:
                source = f"{base}/{module}/mod.rs"
            if SUPPORT_DIRECTORIES.intersection(posixpath.dirname(source).split("/")):
                attributes = []
                continue
            text = git("show", f"{name}:{source}")
            if TEST_ATTRIBUTE.search(text) or CHILD_MODULE.search(text):
                modules.append(module)
        attributes = []
    return modules


def lane_package_targets(name, directory, manifest, files):
    package = manifest["package"]
    inside = {path[len(directory) + 1:] for path in files if path.startswith(directory + "/")}
    targets = {LIB_TARGET} if LIB_SOURCE in inside else set()
    declared = manifest.get("test", [])
    covered = set()
    unbuilt = (VM_ONLY_TEST_TARGETS | registry_entries(name, UNBUILT_REGISTRY)
               if any(REQUIRED_FEATURES in entry for entry in declared) else set())
    for entry in declared:
        path = entry.get("path", f"tests/{entry['name']}.rs")
        covered.add(path)
        if REQUIRED_FEATURES in entry and (package["name"], entry["name"]) in unbuilt:
            continue
        if CONSOLIDATED_MAIN.match(path) and package["name"] in consolidated_packages(name):
            targets.update(consolidated_modules(name, f"{directory}/{path}", files))
        else:
            targets.add(entry["name"])
    for path in inside - covered if package.get("autotests", True) else ():
        for pattern in (CONSOLIDATED_MAIN, FLAT_TEST):
            matched = pattern.match(path)
            if matched:
                targets.add(matched.group(1))
    return sorted(targets)


def requirements(base, head):
    files = lane_files(head)
    required = {}
    for directory in sorted(touched_crate_directories(base, head, files)):
        manifest = tomllib.loads(git("show", f"{head}:{directory}/{MANIFEST}"))
        targets = lane_package_targets(head, directory, manifest, files)
        if targets:
            required[manifest["package"]["name"]] = targets
    return required


def package_requirements(head, names):
    files = lane_files(head)
    directories = {}
    for path in files:
        if path.endswith("/" + MANIFEST):
            manifest = tomllib.loads(git("show", f"{head}:{path}"))
            directories[manifest["package"]["name"]] = (path[:-len(MANIFEST) - 1], manifest)
    required = {}
    for name in names:
        if name not in directories:
            raise LookupError(f"{name} is not a package under {CRATES_DIR}")
        required[name] = lane_package_targets(head, *directories[name], files)
        if not required[name]:
            raise LookupError(f"{name} has no test targets")
    return required


def lane_spec(required):
    return " ".join(f"{package}:{','.join(targets)}" for package, targets in required.items())


def spec(remote, local):
    return lane_spec(requirements(git("merge-base", remote, local),
                                  git("rev-parse", local + COMMIT_PEEL)))


if __name__ == "__main__":
    arguments = sys.argv[1:]
    named = arguments[:1] == [PACKAGES_OPTION]
    if not named and len(arguments) > 2:
        raise SystemExit("usage: touched_lanes.py [REMOTE [LOCAL] | --packages NAME ...]")
    try:
        if named:
            print(lane_spec(package_requirements(DEFAULT_LOCAL, arguments[1:])))
        else:
            print(spec(*(arguments + [DEFAULT_REMOTE, DEFAULT_LOCAL][len(arguments):])))
    except Exception as error:
        raise SystemExit(f"touched lanes: {error}") from error
