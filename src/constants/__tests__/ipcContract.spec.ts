import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { expect, it } from 'vitest'

import { IPC_BUSY_ERROR_CODES } from '@/constants/ipcContract'
import { rustTokens, type RustToken } from '@/tests/support/rustSource'

function rustString(token: RustToken): string {
  if (typeof token !== 'string' || !token.startsWith('"')) throw new Error('Expected a Rust string literal')
  return JSON.parse(token) as string
}

function declaredArray(tokens: RustToken[], name: string): RustToken[] {
  const matches: RustToken[][] = []
  function visit(items: RustToken[]): void {
    items.forEach((token, index) => {
      if (token === 'const' && items[index + 1] === name) {
        const equals = items.findIndex((candidate, candidateIndex) => candidateIndex > index && candidate === '=')
        const array = items[equals + 2]
        if (equals < 0 || typeof array !== 'object' || array.open !== '[') throw new Error(`Malformed Rust array ${name}`)
        matches.push(array.children)
      }
      if (typeof token === 'object') visit(token.children)
    })
  }
  visit(tokens)
  if (matches.length !== 1) throw new Error(`Expected one Rust array ${name}, found ${matches.length}`)
  return matches[0]!
}

function declaredString(tokens: RustToken[], name: string): string {
  const index = tokens.findIndex((token, offset) => token === 'const' && tokens[offset + 1] === name)
  if (index < 0) throw new Error(`Missing Rust string ${name}`)
  const equals = tokens.findIndex((token, offset) => offset > index && token === '=')
  if (equals < 0) throw new Error(`Malformed Rust string ${name}`)
  return rustString(tokens[equals + 1]!)
}

it('keeps transient IPC codes equal to backend Busy classifications and excludes refusals', () => {
  const source = readFileSync(resolve(process.cwd(), 'crates/shared-errors/src/code.rs'), 'utf8')
  const tokens = rustTokens(source)
  const macroIndex = tokens.findIndex((token, index) => token === 'define_error_codes' && tokens[index + 1] === '!')
  const body = tokens[macroIndex + 2]
  if (macroIndex < 0 || typeof body !== 'object' || body.open !== '{') throw new Error('Missing error code classification')

  const busy = new Set<string>()
  const refused = new Set<string>()
  let classified = 0
  body.children.forEach((token, index, items) => {
    if (token !== '=' || items[index + 1] !== '>') return
    const codeToken = items[index + 2]
    const errorClass = items[index + 4]
    if (items[index + 3] !== ',' || items[index + 5] !== ',' || typeof codeToken !== 'string'
      || typeof errorClass !== 'string') throw new Error('Malformed Rust error classification')
    const code = codeToken.startsWith('"') ? rustString(codeToken) : declaredString(tokens, codeToken)
    classified += 1
    if (errorClass === 'Busy') busy.add(code)
    if (errorClass === 'Refused') refused.add(code)
  })
  expect(classified).toBeGreaterThan(0)

  const extraCodes = declaredArray(tokens, 'ERROR_CODES')
    .filter(token => typeof token === 'string' && token.startsWith('"')).map(rustString)
  const classTokens = declaredArray(tokens, 'ERROR_CLASSES')
  const extraClasses = classTokens.flatMap((token, index) => token === 'ErrorClass' && classTokens[index + 1] === '::'
    ? [classTokens[index + 2]] : [])
  expect(extraCodes.length).toBeGreaterThan(0)
  expect(extraClasses).toHaveLength(extraCodes.length)
  extraCodes.forEach((code, index) => {
    if (extraClasses[index] === 'Busy') busy.add(code)
    if (extraClasses[index] === 'Refused') refused.add(code)
  })

  const genericBusy = /ErrorClass::Busy\s*=>\s*("[^"]+")/.exec(source)
  if (genericBusy === null) throw new Error('Missing generic Busy code')
  busy.add(rustString(genericBusy[1]!))
  expect(busy.size).toBeGreaterThan(0)
  expect(refused.size).toBeGreaterThan(0)
  expect([...IPC_BUSY_ERROR_CODES].sort()).toEqual([...busy].sort())
  for (const code of refused) expect(IPC_BUSY_ERROR_CODES.has(code), code).toBe(false)
})
