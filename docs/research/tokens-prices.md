# Token discovery and pricing

Measured 2026-12-27/28 from one residential connection in East Asia. Latencies are single samples from a Python client that opens a new TLS connection per request, so a pooled Rust client should do better.
Labels: **LIVE** = observed in this research. **DOC** = stated by official docs, not exercised. **UNVERIFIED** = could not confirm. **CORRECTED** = changed by a second, independent live check on 2026-12-28 (test wallets `0xF977814e90dA44bFA03b6295A0616a897441aceC`, `0x28C6c06298d514Db089934071355E5743bf21d60`, `0x0D0707963952f2fBA59dD06f2b425ace40b492Fe`).
Sample wallet: `0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045` (public, spam-heavy).

## 1. Recommendation

1. **Discover balances, keyless (default).** Embed a token list (about 21k contracts, about 0.5 MB). For each chain send `eth_call` with **no `to`** and a 140-byte scanner program followed by packed token addresses. It returns only non-zero balances. Chunk at 1,500 tokens (2,000 also worked). **CORRECTED:** prefer the state-override form in section 2; the no-`to` form fails outright for wallets holding more than 384 tokens of one chunk.
   - LIVE end to end: 8 chains, 19,299 tokens, 14 calls, 6 in parallel: **2.18 s, 777 KB up, 11 KB down, 0 errors, 786 non-zero balances**.
   - Pricing those 786: 8 DefiLlama calls, **0.96 s**, 624 priced.
2. **Native balances.** `eth_getBalance`, JSON-RPC-batched with `eth_blockNumber`. **CORRECTED:** drop ERC-20 mirrors of the native coin from the scan list or it is counted twice (section 7, rule 8).
3. **RPC order per chain.** User's QuickNode URL if set, then publicnode, official RPC, dRPC (table in section 3). Rotate on HTTP 4xx/5xx or JSON-RPC error; halve the chunk on size, gas or initcode errors.
4. **Prices.** DefiLlama `coins.llama.fi` at 100 ids per GET. Gaps go to DexScreener `tokens/v1` (30 per call). Natives and majors fall back to CoinGecko keyless `simple/price` by id. Otherwise show the last cached price with its timestamp.
5. **24h change.** DefiLlama `/percentage`, only for displayed tokens, lower priority than price.
6. **Long tail.** Manual "add token by address"; optional Routescan (Ethereum, Avalanche, Mantle); optional QuickNode `qn_getAssetTransfers` to learn which contracts a wallet ever received. Always re-read the balance with the scanner.
7. **Spam.** The curated list is the main filter. Add a liquidity check for large values, because **DefiLlama confidence does not measure liquidity** (section 7).

Do not depend on `qn_getWalletTokenBalance`: only an Ethereum version is documented, the add-on is missing from the current catalogue, and it returned 8,899 mostly-spam items for the sample wallet.

## 2. Compact balance scanner (LIVE)

Multicall3 `balanceOf` needs 224 bytes (448 hex chars) of calldata per token. The scanner needs 20 bytes (40 hex chars), about 11x less upload.

Request:

```json
{"jsonrpc":"2.0","id":1,"method":"eth_call","params":[{"data":"0x<CODE><70a08231><owner left-padded to 32 bytes><token0 20 bytes><token1 20 bytes>..."},"latest"]}
```

CODE (140 bytes, hand-assembled for this research; no PUSH0, so it does not need Shanghai):

```
602461008c6000396100b061010052610200610120525b610100513881101561007e57601481604c396000606052602060606024600060405162061a80fa3d601f10161561005457606051156100725761005b565b6000196060525b610120518181526060518160200152604001610120525b60140161010052610016565b610120516102009003610200f3
```

Decode: result is a sequence of 64-byte records `(uint256 p, uint256 balance)`.
- `index = (p - 176) / 20`, where 176 = 140 code bytes + 36 calldata-template bytes.
- `balance == 2^256-1` means the call reverted or returned under 32 bytes: treat as **unknown, keep the cached value**, not zero.
- Tokens absent from the result have balance zero.
- Each inner call is capped at 400,000 gas, so one hostile token cannot consume the whole call.
- **CORRECTED (LIVE): 400,000 is too low for some tokens.** BSC TABOO `0x9abdba20edfba06b782126b4d8d72a5853918fd0` (needs about 0x90575 = 591,221 gas) and ELEPHANT `0xe283d0e3b8c102badf5e8166b73e02d96d92f688` (about 646,000) always come back as "unknown" although Multicall3 reads them as 0. Replace the PUSH3 `62061a80` with `620f4240` (1,000,000); the length stays 140 bytes. With the patch both resolve and the full BSC list still ran in 3 calls.
- **"Unknown" can be permanent.** 10 listed contracts (2 Ethereum, 7 BSC, 1 HyperEVM) have no code, and 2 more have code but no working `balanceOf`. Remove these at build time, otherwise "keep the cached value" never expires.

