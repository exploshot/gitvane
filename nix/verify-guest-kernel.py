import gzip
import hashlib
import pathlib
import sys


START = b"IKCFG_ST"
END = b"IKCFG_ED"
REQUIRED = {"CONFIG_IKCONFIG": "y", "CONFIG_NAMESPACES": "y",
            "CONFIG_PCI_MSI": "y", "CONFIG_SMP": "y"}


def options(data, required=False):
    values = {}
    for line in data.decode("utf-8").splitlines():
        if line.startswith("CONFIG_"):
            name, separator, value = line.partition("=")
            if not separator:
                raise ValueError(f"invalid kernel config entry: {name}")
        elif line.startswith("# CONFIG_") and line.endswith(" is not set"):
            name = line[2 : -len(" is not set")]
            value = "n"
        else:
            continue
        if value not in ("y", "m", "n"):
            if required:
                raise ValueError(f"invalid required kernel config entry: {name}")
            continue
        if name in values:
            raise ValueError(f"duplicate kernel config entry: {name}")
        values[name] = value
    if not values:
        raise ValueError("empty kernel config")
    return values


def embedded_config(kernel):
    start = kernel.find(START)
    if start < 0 or kernel.find(START, start + len(START)) >= 0:
        raise ValueError("kernel must contain one embedded config")
    start += len(START)
    end = kernel.find(END, start)
    if end < 0:
        raise ValueError("kernel embedded config has no end marker")
    return gzip.decompress(kernel[start:end])


def verify(kernel_path, config_path, required_path, manifest_path=None):
    kernel = pathlib.Path(kernel_path).read_bytes()
    declared = options(pathlib.Path(config_path).read_bytes())
    required = options(pathlib.Path(required_path).read_bytes(), required=True)
    actual = options(embedded_config(kernel))
    for name, value in REQUIRED.items():
        if required.get(name) != value:
            raise ValueError(f"kernel missing required {name}={value}")
    for name, value in sorted(required.items()):
        if declared.get(name) != value or actual.get(name) != value:
            raise ValueError(f"exported kernel config differs at {name}")
    if manifest_path is not None:
        import json

        manifest = json.loads(pathlib.Path(manifest_path).read_text())
        digest = hashlib.sha256(kernel).hexdigest()
        if manifest.get("kernelSha256") != digest or manifest.get("kernelBytes") != len(kernel):
            raise ValueError("exported kernel differs from guest manifest")


if __name__ == "__main__":
    if len(sys.argv) not in (4, 5):
        raise SystemExit("usage: verify-guest-kernel.py KERNEL CONFIG REQUIRED [MANIFEST]")
    try:
        verify(*sys.argv[1:])
    except (OSError, ValueError, UnicodeError, EOFError) as error:
        raise SystemExit(str(error)) from error
