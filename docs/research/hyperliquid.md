# Hyperliquid account valuation

Researched 2026-12-28 (KST) against mainnet. Tags: **LIVE** = observed in a response, **DOC** = stated in official docs, **UNVERIFIED** = neither.

- REST: `POST https://api.hyperliquid.xyz/info`, `Content-Type: application/json`, no key (LIVE)
- WebSocket: `wss://api.hyperliquid.xyz/ws`, no key (LIVE)
- Fixtures: `D:\projects\own-debank\fixtures\hyperliquid\` (listed at the end)

## 1. Total equity

Read the mode with `{"type":"userAbstraction","user":"0x..."}`. It returns a bare JSON string.

| Mode string | Total equity in USD |
|---|---|
| `default`, `disabled` (standard) | `SPOT + OUTCOME + PERP + BL + VAULT + STAKE` |
| `unifiedAccount` | `SPOT + OUTCOME + BL + VAULT + STAKE` |
| `portfolioMargin` | `SPOT + OUTCOME + VAULT + STAKE` |
| `dexAbstraction` (discontinued) | Use the standard formula and flag it as approximate. UNVERIFIED: 0 accounts seen in the 205 mode lookups made, nor in 218 more leaderboard addresses during verification |

```
SPOT    = sum(balance.total * px(token))                      spotClearinghouseState, coins without "+"
OUTCOME = sum(balance.total * markPx("#"+enc))                coins named "+<enc>"; see section 6 for the fallback rule
PERP    = sum over EVERY dex(marginSummary.accountValue * px(dex.collateralToken))
BL      = sum((supply.value - borrow.value) * px(token))      borrowLendUserState
VAULT   = sum(equity)                                         userVaultEquities, already USD
STAKE   = (delegated + undelegated + totalPendingWithdrawal) * px(HYPE)
px(USDC)= 1; px(other) = spot markPx of its USDC pair
```

All of these are LIVE. Signs matter: `total` can be negative under portfolio margin.

### Why nothing is counted twice

- **Standard.** Perp collateral, spot, and manually supplied funds are three separate pots. All are added.
- **Unified.** Spot USDC `total` already contains perp equity: cross and isolated margin and unrealized PnL. Adding `PERP` double counts. Docs agree: spot state is the source of truth and per-dex perp states "are not meaningful" as balances (DOC). Manual supply/borrow is *not* in spot `total`, so `BL` is added.
- **Portfolio margin.** Spot `total` contains perp equity **and** the automatic supply/borrow. `BL` is therefore only a breakdown. Identity, exact in both borrow and supply cases (LIVE): `total = supplied - borrowed + perp equity in that token`. Example: `-57298.03 + 25814.86 = -31483.17`.
- `hold` is a part of `total`, and is negative for some portfolio-margin accounts. Never add or subtract it.
- Unrealized PnL is inside `accountValue` (standard) or spot `total` (other modes). Never add it.

For display in unified/portfolio modes, show `spot USDC total - PERP(USDC dexes)` as "free USDC" and `PERP` as the perp protocol row. The rows then sum to the true total. Do this per collateral token (0 USDC, 235 USDE, 268 USDT0, 360 USDH).

### Check against the portfolio endpoint

`{"type":"portfolio","user":"0x..."}`, last point of `day.accountValueHistory`, which is computed at request time. Calculated total uses `markPx`. The requests were seconds apart, so small gaps are price movement. "Naive" adds every bucket regardless of mode.

| Account | Mode | Portfolio | Calculated | Diff | Naive |
|---|---|---:|---:|---:|---:|
| 0x617eb09d..f97 | unified, 15 perps, 2 isolated | 868,519.48 | 868,519.48 | 0.00 | +66.9% |
| 0x48ec0004..faf | unified + perps + manual supply | 424,781.04 | 424,781.04 | 0.00 | +30.3% |
| 0x951eabac..37d | unified, only manual supply | 421,210.93 | 421,210.93 | 0.00 | |
| 0xd6100868..c73 | unified, manual borrow 743k | 790,968.33 | 790,975.33 | +7.00 | |
| 0x0a3343b6..349 | unified + HLP + staking | 2,108,707.65 | 2,108,714.10 | +6.45 | +6.6% |
| 0x2b804617..f4b | unified, vault leader | 1,766,914.61 | 1,767,046.56 | +131.95 | |
| 0x9ce29d16..59a | unified, USDC/USDT0/USDH | 993.72 | 993.72 | 0.00 | |
| 0x6410b088..bcd | portfolio margin, borrowing | 55,795.19 | 55,787.66 | -7.53 | +100.0% |
| 0xee3e30da..b7a | portfolio margin | 455,596.72 | 455,596.72 | 0.00 | +100.0% |
| 0xe867fbda..78e | portfolio margin + staking | 76,921,300 | 76,922,308 | +0.0013% | +26.0% |
| 0xac1b1cc2..f92 | portfolio margin | 864,129.49 | 864,125.78 | -3.72 | +96.4% |
| 0xcfdd8cc4..eb5 | portfolio-margin sub-account | 4,853.49 | 4,853.49 | 0.00 | +69.7% |
| 0x0afe2b93..465 | disabled, all buckets | 717,493.11 | 717,401.31 | -91.80 (-0.013%) | |
| 0x33ad48ed..16e | disabled, 7 dexes incl. USDE | 1,260,029.34 | 1,260,020.64 | -8.70 | |
| 0x25773676..897 | disabled, 94 outcome sides | 14,915,524.48 | 14,915,440.52 | -83.97 | |
| 0x420a4ed7..e66 | default, 3 pending unstakes | 787,612.75 | 787,612.75 | 0.00 | |
| 0x71098ed1..978 | default, spot + perp + staking | 143,688.75 | 143,686.93 | -1.83 | |
| 0x5db8407a..18c | default, 45.5M | 45,513,930.16 | 45,513,930.16 | 0.00 | |

For 0x33ad and 0x25773 the gap equals the perp equity change between the two requests (+8.70, +84.01), read from `perpDay`. HLP itself also matched to $5 in $140M.

**Independent re-check (LIVE, 2026-12-28).** 68 other leaderboard accounts (44 unified, 12 default, 8 portfolio margin, 4 disabled) and 11 outcome holders, marks fetched alongside: 47 of the 68 matched within $0.01. Largest gap 0.040% ($1,045 on $2.60M, a staking-only account, so purely the HYPE mark moving between requests). No formula failure. For live checks against `portfolio`, allow about 0.05%, not 0.02%.

Notes on `portfolio`:
- `day` = total account; `perpDay` = `PERP` only (LIVE).
- Sub-accounts are **not** included in the master's value. 0xe4c6ae25 reported 25,338.91 while its subs held 60k+ (LIVE).
- HyperEVM balances are **not** included (LIVE): 0x60ff1fd2..df9 held 365,176 HYPE on HyperEVM (about $25M) while `portfolio` and the formula both gave $1.776M. Add chain 999 separately, without double counting.
- Unclaimed referral rewards are **not** included (LIVE): 0x5e233fd4..ebc had $15.28 and 0x1d120ac6..d92 $238.60 unclaimed, and both matched `portfolio` to the cent without them.
- It is a good checksum, and a fallback total when one bucket fails. It has no breakdown.
- History arrays give a free value chart.

## 2. Spot balances and prices

`{"type":"spotClearinghouseState","user":"0x..."}` (weight 2)

```json
{"balances":[
  {"coin":"USDC","token":0,"total":"-31483.17273209","hold":"-31483.17273209","entryNtl":"0.0","ltv":"0.0","borrowed":"57298.0296131"},
  {"coin":"HYPE","token":150,"total":"1255.49662931","hold":"1255.49662931","entryNtl":"0.0","ltv":"0.65","supplied":"1255.49662931"}],
 "portfolioMarginEnabled":true,"portfolioMarginRatio":"0.5998061686", "tokenToAvailableAfterMaintenance":[[0,"32160.85445599"]]}
