import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  PrQuery,
  SavedPrViewDto,
  SavedPrViewInput,
  SavedPrViewMatchPreview,
  SavedPrViewPage,
  SavedPrViewResults,
} from '@/types/generated/bindings'

// see NGG-237: single seam for saved PR view IPC so vitest mocks this module
// instead of the generated bindings.
export class SavedPrViewApiError extends IpcApiError {}

export async function listSavedPrViews(providerAccountId: string): Promise<SavedPrViewPage> {
  return unwrapIpc(await commands.listSavedPrViews(providerAccountId), SavedPrViewApiError)
}

export async function upsertSavedPrView(
  providerAccountId: string,
  view: SavedPrViewInput,
): Promise<SavedPrViewDto> {
  return unwrapIpc(await commands.upsertSavedPrView(providerAccountId, view), SavedPrViewApiError)
}

export async function deleteSavedPrView(providerAccountId: string, viewId: string): Promise<void> {
  unwrapIpc(await commands.deleteSavedPrView(providerAccountId, viewId), SavedPrViewApiError)
}

export async function reorderSavedPrViews(
  providerAccountId: string,
  orderedIds: string[],
): Promise<void> {
  unwrapIpc(await commands.reorderSavedPrViews(providerAccountId, orderedIds), SavedPrViewApiError)
}

export async function previewSavedPrViewMatches(
  providerAccountId: string,
  filter: PrQuery,
): Promise<SavedPrViewMatchPreview> {
  return unwrapIpc(await commands.previewSavedPrViewMatches(providerAccountId, filter), SavedPrViewApiError)
}

export async function listSavedPrViewMatches(
  providerAccountId: string,
  filter: PrQuery,
): Promise<SavedPrViewResults> {
  return unwrapIpc(await commands.listSavedPrViewMatches(providerAccountId, filter), SavedPrViewApiError)
}
