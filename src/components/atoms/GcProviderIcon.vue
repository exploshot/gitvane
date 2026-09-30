<script setup lang="ts">
import type { ProviderKind } from '@/types/generated/bindings'
import { PROVIDER_BRAND_COLORS, PROVIDER_COPY } from '@/constants/providers'

defineProps<{ kind: ProviderKind }>()
</script>

<template>
  <svg
    v-if="kind === 'gitHub'"
    :aria-label="PROVIDER_COPY.github"
    role="img"
    viewBox="0 0 24 24"
    class="h-gc-18 w-gc-18 shrink-0 fill-current text-tx"
  >
    <path d="M12 1.5a10.5 10.5 0 0 0-3.32 20.46c.52.1.72-.22.72-.5v-1.86c-2.93.64-3.55-1.24-3.55-1.24-.48-1.22-1.17-1.55-1.17-1.55-.96-.66.07-.65.07-.65 1.06.08 1.62 1.09 1.62 1.09.94 1.61 2.46 1.15 3.06.88.1-.68.37-1.15.67-1.41-2.34-.27-4.8-1.17-4.8-5.2 0-1.15.41-2.09 1.09-2.83-.11-.27-.47-1.34.1-2.79 0 0 .89-.28 2.89 1.08a10.03 10.03 0 0 1 5.26 0c2-1.36 2.88-1.08 2.88-1.08.58 1.45.22 2.52.11 2.79.68.74 1.09 1.68 1.09 2.83 0 4.04-2.46 4.92-4.81 5.19.38.33.72.97.72 1.96v2.89c0 .28.19.61.73.5A10.5 10.5 0 0 0 12 1.5Z" />
  </svg>
  <svg
    v-else
    :aria-label="PROVIDER_COPY.gitlab"
    role="img"
    viewBox="0 0 24 24"
    :style="{ color: PROVIDER_BRAND_COLORS.gitLab }"
    class="h-gc-18 w-gc-18 shrink-0 fill-current"
  >
    <path d="m12 22 4.42-13.6H7.58L12 22Zm0 0L2.15 14.85a.65.65 0 0 1-.24-.73l1.4-4.3a.65.65 0 0 1 1.24 0l1.4 4.3L12 22Zm0 0 9.85-7.15a.65.65 0 0 0 .24-.73l-1.4-4.3a.65.65 0 0 0-1.24 0l-1.4 4.3L12 22Zm-4.42-13.6L9.7 2.24a.65.65 0 0 1 1.24 0L12 5.73l1.06-3.49a.65.65 0 0 1 1.24 0l2.12 6.16H7.58Z" />
  </svg>
</template>
