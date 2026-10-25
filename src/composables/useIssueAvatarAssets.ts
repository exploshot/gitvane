import { onScopeDispose, ref, watch } from 'vue'
import type { Ref } from 'vue'
import type { TrackerAsset } from '@/types/generated/bindings'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import type { IssueTrackerAssetLoader } from '@/composables/useIssueTrackerAssets'
import { ISSUE_ASSETS, ISSUE_ASSET_COPY } from '@/constants/issueAssets'
import { useMessagesStore } from '@/stores/messages'
import { isNonFailureOperation } from '@/utils/ipcError'

export interface AvatarIssue {
  connectionId: string
  issueId: string
  project: { icon: TrackerAsset | null }
  assignees: readonly { avatar: TrackerAsset | null }[]
}

export function useIssueAvatarAssets(issue: Readonly<Ref<AvatarIssue | null>>,
  identity: Readonly<Ref<string>>, loadAsset: IssueTrackerAssetLoader | null) {
  const urls = ref<Record<string, string>>({})
  const messages = useMessagesStore()
  let generation = 0
  let assets = new Set<string>()
  const key = (assetId: string) => JSON.stringify([ISSUE_ASSETS.failureKey, identity.value, assetId])
  function clear(): void {
    generation += 1
    for (const url of Object.values(urls.value)) URL.revokeObjectURL(url)
    urls.value = {}
    assets = new Set()
  }
  function fail(assetId: string, reference: IssueHoverReference,
    failureKey = key(assetId), failureIdentity = identity.value,
    retryAsset = loadAsset?.retryFor(reference, assetId)): void {
    if (retryAsset === undefined) return
    messages.add({ key: failureKey, severity: 'error', source: ISSUE_ASSET_COPY.failed,
      text: ISSUE_ASSET_COPY.failed, action: { label: ISSUE_ASSET_COPY.retry, identity: failureKey,
        run: async () => {
          try {
            const result = await retryAsset()
            if (result.kind !== 'loaded') {
              if (result.kind === 'error' && messages.items.some(item => item.key === failureKey)) {
                fail(assetId, reference, failureKey, failureIdentity, retryAsset)
              }
              return
            }
            const current = issue.value
            if (identity.value === failureIdentity && assets.has(assetId)
              && current !== null && current.connectionId === reference.connectionId && current.issueId === reference.issueId) {
              const url = URL.createObjectURL(new Blob([new Uint8Array(result.bytes)], { type: 'image/png' }))
              const previous = urls.value[assetId]
              if (previous !== undefined) URL.revokeObjectURL(previous)
              urls.value = { ...urls.value, [assetId]: url }
            }
            messages.dismissKey(failureKey)
          } catch (reason) {
            if (!isNonFailureOperation(reason) && messages.items.some(item => item.key === failureKey)) {
              fail(assetId, reference, failureKey, failureIdentity, retryAsset)
            }
          }
        } } })
  }
  async function load(assetId: string, request: number): Promise<void> {
    const current = issue.value
    if (current === null || loadAsset === null || request !== generation || !assets.has(assetId)) return
    const currentIdentity = identity.value
    const reference = { connectionId: current.connectionId, issueId: current.issueId }
    try {
      const result = await loadAsset(reference, assetId)
      if (request !== generation || currentIdentity !== identity.value) return
      if (result.kind === 'error') { fail(assetId, reference); return }
      if (result.kind === 'missing') return
      const url = URL.createObjectURL(new Blob([new Uint8Array(result.bytes)], { type: 'image/png' }))
      const previous = urls.value[assetId]
      if (previous !== undefined) URL.revokeObjectURL(previous)
      urls.value = { ...urls.value, [assetId]: url }
      messages.dismissKey(key(assetId))
    } catch (reason) {
      if (!isNonFailureOperation(reason) && request === generation && currentIdentity === identity.value) fail(assetId, reference)
    }
  }
  function imageFailed(assetId: string): void {
    if (!assets.has(assetId)) return
    const previous = urls.value[assetId]
    if (previous !== undefined) URL.revokeObjectURL(previous)
    const next = { ...urls.value }
    delete next[assetId]
    urls.value = next
    const current = issue.value
    if (current !== null) fail(assetId, { connectionId: current.connectionId, issueId: current.issueId })
  }
  watch([issue, identity], ([current]) => {
    clear()
    if (current === null || loadAsset === null) return
    const ids = [current.project.icon?.assetId,
      ...current.assignees.slice(0, ISSUE_ASSETS.assigneeAvatars).map(assignee => assignee.avatar?.assetId)]
    assets = new Set(ids.filter((id): id is string => id !== undefined))
    const request = generation
    for (const assetId of assets) void load(assetId, request)
  }, { immediate: true })
  onScopeDispose(clear)
  return { urls, imageFailed }
}