```

- Amounts are decimal strings in whole tokens. Do not apply `weiDecimals` (LIVE).
- `token` is the **token index**. Outcome balances have no `token` field, so it must be optional (LIVE).
- `entryNtl` is cost in quote units. It is 0 for USDC and for supplied assets.
- `supplied`, `borrowed`, `spotHold`, `ltv` appear only under portfolio margin (LIVE).

### Token index versus pair name

`{"type":"spotMeta"}` or `{"type":"spotMetaAndAssetCtxs"}` (weight 20). HYPE is token 150; its USDC pair has index 107, so its price key is `@107`. HYPE also has `@207` (USDT0), `@232` (USDH), `@255` (USDE).

Resolve: token index -> `universe` entry with `tokens == [idx, 0]` -> `name` (`@N` or `PURR/USDC`) -> price. If there is no USDC pair, use another quote and multiply by that quote's price. Prefer the USDC pair always: KNTQ has a dead `@254` USDH pair at 0.20712 beside the live `@334` at 0.19363. 179 of 528 tokens (one of them USDC) are not the base of any pair and so have no price here: show the amount with an unknown value.

**Trap (LIVE): join asset contexts by `coin`, never by array position.** The context array had 1,313 rows for 363 pairs and 292 pairs were misaligned. `universe[72]` is `@73`, but `assetCtxs[72]` is `@72`. The docs sample has no `coin` field and suggests positional joining.

### Which price

| Source | Weight | Size | Notes (LIVE) |
|---|---|---|---|
| `spotMetaAndAssetCtxs` `markPx` | 20 | 392 KB | Reproduces the portfolio endpoint to the cent |
| `{"type":"allMids"}` | 2 | 28 KB | Spot, outcomes, main-dex perps. Good for liquid tokens |
| `{"type":"allMids","dex":"ALL_DEXS"}` | 2 presumed | 36 KB | Same plus HIP-3 perps. Works, but `ALL_DEXS` is undocumented |
| WS `sac` | none | 48 KB compressed | Spot + outcome marks, by coin |

REST ignored `Accept-Encoding`; responses are not compressed. Mid versus mark: HYPE about 0.01% apart, USDH 0.3%, thin outcomes far more. `midPx` can be null while `markPx` is valid. Never read a null mid as zero. Do not assume stablecoins equal 1; use their pair price.

UBTC/UETH/USOL are Unit-wrapped assets that the official UI shows as BTC/ETH/SOL (DOC).

## 3. Perps, main dex and HIP-3

`{"type":"perpDexs"}` (weight 20): element 0 is `null` (the main dex, addressed as `""`). Today: `xyz, flx, vntl, hyna, km, abcd, cash, para, mkts, io`. Fetch it, do not hard-code.

`{"type":"allPerpMetas"}` (weight 20, 96 KB): same order; gives `collateralToken`, `universe`.

| Collateral | Dexes (LIVE) |
|---|---|
| 0 USDC | main, xyz, abcd, para, mkts, io |
| 235 USDE | hyna |
| 268 USDT0 | cash |
| 360 USDH | flx, vntl, km |

`{"type":"clearinghouseState","user":"0x...","dex":"xyz"}` (weight 2 each; omit `dex` for main). There is **no** all-dex REST form: `"dex":"ALL_DEXS"` returns HTTP 500 here.

```json
{"marginSummary":{"accountValue":"58518.815915","totalNtlPos":"29266.77","totalRawUsd":"29252.045915","totalMarginUsed":"29266.77"},
 "crossMarginSummary":{"accountValue":"58518.815915"},"withdrawable":"29252.045915",
 "assetPositions":[{"type":"oneWay","position":{"coin":"xyz:MU","szi":"38.636","leverage":{"type":"cross","value":1},
  "entryPx":"757.25","positionValue":"29266.77","unrealizedPnl":"9.659","returnOnEquity":"0.000330142","liquidationPx":null,
  "marginUsed":"29266.77","maxLeverage":10,"cumFunding":{"allTime":"56.032273","sinceOpen":"4.365434","sinceChange":"4.365434"}}}],
 "time":1798392051963}
