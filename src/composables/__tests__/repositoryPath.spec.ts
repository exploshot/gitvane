import { describe, expect, it } from 'vitest'

import { canonicalRepositoryPath, repositoryPathSegment, repositoryTabLabel } from '@/composables/useRepositoryPath'
import { WORKSPACE_TAB_COPY } from '@/constants/workspace'

const REMOTE_ENDPOINTS = [
  'remote://16-session_a_1234567-incarnation_12345/grant_12345678901',
  'remote://16-session_b_1234567-incarnation_67890/grant_98765432109',
]

describe('canonicalRepositoryPath on a remote:// endpoint', () => {
  it('passes every remote endpoint through byte-for-byte, never collapsing its "//" scheme separator', () => {
    expect(REMOTE_ENDPOINTS.length).toBeGreaterThan(0)
    for (const endpoint of REMOTE_ENDPOINTS) {
      expect(canonicalRepositoryPath(endpoint)).toBe(endpoint)
      expect(canonicalRepositoryPath(endpoint)).toMatch(/^remote:\/\//i)
    }
  })

  it('keeps two distinct sessions on the same host distinguishable after canonicalization', () => {
    const canonical = REMOTE_ENDPOINTS.map(canonicalRepositoryPath)
    expect(new Set(canonical).size).toBe(REMOTE_ENDPOINTS.length)
  })
})

describe('canonicalRepositoryPath on a local filesystem path - unchanged regression coverage', () => {
  it('collapses redundant separators in a plain local path', () => {
    expect(canonicalRepositoryPath('/home//user///repo')).toBe('/home/user/repo')
  })

  it('trims a trailing separator', () => {
    expect(canonicalRepositoryPath('/home/user/repo/')).toBe('/home/user/repo')
  })

  it('preserves a UNC prefix while still collapsing interior redundant separators', () => {
    expect(canonicalRepositoryPath('\\\\server\\\\share\\repo')).toBe('\\\\server\\share\\repo')
  })
})

describe('repositoryTabLabel', () => {
  it('labels a local path by its last segment', () => {
    expect(repositoryTabLabel('/home/ada/next-git-gui')).toBe('next-git-gui')
  })

  it('falls back to the unnamed-repository copy when a path has no segments', () => {
    expect(repositoryPathSegment('/')).toBeNull()
    expect(repositoryTabLabel('/')).toBe(WORKSPACE_TAB_COPY.unnamedRepository)
  })
})
