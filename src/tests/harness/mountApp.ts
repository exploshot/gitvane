import { mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import type { Pinia } from 'pinia'

import App from '@/App.vue'

// jsdom has no real Canvas 2D implementation (see src/tests/harness/README.md);
// existing specs (GcRepositoryView.spec.ts) already stub this one leaf for
// that reason. Everything else - GcTopBar, GcModal, GcRemoteConnectDialog,
// GcWorkspaceTabs, the menus - mounts unstubbed, real.
export const DEFAULT_APP_MOUNT_STUBS = { GcCommitGraphList: true } as const

export interface MountedApp {
  wrapper: VueWrapper
  pinia: Pinia
}

export function mountRealApp(stubs: Record<string, unknown> = DEFAULT_APP_MOUNT_STUBS): MountedApp {
  const pinia = createPinia()
  const wrapper = mount(App, { global: { plugins: [pinia], stubs } })
  return { wrapper, pinia }
}
