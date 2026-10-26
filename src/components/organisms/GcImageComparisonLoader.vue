<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GcImageComparison from '@/components/molecules/GcImageComparison.vue'
import { IMAGE_BASE_UNAVAILABLE } from '@/constants/imageDiff'
import type { ImageReadSource } from '@/constants/imageDiff'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { useSettingsStore } from '@/stores/settings'
import type { DiffFile, WorkspaceReview } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; repoPath: string | null; review?: WorkspaceReview | null;
  baseOid?: string | null; headOid?: string | null; binaryMessage?: string; readSource?: ImageReadSource | null;
  preferReview?: boolean }>()
const emit = defineEmits<{ unsupported: [] }>()
const settings = useSettingsStore()
const diffCommands = commandsForOwner({})
const refreshed = ref<DiffFile | null>(null)
const displayFile = computed(() => refreshed.value ?? props.file)
watch(() => props.file, () => { refreshed.value = null })
const source = computed<ImageReadSource | null>(() => {
  if (props.readSource !== undefined) return props.readSource
  const reviewSource: ImageReadSource | null = props.review && props.headOid ? {
    kind: 'review', review: props.review, baseOid: props.baseOid ?? IMAGE_BASE_UNAVAILABLE, headOid: props.headOid,
  } : null
  if (props.preferReview) return reviewSource
  if (props.repoPath !== null) return { kind: 'local', repoPath: props.repoPath }
  return reviewSource
})
function readBlob(source: ImageReadSource, oid: string, side: 'before' | 'after') {
  if (source.kind === 'local') {
    const file = displayFile.value
    if (side === 'after' && file.newPath !== null
      && (file.context?.target.kind === 'workdirToIndex' || file.context?.target.kind === 'treeToWorkdir')) {
      return commands.readWorkdirImage(source.repoPath, file.newPath, oid)
    }
    return commands.readImageBlob(source.repoPath, oid)
  }
  return commands.readReviewImageBlob(source.review, source.baseOid, source.headOid, oid)
}
async function refresh(): Promise<void> {
  const current = displayFile.value
  const selectedSource = source.value
  const path = current.newPath
  if (selectedSource?.kind !== 'local' || current.context === null || path === null) return
  const result = await diffCommands.getDiffFile(selectedSource.repoPath, current.context.target, path, null)
  if (displayFile.value === current && result.status === 'ok' && result.data !== null) refreshed.value = result.data
}
</script>

<template>
  <GcImageComparison :file="displayFile" :source="source" :binary-message="binaryMessage"
    :layout="settings.diffLayout" :read-blob="readBlob" @unsupported="emit('unsupported')" @refresh="refresh" />
</template>
