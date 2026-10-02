import ts from 'typescript'
import { describe, expect, it } from 'vitest'

import { isByte, isByteArray, isRecord } from '@/composables/validation'
import { MAX_BYTE } from '@/constants/diff'

describe('shared payload guards', () => {
  it('rejects arrays as records', () => {
    expect(isRecord({ key: 'value' })).toBe(true)
    expect(isRecord([])).toBe(false)
    expect(isRecord(null)).toBe(false)
  })

  it('accepts only integer bytes and byte arrays', () => {
    expect(isByte(0)).toBe(true)
    expect(isByte(MAX_BYTE)).toBe(true)
    expect(isByte(MAX_BYTE + 1)).toBe(false)
    expect(isByte(0.5)).toBe(false)
    expect(isByteArray([0, MAX_BYTE])).toBe(true)
    expect(isByteArray([0, -1])).toBe(false)
  })

  it('uses one record guard across the reviewed modules', () => {
    const composables = import.meta.glob<string>('/src/composables/*.ts', { query: '?raw', import: 'default', eager: true })
    const stores = import.meta.glob<string>('/src/stores/*.ts', { query: '?raw', import: 'default', eager: true })
    const sources = Object.entries({ ...composables, ...stores })
      .filter(([path]) => !path.endsWith('/validation.ts'))
    expect(sources.length).toBeGreaterThan(100)
    const localGuards = sources.flatMap(([path, source]) => {
      const file = ts.createSourceFile(path, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
      return file.statements.flatMap((statement) => {
        if (ts.isFunctionDeclaration(statement) && statement.name !== undefined
          && (statement.name.text === 'isRecord' || statement.name.text === 'record')
          && statement.type !== undefined && ts.isTypePredicateNode(statement.type)) return [path]
        if (!ts.isVariableStatement(statement)) return []
        return statement.declarationList.declarations.flatMap((declaration) => {
          if (!ts.isIdentifier(declaration.name) || (declaration.name.text !== 'isRecord' && declaration.name.text !== 'record')
            || declaration.initializer === undefined || !ts.isArrowFunction(declaration.initializer)
            || declaration.initializer.type === undefined || !ts.isTypePredicateNode(declaration.initializer.type)) return []
          return [path]
        })
      })
    })
    expect(localGuards).toEqual([])
  })

  it('keeps production composables and stores free of non-ticket comments', () => {
    const composables = import.meta.glob<string>('/src/composables/*.ts', { query: '?raw', import: 'default', eager: true })
    const stores = import.meta.glob<string>('/src/stores/*.ts', { query: '?raw', import: 'default', eager: true })
    const sources = Object.entries({ ...composables, ...stores })
      .filter(([path]) => !path.endsWith('/validation.ts'))
    expect(sources.length).toBeGreaterThan(100)
    let commentPopulation = 0
    const nonTicketComments = sources.flatMap(([path, source]) => {
      const file = ts.createSourceFile(path, source, ts.ScriptTarget.Latest, true)
      const ranges = new Map<number, ts.CommentRange>()
      const collect = (found: ts.CommentRange[] | undefined) => found?.forEach((range) => ranges.set(range.pos, range))
      const visit = (node: ts.Node) => {
        if (ts.isJSDoc(node)) return
        const children = node.getChildren(file)
        if (children.length === 0) {
          collect(ts.getLeadingCommentRanges(source, node.getFullStart()))
          collect(ts.getTrailingCommentRanges(source, node.getEnd()))
        }
        children.forEach(visit)
      }
      visit(file)
      const comments = [...ranges.values()]
        .sort((left, right) => left.pos - right.pos)
        .map((range) => ({ start: range.pos, end: range.end, text: source.slice(range.pos, range.end) }))
      const findings: string[] = []
      let group = ''
      let previousEnd = -1
      const recordGroup = () => {
        if (group.length === 0) return
        commentPopulation += 1
        if (!/\bNGG-\d+\b/.test(group)) findings.push(path)
      }
      comments.forEach((comment) => {
        if (previousEnd >= 0 && !/^\r?\n[ \t]*$/.test(source.slice(previousEnd, comment.start))) {
          recordGroup()
          group = ''
        }
        group += comment.text
        previousEnd = comment.end
      })
      recordGroup()
      return findings
    })
    expect(commentPopulation).toBeGreaterThan(0)
    expect(nonTicketComments).toEqual([])
  })
})
