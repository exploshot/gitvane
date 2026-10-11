export const CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS = 250

export const CREDENTIAL_STORE_UNAVAILABLE_CODE = 'credential_store_unavailable'

export const CREDENTIAL_STORE_COPY = {
  unavailable: 'Keychain access is waiting for approval.',
  detail: 'Approve access in macOS, then retry.',
  retryAccounts: 'Retry saved accounts',
  openAccountSettings: 'Open account settings',
} as const
