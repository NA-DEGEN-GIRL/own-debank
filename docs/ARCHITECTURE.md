# own-debank architecture

Native Rust, one code base for Windows and Android. UI: Slint 1.19.1 (software renderer on Windows, Skia on Android).
No web view, async runtime, database or background service. Read-only: addresses only, never keys or signing.

| Crate | Role |
|---|---|
| `crates/core` | Model, HTTP with host budgets, RPC pool, ABI helpers, chains, disk cache, `Source` / `PriceSource` traits |
| `crates/wallet` | Embedded token list, balance scanner, native coins, prices, ENS |
| `crates/hyperliquid`, `crates/lighter`, `crates/arcus` | HyperCore; Lighter Core and Robinhood deployments; Arcus perps |
| `crates/lending` | Aave v3 family, Aave v4, Compound v3, Morpho, Euler, Fluid |
| `crates/liquidity` | Uniswap v3 family incl. farms, Uniswap v4, Curve/Convex, Pendle |
| `crates/yield` | Staking/yield tokens, ERC-4626, withdrawal queues, Merkl, optional Zerion |
| `crates/engine` | Settings, snapshot store, refresh, valuation, history, view model |
| `crates/ui` | Slint UI and glue |
| `apps/desktop`, `apps/android`, `apps/cli` | Entry points; the CLI prints a portfolio for testing |

## Rules

1. At launch draw the cached snapshot first, then refresh. Every source and the prices refresh, fail and are timestamped independently.
2. Unknown is never zero. A failed part keeps its old value and old `as_of`.
3. Amounts come from sources; prices come from the price service. Source prices are used for assets it cannot know (HL, Lighter, Arcus) or as fallback.
4. No double counting: a source lists every receipt, debt or duplicate token it accounts for in `Snapshot::claimed`; the engine hides those wallet rows. Perp PnL is already in the equity holding; `Perp` rows are display only.
5. Error texts carry the host only, never a URL (user RPC URLs hold an API key).
6. Each adapter reads all of its sub-calls at one block where the RPC allows it.
7. Permissionless markets contain fake tokens: a holding without a trusted price is shown but not added. A priced debt always counts, and a section with an untrusted leg is never below zero. A price is untrusted when the holding could not be sold: more than half of the deepest pool (wallet), or far more than the bids and a day's volume (Hyperliquid spot).
8. UI text is Korean.
9. With a QuickNode URL the engine runs 12 fetches at once instead of 6. All QuickNode hosts share one budget (`http.rs`). Exchanges and other APIs are not read any faster.
