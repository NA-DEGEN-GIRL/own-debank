//! Shared contracts: data model, HTTP, EVM RPC, ABI helpers, chains, disk cache, the `Source` trait.
pub mod abi;
pub mod cache;
pub mod chains;
pub mod error;
pub mod http;
pub mod model;
pub mod rpc;
pub mod source;

pub use error::{Error, Result};
pub use model::*;
pub use ruint::aliases::{U256, U512};
pub use source::{Ctx, PriceSource, Source};

/// Unix time in seconds.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
