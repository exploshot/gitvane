import { defineStore } from 'pinia'
import { userLayerApi } from '@/api/userLayers'
import type { UserLayerBuildRequest, UserLayerStatus } from '@/api/userLayers'
import { USER_LAYER_COPY, USER_LAYER_INVALID_MESSAGE_KEY, USER_LAYER_MAX_NAME_BYTES, USER_LAYER_NAME_PATTERN } from '@/constants/userLayers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'

type UserLayerPhase = 'loading' | 'ready' | 'unavailable'

export const useUserLayersStore = defineStore('userLayers', {
  state: () => ({ phase: 'loading' as UserLayerPhase, layers: [] as UserLayerStatus[], busy: false }),
  actions: {
    async load(): Promise<void> {
      this.phase = 'loading'
      try {
        this.layers = await useBackgroundTasksStore().track(
          { kind: 'user-layer', phase: 'running', subject: USER_LAYER_COPY.group },
          userLayerApi.status,
        )
        this.phase = 'ready'
      } catch {
        this.layers = []
        this.phase = 'unavailable'
      }
    },
    async build(request: UserLayerBuildRequest): Promise<boolean> {
      if (this.busy) return false
      const valid = request.name.length <= USER_LAYER_MAX_NAME_BYTES
        && USER_LAYER_NAME_PATTERN.test(request.name)
        && (request.packages.length > 0) !== (request.flakeRef !== null && request.flakeRef.length > 0)
      if (!valid) {
        useMessagesStore().add({ key: USER_LAYER_INVALID_MESSAGE_KEY, severity: 'error', source: USER_LAYER_COPY.group,
          text: USER_LAYER_COPY.invalid })
        return false
      }
      useMessagesStore().dismissKey(USER_LAYER_INVALID_MESSAGE_KEY)
      this.busy = true
      const tasks = useBackgroundTasksStore()
      const taskId = tasks.begin({ kind: 'user-layer', phase: 'running', subject: USER_LAYER_COPY.buildSubject(request.name) })
      let unlisten: (() => void) | null = null
      try {
        unlisten = await userLayerApi.listenProgress(progress => {
          if (progress.name !== request.name) return
          tasks.describe(taskId, USER_LAYER_COPY.stages[progress.stage])
          tasks.report(taskId, progress.completedUnits, progress.totalUnits)
        })
        const status = await userLayerApi.build(request)
        this.layers = [...this.layers.filter(layer => layer.name !== status.name).map(layer => ({ ...layer, active: false })), status]
        this.phase = 'ready'
        tasks.settle(taskId)
        return true
      } catch (reason: unknown) {
        tasks.fail(taskId, errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure), null, true, ipcErrorCode(reason))
        this.phase = 'unavailable'
        return false
      } finally {
        if (unlisten !== null) unlisten()
        this.busy = false
      }
    },
    async activate(name: string): Promise<boolean> {
      this.busy = true
      try {
        const status = await useBackgroundTasksStore().track(
          { kind: 'user-layer', phase: 'running', subject: USER_LAYER_COPY.activateSubject(name) },
          () => userLayerApi.activate(name),
        )
        this.layers = this.layers.map(layer => layer.name === name ? status : { ...layer, active: false })
        return true
      } catch {
        this.phase = 'unavailable'
        return false
      } finally {
        this.busy = false
      }
    },
    async remove(name: string): Promise<boolean> {
      this.busy = true
      try {
        await useBackgroundTasksStore().track(
          { kind: 'user-layer', phase: 'running', subject: USER_LAYER_COPY.removeSubject(name) },
          () => userLayerApi.remove(name),
        )
        this.layers = this.layers.filter(layer => layer.name !== name)
        return true
      } catch {
        this.phase = 'unavailable'
        return false
      } finally {
        this.busy = false
      }
    },
  },
})
