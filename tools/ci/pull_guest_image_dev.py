import json
import os
import sys
import tempfile
import urllib.error
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.ci import guest_image_pins, install_guest_image
from tools.ci.guest_image_registry import dev_registry


DIST = Path(__file__).resolve().parents[2] / 'dist' / 'guest-images'


def pull(pins_path, root=DIST):
    source = Path(pins_path).read_text()
    expected = {f'{arch}/{artifact}' for arch in guest_image_pins.ARCHITECTURES
                for artifact in guest_image_pins.ARTIFACTS}
    actual = {line.partition('=')[0] for line in source.splitlines()}
    if len(source.splitlines()) != len(expected) or actual != expected:
        raise ValueError('incomplete guest image digest pins')
    origin, reference_repository = dev_registry()
    repository = reference_repository.partition('/')[2]
    source = source.replace('=sha256:', f'={reference_repository}@sha256:')
    root.mkdir(parents=True, exist_ok=True)
    for architecture in guest_image_pins.ARCHITECTURES:
        pins = install_guest_image.read_pins(source, architecture, 'dev')
        if set(pins) != set(guest_image_pins.ARTIFACTS):
            raise ValueError('missing guest image artifact')
        destination = root / architecture
        if destination.exists() or destination.is_symlink():
            raise ValueError(f'guest image directory already exists: {destination}')
        with tempfile.TemporaryDirectory(prefix='.guest-image-', dir=root) as temporary:
            temporary_root = Path(temporary)
            staged = temporary_root / architecture
            staged.mkdir()
            base_manifest = None
            for artifact in guest_image_pins.ARTIFACTS:
                reference, manifest_digest, manifest_bytes = pins[artifact]
                image = staged / 'base' if artifact == 'base' else staged / 'layers' / artifact
                image.mkdir(parents=True)
                oci_path = temporary_root / f'{artifact}-oci-manifest.json'
                document = install_guest_image.dev_fetch(origin, repository, reference,
                                                         artifact, image, oci_path)
                manifest = install_guest_image.validate_single(
                    artifact, image, document, manifest_digest, manifest_bytes,
                    architecture, base_manifest)
                if artifact == 'base':
                    base_manifest = manifest
            staged.rename(destination)


def main():
    try:
        pull(os.environ['GUEST_IMAGE_PINS_FILE'])
    except (KeyError, OSError, ValueError, TypeError, json.JSONDecodeError,
            urllib.error.URLError) as error:
        raise SystemExit(f'guest image dev pull failed: {error}') from error


if __name__ == '__main__':
    main()
