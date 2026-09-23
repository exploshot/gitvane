import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createServer } from 'node:net';
import { findPortHolder, parseLsofPortOutput } from '../port-guard.mjs';

const capturedLsofOutput = [
  'p701',
  'ccrapportd',
  'f10',
  'n*:5173',
  'f11',
  'n[::]:5173',
  'p4124',
  'cnode',
  'f12',
  'n*:5173',
].join('\n');
const lsofAvailable = spawnSync('lsof', ['-v'], { encoding: 'utf8' }).status === 0;
const canRunDarwinLookup = process.platform === 'darwin' && lsofAvailable;
const loopbackHost = '127.0.0.1';

test('parses captured lsof process, command, and listener fields', () => {
  const processes = parseLsofPortOutput(capturedLsofOutput);
  assert.ok(processes.length > 0, 'captured output must populate process records');
  assert.equal(processes.length, 2);
  assert.ok(processes[0].sockets.length > 0, 'first process must populate socket records');
  assert.equal(processes[0].sockets.length, 2);
  assert.ok(processes[1].sockets.length > 0, 'second process must populate socket records');
  assert.deepEqual(processes, [
    { pid: 701, commandName: 'rapportd', sockets: [
      { fd: '10', name: '*:5173' },
      { fd: '11', name: '[::]:5173' },
    ] },
    { pid: 4124, commandName: 'node', sockets: [{ fd: '12', name: '*:5173' }] },
  ]);
});

test('rejects incomplete captured lsof process records', () => {
  assert.throws(() => parseLsofPortOutput('p4123\ncnode\nf10'), /incomplete process data/);
  assert.throws(() => parseLsofPortOutput(''), /no process records/);
});

test('an n record before the next process socket cannot alter the prior record', () => {
  const output = [
    'p701', 'crapportd', 'f10', 'n*:5173',
    'p4124', 'cnode', 'nmalformed-cross-record-value', 'f12', 'n*:5173',
  ].join('\n');
  const processes = parseLsofPortOutput(output);
  assert.ok(processes.length > 0, 'fixture must populate process records');
  assert.equal(processes.length, 2);
  assert.deepEqual(processes[0].sockets, [{ fd: '10', name: '*:5173' }]);
  assert.deepEqual(processes[1].sockets, [{ fd: '12', name: '*:5173' }]);
});

test('identifies the process holding an ephemeral port with lsof', {
  skip: !canRunDarwinLookup,
}, async () => {
  const server = createServer();
  await new Promise((resolveListen, rejectListen) => {
    server.once('error', rejectListen);
    server.listen({ port: 0, host: loopbackHost }, resolveListen);
  });
  try {
    const address = server.address();
    assert.ok(address && typeof address !== 'string', 'fixture must bind an IP port');
    const holder = findPortHolder(address.port);
    assert.equal(holder.pid, process.pid);
    assert.ok(holder.command.length > 0, 'live lookup must populate the command');
    assert.ok(holder.cwd.length > 0, 'live lookup must populate the cwd');
  } finally {
    await new Promise((resolveClose, rejectClose) => {
      server.close(error => error ? rejectClose(error) : resolveClose());
    });
  }
});