**CORRECTED: better request form (LIVE).** Put the same bytes in a state override instead of initcode:

```json
{"jsonrpc":"2.0","id":1,"method":"eth_call","params":[{"to":"0x00000000000000000000000000000000c0de0001","data":"0x"},"latest",{"0x00000000000000000000000000000000c0de0001":{"code":"0x<CODE><70a08231><owner><tokens>"}}]}
```

Decoding is unchanged. Neither the 384-hit nor the 2,448-token cap applies: 456 hits from 4,423 BSC tokens in one call, 1,000 forced hits on QuickNode (Ethereum, BSC, HyperEVM demo hosts). It worked on the publicnode hosts for Ethereum, Arbitrum, Base, Optimism, BSC, Polygon and Avalanche, plus arb1.arbitrum.io, mainnet.base.org, polygon.drpc.org, bsc-dataseed.bnbchain.org (11.6 s), api.avax.network, rpc.hyperliquid.xyz/evm and hyperliquid.drpc.org. Gas is then the limit: 5,599 Ethereum tokens ran out at 50M gas on publicnode and cloudflare-eth.com, while 1,500 passed on both. Keep chunks at 1,500. Fall back to the no-`to` form, then Multicall3, if an RPC rejects overrides. The 13 extra chains were not tested with overrides.

Second correctness check (LIVE): full CoinGecko lists on 8 chains, two exchange wallets, 1,500-token chunks against Multicall3 at 500. Zero balance differences; the only mismatches were the two gas-capped BSC tokens above. The no-`to` scanner also ran on the QuickNode demo hosts for all 8 chains (0.38-0.95 s).

First correctness check (LIVE): compared with Multicall3 over the first 500 tokens on 8 chains. All matched except one Ethereum run that compared two separate `latest` calls. Repeating it in one batch, both pinned to a block and at `latest`, gave zero differences; the likely cause is a balance changing between blocks.

Limits:

| Limit | Value | Label |
|---|---|---|
| Initcode size | 49,152 bytes, so at most (49152-176)/20 = 2,448 tokens. 2,734 (Base), 3,000 (Ethereum) and 3,256 (Arbitrum) failed with `max initcode size exceeded` | LIVE |
| Returned size | **CORRECTED, now LIVE:** 384 hits pass, 385 fail on 8 RPCs (`EVM error: CreateContractSizeLimit` or `max code size exceeded`). Hit in practice: wallet 0x0D07...92Fe on BSC failed with a 1,200-token chunk. Use the state override, or halve the chunk | LIVE |
| Gas | 1,500 tokens need 10-15M gas on Ethereum and 15-20M on BSC; 929 on HyperEVM need 15-20M. Below that the whole call fails with `out of gas` rather than returning wrong data | LIVE |
| Malformed address in list | Fails the whole call (`-32602 Invalid params`). One BSC list entry was malformed | LIVE |

The scanner also ran on Gnosis, Linea, Scroll, Sonic, Unichain, Mantle, Berachain, Monad, Plasma, Robinhood Chain, Ink, MegaETH and Katana (LIVE). **CORRECTED:** it also works on zkSync Era: `https://mainnet.era.zksync.io`, CoinGecko `zksync` list, 13 hits for the sample wallet, zero differences from single balanceOf calls over all 81 tokens (LIVE).

### Multicall3 (use as fallback)

Address `0xcA11bde05977b3631167028862bE2a173976CA11`, `aggregate3((address,bool,bytes)[])` selector `0x82ad56cb`, `allowFailure=true`, inner call `balanceOf(address)` selector `0x70a08231`. Code present on 22 of 23 probed chains; Blast had no answering RPC (LIVE). LI.FI lists different addresses for zkSync, Morph, XDC, Vana and Somnia.

Latency in ms by batch size (LIVE):

