# Lighter research (Core and Robinhood Chain)

Checked 2026-12-27/28. Tags: **LIVE** = observed against the API; **DOC** = official docs only; **UNVERIFIED** = inference or open question.
All accounts are public ones taken from Lighter's own public leaderboard or trade feed. Fixtures: `D:\projects\own-debank\fixtures\lighter\`.

## 1. Deployments: there are two, query both

| | Core | Robinhood Chain ("RH") |
|---|---|---|
| REST | `https://mainnet.zklighter.elliot.ai` | `https://api.rh.lighter.xyz` |
| WS | `wss://mainnet.zklighter.elliot.ai/stream` | `wss://api.rh.lighter.xyz/stream` |
| Base collateral (asset_id 3) | USDC | USDG |
| Settlement chain / contract | Ethereum `0x3B4D794a66304F130a4Db8F2551B0070dfCf5ca7` | Robinhood Chain `0x94bAB9693Ba2f6358507eFfcbd372b0660AFfF9d` |
| LLP pool index | 281474976710654 (`systemConfig` agrees) | 281474976710654, same number, different exchange. **CORRECTED: RH `systemConfig.liquidity_pool_index` returns the sentinel 281474976710655, not this value** (LIVE; also in fixture `rh_system_config.json`). Detect LLP by `account_type == 3`, or hardcode |
| LIT staking pool index | 281474976624800 | none; `systemConfig` returns 281474976710655 (2^48-1) as sentinel |

- LIVE: both answer the same `/api/v1` schema without a key; contracts come from `GET /info`.
- DOC: separate exchanges; accounts, indexes and balances do not carry over. The same L1 address can exist on both (LIVE: `0x041A2805...` is on both leaderboards).
- **asset_id is per deployment** (LIVE: id 11 is XAUT on Core, ORCL on RH). Key everything by `(deployment, id)`.
- Testnets exist (`api.testnet.lighter.xyz`, `api.rh-testnet.lighter.xyz`, DOC); ignore.
- Older docs/OpenAPI under-describe the API; docs index is `https://docs.lighter.xyz/llms.txt`.

## 2. Requests needed (all GET, no body, no auth: LIVE)

```
/api/v1/assetDetails                                              prices, per deployment
/api/v1/account?by=l1_address&value=0x...&active_only=true        master + all sub-accounts
/api/v1/publicPoolsMetadata?filter=all&index=<pool+1>&limit=1     LLP and user pools held
/api/v1/publicPoolsMetadata?filter=stake&index=<pool+1>&limit=1   LIT staking pool
/api/v1/systemConfig                                              Core staking/LLP index (cache for days); useless for the RH LLP
/api/v1/withdraw/history?account_index=<index>                    CORRECTED (added): pending withdrawals, Core only, see section 3
/api/v1/events?market_ids=a,b                                     only if bo_positions is non-empty
```

Only fetch pools that appear in the user's `shares`. Typical refresh: 2 calls per deployment, plus one per distinct pool, plus (Core) `withdraw/history` for accounts that may have a withdrawal in flight.

- `active_only=true` drops markets with settings but no position (LIVE: 7 position rows became 3). Without it, zero-size rows must be filtered.
- `by=l1_address` returns master and sub-accounts in `accounts[]`; `by=index` returns only that one account (LIVE).
- Page size is 1000 sub-accounts; then `next_cursor` is present, pass it as `cursor` (LIVE that it is returned; following it was not tested; a `limit` parameter is ignored, LIVE). `total` was the page count, not the grand total.
- `index` on `publicPoolsMetadata` is an **exclusive** upper cursor, hence `pool+1`.
- **`filter=all` does not include the staking pool. It silently returns the next pool below** (LIVE: asked for ...624800, got ...624683). Always assert `account_index == wanted`.
- Prefer `publicPoolsMetadata` (about 1 KB) to `account?by=index` for a pool: LLP by index was 180 KB because of `share_prices`/`daily_returns`.
- A wallet that operates many pools can return a huge body (LIVE: 202 accounts, 10.1 MB). Put a response size cap in place and parse with a streaming/typed deserializer that skips `pool_info.share_prices` and `daily_returns`.
- gzip is supported (LIVE: assetDetails 6.6 KB to 1.2 KB).

