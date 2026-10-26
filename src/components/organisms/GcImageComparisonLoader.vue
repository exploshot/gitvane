<script setup lang="ts">
import { computed } from 'vue'
import GcImageComparison from '@/components/molecules/GcImageComparison.vue'
import { IMAGE_BASE_UNAVAILABLE } from '@/constants/imageDiff'
import type { ImageReadSource } from '@/constants/imageDiff'
import { commands } from '@/api/ipcCommands'
import { useSettingsStore } from '@/stores/settings'
import type { DiffFile, WorkspaceReview } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; repoPath: string | null; review?: WorkspaceReview | null;
  baseOid?: string | null; headOid?: string | null; binaryMessage?: string; preferReview?: boolean }>()
const emit = defineEmits<{ unsupported: [] }>()
const settings = useSettingsStore()
const source = computed<ImageReadSource | null>(() => {
  if (props.preferReview && props.review && props.headOid) return {
    kind: 'review', review: props.review, baseOid: props.baseOid ?? IMAGE_BASE_UNAVAILABLE, headOid: props.headOid,
  }
  if (props.repoPath !== null) return { kind: 'local', repoPath: props.repoPath }
  if (props.review && props.headOid) return {
    kind: 'review', review: props.review, baseOid: props.baseOid ?? IMAGE_BASE_UNAVAILABLE, headOid: props.headOid,
  }
  return null
})
function readBlob(source: ImageReadSource, oid: string) {
  if (source.kind === 'local') return commands.readImageBlob(source.repoPath, oid)
  return commands.readReviewImageBlob(source.review, source.baseOid, source.headOid, oid)
}
</script>

<template>
  <GcImageComparison :file="file" :source="source" :binary-message="binaryMessage"
    :layout="settings.diffLayout" :read-blob="readBlob" @unsupported="emit('unsupported')" />
</template>
