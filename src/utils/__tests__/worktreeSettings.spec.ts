import { describe, expect, it } from 'vitest'
import { worktreeDefaults } from '@/utils/worktreeSettings'

describe('worktreeDefaults', () => {
  it('expands repository and branch placeholders without changing an explicit override', () => {
    expect(worktreeDefaults('feature', '/projects/repo', { defaultParentTemplate: '/trees/{repo}/{branch}', branchPrefix: 'task/', pruneStaleOnOpen: false }))
      .toEqual({ path: '/trees/repo/task-feature/feature', branch: 'task/feature' })
  })
})
