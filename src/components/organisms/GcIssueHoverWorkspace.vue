<script setup lang="ts">
import { computed, provide, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { useIssueTrackerAssets } from '@/composables/useIssueTrackerAssets'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { useIssueHovercard } from '@/composables/useIssueHovercard'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import type { IssueProviderContext } from '@/composables/issueReferences'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_TRACKER_COPY as copy } from '@/constants/issueTracker'
import { ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { IpcApiError } from '@/api/ipcResult'
import { errorMessage } from '@/utils/ipcError'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { ProviderRepository } from '@/types/generated/bindings'

const props = defineProps<{ view: string }>()
const workspace = useWorkspaceStore()
const tracker = useIssueTrackerStore()
const toast = useToastStore()
const { bindings } = storeToRefs(tracker)
const provider = ref<IssueProviderContext | null>(null)
const providerRepository = ref<ProviderRepository | null>(null)
const reviewRepository = ref<string | null>(null)
const repositoryTabs = computed(() => workspace.tabs.filter(tab => tab.kind === 'repository' && tab.available))
const reviewing = computed(() => props.view === 'review' && workspace.activeTab?.kind === 'review')
const reviewIdentity = computed(() => workspace.activeTab?.kind === 'review'
  ? JSON.stringify([workspace.activeTab.review, workspace.activeTab.localReview]) : null)
watch(() => [workspace.activeTabId, props.view, reviewIdentity.value], () => { reviewRepository.value = null }, { flush: 'sync' })
watch(() => [workspace.activeTabId, props.view, reviewIdentity.value, repositoryTabs.value.length], async () => {
  const active = workspace.activeTab
  if (props.view !== 'review' || active?.kind !== 'review') return
  if (active.reviewSource === 'local') { reviewRepository.value = active.repoPath; return }
  const identity = reviewIdentity.value
  const results = await Promise.all(repositoryTabs.value.map(async tab => {
    if (tab.repoPath === null) return null
    try {
      const link = await resolveRepositoryIssueProviderLink(tab.repoPath)
      return link.kind === 'connected' && link.connectionId === active.review.connectionId
        && link.repository.fullPath === active.review.fullPath ? tab.repoPath : null
    } catch { return null }
  }))
  if (identity !== reviewIdentity.value || workspace.activeTabId !== active.id || reviewRepository.value !== null) return
  const matches = results.filter((path): path is string => path !== null)
  if (matches.length === 1) reviewRepository.value = matches[0]
}, { immediate: true })
const path = computed(() => {
  if (reviewing.value) {
    const selected = repositoryTabs.value.find(tab => tab.repoPath === reviewRepository.value)
    return selected?.repoPath ?? null
  }
  return props.view === 'repository' && workspace.activeTab?.kind === 'repository' && workspace.activeTab.available ? workspace.activeTab.repoPath : null
})
watch(path, value => tracker.setRepository(value), { immediate: true, flush: 'sync' })
watch(path, async value => {
  provider.value = null
  providerRepository.value = null
  if (value === null) return
  try {
    const link = await resolveRepositoryIssueProviderLink(value)
    if (path.value !== value) return
    if (link.kind === 'error') {
      toast.show({ key: `issue-provider:${value}`, kind: 'error', message: ISSUE_HOVER_COPY.unavailable, details: link.message })
      return
    }
    if (link.kind !== 'connected') return
    const account = useProvidersStore().accounts.find(item => item.connectionId === link.connectionId)
    if (account === undefined) return
    const mapped = await commands.mapProviderRepository(link.connectionId, link.repository.fullPath)
    if (path.value !== value) return
    if (mapped.status === 'error') {
      toast.show({ key: `issue-provider:${value}`, kind: 'error', message: ISSUE_HOVER_COPY.unavailable, details: mapped.error.message })
      return
    }
    providerRepository.value = mapped.data
    provider.value = { connectionId: link.connectionId, fullPath: link.repository.fullPath }
  } catch (reason: unknown) {
    if (path.value === value) toast.show({ key: `issue-provider:${value}`, kind: 'error', message: ISSUE_HOVER_COPY.unavailable, details: errorMessage(reason, ISSUE_HOVER_COPY.unavailable) })
  }
}, { immediate: true })
const context = computed(() => JSON.stringify([workspace.activeTabId, reviewIdentity.value, props.view, path.value, tracker.revision, provider.value]))
const hover = useIssueHovercard(context, async reference => {
  const repoPath = path.value
  if (repoPath === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
  if (provider.value?.connectionId === reference.connectionId && reference.issueId.startsWith('#')) {
    const target = providerRepository.value
    if (target === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
    const result = await commands.listProviderIssues(target, null)
    if (result.status === 'error') throw new IpcApiError(result.error)
    const issue = result.data.items.find(item => `#${item.number}` === reference.issueId)
    return issue === undefined ? { kind: 'providerLink', ...reference }
      : { kind: 'provider', ...reference, issue }
  }
  const result = await commands.getIssueTrackerPreview(repoPath, reference.connectionId, reference.issueId)
  if (result.status === 'error') throw new IpcApiError(result.error)
  return result.data
})
const assetContext = computed(() => JSON.stringify([context.value, hover.target.value?.reference]))
const loadAsset = useIssueTrackerAssets(assetContext, path)
provide(ISSUE_HOVER_CONTEXT, {
  loadAsset,
  bindings, provider, id: hover.id,
  active: reference => {
    const target = hover.target.value
    return hover.visible.value && target !== null && target.reference.connectionId === reference.connectionId && target.reference.issueId === reference.issueId
  },
  enter: hover.enter, leave: hover.leave, dismiss: hover.dismiss, focusCard: hover.focusCard,
})
provide(REVIEW_ISSUE_REPOSITORY_CONTEXT, { reviewing, repositoryTabs, reviewRepository })
async function open(reference: IssueHoverReference): Promise<void> {
  const repoPath = path.value
  const owner = context.value
  if (repoPath === null) return
  try {
    if (provider.value?.connectionId === reference.connectionId && reference.issueId.startsWith('#')) {
      const target = providerRepository.value
      if (target === null) return
      const number = Number(reference.issueId.slice(1))
      if (!Number.isSafeInteger(number) || number < 1) return
      const result = await commands.openProviderIssueInBrowser(target, number)
      if (owner === context.value && result.status === 'error') toast.show({ key: 'issue-open', kind: 'error', message: result.error.message })
      return
    }
    const result = await commands.openIssueTrackerIssue(repoPath, reference.connectionId, reference.issueId)
    if (owner === context.value && result.status === 'error') toast.show({ key: 'issue-open', kind: 'error', message: result.error.message })
  } catch (reason: unknown) { if (owner === context.value) toast.show({ key: 'issue-open', kind: 'error', message: errorMessage(reason, copy.openFailed) }) }
}
</script>
<template>
  <div class="issue-workspace">
    <div class="issue-workspace-content"><slot /></div>
    <GcIssueHovercard v-if="hover.visible.value && hover.target.value" :id="hover.id" :target="hover.target.value"
      :loading="hover.loading.value" :outcome="hover.outcome.value" :error="hover.error.value" @element="hover.card.value = $event"
      @enter="hover.cardEnter" @leave="hover.leave" @dismiss="hover.dismiss" @close="hover.close" @open="open" />
  </div>
</template>
<style scoped>
.issue-workspace { display: flex; height: 100%; min-height: 0; flex-direction: column; }
.issue-workspace-content { min-height: 0; flex: 1; overflow: auto; }
</style>
