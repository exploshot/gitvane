import { expect, it } from 'vitest'

import { REPOSITORY_DEFAULT_REMOTE } from '@/constants/repositoryCommands'
import { defaultRemoteName, defaultRemoteTargets } from '@/utils/defaultRemoteName'

const remote = (name: string) => ({ name, sanitizedUrl: `/${name}.git` })

it('prefers the remembered remote when it still exists', () => {
  expect(defaultRemoteName([remote(REPOSITORY_DEFAULT_REMOTE), remote('upstream')], 'upstream')).toBe('upstream')
})

it('falls back to origin when the remembered remote was removed', () => {
  expect(defaultRemoteName([remote(REPOSITORY_DEFAULT_REMOTE), remote('fork')], 'upstream')).toBe(REPOSITORY_DEFAULT_REMOTE)
})

it('falls back to the only remote when origin is absent', () => {
  expect(defaultRemoteName([remote('solo')], null)).toBe('solo')
})

it('returns null when several remotes exist and none is origin or remembered', () => {
  expect(defaultRemoteName([remote('a'), remote('b')], null)).toBeNull()
})

it('returns null without remotes', () => {
  expect(defaultRemoteName([], 'origin')).toBeNull()
})

it('targets every remote when several exist and none is origin or remembered', () => {
  expect(defaultRemoteTargets([remote('a'), remote('b')], null)).toEqual(['a', 'b'])
})

it('targets only the chosen remote when one can be chosen', () => {
  expect(defaultRemoteTargets([remote(REPOSITORY_DEFAULT_REMOTE), remote('b')], null)).toEqual([REPOSITORY_DEFAULT_REMOTE])
})

it('targets nothing without remotes', () => {
  expect(defaultRemoteTargets([], null)).toEqual([])
})
