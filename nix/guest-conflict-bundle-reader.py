import base64
import json
import math
import os
import re
import stat
import sys


MAX_FRAME_BYTES = 16384
MAX_CHUNK_BYTES = 4096
MAX_BUNDLE_BYTES = 65 * 1024 * 1024 * 1024
BUNDLE_PATH = re.compile(r'/worktree/\.gitvane-conflict-bundle-[0-9a-fA-F]{64}\.json')
PROTOCOL_VERSION = '2024-11-05'
TOOL_NAME = 'read_chunk'
INVALID_REQUEST = -32600
INVALID_PARAMS = -32602
METHOD_NOT_FOUND = -32601
INTERNAL_ERROR = -32603


def exact_keys(value, required, optional=()):
    if type(value) is not dict or not set(required) <= value.keys() or value.keys() - set(required) - set(optional):
        raise ValueError('invalid keys')


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate key')
        result[key] = value
    return result


def method_params(params):
    if type(params) is not dict:
        raise ValueError('invalid params')
    if '_meta' in params:
        metadata = params['_meta']
        if type(metadata) is not dict:
            raise ValueError('invalid metadata')
        if 'progressToken' in metadata:
            token = metadata['progressToken']
            if type(token) not in (str, int, float) or (type(token) is float and not math.isfinite(token)):
                raise ValueError('invalid progress token')
    return {key: value for key, value in params.items() if key != '_meta'}


def open_bundle(path, size):
    if not BUNDLE_PATH.fullmatch(path) or type(size) is not int or not 0 <= size <= MAX_BUNDLE_BYTES:
        raise ValueError('invalid descriptor')
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size != size:
            raise ValueError('bundle metadata mismatch')
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def read_chunk(descriptor, size, arguments):
    exact_keys(arguments, ('offset', 'count'))
    offset, count = arguments['offset'], arguments['count']
    if type(offset) is not int or type(count) is not int or not 0 <= offset <= size or not 1 <= count <= MAX_CHUNK_BYTES:
        raise ValueError('invalid chunk range')
    remaining = min(count, size - offset)
    data = bytearray()
    while len(data) < remaining:
        try:
            piece = os.pread(descriptor, remaining - len(data), offset + len(data))
        except InterruptedError:
            continue
        if not piece:
            raise OSError('premature bundle EOF')
        data.extend(piece)
    return {'contentBase64': base64.b64encode(data).decode('ascii'),
            'bytes': len(data), 'nextOffset': offset + len(data),
            'eof': offset + len(data) == size}


def dispatch(descriptor, size, request):
    method = request['method']
    params = method_params(request.get('params', {}))
    if method == 'initialize':
        exact_keys(params, ('protocolVersion', 'capabilities', 'clientInfo'))
        exact_keys(params['clientInfo'], ('name', 'version'), ('title',))
        if type(params['protocolVersion']) is not str or type(params['capabilities']) is not dict or any(type(value) is not str for value in params['clientInfo'].values()):
            raise ValueError('invalid initialize')
        return {'protocolVersion': PROTOCOL_VERSION, 'capabilities': {'tools': {}},
                'serverInfo': {'name': 'gitvane_conflict_bundle', 'version': '1'}}
    if method in ('ping', 'tools/list'):
        exact_keys(params, ())
        if method == 'ping':
            return {}
        return {'tools': [{'name': TOOL_NAME,
                          'description': 'Read bounded bytes of the fixed untrusted conflict bundle as base64.',
                          'inputSchema': {'type': 'object', 'properties': {
                              'offset': {'type': 'integer', 'minimum': 0, 'maximum': size},
                              'count': {'type': 'integer', 'minimum': 1, 'maximum': MAX_CHUNK_BYTES}},
                              'required': ['offset', 'count'], 'additionalProperties': False}}]}
    if method == 'tools/call':
        exact_keys(params, ('name', 'arguments'))
        if params['name'] != TOOL_NAME:
            raise ValueError('unknown tool')
        chunk = read_chunk(descriptor, size, params['arguments'])
        return {'content': [{'type': 'text', 'text': json.dumps(chunk, separators=(',', ':'))}]}
    raise LookupError('unknown method')


def serve(descriptor, size, source, destination):
    while True:
        frame = source.readline(MAX_FRAME_BYTES + 1)
        if not frame:
            return
        if len(frame) > MAX_FRAME_BYTES or not frame.endswith(b'\n'):
            raise ValueError('invalid frame length')
        request_id = None
        code = INVALID_REQUEST
        try:
            request = json.loads(frame, object_pairs_hook=unique_object)
            exact_keys(request, ('jsonrpc', 'method'), ('id', 'params'))
            if request['jsonrpc'] != '2.0' or type(request['method']) is not str:
                raise ValueError('invalid request')
            if 'id' not in request:
                if request['method'] == 'notifications/initialized':
                    exact_keys(method_params(request.get('params', {})), ())
                    continue
                raise ValueError('invalid notification')
            if type(request['id']) not in (str, int):
                raise ValueError('invalid request id')
            request_id = request['id']
            code = INVALID_PARAMS
            result = dispatch(descriptor, size, request)
            response = {'jsonrpc': '2.0', 'id': request_id, 'result': result}
        except (ValueError, UnicodeError, RecursionError):
            response = {'jsonrpc': '2.0', 'id': request_id, 'error': {'code': code, 'message': 'Invalid request or parameters'}}
        except LookupError:
            response = {'jsonrpc': '2.0', 'id': request_id, 'error': {'code': METHOD_NOT_FOUND, 'message': 'Unknown method'}}
        except OSError:
            response = {'jsonrpc': '2.0', 'id': request_id, 'error': {'code': INTERNAL_ERROR, 'message': 'Bundle read failed'}}
        destination.write(json.dumps(response, separators=(',', ':')).encode('utf-8') + b'\n')
        destination.flush()


def main():
    if len(sys.argv) != 3 or not re.fullmatch(r'0|[1-9][0-9]{0,11}', sys.argv[2]):
        raise ValueError('invalid descriptor arguments')
    size = int(sys.argv[2])
    descriptor = open_bundle(sys.argv[1], size)
    try:
        serve(descriptor, size, sys.stdin.buffer, sys.stdout.buffer)
    finally:
        os.close(descriptor)


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError):
        sys.exit('conflict bundle reader failed')
