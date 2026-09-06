import { describe, expect, it } from 'vitest'
import { fuzzyFileSearch } from '@/composables/useFuzzyFileSearch'

const files = ['crates/git-engine/src/diff_stats.rs', 'src/components/GcFileSearch.vue', 'Cargo.lock', 'Cargo.toml', 'vendor/cargo/src/lock.rs']
const search = (query: string) => fuzzyFileSearch(files, query, path => [path])

describe('fuzzyFileSearch', () => {
  it('keeps the full population and original ordering for an empty query', () => {
    expect(files.length).toBe(5)
    expect(search('  ')).toEqual(files)
  })
  it('matches case-insensitive abbreviations and multiple path terms', () => {
    expect(search('gCfSrch')).toEqual(['src/components/GcFileSearch.vue'])
    expect(search('giteng dfsts')).toEqual(['crates/git-engine/src/diff_stats.rs'])
  })
  it('ranks exact filenames before directory matches', () => {
    expect(search('cargo')).toEqual(['Cargo.lock', 'Cargo.toml', 'vendor/cargo/src/lock.rs'])
  })
  it('matches both names of renamed files and treats punctuation literally', () => {
    const entries = [{ old: 'old/[a].vue', path: 'new/Card.vue' }, { old: 'src/other.vue', path: 'src/Other.vue' }]
    expect(fuzzyFileSearch(entries, '[a]', entry => [entry.old, entry.path])).toEqual([entries[0]])
    expect(fuzzyFileSearch(entries, 'card', entry => [entry.old, entry.path])).toEqual([entries[0]])
    expect(search('unfindable')).toEqual([])
  })
})