### Address lookup (LIVE)
Case-insensitive: checksummed, lower, upper, wrong-checksum mixed case and missing `0x` all returned the same account.

| Request | Result |
|---|---|
| Unknown address | HTTP 400 `{"code":21100,"message":"account not found"}` = no account, value 0. Same on RH |
| Malformed address | HTTP 400 `{"code":21103,"message":"invalid account l1 address"}` |
| Unknown index | HTTP 400 `{"code":29404,"message":"not found"}` |
| Auth-only endpoint | HTTP 400 `{"code":20001,"message":"invalid param : auth query param and Authorization header are empty"}` |

Do not treat every 400 as "no account": check `code == 21100`.

## 3. Total equity formula (LIVE, validated)

Per account in `accounts[]` with `account_type` 0 (master) or 1 (sub):

```
perp_equity   = total_asset_value
margin_assets = SUM(asset_id != 3) margin_balance * index_price
spot          = SUM(all assets incl. id 3) balance * index_price
pool_shares   = SUM(shares, not staking) shares_amount / pool.total_shares
                  * (pool.total_perps_value + pool.total_spot_value)
staking       = SUM(shares in staking pool) shares_amount / pool.total_shares
                  * pool.assets[LIT].balance * LIT index_price
unlocks       = SUM(pending_unlocks) amount * index_price(asset_index)

withdrawing   = SUM(withdraw/history rows with status "pending") amount * index_price(asset_id)   [CORRECTED: was missing; Core only]

equity = perp_equity + margin_assets + spot + pool_shares + staking + unlocks + withdrawing
```

where, exactly: `total_asset_value = collateral + SUM(allocated_margin) + SUM(unrealized_pnl) + SUM(bo_positions.entry_quote)`.
Without binary options this matched on 1,455 accounts/sub-accounts holding 4,070 open positions, maximum residual 0.000084. The binary-options term matched on 10 more accounts.

