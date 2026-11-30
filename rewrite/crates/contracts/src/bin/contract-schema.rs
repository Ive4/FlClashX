use flclash_contracts::{
    config::{ApplicationRules, ProfileInputs},
    model::AppError,
    runtime::{AppEvent, AppSnapshot, BRIDGE_VERSION, RUNTIME_EVENT},
    wire::{
        READ_COMMAND, ReadReply, ReadRequest, SNAPSHOT_COMMAND, WRITE_COMMAND, WriteReply,
        WriteRequest,
    },
};
use schemars::{JsonSchema, generate::SchemaSettings};
use serde_json::json;

#[derive(JsonSchema)]
#[schemars(rename = "ContractV1", deny_unknown_fields)]
#[allow(dead_code)]
struct ContractV1 {
    application_rules: ApplicationRules,
    app_error: AppError,
    app_event: AppEvent,
    app_snapshot: AppSnapshot,
    profile_inputs: ProfileInputs,
    read_reply: ReadReply,
    read_request: ReadRequest,
    write_reply: WriteReply,
    write_request: WriteRequest,
}

fn main() -> Result<(), serde_json::Error> {
    let schema = SchemaSettings::draft07()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<ContractV1>();
    let artifact = json!({
        "schema": schema,
        "version": BRIDGE_VERSION,
        "runtimeEvent": RUNTIME_EVENT,
        "commands": {
            "snapshot": SNAPSHOT_COMMAND,
            "read": READ_COMMAND,
            "write": WRITE_COMMAND
        }
    });
    serde_json::to_writer(std::io::stdout().lock(), &artifact)
}
