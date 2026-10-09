import type { TrackerIssueListFailure, TrackerUnavailableReason } from '@/types/generated/bindings'
import {
  ISSUE_INTAKE_UNAVAILABLE_ERROR_CODES,
  REMOTE_SESSION_UNAVAILABLE_ERROR_CODES,
  REPOSITORY_ISSUES_COPY as copy,
  REPOSITORY_UNAVAILABLE_ERROR_CODES,
} from '@/constants/repositoryIssues'

export function classifyIssueIntakeError(error: unknown): 'unavailable' | 'error' {
  return typeof error === 'object' && error !== null && 'code' in error
    && typeof error.code === 'string' && ISSUE_INTAKE_UNAVAILABLE_ERROR_CODES.has(error.code)
    ? 'unavailable' : 'error'
}

export function isUnavailableRepositoryError(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'code' in error
    && typeof error.code === 'string' && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)
}

export function isUnavailableRemoteSessionError(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'code' in error
    && typeof error.code === 'string' && REMOTE_SESSION_UNAVAILABLE_ERROR_CODES.has(error.code)
}

export function trackerFailureDetail(reason: TrackerIssueListFailure | TrackerUnavailableReason): string {
  if (typeof reason === 'object') {
    return 'invalidResponseField' in reason
      ? copy.invalidResponseField(reason.invalidResponseField.fieldPath)
      : copy.rateLimited
  }
  switch (reason) {
    case 'signInRequired': return copy.signInRequired
    case 'permissionDenied': return copy.permissionDenied
    case 'network': return copy.network
    case 'invalidResponse': return copy.invalidResponse
    case 'connectionUnavailable': return copy.connectionUnavailable
  }
  return copy.invalidResponse
}
