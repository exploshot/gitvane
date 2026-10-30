import {
  CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE,
  CREDENTIAL_STORE_SERVICE_MISSING_CODE, CREDENTIAL_STORE_UNRECOGNISED_CODE,
} from '@/constants/credentialStore'

export const CREDENTIAL_CAUSES = {
  credentialLocked: { code: CREDENTIAL_STORE_LOCKED_CODE, text: CREDENTIAL_STORE_COPY.locked, label: CREDENTIAL_STORE_COPY.retryAccounts },
  credentialDenied: { code: CREDENTIAL_STORE_DENIED_CODE, text: CREDENTIAL_STORE_COPY.denied, label: CREDENTIAL_STORE_COPY.retryAccounts },
  credentialServiceMissing: { code: CREDENTIAL_STORE_SERVICE_MISSING_CODE, text: CREDENTIAL_STORE_COPY.serviceMissing,
    label: CREDENTIAL_STORE_COPY.reconnect },
  credentialUnrecognised: { code: CREDENTIAL_STORE_UNRECOGNISED_CODE, text: CREDENTIAL_STORE_COPY.unrecognised,
    label: CREDENTIAL_STORE_COPY.retryAccounts },
} as const

export type CredentialCauseKind = keyof typeof CREDENTIAL_CAUSES
export type CredentialCause = (typeof CREDENTIAL_CAUSES)[CredentialCauseKind]

export const CREDENTIAL_CAUSE_KINDS = Object.keys(CREDENTIAL_CAUSES) as CredentialCauseKind[]

export function credentialCauseForCode(code: string | undefined): CredentialCause | null {
  return CREDENTIAL_CAUSE_KINDS.map(kind => CREDENTIAL_CAUSES[kind]).find(cause => cause.code === code) ?? null
}
