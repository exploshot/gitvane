import { BACKGROUND_TASK_JOB_NOT_FOUND_CODE } from '@/constants/backgroundTasks'
import { REMOTE_CONNECT_COPY, REMOTE_RESOURCE_STAGING_CANCEL_REASON } from '@/constants/remoteConnect'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import { errorMessage } from '@/utils/ipcError'
import type { JobId } from '@/types/generated/bindings'

export function publishStagingFailure(job: JobId, text: string): void {
  useMessagesStore().add({ key: `${job.queryKey}:${text}`, severity: 'error',
    source: REMOTE_CONNECT_COPY.stagingResources, text })
}

export function cancelResourceStaging(job: JobId): void {
  void commands.cancelJob({ job, reason: REMOTE_RESOURCE_STAGING_CANCEL_REASON }).then(result => {
    if (result.status === 'error' && result.error.code !== BACKGROUND_TASK_JOB_NOT_FOUND_CODE) {
      publishStagingFailure(job, errorMessage(result.error, REMOTE_CONNECT_COPY.stagingCancelFailed))
    }
  }, (reason: unknown) => publishStagingFailure(job, errorMessage(reason, REMOTE_CONNECT_COPY.stagingCancelFailed)))
}
