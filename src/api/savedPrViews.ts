import { commands } from '@/types/generated/bindings'
import type {
  IpcError,
  PrQuery,
  Result,
  SavedPrViewDto,
  SavedPrViewInput,
  SavedPrViewMatchPreview,
  SavedPrViewPage,
} from '@/types/generated/bindings'

// see NGG-237: single seam for saved PR view IPC so vitest mocks this module
// instead of the generated bindings.
export class SavedPrViewApiError extends Error {
  readonly ipcError: IpcError

  constructor(ipcError: IpcError) {
    super(ipcError.message)
    this.ipcError = ipcError
  }
}

function unwrap<T>(result: Result<T, IpcError>): T {
  if (result.status === 'error') throw new SavedPrViewApiError(result.error)
  return result.data
}

export async function listSavedPrViews(providerAccountId: string): Promise<SavedPrViewPage> {
  return unwrap(await commands.listSavedPrViews(providerAccountId))
}

export async function upsertSavedPrView(
  providerAccountId: string,
  view: SavedPrViewInput,
): Promise<SavedPrViewDto> {
  return unwrap(await commands.upsertSavedPrView(providerAccountId, view))
}

export async function deleteSavedPrView(providerAccountId: string, viewId: string): Promise<void> {
  unwrap(await commands.deleteSavedPrView(providerAccountId, viewId))
}

export async function reorderSavedPrViews(
  providerAccountId: string,
  orderedIds: string[],
): Promise<void> {
  unwrap(await commands.reorderSavedPrViews(providerAccountId, orderedIds))
}

export async function previewSavedPrViewMatches(
  providerAccountId: string,
  filter: PrQuery,
): Promise<SavedPrViewMatchPreview> {
  return unwrap(await commands.previewSavedPrViewMatches(providerAccountId, filter))
}
