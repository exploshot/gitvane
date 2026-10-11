import { SUBMODULE_COPY } from '@/constants/submodules'
import { useMessagesStore } from '@/stores/messages'

const OID_COPY_FAILURE_KEY = 'oid-copy-failure'

export function reportOidCopyFailure(): void {
  useMessagesStore().add({
    key: OID_COPY_FAILURE_KEY,
    severity: 'error',
    source: SUBMODULE_COPY.copyOid,
    text: SUBMODULE_COPY.copyFailed,
  })
}
