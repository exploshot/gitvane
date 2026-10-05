import type { TrackerIssueListFailure, TrackerUnavailableReason } from '@/types/generated/bindings'
import { REPOSITORY_ISSUES_COPY as copy } from '@/constants/repositoryIssues'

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
