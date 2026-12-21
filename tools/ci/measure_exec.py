import json
import os
import resource
import subprocess
import sys

from resource_observation import cgroups

RSS_BYTES_PER_KIB = 1024
MEMORY_RECORD_PREFIX = 'ci_lane_memory '
LANE_VARIABLE = 'NGG_CI_LANE'


def measure(command):
    if not command:
        raise ValueError('memory measurement requires a command')
    lane = os.environ[LANE_VARIABLE]
    try:
        return subprocess.call(command)
    finally:
        groups = cgroups()
        peaks = [level['memory_peak'] for level in groups.get('levels', [])
                 if level['ancestor_depth'] == 0 and level['version'] == 2]
        peak = peaks[0] if len(peaks) == 1 else {'status': 'unavailable'}
        print(MEMORY_RECORD_PREFIX + json.dumps({
            'lane': lane,
            'max_child_rss_bytes': resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * RSS_BYTES_PER_KIB,
            'exec_cgroup_memory_peak': peak,
        }, sort_keys=True), file=sys.stderr, flush=True)


if __name__ == '__main__':
    status = measure(sys.argv[1:])
    sys.exit(status if status >= 0 else 128 - status)