| Chain / RPC | 100 | 500 | 1000 | 2000 | Largest OK / failure |
|---|---|---|---|---|---|
| Ethereum publicnode | 294 | 253 | 726 | 1809 | 4000: HTTP 503 `Request body size limit reached` |
| Arbitrum publicnode | 144 | 313 | 412 | 778 | 3256: same 503 |
| Arbitrum arb1.arbitrum.io | 324 | 423 | 541 | 815 | 3256 ok, 1056 |
| Arbitrum dRPC | 237 | 329 | 404 | 513 | 3256 ok, 668 |
| Base publicnode | 338 | 356 | 797 | 1164 | 2734: same 503 |
| Base mainnet.base.org | 280 | 313 | 394 | 540 | 2734 ok, 845 |
| Optimism publicnode | 203 | 287 | - | - | 956 ok, 505 |
| Optimism mainnet.optimism.io | 742 | 1860 | - | - | 956 ok, 2488; response not gzipped (306 KB) |
| BSC publicnode | 263 | 385 | 413 | 526 | 4000: same 503 |
| BSC bsc-dataseed.bnbchain.org | 540 | 1744 | 3448 | 5167 | slow |
| Polygon publicnode | 170 | 457 | - | - | 749: `call returned result of length 119904 exceeding limit 100000` |
| Polygon dRPC | 243 | 405 | - | - | 749 ok, 370 |
| Avalanche publicnode | 561 | 1251 | - | - | 651 ok, 2075 |
| Avalanche api.avax.network | 823 | 1115 | - | - | 651 ok, 1294 |
| HyperEVM rpc.hyperliquid.xyz/evm | 149 | 338 | - | - | 930 ok, 476; not gzipped (298 KB) |
| HyperEVM dRPC | 386 | 344 | - | - | 930 ok, 419 |

The publicnode body cap falls between 896 KB (ok) and 1.22 MB (rejected). Safe Multicall3 batch everywhere: **500**.

## 3. Public RPCs (LIVE)

| Chain (id) | Primary | Fallback |
|---|---|---|
| Ethereum 1 | https://ethereum-rpc.publicnode.com | https://cloudflare-eth.com |
| Arbitrum 42161 | https://arbitrum-one-rpc.publicnode.com | https://arb1.arbitrum.io/rpc , https://arbitrum.drpc.org |
| Base 8453 | https://base-rpc.publicnode.com | https://mainnet.base.org , https://base.drpc.org |
| Optimism 10 | https://optimism-rpc.publicnode.com | https://optimism.drpc.org , https://mainnet.optimism.io |
| BSC 56 | https://bsc-rpc.publicnode.com | https://bsc-dataseed.bnbchain.org |
| Polygon 137 | https://polygon-bor-rpc.publicnode.com | https://polygon.drpc.org |
| Avalanche 43114 | https://avalanche-c-chain-rpc.publicnode.com | https://api.avax.network/ext/bc/C/rpc , https://avalanche.drpc.org |
| HyperEVM 999 | https://rpc.hyperliquid.xyz/evm | https://hyperliquid.drpc.org , https://rpc.hyperlend.finance |
| Gnosis 100 | https://gnosis-rpc.publicnode.com | https://rpc.gnosischain.com |
| Linea 59144 | https://linea-rpc.publicnode.com | https://rpc.linea.build |
| Scroll 534352 | https://scroll-rpc.publicnode.com | https://rpc.scroll.io |
| Sonic 146 | https://sonic-rpc.publicnode.com | https://rpc.soniclabs.com |
| Unichain 130 | https://unichain-rpc.publicnode.com | https://mainnet.unichain.org |
| Mantle 5000 | https://mantle-rpc.publicnode.com | https://rpc.mantle.xyz |
| Berachain 80094 | https://berachain-rpc.publicnode.com | https://rpc.berachain.com |
| Robinhood Chain 4663 | https://robinhood-rpc.publicnode.com | https://rpc.mainnet.chain.robinhood.com |
| Ink 57073 | https://ink-rpc.publicnode.com | https://rpc-gel.inkonchain.com |
| Monad 143 | https://rpc.monad.xyz | - |
| Plasma 9745 | https://rpc.plasma.to | - |
| MegaETH 4326 | https://mainnet.megaeth.com/rpc | - |
| Katana 747474 | https://rpc.katana.network | - |

Failures seen (LIVE):
- `1rpc.io`: retired or rate-limited mid-test on several chains (402, 410, 429). Do not ship.
- `polygon-rpc.com`: 401 `API key disabled`.
- `bsc.drpc.org`: 429 `You reached Public endpoint rate limit`.
- publicnode has no HyperEVM, Monad, Plasma, MegaETH, zkSync or Katana host at the names tried (404).
- `eth.drpc.org`, `eth.llamarpc.com`, `eth.merkle.io`: TLS handshake failed in both Python and curl. Cause unknown, possibly this network. Not judged as down.

