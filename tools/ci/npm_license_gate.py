import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
from urllib.parse import quote
from urllib.request import urlopen


PACKAGE_KEY = re.compile(r"^  ([^ \n][^\n]*):$", re.MULTILINE)
ALLOWED = frozenset({"MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0"})
EXCEPTIONS = {
    "@csstools/color-helpers@6.1.1": ("MIT-0", "permissive MIT zero attribution variant"),
    "@csstools/css-syntax-patches-for-csstree@1.1.12": ("MIT-0", "permissive MIT zero attribution variant"),
    "argparse@2.0.1": ("Python-2.0", "permissive Python Software Foundation terms"),
    "caniuse-lite@1.0.30001810": ("CC-BY-4.0", "attribution data; preserve credit in notices"),
    "glob@13.0.6": ("BlueOak-1.0.0", "permissive Blue Oak Model License"),
    "lru-cache@11.5.2": ("BlueOak-1.0.0", "permissive Blue Oak Model License"),
    "mdn-data@2.27.1": ("CC0-1.0", "public domain dedication for data"),
    "minimatch@10.2.6": ("BlueOak-1.0.0", "permissive Blue Oak Model License"),
    "minipass@7.1.3": ("BlueOak-1.0.0", "permissive Blue Oak Model License"),
    "path-scurry@2.0.2": ("BlueOak-1.0.0", "permissive Blue Oak Model License"),
}
FORBIDDEN = re.compile(r"(?:^|[^A-Z])(?:A?GPL|LGPL)(?:-|$)", re.IGNORECASE)
WORKERS = 20


def lock_packages(path: Path) -> list[str]:
    text = path.read_text()
    start = text.index("\npackages:\n") + len("\npackages:\n")
    end = text.index("\nsnapshots:\n", start)
    packages = [match.group(1).strip("'") for match in PACKAGE_KEY.finditer(text[start:end])]
    if not packages or len(packages) != len(set(packages)):
        raise ValueError("npm lock package population is empty or duplicated")
    return packages


def registry_license(package: str) -> tuple[str, str]:
    name, version = package.rsplit("@", 1)
    url = f"https://registry.npmjs.org/{quote(name, safe='@')}/{quote(version, safe='')}"
    with urlopen(url, timeout=30) as response:
        metadata = json.load(response)
    license_value = metadata.get("license")
    if isinstance(license_value, dict):
        license_value = license_value.get("type")
    if not isinstance(license_value, str) or not license_value:
        raise ValueError(f"{package}: missing license")
    return package, license_value


def permitted(package: str, license_value: str) -> bool:
    if FORBIDDEN.search(license_value):
        return False
    expression = license_value.strip("()")
    branches = re.split(r"\s+OR\s+", expression)
    if any(all(part.strip() in ALLOWED for part in re.split(r"\s+AND\s+", branch)) for branch in branches):
        return True
    exception = EXCEPTIONS.get(package)
    return exception is not None and exception[0] == license_value


def audit(lockfile: Path) -> dict:
    packages = lock_packages(lockfile)
    with ThreadPoolExecutor(max_workers=WORKERS) as executor:
        licenses = dict(executor.map(registry_license, packages))
    if len(licenses) < len(packages):
        raise ValueError(f"npm package population: expected >= {len(packages)}, actual {len(licenses)}")
    rejected = [f"{package}: {license_value}" for package, license_value in licenses.items()
                if not permitted(package, license_value)]
    if rejected:
        raise ValueError("npm disallowed licenses: " + ", ".join(sorted(rejected)))
    return {"expected": len(packages), "actual": len(licenses),
            "counts": dict(sorted(Counter(licenses.values()).items())), "packages": dict(sorted(licenses.items()))}


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("lockfile", type=Path)
    parser.add_argument("output", type=Path)
    arguments = parser.parse_args()
    result = audit(arguments.lockfile)
    arguments.output.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    print(f"npm licenses: expected >= {result['expected']}, actual {result['actual']}")


if __name__ == "__main__":
    main()
