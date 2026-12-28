//! Liquidity positions: the Uniswap v3 family, Uniswap v4, Curve with Convex, and Pendle.
mod clmm;
mod curve;
mod pendle;
mod reader;
mod v3;
mod v4;

use odb_core::Source;
use std::sync::Arc;

/// Every source this crate provides.
pub fn sources() -> Vec<Arc<dyn Source>> {
    vec![Arc::new(v3::UniswapV3), Arc::new(v4::UniswapV4), Arc::new(curve::Curve), Arc::new(pendle::Pendle)]
}
