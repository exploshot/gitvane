import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  LocalAgentReviewAvailability,
  LocalAgentReviewListOutcome,
  LocalAgentReviewOutcome,
  LocalAgentReviewReport,
  LocalAgentSuggestion,
  LocalAgentSuggestionOutcome,
} from '@/types/generated/bindings'

export type AgentReviewUnavailable = LocalAgentReviewAvailability
export type { LocalAgentReviewReport, LocalAgentSuggestion }

export class LocalAgentReviewApiError extends IpcApiError {}

export interface LocalAgentReviewIdentity {
  repositoryPath: string
  localPullRequestId: string
}

export async function getLocalAgentReviewCapability(): Promise<boolean> {
  return unwrapIpc(await commands.getLocalAgentReviewCapability(), LocalAgentReviewApiError)
}

export async function startLocalAgentReview(identity: LocalAgentReviewIdentity, expectedRevisionOid: string): Promise<LocalAgentReviewOutcome> {
  return unwrapIpc(await commands.startLocalAgentReview({ ...identity, expectedRevisionOid }), LocalAgentReviewApiError)
}

export async function listLocalAgentReviews(identity: LocalAgentReviewIdentity): Promise<LocalAgentReviewListOutcome> {
  return unwrapIpc(await commands.listLocalAgentReviews(identity), LocalAgentReviewApiError)
}

export async function settleLocalAgentSuggestion(
  identity: LocalAgentReviewIdentity, expectedRevisionOid: string, suggestionId: string, accept: boolean,
): Promise<LocalAgentSuggestionOutcome> {
  return unwrapIpc(await commands.settleLocalAgentSuggestion({ ...identity, expectedRevisionOid, suggestionId, accept }), LocalAgentReviewApiError)
}
