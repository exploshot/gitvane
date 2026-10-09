import argparse
import hashlib
import json
from pathlib import Path
import sys


STAMP_NAME = "bindings-source.json"
BINDINGS_PATH = Path("src/types/generated/bindings.ts")
SOURCE_ROOTS = (Path("src-tauri/src"), Path("crates/shared-types/src"), Path("crates"))
STAMP_VERSION = 1
DIGEST_LENGTH_BYTES = 8
RECOVERY = "IPC bindings are missing or out of date. Run make generate-types, then restart the dev app."


def contract_sources(root: Path) -> list[Path]:
    tauri = root / SOURCE_ROOTS[0]
    shared = root / SOURCE_ROOTS[1]
    crates = root / SOURCE_ROOTS[2]
    if not (tauri / "lib.rs").is_file() or not shared.is_dir() or not crates.is_dir():
        raise ValueError("IPC contract source tree is unavailable")
    paths = set(shared.rglob("*.rs"))
    if not paths:
        raise ValueError("IPC DTO source set is empty")
    paths.update(path for path in tauri.rglob("*.rs") if b"specta" in path.read_bytes())
    for path in crates.glob("*/src/**/*.rs"):
        if b"specta" in path.read_bytes():
            paths.add(path)
    if tauri / "lib.rs" not in paths:
        raise ValueError("IPC command source is unavailable")
    return sorted(paths)


def source_digest(root: Path) -> str:
    digest = hashlib.sha256()
    for path in contract_sources(root):
        data = path.read_bytes()
        relative = path.relative_to(root).as_posix().encode()
        digest.update(len(relative).to_bytes(DIGEST_LENGTH_BYTES, "big"))
        digest.update(relative)
        digest.update(len(data).to_bytes(DIGEST_LENGTH_BYTES, "big"))
        digest.update(data)
    return digest.hexdigest()


def bindings_digest(root: Path) -> str:
    return hashlib.sha256((root / BINDINGS_PATH).read_bytes()).hexdigest()


def stamp(root: Path) -> None:
    values = {
        "version": STAMP_VERSION,
        "source": source_digest(root),
        "bindings": bindings_digest(root),
    }
    (root / BINDINGS_PATH.parent / STAMP_NAME).write_text(json.dumps(values, sort_keys=True) + "\n")


def check(root: Path) -> bool:
    recorded = json.loads((root / BINDINGS_PATH.parent / STAMP_NAME).read_text())
    return (
        isinstance(recorded, dict)
        and (root / BINDINGS_PATH).is_file()
        and recorded.get("version") == STAMP_VERSION
        and recorded.get("source") == source_digest(root)
        and recorded.get("bindings") == bindings_digest(root)
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=("stamp", "check"))
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    arguments = parser.parse_args()
    try:
        if arguments.action == "stamp":
            stamp(arguments.root)
        elif not check(arguments.root):
            raise ValueError("IPC contract digest mismatch")
    except (OSError, ValueError) as error:
        print(f"{RECOVERY} ({error})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
