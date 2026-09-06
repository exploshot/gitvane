<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref } from 'vue'

import { REPO_SETTINGS_TABS, WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { RepoSettingsTab } from '@/constants/repositoryWorkbench'
import { useRepositoryStore } from '@/stores/repository'

const emit = defineEmits<{ back: [] }>()
const { repoPath, repositoryName, currentBranch, remoteNames } = storeToRefs(useRepositoryStore())
const tab = ref<RepoSettingsTab>('general')
</script>

<template>
  <section class="repo-settings" data-ui="repo.settings">
    <nav :aria-label="copy.settings">
      <button data-ui="repo.settings.back" @click="emit('back')">← {{ copy.back }}</button>
      <h1>{{ copy.settings }}</h1><p>{{ repositoryName }}</p>
      <button v-for="destination in REPO_SETTINGS_TABS" :key="destination" :aria-pressed="tab === destination" @click="tab = destination">{{ copy[destination] }}</button>
    </nav>
    <div class="settings-content">
      <h2>{{ copy[tab] }}</h2>
      <p v-if="repoPath === null">{{ copy.noRepository }}</p>
      <dl v-else-if="tab === 'general'">
        <dt>{{ copy.path }}</dt><dd>{{ repoPath }}</dd>
        <dt>{{ copy.branch }}</dt><dd>{{ currentBranch?.name ?? copy.detached }}</dd>
        <dt>{{ copy.remotes }}</dt><dd>{{ remoteNames.length ? remoteNames.join(', ') : copy.noRemotes }}</dd>
      </dl>
      <template v-else-if="tab === 'integrations'">
        <dl v-if="remoteNames.length"><template v-for="remote in remoteNames" :key="remote"><dt>{{ remote }}</dt><dd>{{ copy.providerUnknown }}</dd></template></dl>
        <p>{{ copy.integrationUnavailable }}</p>
      </template>
      <p v-else-if="tab === 'agents'">{{ copy.agentUnavailable }}</p>
      <p v-else>{{ copy.rulesUnavailable }}</p>
    </div>
  </section>
</template>

<style scoped>
.repo-settings { display: flex; min-height: 0; flex: 1; overflow: auto; background: var(--gc-bg); font-size: 13px; }
nav { width: 230px; flex: none; padding: 16px; border-right: 1px solid var(--gc-bd); }
nav button { width: 100%; text-align: left; padding: 8px; border-radius: 4px; }
nav button:first-child { margin-bottom: 18px; }
nav button:hover, nav button[aria-pressed=true] { background: var(--gc-acbg); }
h1 { margin: 0 8px 4px; font-size: 14px; }
nav p { margin: 0 8px 22px; color: var(--gc-tx2); }
.settings-content { padding: 28px; min-width: 0; max-width: 850px; }
h2 { font-size: 19px; margin-bottom: 22px; }
dl { display: grid; grid-template-columns: 150px minmax(0,1fr); gap: 18px; margin-bottom: 28px; }
dt { color: var(--gc-tx2); } dd { overflow-wrap: anywhere; }
p { line-height: 1.7; color: var(--gc-tx2); }
@media(max-width:700px) { nav { width: 180px; } .settings-content { padding: 16px; } dl { grid-template-columns: 1fr; gap: 10px; } }
</style>
