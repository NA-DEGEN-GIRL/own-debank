//! Staking and savings tokens, vote-locked and restaked positions, pending withdrawals, Merkl rewards and the
//! optional Zerion aggregator.
mod common;
mod locked;
mod merkl;
mod staking;
#[cfg(test)]
mod testing;
mod withdrawals;
mod zerion;

use odb_core::Source;
use std::sync::Arc;

/// Every source this crate provides.
pub fn sources() -> Vec<Arc<dyn Source>> {
    vec![
        Arc::new(staking::Staking),
        Arc::new(locked::Locked),
        Arc::new(withdrawals::Withdrawals),
        Arc::new(merkl::Merkl),
        Arc::new(zerion::Zerion),
    ]
}
