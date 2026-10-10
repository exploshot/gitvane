import { mkdtemp, readdir, readFile, realpath, rm, stat, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { spawn } from 'node:child_process'
import assert from 'node:assert/strict'
import { PREVIEW_SESSION_ID, startGuestSession } from './guest-session.mjs'

const fixtureRoot = await realpath(await mkdtemp(join(tmpdir(), 'gitvane-wdio-')))
const fixture = join(fixtureRoot, 'repo')
const remote = join(fixtureRoot, 'remote.git')
const peer = join(fixtureRoot, 'peer')
const FIXTURE_LINE_COUNT = 40
const BACKEND_LOG_DIRECTORY = resolve('logs')
const BACKEND_LOG_TAIL_LINES = 200
const E2E_PROFILE_ENV = 'GITVANE_E2E_PROFILE'
const E2E_PROFILE_ENABLED = '1'
const FIRST_HUNK_LINE = 1
const SECOND_HUNK_LINE = 38
const lines = Array.from({ length: FIXTURE_LINE_COUNT }, (_, index) => `line ${index + 1}`)
const fixtureEnv = {
  ...process.env,
  HOME: fixtureRoot,
  GITVANE_E2E_REPOSITORY_PATH: fixture,
  [E2E_PROFILE_ENV]: E2E_PROFILE_ENABLED,
  GITVANE_E2E_REMOTE_PATH: remote,
  GITVANE_E2E_PEER_PATH: peer,
  GITVANE_E2E_CLONE_PATH: join(fixtureRoot, 'clone'),
  XDG_CONFIG_HOME: join(fixtureRoot, 'config'),
  XDG_DATA_HOME: join(fixtureRoot, 'data'),
  XDG_CACHE_HOME: join(fixtureRoot, 'cache'),
}
let guestSession

function run(command, args, env = fixtureEnv) {
  return new Promise((resolveRun, reject) => {
    const child = spawn(command, args, { env, stdio: 'inherit' })
    child.on('error', reject)
    child.on('exit', (code, signal) => {
      if (code === 0) resolveRun()
      else reject(new Error(`${command} exited with ${code ?? signal}`))
    })
  })
}

async function printBackendLogs() {
  const entries = await readdir(BACKEND_LOG_DIRECTORY, { recursive: true }).catch((error) => {
    process.stderr.write(`backend logs unavailable in ${BACKEND_LOG_DIRECTORY}: ${error.message}\n`)
    return []
  })
  for (const entry of entries) {
    const path = join(BACKEND_LOG_DIRECTORY, entry)
    if (!(await stat(path)).isFile()) continue
    const tail = (await readFile(path, 'utf8')).split('\n').slice(-BACKEND_LOG_TAIL_LINES).join('\n')
    process.stderr.write(`===== backend log ${entry} (last ${BACKEND_LOG_TAIL_LINES} lines) =====\n${tail}\n`)
  }
}

try {
  guestSession = await startGuestSession()
  fixtureEnv.GITVANE_E2E_PREVIEW_SESSION_ID = PREVIEW_SESSION_ID
  fixtureEnv.GITVANE_E2E_PREVIEW_ENDPOINT = guestSession.endpoint
  await run('git', ['init', '--bare', remote])
  await run('git', ['init', '-b', 'main', fixture])
  await run('git', ['-C', fixture, 'config', 'user.name', 'GitVane E2E'])
  await run('git', ['-C', fixture, 'config', 'user.email', 'gitvane-e2e@example.invalid'])
  await writeFile(join(fixture, 'story.txt'), `${lines.join('\n')}\n`)
  await run('git', ['-C', fixture, 'add', 'story.txt'])
  await run('git', ['-C', fixture, 'commit', '-m', 'Initial fixture'])
  await run('git', ['-C', fixture, 'remote', 'add', 'origin', remote])
  await run('git', ['-C', fixture, 'push', '-u', 'origin', 'main'])
  await run('git', ['-C', remote, 'symbolic-ref', 'HEAD', 'refs/heads/main'])
  await run('git', ['clone', remote, peer])
  await run('git', ['-C', peer, 'config', 'user.name', 'GitVane E2E peer'])
  await run('git', ['-C', peer, 'config', 'user.email', 'gitvane-e2e-peer@example.invalid'])
  lines[FIRST_HUNK_LINE] = 'first hunk'
  lines[SECOND_HUNK_LINE] = 'second hunk'
  await writeFile(join(fixture, 'story.txt'), `${lines.join('\n')}\n`)
  await run(process.execPath, [resolve('node_modules/@wdio/cli/bin/wdio.js'),
    'run', resolve('wdio.conf.mjs')]).catch(async (error) => {
    await printBackendLogs()
    throw error
  })
  assert.ok(guestSession.requestCount() > 0, 'the preview guest was never loaded')
  assert.equal(guestSession.permissionAcceptanceCount(), 1, 'the preview permission spec did not pass exactly once')
} finally {
  if (guestSession) await guestSession.close()
  await rm(fixtureRoot, { recursive: true, force: true })
}
