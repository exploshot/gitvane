<template>
  <div class="review-constellation-skeleton" aria-hidden="true" data-ui="review-constellation.skeleton">
    <span class="review-constellation-skeleton-node review-constellation-skeleton-node--root" />
    <span class="review-constellation-skeleton-link review-constellation-skeleton-link--first" />
    <span class="review-constellation-skeleton-node review-constellation-skeleton-node--first" />
    <span class="review-constellation-skeleton-link review-constellation-skeleton-link--second" />
    <span class="review-constellation-skeleton-node review-constellation-skeleton-node--second" />
  </div>
</template>

<style scoped>
.review-constellation-skeleton { position: absolute; inset: 0; opacity: var(--gc-review-visited-opacity); }
.review-constellation-skeleton-node {
  position: absolute; width: var(--gc-size-120); height: var(--gc-size-48);
  border: var(--gc-size-1) solid var(--gc-bd2); border-radius: var(--gc-size-8);
  background: var(--gc-elev2); animation: review-constellation-skeleton-pulse 2s ease-in-out infinite;
}
.review-constellation-skeleton-node--root { top: 24%; left: 43%; }
.review-constellation-skeleton-node--first { top: 49%; left: 26%; animation-delay: .2s; }
.review-constellation-skeleton-node--second { top: 49%; left: 60%; animation-delay: .4s; }
.review-constellation-skeleton-link { position: absolute; top: 45%; width: 20%; height: var(--gc-size-1); background: var(--gc-bd2); }
.review-constellation-skeleton-link--first { left: 30%; transform: rotate(-30deg); }
.review-constellation-skeleton-link--second { left: 50%; transform: rotate(30deg); }
@keyframes review-constellation-skeleton-pulse { 50% { opacity: .45; } }
@media (prefers-reduced-motion: reduce) { .review-constellation-skeleton-node { animation: none; } }
</style>
