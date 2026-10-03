import { describe, expect, it } from 'vitest'

import {
  classifyRemoteProvider, hostFromSanitizedRemoteUrl, remoteMatchesWebOrigin,
  repositoryPathFromSanitizedRemoteUrl,
} from '@/composables/useRemoteProvider'

describe('remoteMatchesWebOrigin', () => {
  it('does not match different explicit ports', () => {
    expect(remoteMatchesWebOrigin('https://git.example.com:8443/team/repo.git', 'https://git.example.com')).toBe(false)
    expect(remoteMatchesWebOrigin('https://git.example.com:8443/team/repo.git', 'https://git.example.com:8443')).toBe(true)
  })

  it('matches explicit and implicit default web ports', () => {
    expect(remoteMatchesWebOrigin('https://git.example.com:443/team/repo.git', 'https://git.example.com')).toBe(true)
    expect(remoteMatchesWebOrigin('http://git.example.com/team/repo.git', 'http://git.example.com:80')).toBe(true)
  })

  it('matches SSH remotes by host regardless of transport port', () => {
    expect(remoteMatchesWebOrigin('ssh://git@git.example.com:2222/team/repo.git', 'https://git.example.com')).toBe(true)
  })
})

describe('classifyRemoteProvider', () => {
  it('classifies a GitHub HTTPS origin with URL and host populated', () => {
    const url = 'https://github.com/exploshot/next-git-gui.git'
    expect(classifyRemoteProvider(url)).toEqual({ kind: 'github', host: 'github.com' })
  })

  it('classifies a GitHub scp-like SSH origin with URL and host populated', () => {
    const url = 'git@github.com:exploshot/next-git-gui.git'
    expect(classifyRemoteProvider(url)).toEqual({ kind: 'github', host: 'github.com' })
  })

  it('classifies a GitHub ssh:// origin with URL and host populated', () => {
    const url = 'ssh://git@github.com/exploshot/next-git-gui.git'
    expect(classifyRemoteProvider(url)).toEqual({ kind: 'github', host: 'github.com' })
  })

  it('falls back to unknown with no host for a null remote URL', () => {
    expect(classifyRemoteProvider(null)).toEqual({ kind: 'unknown', host: null })
  })

  it('classifies a non-GitHub host as unknown but still reports the host', () => {
    expect(classifyRemoteProvider('https://gitlab.example.test/team/project.git'))
      .toEqual({ kind: 'unknown', host: 'gitlab.example.test' })
  })

  it('classifies a sanitized scp-like GitHub remote with no userinfo', () => {
    expect(classifyRemoteProvider('github.com:owner/repo.git'))
      .toEqual({ kind: 'github', host: 'github.com' })
  })

  it('classifies a GitLab scp-like remote without userinfo', () => {
    expect(classifyRemoteProvider('gitlab.com:owner/repo.git'))
      .toEqual({ kind: 'gitlab', host: 'gitlab.com' })
  })

  it('classifies GitLab HTTPS and ssh remote URLs', () => {
    for (const url of ['https://gitlab.com/owner/repo.git', 'ssh://git@gitlab.com/owner/repo.git', 'git@gitlab.com:owner/repo.git']) {
      expect(classifyRemoteProvider(url)).toEqual({ kind: 'gitlab', host: 'gitlab.com' })
    }
  })

  it('classifies a sanitized scp-like self-hosted remote as unknown but still reports the host', () => {
    expect(classifyRemoteProvider('gitlab.example.com:group/sub/repo.git'))
      .toEqual({ kind: 'unknown', host: 'gitlab.example.com' })
  })

  it('classifies a GitHub ssh:// origin with a non-default port', () => {
    expect(classifyRemoteProvider('ssh://git@github.com:22/owner/repo.git'))
      .toEqual({ kind: 'github', host: 'github.com' })
  })

  it('does not classify a file remote on a GitHub hostname as GitHub', () => {
    expect(classifyRemoteProvider('file://github.com/owner/repo.git'))
      .toEqual({ kind: 'unknown', host: null })
  })
})

describe('hostFromSanitizedRemoteUrl', () => {
  it('extracts the host from an https URL', () => {
    expect(hostFromSanitizedRemoteUrl('https://github.com/exploshot/next-git-gui.git')).toBe('github.com')
  })

  it('extracts the host from a scp-like SSH remote', () => {
    expect(hostFromSanitizedRemoteUrl('git@github.com:exploshot/next-git-gui.git')).toBe('github.com')
  })

  it('returns null for an unparsable remote URL', () => {
    expect(hostFromSanitizedRemoteUrl('not-a-remote-url')).toBeNull()
  })

  it('extracts the host from a sanitized scp-like remote with no userinfo', () => {
    expect(hostFromSanitizedRemoteUrl('github.com:owner/repo.git')).toBe('github.com')
  })

  it('extracts the host from a nested scp-like remote path', () => {
    expect(hostFromSanitizedRemoteUrl('gitlab.example.com:group/sub/repo.git')).toBe('gitlab.example.com')
  })

  it('extracts the host from an ssh:// remote with a non-default port', () => {
    expect(hostFromSanitizedRemoteUrl('ssh://git@github.com:22/owner/repo.git')).toBe('github.com')
  })
})

describe('repositoryPathFromSanitizedRemoteUrl', () => {
  const cases = [
    ['github.com:exploshot/next-git-gui.git', 'exploshot/next-git-gui'],
    ['git@github.com:exploshot/next-git-gui.git', 'exploshot/next-git-gui'],
    ['https://github.com/exploshot/next-git-gui.git', 'exploshot/next-git-gui'],
    ['ssh://git@github.com:22/owner/repo.git/', 'owner/repo'],
    ['gitlab.example.com:group/sub/repo', 'group/sub/repo'],
  ] as const

  it('extracts the owner and repository path without the host or .git suffix', () => {
    const parsed = cases.map(([url]) => ({ path: repositoryPathFromSanitizedRemoteUrl(url), host: hostFromSanitizedRemoteUrl(url) }))
    const resolved = parsed.filter(entry => entry.path !== null && entry.host !== null)
    expect(resolved).toHaveLength(cases.length)
    expect(parsed.map(entry => entry.path)).toEqual(cases.map(([, path]) => path))
    for (const { path, host } of resolved) expect(path).not.toContain(host)
  })

  it('returns null when no repository path is present or the URL is unparsable', () => {
    expect(repositoryPathFromSanitizedRemoteUrl('https://github.com/')).toBeNull()
    expect(repositoryPathFromSanitizedRemoteUrl('not-a-remote-url')).toBeNull()
  })
})
