import { describe, expect, it } from 'vitest'

import {
  deriveRemoteRepositoryLabel, describeSshConfigHost, isBrowsableRemotePath, isRemotePort, isRemoteProtocolText,
  isRemoteRepositoryPath, isRemoteSshLabel, joinRemoteDirectoryChild, parentOfRemoteDirectoryPath,
  REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY, REMOTE_CONNECT_DIAGNOSTIC_COPY, REMOTE_CONNECT_DURATION_COPY, REMOTE_CONNECT_FAILURE_COPY,
  REMOTE_CONNECT_LIMITS, REMOTE_CONNECT_PHASE_COPY, REMOTE_DAEMON_REBUILD_HINT, remoteConnectFailureCleanupDetail,
  remoteConnectFailureDetail, remoteConnectFailureDetails, remoteConnectFailureMessage, resolvedSshConfigHost,
  splitRemoteDirectoryPath,
} from '@/constants/remoteConnect'
import type { RemoteConnectFailure, SshConfigHost } from '@/types/generated/bindings'

describe('isRemoteSshLabel', () => {
  const valid = ['box-96core', 'a', 'A.b_c-9', '9'.repeat(REMOTE_CONNECT_LIMITS.hostBytes)]
  const invalid = ['', '-leading', 'has space', 'has/slash', 'a'.repeat(REMOTE_CONNECT_LIMITS.hostBytes + 1), 'em—dash']

  it('accepts every fixture at the host byte cap', () => {
    expect(valid.length).toBeGreaterThan(0)
    for (const label of valid) expect(isRemoteSshLabel(label, REMOTE_CONNECT_LIMITS.hostBytes)).toBe(true)
  })
  it('rejects every fixture that violates the mirrored ssh_label rule', () => {
    expect(invalid.length).toBeGreaterThan(0)
    for (const label of invalid) expect(isRemoteSshLabel(label, REMOTE_CONNECT_LIMITS.hostBytes)).toBe(false)
  })
  it('measures the cap in bytes, not UTF-16 code units', () => {
    const oneOver = 'a'.repeat(REMOTE_CONNECT_LIMITS.userBytes + 1)
    expect(isRemoteSshLabel(oneOver, REMOTE_CONNECT_LIMITS.userBytes)).toBe(false)
    expect(isRemoteSshLabel(oneOver.slice(0, REMOTE_CONNECT_LIMITS.userBytes), REMOTE_CONNECT_LIMITS.userBytes)).toBe(true)
  })
})

describe('isRemoteRepositoryPath', () => {
  const valid = ['/home/user/project', '/a', '/repo.name_1/sub-dir']
  const invalid = ['', 'relative/path', '/', '/a/./b', '/a/../b', '/a//b', '/' + 'a'.repeat(REMOTE_CONNECT_LIMITS.pathBytes)]

  it('accepts every safe absolute path fixture', () => {
    expect(valid.length).toBeGreaterThan(0)
    for (const path of valid) expect(isRemoteRepositoryPath(path)).toBe(true)
  })
  it('rejects every fixture that violates the mirrored safe_path rule', () => {
    expect(invalid.length).toBeGreaterThan(0)
    for (const path of invalid) expect(isRemoteRepositoryPath(path)).toBe(false)
  })
})

describe('isRemoteProtocolText', () => {
  const valid = ['gitvane', 'a'.repeat(REMOTE_CONNECT_LIMITS.labelCharacters)]
  const invalid = ['', 'a'.repeat(REMOTE_CONNECT_LIMITS.labelCharacters + 1), 'contains\u0000null', 'bidi‮override']

  it('accepts every fixture within the 256-character ProtocolText cap', () => {
    expect(valid.length).toBeGreaterThan(0)
    for (const label of valid) expect(isRemoteProtocolText(label)).toBe(true)
  })
  it('rejects every fixture that violates the mirrored ProtocolText rule', () => {
    expect(invalid.length).toBeGreaterThan(0)
    for (const label of invalid) expect(isRemoteProtocolText(label)).toBe(false)
  })

  // see NGG-244/remote_protocol.rs:113-128: pins the exact boundary code
  // points of char::is_control() (C0/C1) and the bidi match arm, so a
  // future range slip on either side fails loudly instead of silently.
  it('rejects every C0 control, DEL, C1 control and bidi boundary code point', () => {
    const rejected = [0x00, 0x1f, 0x7f, 0x80, 0x9f, 0x202a, 0x202e, 0x2066, 0x2069]
    expect(rejected.length).toBeGreaterThan(0)
    for (const codePoint of rejected) {
      expect(isRemoteProtocolText(`a${String.fromCodePoint(codePoint)}a`)).toBe(false)
    }
  })

  it('accepts the printable code points immediately outside every rejected range', () => {
    const accepted = [0x20, 0x7e, 0xa0, 0x2029, 0x2065, 0x206a]
    expect(accepted.length).toBeGreaterThan(0)
    for (const codePoint of accepted) {
      expect(isRemoteProtocolText(`a${String.fromCodePoint(codePoint)}a`)).toBe(true)
    }
  })
})

