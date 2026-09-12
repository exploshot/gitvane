<script setup lang="ts">
import { computed, inject, onScopeDispose, ref, watch } from 'vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_ASSETS } from '@/constants/issueAssets'
import type { TrackerAsset } from '@/types/generated/bindings'
const props = defineProps<{ label: string; asset: TrackerAsset | null; reference: IssueHoverReference }>()
const context = inject(ISSUE_HOVER_CONTEXT, null)
const url = ref<string | null>(null)
const initials = computed(() => Array.from(props.label.trim()).slice(0, ISSUE_ASSETS.initials).join('').toLocaleUpperCase())
let generation = 0
function revoke(): void {
  if (url.value !== null) URL.revokeObjectURL(url.value)
  url.value = null
}
watch(() => [props.reference.connectionId, props.reference.issueId, props.asset?.assetId], async () => {
  const request = ++generation
  revoke()
  if (props.asset === null || context?.loadAsset === undefined) return
  try {
    const bytes = await context.loadAsset(props.reference, props.asset.assetId)
    if (request !== generation || bytes === null) return
    url.value = URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: 'image/png' }))
  } catch { if (request === generation) revoke() }
}, { immediate: true })
onScopeDispose(() => { generation += 1; revoke() })
</script>
<template>
  <span aria-hidden="true" class="issue-avatar"><img v-if="url" :src="url" alt="" @error="revoke" /><template v-else>{{ initials }}</template></span>
</template>
<style scoped>
.issue-avatar { display: inline-flex; align-items: center; justify-content: center; flex: none; width: 100%; height: 100%; overflow: hidden; border-radius: inherit; }
img { width: 100%; height: 100%; object-fit: cover; }
</style>
