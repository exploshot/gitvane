import argparse
import json
from pathlib import Path
import tomllib


def inventory(lockfile: Path, metadata_file: Path, npm_file: Path) -> str:
    locked = tomllib.loads(lockfile.read_text())["package"]
    expected = {(item["name"], item["version"]) for item in locked}
    if len(expected) != len(locked) or not expected:
        raise ValueError("Cargo lock package population is empty or duplicated")
    metadata = json.loads(metadata_file.read_text())["packages"]
    actual = {(item["name"], item["version"]) for item in metadata}
    if len(actual) < len(expected) or expected != actual:
        raise ValueError(f"Cargo package population: expected >= {len(expected)}, actual {len(actual)}; missing {sorted(expected - actual)}")
    cargo = {f"{item['name']}@{item['version']}": item["license"] for item in metadata}
    missing = [package for package, license_value in cargo.items() if not license_value]
    if missing:
        raise ValueError(f"Cargo packages without license metadata: {sorted(missing)}")
    npm = json.loads(npm_file.read_text())
    if npm["actual"] < npm["expected"] or len(npm["packages"]) != npm["actual"]:
        raise ValueError("npm license population is incomplete")
    lines = ["GitVane third-party dependency notices", "", "Generated from Cargo.lock and pnpm-lock.yaml.",
             "Each entry lists the package's declared license. Upstream package distributions",
             "contain the corresponding license texts and copyright notices.", "",
             f"Cargo packages: {len(cargo)}", f"npm packages: {len(npm['packages'])}", "", "Cargo:"]
    lines.extend(f"{package} | {license_value}" for package, license_value in sorted(cargo.items()))
    lines.extend(["", "npm:"])
    lines.extend(f"{package} | {license_value}" for package, license_value in sorted(npm["packages"].items()))
    lines.extend(["", "libgit2, bundled by libgit2-sys, is GPL-2.0 with a linking exception.",
                  "Its full terms and bundled third-party notices are in LIBGIT2_COPYING.",
                  "caniuse-lite data: Can I Use (https://caniuse.com/), CC-BY-4.0.", ""])
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("lockfile", type=Path)
    parser.add_argument("metadata", type=Path)
    parser.add_argument("npm", type=Path)
    parser.add_argument("notices", type=Path)
    parser.add_argument("--write", action="store_true", help="write validated dependency notices")
    arguments = parser.parse_args()
    generated = inventory(arguments.lockfile, arguments.metadata, arguments.npm)
    if arguments.write:
        arguments.notices.write_text(generated)
    elif arguments.notices.read_text() != generated:
        raise ValueError(f"{arguments.notices} is stale")
    cargo_count = len(tomllib.loads(arguments.lockfile.read_text())["package"])
    npm_count = json.loads(arguments.npm.read_text())["actual"]
    print(f"notice population: Cargo expected >= {cargo_count}, actual {cargo_count}; npm expected >= {npm_count}, actual {npm_count}")


if __name__ == "__main__":
    main()
