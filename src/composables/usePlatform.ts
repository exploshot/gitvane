import { MACOS_PLATFORM_TOKENS } from '@/constants/shell'

const EMPTY_PLATFORM_LENGTH = 0

function hostPlatform(): string | undefined {
  const platform = import.meta.env.TAURI_ENV_PLATFORM
  if (platform === undefined || platform.length === EMPTY_PLATFORM_LENGTH) return undefined
  return platform.toLowerCase()
}

export function reservesMacOsChromeInset(): boolean {
  return isMacOsPlatform()
}

export function isMacOsPlatform(): boolean {
  const platform = hostPlatform()
  return platform !== undefined && MACOS_PLATFORM_TOKENS.includes(platform)
}

export function isLinuxPlatform(): boolean {
  return hostPlatform() === 'linux'
}
