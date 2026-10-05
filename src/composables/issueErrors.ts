import type { IpcError, TrackerIssueListFailure, TrackerUnavailableReason } from '@/types/generated/bindings'
import { REPOSITORY_ISSUES_COPY as copy, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryIssues'

export function isUnavailableRepositoryError(error: IpcError): boolean {
  return REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)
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
