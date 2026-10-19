import { defineStore } from 'pinia'
import { invoke } from '@tauri-apps/api/core'
import { SIGNING_COPY, SIGNING_KEYS } from '@/constants/settings'
import { useMessagesStore } from '@/stores/messages'

export type SigningFormat = 'openpgp' | 'ssh' | 'x509'
export interface SigningValues {
  format: SigningFormat
  key: string | null
  commitSign: boolean
  tagSign: boolean
  gpgProgram: string | null
  sshProgram: string | null
}
export interface SourcedSigningValue { value: string | null; level: string | null }
export interface EffectiveSigningValues {
  format: SourcedSigningValue
  key: SourcedSigningValue
  commitSign: SourcedSigningValue
  tagSign: SourcedSigningValue
  gpgProgram: SourcedSigningValue
  sshProgram: SourcedSigningValue
}
export interface SigningSettings { global: SigningValues; effective: EffectiveSigningValues | null }

export const useSigningStore = defineStore('signing', {
  state: () => ({ value: null as SigningSettings | null, loading: false, saving: false }),
  actions: {
    async load(repoPath: string | null): Promise<void> {
      this.loading = true
      try {
        this.value = await invoke<SigningSettings>('get_signing_settings', { repoPath })
        useMessagesStore().dismissKey(JSON.stringify([SIGNING_KEYS.load, repoPath]))
      } catch (reason) {
        useMessagesStore().add({ key: JSON.stringify([SIGNING_KEYS.load, repoPath]), severity: 'error', source: SIGNING_COPY.group,
          text: SIGNING_COPY.loadFailed, detail: String(reason) })
      } finally { this.loading = false }
    },
    async set(key: string, value: string, repoPath: string | null): Promise<boolean> {
      this.saving = true
      try {
        await invoke('set_global_signing_value', { key, value })
        useMessagesStore().dismissKey(JSON.stringify([SIGNING_KEYS.save, key]))
        await this.load(repoPath)
        return true
      } catch (reason) {
        useMessagesStore().add({ key: JSON.stringify([SIGNING_KEYS.save, key]), severity: 'error', source: SIGNING_COPY.group,
          text: SIGNING_COPY.saveFailed, detail: String(reason) })
        return false
      } finally { this.saving = false }
    },
  },
})
