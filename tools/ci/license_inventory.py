import argparse
import json
from pathlib import Path
import re
import sys
import tomllib

CHECK_MODE = "--check-notices"
ENTRY_PATTERN = re.compile(r"^(\S+@\S+) \|", re.MULTILINE)
COUNT_PATTERN = re.compile(r"^Cargo packages: (\d+)$", re.MULTILINE)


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
                  "Its full terms and bundled third-party notices are in LIBGIT2_COPYING",
                  "(vendor/libgit2-sys/libgit2/COPYING in the source tree).",
                  "",
                  "Lucide icons, bundled by gpui-kit-assets, are ISC licensed, those derived from",
                  "Feather MIT licensed. Both texts are in LICENSE-LUCIDE",
                  "(vendor/gpui-kit-assets/LICENSE-LUCIDE in the source tree).",
                  "",
                  "The Linux .deb and app archive contain cloud-hypervisor and virtiofsd",
                  "(Apache-2.0 and BSD-3-Clause), statically linked and built from the",
                  "nixpkgs revision in flake.lock. Their license texts are in",
                  "share/doc/gitvane/sidecar-licenses. virtiofsd links libseccomp",
                  "(LGPL-2.1) and libcap-ng (LGPL-2.1-or-later), whose sources that",
                  "revision names.",
                  ""])
    return "\n".join(lines)


def check_notices(lockfile: Path, notices: Path) -> int:
    locked = tomllib.loads(lockfile.read_text()).get("package", [])
    expected = {f"{item['name']}@{item['version']}" for item in locked}
    if not expected:
        raise ValueError("Cargo lock package population is empty")
    text = notices.read_text()
    listed = ENTRY_PATTERN.findall(text)
    counts = COUNT_PATTERN.findall(text)
    actual = set(listed)
    problems = []
    if expected - actual:
        problems.append(f"missing from notices: {sorted(expected - actual)}")
    if actual - expected:
        problems.append(f"extra in notices: {sorted(actual - expected)}")
    if len(listed) != len(actual):
        problems.append("duplicate notice entries")
    if counts != [str(len(expected))]:
        problems.append(f"Cargo packages count {counts}, expected {len(expected)}")
    if problems:
        raise ValueError(f"{notices} is stale: " + "; ".join(problems))
    return len(expected)


def main() -> None:
    if sys.argv[1:2] == [CHECK_MODE]:
        lockfile, notices = (Path(argument) for argument in sys.argv[2:4])
        print(f"notices current: {check_notices(lockfile, notices)} Cargo packages")
        return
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
