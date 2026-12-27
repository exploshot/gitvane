ARTIFACT_TYPE = 'application/vnd.gitvane.agent-guest.v2'
OCI_MANIFEST_TYPE = 'application/vnd.oci.image.manifest.v1+json'
OCI_EMPTY_TYPE = 'application/vnd.oci.empty.v1+json'
BASE_TYPES = {
    'kernel': 'application/vnd.gitvane.agent-guest.kernel.v1',
    'rootfs.squashfs': 'application/vnd.gitvane.agent-guest.squashfs.v1',
    'manifest.json': 'application/vnd.gitvane.agent-guest.manifest.v1+json',
    'size-report.json': 'application/vnd.gitvane.agent-guest.size-report.v1+json',
}
LAYER_TYPES = {
    'layer.squashfs': 'application/vnd.gitvane.agent-guest.layer-squashfs.v1',
    'manifest.json': BASE_TYPES['manifest.json'],
    'size-report.json': BASE_TYPES['size-report.json'],
}
LICENCE_FILE = 'licenses.tar.gz'
LICENCE_TYPE = 'application/vnd.gitvane.agent-guest.licenses.v1.tar+gzip'
SOURCES_ARTIFACT_TYPE = 'application/vnd.gitvane.agent-guest.sources.v1'
SOURCES_TYPE = 'application/vnd.gitvane.agent-guest.sources.v1.tar'
SHELL_TYPES = {
    'GUEST_ARTIFACT_TYPE': ARTIFACT_TYPE,
    'GUEST_KERNEL_MEDIA_TYPE': BASE_TYPES['kernel'],
    'GUEST_ROOTFS_MEDIA_TYPE': BASE_TYPES['rootfs.squashfs'],
    'GUEST_LAYER_MEDIA_TYPE': LAYER_TYPES['layer.squashfs'],
    'GUEST_MANIFEST_MEDIA_TYPE': BASE_TYPES['manifest.json'],
    'GUEST_REPORT_MEDIA_TYPE': BASE_TYPES['size-report.json'],
    'GUEST_LICENCE_MEDIA_TYPE': LICENCE_TYPE,
    'GUEST_SOURCES_ARTIFACT_TYPE': SOURCES_ARTIFACT_TYPE,
    'GUEST_SOURCES_MEDIA_TYPE': SOURCES_TYPE,
}


def expected_types(artifact, document):
    types = BASE_TYPES if artifact == 'base' else LAYER_TYPES
    layers = document.get('layers')
    if isinstance(layers, list) and any(
            isinstance(layer, dict) and layer.get('mediaType') == LICENCE_TYPE for layer in layers):
        return {**types, LICENCE_FILE: LICENCE_TYPE}
    return types


if __name__ == '__main__':
    for name, value in SHELL_TYPES.items():
        print(f"export {name}='{value}'")
