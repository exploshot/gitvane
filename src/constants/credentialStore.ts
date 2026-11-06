import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

export const CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS = 250
export const CREDENTIAL_WARNING_EVENT = 'git-credential-warning'
export const CREDENTIAL_WARNING_KEY = 'git-credential-warning'
export const CREDENTIAL_WARNING_LISTENER_KEY = 'git-credential-warning:listener'
export const CREDENTIAL_WARNING_MAX_LENGTH = 2_000
export const CREDENTIAL_FOCUS_RETRY_FAILURE_KEY = 'credential-store:focus-retry'
export const CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS = 12

export const CREDENTIAL_STORE_UNAVAILABLE_CODE = 'credential_store_unavailable'
export const CREDENTIAL_STORE_PENDING_CODE = TRANSIENT_ERROR_CODE.credentialStorePending
export const CREDENTIAL_STORE_BUSY_CODE = TRANSIENT_ERROR_CODE.credentialStoreBusy
export const CREDENTIAL_STORE_LOCKED_CODE = 'credential_store_locked'
export const CREDENTIAL_STORE_DENIED_CODE = 'credential_store_denied'
export const CREDENTIAL_STORE_UNKNOWN_CODE = 'credential_store_unknown'
export const CREDENTIAL_STORE_SERVICE_MISSING_CODE = 'credential_store_service_missing'
export const CREDENTIAL_STORE_UNRECOGNISED_CODE = 'credential_store_unrecognised'
export const CREDENTIAL_STORE_CAUSE_KEY_PREFIX = 'provider-account:credential-cause:'

export const CREDENTIAL_STORE_COPY = {
  warningSource: 'Git credential helper',
  warningUnavailable: 'Git credential helper warnings are unavailable.',
  unavailable: 'Keychain access is waiting for approval.',
  busy: 'The keychain is responding slowly. Retrying automatically.',
  busyExhausted: 'The keychain is still responding slowly. Automatic retries stopped. Retry saved accounts.',
  locked: 'Keychain access is locked. Unlock the keychain and retry.',
  denied: 'Keychain access was denied. Allow access and retry.',
  serviceMissing: 'No credential service is running. Start a Secret Service provider such as GNOME Keyring or KWallet, then reconnect.',
  unrecognised: 'The credential service failed for an unrecognised reason. Retry saved accounts.',
  affectedAccounts: 'Affected accounts: ',
  reconnect: 'Reconnect to credential service',
  detail: 'Approve access in macOS, then retry.',
  retryAccounts: 'Retry saved accounts',
  openAccountSettings: 'Open account settings',
} as const
