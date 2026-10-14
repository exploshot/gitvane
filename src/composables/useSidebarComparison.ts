import { computed, ref, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { useRepositoryStore } from '@/stores/repository';
import { validateDiffFiles } from '@/composables/useDiffValidation';
import { diffFilePath } from '@/composables/useDiffStats';
import { WORKTREE_COPY } from '@/constants/worktrees';
import { SHELL_COPY } from '@/constants/copy';
import type { DiffFile } from '@/types/generated/bindings';


export function useSidebarComparison(store: ReturnType<typeof useRepositoryStore>) {
  const { repoPath, localBranches, tags } = storeToRefs(store)
  const comparisonPath = ref<string | null>(null)
  const comparisonTarget = ref('')
  const comparisonFiles = ref<DiffFile[]>([])
  const comparisonSelectedPath = ref<string | null>(null)
  const comparisonLoading = ref(false)
  const comparisonLoaded = ref(false)
  const comparisonError = ref<string | null>(null)
  let comparisonGeneration = 0
  const comparisonRefs = computed(() => [...localBranches.value, ...store.remoteBranches, ...tags.value])
  const comparisonSelectedFile = computed(() => comparisonFiles.value.find(file => diffFilePath(file) === comparisonSelectedPath.value) ?? null)

  function closeComparison(): void {
    comparisonGeneration += 1
    comparisonPath.value = null
    comparisonFiles.value = []
    comparisonSelectedPath.value = null
    comparisonError.value = null
    comparisonLoading.value = false
    comparisonLoaded.value = false
  }

  async function loadComparison(): Promise<void> {
    const path = comparisonPath.value
    const target = comparisonTarget.value.trim()
    if (path === null || target.length === 0) return
    const generation = ++comparisonGeneration
    comparisonLoading.value = true
    comparisonLoaded.value = false
    comparisonError.value = null
    comparisonFiles.value = []
    comparisonSelectedPath.value = null
    try {
      const result = await store.getWorktreeWipDiff(path, target,
        () => generation === comparisonGeneration && comparisonPath.value === path)
      if (generation !== comparisonGeneration || comparisonPath.value !== path) return
      if (result.status === 'error') comparisonError.value = result.error.message
      else if (!await validateDiffFiles(result.data, () => generation === comparisonGeneration && comparisonPath.value === path)) {
        if (generation === comparisonGeneration) {
          comparisonError.value = SHELL_COPY.invalidDto
          store.recordWorktreeActionFailure({ code: 'validation', message: SHELL_COPY.invalidDto }, repoPath.value, path)
        }
      } else if (generation === comparisonGeneration && comparisonPath.value === path) {
        comparisonFiles.value = result.data
        const first = result.data[0]
        comparisonSelectedPath.value = first === undefined ? null : diffFilePath(first)
        comparisonLoaded.value = true
      }
    } catch {
      if (generation === comparisonGeneration) {
        comparisonError.value = WORKTREE_COPY.failed
        store.recordWorktreeActionFailure({ code: 'validation', message: WORKTREE_COPY.failed }, repoPath.value, path)
      }
    } finally {
      if (generation === comparisonGeneration) comparisonLoading.value = false
    }
  }

  watch(repoPath, closeComparison)
  watch(comparisonTarget, () => {
    comparisonGeneration += 1
    comparisonFiles.value = []
    comparisonSelectedPath.value = null
    comparisonError.value = null
    comparisonLoaded.value = false
    comparisonLoading.value = false
  }, { flush: 'sync' })
  return { comparisonPath, comparisonTarget, comparisonFiles, comparisonSelectedPath,
    comparisonLoading, comparisonLoaded, comparisonError, comparisonRefs,
    comparisonSelectedFile, closeComparison, loadComparison }
}