describe('resolvedSshConfigHost', () => {
  it('falls back to the alias when the config has no explicit HostName, matching ssh(1)', () => {
    const host: SshConfigHost = { alias: 'box', hostname: null, user: null, port: null }
    expect(resolvedSshConfigHost(host)).toBe('box')
  })
  it('prefers the explicit HostName over the alias', () => {
    const host: SshConfigHost = { alias: 'box', hostname: 'box.example.com', user: null, port: null }
    expect(resolvedSshConfigHost(host)).toBe('box.example.com')
  })
})

describe('describeSshConfigHost', () => {
  it('renders user@hostname and omits the default port', () => {
    const host: SshConfigHost = { alias: 'box', hostname: 'box.example.com', user: 'ada', port: 22 }
    expect(describeSshConfigHost(host)).toBe('ada@box.example.com')
  })
  it('appends a non-default port and omits an absent user', () => {
    const host: SshConfigHost = { alias: 'box', hostname: 'box.example.com', user: null, port: 2222 }
    expect(describeSshConfigHost(host)).toBe('box.example.com:2222')
  })
  it('bounds an oversized hostname instead of rendering it unbounded', () => {
    const host: SshConfigHost = { alias: 'box', hostname: 'a'.repeat(300), user: null, port: null }
    const rendered = describeSshConfigHost(host)
    expect(rendered.length).toBeLessThan(300)
    expect(rendered.endsWith('…')).toBe(true)
  })
})

describe('isBrowsableRemotePath', () => {
  it('accepts "~", "~/..." and every absolute path, and rejects everything else', () => {
    const valid = ['~', '~/', '~/project', '/', '/home/ada']
    const invalid = ['', 'relative', '~user', '~ada/project']
    expect(valid.length).toBeGreaterThan(0)
    expect(invalid.length).toBeGreaterThan(0)
    for (const value of valid) expect(isBrowsableRemotePath(value)).toBe(true)
    for (const value of invalid) expect(isBrowsableRemotePath(value)).toBe(false)
  })
})

describe('splitRemoteDirectoryPath', () => {
  it('treats a trailing "/" as "inside this directory, nothing typed yet"', () => {
    expect(splitRemoteDirectoryPath('/home/ada/')).toEqual({ parent: '/home/ada', prefix: '' })
    expect(splitRemoteDirectoryPath('/')).toEqual({ parent: '/', prefix: '' })
    expect(splitRemoteDirectoryPath('~')).toEqual({ parent: '~', prefix: '' })
  })
  it('splits the last segment off as a prefix to filter the parent listing by', () => {
    expect(splitRemoteDirectoryPath('/home/ada/pro')).toEqual({ parent: '/home/ada', prefix: 'pro' })
    expect(splitRemoteDirectoryPath('~/pro')).toEqual({ parent: '~', prefix: 'pro' })
  })
  it('refuses a value that is not browsable at all', () => {
    expect(splitRemoteDirectoryPath('relative/path')).toBeNull()
    expect(splitRemoteDirectoryPath('~user')).toBeNull()
  })
})

describe('joinRemoteDirectoryChild and parentOfRemoteDirectoryPath', () => {
  it('joins a resolved parent and a name without a double slash at the root', () => {
    expect(joinRemoteDirectoryChild('/home/ada', 'project')).toBe('/home/ada/project')
    expect(joinRemoteDirectoryChild('/', 'home')).toBe('/home')
  })
  it('walks back up to the root and stops there', () => {
    expect(parentOfRemoteDirectoryPath('/home/ada/project')).toBe('/home/ada')
    expect(parentOfRemoteDirectoryPath('/home')).toBe('/')
    expect(parentOfRemoteDirectoryPath('/')).toBe('/')
  })
})

