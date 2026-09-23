import { dag } from '@dagger.io/dagger'
import { verifyLanes } from './verify-lanes.js'

const PROBE_IMAGE = 'node:22-bookworm'
const PROBE_CACHE = 'ngg-ci-failure-session-probe'
const PROBE_PATH = '/probe'
const PROBE_DEADLINE_MS = 90_000
const PROBE_CONCURRENT_LANES = 2
const FAILED_LANE = 'probe-failed'
const STALLED_LANE = 'probe-stalled'
const RUN_ID = /^[a-f0-9]{32}$/

function container(runId: string) {
  if (!RUN_ID.test(runId)) throw new Error('Probe id must be 32 lowercase hexadecimal characters')
  return dag.container().from(PROBE_IMAGE)
    .withMountedCache(PROBE_PATH, dag.cacheVolume(PROBE_CACHE))
    .withEnvVariable('PROBE_ID', runId)
}

export function failureSessionProbe(runId: string): Promise<string> {
  const base = container(runId)
  return verifyLanes([
    { name: FAILED_LANE, run: () => base.withExec(['sh', '-eu', '-c', `
      count=0
      while [ ! -f "/probe/$PROBE_ID.started" ]; do
        count=$((count + 1))
        if [ "$count" -ge 60 ]; then echo 'PROBE_STALLED_LANE_DID_NOT_START' >&2; exit 74; fi
        sleep 1
      done
      printf 'intentional\n' > "/probe/$PROBE_ID.failed"
      echo 'PROBE_INTENTIONAL_FAILURE' >&2
      exit 73
    `]).stdout() },
    { name: STALLED_LANE, run: () => base.withExec(['sh', '-eu', '-c', `
      count=0
      while [ "$count" -lt 600 ]; do
        count=$((count + 1))
        printf '%s\n' "$count" > "/probe/$PROBE_ID.next"
        mv "/probe/$PROBE_ID.next" "/probe/$PROBE_ID.heartbeat"
        if [ "$count" -eq 3 ]; then printf 'started\n' > "/probe/$PROBE_ID.started"; fi
        sleep 1
      done
      printf 'expired\n' > "/probe/$PROBE_ID.expired"
      exit 75
    `]).stdout() },
  ], { timeoutMs: PROBE_DEADLINE_MS, maxConcurrent: PROBE_CONCURRENT_LANES })
}

export function inspectFailureSessionProbe(runId: string): Promise<string> {
  return container(runId).withExec(['node', '--input-type=module', '-e', `
    import fs from 'node:fs/promises';
    import assert from 'node:assert/strict';
    const prefix = '/probe/' + process.env.PROBE_ID;
    assert.equal(await fs.readFile(prefix + '.failed', 'utf8'), 'intentional\\n');
    assert.equal(await fs.readFile(prefix + '.started', 'utf8'), 'started\\n');
    const read = async () => {
      const count = Number(await fs.readFile(prefix + '.heartbeat', 'utf8'));
      assert.ok(Number.isSafeInteger(count) && count >= 3 && count < 600);
      return count;
    };
    let previous = await read();
    const observed = [previous];
    let stable = 0;
    for (let second = 0; second < 15 && stable < 5; second++) {
      await new Promise(resolve => setTimeout(resolve, 1000));
      const current = await read();
      observed.push(current);
      stable = current === previous ? stable + 1 : 0;
      previous = current;
    }
    assert.equal(stable, 5, 'remote producer heartbeat continued after failed session exited');
    await assert.rejects(fs.access(prefix + '.expired'), { code: 'ENOENT' });
    console.log('PROBE_REMOTE_PRODUCER_QUIESCENT ' + JSON.stringify({ observed, stableSeconds: stable }));
    for (const suffix of ['.heartbeat', '.started', '.failed', '.next']) {
      await fs.rm(prefix + suffix, { force: true });
    }
  `]).stdout()
}
