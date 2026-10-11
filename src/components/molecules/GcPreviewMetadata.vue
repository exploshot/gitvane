<script setup lang="ts">
import { PREVIEW_COPY as copy } from '@/constants/preview'
import type { PreviewConfigurationSource, PreviewIdentity, PreviewSession, PreviewSettings } from '@/types/generated/bindings'

defineProps<{ revision: string; session: PreviewSession | null; staleRevision: string | null;
  identity: PreviewIdentity | null; settings: PreviewSettings | null; source: PreviewConfigurationSource | null;
  conflicted: boolean }>()
</script>

<template>
    <div class="preview-meta">
      <p>{{ copy.revision }} <code>{{ revision }}</code></p>
      <p v-if="session || staleRevision">{{ copy.sessionRevision }} <code>{{ session?.identity.revision ?? staleRevision }}</code></p>
      <p v-else-if="identity">{{ copy.current }}</p>
      <template v-if="!conflicted">
        <p v-if="settings?.localAuthorization">{{ copy.configuration }} <code>{{ settings.localAuthorization.proposalSha256 }}</code></p>
        <p v-if="source">{{ copy.source }} {{ source === 'file' ? copy.sourceFile : copy.sourceDetected }}</p>
        <p v-if="settings">{{ copy.image }} <code>{{ settings.proposal.image }}</code></p>
        <p v-if="settings">{{ copy.toolchain }} <code>{{ settings.proposal.toolchain }}</code></p>
        <p v-if="settings">{{ copy.projectRoot }} <code>{{ settings.proposal.projectRoot }}</code></p>
        <p v-if="settings">{{ copy.installCommand }} <code>{{ settings.proposal.install.executable }} {{ settings.proposal.install.args.join(' ') }}</code></p>
        <p v-if="settings">{{ copy.serviceCommand }} <code>{{ settings.proposal.start.executable }} {{ settings.proposal.start.args.join(' ') }}</code></p>
        <p v-if="settings">{{ copy.readinessRoute }} <code>{{ settings.proposal.readiness.port }}{{ settings.proposal.readiness.route }}</code></p>
        <p v-if="settings?.proposal.requirements.length">{{ copy.requirements }}
          <span v-for="requirement in settings.proposal.requirements" :key="requirement.name">
            {{ requirement.seedData ? copy.seededRequirement(requirement.name) : requirement.name }}
          </span>
        </p>
      </template>
      <p v-if="identity">{{ copy.identity }} <code>{{ identity.repositoryIdentity }}</code></p>
    </div>
</template>

<style scoped>
.preview-meta { padding: var(--gc-size-8); overflow-wrap: anywhere; border-bottom: 1px solid var(--gc-bd); }
.preview-meta p { margin-bottom: var(--gc-size-4); }
</style>
