import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

import {
  REVIEW_ORDER_MAXIMUM_STACK_FILES,
  REVIEW_ORDER_MAXIMUM_SYMBOL_FANOUT,
  REVIEW_ORDER_MINIMUM_STACK_FILES,
  REVIEW_ORDER_PRIMARY_SCORE_FLOOR,
  REVIEW_ORDER_RULE_TABLE_VERSION,
  REVIEW_ORDER_SECONDARY_SCORE_FLOOR,
  REVIEW_RELATION_KIND_ORDER,
  REVIEW_RELATION_KIND_WEIGHTS,
  REVIEW_SIGNAL_ORDER,
  REVIEW_SIGNAL_WEIGHTS,
  defaultReviewOrderRules,
} from '@/constants/reviewOrder'
import { camelCasedRustEnumVariants } from '@/tests/support/rustEnumVariants'

const ROOT = process.cwd()
const RULES_PATH = 'crates/shared-types/src/review_order.rs'
const RUST_SOURCE = readFileSync(resolve(ROOT, RULES_PATH), 'utf8')

function blockFrom(source: string, searchFrom: number): string {
  const open = source.indexOf('{', searchFrom)
  if (open === -1) throw new Error(`NGG-323: ${RULES_PATH} has no block at offset ${searchFrom}`)
  let depth = 0
  for (let offset = open; offset < source.length; offset += 1) {
    if (source[offset] === '{') depth += 1
    else if (source[offset] === '}') {
      depth -= 1
      if (depth === 0) return source.slice(open + 1, offset)
    }
  }
  throw new Error(`NGG-323: ${RULES_PATH} has an unterminated block at offset ${open}`)
}

function camelCased(variant: string): string {
  return variant.charAt(0).toLowerCase() + variant.slice(1)
}

function canonicalOrder(constantName: string): string[] {
  const declaration = new RegExp(`\\bpub const ${constantName}\\s*:`).exec(RUST_SOURCE)
  if (declaration === null) throw new Error(`NGG-323: ${constantName} was not declared in ${RULES_PATH}`)
  const start = RUST_SOURCE.indexOf('=', declaration.index)
  if (start === -1) throw new Error(`NGG-323: ${constantName} has no initializer`)
  const open = RUST_SOURCE.indexOf('[', start)
  const close = RUST_SOURCE.indexOf('];', open)
  if (open === -1 || close === -1) throw new Error(`NGG-323: ${constantName} is not an array literal`)
  const variants = [...RUST_SOURCE.slice(open, close).matchAll(/::([A-Z][A-Za-z0-9]*)/g)].map((entry) => camelCased(entry[1]))
  if (variants.length === 0) throw new Error(`NGG-323: ${constantName} lists no variants`)
  return variants
}

function defaultWeights(typeName: string): Map<string, number> {
  const declaration = new RegExp(`\\bimpl\\s+${typeName}\\s*\\{`).exec(RUST_SOURCE)
  if (declaration === null) throw new Error(`NGG-323: impl ${typeName} was not declared in ${RULES_PATH}`)
  const body = blockFrom(RUST_SOURCE, declaration.index)
  const method = /\bfn\s+default_weight\b/.exec(body)
  if (method === null) throw new Error(`NGG-323: ${typeName}::default_weight was not declared`)
  const tail = body.slice(method.index)
  const selector = /\bmatch\s+self\b/.exec(tail)
  if (selector === null) throw new Error(`NGG-323: ${typeName}::default_weight does not match on self`)
  const arms = blockFrom(tail, selector.index)
  const weights = new Map<string, number>()
  for (const arm of arms.matchAll(/Self::([A-Z][A-Za-z0-9]*)\s*=>\s*(-?\d+)\s*,/g)) {
    weights.set(camelCased(arm[1]), Number(arm[2]))
  }
  if (weights.size === 0) throw new Error(`NGG-323: ${typeName}::default_weight declares no arms`)
  return weights
}

function rustConstant(constantName: string): number {
  const declaration = new RegExp(`\\bpub const ${constantName}\\s*:\\s*[A-Za-z0-9_]+\\s*=\\s*(-?\\d+)\\s*;`).exec(RUST_SOURCE)
  if (declaration === null) throw new Error(`NGG-323: ${constantName} was not declared in ${RULES_PATH}`)
  return Number(declaration[1])
}

describe('review order defaults mirror the Rust rule table', () => {
  it('lists every relation kind in the canonical Rust order', () => {
    const variants = camelCasedRustEnumVariants(RUST_SOURCE, 'ReviewRelationKind')
    expect(variants.length).toBeGreaterThan(0)
    const canonical = canonicalOrder('REVIEW_RELATION_KINDS')
    expect([...canonical].sort()).toEqual([...variants].sort())
    expect(REVIEW_RELATION_KIND_ORDER).toEqual(canonical)
  })

  it('lists every scoring signal in the canonical Rust order', () => {
    const variants = camelCasedRustEnumVariants(RUST_SOURCE, 'ReviewSignal')
    expect(variants.length).toBeGreaterThan(0)
    const canonical = canonicalOrder('REVIEW_SIGNALS')
    expect([...canonical].sort()).toEqual([...variants].sort())
    expect(REVIEW_SIGNAL_ORDER).toEqual(canonical)
  })

  it('carries the Rust default weight of every relation kind and signal', () => {
    const relationWeights = defaultWeights('ReviewRelationKind')
    const signalWeights = defaultWeights('ReviewSignal')
    expect(relationWeights.size).toBe(REVIEW_RELATION_KIND_ORDER.length)
    expect(signalWeights.size).toBe(REVIEW_SIGNAL_ORDER.length)
    for (const kind of REVIEW_RELATION_KIND_ORDER) expect(REVIEW_RELATION_KIND_WEIGHTS[kind]).toBe(relationWeights.get(kind))
    for (const signal of REVIEW_SIGNAL_ORDER) expect(REVIEW_SIGNAL_WEIGHTS[signal]).toBe(signalWeights.get(signal))
  })

  it('carries the Rust table version, score floors and stack bounds', () => {
    expect(REVIEW_ORDER_RULE_TABLE_VERSION).toBe(rustConstant('REVIEW_ORDER_RULE_TABLE_VERSION'))
    expect(REVIEW_ORDER_PRIMARY_SCORE_FLOOR).toBe(rustConstant('DEFAULT_PRIMARY_SCORE_FLOOR'))
    expect(REVIEW_ORDER_SECONDARY_SCORE_FLOOR).toBe(rustConstant('DEFAULT_SECONDARY_SCORE_FLOOR'))
    expect(REVIEW_ORDER_MINIMUM_STACK_FILES).toBe(rustConstant('DEFAULT_MIN_STACK_FILES'))
    expect(REVIEW_ORDER_MAXIMUM_STACK_FILES).toBe(rustConstant('DEFAULT_MAX_STACK_FILES'))
    expect(REVIEW_ORDER_MAXIMUM_SYMBOL_FANOUT).toBe(rustConstant('DEFAULT_MAX_SYMBOL_FANOUT'))
  })

  it('builds a rule table with no overrides and no derivations', () => {
    const rules = defaultReviewOrderRules()
    expect(rules.global.relationWeights.map((entry) => entry.kind)).toEqual(REVIEW_RELATION_KIND_ORDER)
    expect(rules.global.signalWeights.map((entry) => entry.signal)).toEqual(REVIEW_SIGNAL_ORDER)
    expect(rules.global.derivations).toEqual([])
    expect(rules.overrides).toEqual([])
  })
})
