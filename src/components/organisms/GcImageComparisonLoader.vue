<script setup lang="ts">
import { computed } from 'vue'
import GcImageComparison from '@/components/molecules/GcImageComparison.vue'
import type { ImageReadSource } from '@/constants/imageDiff'
import { commands } from '@/api/ipcCommands'
import { useSettingsStore } from '@/stores/settings'
import type { DiffBlob, DiffFile, WorkspaceReview } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; repoPath: string | null; review?: WorkspaceReview | null;
  baseOid?: string | null; headOid?: string | null; binaryMessage?: string; readSource?: ImageReadSource | null;
  preferReview?: boolean }>()
const emit = defineEmits<{ unsupported: []; refresh: [] }>()
const settings = useSettingsStore()
const source = computed<ImageReadSource | null>(() => {
  if (props.readSource !== undefined) return props.readSource
  const reviewSource: ImageReadSource | null = props.review && props.headOid ? {
    kind: 'review', review: props.review, baseOid: props.baseOid ?? null, headOid: props.headOid,
  } : null
  if (props.preferReview) return reviewSource
  if (props.repoPath !== null) return { kind: 'local', repoPath: props.repoPath }
  return reviewSource
})
function readBlob(source: ImageReadSource, blob: DiffBlob, oid: string) {
  if (source.kind === 'local') {
    if (blob.workingPath) return commands.readWorkingImage(source.repoPath, blob.workingPath, oid)
    return commands.readImageBlob(source.repoPath, oid)
  }
  return commands.readReviewImageBlob(source.review, source.baseOid, source.headOid, oid)
}
</script>

<template>
  <GcImageComparison :file="file" :source="source" :binary-message="binaryMessage"
    :layout="settings.diffLayout" :read-blob="readBlob" @unsupported="emit('unsupported')" @refresh="emit('refresh')" />
</template>
