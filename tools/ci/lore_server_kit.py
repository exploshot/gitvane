import base64
import functools
import http.server
import json
import subprocess
import sys
import time
from pathlib import Path

ISSUER_PORT = 41400
ISSUER = f'http://127.0.0.1:{ISSUER_PORT}'
TRUST_STORE = Path('/usr/local/share/ca-certificates/lore-server-kit.crt')
KEY_ID = 'kit'
HOUR = 3600
LOCAL_NAMES = 'IP:127.0.0.1,DNS:localhost'
OTHER_NAMES = 'DNS:other.example.com'
EVERY_REPOSITORY = 'urc-*'


def openssl(*arguments, **options):
    return subprocess.run(['openssl', *map(str, arguments)], check=True, capture_output=True,
                          **options).stdout


def encoded(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode()


def authority(folder, name):
    openssl('req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', 2, '-subj', f'/CN={name}',
            '-keyout', folder / f'{name}.key', '-out', folder / f'{name}.pem')


def certificate(folder, name, signer, names):
    request, limits = folder / f'{name}.csr', folder / f'{name}.ext'
    limits.write_text(f'subjectAltName={names}\nbasicConstraints=critical,CA:FALSE\n'
                      'extendedKeyUsage=serverAuth\n')
    openssl('req', '-newkey', 'rsa:2048', '-nodes', '-subj', f'/CN={name}',
            '-keyout', folder / f'{name}.key', '-out', request)
    openssl('x509', '-req', '-in', request, '-CA', folder / f'{signer}.pem',
            '-CAkey', folder / f'{signer}.key', '-CAcreateserial', '-days', 2,
            '-extfile', limits, '-out', folder / f'{name}.pem')


def token(folder, name, lifetime, **claims):
    now = int(time.time())
    content = {'iss': ISSUER, 'sub': 'kit', 'aud': ['lore'], 'root_domains': ['127.0.0.1'],
               'iat': now - 2 * HOUR, 'exp': now + lifetime, **claims}
    header = {'alg': 'RS256', 'typ': 'JWT', 'kid': KEY_ID}
    signed = '.'.join(encoded(json.dumps(part).encode()) for part in (header, content))
    signature = openssl('dgst', '-sha256', '-sign', folder / 'token.key', input=signed.encode())
    (folder / f'{name}.jwt').write_text(f'{signed}.{encoded(signature)}')


def answers(folder):
    modulus = openssl('rsa', '-in', folder / 'token.key', '-noout', '-modulus').decode()
    key = {'kty': 'RSA', 'use': 'sig', 'alg': 'RS256', 'kid': KEY_ID, 'e': 'AQAB',
           'n': encoded(bytes.fromhex(modulus.strip().partition('=')[2]))}
    return {
        '/.well-known/openid-configuration': {
            'issuer': ISSUER, 'jwks_uri': f'{ISSUER}/keys', 'token_endpoint': f'{ISSUER}/token'},
        '/keys': {'keys': [key]},
        '/token': {'access_token': (folder / 'exchanged.jwt').read_text(), 'token_type': 'Bearer',
                   'issued_token_type': 'urn:ietf:params:oauth:token-type:access_token',
                   'expires_in': HOUR},
    }


class Issuer(http.server.BaseHTTPRequestHandler):
    def __init__(self, known, *arguments):
        self.known = known
        super().__init__(*arguments)

    def answer(self):
        self.rfile.read(int(self.headers.get('Content-Length', 0)))
        known = self.known.get(self.path)
        body = json.dumps(known).encode()
        self.send_response(404 if known is None else 200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = answer


def main(folder):
    authority(folder, 'authority')
    authority(folder, 'stranger')
    certificate(folder, 'trusted', 'authority', LOCAL_NAMES)
    certificate(folder, 'misnamed', 'authority', OTHER_NAMES)
    certificate(folder, 'unknown', 'stranger', LOCAL_NAMES)
    TRUST_STORE.write_bytes((folder / 'authority.pem').read_bytes())
    subprocess.run(['update-ca-certificates'], check=True)
    openssl('genrsa', '-out', folder / 'token.key', 2048)
    grants = [{'resource_id': EVERY_REPOSITORY, 'permission': ['read', 'write']}]
    token(folder, 'writer', HOUR, roles=['write'])
    token(folder, 'reader', HOUR, roles=[])
    token(folder, 'expired', -HOUR, roles=['write'])
    token(folder, 'exchanged', HOUR, resources=grants)
    issuer = http.server.ThreadingHTTPServer(
        ('127.0.0.1', ISSUER_PORT), functools.partial(Issuer, answers(folder)))
    (folder / 'ready').touch()
    issuer.serve_forever()


if __name__ == '__main__':
    main(Path(sys.argv[1]))