Behaviour (LIVE):
- JSON-RPC batches worked on all 11 RPCs tried. **MegaETH returned them out of order; match by `id`.**
- 40 requests at concurrency 10 produced no errors on publicnode Ethereum, rpc.hyperliquid.xyz/evm and arbitrum.drpc.org. rpc.hyperliquid.xyz/evm nevertheless returned `-32005 rate limited` once in a later mixed run.
- Discovery by `eth_getLogs` on public RPCs is not viable: publicnode returned `Archive requests require a personal token` (Ethereum, Arbitrum) and `Please specify an address in your request` (Base).

Suggested chains: the eight required plus Gnosis, Linea, Scroll, Sonic, Unichain, Mantle, Berachain, Monad, Plasma, Robinhood, Ink, MegaETH, Katana. The extra 13 cost one small call each. Skip Blast (no working public RPC found).

## 4. Keyless indexers

**Routescan** (LIVE, no key):

```
GET https://api.routescan.io/v2/network/mainnet/evm/1/address/{address}/erc20-holdings?limit=100
```
```json
{"items":[{"chainId":"1","tokenAddress":"0x232CE3bd40fCd6f80f3d55A522d03f25Df784Ee2","tokenName":"Lighter","tokenSymbol":"LIT","tokenDecimals":18,"tokenQuantity":"27213000000000000000000","tokenPrice":"2.65","tokenValueInUsd":"72114.45","updatedAtBlock":26481093}],"link":{"next":"/v2/network/...&next=<token>","nextToken":"..."}}
```
- `tokenQuantity` is in base units; price and value are decimal strings in USD. Page size is capped at 100 (`limit=200` returned 100). 0.45-0.86 s per page.
- Coverage of chains tried: **only 1, 43114 and 5000 work**. 10, 56, 137, 999, 8453, 42161, 146, 130, 59144, 534352, 80094, 143, 9745, 57073, 4663, 100 and 81457 return 400 (`NO_BLOCKCHAINS_FOR_PARAMS` or `BLOCKCHAIN_NOTFOUND`).
- No rate-limit headers; the docs page was blocked from here, so limits are UNVERIFIED.

**Blockscout:** the public Base instance returned a Cloudflare 403 challenge, as reported for the Ethereum one (LIVE). Not pursued. Do not use public instances. The keyed PRO API is in section 6.

## 5. QuickNode

### Plan (DOC, https://www.quicknode.com/pricing.md)
Build: $49/mo, **80M credits, 50 requests/s**, 10 endpoints, $0.62 per extra 1M. That is the entry paid plan; which plan the user is on is unknown.

### Credits (DOC, https://www.quicknode.com/api-credits)
- 20 per call: Ethereum, Arbitrum, Base, Optimism, BSC, Polygon, Avalanche, Hyperliquid. The Hyperliquid page confirms HyperEVM works on every plan but not its per-call cost explicitly.
- 30: Gnosis, Scroll, Monad, MegaETH, zkSync. 40: Celo and others.
- Token API, Trace and Debug: "2x chain multiplier", i.e. 40 on Ethereum by my reading.
- Batch billing is not stated. Assume each inner call is billed.
- Computed: a 14-call scan costs 280 credits. At one refresh every 5 minutes, 24/7, that is about 2.4M/month, or 3% of Build.

### Balance methods

| Method | Chains | Access | Cost |
|---|---|---|---|
| `eth_call` scanner | All EVM chains on the endpoint | Core RPC | 20-30/call |
| `qn_getWalletTokenBalance` (v2) | Docs exist **only under Ethereum**; the Base, Arbitrum, BSC, Optimism, Unichain and Hyperliquid doc URLs are 404 and Polygon redirects to a blog post (LIVE) | "Token and NFT API v2 bundle" add-on (DOC) | 2x multiplier |
| `qn_getAssetTransfers` (Explorer API) | Ethereum, Base, Arbitrum, BSC, Polygon, Robinhood, Arc, Elysium. Not Optimism, Avalanche or HyperEVM (404) | "Eligible paid plans"; whether Build qualifies is UNVERIFIED | **500/request** |
| Blockbook `bb_getAddress` | Ethereum, Polygon docs | Separate add-on | UNVERIFIED |
| GoldRush multichain | 100+ chains claimed | Third-party add-on | From $50/mo |
| Multi-Chain Stablecoin Balance | 10+ networks, stablecoins only | Add-on | UNVERIFIED |

**Is the token add-on free?** UNVERIFIED. A search-engine snippet of the old marketplace page says "Starting from FREE" and $0/month. That page now redirects to `/indexed-data`, and `https://www.quicknode.com/add-ons` does not list the bundle (LIVE). The method docs still require it and link to `https://dashboard.quicknode.com/token-nft`. No sunset notice was found. The user can check in the dashboard.

