//! Settings, snapshot store, refresh scheduling, valuation. No UI dependency.
mod engine;
mod history;
mod queue;
mod settings;
mod store;
mod value;
pub mod view;

#[cfg(test)]
mod tests;


pub use engine::{Deps, Engine, NameResolver, UrlDeriver};
pub use settings::{Account, Currency, Settings};
pub use view::{ChainView, GroupView, PortfolioView, RowView, SectionView, SourceStatus};

/// What to show; `None` means all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub account: Option<odb_core::Address>,
    pub chain: Option<u64>,
}
