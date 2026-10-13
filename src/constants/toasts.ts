export const TOAST_COPY = { dismiss: 'Dismiss notification', details: 'Technical details', actionFailed: 'The action could not be completed. Please try again.', recovered: 'Workspace view storage recovered.' } as const
export const TOAST_SUCCESS_MS = 5000
export const TOAST_NOTICE_MS = 5000
export const TOAST_ERROR_MS = 10000
export const TOAST_DURATION_MS = { error: TOAST_ERROR_MS, warning: TOAST_NOTICE_MS, success: TOAST_SUCCESS_MS } as const
export const TOAST_VISIBLE_LIMIT = 3
export const TOAST_LIMIT = 20
