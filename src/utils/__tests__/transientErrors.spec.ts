import { expect, it } from 'vitest'

import { toIpcError } from '@/utils/ipcError'
import { isCredentialPending, isRepositoryChangeCode, isRetryableTransient,
  isSchedulerSaturated, isTransientBusy, TRANSIENT_BUSY_CODES, TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

it('classifies every retryable code through the shared typed boundary', () => {
  const codes = [TRANSIENT_ERROR_CODE.repositoryIdentityChanged,
    TRANSIENT_ERROR_CODE.repositoryMetadataChanged, TRANSIENT_ERROR_CODE.credentialStorePending,
    ...TRANSIENT_BUSY_CODES]
  expect(codes.length).toBeGreaterThan(5)
  for (const code of codes) {
    const error = { code, message: 'Retry the request.' }
    expect(isRetryableTransient(error)).toBe(true)
    expect(toIpcError(error, 'Unknown failure').code).toBe(code)
    expect(toIpcError({ ipcError: error }, 'Unknown failure')).toEqual(error)
  }
  expect(isRepositoryChangeCode(TRANSIENT_ERROR_CODE.repositoryMetadataChanged)).toBe(true)
  expect(isCredentialPending({ code: TRANSIENT_ERROR_CODE.credentialStorePending })).toBe(true)
  expect(isSchedulerSaturated({ code: TRANSIENT_ERROR_CODE.schedulerSaturated })).toBe(true)
  expect(isTransientBusy({ code: TRANSIENT_ERROR_CODE.repositoryScopeBusy })).toBe(true)
  expect(isRetryableTransient({ code: 'validation' })).toBe(false)
})
