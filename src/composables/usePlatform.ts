import { MACOS_PLATFORM_TOKENS, UNKNOWN_HOST_RESERVES_CHROME_INSET } from '@/constants/shell'

const EMPTY_PLATFORM_LENGTH = 0

function isMacOsToken(platform: string): boolean {
  return MACOS_PLATFORM_TOKENS.includes(platform.toLowerCase())
}

function definedPlatform(platform: string | undefined): string | undefined {
  if (platform === undefined || platform.length === EMPTY_PLATFORM_LENGTH) return undefined
  return platform
}

function runtimePlatform(): string | undefined {
  if (typeof navigator === 'undefined') return undefined
  return definedPlatform(navigator.userAgentData?.platform)
}

function buildPlatform(): string | undefined {
  return definedPlatform(import.meta.env.TAURI_ENV_PLATFORM)
}

export function reservesMacOsChromeInset(): boolean {
  const runtime = runtimePlatform()
  if (runtime !== undefined) return isMacOsToken(runtime)
  const build = buildPlatform()
  if (build !== undefined) return isMacOsToken(build)
  return UNKNOWN_HOST_RESERVES_CHROME_INSET
}

export function isMacOsPlatform(): boolean {
  const platform = runtimePlatform() ?? buildPlatform()
  return platform !== undefined && isMacOsToken(platform)
}
