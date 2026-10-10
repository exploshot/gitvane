import { PROVIDER_REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/providerRepositoryErrors'

export function classifyProviderRepositoryError(error: unknown): 'unavailable' | 'error' {
  return typeof error === 'object' && error !== null && 'code' in error
    && typeof error.code === 'string' && PROVIDER_REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)
    ? 'unavailable' : 'error'
}
