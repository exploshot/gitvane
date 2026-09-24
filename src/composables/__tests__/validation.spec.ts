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
})
