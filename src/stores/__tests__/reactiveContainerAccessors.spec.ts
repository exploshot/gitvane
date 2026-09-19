import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'
import * as ts from 'typescript'

const STORES_DIR = dirname(dirname(fileURLToPath(import.meta.url)))
const STORE_FILE_COUNT_FLOOR = 15
const KEYED_ACCESSOR_CANDIDATE_FLOOR = 2
// see NGG-450
const MUTATION_AFTER_INSERT_CANDIDATE_FLOOR = 8

interface ContainerWrite {
  containerText: string
  keyText: string
  rhs: ts.Expression
  pos: number
}

interface ReturnSite {
  expr: ts.Expression
  pos: number
}

interface Offender {
  file: string
  method: string
  detail: string
}

interface Candidate {
  file: string
  method: string
}

interface MutationWrite {
  containerText: string
  keyText: string
  identText: string
  pos: number
}

interface IdentifierUse {
  identText: string
  pos: number
}

function storeSourceFiles(): string[] {
  return readdirSync(STORES_DIR, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith('.ts'))
    .map((entry) => entry.name)
    .sort()
}

function isFunctionLikeNode(node: ts.Node): boolean {
  switch (node.kind) {
    case ts.SyntaxKind.FunctionDeclaration:
    case ts.SyntaxKind.FunctionExpression:
    case ts.SyntaxKind.ArrowFunction:
    case ts.SyntaxKind.MethodDeclaration:
    case ts.SyntaxKind.GetAccessor:
    case ts.SyntaxKind.SetAccessor:
    case ts.SyntaxKind.Constructor:
      return true
    default:
      return false
  }
}

function collect(node: ts.Node, writes: ContainerWrite[], returns: ReturnSite[]): void {
  if (
    ts.isExpressionStatement(node)
    && ts.isBinaryExpression(node.expression)
    && node.expression.operatorToken.kind === ts.SyntaxKind.EqualsToken
    && ts.isElementAccessExpression(node.expression.left)
  ) {
    const containerText = node.expression.left.expression.getText()
    if (containerText.startsWith('this.')) {
      writes.push({
        containerText,
        keyText: node.expression.left.argumentExpression.getText(),
        rhs: node.expression.right,
        pos: node.getStart(),
      })
    }
  }
  if (ts.isReturnStatement(node) && node.expression !== undefined) {
    returns.push({ expr: node.expression, pos: node.getStart() })
  }
  ts.forEachChild(node, (child) => {
    if (!isFunctionLikeNode(child)) collect(child, writes, returns)
  })
}

function collectMutationSignals(node: ts.Node, writes: MutationWrite[], uses: IdentifierUse[]): void {
  if (
    ts.isExpressionStatement(node)
    && ts.isBinaryExpression(node.expression)
    && node.expression.operatorToken.kind === ts.SyntaxKind.EqualsToken
  ) {
    const left = node.expression.left
    const right = node.expression.right
    if (ts.isElementAccessExpression(left) && ts.isIdentifier(right)) {
      writes.push({
        containerText: left.expression.getText(),
        keyText: left.argumentExpression.getText(),
        identText: right.text,
        pos: node.getStart(),
      })
    }
    if (ts.isPropertyAccessExpression(left) && ts.isIdentifier(left.expression)) {
      uses.push({ identText: left.expression.text, pos: node.getStart() })
    }
  }
  if (ts.isCallExpression(node)) {
    for (const argument of node.arguments) {
      if (ts.isIdentifier(argument)) uses.push({ identText: argument.text, pos: argument.getStart() })
    }
  }
  ts.forEachChild(node, (child) => {
    if (!isFunctionLikeNode(child)) collectMutationSignals(child, writes, uses)
  })
}

function hasSingleStringLikeParameter(method: ts.MethodDeclaration): boolean {
  if (method.parameters.length !== 1) return false
  const [param] = method.parameters
  if (!ts.isIdentifier(param.name)) return false
  return param.type === undefined || param.type.getText() === 'string'
}