```

- Values are in the dex's collateral token, not always USD.
- `accountValue = totalRawUsd + sum(signed notional) = crossMarginSummary.accountValue + sum(isolated marginUsed)` (LIVE). Use `marginSummary`; `crossMarginSummary` misses isolated positions.
- Side = sign of `szi`. Mark = `positionValue / abs(szi)`. No separate price call is needed for positions.
- `unrealizedPnl = (mark - entryPx) * szi` (LIVE to rounding). It excludes funding.
- `liquidationPx` can be null. `leverage.rawUsd` exists only for isolated.
- `cumFunding`: **positive = paid by the user**, negative = received. LIVE: `sinceOpen` 4.37 against ledger payments of -3.92 over 7 days. Show `-sinceOpen`.
- Current rate: `funding` in `{"type":"metaAndAssetCtxs","dex":"xyz"}`, an hourly fraction (DOC). Optional for a portfolio view.
- Delisted markets keep stale prices (`hyna:BTC` mid 76,888 while BTC is 49,902). Use each position's own `positionValue`.

## 4. Vaults, staking, borrow/lend

**Vaults**, `{"type":"userVaultEquities","user":"0x..."}` (weight 20)
```json
[{"vaultAddress":"0xdfc24b077bc1425ad1dea75bcb6f8158e10df303","equity":"972450.626175","lockedUntilTimestamp":1733743542040}]
```
`equity` is USD and includes a leader's own stake in vaults they lead (LIVE). There is no name: call `{"type":"vaultDetails","vaultAddress":"0x..."}` (weight 20) once per vault and cache it. HLP is the address above. `vaultSummaries` returned `[]`.

**Staking**, `{"type":"delegatorSummary","user":"0x..."}` (weight 20), in HYPE
```json
{"delegated":"10177.42129284","undelegated":"166.28777897","totalPendingWithdrawal":"569.10206503","nPendingWithdrawals":3}
```
All three are disjoint, absent from spot, and all counted by the portfolio endpoint (LIVE). Unstaking takes 7 days (DOC). Per-validator rows come from `{"type":"delegations"}`; the pending start time from `{"type":"delegatorHistory"}`, entries `withdrawal` with `phase: initiated`. Both are detail-screen calls.

**Borrow/lend**, `{"type":"borrowLendUserState","user":"0x..."}` (weight 20)
```json
{"tokenToState":[[0,{"borrow":{"basis":"0.0","value":"0.0"},"supply":{"basis":"56330.49828139","value":"56806.16987769"}}]],"health":"healthy","healthFactor":null}
```
Use `value`, in token units, including interest. APYs: `{"type":"allBorrowLendReserveStates"}` (weight 20). Skip the user call for portfolio margin totals.

## 5. Sub-accounts

`{"type":"subAccounts","user":"<master>"}` (weight 20) returns `null` or a list with `name`, `subAccountUser`, `clearinghouseState`, `spotState`. The perp state is the **main dex only** (LIVE).

**CORRECTED (LIVE): the inline `spotState` of `subAccounts` is also incomplete.** For a `portfolioMargin` sub it omits the supplied/borrowed balances. Sub 0xe4c4f035..df7 (worth $1,448,760) came back as `{"portfolioMarginEnabled":true,"balances":[]}`, while a direct `spotClearinghouseState` showed -1,567,529.94 USDC and 43,000.16 HYPE. `subAccounts2` returned the full balances. Never value a sub from the inline `subAccounts` state.

`{"type":"subAccounts2", ...}` returns `dexToClearinghouseState` for every dex (LIVE), but is undocumented and may change.

Each sub-account has its own mode, vaults, staking and lending. A master in `portfolioMargin` had a sub also in it; a `disabled` master had a `disabled` sub; **modes are not inherited** (LIVE): unified master 0x484bc160..2f8 has `unifiedAccount`, `portfolioMargin`, `default` and `disabled` subs. Read `userAbstraction` for each sub. Value every sub as an independent address and add it to the master. If a user also enters the sub address, de-duplicate. One sampled master had 60 subs, so fetch subs lazily.

**CORRECTED: do not use the inline `subAccounts` states to skip empty subs.** Two of the six subs of 0x484bc160 look empty inline but are not (LIVE): 0x74d8f3d9..116 ($508.78, portfolio margin) and 0xe4d40fc3..840 ($100.00, only on dex `xyz`). Use one `portfolio` call per sub (weight 20) as the emptiness test and as a cheap total, then fetch details on demand. 60 subs cost 1,200 weight, a full minute's budget, so queue them.

`{"type":"userRole"}` (weight 60) tells `user | agent | vault | subAccount | missing`. Call only once, when an address looks empty: an agent (API wallet) address returns empty data (DOC).

## 6. HIP-4 outcomes

Present and active: 399 live outcomes, 22 questions (LIVE). Balances arrive in `spotClearinghouseState`:
```json
{"coin":"+812190","total":"105.0","hold":"0.0","entryNtl":"95.37668911"}
```
`enc = 10*outcome + side`. Balance `+812190` is priced at `#812190`, meaning outcome 81219, side 0. Shares pay 0 to 1 USDC; every live outcome is USDC quoted. Value = `total * markPx`.

