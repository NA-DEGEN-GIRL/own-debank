use odb_core::{Address, Result};
use odb_engine::{Engine, Filter, PortfolioView, Settings};
use std::sync::Arc;

/// What the UI needs from the engine.
pub trait Backend: Send + Sync {
    fn settings(&self) -> Settings;
    fn edit_settings(&self, edit: &mut dyn FnMut(&mut Settings)) -> Result<()>;
    /// Blocks: may look up an ENS name.
    fn add_account(&self, input: &str, label: &str) -> Result<Address>;
    fn remove_account(&self, a: Address) -> Result<()>;
    fn view(&self, f: &Filter) -> PortfolioView;
    fn refresh(&self, manual: bool);
    /// Refreshes if the automatic interval has passed.
    fn tick(&self);
    fn shutdown(&self);
}

impl Backend for Arc<Engine> {
    fn settings(&self) -> Settings {
        Engine::settings(self)
    }
    fn edit_settings(&self, edit: &mut dyn FnMut(&mut Settings)) -> Result<()> {
        Engine::edit_settings(self, edit)
    }
    fn add_account(&self, input: &str, label: &str) -> Result<Address> {
        Engine::add_account(self, input, label)
    }
    fn remove_account(&self, a: Address) -> Result<()> {
        Engine::remove_account(self, a)
    }
    fn view(&self, f: &Filter) -> PortfolioView {
        Engine::view(self, f)
    }
    fn refresh(&self, manual: bool) {
        Engine::refresh(self, manual);
    }
    fn tick(&self) {
        Engine::tick(self);
    }
    fn shutdown(&self) {
        Engine::shutdown(self);
    }
}
