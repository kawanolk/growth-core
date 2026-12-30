use serde_json::Value;
use std::io::{self, Write};
pub const MAX_INPUT: usize = 1024 * 1024;
pub const INVALID_INPUT: &str =
    "Expected Input with api 1 and a valid request. See growth-core schema.";

pub fn payload(bytes: &[u8]) -> &[u8] {
    bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(bytes)
}

pub fn write_json(mut out: impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}
