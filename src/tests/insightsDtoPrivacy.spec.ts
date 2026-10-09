import { readFileSync, readdirSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { rustTokens } from '@/tests/support/rustSource'
import type { RustToken } from '@/tests/support/rustSource'

const DTO_DIRECTORY = resolve('crates/shared-types/src')
const MIN_INSIGHTS_MODULES = 1
const MIN_INSIGHTS_DTOS = 10
const MIN_FIXTURE_DTOS = 1
const PERSON = '(?:author|contributor|person)'
const METRIC = '(?:rank|score|productivity|activity|stat|contribution|count|churn|commit|leaderboard|metric|chart|aggregate|summary|total)'
const PERSON_METRIC = new RegExp(`${PERSON}.*${METRIC}|${METRIC}.*${PERSON}`, 'i')
const METRIC_FIELD = new RegExp(METRIC, 'i')
const PERSON_FIELD = new RegExp(PERSON, 'i')
const PERSON_FILTER = new RegExp(`^(?=.*${PERSON}).*filters?$`, 'i')
const AUTHOR_SELECTION_FIELD = /(?:^|\.)(?:(?:selected_)?(?:authors?|contributors?|persons?)|(?:author|contributor|person)(?:_activity)?_filter)$/i
const AUTHOR_IDENTITY_TYPES = new Set(['String', 'str', 'Signature', 'AuthorIdentity', 'ContributorIdentity', 'PersonIdentity', 'AuthorId', 'ContributorId', 'PersonId'])
const AUTHOR_SELECTION_WRAPPERS = new Set(['Option', 'Vec', 'BTreeSet', 'HashSet'])
const COLLECTION_TYPES = new Set(['Vec', 'BTreeMap', 'HashMap', 'IndexMap', 'BTreeSet', 'HashSet'])
const SYNTAX_CASES: Array<[string, string, string[]]> = [
  ['private named fields', 'pub struct Report { scores: Vec<AuthorScore> }', ['Report.scores']],
  ['restricted visibility fields', 'pub struct Report { pub(crate) scores: Vec<AuthorScore> }', ['Report.scores']],
  ['tuple structs', 'pub struct Report(Vec<AuthorScore>);', ['Report.0']],
  ['raw identifiers', 'pub struct Report { r#author_scores: Vec<u64> }', ['Report.author_scores']],
  ['raw type identifiers', 'pub struct Report(r#Vec<r#AuthorScore>);', ['Report.0']],
  ['raw strings', 'const TEXT: &str = r#"pub struct AuthorScore { value: Vec<AuthorScore> }"#; pub struct Report { label: String }', []],
  ['byte and char literals', 'const BYTE: u8 = b\'{\'; const CHAR: char = \'}\'; const BYTES: &[u8] = b"pub struct AuthorScore(Vec<AuthorScore>);"; pub struct Report;', []],
  ['lifetimes and character literals', "const LETTER: char = 'x'; pub struct Report<'a> { label: &'a str, scores: Vec<AuthorScore> }", ['Report.scores']],
  ['nested generics', 'pub struct Report { scores: Vec<BTreeMap<String, Vec<AuthorScore>>> }', ['Report.scores']],
  ['macros', 'generate! { pub struct AuthorScore(Vec<AuthorScore>); } pub struct Report { scores: score_type!(Vec<AuthorScore>) }', ['Report.scores']],
  ['doc and block comments', '/// pub struct AuthorScore(Vec<AuthorScore>);\n/* outer /* pub struct AuthorScore(Vec<AuthorScore>); */ end */ pub struct Report;', []],
  ['enum tuple and struct variants', 'pub enum Report { Empty, Tuple(Vec<AuthorScore>), Named { scores: Vec<AuthorScore> } }', ['Report.Tuple.0', 'Report.Named.scores']],
  ['type aliases', 'pub type Report<T> = BTreeMap<T, Vec<AuthorScore>>;', ['Report.target']],
  ['cfg attributes', '#[cfg(feature = "insights")] pub struct Report { #[cfg(feature = "insights")] scores: Vec<AuthorScore> }', ['Report.scores']],
  ['cfg enum variants', 'pub enum Report { #[cfg(feature = "insights")] Ready(#[cfg(feature = "insights")] Vec<AuthorScore>) }', ['Report.Ready.0']],
]

type Dto = { name: string; fields: Array<{ name: string; type: RustToken[] }> }

function normalizedTokens(tokens: RustToken[]): RustToken[] {
  const normalized: RustToken[] = []
  for (let index = 0; index < tokens.length; index++) {
    const token = tokens[index]
    const rawIdentifier = tokens[index + 2]
    if (token === 'r' && tokens[index + 1] === '#' && typeof rawIdentifier === 'string') {
      normalized.push(rawIdentifier)
      index += 2
    } else if (typeof token === 'object') {
      normalized.push({ open: token.open, children: normalizedTokens(token.children) })
    } else if (token !== undefined) {
      normalized.push(token)
    }
  }
  return normalized
}

function items(tokens: RustToken[]): RustToken[][] {
  const separated: RustToken[][] = []
  let item: RustToken[] = []
  let genericDepth = 0
  for (const token of [...tokens, ',']) {
    if (token === '<') genericDepth++
    if (token === '>') genericDepth--
    if (token === ',' && genericDepth === 0) {
      if (item.length > 0) separated.push(item)
      item = []
    } else {
      item.push(token)
    }
  }
  if (genericDepth !== 0) throw new Error('Unbalanced insights DTO generics')
  return separated
}

function withoutAttributes(tokens: RustToken[]): RustToken[] {
  let index = 0
  while (tokens[index] === '#') {
    const attribute = tokens[index + 1]
    if (typeof attribute !== 'object' || attribute.open !== '[') throw new Error('Unreadable insights DTO attribute')
    index += 2
  }
  return tokens.slice(index)
}

function withoutVisibility(tokens: RustToken[]): RustToken[] {
  if (tokens[0] !== 'pub') return tokens
  return tokens.slice(typeof tokens[1] === 'object' && tokens[1].open === '(' ? 2 : 1)
}

function namedFields(tokens: RustToken[]): Dto['fields'] {
  return items(tokens).map(item => {
    const field = withoutVisibility(withoutAttributes(item))
    const name = field[0]
    if (typeof name !== 'string' || field[1] !== ':') throw new Error('Unreadable insights DTO field')
    return { name, type: field.slice(2) }
  })
}

function tupleFields(tokens: RustToken[], prefix = ''): Dto['fields'] {
  return items(tokens).map((item, index) => ({
    name: `${prefix}${index}`,
    type: withoutVisibility(withoutAttributes(item)),
  }))
}

function enumFields(tokens: RustToken[]): Dto['fields'] {
  return items(tokens).flatMap(item => {
    const variant = withoutAttributes(item)
    const name = variant[0]
    const payload = variant[1]
    if (typeof name !== 'string') throw new Error('Unreadable insights DTO variant')
    if (typeof payload !== 'object') return []
    if (payload.open === '{') return namedFields(payload.children).map(field => ({ ...field, name: `${name}.${field.name}` }))
    if (payload.open === '(') return tupleFields(payload.children, `${name}.`)
    throw new Error('Unreadable insights DTO variant payload')
  })
}

function flattenTokens(tokens: RustToken[]): string[] {
  return tokens.flatMap(token => typeof token === 'object'
    ? flattenTokens(token.children)
    : /^[A-Za-z_][A-Za-z_0-9]*$/.test(token) ? [token] : [])
}

function publicDtos(source: string): Dto[] {
  const tokens = normalizedTokens(rustTokens(source))
  const dtos: Dto[] = []
  for (let index = 0; index < tokens.length; index++) {
    const kind = tokens[index + 1]
    if (tokens[index] !== 'pub' || (kind !== 'struct' && kind !== 'enum' && kind !== 'type')) continue
    const name = tokens[index + 2]
    let bodyIndex = index + 3
    if (tokens[bodyIndex] === '<') {
      let depth = 0
      do {
        if (tokens[bodyIndex] === '<') depth++
        if (tokens[bodyIndex] === '>') depth--
        bodyIndex++
      } while (depth > 0 && bodyIndex < tokens.length)
      if (depth !== 0) throw new Error('Unbalanced insights DTO generics')
    }
    const body = tokens[bodyIndex]
    if (typeof name !== 'string') throw new Error('Unreadable insights DTO name')
    if (kind === 'type') {
      const equals = tokens.indexOf('=', bodyIndex)
      if (equals < 0) throw new Error('Unreadable insights DTO alias')
      const target: RustToken[] = []
      for (let targetIndex = equals + 1; equals >= 0 && targetIndex < tokens.length; targetIndex++) {
        if (tokens[targetIndex] === ';') break
        const token = tokens[targetIndex]
        if (token !== undefined) target.push(token)
      }
      dtos.push({ name, fields: [{ name: 'target', type: target }] })
      continue
    }
    const fields = typeof body === 'object'
      ? body.open === '{' ? kind === 'struct' ? namedFields(body.children) : enumFields(body.children)
        : body.open === '(' && kind === 'struct' ? tupleFields(body.children) : []
      : []
    dtos.push({ name, fields })
  }
  return dtos
}

function authorRankedAggregates(dtos: Dto[]): string[] {
  return dtos.flatMap(({ name, fields }) => {
    const filterDto = PERSON_FILTER.test(name)
    const rejected = !filterDto && PERSON_METRIC.test(name) ? [name] : []
    for (const field of fields) {
      const typeTokens = flattenTokens(field.type)
      const collection = typeTokens.some(token => COLLECTION_TYPES.has(token))
      const type = typeTokens.join('')
      const selection = AUTHOR_SELECTION_FIELD.test(field.name)
        && typeTokens.some(token => AUTHOR_IDENTITY_TYPES.has(token))
        && typeTokens.every(token => AUTHOR_IDENTITY_TYPES.has(token) || AUTHOR_SELECTION_WRAPPERS.has(token))
      if (PERSON_METRIC.test(type)
        || (!selection && (PERSON_METRIC.test(field.name)
          || (PERSON_FIELD.test(name) && METRIC_FIELD.test(field.name))
          || (collection && (PERSON_FIELD.test(field.name) || PERSON_FIELD.test(type)))))) {
        rejected.push(`${name}.${field.name}`)
      }
    }
    return rejected
  })
}

describe('insights DTO privacy', () => {
  it('keeps author-ranked aggregates out of insights DTOs', () => {
    const files = readdirSync(DTO_DIRECTORY).filter(name => name.includes('insights') && name.endsWith('.rs'))
    expect(files.length).toBeGreaterThanOrEqual(MIN_INSIGHTS_MODULES)
    const dtos = files.flatMap(name => publicDtos(readFileSync(resolve(DTO_DIRECTORY, name), 'utf8')))
    expect(dtos.length).toBeGreaterThanOrEqual(MIN_INSIGHTS_DTOS)
    expect(authorRankedAggregates(dtos)).toEqual([])
  })

  it('rejects author-ranked DTOs and permits an author filter', () => {
    const dtos = publicDtos(`
pub struct RepositoryInsightsQuery {
    pub author_filter: Option<String>,
    pub author_activity_filter: Option<String>,
}
pub struct AuthorActivityFilter {
    pub authors: Vec<String>,
}
pub struct RepositoryInsightsReport {
    pub ranked_authors: Vec<AuthorScore>,
    pub by_author: BTreeMap<String, u64>,
    pub metrics: Vec<AuthorScore>,
    pub contributor_scores: Vec<u64>,
}
pub struct AuthorProductivityScore {
    pub value: u64,
}
pub enum RepositoryInsights {
    Ready { ranked_authors: Vec<AuthorScore> },
}
pub type RepositoryInsightsSummary = Vec<AuthorScore>;
`)
    expect(dtos).toHaveLength(6)
    const rejected = authorRankedAggregates(dtos)
    expect(rejected.length).toBeGreaterThan(0)
    expect(rejected).toEqual([
      'RepositoryInsightsReport.ranked_authors',
      'RepositoryInsightsReport.by_author',
      'RepositoryInsightsReport.metrics',
      'RepositoryInsightsReport.contributor_scores',
      'AuthorProductivityScore',
      'RepositoryInsights.Ready.ranked_authors',
      'RepositoryInsightsSummary.target',
    ])
  })

  it('rejects author score collections in tuple enum payloads', () => {
    const dtos = publicDtos(`
pub enum RepositoryInsights {
    Ready(Vec<AuthorScore>),
}
`)
    expect(dtos.length).toBeGreaterThan(0)
    const rejected = authorRankedAggregates(dtos)
    expect(rejected.length).toBeGreaterThan(0)
    expect(rejected).toContain('RepositoryInsights.Ready.0')
  })

  it('rejects metric fields in person DTOs', () => {
    const dtos = publicDtos('pub struct Contributor { pub commits: u32 }')
    expect(dtos.length).toBeGreaterThanOrEqual(MIN_FIXTURE_DTOS)
    const rejected = authorRankedAggregates(dtos)
    expect(rejected.length).toBeGreaterThan(0)
    expect(rejected).toEqual(['Contributor.commits'])
  })

  it('rejects filter fields containing person metrics', () => {
    const dtos = publicDtos('pub struct RepositoryInsightsQuery { pub author_filter: Vec<AuthorScore> }')
    expect(dtos.length).toBeGreaterThanOrEqual(MIN_FIXTURE_DTOS)
    const rejected = authorRankedAggregates(dtos)
    expect(rejected.length).toBeGreaterThan(0)
    expect(rejected).toEqual(['RepositoryInsightsQuery.author_filter'])
  })

  it('allows commit insight author signatures', () => {
    const dtos = publicDtos('pub struct CommitInsight { pub author: Signature }')
    expect(dtos.length).toBeGreaterThanOrEqual(MIN_FIXTURE_DTOS)
    expect(authorRankedAggregates(dtos)).toEqual([])
  })

  it('rejects per-author counts in filter DTOs', () => {
    const dtos = publicDtos('pub struct AuthorFilter { pub by_author: BTreeMap<String, u64>, pub authors: BTreeMap<String, u64> }')
    expect(dtos.length).toBeGreaterThanOrEqual(MIN_FIXTURE_DTOS)
    const rejected = authorRankedAggregates(dtos)
    expect(rejected.length).toBeGreaterThan(0)
    expect(rejected).toEqual(['AuthorFilter.by_author', 'AuthorFilter.authors'])
  })

  it.each(SYNTAX_CASES)('scans %s', (_, source, expected) => {
    const dtos = publicDtos(source)
    expect(dtos.length).toBeGreaterThanOrEqual(MIN_FIXTURE_DTOS)
    expect(authorRankedAggregates(dtos)).toEqual(expected)
  })

  it('recognizes unit structs', () => {
    const dtos = publicDtos('pub struct Empty;')
    expect(dtos.length).toBeGreaterThan(0)
    expect(dtos.map(dto => dto.name)).toEqual(['Empty'])
  })
})
