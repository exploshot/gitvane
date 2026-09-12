// see NGG-243
const BINDINGS_FILE_NAME: &str = "bindings.ts";
const TAURI_CORE_MODULE: &str = "@tauri-apps/api/core";
const IMPORTED_CHANNEL_ALIAS: &str = "Channel as TAURI_CHANNEL";
const EXPORT_TYPE_PREFIX: &str = "export type ";
const NULL_CHANNEL_DECLARATION: &str = "export type TAURI_CHANNEL";
const COMMAND_LINE_PREFIX: &str = "async ";
const SUBSCRIBE_COMMAND_SIGNATURE: &str = "async subscribeRemoteWorkerOutput(";
const SUBSCRIBE_COMMAND_ARG: &str = "output: TAURI_CHANNEL<RemoteWorkerOutputEvent>";
const SUBSCRIBE_COMMAND_RETURN: &str = "Promise<Result<RemoteWorkerSubscription, IpcError>>";
const EVENT_PAYLOAD_DECLARATION: &str = "export type RemoteWorkerOutputEvent =";
const SUBSCRIPTION_DECLARATION: &str = "export type RemoteWorkerSubscription =";
const EVENT_ORIGIN_FIELD: &str = "origin: RemoteWorkerOrigin";
const EVENT_LEASE_ID_FIELD: &str = "leaseId: string";
const EVENT_SEQUENCE_FIELD: &str = "sequence: number";
const EVENT_UPDATE_FIELD: &str = "update: RemoteWorkerOutputUpdate";
const SUBSCRIPTION_ID_FIELD: &str = "id: number";
const SUBSCRIPTION_LIMIT_FIELD: &str = "unacknowledgedLimit: number";
const MINIMUM_DECLARATION_POPULATION: usize = 10;
const MINIMUM_COMMAND_POPULATION: usize = 10;

#[test]
fn worker_channel_export_imports_tauri_channel_and_excludes_null_type() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join(BINDINGS_FILE_NAME);
    ngg::specta_builder().export(ngg::specta_typescript_config(), &output).unwrap();

    let bindings = std::fs::read_to_string(output).unwrap();

    let declarations: Vec<_> =
        bindings.lines().filter(|line| line.starts_with(EXPORT_TYPE_PREFIX)).collect();
    assert!(declarations.len() > MINIMUM_DECLARATION_POPULATION);

    let channel_null_declarations: Vec<_> =
        declarations.iter().filter(|line| line.starts_with(NULL_CHANNEL_DECLARATION)).collect();
    assert_eq!(channel_null_declarations.len(), 0);

    let channel_imports: Vec<_> =
        bindings.lines().filter(|line| line.contains(IMPORTED_CHANNEL_ALIAS)).collect();
    assert_eq!(channel_imports.len(), 1);
    assert!(bindings.contains(TAURI_CORE_MODULE));

    let commands: Vec<_> =
        bindings.lines().filter(|line| line.starts_with(COMMAND_LINE_PREFIX)).collect();
    assert!(commands.len() > MINIMUM_COMMAND_POPULATION);

    let subscribe_commands: Vec<_> =
        commands.iter().filter(|line| line.starts_with(SUBSCRIBE_COMMAND_SIGNATURE)).collect();
    assert_eq!(subscribe_commands.len(), 1);
    assert!(subscribe_commands[0].contains(SUBSCRIBE_COMMAND_ARG));
    assert!(subscribe_commands[0].contains(SUBSCRIBE_COMMAND_RETURN));

    let payload_event_declarations: Vec<_> =
        declarations.iter().filter(|line| line.starts_with(EVENT_PAYLOAD_DECLARATION)).collect();
    assert_eq!(payload_event_declarations.len(), 1);
    assert!(payload_event_declarations[0].contains(EVENT_ORIGIN_FIELD));
    assert!(payload_event_declarations[0].contains(EVENT_LEASE_ID_FIELD));
    assert!(payload_event_declarations[0].contains(EVENT_SEQUENCE_FIELD));
    assert!(payload_event_declarations[0].contains(EVENT_UPDATE_FIELD));

    let subscription_declarations: Vec<_> =
        declarations.iter().filter(|line| line.starts_with(SUBSCRIPTION_DECLARATION)).collect();
    assert_eq!(subscription_declarations.len(), 1);
    assert!(subscription_declarations[0].contains(SUBSCRIPTION_ID_FIELD));
    assert!(subscription_declarations[0].contains(SUBSCRIPTION_LIMIT_FIELD));
}