`qn_getWalletTokenBalance` request (LIVE, against the public demo endpoint used in QuickNode's docs; do not ship that endpoint):

```json
{"jsonrpc":"2.0","id":1,"method":"qn_getWalletTokenBalance","params":[{"wallet":"0xd8da...6045","page":1,"perPage":100}]}
```
```json
{"result":{"address":"0xd8da...6045","ensName":"vitalik.eth","nativeTokenBalance":"5.993277369643463469","totalItems":8899,"totalPages":89,"pageNumber":1,
 "result":[{"name":"Anonymous AI","symbol":"ANON","decimals":"18","address":"0x00000000002514bf58ae82408e1e217f16a1dfa0","quantity_in":"200000000000000000000000","quantity_out":"0","total_balance":"200000000000000000000000","totalBalance":"200000000000000000000000"}]}}
```
- `decimals` is a **string**; `totalBalance` is in base units; `nativeTokenBalance` is a decimal in whole ETH. No prices. `perPage` max 100, `contracts` filter max 100.
- `perPage=100` returned 77 rows, so do not use a short page as the end marker; use `totalPages`.
- Without the add-on: HTTP 403, `{"code":-32609,"message":"token api is not enabled - enable the Token and NFT API add-on at marketplace.quicknode.com"}`. The demo endpoint returned this for its Base, Polygon, Arbitrum, Optimism and BSC hosts. That shows the add-on is off there, not whether those chains support it.

`qn_getAssetTransfers` (DOC): `params` is an **object**: `{"accounts":[up to 25],"direction":"in","filter":{"types":["fungible"],"excludeZeroValue":true},"limit":50,"cursor":null}`. Returns `data[].asset.address`, `amount.raw`, `page.cursor`. Store the last scanned block and send `filter.blocks.gte` later. Good for a manual deep scan, not every launch.

### One URL for many chains (DOC, https://www.quicknode.com/guides/quicknode-products/how-to-use-multichain-endpoint.md)

Yes, if **Multichain** is switched on for the endpoint; it is limited to the "newest pricing plans".

`https://{name}.{network}.quiknode.pro/{token}` ; Ethereum mainnet omits `{network}`.

| Chain | Segment | Label |
|---|---|---|
| Ethereum | none | DOC, LIVE |
| Base | `base-mainnet` | DOC, LIVE |
| BSC | `bsc` | DOC, LIVE |
| Avalanche | `avalanche-mainnet` + path suffix `/ext/bc/C/rpc` | DOC, LIVE |
| Arbitrum | `arbitrum-mainnet` | LIVE |
| Optimism | `optimism` | LIVE |
| Polygon | `matic` | LIVE. The CLI docs say the network *key* is `polygon` |
| HyperEVM | `hype-mainnet` + path suffix `/evm` | LIVE |
| Gnosis | `xdai` | LIVE |
| Linea | `linea-mainnet` | LIVE |
| Scroll | `scroll-mainnet` | LIVE |
| Sonic | `sonic-mainnet` | LIVE |
| Unichain | `unichain-mainnet` | LIVE |
| Mantle | `mantle-mainnet` | LIVE |
| Berachain | `bera-mainnet` | LIVE |
| Robinhood | `robinhood-mainnet` | LIVE |
| Ink | `ink-mainnet` | LIVE |
| Monad | `monad-mainnet` | LIVE |
| Plasma | `plasma-mainnet` | LIVE |
| MegaETH | `megaeth-mainnet` | LIVE |
| Katana | `katana-mainnet` | LIVE |

"LIVE" here means `eth_chainId` on `https://docs-demo.{segment}.quiknode.pro/` returned the right chain id.

App rule: accept one pasted URL, parse name and token, derive the others, and **confirm each with `eth_chainId`** before use. On mismatch or error use the public RPC. Allow a per-chain override. Docs also show an `x-token` header form, so accept base URL plus token too. Treat the URL as a secret: never log it.

## 6. Optional keyed free tiers

| Provider | Free limit | Balance call | Notes |
|---|---|---|---|
| Alchemy (DOC) | 30M CU/month, 300 CU/s | `POST https://api.g.alchemy.com/data/v1/{key}/assets/tokens/by-address` = 360 CU; `alchemy_getTokenBalances` = 20 CU | Balances, metadata and prices in one call; Ethereum and 30+ EVM chains; **CORRECTED:** Alchemy does serve HyperEVM RPC (`https://hyperliquid-mainnet.g.alchemy.com/v2/KEY`, DOC); whether the by-address endpoint covers it is UNVERIFIED. At most 3 addresses and 20 networks per request (DOC). About 83k calls/month. Check `error.partialErrors` |
| Ankr (DOC) | 200M credits/month (from search results); 50 requests/min on Advanced API | `ankr_getAccountBalance` = 700 credits | Includes USD values. Arbitrum, Avalanche, Base, BSC, Ethereum, Gnosis, Linea, Optimism, Polygon, Scroll (until 2027-01-06) and others. **No HyperEVM** |
| Blockscout PRO (DOC) | 100K credits/day, 5 requests/s; default 20 credits/call | `https://api.blockscout.com/v2/api?chain_id=1&module=account&action=...&apikey=` | 100+ chains. **Base is excluded from the free tier** |
| Moralis | UNVERIFIED | - | Search results conflict: 40K CU/day free versus "doesn't have a self-serve free plan". Its site blocked this machine; not pursued |

If one keyed provider is added, choose Alchemy: `{"addresses":[{"address":"0x..","networks":["eth-mainnet","base-mainnet","matic-mainnet"]}],"withMetadata":true,"withPrices":true}`. None is needed for version 1.

## 7. Prices

### DefiLlama (primary, keyless, LIVE)

```
GET https://coins.llama.fi/prices/current/ethereum:0x0000000000000000000000000000000000000000,ethereum:0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48
```
```json
{"coins":{"ethereum:0x0000000000000000000000000000000000000000":{"decimals":18,"symbol":"ETH","price":1594.6750479,"timestamp":1798391749,"confidence":0.999},
"ethereum:0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48":{"decimals":6,"symbol":"USDC","price":0.9998145289999999,"timestamp":1798391749,"confidence":0.999}}}
```
- `value_usd = raw_balance / 10^decimals * price`. Use on-chain decimals (CORRECTED: list decimals are sometimes wrong, section 8); use the response only as a cross-check. `coingecko:` ids omit `decimals`.
- **URL limit 9,000 characters**: 150 Ethereum ids (7,837) passed; 200 failed with HTTP 414 `URL too long ... max 9000 on this tier`. Use 100 ids.
- Unknown tokens are **omitted**, not null. Response keys keep the request's address case; normalise.
- 0.08-0.53 s per 100 ids. 30 rapid requests all returned 200. DOC: the free host is rate limited and signals 429, with no number published.
- Coverage of 100 CoinGecko-listed tokens per chain: Ethereum 72, Arbitrum 83, Base 59, Optimism 68, BSC 71, Polygon 62, Avalanche 61, HyperEVM 55.
- `timestamp` can be old: up to 41,623 s (11.6 h) in those samples. Show the age.
- Prefixes: `ethereum arbitrum base optimism bsc polygon avax hyperliquid xdai linea scroll sonic unichain mantle berachain monad plasma robinhood ink megaeth era katana`. HyperEVM is **`hyperliquid`** (`hyperevm` also worked for WHYPE).
- Native coin is the zero address on every one of those chains.

24h change:
```
GET https://coins.llama.fi/percentage/{coins}?period=24h
{"coins":{"ethereum:0x0000000000000000000000000000000000000000":1.0906940235274958}}
```
Units are percent. 67 of 100 returned; 200 ids gave 414. Portfolio change: `sum(value - value/(1+pct/100))`, skipping tokens without a figure.

**Confidence is not liquidity (LIVE):**

| Token | DefiLlama confidence | Wallet value shown | Deepest DexScreener pool |
|---|---|---|---|
| WHITE (Ethereum) | 0.99 | $303,699 | **$1,965**, $17/day volume |
| KNC (legacy, Ethereum) | 0.99 | $58,168 | $9,098 |
| MEH | 0.99 | $59,817 | $57,194 |
| SNOWMOON | 0.99 | $143,013 | $167,736 |

### Fallbacks

| Source | Batch | Limit | Notes |
|---|---|---|---|
| DexScreener `https://api.dexscreener.com/tokens/v1/{chain}/{a,b,..}` | 30 (31 did not error but added nothing) | **CORRECTED: 300/min is official** (https://docs.dexscreener.com/api/reference, DOC) | LIVE. `priceUsd` string, `liquidity.usd`, `priceChange.h24`. **CORRECTED: returns at most ONE pair per token, chosen by the server and not always the deepest** (LINK: $428,425 pool returned, deepest is $14.7M). Use it for price only. **Keep only pairs whose `baseToken.address` equals the query**: WHYPE returned base token `EGG` at $0.00007. HyperEVM slug `hyperevm` |
| DexScreener `https://api.dexscreener.com/token-pairs/v1/{chain}/{address}` | **1 token**, up to 30 pairs | 300/min (DOC) | **CORRECTED (added), LIVE.** Use this for liquidity checks: filter by `baseToken.address`, take the largest `liquidity.usd`. WHYPE had no pair with itself as base here either, so price wrapped natives from the native coin |
| GeckoTerminal `https://api.geckoterminal.com/api/v2/simple/networks/{net}/token_price/{a,b}` | 30 (31 gives 400) | About 5/min (DOC) | LIVE; too slow for bulk |
| CoinGecko `https://api.coingecko.com/api/v3/simple/price?ids=ethereum,binancecoin,hyperliquid,polygon-ecosystem-token,avalanche-2&vs_currencies=usd,krw&include_24hr_change=true` | Many ids | About 5/min per IP (DOC) | LIVE. Native fallback, and gives **KRW** directly. Attribution required (DOC) |
| CoinGecko `simple/token_price` | **1 contract** keyless | Same | LIVE; useless for bulk |
| LI.FI `https://li.quest/v1/tokens` | All chains, 1.27 MB gzip, 9.96 MB JSON | 100/min | LIVE. **Do not use its prices**: some "verified" tokens show e.g. `"priceUSD":"159392632936335"` |

### Spam and valuation rules

1. Only embedded-list tokens and user-added tokens appear by default.
2. Tokens found through Routescan or QuickNode go to a collapsed "unverified" section, outside the total, until the user accepts them.
3. No price: show the quantity, value "-", outside the total. Never show $0.
4. If value > $1,000 and the token is not a native, stablecoin or top-ranked asset, make one DexScreener **`token-pairs/v1`** lookup (CORRECTED: `tokens/v1` understates liquidity and would flag LINK-class tokens). If deepest liquidity < $10,000 or value > liquidity, mark "low liquidity" and leave it out of the headline total (setting to include). Thresholds are my proposal, not measured optima. Cache for 24 h.
5. Confidence < 0.9: mark the price as uncertain.
6. Hide values under $1 by default, with a toggle.
7. Strip control and bidirectional characters from on-chain names, cap at 32 characters, never turn them into links. Flag a symbol that matches a native or major at a different address; the sample wallet holds several tokens with symbol `VITALIK` and one with symbol `gas711.com`.
8. **Avoid double counting:** the CoinGecko lists include receipt tokens (`EXAUSDC` on Optimism). When a DeFi adapter reports a position, suppress its aToken, vault or LP token from the wallet list.
   **CORRECTED, two more double counts (LIVE):**
   - *Native mirrors.* Polygon `0x0000000000000000000000000000000000001010` (in the CoinGecko list, priced by DefiLlama as `matic`) returned exactly the `eth_getBalance` value for all 3 wallets. Mantle `0xdeaddeaddeaddeaddeaddeaddeaddeaddead0000` did the same. Exclude both.
   - *One balance behind two contracts.* Monerium EURe: Polygon `0xe0aea583266584dafbb3f9c3211d5588c73fea8d` and old `0x18ec0a6e18e5bc3784fdd3a3634b31245ab704f6`; Gnosis `0x420ca0f9b9b604ce0fd9c18ef134c705e5fa3430` and old `0xcb444e90d8198415266c6a2724b7900fb12fc56e`. Balances were identical, and DefiLlama prices both Polygon contracts. Drop the old addresses. As a runtime guard, flag same-symbol tokens on one chain with an identical non-round raw balance.

## 8. Embedded token list

Sources (LIVE, sizes as gzip transfer / JSON):

| URL | Tokens | Size |
|---|---|---|
| https://tokens.coingecko.com/ethereum/all.json | 5,600 | 334 KB / 1.25 MB |
| https://tokens.coingecko.com/binance-smart-chain/all.json | 4,424 | 263 / 987 KB |
| https://tokens.coingecko.com/arbitrum-one/all.json | 3,256 | 195 / 801 KB |
| https://tokens.coingecko.com/base/all.json | 2,734 | 165 / 632 KB |
| https://tokens.coingecko.com/optimistic-ethereum/all.json | 956 | 52 / 210 KB |
| https://tokens.coingecko.com/hyperevm/all.json | 930 | 50 / 206 KB |
| https://tokens.coingecko.com/polygon-pos/all.json | 749 | 46 / 164 KB |
| https://tokens.coingecko.com/avalanche/all.json | 651 | 38 / 158 KB |
| https://tokens.uniswap.org | 2,190, multichain | 188 / 866 KB |
| https://static.optimism.io/optimism.tokenlist.json | 1,168, multichain | 55 / 492 KB |
| https://tokens.pancakeswap.finance/pancakeswap-extended.json | 1,001, BSC | 44 / 222 KB |
| https://api.coingecko.com/api/v3/coins/list?include_platform=true | 20,530 coins with contracts on every chain | 1.31 MB gzip |
| https://api.coingecko.com/api/v3/coins/markets?vs_currency=usd&order=market_cap_desc&per_page=250&page=N | Ranking, 8 pages used | 43 KB each |

Platform slugs for the smaller chains: `xdai linea scroll sonic unichain mantle berachain monad plasma robinhood ink megaeth katana` (from `/api/v3/asset_platforms`).

Prototype sizes (LIVE). Record = 20-byte address, 1-byte decimals, 1-byte length, symbol up to 16 bytes:

| Variant | Tokens | Raw | gzip | xz |
|---|---|---|---|---|
| A: top 2,000 by market cap + Uniswap + Optimism + Pancake | 5,406 | 141 KB | 130 KB | 120 KB |
| A with names | 5,406 | 211 KB | 167 KB | 142 KB |
| **B: A + all eight CoinGecko lists** | **21,231** | **562 KB** | 527 KB | 414 KB |

Addresses barely compress, so embed B raw with `include_bytes!` and read it in place, with no parsing or allocation.

**Why B, not A** (LIVE, first 600 Routescan holdings on Ethereum, counting those valued >= $1):

| Wallet | Count | Covered by A | Covered by CoinGecko `all` |
|---|---|---|---|
| 0xd8dA...6045 | 75 | 44 (59%) | 68 (91%) |
| 0x28C6...1d60 (exchange) | 72 | 55 (76%) | 65 (90%) |

A also missed **stETH**, and WETH and rETH had no rank in the top-2,000 set. Market-cap ranking alone is unsafe. Two wallets is a small sample and both are unusual.

Build script (developer machine, output committed; no network in the normal build):
1. Download the lists above plus `coins/list` and 8 `markets` pages, about 13 s apart (no 429s at that pace).
2. Lowercase, require `^0x[0-9a-f]{40}$`, dedupe by (chain, address).
3. **CORRECTED: read `decimals()` on-chain through Multicall3 for every token; do not trust list decimals.** Of 19,299 CoinGecko-listed tokens, 12 disagreed with the chain (LIVE), including GILTS on Base `0x46080f31351a6568f44575e3effde7f0c86867f9` (list 6, chain 18: value inflated 10^12 times, and DefiLlama prices it at $1.38), BSB on Base (17 vs 18), SPECTRA on Optimism (14 vs 18), BZR on Avalanche (15 vs 18), CRWVON (16 vs 18), MUON and AMDON (20 vs 18) and RIVNON (23 vs 18) on HyperEVM. Uniswap's list has FLUX wrong on 3 chains (18 vs 8) and WMTX on Base (18 vs 6). About 50 calls of 400 tokens cover everything. Drop tokens whose call fails or that have no code. **Never default to 18.** At runtime, if DefiLlama's `decimals` differs from the embedded value, re-read on-chain before valuing.
4. Always include wrapped natives, stETH, wstETH, rETH and major stablecoins.
5. Sort ranked tokens first. Write `[chain u32][count u16]` then records.
6. Optional monthly in-app refresh with `If-None-Match` (CoinGecko sends an ETag and `max-age=1800`).

CoinGecko requires attribution for displayed data (DOC). Redistribution terms for an embedded list were not reviewed; check before publishing the app.

**Icons:** skip. Draw a coloured circle with the first letters of the symbol.

## 9. Refresh flow

1. Paint the cached snapshot.
2. Per chain, in parallel (6 connections): natives plus scanner. Commit each chain separately, with block number and time.
3. On failure keep that chain's old balances and timestamp. Replace a chain only when **all** its chunks succeed, or merge per chunk.
4. Price all non-zero ids together, commit, then request 24h changes.
5. Keep price and balance timestamps separate, so new balances can use an old price and be labelled as such.
6. Auto-refresh no faster than 60 s for prices and 2-5 min for full scans. Between full scans, rescan only tokens already held.

A full scan uploads about 0.8 MB per address. On Android metered networks, scan held and top-ranked tokens and run the full list daily or on manual refresh.

## 10. Not verified

- Any call through the user's own QuickNode endpoint: add-on price, Explorer API on Build, Multichain availability on the user's plan, batch billing.
- Numeric limits for DefiLlama, publicnode, dRPC and Routescan.
- Moralis free tier; Alchemy portfolio endpoint on HyperEVM. No keyed provider was exercised.
- Behaviour from mobile networks or other regions.
- State-override scanner on the 13 extra chains and on every QuickNode chain beyond Ethereum, BSC and HyperEVM.