describe('deriveRemoteRepositoryLabel', () => {
  it('derives the final path segment as the suggested label', () => {
    expect(deriveRemoteRepositoryLabel('/home/dev/projects/sample-workspace')).toBe('sample-workspace')
  })
  it('ignores a trailing slash', () => {
    expect(deriveRemoteRepositoryLabel('/home/dev/projects/sample-workspace/')).toBe('sample-workspace')
  })
  it('yields nothing for "~" or "/" alone, since neither names a directory', () => {
    expect(deriveRemoteRepositoryLabel('~')).toBe('')
    expect(deriveRemoteRepositoryLabel('/')).toBe('')
  })
  it('strips a bare clone .git suffix, mirroring what git clone names the checkout', () => {
    expect(deriveRemoteRepositoryLabel('/srv/repos/everest.git')).toBe('everest')
  })
  it('leaves the field empty rather than falling back to an earlier segment', () => {
    expect(deriveRemoteRepositoryLabel('/home/dev/   ')).toBe('')
    expect(deriveRemoteRepositoryLabel('')).toBe('')
    expect(deriveRemoteRepositoryLabel('/home//project')).toBe('project')
  })
  it('truncates a derived name over the label cap instead of rejecting or leaving it empty', () => {
    const overCap = 'a'.repeat(REMOTE_CONNECT_LIMITS.labelCharacters + 50)
    const derived = deriveRemoteRepositoryLabel(`/home/dev/${overCap}`)
    expect(derived.length).toBe(REMOTE_CONNECT_LIMITS.labelCharacters)
    expect(derived).toBe('a'.repeat(REMOTE_CONNECT_LIMITS.labelCharacters))
  })
})

describe('isRemotePort', () => {
  it('accepts the full valid u16 boundary and rejects every out-of-range fixture', () => {
    const valid = [1, 22, 65535]
    const invalid = [0, -1, 65536, 1.5, Number.NaN]
    expect(valid.length).toBeGreaterThan(0)
    expect(invalid.length).toBeGreaterThan(0)
    for (const port of valid) expect(isRemotePort(port)).toBe(true)
    for (const port of invalid) expect(isRemotePort(port)).toBe(false)
  })
})

// see NGG-62: marc hit an unmapped RemoteConnectFailureCode rendering an
// empty status - a lookup that misses must degrade, never fall silent.
describe('remoteConnectFailureMessage', () => {
  it('covers invalid host capabilities and a missing artifact for a supported platform', () => {
    const message = remoteConnectFailureMessage('unsupportedHost')
    expect(message).toContain('could not verify this host\'s platform details')
    expect(message).toContain('matching remote daemon in this build')
    expect(message).toContain('64-bit Linux (x86_64 or arm64)')
    expect(message).toContain('arm64 macOS')
    expect(message).not.toContain('only to 64-bit Linux')
  })

  it('returns the mapped copy for every known code', () => {
    const knownCodes = Object.keys(REMOTE_CONNECT_FAILURE_COPY)
    expect(knownCodes.length).toBeGreaterThan(0)
    for (const code of knownCodes) expect(remoteConnectFailureMessage(code)).toBe(REMOTE_CONNECT_FAILURE_COPY[code as keyof typeof REMOTE_CONNECT_FAILURE_COPY])
  })

  it('never renders empty for a code this bundle does not know yet', () => {
    const unknown = 'quantumEntanglementFailed'
    expect(Object.keys(REMOTE_CONNECT_FAILURE_COPY)).not.toContain(unknown)
    const message = remoteConnectFailureMessage(unknown)
    expect(message.length).toBeGreaterThan(0)
    expect(message).toContain(unknown)
  })
})

