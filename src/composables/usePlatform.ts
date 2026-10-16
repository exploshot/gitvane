import { hasInjectionContext, inject } from 'vue'
import type { App, InjectionKey } from 'vue'
import type { HostPlatform } from '@/types/generated/bindings'

const HOST_PLATFORM_KEY: InjectionKey<HostPlatform> = Symbol('hostPlatform')
const HOST_PLATFORM_UNAVAILABLE = 'Host platform was not provided'
let providedPlatform: HostPlatform | null = null

export function provideHostPlatform(app: App, platform: HostPlatform): void {
  providedPlatform = platform
  app.provide(HOST_PLATFORM_KEY, platform)
}

function hostPlatform(): HostPlatform {
  const platform = hasInjectionContext() ? inject(HOST_PLATFORM_KEY, providedPlatform) : providedPlatform
  if (platform === null) throw new Error(HOST_PLATFORM_UNAVAILABLE)
  return platform
}

export function reservesMacOsChromeInset(): boolean {
  return isMacOsPlatform()
}

export function isMacOsPlatform(): boolean {
  return hostPlatform() === 'macos'
}

export function isLinuxPlatform(): boolean {
  return hostPlatform() === 'linux'
}
