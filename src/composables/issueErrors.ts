import type { TrackerIssueListFailure, TrackerUnavailableReason } from '@/types/generated/bindings'
import { REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import { PROVIDER_REPOSITORY_UNAVAILABLE_ERROR_CODES, REMOTE_SESSION_UNAVAILABLE_ERROR_CODES } from '@/constants/providerRepositoryErrors'
import {
  REPOSITORY_ISSUES_COPY as copy,
} from '@/constants/repositoryIssues'

export function isUnavailableRepositoryError(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'code' in error
    && typeof error.code === 'string' && PROVIDER_REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)
}

export function isUnavailableRemoteSessionError(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'code' in error
    && typeof error.code === 'string' && REMOTE_SESSION_UNAVAILABLE_ERROR_CODES.has(error.code)
}

export function isRepositoryAuthorizationError(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'code' in error
    && error.code === REPOSITORY_SESSION_ERROR_CODE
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
