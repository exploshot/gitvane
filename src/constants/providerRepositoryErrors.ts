export const REPOSITORY_UNAVAILABLE_ERROR_CODES: ReadonlySet<string> = new Set([
  'repository_not_found', 'repository_not_in_session', 'repository_path_unavailable',
  'repository_endpoint_unsupported', 'transport_repository_not_found',
])
export const PROVIDER_LINK_RECORD_MISSING_CODE = 'record_not_found'
export const PROVIDER_LINK_PROJECT_MISSING_CODE = 'provider_not_found'
export const PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE = 'provider_repository_identity_changed'
export const PROVIDER_REPOSITORY_UNAVAILABLE_ERROR_CODES: ReadonlySet<string> = new Set([
  ...REPOSITORY_UNAVAILABLE_ERROR_CODES,
  PROVIDER_LINK_RECORD_MISSING_CODE,
  PROVIDER_LINK_PROJECT_MISSING_CODE,
  PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE,
])
export const REMOTE_SESSION_UNAVAILABLE_ERROR_CODES = REPOSITORY_UNAVAILABLE_ERROR_CODES
