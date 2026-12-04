use shared_types::IsolationClass;

const DIRECT_PROCESS: &str = "Direct process";
const MICRO_VM: &str = "microVM";
const OS_SANDBOX: &str = "OS sandbox";

pub fn isolation_label(isolation: IsolationClass) -> &'static str {
    match isolation {
        IsolationClass::DirectProcess => DIRECT_PROCESS,
        IsolationClass::MicroVm => MICRO_VM,
        IsolationClass::OsSandbox => OS_SANDBOX,
    }
}
