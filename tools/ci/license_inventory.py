import argparse
import json
from pathlib import Path
import tomllib


def inventory(lockfile: Path, metadata_file: Path) -> str:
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
    lines = ["GitVane third-party dependency notices", "", "Generated from Cargo.lock.",
             "Each entry lists the package's declared license. Upstream package distributions",
             "contain the corresponding license texts and copyright notices.", "",
             f"Cargo packages: {len(cargo)}", "", "Cargo:"]
    lines.extend(f"{package} | {license_value}" for package, license_value in sorted(cargo.items()))
    lines.extend(["", "libgit2, bundled by libgit2-sys, is GPL-2.0 with a linking exception.",
                  "Its full terms and bundled third-party notices are in LIBGIT2_COPYING.",
                  ""])
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("lockfile", type=Path)
    parser.add_argument("metadata", type=Path)
    parser.add_argument("notices", type=Path)
    parser.add_argument("--write", action="store_true", help="write validated dependency notices")
    arguments = parser.parse_args()
    generated = inventory(arguments.lockfile, arguments.metadata)
    if arguments.write:
        arguments.notices.write_text(generated)
    elif arguments.notices.read_text() != generated:
        raise ValueError(f"{arguments.notices} is stale")
    cargo_count = len(tomllib.loads(arguments.lockfile.read_text())["package"])
    print(f"notice population: Cargo expected >= {cargo_count}, actual {cargo_count}")


if __name__ == "__main__":
    main()
