use super::*;

pub(super) fn residue_item(kind: ResidueKind, id: &MicroVmSessionId) -> TeardownResidue {
    TeardownResidue { kind, identifier: id.as_str().to_owned() }
}

pub(super) fn residue_step(
    kind: ResidueKind,
    id: &MicroVmSessionId,
    step: &str,
) -> TeardownResidue {
    TeardownResidue { kind, identifier: format!("{id}:{step}") }
}

pub(crate) fn lock<'a, T>(
    mutex: &'a Mutex<T>,
    id: &MicroVmSessionId,
) -> Result<std::sync::MutexGuard<'a, T>> {
    mutex.lock().map_err(|_| failed(MicroVmStage::Stop, id))
}

pub(super) fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

pub(crate) fn failed(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone(), cause: None }
}

pub(super) fn retain_recorded_residue(
    items: &mut Vec<TeardownResidue>,
    recorded: &[TeardownResidue],
) {
    for item in recorded {
        if !items.contains(item) {
            items.push(item.clone());
        }
    }
}
