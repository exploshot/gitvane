import { ref } from 'vue'

import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { commands } from '@/types/generated/bindings'
import type { SshConfigHost } from '@/types/generated/bindings'

export type SshConfigHostsState = 'idle' | 'loading' | 'loaded' | 'error'

export function useSshConfigHosts() {
  const state = ref<SshConfigHostsState>('idle')
  const hosts = ref<SshConfigHost[]>([])
  const error = ref<string | null>(null)

  async function load(): Promise<void> {
    state.value = 'loading'
    error.value = null
    try {
      const result = await commands.listSshConfigHosts()
      if (result.status === 'error') {
        hosts.value = []
        error.value = result.error.message
        state.value = 'error'
        return
      }
      hosts.value = result.data.hosts
      state.value = 'loaded'
    } catch (reason: unknown) {
      hosts.value = []
      error.value = reason instanceof Error && reason.message.length > 0
        ? reason.message
        : REMOTE_CONNECT_COPY.hostsReadFailed
      state.value = 'error'
    }
  }

  return { state, hosts, error, load }
}