- Names: `{"type":"outcomeMeta"}` (weight 20 presumed, 139 KB). Fetch only when a `+` balance exists and its ID is unknown. Names are mostly `template:<id>`, with parameters in `description`; `{"type":"outcomeTemplates"}` has the text. Settled: `{"type":"settledOutcome","outcome":95}` returns `settleFraction`.
- **Fallback trap (LIVE).** A question's `fallbackOutcome` that never traded has `markPx` 0.5, and `allMids` also says 0.5. The portfolio endpoint values its side 0 at 0. On 0x25773676 this was a $53,406 overstatement across six balances. Rule: if `floor(enc/10)` is a `questions[].fallbackOutcome` and side is 0, value it at 0.
- CORRECTED (LIVE): side 1 is not a practical case. All 21 fallback outcomes had `circulatingSupply` 0 on side 1, and none had traded (all marks 0.5, no volume). Two more holders, 0x2d6efe28..1e1 and 0xa77ce36b..bd9, confirmed the side 0 = 0 rule: they matched `portfolio` to $0.04 and $0.02, against overstatements of $6,166 and $1,086.50 at 0.5. A fallback that has traded is still UNVERIFIED.
- Null `midPx` alone does not mean zero: `+811831` had a null mid and was valued at its 0.973 mark.

