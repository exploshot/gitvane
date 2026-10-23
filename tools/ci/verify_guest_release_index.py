import json
import sys
from pathlib import Path

from guest_image_pins import ARCHITECTURES, ARTIFACTS, convert


OCI_MANIFEST_MEDIA_TYPE = 'application/vnd.oci.image.manifest.v1+json'


def verify(pins_source, index_source, architectures=ARCHITECTURES):
    pins = convert(pins_source, architectures)
    expected = {line.split('=', 1)[1].split(' ', 1)[0].rsplit('@', 1)[1]
                for line in pins.splitlines()}
    population = len(architectures) * len(ARTIFACTS)
    if len(expected) != population:
        raise ValueError(f'release pin digest population: expected {population}, actual {len(expected)}')
    index = json.loads(index_source)
    if not isinstance(index, dict) or index.get('schemaVersion') != 2:
        raise ValueError('invalid release index')
    manifests = index.get('manifests')
    if not isinstance(manifests, list) or len(manifests) != population:
        actual = len(manifests) if isinstance(manifests, list) else 0
        raise ValueError(f'release index population: expected {population}, actual {actual}')
    if any(not isinstance(entry, dict) or entry.get('mediaType') != OCI_MANIFEST_MEDIA_TYPE
           or type(entry.get('size')) is not int or entry['size'] <= 0
           or not isinstance(entry.get('digest'), str) for entry in manifests):
        raise ValueError('invalid release index descriptor')
    actual = {entry['digest'] for entry in manifests}
    if actual != expected or len(actual) != population:
        raise ValueError('release index does not match signed artifact pins')


if __name__ == '__main__':
    try:
        if len(sys.argv) == 3:
            architectures = ARCHITECTURES
        elif len(sys.argv) == 5 and sys.argv[3] == '--architecture':
            architectures = (sys.argv[4],)
        else:
            raise ValueError('usage: verify_guest_release_index.py PINS INDEX [--architecture ARCH]')
        verify(Path(sys.argv[1]).read_text(), Path(sys.argv[2]).read_text(), architectures)
    except (IndexError, OSError, TypeError, ValueError) as error:
        raise SystemExit(f'guest release index verification failed: {error}') from error
