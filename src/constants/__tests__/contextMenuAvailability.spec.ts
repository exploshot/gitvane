import { describe, expect, it } from 'vitest'

import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'

describe('pull request menu availability copy', () => {
  it('explains unsupported hosts without exposing tracker IDs', () => {
    const reasons = [
      CONTEXT_MENU_COPY.unavailable.githubEnterpriseStartPr,
      CONTEXT_MENU_COPY.unavailable.selfHostedStartPr,
    ]

    expect(reasons).toHaveLength(2)
    for (const reason of reasons) {
      expect(reason).toMatch(/coming soon/i)
      expect(reason).not.toMatch(/NGG-\d+|not implemented/i)
    }
  })
})
