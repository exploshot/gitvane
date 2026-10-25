<script setup lang="ts">
import GcImageComparison from '@/components/molecules/GcImageComparison.vue'
import { commands } from '@/api/ipcCommands'
import { useSettingsStore } from '@/stores/settings'
import type { DiffFile } from '@/types/generated/bindings'

defineProps<{ file: DiffFile; repoPath: string | null; binaryMessage?: string }>()
const settings = useSettingsStore()
</script>

<template>
  <GcImageComparison :file="file" :repo-path="repoPath" :binary-message="binaryMessage"
    :layout="settings.diffLayout" :read-blob="commands.readImageBlob" />
</template>