function auditFile(fileName: string): { candidates: Candidate[]; offenders: Offender[] } {
  const filePath = join(STORES_DIR, fileName)
  const text = readFileSync(filePath, 'utf8')
  const source = ts.createSourceFile(filePath, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)

  const candidates: Candidate[] = []
  const offenders: Offender[] = []

  function visit(node: ts.Node): void {
    if (ts.isMethodDeclaration(node) && node.body !== undefined && hasSingleStringLikeParameter(node)) {
      const body = node.body
      const writes: ContainerWrite[] = []
      const returns: ReturnSite[] = []
      collect(body, writes, returns)

      if (writes.length > 0 && returns.length > 0) {
        const methodName = node.name.getText()
        candidates.push({ file: fileName, method: methodName })

        for (const { expr, pos } of returns) {
          if (!ts.isIdentifier(expr)) continue
          const matchingWrite = writes.find(
            (write) => write.pos < pos && ts.isIdentifier(write.rhs) && write.rhs.text === expr.text,
          )
          if (matchingWrite !== undefined) {
            offenders.push({
              file: fileName,
              method: methodName,
              detail: `returns local '${expr.text}' instead of reading back ${matchingWrite.containerText}[${matchingWrite.keyText}]`,
            })
          }
        }
      }
    }
    ts.forEachChild(node, visit)
  }

  visit(source)
  return { candidates, offenders }
}

function auditFileForMutationAfterInsert(fileName: string): { candidates: Candidate[]; offenders: Offender[] } {
  const filePath = join(STORES_DIR, fileName)
  const text = readFileSync(filePath, 'utf8')
  const source = ts.createSourceFile(filePath, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)

  const candidates: Candidate[] = []
  const offenders: Offender[] = []

  function visit(node: ts.Node): void {
    if (ts.isMethodDeclaration(node) && node.body !== undefined) {
      const body = node.body
      const writes: MutationWrite[] = []
      const uses: IdentifierUse[] = []
      collectMutationSignals(body, writes, uses)

      if (writes.length > 0) {
        const methodName = node.name.getText()
        candidates.push({ file: fileName, method: methodName })

        for (const write of writes) {
          const laterUse = uses.find((use) => use.identText === write.identText && use.pos > write.pos)
          if (laterUse !== undefined) {
            offenders.push({
              file: fileName,
              method: methodName,
              detail: `mutates local '${write.identText}' after inserting it into ${write.containerText}[${write.keyText}] `
                + 'instead of reading the reactive reference back from the container',
            })
          }
        }
      }
    }
    ts.forEachChild(node, visit)
  }

  visit(source)
  return { candidates, offenders }
}

describe('Pinia store keyed-container accessors', () => {
  it('discovers a real, non-trivial population of store source files to audit', () => {
    const files = storeSourceFiles()
    expect(files.length).toBeGreaterThanOrEqual(STORE_FILE_COUNT_FLOOR)
  })

  it('never returns a freshly constructed local instead of the value read back from a reactive container', () => {
    const files = storeSourceFiles()
    const candidates: Candidate[] = []
    const offenders: Offender[] = []

    for (const file of files) {
      const audited = auditFile(file)
      candidates.push(...audited.candidates)
      offenders.push(...audited.offenders)
    }

    expect(candidates.length).toBeGreaterThanOrEqual(KEYED_ACCESSOR_CANDIDATE_FLOOR)
    expect(offenders).toEqual([])
  })
})

describe('Pinia store mutate-after-insert accessors', () => {
  it('discovers a real, non-trivial population of mutate-after-insert candidates to audit', () => {
    const files = storeSourceFiles()
    const candidates: Candidate[] = []

    for (const file of files) {
      candidates.push(...auditFileForMutationAfterInsert(file).candidates)
    }

    expect(candidates.length).toBeGreaterThanOrEqual(MUTATION_AFTER_INSERT_CANDIDATE_FLOOR)
  })

  it('never mutates a freshly inserted local instead of reading the reactive reference back from the container', () => {
    const files = storeSourceFiles()
    const offenders: Offender[] = []

    for (const file of files) {
      offenders.push(...auditFileForMutationAfterInsert(file).offenders)
    }

    expect(offenders).toEqual([])
  })
})
