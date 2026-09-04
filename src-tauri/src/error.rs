#![allow(dead_code)]

use serde::Serialize;

#[derive(Serialize)]
pub struct IpcError {
    pub message: String,
}

impl From<shared_errors::Error> for IpcError {
    fn from(err: shared_errors::Error) -> Self {
        match err {}
    }
}
