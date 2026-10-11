import { invoke } from '@tauri-apps/api/core'

export async function retryCredentialStore(reload: () => void | Promise<void>): Promise<void> {
  await clearCredentialStoreCooldown()
  await reload()
}

export async function clearCredentialStoreCooldown(): Promise<void> {
  await invoke('retry_credential_store')
}
