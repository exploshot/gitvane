import { describe, expect, it } from 'vitest'

import { CONFLICT_COPY } from '@/constants/conflict'
import { REPOSITORY_COMMAND_COPY } from '@/constants/repositoryCommands'
import { STACK_ROW_COPY } from '@/constants/stackView'
import { pluralize, pluralNoun } from '@/utils/pluralize'

describe('pluralize', () => {
  it.each([
    [0, '0 files'],
    [1, '1 file'],
    [2, '2 files'],
    [11, '11 files'],
  ])('counts %i as "%s"', (count, expected) => {
    expect(pluralize(count, 'file')).toBe(expected)
  })

  it('uses the supplied plural form', () => {
    expect(pluralize(1, 'repository', 'repositories')).toBe('1 repository')
    expect(pluralize(3, 'repository', 'repositories')).toBe('3 repositories')
  })

  it('returns the bare noun without the count', () => {
    expect(pluralNoun(1, 'is', 'are')).toBe('is')
    expect(pluralNoun(0, 'is', 'are')).toBe('are')
    expect(pluralNoun(5, 'file')).toBe('files')
  })
})

describe('count copy', () => {
  it('singularises conflict progress', () => {
    expect(CONFLICT_COPY.resolvedOf(0, 1)).toBe('0 of 1 file resolved')
    expect(CONFLICT_COPY.resolvedOf(1, 2)).toBe('1 of 2 files resolved')
    expect(CONFLICT_COPY.remaining(1)).toBe('1 conflict remaining')
    expect(CONFLICT_COPY.remaining(3)).toBe('3 conflicts remaining')
  })

  it('singularises staged files and stack rows', () => {
    expect(REPOSITORY_COMMAND_COPY.stagedFiles(1)).toBe('1 staged file')
    expect(REPOSITORY_COMMAND_COPY.stagedFiles(4)).toBe('4 staged files')
    expect(STACK_ROW_COPY.commits(1)).toBe('1 commit')
    expect(STACK_ROW_COPY.commits(2)).toBe('2 commits')
    expect(STACK_ROW_COPY.changeSize(1, 3, 2)).toContain('1 file ')
    expect(STACK_ROW_COPY.changeSize(2, 3, 2)).toContain('2 files ')
  })
})
