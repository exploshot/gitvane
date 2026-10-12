import type { ReviewAnalysisRecovery, ReviewPageRecovery, ReviewFileDiffState } from '@/stores/reviewAnalysis'
import type { ProviderReviewComment, ReviewRepositoryProgress, ReviewAnalysis, ReviewAnalysisManifest, ReviewAnchor, ReviewDensity, ReviewNodeId, ReviewStack, SetReviewDensityRequest, SetReviewNodeExpandedRequest, SetReviewNodesExpandedRequest } from '@/types/generated/bindings'

export interface ReviewConstellationProps {
  analysis: ReviewAnalysis | null
  manifest?: ReviewAnalysisManifest | null
  pageErrors?: Readonly<Record<number, string>>
  pageLoading?: Readonly<Record<number, boolean>>
  pageRecoveries?: Readonly<Record<number, ReviewPageRecovery>>
  density: ReviewDensity
  densityBusy?: boolean
  expandedNodeKeysByStackId?: ReadonlyMap<string, ReadonlySet<string>>
  selectedStackId?: string | null
  loading?: boolean
  progress?: ReviewRepositoryProgress | null
  analyzing?: boolean
  error?: string | null
  recovery?: ReviewAnalysisRecovery | null
  repositoryUnavailable?: boolean
  canRecover?: boolean
  recovering?: boolean
  fileDiffs?: Readonly<Record<string, ReviewFileDiffState>>
  reviewTabId?: string | null
  baseOid?: string | null
  headOid?: string | null
  comments?: readonly ProviderReviewComment[]
  prAuthor?: string
  localAnalysisMode?: boolean
}

export interface ReviewConstellationEvents {
  dependencyDetails: [anchor: HTMLElement | null]
  openFullDiff: [selection: { path: string; anchor: ReviewAnchor | null }]
  selectAnchor: [anchor: ReviewAnchor]
  selectNode: [node: ReviewNodeId]
  requestFileDiffs: [fileIds: readonly string[]]
  setDensity: [request: SetReviewDensityRequest]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  setNodesExpanded: [request: SetReviewNodesExpandedRequest]
  selectStack: [stack: ReviewStack | null]
  analyze: []
  recover: []
  linkRepository: []
  requestOrdinal: [ordinal: number]
}

export type ReviewConstellationEmit = <K extends keyof ReviewConstellationEvents>(event: K, ...args: ReviewConstellationEvents[K]) => void
