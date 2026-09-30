import { SavedPrViewApiError } from '@/api/savedPrViews'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'

export function savedPrViewErrorMessage(reason: unknown, fallback: string): string {
  if (reason instanceof SavedPrViewApiError && reason.ipcError.code === 'authentication') {
    return SAVED_PR_VIEW_COPY.authenticationFailed
  }
  return fallback
}