### CORRECTED: withdrawals in flight are missing from every balance field
The first version listed this as unknown. LIVE 2026-12-27 17:46 UTC, account 771351 (`0x452D5087Bf4B82263efd34D25C1D54DdA4c794e4`):
```json
{"id":"176185111523","asset_id":2,"amount":"851.30000001","timestamp":1798393574599,"status":"pending","type":"secure","l1_tx_hash":"","l1_claim_tx_hash":"","l1_claim_amount":""}
```
The account then showed exactly 5000 LIT and 27,101.906810 USDC, `pending_unlocks: []`; computed equity 40,464 against 42,563 in the snapshot taken before the withdrawal. The missing amount is about 851.3 LIT (2,275 USD).
- **Add only `status == "pending"`.** `claimable` does NOT mean unclaimed: rows stay `claimable` forever. Rows with `l1_claim_tx_hash` set are already paid to the wallet, and old rows with an empty claim hash can also be paid (account 166: 0.5231 ETH `claimable`, empty hash, but the contract's pending balance is 0). Adding `claimable` rows would count millions twice (account 202090 has 13 non-zero rows with an empty hash).
- Exact way to find unclaimed funds on L1 (LIVE call): `eth_call` to the deployment contract, `getPendingBalance(address,uint16 assetId)`, selector `0xd1cbc64f`. It answered 0 for every address tried on Core (Ethereum) and RH (chain id 4663, `https://rpc.mainnet.chain.robinhood.com`). The unit of a non-zero result is UNVERIFIED. DOC: Lighter normally claims for the user.
- RH: `withdraw/history` needs auth, so an RH withdrawal in flight cannot be seen before it reaches the contract. A large RH drop can be a withdrawal, not a loss.
- `timestamp` is ms, `amount` decimal tokens. History is paged with `cursor`, newest first; page 1 is enough. Deposits in flight remain unverified.

### Traps
1. **`total_asset_value` excludes non-USDC margin assets**, although the docs' "Total Account Value" includes them at LTV. Example: account 202090 had TAV 5.74M plus 5.01M of ETH/XAUT margin.
2. **`cross_asset_value` is a risk number, do not use it as equity.** It is `collateral + cross uPnL + SUM(margin_balance * price * liquidation_threshold)`; it excludes isolated positions.
3. `margin_balance` of asset 3 **equals `collateral`**; do not add it again. Its `balance` (spot USDC, classic mode) is separate and must be added.
4. `balance` and `margin_balance` of one asset are **additive** (LIVE: XAUT balance 20.01 and margin 500).
5. `locked_balance` is a subset held by open orders, never add or subtract it. In unified mode it can exceed `balance` because it locks margin.
6. **Do not multiply by `multiplier`**. `index_price` is already per token. LIVE: RH SNDK has multiplier 8, index 698.43, spot last trade 700.5, underlying perp mark 87.72. RH LLP `total_spot_value` 514,984 matches 515,013 without the multiplier, versus 648,901 with it.
7. **Borrowing = negative `collateral`** (and negative asset-3 `margin_balance`) in unified mode, already signed. No separate debt field exists. LIVE account 429451: collateral -0.173925, ETH margin 0.000078312, equity -0.0488 (leaderboard -0.04905). UI: show as "USDC borrowed". Whether interest accrues is UNVERIFIED.
8. `account_type` 2 (public pool) appears in `accounts[]` for the pool's **operator**. Its assets belong to all depositors. Count only `operator_shares / total_shares` (from `pool_info`). Types: 0 master, 1 sub, 2 user pool, 3 LLP, 4 staking pool.
9. `accountsByL1Address` has blank `available_balance` and its `collateral` **includes** isolated margin, unlike `account`. Not needed.
10. TAV carries binary options at cost. To mark them: subtract `entry_quote`, add `size * side_price` (section 6).

### Independent check
`GET /api/v1/pnlLeaderboard?time_window=all&sort_by=account_value&sort_dir=desc&limit=100&offset=0` (public; optional `search=0x..`) gives Lighter's own per-address `account_value`, an **hourly** snapshot (`updated_at`). It covers perps, spot, margin assets, pool shares and staking. Across 209 leaderboard addresses with every pool priced, median difference was 0.03%, 90th percentile 0.37%; the gaps are consistent with price movement since the snapshot. Sample contains 89 stakers, 37 pool holders and 29 with non-USDC margin.

| Account (fixture) | Computed | Leaderboard |
|---|---|---|
| Core LLP + stake + unlock | 33,885,652 | 33,842,609 |
| Core multi-asset margin | 12,735,157 | 12,723,703 |
| Core isolated + sub | 31,531,577 | 31,478,234 |
| Core user-pool depositor | 1,582,375 | 1,581,172 |
| RH LLP holder | 1,747,079 | 1,744,776 |
| RH stock margin, 9 accounts | 830,990 | 831,002 |

**Second independent run (verifier, LIVE 2026-12-27 17:50 UTC), different ranks (Core around 200, 700, 1500, 4000; RH around 20, 300, 1200), fixture addresses excluded:** Core 96 addresses/160 accounts, median 0.47%, p90 1.26% (LIT-only holders all differ by exactly +1.15%, the LIT price move since the snapshot); RH 71 addresses/112 accounts, median 0.05%, p90 0.41%. TAV identity: max residual 0.000016 on 684 positions. Asset-3 `margin_balance` equalled `collateral` on all 272 accounts. Outliers: RH `0x43e00720...` -51% (15,000 USDG withdrawn after the snapshot), Core `0x452D5087...` -4.9% (pending withdrawal, above), Core `0x457Afbbc...` -58% (leaderboard row is wrong, see below).

**CORRECTED: the leaderboard is not a reliable oracle for single addresses; the public `pnl` endpoint is a better one.** The last row of `GET /api/v1/pnl?by=index&value=<idx>&resolution=1h&start_timestamp=<s>&end_timestamp=<now>&count_back=1` gives, per account:
```
perps   = trade_pnl + inflow - outflow
spot    = trade_spot_pnl + spot_inflow - spot_outflow      (spot + non-USDC margin)
pools   = pool_pnl + pool_inflow - pool_outflow            (includes operator shares, on the master account)
staking = staking_pnl + staking_inflow - staking_outflow
```
LIVE: account 166 gives perps 205,765 = TAV 205,764, everything else 0, while the leaderboard says 486,726. RH 10879 gives 14,321.50 = TAV 14,321.50. The pool operator's master (716856) gives 92,613 + 164,164 + 248,472 + 616,779, matching TAV 92,664, spot+margin 163,765, LLP plus **operator share** 248,649 and staking 611,534 at slightly different prices.

Earlier outliers: an address with more than 1000 sub-accounts (only page 1 read), and one **pool operator** (1,146,609 computed, 1,942,866 on the leaderboard). CORRECTED: the operator formula is right (the `pnl` identity above confirms it, including counting only `operator_shares / total_shares`); it is the leaderboard row that does not reconcile, for a reason still unknown.

## 4. Pool shares

**The docs are wrong here.** They say price per share = `total_asset_value / total_shares`. `total_asset_value` equals `total_perps_value` and omits spot inventory.

| Pool | (perps+spot)/shares | perps only | Pool's own latest daily `share_price` |
|---|---|---|---|
| Core LLP | 0.0037622 | 0.0035959 | 0.0037612 |
| RH LLP | 0.0023549 | 0.0016435 | 0.0023503 |

`total_spot_value` excludes the pool's asset-3 balance, which is already inside perps value (it is one of the LLP strategies). Use the total fields; do not sum the pool's `assets`.

```json
{"account_index":281474976710654,"account_type":3,"name":"Lighter Liquidity Provider (LLP)","operator_fee":"0.0000",
 "total_asset_value":"115849647.05688407","total_spot_value":"5361510.052547","total_perps_value":"115849647.056884","total_shares":32217744366}
```
Holding, from `account`:
```json
{"public_pool_index":281474976710654,"shares_amount":6668427869,"entry_usdc":"25000000.097148","principal_amount":"25000000.097148","entry_timestamp":1797303982905}
```
- `shares_amount` and `total_shares` are raw integers (fit in i64). `entry_usdc` is USD cost, so PnL = value - entry_usdc. `entry_timestamp` is ms and can be 0.
- `operator_fee` is a percent of profit taken on withdrawal (DOC). The leaderboard uses gross value. Optional net estimate: `gross - fee% * max(0, gross - entry_usdc)` (UNVERIFIED arithmetic). LLP fee is 0.
- `name` can be empty (it is on the RH LLP and the staking pool); label by pool index/type. RH had no user pools (LIVE).
- LLP withdrawal cooldown: 300000 ms Core (LIVE in systemConfig). CORRECTED: RH returns 0, but that config also says RH has no LLP, so do not read it as "no cooldown".

## 5. LIT staking and pending unlocks (Core only)

Staking is a `shares[]` entry whose `public_pool_index == systemConfig.staking_pool_index`. Shares are not LIT.

```json
{"public_pool_index":281474976624800,"shares_amount":235180463201,"entry_usdc":"0","principal_amount":"2495894.13402105","entry_timestamp":0}
```
LIT held = `shares_amount / total_shares * pool LIT balance`; for the above about 2,500,800 LIT. `principal_amount` is the LIT principal, so rewards = held - principal. The pool's `total_asset_value` is "0", so the LLP formula with perps only gives zero. Reported `annual_percentage_yield` (66.5) includes LIT price moves; docs state a fixed 6% APR. Do not show 66.5% as staking APR.

```json
"pending_unlocks":[{"unlock_timestamp":1798420206939,"asset_index":2,"amount":"4112.63035289"}]
```
`unlock_timestamp` is ms; `amount` is decimal tokens; `asset_index` = asset_id. LIVE: the matching `L2UnstakeAssetInflow` transfer (4112.63035289 LIT) left the staking pool exactly 259,200,000 ms (3 days) earlier while the account's LIT balance was 0.0074, so the amount is in neither shares nor `balance`: **add it**.

## 6. Position fields

```json
{"market_id":29,"symbol":"ENA","initial_margin_fraction":"10.00","sign":1,"position":"25065418.3","avg_entry_price":"0.12740",
 "position_value":"3281313.909653","unrealized_pnl":"87917.287830","realized_pnl":"0.000000","liquidation_price":"0.07019868264509666",
 "total_funding_paid_out":"-5900.654191","margin_mode":0,"margin_set_flag":1,"allocated_margin":"0.000000"}
```
- All numbers are human-decimal **strings**, already scaled. Parse to decimal, not float; some carry float noise (`2155988.92705`, `6573745.724966001`), and scale varies ("0", "7374").
- `sign` 1 long, -1 short. `position` is an unsigned size (no negatives in 4,070).
- `position_value` = size * mark, unsigned. Mark price = `position_value / position`.
- uPnL = (mark - entry) * size * sign. Use the API's `unrealized_pnl`; recomputing drifts because `avg_entry_price` is rounded.
- Leverage setting = `100 / initial_margin_fraction` (10.00 = 10x, 33.33 = 3x, 16.66 = 6x: round). It is the configured maximum, not effective leverage. In `orderBookDetails` the same concept is an integer in 1/10000 (5000 = 50%).
- `margin_mode` 0 cross, 1 isolated; `allocated_margin` is non-zero only for isolated.
- `liquidation_price` "0" means none (about 47% of positions). Values can be absurdly far away (BTC short: 394,261); hide when far from mark.
- `total_funding_paid_out` can be negative. It appears to be the net change to the account (negative = paid), but the name says the opposite: UNVERIFIED, do not label it strongly.
- `account_trading_mode` 0 classic, 1 unified. `transaction_time` is microseconds.
- `realized_pnl` is per current position.

Binary options (`bo_positions`, Core; LIVE):
```json
{"market_id":26084,"sign":1,"size":"30.0000","entry_quote":"23.700000","avg_entry_price":"0.79"}
```
`sign` 1 Up, -1 Down; payout 0 to 1 USDC per share (DOC). Price from `/events?market_ids=` in `order_books[].stats`: `mid_price` (Up side); Down = 1 - mid. **`mid_price` is often `""`** (5 of 7 markets): fall back to cost. `orderBookDetails` returns empty for these markets. Zero-size rows occur. Markets last minutes, so carrying at cost (already in TAV) is acceptable for v1.

## 7. Assets

`assetDetails` item: `asset_id, symbol, decimals, index_price, margin_mode (enabled|disabled|priced_only), loan_to_value, liquidation_threshold, l1_address, multiplier`. `index_price` is USD. LIVE prices existed for all assets, LIT included (2.64). `l1_address` is the zero address for ETH; the others are Ethereum contracts on Core and Robinhood Chain contracts on RH.
RH tickers equal real stock tickers (AAPL, SPY), so badge them with the deployment.

## 8. Auth

| Public (LIVE) | Needs auth token (LIVE 400/20001) |
|---|---|
| account, accountsByL1Address, accountMetadata, assetDetails, systemConfig, publicPoolsMetadata (without account_index), pnl, positionFunding, trades by account, transfer/history and withdraw/history (**CORRECTED: Core only**; on RH withdraw/history returns 400/20001 and transfer/history a misleading 400/21100), pnlLeaderboard, events, WS `account_all`, WS `user_stats` | accountActiveOrders, accountLimits, l1Metadata, leases, publicPoolsMetadata with account_index |

No auth is needed for the whole portfolio view. Only open orders are missing. If ever wanted, the user can create a read-only `ro:` token (DOC); do not build this in v1.
`accountTxs` and `txs` returned a CloudFront HTTP 403 HTML page on every try while other endpoints worked. Not needed.
`GET /api/v1/pnl?by=index&value=<idx>&resolution=1d&start_timestamp=<s>&end_timestamp=<s>&count_back=N` is public and could feed a history chart.

## 9. Rate limits

- DOC: keyless/standard = **60 requests per rolling minute per IP, per deployment base URL**. Weights matter only for higher tiers or when 24000/weight < 60 (none of our endpoints). RH has the same 60.
- DOC: limits apply per IP **and** per L1 address. Exceeding gives HTTP 429 or 405; firewall cooldown is 60 s, API-server cooldown is `weight/(totalWeight/60)` seconds.
- LIVE: about 50 requests/minute for several minutes produced no 429. The limit was not deliberately hit.
- WebSocket (DOC): send a frame at least every 2 minutes; Core allows 50 connections per IP and 200 unique accounts; RH 255 and 5000. Opening one costs REST budget.
- LIVE latency from Korea: 0.1 to 0.5 s typically.

## 10. Failure modes and handling

| Case | Handling |
|---|---|
| 400 + 21100 on `account` | Success with no account; cache as empty. CORRECTED: only on `account`; RH `transfer/history` returns 21100 for accounts that exist |
| 400 + other code | Error; keep stale data |
| 403/5xx with HTML body | Check status/content type before JSON parsing; keep stale |
| 429/405 | Back off 60 s, keep stale |
| Pool call fails | Keep last pool price with its timestamp, or fall back to `entry_usdc` flagged as estimate; never value at 0 |
| Pool returned is not the one requested | Treat as failure |
| Unknown asset_id | Show quantity, mark price missing |
| One deployment fails | Core and RH are independent sources |

WS alternative (LIVE): subscribe `{"type":"subscribe","channel":"account_all/<index>"}`; snapshot in about 0.2 s. It is per account index, its `assets` may be null on updates (DOC). REST is simpler for refresh-on-launch; recommended.

## 11. Fixtures

Bodies are real; `pool_info.daily_returns` and `share_prices` are cut to 2 rows, and accounts use `active_only=true`. `expected_totals.json` holds formula output for each account fixture against the sibling price/pool fixtures (good unit-test oracle). Two entries carry notes on why they must not be compared to the leaderboard.

## 12. Not verified

- Why two leaderboard rows (`0x2b804617...`, `0x457Afbbc...`) disagree with both the account state and the `pnl` endpoint.
- Following `next_cursor`; actual 429 body.
- Sign meaning of `total_funding_paid_out`; interest on negative USDC.
- Withdrawals in progress: CORRECTED, resolved in section 3 (missing, must be added). Still open: deposits in flight, RH withdrawals in flight, and the unit of a non-zero `getPendingBalance`.
- Net-of-fee value for user pools.

## Sources
https://docs.lighter.xyz/llms.txt , https://docs.lighter.xyz/developers/reference/rate-limits.md , https://docs.lighter.xyz/developers/robinhood-chain/overview.md , https://docs.lighter.xyz/trading/multi-asset-margin.md , https://docs.lighter.xyz/trading/pnl-and-total-account-value.md , https://docs.lighter.xyz/developers/integration-guides/manage-public-pools.md , https://docs.lighter.xyz/about-lighter/lit-utility.md , https://docs.lighter.xyz/developers/binary-options/positions-and-settlement.md , https://github.com/elliottech/lighter-python (openapi.json)
