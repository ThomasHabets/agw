#![allow(clippy::doc_markdown)]
#![allow(clippy::missing_panics_doc)]
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::linkedlist)]
#![allow(clippy::similar_names)]
#![doc = include_str!("../README.md")]

use std::sync::Arc;

const MAX_PAYLOAD_LEN: u32 = 1024 * 1024;

mod call;
mod header;
mod packet;
pub use call::Call;
pub use header::{Header, HEADER_LEN};
pub use packet::{Packet, Pid, Port, ViaHop};

mod v1;
pub use v1::*;
pub mod v2;

pub mod r#async;
pub mod proxy;

#[derive(thiserror::Error, Debug, Clone)]
pub enum Error {
    /// An error with only a plain text message.
    #[error("An error occurred: {0}")]
    Msg(String),

    /// An IO error without a known file associated.
    #[error("IO Error: {0}")]
    Io(std::sync::Arc<std::io::Error>),

    #[error("Lock poisoned")]
    PoisonError,

    #[error("From int error")]
    IntConvert(#[from] std::num::TryFromIntError),

    /// A wrapper around another error.
    #[error("{msg:?}: {source:?}")]
    Other {
        #[source]
        source: Arc<dyn std::error::Error + Send + Sync>,
        msg: Option<String>,
    },
}

impl<T> From<std::sync::PoisonError<T>> for Error {
    fn from(_: std::sync::PoisonError<T>) -> Self {
        Error::PoisonError
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(std::sync::Arc::new(e))
    }
}

impl Error {
    pub fn msg<T: Into<String>>(m: T) -> Error {
        Error::Msg(m.into())
    }
    fn other(e: impl std::error::Error + Send + Sync + 'static) -> Error {
        Error::Other {
            source: Arc::new(e),
            msg: None,
        }
    }
}

/// Result convenience type.
pub type Result<T> = std::result::Result<T, Error>;

fn payload_len(data_len: u32) -> Result<usize> {
    if data_len > MAX_PAYLOAD_LEN {
        return Err(Error::msg(format!(
            "packet payload too large: {data_len} > {MAX_PAYLOAD_LEN}"
        )));
    }
    Ok(usize::try_from(data_len)?)
}
pub mod test_server;
