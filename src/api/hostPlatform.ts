import { commands } from '@/api/ipcCommands'
import { unwrapIpc } from '@/api/ipcResult'
import type { HostPlatform } from '@/types/generated/bindings'

export async function queryHostPlatform(): Promise<HostPlatform> {
  return unwrapIpc(await commands.getHostPlatform())
}
