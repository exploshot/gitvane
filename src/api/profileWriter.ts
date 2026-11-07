import { commands } from '@/api/ipcCommands'
import { unwrapIpc } from '@/api/ipcResult'
import type { ProfileWriterState } from '@/types/generated/bindings'

export async function queryProfileWriterState(): Promise<ProfileWriterState> {
  return unwrapIpc(await commands.getProfileWriterState())
}
