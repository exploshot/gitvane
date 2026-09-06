export const SETTINGS_CONTROL_PERCENT = 100

export const SETTINGS_CONTROL_COPY = {
  decrease: (label: string) => `Decrease ${label}`,
  increase: (label: string) => `Increase ${label}`,
} as const
