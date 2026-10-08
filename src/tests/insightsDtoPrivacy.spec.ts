import { readFileSync, readdirSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { rustTokens } from '@/tests/support/rustSource'
import type { RustToken } from '@/tests/support/rustSource'

const DTO_DIRECTORY = resolve('crates/shared-types/src')
const MIN_INSIGHTS_MODULES = 1
const MIN_INSIGHTS_DTOS = 10
const PERSON = '(?:author|contributor|person)'
const METRIC = '(?:rank|score|productivity|activity|stat|contribution|count|churn|commit|leaderboard|metric|chart|aggregate|summary|total)'
const PERSON_METRIC = new RegExp(`${PERSON}.*${METRIC}|${METRIC}.*${PERSON}`, 'i')
const PERSON_FIELD = new RegExp(PERSON, 'i')
const PERSON_FILTER = new RegExp(`^(?=.*${PERSON}).*filters?$`, 'i')
const COLLECTION_TYPES = new Set(['Vec', 'BTreeMap', 'HashMap', 'IndexMap', 'BTreeSet', 'HashSet'])

type Dto = { name: string; fields: Array<{ name: string; type: RustToken[] }> }

function namedFields(tokens: RustToken[], visibilityRequired: boolean): Dto['fields'] {
  const fields: Dto['fields'] = []
  for (let index = 0; index < tokens.length; index++) {
    const offset = visibilityRequired ? 1 : 0
    if (visibilityRequired && tokens[index] !== 'pub') continue
    const name = tokens[index + offset]
    if (typeof name !== 'string' || tokens[index + offset + 1] !== ':') continue
    const type: RustToken[] = []
    let genericDepth = 0
    for (index += offset + 2; index < tokens.length; index++) {
      const token = tokens[index]
      if (token === '<') genericDepth++
      if (token === '>') genericDepth--
      if (token === ',' && genericDepth === 0) break
      if (token !== undefined) type.push(token)
    }
    fields.push({ name, type })
  }
  return fields
}

function enumFields(tokens: RustToken[]): Dto['fields'] {
  const fields: Dto['fields'] = []
  for (let index = 0; index < tokens.length; index++) {
    const variant = tokens[index]
    const payload = tokens[index + 1]
    if (typeof variant !== 'string' || typeof payload !== 'object') continue
    if (payload.open === '{') {
      fields.push(...namedFields(payload.children, false).map(field => ({
        ...field,
        name: `${variant}.${field.name}`,
      })))
    }
    if (payload.open === '(') {
      let tupleIndex = 0
      let tupleType: RustToken[] = []
      let genericDepth = 0
      for (const token of [...payload.children, ',']) {
        if (token === '<') genericDepth++
        if (token === '>') genericDepth--
        if (token === ',' && genericDepth === 0) {
          if (tupleType.length > 0) fields.push({ name: `${variant}.${tupleIndex++}`, type: tupleType })
          tupleType = []
        } else {
          tupleType.push(token)
        }
      }
    }
  }
  return fields
}

function publicDtos(source: string): Dto[] {
  const tokens = rustTokens(source)
  const dtos: Dto[] = []
  for (let index = 0; index < tokens.length; index++) {
    const kind = tokens[index + 1]
    if (tokens[index] !== 'pub' || (kind !== 'struct' && kind !== 'enum' && kind !== 'type')) continue
    const name = tokens[index + 2]
    const body = tokens[index + 3]
    if (typeof name !== 'string') throw new Error('Unreadable insights DTO name')
    if (kind === 'type') {
      const equals = tokens.indexOf('=', index + 3)
      const target: RustToken[] = []
      for (let targetIndex = equals + 1; equals >= 0 && targetIndex < tokens.length; targetIndex++) {
        if (tokens[targetIndex] === ';') break
        const token = tokens[targetIndex]
        if (token !== undefined) target.push(token)
      }
      dtos.push({ name, fields: [{ name: 'target', type: target }] })
      continue
    }
    const fields = typeof body === 'object' && body.open === '{'
      ? kind === 'struct' ? namedFields(body.children, true) : enumFields(body.children)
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
      const collection = field.type.some(token => typeof token === 'string' && COLLECTION_TYPES.has(token))
      const type = field.type.filter((token): token is string => typeof token === 'string').join('')
      if (!PERSON_FILTER.test(field.name) && (PERSON_METRIC.test(field.name)
        || (collection && PERSON_FIELD.test(field.name) && !filterDto) || PERSON_METRIC.test(type)
        || (!filterDto && collection && PERSON_FIELD.test(type)))) {
        rejected.push(`${name}.${field.name}`)
      }
    }
    return rejected
  })
}

describe('insights DTO privacy', () => {
  it('keeps author-ranked aggregates out of insights DTOs', () => {
    const files = readdirSync(DTO_DIRECTORY).filter(name => name.endsWith('insights.rs'))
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
})
