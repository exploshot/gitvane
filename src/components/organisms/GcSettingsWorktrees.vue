<script setup lang="ts">
import { ref, watch } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcToggle from '@/components/atoms/GcToggle.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import { WORKTREE_SETTINGS_COPY as copy } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'

const settings = useSettingsStore()
const parent = ref(settings.settings.worktrees.defaultParentTemplate)
const prefix = ref(settings.settings.worktrees.branchPrefix)
watch(() => settings.settings.worktrees.defaultParentTemplate, value => { parent.value = value })
watch(() => settings.settings.worktrees.branchPrefix, value => { prefix.value = value })
</script>

<template>
  <GcSettingsGroup :title="copy.group">
    <GcSettingsRow :label="copy.parent" :description="copy.parentHint">
      <GcTextInput variant="settings" v-model="parent" type="text" :label="copy.parent" :placeholder="copy.parentPlaceholder" mono :disabled="settings.busy || !settings.loaded" @blur="settings.setWorktreeParentTemplate(parent)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.prefix" :description="copy.prefixHint">
      <GcTextInput variant="settings" v-model="prefix" type="text" :label="copy.prefix" :placeholder="copy.prefixPlaceholder" :disabled="settings.busy || !settings.loaded" @blur="settings.setWorktreeBranchPrefix(prefix)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.prune" :description="copy.pruneHint" control-id="worktree-prune-on-open">
      <GcToggle id="worktree-prune-on-open" :checked="settings.settings.worktrees.pruneStaleOnOpen" :disabled="settings.busy || !settings.loaded" @change="settings.setWorktreePruneOnOpen($event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
</template>
