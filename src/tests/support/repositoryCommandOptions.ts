import type { Mock } from 'vitest'

import type { RepositoryCommandOptions } from '@/types/generated/bindings'

export const DEFAULT_REPOSITORY_COMMAND_OPTIONS: RepositoryCommandOptions = {
  fetchRemote: null, fetchPrune: false, fetchTags: true, pullPolicy: 'fastForwardOnly', pushRemote: null,
}

export interface RepositoryCommandOptionsMocks {
  getRepositoryCommandOptions: Mock
  setRepositoryCommandOptions: Mock
}

export function mockRepositoryCommandOptions(mocks: RepositoryCommandOptionsMocks, stored: RepositoryCommandOptions = DEFAULT_REPOSITORY_COMMAND_OPTIONS): void {
  mocks.getRepositoryCommandOptions.mockResolvedValue({ status: 'ok', data: stored })
  mocks.setRepositoryCommandOptions.mockImplementation(async (_repoPath: string, options: RepositoryCommandOptions) => ({ status: 'ok', data: options }))
}
