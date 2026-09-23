import argparse
import datetime
import json
import os
from pathlib import Path, PurePosixPath
import re

READ_LIMIT = 65536
ANCESTOR_LIMIT = 64
CPU_LIMIT = 4096


def read_text(path):
    try:
        with path.open('rb') as source:
            data = source.read(READ_LIMIT + 1)
        if len(data) > READ_LIMIT:
            return {'status': 'truncated'}
        return {'status': 'observed', 'text': data.decode('ascii')}
    except FileNotFoundError:
        return {'status': 'absent'}
    except PermissionError:
        return {'status': 'permission_denied'}
    except (OSError, UnicodeError):
        return {'status': 'unavailable'}


def cpus(text):
    values = set()
    if not text.strip():
        return []
    for item in text.strip().split(','):
        if not re.fullmatch(r'[0-9]+(?:-[0-9]+)?', item):
            raise ValueError('invalid CPU list')
        bounds = [int(value) for value in item.split('-')]
        first, last = bounds[0], bounds[-1]
        if last < first or last >= CPU_LIMIT:
            raise ValueError('CPU list exceeds observation bound')
        values.update(range(first, last + 1))
    return sorted(values)


def numeric(text):
    value = text.strip()
    if value in ('max', '-1'):
        return None
    if not re.fullmatch(r'[0-9]{1,20}', value):
        raise ValueError('invalid numeric control')
    return int(value)


def control(path, parser=numeric, reader=read_text):
    result = reader(path)
    if result['status'] != 'observed':
        return {'status': result['status']}
    try:
        return {'status': 'observed', 'value': parser(result['text'])}
    except ValueError:
        return {'status': 'invalid'}


def quota(text):
    fields = text.split()
    if len(fields) != 2:
        raise ValueError('invalid quota')
    amount, period = numeric(fields[0]), numeric(fields[1])
    if period is None or period == 0:
        raise ValueError('invalid period')
    return {'quota_us': amount, 'period_us': period}


def kernel_path(text):
    text = re.sub(r'\\([0-7]{3})', lambda match: chr(int(match[1], 8)), text)
    path = PurePosixPath(text)
    if not path.is_absolute() or '..' in path.parts:
        raise ValueError('invalid kernel path')
    return path


def hierarchies(membership, mountinfo):
    memberships = []
    for line in membership.splitlines():
        identifier, controllers, path = line.split(':', 2)
        memberships.append((identifier == '0' and not controllers,
                            set(controllers.split(',')), kernel_path(path)))
    mounts = []
    for line in mountinfo.splitlines():
        left, right = line.split(' - ', 1)
        fields, filesystem = left.split(), right.split()
        if filesystem[0] not in ('cgroup', 'cgroup2'):
            continue
        mounts.append((filesystem[0] == 'cgroup2', set(filesystem[2].split(',')),
                       kernel_path(fields[3]), kernel_path(fields[4])))
    selected = []
    for version2, controllers, member in memberships:
        candidates = [mount for mount in mounts if mount[0] == version2
                      and (version2 or controllers & mount[1])
                      and member.is_relative_to(mount[2])]
        if not candidates:
            continue
        mount = max(candidates, key=lambda value: len(value[2].parts))
        selected.append((2 if version2 else 1, controllers,
                         Path(str(mount[3] / member.relative_to(mount[2]))),
                         Path(str(mount[3]))))
    return selected


def cgroups(proc=Path('/proc/self'), reader=read_text):
    inputs = [reader(proc / name) for name in ('cgroup', 'mountinfo')]
    if any(item['status'] != 'observed' for item in inputs):
        return {'status': 'unavailable', 'inputs': [item['status'] for item in inputs]}
    try:
        groups = hierarchies(inputs[0]['text'], inputs[1]['text'])
    except (ValueError, IndexError):
        return {'status': 'invalid'}
    levels, versions = [], set()
    truncated = False
    for version, controllers, leaf, root in groups:
        versions.add(version)
        current = leaf
        for depth in range(ANCESTOR_LIMIT):
            if len(levels) >= ANCESTOR_LIMIT:
                truncated = True
                break
            entry = {'version': version, 'ancestor_depth': depth}
            if version == 2:
                entry['cpu'] = control(current / 'cpu.max', quota, reader)
                entry['cpuset'] = control(current / 'cpuset.cpus.effective', cpus, reader)
                for name in ('max', 'current', 'peak'):
                    entry[f'memory_{name}'] = control(current / f'memory.{name}', reader=reader)
            else:
                if 'cpu' in controllers:
                    amount = control(current / 'cpu.cfs_quota_us', reader=reader)
                    period = control(current / 'cpu.cfs_period_us', reader=reader)
                    entry['cpu_v1_quota'] = amount
                    entry['cpu_v1_period'] = period
                    if amount['status'] == period['status'] == 'observed' and period['value']:
                        entry['cpu'] = {'status': 'observed', 'value': {
                            'quota_us': amount['value'], 'period_us': period['value']}}
                if 'cpuset' in controllers:
                    entry['cpuset'] = control(current / 'cpuset.cpus', cpus, reader)
                if 'memory' in controllers:
                    entry['memory_max'] = control(current / 'memory.limit_in_bytes', reader=reader)
                    entry['memory_current'] = control(current / 'memory.usage_in_bytes', reader=reader)
            levels.append(entry)
            if current == root:
                break
            current = current.parent
        else:
            truncated = True
    quotas, memory = [], []
    for entry in levels:
        cpu, limit = entry.get('cpu', {}), entry.get('memory_max', {})
        if cpu.get('status') == 'observed' and cpu['value']['quota_us'] is not None:
            quotas.append(cpu['value']['quota_us'] / cpu['value']['period_us'])
        if limit.get('status') == 'observed' and limit['value'] is not None:
            memory.append(limit['value'])
    return {'status': 'truncated' if truncated else 'observed' if groups else 'unavailable',
            'versions': sorted(versions), 'levels': levels,
            'cpu_limit_status': 'finite_observed' if quotas else 'no_finite_visible_limit',
            'memory_limit_status': 'finite_observed' if memory else 'no_finite_visible_limit',
            'tightest_visible_cpu_quota_cores': min(quotas) if quotas else None,
            'tightest_visible_memory_limit_bytes': min(memory) if memory else None}


