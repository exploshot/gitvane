import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

export const CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS = 250
export const CREDENTIAL_WARNING_EVENT = 'git-credential-warning'
export const CREDENTIAL_WARNING_KEY = 'git-credential-warning'
export const CREDENTIAL_WARNING_LISTENER_KEY = 'git-credential-warning:listener'
export const CREDENTIAL_WARNING_MAX_LENGTH = 2_000
export const CREDENTIAL_FOCUS_RETRY_FAILURE_KEY = 'credential-store:focus-retry'

export const CREDENTIAL_STORE_UNAVAILABLE_CODE = 'credential_store_unavailable'
export const CREDENTIAL_STORE_PENDING_CODE = TRANSIENT_ERROR_CODE.credentialStorePending
export const CREDENTIAL_STORE_LOCKED_CODE = 'credential_store_locked'
export const CREDENTIAL_STORE_DENIED_CODE = 'credential_store_denied'
export const CREDENTIAL_STORE_UNKNOWN_CODE = 'credential_store_unknown'

export const CREDENTIAL_STORE_COPY = {
  warningSource: 'Git credential helper',
  warningUnavailable: 'Git credential helper warnings are unavailable.',
  unavailable: 'Keychain access is waiting for approval.',
  locked: 'Keychain access is locked. Unlock the keychain and retry.',
  denied: 'Keychain access was denied. Allow access and retry.',
  detail: 'Approve access in macOS, then retry.',
  retryAccounts: 'Retry saved accounts',
  openAccountSettings: 'Open account settings',
} as const
