//! A model may deliberately request a small range. Reading metadata,
//! handing off a reference and checking out a file never call this path.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use meerkat_core::{PrincipalRef, artifact::FileRevision};
use meerkat_files::{FileCommand, FileError, FileReply, FileService, access::FileWork};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_BYTES: u64 = 8192;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Encoding {
    Utf8,
    Base64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Read {
    file: FileRevision,
    /// Zero-based byte offset. Use the prior response's next_offset to continue.
    #[serde(default)]
    offset: u64,
    /// Omit to read the remaining bytes up to the limit.
    #[schemars(range(min = 1, max = MAX_BYTES))]
    length: Option<u64>,
    encoding: Encoding,
}

impl Read {
    pub(super) fn parse(value: Value) -> Result<Self, FileError> {
        let read: Self = serde_json::from_value(value).map_err(|_| FileError::InvalidRequest)?;
        if read
            .length
            .is_some_and(|n| !(1..=MAX_BYTES).contains(&n) || read.offset.checked_add(n).is_none())
        {
            return Err(FileError::InvalidRange);
        }
        Ok(read)
    }

    pub(super) fn execute(
        self,
        service: &FileService,
        caller: &PrincipalRef,
        work: Option<&FileWork<'_>>,
    ) -> Result<Value, FileError> {
        let size = match work {
            Some(work) => {
                let stat = FileCommand::Stat {
                    file: self.file.clone(),
                };
                let FileReply::Version(metadata) = service.command_with_work(caller, stat, work)?
                else {
                    return Err(FileError::Unavailable);
                };
                metadata.size_bytes
            }
            None => service.metadata(caller, &self.file)?.size_bytes,
        };
        let remaining = size
            .checked_sub(self.offset)
            .ok_or(FileError::InvalidRange)?;
        let length = self.length.unwrap_or_else(|| remaining.min(MAX_BYTES));
        if length > remaining {
            return Err(FileError::InvalidRange);
        }
        let bytes = match work {
            _ if length == 0 => Vec::new(),
            Some(work) => service.read_range_for_work(work, &self.file, self.offset, length)?,
            None => service.read_range(caller, &self.file, self.offset, length)?,
        };
        if bytes.len() as u64 != length {
            return Err(FileError::Integrity);
        }
        self.project(&bytes, size)
    }

    fn project(&self, bytes: &[u8], size: u64) -> Result<Value, FileError> {
        let (data, length) = match self.encoding {
            Encoding::Utf8 => {
                let text = match std::str::from_utf8(bytes) {
                    Ok(text) => text,
                    // A range ended within one character. Leave that
                    // complete character for the next read. Malformed
                    // input or a range too short to advance fails.
                    Err(error)
                        if error.error_len().is_none()
                            && error.valid_up_to() > 0
                            && self.offset + (bytes.len() as u64) < size =>
                    {
                        std::str::from_utf8(&bytes[..error.valid_up_to()])
                            .map_err(|_| FileError::InvalidRequest)?
                    }
                    Err(_) => return Err(FileError::InvalidRequest),
                };
                (text.to_owned(), text.len() as u64)
            }
            Encoding::Base64 => (STANDARD.encode(bytes), bytes.len() as u64),
        };
        let next_offset = self.offset + length;
        Ok(json!({
            "file":self.file,
            "offset":self.offset,
            "length":length,
            "next_offset":next_offset,
            "eof":next_offset == size,
            "size_bytes":size,
            "truncated":self.offset != 0 || next_offset != size,
            "encoding":self.encoding,
            "untrusted_data":data
        }))
    }
}