def observation(jobs, lanes):
    info = read_text(Path('/proc/cpuinfo'))
    processors = {'status': info['status']}
    if info['status'] == 'observed':
        processors['count'] = len(re.findall(r'^processor\s*:', info['text'], re.MULTILINE))
    try:
        affinity = sorted(os.sched_getaffinity(0))
        allowed = {'status': 'observed', 'count': len(affinity), 'cpu_ids': affinity[:CPU_LIMIT]}
        if len(affinity) > CPU_LIMIT:
            allowed['status'] = 'truncated'
    except (AttributeError, OSError):
        allowed = {'status': 'unavailable'}

    def memory_total(text):
        match = re.search(r'^MemTotal:\s*([0-9]+) kB$', text, re.MULTILINE)
        if match is None:
            raise ValueError('missing memory total')
        return int(match[1]) * 1024

    return {'observed_at_utc': datetime.datetime.now(datetime.timezone.utc).isoformat(),
            'ancestor_visibility': 'namespace_limited',
            'configured_cargo_jobs': jobs, 'configured_lane_concurrency': lanes,
            'visible_logical_cpus': os.cpu_count(), 'proc_processor_records': processors,
            'affinity': allowed,
            'visible_memory_total_bytes': control(Path('/proc/meminfo'), memory_total),
            'cgroup': cgroups()}


def capacity():
    snapshot = observation(None, None)
    group = snapshot['cgroup']
    if group['status'] != 'observed':
        raise ValueError('engine cgroup probe unavailable')
    if any(control_value.get('status') in ('invalid', 'truncated', 'unavailable', 'permission_denied')
           for level in group['levels'] for control_value in level.values()
           if isinstance(control_value, dict)):
        raise ValueError('engine cgroup control unavailable')
    cpu_candidates = [snapshot['visible_logical_cpus']]
    affinity = snapshot['affinity']
    if affinity['status'] == 'observed':
        cpu_candidates.append(affinity['count'])
    quota_cores = group.get('tightest_visible_cpu_quota_cores')
    if quota_cores is not None:
        cpu_candidates.append(max(1, int(quota_cores)))
    for level in group.get('levels', []):
        cpuset = level.get('cpuset', {})
        if cpuset.get('status') == 'observed':
            cpu_candidates.append(len(cpuset['value']))
    memory = snapshot['visible_memory_total_bytes']
    if memory['status'] != 'observed' or memory['value'] <= 0:
        raise ValueError('engine memory total unavailable')
    memory_bytes = memory['value']
    memory_limit = group.get('tightest_visible_memory_limit_bytes')
    if memory_limit is not None:
        memory_bytes = min(memory_bytes, memory_limit)
    if not cpu_candidates or any(value is None or value <= 0 for value in cpu_candidates):
        raise ValueError('engine CPU count unavailable')
    if memory_bytes <= 0:
        raise ValueError('engine memory limit invalid')
    return {'cpu_count': min(cpu_candidates), 'memory_bytes': memory_bytes}


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--capacity', action='store_true')
    parser.add_argument('--cargo-jobs', type=int)
    parser.add_argument('--lane-concurrency', type=int)
    arguments = parser.parse_args()
    if arguments.capacity:
        print(json.dumps(capacity(), separators=(',', ':'), sort_keys=True))
    else:
        if arguments.cargo_jobs is None or arguments.lane_concurrency is None:
            parser.error('--cargo-jobs and --lane-concurrency are required')
        print('ci_resources ' + json.dumps(observation(arguments.cargo_jobs, arguments.lane_concurrency),
                                         separators=(',', ':'), sort_keys=True))
