//! File declarations stay with the optional feature. Only this generation
//! target depends on the host schema emitter.
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let output_dir = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("artifacts/schemas"));
    if args.next().is_some() {
        return Err("emit-file-schemas accepts at most one output directory".into());
    }
    std::fs::create_dir_all(&output_dir)?;
    meerkat_contracts::emit::write_schema_artifact(output_dir.join("files.json"), &file_schemas())
}

fn file_schemas() -> serde_json::Value {
    use meerkat_files::{
        FileCommand, FileError, FileMessage, FileRange, FileReply, FileReturnToSource,
    };
    use schemars::{generate::SchemaSettings, schema_for};

    // Responses must reflect serialization. An Option that always serializes
    // as null or a value is required, unlike an omitted optional input.
    let reply = SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<FileReply>();
    serde_json::json!({
        "FileCommand": schema_for!(FileCommand),
        "FileRange": schema_for!(FileRange),
        "FileMessage": schema_for!(FileMessage),
        "FileReturnToSource": schema_for!(FileReturnToSource),
        "FileReply": reply,
        "FileErrorCode": { "type": "string", "enum": FileError::CODES },
        "max_chunk_bytes": meerkat_files::MAX_CHUNK_BYTES,
    })
}

#[test]
fn file_contract_tracks_real_commands_and_receipts() -> Result<(), Box<dyn std::error::Error>> {
    use meerkat_files::{FileCommand, FileError, FileReply, FileStatus, Upload};
    use serde_json::{json, to_value};

    let schemas = file_schemas();
    let commands = jsonschema::validator_for(&schemas["FileCommand"])?;
    assert!(commands.is_valid(&to_value(FileCommand::Limits {})?));
    let spoofed = json!({"op":"limits", "actor":"someone-else"});
    assert!(serde_json::from_value::<FileCommand>(spoofed.clone()).is_err());
    assert!(!commands.is_valid(&spoofed));

    let mut result = json!({
        "op":"begin_result",
        "operation_id":"12345678-1234-4234-8234-123456789abc",
        "filename":"report.txt",
        "media_type":"text/plain",
        "size_bytes":42,
        "sources":[{"realm":"test","artifact_id":"source","revision":3}]
    });
    assert!(commands.is_valid(&result));
    let _: FileCommand = serde_json::from_value(result.clone())?;
    result["sources"][0]["revision"] = json!(0);
    assert!(!commands.is_valid(&result));
    assert!(serde_json::from_value::<FileCommand>(result).is_err());

    let replies = jsonschema::validator_for(&schemas["FileReply"])?;
    let receipt = FileReply::Status(FileStatus::Uploading {
        upload: Upload {
            upload_id: "a".into(),
            attempt: 1,
            offset: 42,
        },
    });
    assert!(replies.is_valid(&to_value(receipt)?));
    assert!(!replies.is_valid(&json!({"status":"committed"})));
    let codes = jsonschema::validator_for(&schemas["FileErrorCode"])?;
    assert!(codes.is_valid(&json!(FileError::Denied.code())));
    Ok(())
}
