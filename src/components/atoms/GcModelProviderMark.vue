<script setup lang="ts">
import { MODEL_PROVIDER_TOOL_MARKS } from '@/constants/settings'
import type { AccountToolKind } from '@/types/generated/bindings'

defineProps<{ tool: AccountToolKind }>()
</script>

<template>
  <span class="gc-model-provider-mark" :data-tool="tool" aria-hidden="true">{{ MODEL_PROVIDER_TOOL_MARKS[tool] }}</span>
</template>

<style scoped>
.gc-model-provider-mark { display: inline-flex; width: var(--gc-size-36); height: var(--gc-size-36); flex: none; align-items: center; justify-content: center; border-radius: var(--gc-size-8); background: var(--gc-elev2); color: var(--gc-tx); font-size: var(--gc-size-11); font-weight: 700; letter-spacing: var(--gc-section-tracking); }
.gc-model-provider-mark[data-tool='claude_code'] { background: color-mix(in srgb, var(--gc-palette-amber) 20%, var(--gc-elev2)); color: var(--gc-palette-amber); }
.gc-model-provider-mark[data-tool='codex'] { background: color-mix(in srgb, var(--gc-ac) 20%, var(--gc-elev2)); color: var(--gc-ac); }
</style>