## 7. Limits and request weights

1,200 weight per minute per IP (DOC). No 429 was triggered here, so its body and headers are UNVERIFIED. Weight 2: `allMids`, `clearinghouseState`, `spotClearinghouseState`, `l2Book`. Weight 60: `userRole`. Other documented info calls: 20.

### Minimal refresh over REST

Per address:

| Call | Weight |
|---|---:|
| `userAbstraction` | 20 |
| `spotClearinghouseState` | 2 |
| `clearinghouseState` x 11 dexes | 22 |
| `userVaultEquities` | 20 |
| `delegatorSummary` | 20 |
| `borrowLendUserState` (skip for portfolio margin) | 20 |
| `subAccounts` (hourly is enough) | 20 |
| **Total** | **124** (104 without subs) |

Shared per refresh: `spotMetaAndAssetCtxs` 20 for exact marks, or `allMids` 2 for a light refresh. Daily cache: `perpDexs` 20, `allPerpMetas` 20, `spotMeta` 20. A first run is therefore about 184 for one address; later refreshes 144 with exact marks or 126 with `allMids`. That allows about 8 or 9 single-address refreshes per minute. Optional checksum: `portfolio` 20.

### Lighter alternative over WebSocket

One connection returned everything below. CORRECTED (LIVE, 4 runs): 360-610 ms including the connection handshake; about 120-140 ms after it opens.

| Subscription | Gives | Size |
|---|---|---|
| `{"type":"allDexsClearinghouseState","user":U}` | Every dex's perp state | 9 KB for 15 positions |
| `{"type":"spotState","user":U}` | Spot balances | 0.3 KB |
| `{"type":"webData3","user":U}` | `abstraction`, `totalVaultEquity` | 0.7 KB |
| `{"type":"sac"}` | Spot and outcome marks | 48 KB (250 KB decoded) |

Send `{"method":"subscribe","subscription":{...}}`, take the first message of each, then disconnect. Info calls also run on it: `{"method":"post","id":1,"request":{"type":"info","payload":{"type":"delegatorSummary","user":U}}}`.

