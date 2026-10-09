import { describe, expect, it } from 'vitest'

import { localCloneDirectoryName, localCloneDestination } from '@/constants/clone'

describe('local clone destination names', () => {
  it('derives a destination name from a local path containing spaces', () => {
    const name = localCloneDirectoryName('/tmp/my repo')

    expect(name).toBe('my repo')
    expect(localCloneDestination('/tmp/clones', 'my repo')).toBe('/tmp/clones/my repo')
  })

  it('preserves valid filesystem punctuation in the local basename', () => {
    expect(localCloneDirectoryName('/tmp/my repo (1)')).toBe('my repo (1)')
  })

  it('rejects traversal components in a local source path', () => {
    expect(localCloneDirectoryName('/tmp/../repo')).toBeNull()
    expect(localCloneDirectoryName('/tmp/./repo')).toBeNull()
  })

  it('rejects traversal names exposed by stripping the clone suffix', () => {
    expect(localCloneDirectoryName('/tmp/...git')).toBeNull()
    expect(localCloneDirectoryName('/tmp/..git')).toBeNull()
  })

  it('rejects null characters in local path components', () => {
    expect(localCloneDirectoryName('/tmp/unsafe\0/repo')).toBeNull()
  })
})
