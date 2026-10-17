<script setup lang="ts">
import { computed, inject, onScopeDispose, ref, useId, watch } from 'vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_ASSET_COPY, ISSUE_ASSETS } from '@/constants/issueAssets'
import type { TrackerAsset } from '@/types/generated/bindings'
import { useMessagesStore } from '@/stores/messages'
const props = defineProps<{ label: string; asset: TrackerAsset | null; reference: IssueHoverReference }>()
const context = inject(ISSUE_HOVER_CONTEXT, null)
const url = ref<string | null>(null)
const failureKey = `issue-avatar:${useId()}`
const messages = useMessagesStore()
const initials = computed(() => Array.from(props.label.trim()).slice(0, ISSUE_ASSETS.initials).join('').toLocaleUpperCase())
let generation = 0
function revoke(): void {
  if (url.value !== null) URL.revokeObjectURL(url.value)
  url.value = null
}
async function load(): Promise<void> {
  const request = ++generation
  revoke()
  if (props.asset === null || context?.loadAsset === undefined) {
    messages.dismissKey(failureKey)
    return
  }
  try {
    const result = await context.loadAsset(props.reference, props.asset.assetId)
    if (request !== generation) return
    if (result.kind === 'error') { reportFailure(request); return }
    if (result.kind === 'missing') { messages.dismissKey(failureKey); return }
    url.value = URL.createObjectURL(new Blob([new Uint8Array(result.bytes)], { type: 'image/png' }))
    messages.dismissKey(failureKey)
  } catch { if (request === generation) reportFailure(request) }
}
function imageFailed(): void { revoke(); reportFailure(generation) }
function reportFailure(request: number): void {
  messages.add({ key: failureKey, severity: 'error', source: ISSUE_ASSET_COPY.failed,
    text: ISSUE_ASSET_COPY.failed, action: { label: ISSUE_ASSET_COPY.retry,
      disabled: () => request !== generation || props.asset === null || context?.loadAsset === undefined,
      run: load } })
}
watch(() => [props.reference.connectionId, props.reference.issueId, props.asset?.assetId], load, { immediate: true })
onScopeDispose(() => { generation += 1; revoke(); messages.dismissKey(failureKey) })
</script>
<template>
  <span class="issue-avatar"><img v-if="url" :src="url" alt="" @error="imageFailed" /><span v-else aria-hidden="true">{{ initials }}</span></span>
</template>
<style scoped>
.issue-avatar { display: inline-flex; align-items: center; justify-content: center; flex: none; width: 100%; height: 100%; overflow: hidden; border-radius: inherit; }
img { width: 100%; height: 100%; object-fit: cover; }
</style>