describe('remoteConnectFailureDetails', () => {
  const failure: RemoteConnectFailure = {
    schemaVersion: 3, code: 'timedOut', phase: 'tunnel', exitCode: null, cleanupCode: 'ioFailed',
    stagingPath: '/home/fixture/.gitvane-stage-abc', host: 'build-host', elapsedMs: 30_017, budgetMs: 30_000,
  }

  it('names host and phase for a timeout without the elapsed time or the cleanup cause', () => {
    const text = remoteConnectFailureDetails(failure)
    expect(text).toContain('build-host')
    expect(text).toContain(REMOTE_CONNECT_PHASE_COPY.tunnel)
    expect(text).not.toContain(REMOTE_CONNECT_DURATION_COPY(30_017))
    expect(remoteConnectFailureDetails({ ...failure, elapsedMs: 31_400 })).toBe(text)
    expect(text).not.toContain(REMOTE_CONNECT_FAILURE_COPY.cleanupFailed)
    expect(text).not.toContain(REMOTE_CONNECT_FAILURE_COPY.ioFailed)
    expect(text).not.toContain(failure.stagingPath ?? '')
  })

  it('names host and phase for every other failure code and every phase', () => {
    const phases = Object.keys(REMOTE_CONNECT_PHASE_COPY) as Array<keyof typeof REMOTE_CONNECT_PHASE_COPY>
    expect(phases).toHaveLength(8)
    for (const phase of phases) {
      const text = remoteConnectFailureDetails({ ...failure, code: 'hostUnreachable', phase })
      expect(text).toContain(REMOTE_CONNECT_FAILURE_COPY.hostUnreachable)
      expect(text).toContain('build-host')
      expect(text).toContain(REMOTE_CONNECT_PHASE_COPY[phase])
    }
  })

  it('falls back to the plain message when the failure carries no host', () => {
    expect(remoteConnectFailureDetails({ ...failure, host: null, elapsedMs: null, budgetMs: null }))
      .toBe(REMOTE_CONNECT_FAILURE_COPY.timedOut)
  })

  it('renders the cleanup outcome and staging path only as a separate detail', () => {
    const detail = remoteConnectFailureCleanupDetail(failure)
    expect(detail).toContain(REMOTE_CONNECT_FAILURE_COPY.cleanupFailed)
    expect(detail).toContain(REMOTE_CONNECT_FAILURE_COPY.ioFailed)
    expect(detail).toContain('/home/fixture/.gitvane-stage-abc')
    expect(remoteConnectFailureCleanupDetail({ ...failure, cleanupCode: null, stagingPath: null })).toBeNull()
  })

  it('renders the elapsed time ahead of the cleanup outcome in the detail', () => {
    const detail = remoteConnectFailureDetail(failure)
    expect(detail).toContain(REMOTE_CONNECT_DURATION_COPY(30_017))
    expect(detail).toContain(failure.stagingPath ?? '')
    expect(remoteConnectFailureDetail({ ...failure, cleanupCode: null, stagingPath: null }))
      .toBe(REMOTE_CONNECT_DIAGNOSTIC_COPY.elapsed(REMOTE_CONNECT_DURATION_COPY(30_017)))
    expect(remoteConnectFailureDetail({ ...failure, host: null, elapsedMs: null, budgetMs: null }))
      .toBe(remoteConnectFailureCleanupDetail(failure))
    expect(remoteConnectFailureDetail({ ...failure, cleanupCode: null, stagingPath: null, host: null, elapsedMs: null, budgetMs: null })).toBeNull()
  })

  it('formats sub-second durations in milliseconds and longer ones in seconds', () => {
    expect(REMOTE_CONNECT_DURATION_COPY(250)).toBe('250 ms')
    expect(REMOTE_CONNECT_DURATION_COPY(30_017)).toBe('30 s')
  })
})

// see NGG-2210
describe('remote daemon artifact failure copy', () => {
  const target = 'x86_64-unknown-linux-musl'
  const failure = (overrides: Partial<RemoteConnectFailure>): RemoteConnectFailure => ({
    schemaVersion: 3, code: 'artifactUnavailable', phase: null, exitCode: null,
    cleanupCode: null, stagingPath: null, host: null, elapsedMs: null, budgetMs: null, ...overrides,
  })

  it('names the target and both protocols for a rejected stale bundle', () => {
    const message = remoteConnectFailureDetails(failure({
      code: 'artifactIncompatible', artifactTarget: target, serverVersion: 3, clientVersion: 5,
    }))
    expect(message).toBe(REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY.protocolMismatch(target, 3, 5))
    expect(message).toContain(target)
    expect(message).toContain('protocol 3, expected 5')
    expect(message.endsWith(REMOTE_DAEMON_REBUILD_HINT)).toBe(true)
    expect(message).not.toContain('has no remote daemon binary')
  })

  it('names only the target when the bundle was rejected without a protocol mismatch', () => {
    const message = remoteConnectFailureDetails(failure({ code: 'artifactIncompatible', artifactTarget: target }))
    expect(message).toBe(REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY.rejected(target))
    expect(message).toContain(target)
    expect(message).not.toContain('protocol')
  })

  it('keeps a missing bundle on its own copy', () => {
    const missing = remoteConnectFailureDetails(failure({ code: 'artifactUnavailable' }))
    expect(missing).toBe(REMOTE_CONNECT_FAILURE_COPY.artifactUnavailable)
    expect(missing).toContain('has no remote daemon binary')
    expect(REMOTE_CONNECT_FAILURE_COPY.artifactIncompatible).not.toBe(REMOTE_CONNECT_FAILURE_COPY.artifactUnavailable)
    expect(REMOTE_CONNECT_FAILURE_COPY.artifactIncompatible).not.toContain('has no remote daemon binary')
  })

  it('falls back to the generic incompatible copy when the target is absent', () => {
    expect(remoteConnectFailureDetails(failure({ code: 'artifactIncompatible' })))
      .toBe(REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY.generic)
  })
})
