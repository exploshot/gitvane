import type { ReviewOrderRules, ReviewRelationKind, ReviewRole, ReviewSignal } from '@/types/generated/bindings'

export const REVIEW_ORDER_RULE_TABLE_VERSION = 1

export const REVIEW_RELATION_KIND_WEIGHTS: Readonly<Record<ReviewRelationKind, number>> = {
  symbolDefUse: 10,
  moduleImport: 8,
  testSubject: 6,
  generatedFrom: 5,
  configConsumer: 4,
  siblingPath: 1,
}

export const REVIEW_ROLE_RANK: Readonly<Record<ReviewRole, number>> = {
  contract: 0,
  core: 1,
  caller: 2,
  test: 3,
  derived: 4,
  isolated: 5,
}

export const REVIEW_SIGNAL_WEIGHTS: Readonly<Record<ReviewSignal, number>> = {
  definesChangedSymbol: 8,
  publicSurface: 7,
  fanOut: 3,
  changeKindRank: 1,
  changedLineBucket: 1,
  isolatedNode: -2,
  testOnly: -5,
  formattingOnly: -12,
  generatedOrLockfile: -12,
}

export const REVIEW_RELATION_KIND_ORDER = Object.keys(REVIEW_RELATION_KIND_WEIGHTS) as readonly ReviewRelationKind[]
export const REVIEW_SIGNAL_ORDER = Object.keys(REVIEW_SIGNAL_WEIGHTS) as readonly ReviewSignal[]

export const REVIEW_ORDER_PRIMARY_SCORE_FLOOR = 12
export const REVIEW_ORDER_SECONDARY_SCORE_FLOOR = 4
export const REVIEW_ORDER_MINIMUM_STACK_FILES = 2
export const REVIEW_ORDER_MAXIMUM_STACK_FILES = 40
export const REVIEW_ORDER_MAXIMUM_SYMBOL_FANOUT = 32

export function defaultReviewOrderRules(): ReviewOrderRules {
  return {
    version: REVIEW_ORDER_RULE_TABLE_VERSION,
    global: {
      relationWeights: REVIEW_RELATION_KIND_ORDER.map((kind) => ({ kind, weight: REVIEW_RELATION_KIND_WEIGHTS[kind] })),
      signalWeights: REVIEW_SIGNAL_ORDER.map((signal) => ({ signal, weight: REVIEW_SIGNAL_WEIGHTS[signal] })),
      derivations: [],
      primaryScoreFloor: REVIEW_ORDER_PRIMARY_SCORE_FLOOR,
      secondaryScoreFloor: REVIEW_ORDER_SECONDARY_SCORE_FLOOR,
      minimumStackFiles: REVIEW_ORDER_MINIMUM_STACK_FILES,
      maximumStackFiles: REVIEW_ORDER_MAXIMUM_STACK_FILES,
      maximumSymbolFanout: REVIEW_ORDER_MAXIMUM_SYMBOL_FANOUT,
    },
    overrides: [],
  }
}
