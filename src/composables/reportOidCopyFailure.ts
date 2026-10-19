import { SUBMODULE_COPY } from '@/constants/submodules'
import { useMessagesStore } from '@/stores/messages'

const OID_COPY_FAILURE_KEY = 'oid-copy-failure'

export function reportOidCopyFailure(oid: string): void {
  useMessagesStore().add({
    key: `${OID_COPY_FAILURE_KEY}:${oid}`,
    severity: 'error',
    source: SUBMODULE_COPY.copyOid,
    text: SUBMODULE_COPY.copyFailed,
  })
}

export function dismissOidCopyFailure(oid: string): void {
  useMessagesStore().dismissKey(`${OID_COPY_FAILURE_KEY}:${oid}`)
}
