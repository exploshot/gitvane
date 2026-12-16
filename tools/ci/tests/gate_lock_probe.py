import subprocess
import sys

GATE_LOCK_SNIPPET = 'import sys; sys.path.insert(0, sys.argv[1]); import gate; print(gate.gate_lock(*sys.argv[2:]))'


def gate_lock_run(gate, cwd, engine, docker_host='', slot=''):
    return subprocess.run([sys.executable, '-c', GATE_LOCK_SNIPPET, str(gate.parent), engine,
                           docker_host, slot], cwd=cwd, capture_output=True, text=True)
