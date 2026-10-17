import { onScopeDispose, ref, watch } from 'vue'
import type { Ref } from 'vue'
import type { TrackerAsset } from '@/types/generated/bindings'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import type { IssueTrackerAssetOutcome } from '@/composables/useIssueTrackerAssets'
import { ISSUE_ASSETS, ISSUE_ASSET_COPY } from '@/constants/issueAssets'
import { useMessagesStore } from '@/stores/messages'

export interface AvatarIssue {
  connectionId: string
  issueId: string
  project: { icon: TrackerAsset | null }
  assignees: readonly { avatar: TrackerAsset | null }[]
}

export function useIssueAvatarAssets(issue: Readonly<Ref<AvatarIssue | null>>,
  identity: Readonly<Ref<string>>, loadAsset: ((reference: IssueHoverReference, assetId: string) => Promise<IssueTrackerAssetOutcome>) | null) {
  const urls = ref<Record<string, string>>({})
  const messages = useMessagesStore()
  let generation = 0
  let assets = new Set<string>()
  let failureKeys: string[] = []
  const key = (assetId: string) => JSON.stringify([ISSUE_ASSETS.failureKey, identity.value, assetId])
  function clear(): void {
    generation += 1
    for (const url of Object.values(urls.value)) URL.revokeObjectURL(url)
    urls.value = {}
    for (const failureKey of failureKeys) messages.dismissKey(failureKey)
    failureKeys = []
    assets = new Set()
  }
  function fail(assetId: string, request: number): void {
    const failureKey = key(assetId)
    if (!failureKeys.includes(failureKey)) failureKeys.push(failureKey)
    messages.add({ key: failureKey, severity: 'error', source: ISSUE_ASSET_COPY.failed,
      text: ISSUE_ASSET_COPY.failed, action: { label: ISSUE_ASSET_COPY.retry,
        disabled: () => request !== generation || !assets.has(assetId),
        run: () => load(assetId, request) } })
  }
  async function load(assetId: string, request: number): Promise<void> {
    const current = issue.value
    if (current === null || loadAsset === null || request !== generation || !assets.has(assetId)) return
    const currentIdentity = identity.value
    const reference = { connectionId: current.connectionId, issueId: current.issueId }
    try {
      const result = await loadAsset(reference, assetId)
      if (request !== generation || currentIdentity !== identity.value) return
      if (result.kind === 'error') { fail(assetId, request); return }
      if (result.kind === 'missing') { messages.dismissKey(key(assetId)); return }
      const url = URL.createObjectURL(new Blob([new Uint8Array(result.bytes)], { type: 'image/png' }))
      const previous = urls.value[assetId]
      if (previous !== undefined) URL.revokeObjectURL(previous)
      urls.value = { ...urls.value, [assetId]: url }
      messages.dismissKey(key(assetId))
    } catch {
      if (request === generation && currentIdentity === identity.value) fail(assetId, request)
    }
  }
  function imageFailed(assetId: string): void {
    if (!assets.has(assetId)) return
    const previous = urls.value[assetId]
    if (previous !== undefined) URL.revokeObjectURL(previous)
    const next = { ...urls.value }
    delete next[assetId]
    urls.value = next
    fail(assetId, generation)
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
