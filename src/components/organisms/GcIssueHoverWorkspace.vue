<script setup lang="ts">
import { computed, provide, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { useIssueTrackerAssets } from '@/composables/useIssueTrackerAssets'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { useIssueHovercard } from '@/composables/useIssueHovercard'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_TRACKER_COPY as copy } from '@/constants/issueTracker'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'

const props = defineProps<{ view: string }>()
const workspace = useWorkspaceStore()
const tracker = useIssueTrackerStore()
const toast = useToastStore()
const { bindings } = storeToRefs(tracker)
const reviewRepository = ref('')
const repositoryTabs = computed(() => workspace.tabs.filter(tab => tab.kind === 'repository' && tab.available))
const reviewing = computed(() => props.view === 'review' && workspace.activeTab?.kind === 'review')
const reviewIdentity = computed(() => workspace.activeTab?.kind === 'review' ? JSON.stringify(workspace.activeTab.review) : null)
watch(() => [workspace.activeTabId, props.view, reviewIdentity.value], () => { reviewRepository.value = '' }, { flush: 'sync' })
const path = computed(() => {
  if (reviewing.value) return repositoryTabs.value.some(tab => tab.repoPath === reviewRepository.value) ? reviewRepository.value : null
  return props.view === 'repository' && workspace.activeTab?.kind === 'repository' && workspace.activeTab.available ? workspace.activeTab.repoPath : null
})
watch(path, value => tracker.setRepository(value), { immediate: true, flush: 'sync' })
const context = computed(() => JSON.stringify([workspace.activeTabId, reviewIdentity.value, props.view, path.value, tracker.revision]))
const hover = useIssueHovercard(context, async reference => {
  const repoPath = path.value
  if (repoPath === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
  const result = await commands.getIssueTrackerPreview(repoPath, reference.connectionId, reference.issueId)
  if (result.status === 'error') return { kind: 'unavailable', ...reference, reason: 'network' }
  return result.data
})
const assetContext = computed(() => JSON.stringify([context.value, hover.target.value?.reference]))
const loadAsset = useIssueTrackerAssets(assetContext, path)
provide(ISSUE_HOVER_CONTEXT, {
  loadAsset,
  bindings, id: hover.id,
  active: reference => {
    const target = hover.target.value
    return hover.visible.value && target !== null && target.reference.connectionId === reference.connectionId && target.reference.issueId === reference.issueId
  },
  enter: hover.enter, leave: hover.leave, dismiss: hover.dismiss, focusCard: hover.focusCard,
})
async function open(reference: IssueHoverReference): Promise<void> {
  const repoPath = path.value
  const owner = context.value
  if (repoPath === null) return
  try {
    const result = await commands.openIssueTrackerIssue(repoPath, reference.connectionId, reference.issueId)
    if (owner === context.value && result.status === 'error') toast.show({ key: 'issue-open', kind: 'error', message: copy.openFailed })
  } catch { if (owner === context.value) toast.show({ key: 'issue-open', kind: 'error', message: copy.openFailed }) }
}
</script>
<template>
  <div class="issue-workspace">
    <label v-if="reviewing && repositoryTabs.length" class="issue-repository">
      {{ copy.reviewRepository }}
      <select v-model="reviewRepository"><option value="">{{ copy.noAssociation }}</option><option v-for="tab in repositoryTabs" :key="tab.id" :value="tab.repoPath">{{ tab.label }}</option></select>
    </label>
    <div class="issue-workspace-content"><slot /></div>
    <GcIssueHovercard v-if="hover.visible.value && hover.target.value" :id="hover.id" :target="hover.target.value"
      :loading="hover.loading.value" :outcome="hover.outcome.value" @element="hover.card.value = $event"
      @enter="hover.cardEnter" @leave="hover.leave" @dismiss="hover.dismiss" @close="hover.close" @open="open" />
  </div>
</template>
<style scoped>
.issue-workspace { display: flex; height: 100%; min-height: 0; flex-direction: column; }
.issue-workspace-content { min-height: 0; flex: 1; overflow: auto; }
.issue-repository { display: flex; align-items: center; gap: 8px; padding: 6px 12px; font-size: 12px; color: var(--gc-tx2); }
select { max-width: 280px; background: var(--gc-bg); color: var(--gc-tx); border: 1px solid var(--gc-bd); border-radius: 4px; }
</style>
