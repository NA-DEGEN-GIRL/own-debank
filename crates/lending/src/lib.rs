//! Money markets: Aave v3 family, Aave v4, Compound v3, Morpho, Euler v2, Fluid.
mod aave_v3;
mod aave_v4;
mod common;
mod compound;
mod euler;
mod fluid;
mod morpho;
#[cfg(test)]
mod testing;

use odb_core::Source;
use std::sync::Arc;

/// Every source this crate provides.
pub fn sources() -> Vec<Arc<dyn Source>> {
    vec![
        Arc::new(aave_v3::AaveV3),
        Arc::new(aave_v4::AaveV4),
        Arc::new(compound::CompoundV3),
        Arc::new(morpho::Morpho),
        Arc::new(euler::Euler),
        Arc::new(fluid::Fluid),
    ]
}
