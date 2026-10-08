import { describe, expect, it } from 'vitest'

import { localCloneDirectoryName, localCloneDestination } from '@/constants/clone'

describe('local clone destination names', () => {
  it('derives a destination name from a local path containing spaces', () => {
    const name = localCloneDirectoryName('/tmp/my repo')

    expect(name).toBe('my repo')
    expect(localCloneDestination('/tmp/clones', 'my repo')).toBe('/tmp/clones/my repo')
  })
})
