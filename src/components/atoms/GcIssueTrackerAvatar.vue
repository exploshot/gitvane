<script setup lang="ts">
import { computed, inject, onScopeDispose, ref, watch } from 'vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_ASSET_COPY, ISSUE_ASSETS } from '@/constants/issueAssets'
import type { TrackerAsset } from '@/types/generated/bindings'
const props = defineProps<{ label: string; asset: TrackerAsset | null; reference: IssueHoverReference }>()
const context = inject(ISSUE_HOVER_CONTEXT, null)
const url = ref<string | null>(null)
const failed = ref(false)
const initials = computed(() => Array.from(props.label.trim()).slice(0, ISSUE_ASSETS.initials).join('').toLocaleUpperCase())
let generation = 0
function revoke(): void {
  if (url.value !== null) URL.revokeObjectURL(url.value)
  url.value = null
}
async function load(): Promise<void> {
  const request = ++generation
  revoke()
  failed.value = false
  if (props.asset === null || context?.loadAsset === undefined) return
  try {
    const result = await context.loadAsset(props.reference, props.asset.assetId)
    if (request !== generation) return
    if (result.kind === 'error') { failed.value = true; return }
    if (result.kind === 'missing') return
    url.value = URL.createObjectURL(new Blob([new Uint8Array(result.bytes)], { type: 'image/png' }))
  } catch { if (request === generation) failed.value = true }
}
watch(() => [props.reference.connectionId, props.reference.issueId, props.asset?.assetId], load, { immediate: true })
onScopeDispose(() => { generation += 1; revoke() })
</script>
<template>
  <span class="issue-avatar"><img v-if="url" :src="url" alt="" @error="revoke" /><button v-else-if="failed" type="button" class="issue-avatar-retry" :aria-label="ISSUE_ASSET_COPY.retry" :title="ISSUE_ASSET_COPY.failed" @click="load">{{ initials }}</button><span v-else aria-hidden="true">{{ initials }}</span></span>
</template>
<style scoped>
.issue-avatar { display: inline-flex; align-items: center; justify-content: center; flex: none; width: 100%; height: 100%; overflow: hidden; border-radius: inherit; }
img { width: 100%; height: 100%; object-fit: cover; }
.issue-avatar-retry { width: 100%; height: 100%; border: 0; background: transparent; color: inherit; cursor: pointer; }
</style>
