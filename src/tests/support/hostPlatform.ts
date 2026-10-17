import { createApp } from 'vue'
import { provideHostPlatform } from '@/composables/usePlatform'
import type { HostPlatform } from '@/types/generated/bindings'

export function setTestHostPlatform(platform: HostPlatform): void {
  provideHostPlatform(createApp({}), platform)
}
