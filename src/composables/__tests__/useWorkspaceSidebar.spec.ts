import { describe, expect, it } from 'vitest'

import { remoteDetail } from '@/composables/useWorkspaceSidebar'
import { EXPLORER_COPY } from '@/constants/explorer'

describe('useWorkspaceSidebar remote details', () => {
  it('shows a remote name without a URL and a parsed host and path with one', () => {
    expect(remoteDetail('origin', null)).toBe('origin')
    expect(remoteDetail('origin', 'git@github.com:owner/repo.git'))
      .toBe(EXPLORER_COPY.remoteDetails('github.com', 'owner/repo'))
  })
})
