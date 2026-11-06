import { onScopeDispose, ref, watch } from 'vue'
import type { Ref } from 'vue'
import type { TrackerAsset } from '@/types/generated/bindings'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import type { IssueTrackerAssetLoader, IssueTrackerAssetOutcome } from '@/composables/useIssueTrackerAssets'
import { ISSUE_ASSETS, ISSUE_ASSET_COPY, ISSUE_ASSET_LOG_COPY, ISSUE_ASSET_SURFACES } from '@/constants/issueAssets'
import type { IssueAssetSurface } from '@/constants/issueAssets'
import { useMessagesStore } from '@/stores/messages'
import { isNonFailureOperation } from '@/utils/ipcError'

export interface AvatarIssue {
  connectionId: string
  issueId: string
  project: { key: string; icon: TrackerAsset | null }
  assignees: readonly { login: string; avatar: TrackerAsset | null }[]
}

interface AssetSubject { surface: IssueAssetSurface; name: string }
interface AssetFailure {
  assetId: string
  reference: IssueHoverReference
  key: string
  identity: string
  retry: () => Promise<IssueTrackerAssetOutcome>
  surface: IssueAssetSurface
  host: string
  text: string
}

export function useIssueAvatarAssets(issue: Readonly<Ref<AvatarIssue | null>>,
  identity: Readonly<Ref<string>>, loadAsset: IssueTrackerAssetLoader | null,
  hostFor: (connectionId: string) => string | undefined = () => undefined) {
  const urls = ref<Record<string, string>>({})
  const messages = useMessagesStore()
  let generation = 0
  let assets = new Map<string, AssetSubject>()
  const key = (assetId: string) => JSON.stringify([ISSUE_ASSETS.failureKey, identity.value, assetId])
  function clear(): void {
    generation += 1
    for (const url of Object.values(urls.value)) URL.revokeObjectURL(url)
    urls.value = {}
    assets = new Map()
  }
  function publish(failure: AssetFailure): void {
    if (!messages.items.some(item => item.key === failure.key)) {
      console.error(ISSUE_ASSET_LOG_COPY, { surface: failure.surface, host: failure.host })
    }
    messages.add({ key: failure.key, severity: 'error', source: ISSUE_ASSET_COPY.source,
      text: failure.text, action: { label: ISSUE_ASSET_COPY.retry, identity: failure.key,
        run: async () => {
          try {
            const result = await failure.retry()
            if (result.kind !== 'loaded') {
              if (result.kind === 'error' && messages.items.some(item => item.key === failure.key)) publish(failure)
              return
            }
            const current = issue.value
            if (identity.value === failure.identity && assets.has(failure.assetId)
              && current !== null && current.connectionId === failure.reference.connectionId
              && current.issueId === failure.reference.issueId) {
              const url = URL.createObjectURL(new Blob([new Uint8Array(result.bytes)], { type: 'image/png' }))
              const previous = urls.value[failure.assetId]
              if (previous !== undefined) URL.revokeObjectURL(previous)
              urls.value = { ...urls.value, [failure.assetId]: url }
            }
            messages.dismissKey(failure.key)
          } catch (reason) {
            if (!isNonFailureOperation(reason) && messages.items.some(item => item.key === failure.key)) publish(failure)
          }
        } } })
  }
  function fail(assetId: string, reference: IssueHoverReference): void {
    const subject = assets.get(assetId)
    const retry = loadAsset?.retryFor(reference, assetId)
    if (subject === undefined || retry === undefined) return
    const host = hostFor(reference.connectionId) ?? ISSUE_ASSET_COPY.unknownHost
    publish({ assetId, reference, key: key(assetId), identity: identity.value, retry, surface: subject.surface, host,
      text: ISSUE_ASSET_COPY.failed(subject.surface, subject.name, host) })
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
  function imageLoaded(assetId: string): void {
    if (assets.has(assetId)) messages.dismissKey(key(assetId))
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
    const subjects = new Map<string, AssetSubject>()
    const remember = (assetId: string | undefined, subject: AssetSubject) => {
      if (assetId !== undefined && !subjects.has(assetId)) subjects.set(assetId, subject)
    }
    remember(current.project.icon?.assetId, { surface: ISSUE_ASSET_SURFACES.projectIcon, name: current.project.key })
    for (const assignee of current.assignees.slice(0, ISSUE_ASSETS.assigneeAvatars)) {
      remember(assignee.avatar?.assetId, { surface: ISSUE_ASSET_SURFACES.avatar, name: assignee.login })
    }
    assets = subjects
    const request = generation
    for (const assetId of assets.keys()) void load(assetId, request)
  }, { immediate: true })
  onScopeDispose(clear)
  return { urls, imageFailed, imageLoaded }
}
