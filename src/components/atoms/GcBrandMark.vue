<script setup lang="ts">
import { BRAND_MARK_LABEL, TEAL, VIOLET } from '@/constants/brand'
</script>

<template>
  <svg class="h-gc-26 w-gc-26 shrink-0" viewBox="0 0 256 256" role="img" :aria-label="BRAND_MARK_LABEL" focusable="false">
    <path
      :fill="TEAL"
      d="M 61 77 L 122 176 Q 129 187 136 176 L 188 94 L 175 86 Q 173 85 175 84 L 229 52 Q 232 50 232 54 L 233 116 Q 233 119 230 117 L 217 109 L 164 193 Q 150 215 130 215 Q 109 215 96 193 L 25 78 Z"
    />
    <path
      :fill="TEAL"
      fill-rule="evenodd"
      d="M 78 64 A 29 29 0 1 1 20 64 A 29 29 0 1 1 78 64 Z M 61 64 A 12 12 0 1 0 37 64 A 12 12 0 1 0 61 64 Z"
    />
    <path
      :fill="VIOLET"
      d="M 136 176 L 188 94 L 175 86 Q 173 85 175 84 L 229 52 Q 232 50 232 54 L 233 116 Q 233 119 230 117 L 217 109 L 164 193 Q 150 215 130 215 Q 118 215 125 201 Z"
    />
  </svg>
</template>
