import { defaultDependencyInsightSettings } from '@/constants/dependencyInsights'
import {
  REVIEW_ORDER_RULE_TABLE_VERSION,
  REVIEW_SIGNAL_ORDER,
  REVIEW_SIGNAL_WEIGHTS,
  defaultReviewOrderRules,
} from '@/constants/reviewOrder'
import type {
  AppSettings,
  ReviewAnalysis,
  ReviewFile,
  ReviewNodeRanking,
  ReviewSection,
  ReviewSectionTree,
  ReviewStack,
} from '@/types/generated/bindings'

const DIGEST_HEX_LENGTH = 64
const FIXTURE_DIGEST_CHARACTER = 'd'
const FIXTURE_SHARED_PREFIX = 'src/'
const FIXTURE_SCORE = 0

export const REVIEW_ANALYSIS_SCHEMA_VERSION = 'pr-review-analysis/v5'
export const REVIEW_ORDER_RULE_DIGEST = FIXTURE_DIGEST_CHARACTER.repeat(DIGEST_HEX_LENGTH)

type WithOptional<T, K extends keyof T> = Omit<T, K> & Partial<Pick<T, K>>

export type ReviewSectionDraft = WithOptional<ReviewSection, 'ranking' | 'contentAnchor'>
export type ReviewSectionTreeDraft = Omit<ReviewSectionTree, 'sections'> & { sections: readonly ReviewSectionDraft[] }
export type ReviewFileDraft = WithOptional<Omit<ReviewFile, 'sectionTree'>, 'ranking'> & { sectionTree: ReviewSectionTreeDraft | null }
export type ReviewStackDraft = WithOptional<ReviewStack, 'cohesion'>
export type ReviewAnalysisDraft = WithOptional<
  Omit<ReviewAnalysis, 'files' | 'stacks'>,
  'schemaVersion' | 'orderRuleVersion' | 'orderRuleDigest' | 'relations' | 'relationsTruncated'
> & { files: readonly ReviewFileDraft[]; stacks: readonly ReviewStackDraft[] }

export function reviewNodeRanking(overrides: Partial<ReviewNodeRanking> = {}): ReviewNodeRanking {
  return {
    role: 'isolated',
    orderRank: 0,
    orderReason: { kind: 'noRelationEvidence' },
    score: FIXTURE_SCORE,
    scoreBreakdown: REVIEW_SIGNAL_ORDER.map((signal) => ({
      signal,
      value: { kind: 'unavailable' },
      weight: REVIEW_SIGNAL_WEIGHTS[signal],
      contribution: FIXTURE_SCORE,
    })),
    ...overrides,
  }
}

export function reviewSection(draft: ReviewSectionDraft, orderRank = 0): ReviewSection {
  return { contentAnchor: FIXTURE_DIGEST_CHARACTER.repeat(DIGEST_HEX_LENGTH), ...draft, ranking: draft.ranking ?? reviewNodeRanking({ orderRank }) }
}

export function reviewFile(draft: ReviewFileDraft, orderRank = 0): ReviewFile {
  const sectionTree = draft.sectionTree === null
    ? null
    : { ...draft.sectionTree, sections: draft.sectionTree.sections.map((section, index) => reviewSection(section, index)) }
  return { ...draft, sectionTree, ranking: draft.ranking ?? reviewNodeRanking({ orderRank }) }
}

export function reviewStack(draft: ReviewStackDraft): ReviewStack {
  return { ...draft, cohesion: draft.cohesion ?? { kind: 'pathAffinity', sharedPrefix: FIXTURE_SHARED_PREFIX } }
}

export function reviewAnalysis(draft: ReviewAnalysisDraft): ReviewAnalysis {
  return {
    schemaVersion: REVIEW_ANALYSIS_SCHEMA_VERSION,
    orderRuleVersion: REVIEW_ORDER_RULE_TABLE_VERSION,
    orderRuleDigest: REVIEW_ORDER_RULE_DIGEST,
    relations: [],
    relationsTruncated: false,
    ...draft,
    stacks: draft.stacks.map(reviewStack),
    files: draft.files.map((file, index) => reviewFile(file, index)),
  }
}

export function appSettings(overrides: Partial<AppSettings> = {}): AppSettings {
  return {
    general: { restoreSessionOnLaunch: false },
    appearance: { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: 13, scalePercent: 100, contentWidth: 'fluid' },
    diffLayout: 'unified',
    reviewOrder: defaultReviewOrderRules(),
    dependencyInsights: defaultDependencyInsightSettings(),
    branchIntegration: { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: true },
    performance: { graphPageSize: 5000, graphNodeLimit: 200000, refreshIntervalMs: 15000, reconciliationIntervalMs: 60000 }, keyboard: { bindings: {} },
    ...overrides,
  }
}