- `sac`/`pac`: base64, then **raw** DEFLATE, then JSON (LIVE).
- Dexes arrive keyed by name in **alphabetical** order, not `perpDexs` order (LIVE). Match by name.
- `webData3` has no `abstraction` key for `default` accounts (LIVE). It also works over REST, undocumented.
- CORRECTED: do not take the mode from `webData3`. `abstraction` is missing from the documented `WebData3` interface, and the docs say undocumented fields there will be removed (DOC). Its absence would then read as `default` and double count. Post `userAbstraction` on the same socket instead (LIVE, works).
- `webData3` gives `totalVaultEquity` per dex, in `perpDexStates[]`: sum them. There is no per-vault split (LIVE).
- `sac` and `pac` are documented. The first message is a snapshot; later ones hold only changed coins and fields (DOC).
- Limits: 10 connections, 10 unique users, 30 new connections per minute (DOC).

Avoid `webData2`: 320 KB per call.

## 8. Failure modes

| Case | Result (LIVE) |
|---|---|
| Malformed address | HTTP 422, plain text `Failed to deserialize the JSON body into the target type` |
| Unknown dex | HTTP 500, body `null` |
| Unused address | HTTP 200 with zeros, mode `default`, `subAccounts` null, role `missing` |
| Unsupported type | HTTP 422 |

App rules:
- The mode and spot state must come from the same refresh. If the mode call fails, use the cached mode; without one, show no total, because guessing can double it.
- If one dex fails in standard mode, keep that dex's last value and timestamp. In the other modes the total is unaffected; only position rows are stale.
- Parse numbers from strings with a decimal type. Treat unknown fields and modes leniently.

HyperEVM (chain 999) balances are not part of this API's balances; read them as a normal EVM chain. CORRECTED: `portfolio` does not include them, nor unclaimed referral rewards (evidence in section 1).

- Unclaimed rewards: `{"type":"referral","user":U}` (weight 20). Top-level `unclaimedRewards` is token 0 (USDC) only; other tokens are in `tokenToState` as `[tokenIndex, {unclaimedRewards, builderRewards, ...}]` (LIVE: 0xcac2edcd had 1,968.10 USDC plus 36.68 USDE). Show as an optional separate row.
- `spotMeta` `evmContract` links Core tokens to HyperEVM ERC-20s, so Core marks can price them. **Trap (LIVE):** the USDC entry, 0x6b9e7731..a24, is not an ERC-20 (`symbol()` reverts). USDC on HyperEVM is 0xb88339CB7199b77E23DB6E890353E22632Ba630f, 6 decimals. UBTC's entry is a real ERC-20 (8 decimals = `weiDecimals` 10 + `evm_extra_wei_decimals` -2).

## 9. Fixtures

- `account_*.json` (11): mode, spot, perps, vaults, staking, lending, marks, portfolio and an `expected` block, for formula tests. `account_standard_all_buckets` and `account_portfolio_margin_borrowing` were captured seconds apart, so allow 0.02% tolerance against `portfolioTotal`.
- CORRECTED: 10 of the 11 reproduce `expected.computedTotal` from their own contents. `account_unified_collateralized_borrow.json` does not: it holds 6.999939115 supplied UBTC (token 197) but its `spotAssetCtxs` lacks UBTC's mark, `@142`, so it yields 441,832.37 instead of 790,975.33. The implied missing `markPx` is 49878. Recapture it or add that value, else its test fails. The formula itself is right: a live re-check of the account gave 804,478.58 against 804,240.19 (0.03%, price movement).
- `outcome_fallback_valuation.json`, `spotAssetCtxs_misaligned_sample.json`: the two traps.
- Metadata: `spotMeta`, `perpDexs`, `allPerpMetas`, `metaAndAssetCtxs_xyz`, `allMids_ALL_DEXS`, `outcomeMeta`, `settledOutcome_95`, `allBorrowLendReserveStates`.
- Others: `subAccounts`, `subAccounts2`, `delegations`, `webData3_unified`, `empty_account`, `ws_allDexsClearinghouseState` (positions trimmed to one per dex, so its sums do not reconcile), `ws_spotState`.

Addresses came from the public leaderboard, public trades, validator list and HLP follower list.

## Sources

- https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint (also `/spot`, `/perpetuals`)
- https://hyperliquid.gitbook.io/hyperliquid-docs/trading/account-abstraction-modes
- https://hyperliquid.gitbook.io/hyperliquid-docs/trading/portfolio-margin
- https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits
- https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/asset-ids
- https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/websocket/subscriptions
- https://hyperliquid.gitbook.io/hyperliquid-docs/hypercore/staking
