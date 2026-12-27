import ipaddress
import os
import re
import urllib.request
from pathlib import Path
from urllib.parse import urlsplit


PACKAGE_SOURCE = Path(__file__).resolve().parents[2] / 'crates/shared-types/src/guest_package.rs'
# the publish step names the new package before the app's pins move to it
REPOSITORY_NAME = os.environ.get('GUEST_IMAGE_PACKAGE') or re.search(
    r'"([a-z0-9-]+)"', PACKAGE_SOURCE.read_text()).group(1)
OCI_REPOSITORY = f'ghcr.io/exploshot/{REPOSITORY_NAME}'


class RejectRegistryRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        raise ValueError('registry redirect refused')


REGISTRY_OPENER = urllib.request.build_opener(RejectRegistryRedirect())


def open_registry(request, timeout=None):
    if timeout is None:
        return REGISTRY_OPENER.open(request)
    return REGISTRY_OPENER.open(request, timeout=timeout)


def dev_registry():
    value = os.environ.get('GUEST_IMAGE_DEV_REGISTRY')
    if not value:
        raise ValueError('GUEST_IMAGE_DEV_REGISTRY is required')
    parsed = urlsplit(value)
    if (not parsed.hostname or parsed.username is not None or parsed.password is not None
            or parsed.path not in ('', '/') or parsed.query or parsed.fragment):
        raise ValueError('GUEST_IMAGE_DEV_REGISTRY must be a registry origin')
    try:
        port = parsed.port
    except ValueError as error:
        raise ValueError('invalid GUEST_IMAGE_DEV_REGISTRY port') from error
    try:
        address = ipaddress.ip_address(parsed.hostname)
    except ValueError:
        address = None
    if parsed.scheme != 'https' and not (parsed.scheme == 'http' and address is not None
                                          and address.is_loopback):
        raise ValueError('GUEST_IMAGE_DEV_REGISTRY requires HTTPS')
    if port is not None and not 0 < port <= 65535:
        raise ValueError('invalid GUEST_IMAGE_DEV_REGISTRY port')
    origin = f'{parsed.scheme}://{parsed.netloc}'
    return origin, f'{parsed.netloc}/{REPOSITORY_NAME}'
