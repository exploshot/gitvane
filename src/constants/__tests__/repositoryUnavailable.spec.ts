import { describe, expect, it } from 'vitest'

import { isRepositoryPathUnavailableCode, isRepositoryScopeUnavailableCode } from '@/constants/repositoryUnavailable'

describe('isRepositoryPathUnavailableCode', () => {
  it.each(['repository_not_found', 'repository_path_unavailable', 'worktree_not_a_working_tree'])(
    'classifies %s as path-unavailable', code => {
      expect(isRepositoryPathUnavailableCode(code)).toBe(true)
    },
  )

  it.each(['repository_not_in_session', 'scheduler_saturated', 'validation'])(
    'does not infer path loss from %s', code => {
      expect(isRepositoryPathUnavailableCode(code)).toBe(false)
    },
  )
})

describe('isRepositoryScopeUnavailableCode', () => {
  it('classifies repository session loss without treating it as path loss', () => {
    expect(isRepositoryScopeUnavailableCode('repository_not_in_session')).toBe(true)
    expect(isRepositoryPathUnavailableCode('repository_not_in_session')).toBe(false)
  })
})
