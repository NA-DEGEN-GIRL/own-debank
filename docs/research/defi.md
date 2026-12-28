# DeFi positions by protocol without paid APIs

Research date: 2026-12-28 local (calls made 2026-12-27 17:15-18:00 UTC). Tags: **LIVE** = observed in this session, **DOC** = official documentation, **UNVERIFIED** = inferred or not tested.

Amounts change every block. Fixture numbers below are only exact at the stated block; use a tolerance, or `eth_call` pinned to that block on an archive node.

Statements marked **CORRECTED** were changed by a second, independent verification pass (2026-12-27 18:00-18:40 UTC) using different accounts; the evidence is next to each one.

## 1. Conclusions

1. Use direct adapters as the base. They need no key. On Ethereum, 248 position-discovery calls (all Aave v3 markets, Spark, every Aave v4 spoke, Compound v3, LP NFT balances, Fluid, Lido queue) ran in **one Multicall3 `eth_call` in 0.42 s** (LIVE).
2. **Do not build on Morpho GraphQL.** `api.morpho.org/graphql` still answers but shuts down **2027-01-31** (LIVE deprecation warnings, DOC). Use the keyless REST API `https://api.morpho.org/v0/...`.
3. **Aave v4 is live** (about $1.06B TVL) and has a different ABI from v3. It needs its own adapter.
4. **Aerodrome/Velodrome moved to "Aero"** with new contracts on Base, Ethereum, Arbitrum, Optimism and Ink. The old Aerodrome contracts still hold funds (DefiLlama: about $87M old, $176M new). The public Sugar deployment files list only the old factories.
5. Uniswap **v4 NFTs have no on-chain index, but they can be enumerated keylessly** by scanning `ownerOf` over every id in a deployless `eth_call`: 67 calls, 4.8 s for all of Ethereum. **CORRECTED** (previously "cannot be enumerated"). See section 3.6.
6. Optional keyed provider: **Zerion**. $0 plan, 2,000 requests/day, of which DeFi positions may use 25% of the monthly quota (about 500/day on average). It returns receipt-token addresses, which makes deduplication workable.

### Implementation order

| # | Adapter | TVL (DefiLlama, LIVE) | Source | Effort |
|---|---|---|---|---|
| 1 | Staking and yield tokens (Lido, ether.fi, Rocket Pool, Ethena, Sky, Kinetiq...) + generic ERC-4626 | > $30B | wallet balance + 1 rate call | low |
| 2 | Aave v3 + Spark + HyperLend + HypurrFi (one ABI) | $13.1B + 3.0B + 0.25B | eth_call | low |
| 3 | Morpho Blue + Vaults V1/V2 | $8.9B | keyless REST, on-chain fallback | low |
| 4 | Uniswap v3 family (Uniswap, PancakeSwap + farm, Aero, Project X) | $1.15B + 0.44B + 0.14B | eth_call | medium (tick maths) |
| 5 | Aave v4 | $1.06B | eth_call or keyless GraphQL | low |
| 6 | Compound v3 | $0.99B | eth_call | low |
| 7 | Pendle | $0.46B | keyless REST | low |
| 8 | Fluid (fTokens + vault NFTs) | $0.61B | keyless REST, on-chain fallback | low-medium |
| 9 | Curve LP/gauges + Convex | $0.87B + 0.31B | keyless REST pool list + eth_call | medium |
| 10 | Uniswap v4 | $0.92B | eth_call + id discovery | medium |
| 11 | Euler v2 | $0.17B | keyless REST | low |
| 12 | Withdrawal queues, Merkl rewards | - | eth_call / REST | low |
| 13 | Zerion optional key | long tail | REST | low |

Later candidates, not researched in depth: Venus Core ($0.74B, BNB), EigenLayer ($3.3B), GMX, Yearn, Uniswap v2.

Hyperliquid HyperCore (perps, spot, HLP, staking, Earn) and Lighter are **not** covered here; they are not readable through these adapters.

## 2. Common machinery

**Multicall3** `0xcA11bde05977b3631167028862bE2a173976CA11`. Code present (LIVE) on chains 1, 10, 56, 100, 130, 137, 143, 146, 999, 4326, 5000, 8453, 9745, 42161, 42220, 43114, 57073, 59144, 80094, 324, 534352, 747474.

```
aggregate3((address target,bool allowFailure,bytes callData)[]) returns ((bool success,bytes returnData)[])
```
Always set `allowFailure=true`. 200-400 light calls per batch worked on every RPC used. **CORRECTED:** that is not safe for resolver calls. Public RPCs cap `eth_call` gas (50M on publicnode Ethereum, Base, Optimism, BNB) and body size (publicnode Ethereum: 1,500 calls / about 340 KB passed, 3,000 calls failed with HTTP 503 "Request body size limit reached"). 401 Fluid `positionByNftId` calls in one batch failed with `out of gas: gas required exceeds: 50000000`; 30 per batch worked (LIVE). On these errors split the batch and retry; never treat them as empty.

**Keyless RPCs used (LIVE):** `https://ethereum-rpc.publicnode.com`, `https://{base,optimism,polygon-bor,bsc,avalanche-c-chain,arbitrum-one}-rpc.publicnode.com`, `https://arb1.arbitrum.io/rpc`, `https://rpc.hyperlend.finance` (HyperEVM), `https://rpc.monad.xyz`, `https://mainnet.unichain.org`, `https://rpc.plasma.to`, `https://rpc.linea.build`, `https://rpc-gel.inkonchain.com`, `https://rpc.mantle.xyz`, `https://forno.celo.org`, `https://rpc.soniclabs.com`, `https://rpc.gnosischain.com`.

RPC failure modes seen (LIVE):

| RPC | Behaviour |
|---|---|
| `rpc.hyperliquid.xyz/evm` | `-32005 rate limited` after a short burst. Use another HyperEVM RPC first. |
| publicnode | old `eth_getLogs` ranges: HTTP 403 "Archive requests require a personal token"; more than 10 addresses in a log filter: HTTP 403 |
| `mainnet.base.org` | HTTP 429 `-32011 request limit reached` on wide log queries |
| `rpc.monad.xyz`, `rpc.xlayer.tech` | log range limits (X Layer: 100 blocks) |
| QuickNode | `eth_getLogs`: 10,000 blocks per call on paid plans, 5 on trial (DOC) |

**Pricing rule.** Read token *amounts* from the protocol and price them with the app's own price service. Protocol oracle prices are a fallback only: some are not in USD (Compound WETH market quotes in ETH), and vaults can use any unit.

**Position model.** `protocol, chain, market, kind(supply|borrow|lp|stake|vault|locked|reward|pending_withdrawal), token, raw_amount, decimals, usd, receipt_token?, health_factor?, source, as_of`. Debt is stored positive and subtracted: `net = supplied + rewards - borrowed`.

**Double-counting rule (important).** The wallet scanner will also see aTokens, vault shares, wstETH, sUSDe, cTokens and LP tokens. Every adapter must emit the receipt token addresses it has consumed, and the wallet view must drop `(chain, address)` in that set. Also hide debt tokens. Compound `balanceOf` tracks the Comet address itself, so a scanner sees `cUSDCv3` as a token.

## 3. Adapters

### 3.1 Staking and yield tokens, ERC-4626

Discovery: `balanceOf(user)` for each token in one multicall. `underlying = shares * rate / 1e18`. All values LIVE at block ~26723150:

| Chain | Token | Address | Rate call | Observed |
|---|---|---|---|---|
| 1 | stETH | `0xae7ab96520DE3A18E5e111B5EaAb095312D7fE84` | rebasing, 1:1 ETH | - |
| 1 | wstETH | `0x7f39C581F595B53c5cb19bD0b3f8dA6c935E2Ca0` | `stEthPerToken()` | 1.253133 |
| 1 | rETH | `0xae78736Cd615f374D3085123A210448E74Fc6393` | `getExchangeRate()` | 1.178627 |
| 1 | eETH | `0x35fA164735182de50811E8e2E824cFb9B6118ac2` | rebasing, 1:1 | - |
| 1 | weETH | `0xCd5fE23C85820F7B72D0926FC9b05b43E359b7ee` | `getRate()` / `getEETHByWeETH(uint256)` | 1.111559 |
| 1 | cbETH | `0xBe9895146f7AF43049ca1c1AE358B0541Ea49704` | `exchangeRate()` | 1.147596 |
| 1 | wBETH | `0xa2E3356610840701BDf5611a53974510Ae27E2e1` | `exchangeRate()` | 1.113786 |
| 1 | osETH | `0xf1C9acDc66974dFB6dEcB12aA385b9cD01190E38` | `0x2A261e60FB14586B474C208b1B7AC6D0f5000306.convertToAssets(1e18)` | 1.085920 |
| 1 | ezETH | `0xbf5495Efe5DB9ce00f80364C8B423567e58d2110` | `0x387dBc0fB00b26fb085aa658527D5BE98302c84C.getRate()` | 1.092632 |
| 1 | rsETH | `0xA1290d69c65A6Fe4DF752f95823fae25cB99e5A7` | `0x349A73444b1a310BAe67ef67973022020d70020d.rsETHPrice()` | 1.087648 |
| 1 | mETH | `0xd5F7838F5C461fefF7FE49ea5ebaF7728bB0ADfa` | `0xe3cBd06D7dadB3F4e6557bAb7EdD924CD1489E8f.mETHToETH(1e18)` | 1.105692 |
| 999 | kHYPE | `0xfD739d4e423301CE9385c1fb8850539D657C296D` | `0x9209648Ec9D448EF57116B73A2f081835643dc7A.kHYPEToHYPE(1e18)` | 1.030515 |
| 999 | stHYPE | `0xfFaa4a3D97fE9107Cef8a3F48c069F577Ff76cC1` | rebasing; 1:1 HYPE is still UNVERIFIED | - |
| 999 | wstHYPE | `0x94e8396e0869c9F2200760aF0621aFd240E1CF38` | stHYPE `balancePerShare()/1e18` stHYPE per wstHYPE | 1.039615 (**CORRECTED**: rate now LIVE, see below) |

**CORRECTED - stHYPE and wstHYPE are two views of one balance; count only one of them.** `stHYPE.totalShares()` = 2170176091004352407053668940393 is `wstHYPE.totalSupply()` = 2170176091004352407053668 times 1e6. Holder `0x1a4623841028c1b0a6f75e77d024d6df3b51ce96` shows 587.838253 stHYPE and 565.438115 wstHYPE at the same time, ratio 1.039615 (LIVE). Summing both, as the table above suggested, doubles the position. Use stHYPE and hide wstHYPE.

ERC-4626 vaults (`asset()`, `convertToAssets(uint256)`, standard ABI; all LIVE on chain 1). Shares use the *vault's* decimals, the result uses the *asset's* decimals:

| Token | Address | Assets per 1 share |
|---|---|---|
| sUSDe | `0x9D39A5DE30e57443BfF2A8307A4256c8797A3497` | 1.265727 USDe |
| sUSDS | `0xa3931d71877C0E7a3148CB7Eb4463524FEc27fbD` | 1.121251 USDS |
| sDAI | `0x83F20F44975D03b1b09e64809B757c47f942BEeA` | 1.184712 DAI |
| sfrxETH | `0xac3E018457B222d93114458476f3E3416Abbe38F` | 1.178178 frxETH |
| scrvUSD | `0x0655977FEb2f289A4aB78af67BAB0d17aAb84367` | 1.121437 crvUSD |
| sfrxUSD | `0xcf62F905562626CfcDD2261162a51fd02Fc9c5b6` | 1.227520 frxUSD |
| syrupUSDC (6 dec) | `0x80ac24aA929eaF5013f6436cdA2a7ba190f5Cc0b` | 1.200059 USDC |
| syrupUSDT (6 dec) | `0x356B8d89c1e1239Cbbb9dE4815c39A1474d5BA7D` | 1.159066 USDT |
| sUSDf | `0xc8CF6D7991f15525488b2A83Df53468D682Ba4B0` | 1.146940 USDf |
| spUSDC (6 dec) | `0x28B3a8fb53B741A8Fd78c0fb9A6B2393d896a43d` | 1.045657 USDC |
| spUSDT (6 dec) | `0xe2e7a17dFf93280dec073C995595155283e3C372` | 1.041806 USDT |
| spETH | `0xfE6eb3b609a7C8352A241f7F3A21CEA4e9209B8f` | 1.018031 WETH |

Generic fallback: for any unknown wallet token, try `asset()` + `convertToAssets(balance)`. If both succeed, show it as a vault. Cap or flag the value unless the token is on an allowlist: a malicious token can return any number.

Gotchas (LIVE): sUSDS on Base (`0x5875eEE11Cf8398102FdAd704C9E96607675467a`) and Arbitrum (`0xdDb46999F8891663a8F2828d25298f70416d7610`) are plain bridged tokens: `asset()` and `convertToAssets()` fail. Use the Ethereum rate. **CORRECTED (was UNVERIFIED):** the same holds for wstETH on 8453, 10 and 42161, weETH on 8453 and 42161, and cbETH on 8453: `stEthPerToken`, `getRate`, `exchangeRate` and `asset` all fail there (LIVE).

Fixtures (LIVE):

| Holder | Token | Shares | Underlying | Block |
|---|---|---|---|---|
| `0x29b4002507220fad2e80a616ca83f28b97fc5738` | sUSDe | 2752511623217452928419 | 3483936660984639405791 USDe | 26723284 |
| `0xdb74dfdd3bb46be8ce6c33dc9d82777bcfc3ded5` | weETH | 2660560663072315071983 | 2957370370513593208674 eETH | 26723284 |
| `0xbc65ad17c5c0a2a4d159fa5a503f4992c7b545fe` | sUSDS | 224479400533713998533248579 | 251698168004388367033895063 USDS | 26723284 |
| `0x393d0b87ed38fc779fd9611144ae649ba6082109` | kHYPE | 409740655316217096614919 | 422243844661082051245750 HYPE | 55039086 (HyperEVM) |

### 3.2 Aave v3 and forks

Addresses come from the official address book: `https://raw.githubusercontent.com/bgd-labs/aave-address-book/main/src/ts/AaveV3<Market>.ts`. For every row, `getPool()`, `getPoolDataProvider()` and `getPriceOracle()` on the AddressesProvider matched and `BASE_CURRENCY_UNIT()` = 1e8 (LIVE). Exceptions are noted under the table.

| Chain | Market | Pool | AddressesProvider | UiPoolDataProvider | ProtocolDataProvider | Oracle |
|---|---|---|---|---|---|---|
| 42161 | AaveV3Arbitrum | `0x794a61358D6845594F94dc1DB02A252b5b4814aD` | `0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb` | `0x91E04cf78e53aEBe609e8a7f2003e7EECD743F2B` | `0x243Aa95cAC2a25651eda86e80bEe66114413c43b` | `0xb56c2F0B653B2e0b10C9b928C8580Ac5Df02C7C7` |
| 43114 | AaveV3Avalanche | `0x794a61358D6845594F94dc1DB02A252b5b4814aD` | `0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb` | `0xFBa4Df643205c5400BC3e05a1E67E0dFaEeeb41F` | `0x243Aa95cAC2a25651eda86e80bEe66114413c43b` | `0xEBd36016B3eD09D4693Ed4251c67Bd858c3c7C9C` |
| 56 | AaveV3BNB | `0x6807dc923806fE8Fd134338EABCA509979a7e0cB` | `0xff75B6da14FfbbfD355Daf7a2731456b3562Ba6D` | `0x68100bD5345eA474D93577127C11F39FF8463e93` | `0xc90Df74A7c16245c5F5C5870327Ceb38Fe5d5328` | `0x39bc1bfDa2130d6Bb6DBEfd366939b4c7aa7C697` |
| 8453 | AaveV3Base | `0xA238Dd80C259a72e81d7e4664a9801593F98d1c5` | `0xe20fCBdBfFC4Dd138cE8b2E6FBb6CB49777ad64D` | `0x0C6BC4a12039788be08F87e87Cff87FEDbd1D386` | `0x0F43731EB8d45A581f4a36DD74F5f358bc90C73A` | `0x2Cc0Fc26eD4563A5ce5e8bdcfe1A2878676Ae156` |
| 42220 | AaveV3Celo | `0x3E59A31363E2ad014dcbc521c4a0d5757d9f3402` | `0x9F7Cf9417D5251C59fE94fB9147feEe1aAd9Cea5` | `0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763` | `0x2e0f8D3B1631296cC7c56538D6Eb6032601E15ED` | `0x1e693D088ceFD1E95ba4c4a5F7EeA41a1Ec37e8b` |
| 1 | AaveV3Ethereum | `0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2` | `0x2f39d218133AFaB8F2B819B1066c7E434Ad94E9e` | `0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2` | `0x0a16f2FCC0D44FaE41cc54e079281D84A363bECD` | `0x54586bE62E3c3580375aE3723C145253060Ca0C2` |
| 1 | AaveV3EthereumEtherFi | `0x0AA97c284e98396202b6A04024F5E2c65026F3c0` | `0xeBa440B438Ad808101d1c451C1C5322c90BEFCdA` | `0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2` | `0x7c8509591f9693D21280d96e149a08A3bf69Cd0c` | `0x43b64f28A678944E0655404B0B98E443851cC34F` |
| 1 | AaveV3EthereumHorizon | `0xAe05Cd22df81871bc7cC2a04BeCfb516bFe332C8` | `0x5D39E06b825C1F2B80bf2756a73e28eFAA128ba0` | `0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2` | `0x53519c32f73fE1797d10210c4950fFeBa3b21504` | `0x985BcfAB7e0f4EF2606CC5b64FC1A16311880442` |
| 1 | AaveV3EthereumLido | `0x4e033931ad43597d96D6bcc25c280717730B58B1` | `0xcfBf336fe147D643B9Cb705648500e101504B16d` | `0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2` | `0xB85B2bFEbeC4F5f401dbf92ac147A3076391fCD5` | `0xE3C061981870C0C7b1f3C4F4bB36B95f1F260BE6` |
| 100 | AaveV3Gnosis | `0xb50201558B00496A145fE76f7424749556E326D8` | `0x36616cf17557639614c1cdDb356b1B83fc0B2132` | `0x0C6BC4a12039788be08F87e87Cff87FEDbd1D386` | `0xF1F5acB596568895393cB5E4D0452D6592A2fA70` | `0xeb0a051be10228213BAEb449db63719d6742F7c4` |
| 57073 | AaveV3InkWhitelabel | `0x2816cf15F6d2A220E789aA011D5EE4eB6c47FEbA` | `0x4172E6aAEC070ACB31aaCE343A58c93E4C70f44D` | `0x2E549104c516b8657A7D888494DfbAbD7C70b464` | `0x96086C25d13943C80Ff9a19791a40Df6aFC08328` | `0x4758213271BFdC72224A7a8742dC865fC97756e1` |
| 59144 | AaveV3Linea | `0xc47b8C00b0f69a36fa203Ffeac0334874574a8Ac` | `0x89502c3731F69DDC95B65753708A07F8Cd0373F4` | `0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763` | `0x47cd4b507B81cB831669c71c7077f4daF6762FF4` | `0xCFDAdA7DCd2e785cF706BaDBC2B8Af5084d595e9` |
| 5000 | AaveV3Mantle | `0x458F293454fE0d67EC0655f3672301301DD51422` | `0xba50Cd2A20f6DA35D788639E581bca8d0B5d4D5f` | `0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763` | `0x487c5c669D9eee6057C44973207101276cf73b68` | `0x47a063CfDa980532267970d478EC340C0F80E8df` |
| 4326 | AaveV3MegaEth | `0x7e324AbC5De01d112AfC03a584966ff199741C28` | `0x46Dcd5F4600319b02649Fd76B55aA6c1035CA478` | `0xE28E2c8d240dd5eBd0adcab86fbD79df7a052034` | `0x9588b453A4EE24a420830CB3302195cA7aA3b403` | `0x421117D7319E96d831972b3F7e970bbfe29C4F21` |
| 1088 | AaveV3Metis | `0x90df02551bB792286e8D4f13E0e357b4Bf1D6a57` | `0xB9FABd7500B2C6781c35Dd48d54f81fc2299D7AF` | `0x5c5228aC8BC1528482514aF3e27E692495148717` | `0x602BeF1d4c381e5a29f0C562A310416A73D8Be19` | `0x38D36e85E47eA6ff0d18B0adF12E5fC8984A6f8e` |
| 143 | AaveV3Monad | `0x69a5F9AD4f96ebf0a0C792dD42a01cC5C0102fef` | `0x34793Fb9935F7bB5E5aE920fb963F39063E7A615` | `0xa7D38785be3422c25677A8aa4a44D3a0853A3a17` | `0xB65A68B98274ef7D9a60E0C0747dD1BEc3D32fad` | `0x0c02b2c2038066C10Eab8fe1D5Cdb73d5a78A1Bf` |
| 10 | AaveV3Optimism | `0x794a61358D6845594F94dc1DB02A252b5b4814aD` | `0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb` | `0x68100bD5345eA474D93577127C11F39FF8463e93` | `0x243Aa95cAC2a25651eda86e80bEe66114413c43b` | `0xD81eb3728a631871a7eBBaD631b5f424909f0c77` |
| 9745 | AaveV3Plasma | `0x925a2A7214Ed92428B5b1B090F80b25700095e12` | `0x061D8e131F26512348ee5FA42e2DF1bA9d6505E9` | `0x2E549104c516b8657A7D888494DfbAbD7C70b464` | `0xf2D6E38B407e31E7E7e4a16E6769728b76c7419F` | `0x33E0b3fc976DC9C516926BA48CfC0A9E10a2aAA5` |
| 137 | AaveV3Polygon | `0x794a61358D6845594F94dc1DB02A252b5b4814aD` | `0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb` | `0x66E1aBdb06e7363a618D65a910c540dfED23754f` | `0x243Aa95cAC2a25651eda86e80bEe66114413c43b` | `0xb023e699F5a33916Ea823A16485e259257cA8Bd1` |
| 534352 | AaveV3Scroll | `0x11fCfe756c05AD438e312a7fd934381537D3cFfe` | `0x69850D0B276776781C063771b161bd8894BCdD04` | `0xE28E2c8d240dd5eBd0adcab86fbD79df7a052034` | `0xBEa2B648f05887eCbF1d115da8b7E4A317975A51` | `0x04421D8C506E2fA2371a08EfAaBf791F624054F3` |
| 1868 | AaveV3Soneium | `0xDd3d7A7d03D9fD9ef45f3E587287922eF65CA38B` | `0x82405D1a189bd6cE4667809C35B37fBE136A4c5B` | `0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763` | `0x4a24b44b252db149B5B9BCec4dc3c2752807d626` | `0x20040a64612555042335926d72B4E5F667a67fA1` |
| 146 | AaveV3Sonic | `0x5362dBb1e601abF3a4c14c22ffEdA64042E5eAA3` | `0x5C2e738F6E27bCE0F7558051Bf90605dD6176900` | `0xE28E2c8d240dd5eBd0adcab86fbD79df7a052034` | `0xc0a344397cfa89dF1e1d3e4fb330834D789cF2CD` | `0xD63f7658C66B2934Bd234D79D06aEF5290734B30` |
| 196 | AaveV3XLayer | `0xE3F3Caefdd7180F884c01E57f65Df979Af84f116` | `0xdFf435BCcf782f11187D3a4454d96702eD78e092` | `0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763` | `0x6C505C31714f14e8af2A03633EB2Cdfb4959138F` | `0x91FC11136d5615575a0fC5981Ab5C0C54418E2C6` |
| 324 | AaveV3ZkSync | `0x78e30497a3c7527d953c6B1E3541b021A98Ac43c` | `0x2A3948BB219D6B2Fa83D64100006391a96bE6cb7` | `0x756Ff6722543F12d25396Ea646B0F2C96dA70c3e` | `0x9057ac7b2D35606F8AD5aE2FCBafcD94E58D9927` | `0xC7F58Fca663a8d377B6D0c9703C697f56dC40088` |
| 1 | Spark | `0xC13e21B648A5Ee794902342038FF3aDAB66BE987` | `0x02C3eA4e34C0cBd694D2adFa2c690EECbC1793eE` | `0x56b7A1012765C285afAC8b8F25C69Bf10ccfE978` | `0xFc21d6d146E6086B8359705C8b28512a983db0cb` | `0x8105f69D9C41644c6A0803fDA7D03Aa70996cFD9` |
| 100 | SparkGnosis | `0x2Dae5307c5E3FD1CF5A72Cb6F698f915860607e0` | `0xA98DaCB3fC964A6A0d2ce3B77294241585EAbA6d` | `0xF028c2F4b19898718fD0F77b9b881CbfdAa5e8Bb` | `0x2a002054A06546bB5a264D57A81347e23Af91D18` | `0x8105f69D9C41644c6A0803fDA7D03Aa70996cFD9` |
| 999 | HyperLend | `0x00A89d7a5A02160f20150EbEA7a2b5E4879A1A8b` | `0x72c98246a98bFe64022a3190e7710E157497170C` | `0x3Bb92CF81E38484183cc96a4Fb8fBd2d73535807` | `0x4f4d4ca1e0a8a21fe0b460613bebe917f2eb4326` | `0xC9Fb4fbE842d57EAc1dF3e641a281827493A630e` |
| 999 | HypurrFi | `0xceCcE0EB9DD2Ef7996e01e25DD70e461F918A14b` | `0xA73ff12D177D8F1Ec938c3ba0e87D33524dD5594` | `0x7b883191011AEAe40581d3Fa1B112413808C9c00` | `0x895C799a5bbdCb63B80bEE5BD94E7b9138D977d6` | `0x9BE2ac1ff80950DCeb816842834930887249d9A8` |

HyperLend's data provider above was read on-chain from its AddressesProvider. HypurrFi was rate-limited on the first run; all its addresses matched on a second run.

**One call per market finds everything:**
```
UiPoolDataProvider.getUserReservesData(address provider, address user)
  returns ((address underlyingAsset, uint256 scaledATokenBalance, bool usageAsCollateralEnabled, uint256 scaledVariableDebt)[], uint8 eMode)
```
This 4-field layout decoded correctly on every market tried, forks included (LIVE). Then, only for non-zero rows:
```
Pool.getReserveNormalizedIncome(address asset) -> uint256 ray
Pool.getReserveNormalizedVariableDebt(address asset) -> uint256 ray
supplied = scaledATokenBalance * income / 1e27
debt     = scaledVariableDebt * debtIndex / 1e27
AaveOracle.getAssetPrice(address) -> uint256 USD, 8 decimals (fallback price)
Pool.getUserAccountData(address) -> (collateralUsd8, debtUsd8, availableUsd8, liqThresholdBps, ltvBps, healthFactor1e18)
ProtocolDataProvider.getReserveTokensAddresses(address asset) -> (aToken, stableDebt, variableDebt)   // receipt tokens to hide
IncentivesController.getAllUserRewards(address[] aTokensAndDebtTokens, address user) -> (address[] rewards, uint256[] amounts)
```

Gotchas:
- `getUserAccountData` is **not** a discovery gate: supplies not enabled as collateral are missing from `totalCollateralBase`.
- Health factor with no debt is `uint256` max (LIVE). Show "no debt", do not divide.
- The Ethereum market has 69 reserves and the user call returns all of them. Cache symbols, decimals and token addresses.

Fixture (LIVE, block 26723141), user `0x08bf75d17046412ae08c95b6106993f714487872`, AaveV3Ethereum: `scaledAToken(wstETH)=7672593249399643740300`, `income=1001469667787117987537728761` -> 7683.869412541945324179 wstETH, price 199659551670 -> $15,341,579.22. Debt 9428646.711456 USDC, price 99976036 -> $9,426,387. Net about $5,915,192, HF 1.33456. The Aave API returned the same net worth (5915191.85).

Independent check (LIVE): four other borrowers on AaveV3Base, for example `0x11cf152ec6b01de4d068efceff683002aaac4de3` (supply $53,542.07, debt $24,390.54): the formulas, `getUserAccountData` and the GraphQL API agreed to within one cent on all four.

HyperLend fixture (LIVE, block ~55038804), user `0xc1bcf818d1f3e9059f75a992d6eec1128e4c0ec1`: supply 152.9427 WHYPE + 1.86e-7 UETH; debt 21.95164 WHYPE + 0.28626 UETH + 412.3554 USDC; account collateral $10,637.36, debt $2,397.14, HF 3.6152.

Spark fixture (LIVE): `0xb8a451107a9f87fde481d4d686247d6e43ed715e` collateral $31,126,316, debt $28,013,961, HF 1.0333.

**Keyless alternative:** `POST https://api.v3.aave.com/graphql` (LIVE; docs say no key; no rate limit published or returned in headers).
```graphql
query($c:[ChainId!]!,$u:EvmAddress!,$m:[MarketInput!]!){
 markets(request:{chainIds:$c,user:$u}){name address userState{netWorth healthFactor totalCollateralBase totalDebtBase}}
 userSupplies(request:{markets:$m,user:$u}){market{name} currency{symbol address decimals} balance{amount{raw value decimals} usd usdPerToken} apy{value} isCollateral}
 userBorrows(request:{markets:$m,user:$u}){currency{symbol} debt{amount{value} usd} apy{value}} }
```
Variables: `{"c":[1],"u":"0x..","m":[{"chainId":1,"address":"0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2"}]}`. Trimmed response:
```json
{"data":{"userBorrows":[{"currency":{"symbol":"USDC"},"debt":{"amount":{"value":"9428646.848418"},"usd":"9426387.36748724511048"},"apy":{"value":"0.046875385875112934550922981"}}],
"userSupplies":[{"market":{"name":"AaveV3Ethereum"},"currency":{"symbol":"wstETH","decimals":18},"balance":{"amount":{"raw":"7683869412541945324179","value":"7683.869412541945324179"},"usd":"15341579.219989510784952319508","usdPerToken":"1996.5955167"},"apy":{"value":"0"},"isCollateral":true}]}}
```
`apy.value` is a fraction. It covers Aave's own markets, not Spark or HyperLend. Use it for APY and as a cross-check, with eth_call as the primary source.

### 3.3 Aave v4

Hub-and-spoke: user positions live in **Spokes**, by `reserveId`. Addresses from the address book `AaveV4*.ts`; `getReserveCount()` answered on all of these (LIVE, count in brackets):

- Ethereum: Main `0x94e7A5dCbE816e498b89aB752661904E2F56c485` (16), Bluechip `0x973a023A77420ba610f06b3858aD991Df6d85A08` (12), Ethena correlated `0x58131E79531caB1d52301228d1f7b842F26B9649` (4), Ethena ecosystem `0xba1B3D55D249692b669A164024A838309B7508AF` (10), Forex `0xD8B93635b8C6d0fF98CbE90b5988E3F2d1Cd9da1` (7), Gold `0x65407b940966954b23dfA3caA5C0702bB42984DC` (8), Lombard BTC `0x7EC68b5695e803e98a21a9A05d744F28b0a7753D` (3), PAXG gold `0xAD75cE6354f87F3135cE10621d385d8D1e2562C2` (3), USDG Pendle `0x956d8e0A89cfa3744428C4641b5a53B56167a7f9` (5), ether.fi `0xbF10BDfE177dE0336aFD7fcCF80A904E15386219` (2), Kelp `0x3131FE68C4722e726fe6B2819ED68e514395B9a4` (2), Lido `0xe1900480ac69f0B296841Cd01cC37546d92F35Cd` (2), PAXG Paxos `0x115aF1C2db26cD8ECa3f29055E4E424AF4edF616` (2), USDG Maple `0x774b9655413c34809c1f1b16b654465A89EBE989` (4)
- Ethereum, Sentora curated: `0x9EbF0C19BF7dFE859820Cc09E846114b53814e52` (5), `0xbb97b61Ad6747D337E5805F2d159d275BB1f0828` (5), `0xA37e7cdC557f3C7f745FB3F337b6439979662c46` (4)
- Base: MAG7 `0x17905Db0e4A3514467539956c084180616AE7B8D` (16)
- Avalanche: Main `0x435272CefF93a1E657E8ABfdf0A13e95900A3a56` (7), Forex `0x6a37776B5E026dBdF043b4F933c323C84DD1B514` (3), AVAX correlated `0x3b517594277c67307CF2d7CBE6FE1D4399B68c41` (2), Ethena `0xaf22446124e566e54845f65b722E4dCbf12b650A` (4)
- Optimism, ether.fi Cash: `0xdffcC3536D932eb51Df51a7F5FA407c4270d5308` (30)

Arc and Tempo also have deployments (not called).

```
getReserveCount() -> uint256
getReserve(uint256 id) -> (address underlying,address hub,uint16 assetId,uint8 decimals,uint24 collateralRisk,uint8 flags,uint32 dynamicConfigKey)
getUserSuppliedAssets(uint256 id,address user) -> uint256      // underlying units
getUserTotalDebt(uint256 id,address user) -> uint256           // underlying units
getUserAccountData(address user) -> (riskPremium,avgCollateralFactor1e18,healthFactor1e18,totalCollateralValue,totalDebtValueRay,activeCollateralCount,borrowCount)
  // CORRECTED, units were missing: USD = totalCollateralValue / 1e26 ; USD = totalDebtValueRay / 1e53 (LIVE)
ORACLE() -> address;  oracle.getReservePrice(uint256 id) -> uint256 USD, 8 decimals (oracle.decimals() = 8)
```
Discovery: loop `id` in `0..count`, all spokes in one multicall.

Fixture (LIVE, block ~26723157), Main spoke, user `0xa3a7ff7b3833977b7a59e3c5d604b6a418d706fd`: reserve 0 WETH supplied 315002446133732730 (0.315002 WETH, $501.89); reserve 7 USDC debt 250006304 (250.006304, $249.95); HF 1.6867. The v4 API returned the same: 0.3150024 WETH / 501.8879 and 250.006305 / 249.9464.

Independent check (LIVE): three more Main-spoke borrowers matched the API; `0x07cb1f8ffc981353ff94021233f926e97fbff6c6` = 8.45006098 WBTC ($423,926.96) against $232,927.74 of debt, raw account values 42392696030860969682040000000000 and 2.3292773660052262593e58.

Keyless API: `POST https://api.v4.aave.com/graphql` (DOC: no key), for example `userSupplies(request:{query:{userChains:{user:$u,chainIds:[1,8453,43114]}}}){reserve{id spoke{name address} asset{underlying{address info{symbol decimals}}}} balance{amount{value} exchange{value}} isCollateral}` and `userBorrows(...)`. The address book also has ERC-4626-like "tokenization spokes"; treating them with section 3.1 is UNVERIFIED.

### 3.4 Morpho Blue and vaults

`https://api.morpho.org`, no key. Limits: 750 requests/minute per IP (429, `Retry-After: 600`); severe abuse 834 per 10 minutes -> `Retry-After: 604800`, one week (DOC). OpenAPI: `https://docs.morpho.org/openapi.json`. Chains served (LIVE) include 1, 8453, 747474, 999, 42161, 137, 130, 10, 480, 143, 988, 4217, 4663, 5042, 196.

| Call | Returns |
|---|---|
| `GET /v0/blue/users/{user}/positions?active_only=true` | `chain_id, market_id, supply_shares, borrow_shares, collateral_assets` (shares only for loan side) |
| `GET /v0/blue/markets/{chain}:{market_id}/users/{user}/position` | adds `supply_assets, borrow_assets` |
| `GET /v0/blue/markets?market_selectors=1:0x..,8453:0x..` | loan/collateral token, oracle, `lltv_wad` |
| `GET /v0/blue/markets/{sel}/state` | totals for share conversion |
| `GET /v0/vaults-v1/users/{user}/positions?active_only=true` | `vault_address, shares, assets` |
| `GET /v0/vaults-v2/users/{user}/positions?active_only=true` | same for V2 |
| `GET /v0/midnight/users/{user}/positions` | fixed-rate positions (empty list returned for the test user) |
| `GET /v0/tokens/{chain}:{address}/price` | `{"price":0.99981,"timestamp":"1798391994","provider":"defillama"}` |

All list routes page with `cursor`; loop until `null`. All chains come back in one response, so three calls cover one wallet.

```json
{"params":{"user_address":"0x9F0DCa77E93A980750A6d1102C54D4713d7Df952"},"data":[{"chain_id":1,"market_id":"0xb4977179610abfecfc8b76255a002c16b33f46d077beb86e5911e1fe9ee6e512","supply_shares":"0","borrow_shares":"10457148288352820506","collateral_assets":"11452666205430"}],"cursor":null}
```

On-chain fallback, Morpho `0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb` (Ethereum **and Base**, LIVE; HyperEVM uses `0x68e37dE8d93d3496ae143F2E900490f6280C57cD`, answered `owner()` LIVE). **CORRECTED, other chains filled in (LIVE):** 10 `0xce95AfbB8EA029495c66020883F87aaE8864AF92`, 137 `0x1bF0c2541F820E775182832f06c0B7Fc27A25f67` (both, and Base, matched the REST position for real borrowers); 42161 `0x6c247b1F6182318877311737BaC0844bAa518F5e`, 130 `0x8f5ae9CddB9f68de460C77730b018Ae7E04a140A`, 143 `0xD5D960E8C380B724a48AC59E2DfF1b2CB4a1eAee` (`owner()` only):
```
position(bytes32 id,address user) -> (uint256 supplyShares,uint128 borrowShares,uint128 collateral)
market(bytes32 id) -> (uint128 supplyAssets,uint128 supplyShares,uint128 borrowAssets,uint128 borrowShares,uint128 lastUpdate,uint128 fee)
idToMarketParams(bytes32 id) -> (address loan,address collateral,address oracle,address irm,uint256 lltv1e18)
supplied = supplyShares*(supplyAssets+1)/(supplyShares_total+1e6)
borrowed = borrowShares*(borrowAssets+1)/(borrowShares_total+1e6)     // round up; excludes interest since lastUpdate
collateral in loan units = collateral * oracle.price() / 1e36
health = collateralInLoan * lltv / 1e18 / borrowed
```
It cannot list a user's markets, so cache market ids from the API.

Fixtures (LIVE, block ~26723265): user above, market `0x002278ea242ec722813b4fe3c8eeaa07dbc331c731cc0b4248a1bf0771f933ea` (PST/USDC, both 6 decimals): collateral 11,216,189.482832 PST = 12,978,095.82 USDC; debt 10,503,216.96 (stored) or 10,503,342.57 (API, accrued); health about 1.063. Vault V1 `0xBEEF01735c132Ada46AA9aA4c54623cAA92A64CB`, holder `0x334F5d28a71432f8fc21C7B2B6F5dBbcD8B32A7b`: 18983796151890633876030473 shares -> 21,886,177.25 USDC. Vault shares have 18 decimals even for USDC. The stored debt always lags the API because it leaves out interest since `lastUpdate`: 0.0005% low after 2 hours on Optimism (LIVE). Vault V2 holder: `0x2Bf5d9a2326Ad3C5Ef8208F91Af79C3ca1F0F67c`.

Gotcha: permissionless markets contain junk. The API returned a dead address with 1e32 units of a fake "EURX" at `null` USD. Ignore positions with no trusted price, and keep `listed=true` markets as the trusted set.

### 3.5 Uniswap v3 family

`factory()` on each manager matched the listed factory (LIVE):

| Protocol | Chain | Position manager | Factory |
|---|---|---|---|
| Uniswap v3 | 1, 10, 137, 42161 | `0xC36442b4a4522E871399CD717aBDD847Ab11FE88` | `0x1F98431c8aD98523631AE4a59f267346ea31F984` |
| Uniswap v3 | 8453 | `0x03a520b32C04BF3bEEf7BEb72E919cf822Ed34f1` | `0x33128a8fC17869897dcE68Ed026d694621f6FDfD` |
| Uniswap v3 | 56 | `0x7b8A01B39D58278b5DE7e48c8449c9f4F5170613` | `0xdB1d10011AD0Ff90774D0C6Bb92e5C5c8b4461F7` |
| Uniswap v3 | 130 | `0x943e6e07a7E8E791dAFC44083e54041D743C46E9` | `0x1F98400000000000000000000000000000000003` |
| Uniswap v3 | 43114 | `0x655C406EBFa14EE2006250925e54ec43AD184f8B` | `0x740b1c1de25031C31FF4fC9A62f554A55cdC1baD` |
| Uniswap v3 | 143 | `0x7197E214c0b767cFB76Fb734ab638E2c192F4E53` | `0x204FAca1764B154221e35c0d20aBb3c525710498` |
| PancakeSwap v3 | 1, 56, 8453, 42161 | `0x46A15B0b27311cedF172AB29E4f4766fbE7F4364` | `0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865` |
| Project X | 999 | `0xeaD19AE861c29bBb2101E834922B2FEee69B9091` | `0xff7b3e8c00e57ea31477c32a5b52a58eea47b072` |
| Aero Slipstream (new) | 1, 10, 8453, 42161, 57073 | `0x4857DB576eE0e45F10525eC59527BfD10beeC60b` | 1 `0xF4Fd2E6c5B60c5b365cd1B96DD6245E6D60414c2`; 10 `0xfeaB42D90055db3a0616249f76B6002D72266778`; 8453 `0x9CB220581b91b0C83223012FE69688b92aD07a76`; 42161 `0x88a60ee77392577c355C0acb2A8d476D5a4EC03a`; 57073 `0x7660BF2aDefC687C22906112ca323d60A00358cF` |
| Aerodrome Slipstream (old) | 8453 | `0x827922686190790b37229fd06084350E74485b72` | `0x5e7BB104d84c7CB9B682AaC2F3d509f5F406809A` |

HyperSwap NFPM on HyperEVM `0x6eDA206207c09e5428F281761DdC0D300851fBC8` answers `symbol()` = HSPX-V3-POS (LIVE); factory not checked. The old Aerodrome also has two later managers, `0xa990c6a764b73bf43cee5bb40339c3322fb9d55f` and `0xe1f8cd9ac4e4a65f54f38a5cdafca44f6dd68b53` (LIVE).

Discovery: `balanceOf(user)`, then `tokenOfOwnerByIndex(user,i)`. Closed positions stay as NFTs with `liquidity = 0`; skip those with no `tokensOwed`. Some owners hold thousands (one had 5,930), so page and cap.

```
positions(uint256) -> (uint96 nonce,address operator,address token0,address token1,uint24 fee,int24 tickLower,int24 tickUpper,uint128 liquidity,uint256 fg0Last,uint256 fg1Last,uint128 owed0,uint128 owed1)
factory.getPool(address,address,uint24) -> address          // Aero: field 5 is int24 tickSpacing and getPool takes int24
pool.slot0() -> first two words: uint160 sqrtPriceX96, int24 tick    // decode only these; the tail differs per fork
pool.feeGrowthGlobal0X128() / feeGrowthGlobal1X128()
pool.ticks(int24) -> (uint128 gross,int128 net,uint256 fgOutside0,uint256 fgOutside1,...)
   // Aero: (uint128,int128,int128 stakedNet,uint256,uint256,...) - one extra word
```
Amounts (integer maths; `sa`,`sb` = sqrt ratios at the ticks, `sp` clamped to `[sa,sb]`):
```
amount0 = (L << 96) * (sb - sp) / (sb * sp)
amount1 = L * (sp - sa) / 2^96
below = tick >= lower ? outsideLower : global - outsideLower      // all wrapping mod 2^256
above = tick <  upper ? outsideUpper : global - outsideUpper
inside = global - below - above
fees = owed + L * (inside - insideLast) / 2^128
```
All subtractions must wrap (Rust `U256::wrapping_sub`).

**Verified:** computed fees equalled a simulated `collect((uint256,address,uint128,uint128))` call with `from = owner` **to the last unit** on 15 positions across Uniswap, PancakeSwap, Aero and Project X (LIVE). `collect` cannot go through Multicall3, because it checks `msg.sender`, so compute locally.

Fixtures (LIVE):

| Protocol, chain, block | tokenId, owner | Expected |
|---|---|---|
| Uniswap v3, 1, 26723161 | 1429854, `0x1723a0c1d2a612d53acd204ac5aec8a68fe258ed` | WETH/USDT 0.05%, ticks -203040..-202140, L 16202549388929 -> 8393858726118730 WETH-wei + 15404199 USDT; fees 498542033480 / 973; about $28.78 |
| Uniswap v3, 42161, 537206439 | 5813720, `0x0973e2e34dd7ae1d7cbff7c938f1428d99f27250` | 47302924171827718 WETH + 92247557 USDC; fees 7616466563 / 930 |
| PancakeSwap v3, 8453, 76011314 | 2196038, `0x6f58659d10cea5bdca93b224ebcde1c00952b0c6` | 55823716 USDC + 88472 cbBTC; fees 93024 / 229 |
| Aero, 8453, 76017641 | 10078522, `0x6c0b0320c3149eb764eaa811b9321e24c74252ea` | 92080878137611430 WETH + 179788035 USDC; fees 3492927543701 / 0 |
| Project X, 999, 55039133 | 607233, `0x8d4db682b73701b1efc8478f1b538c0575983111` | 672673767324827648 WHYPE + 57625693 USDC; fees 4522301420363 / 1021 |

**Staked LP NFTs leave the wallet**, so `balanceOf` on the manager misses them:

- PancakeSwap MasterChefV3 `0x556B9306565093C855AEA9AE92A594704c2Cd59e` (chains 1, 56), `0xC6A2Db661D5a5690172d8eB0a7DEA2d3008665A3` (8453), `0x5e09ACf80C0296740eC5d6F643005a4ef8DaA694` (42161); all return the PancakeSwap manager from `nonfungiblePositionManager()` (LIVE): `balanceOf(user)`, `tokenOfOwnerByIndex(user,i)`, `pendingCake(tokenId)` (CAKE, 18 decimals). Fixture (block 141835745): `0xb16b39f0b940b11f094b9b6feb01a7b1853a5efe`, id 7951445, 469.157547623801974609 USDT + 1.12872954140896657 WBNB, pending 0.119593777883129872 CAKE.
- Aero: list pools `factory.allPools(i)`, then `pool.gauge()`, cache them; per refresh call `gauge.stakedLength(user)` on all gauges in one multicall. Base: 882 pools, 310 gauges, **0.51 s** (LIVE). Then `stakedValues(user) -> uint256[]`, `earned(address user,uint256[] ids) -> uint256`. **CORRECTED:** `earned(user,ids)` already includes `deferredEmissions(user)` (CLGauge source line 276), so do not add them, and call it once with all ids: calling per id repeats the deferred part. It reverts `NA` if an id is not staked by that user. Non-zero results now LIVE: `0x5e2005e5a319a97232a175f643290368cd4592eb`, id 10054790 in gauge `0xa1671ce478048118a515c59aacb625ca51e9e832` -> 401453134886952740. The gauge has no `rewardToken()`; the emission token and its price are UNVERIFIED (the deployment file lists receipt token xAERO `0x6CdDa0E730744DC6fF67654B35350Adad05EceE7`). An early-withdrawal penalty can reduce the amount. Fixture: `0xa3e0b53d826c71beb030c4ebd8deb8a8c0743fb4` had 2 positions in gauge `0xb6a9cbece339d0917ba1935d62fa22ebca74483d` and 2 in another; it rebalances often, so the ids will be stale. Note the Aero voter `0x382409fad8503FbCdbB27A4211551fa03e884078` has no working `gauges(pool)` (LIVE).
- **CORRECTED - fees on staked positions.** In Aero/Aerodrome gauges the staker does *not* own swap fees; the gauge does. The section 3.5 fee formula still gives non-zero numbers for staked ids. LIVE, gauge `0xd882383f6b22294fcfb87ed3872d136b97c57a8f`: id 10079533 computes to 11921427524458081 of token1 while a simulated `collect` from the gauge returns 0; the same on 4 of 4 other ids there. For Aero-staked ids set fees to 0 and show `earned` instead. PancakeSwap is different: fees stay with the staker (simulated `MasterChefV3.collect` from the owner returned non-zero fees on 5 of 5 positions, for example id 7951161), so show fees *and* `pendingCake`.
- Aero is also deployed on **Arc and Robinhood** with the same manager address; factories `0x7F83235643181E440433400a027618Cd50879751` and `0xc63d7338c178e805c544B8f897066bD3BBcBE136` (DOC, project deployment files; not called).
- Old Aerodrome: `gauges(pool)` on Voter `0x16613524e02ad97eDfeF371bC883F2F5d6C480A5` works, and Sugar `0x69dD9db6d8f8E7d83887A704f447b1a584b599A1` has `positions(uint256 limit,uint256 offset,address account)`. Sugar's response and cost are UNVERIFIED (`count()` = 42,549 pools). **CORRECTED - these gauges are not empty:** the WETH/USDC tickSpacing-100 gauge `0xf33a96b5932d9e9b9a0eda447abd8c9d48d2e0c8` still holds **2,697 staked NFTs** (20 of 20 sampled have liquidity) although `isAlive` = false (LIVE). An old staker's position is invisible unless `gauge.stakedValues(user)` is called on old gauges as well, killed ones included. Its reward is AERO `0x940181a94A35A4569E4529A3CDfB74e38FD98631` (`rewardToken()`).

Aero basic (v2-style) pools: stable factory `0x78589E876edcEbdce72ee3436ab3c9AD3a7cEF2D`, volatile factory `0x8E6a9FCd1d638CC760Ffba397605Fe3355dE76D2` (addresses from the project's deployment files, not called).

### 3.6 Uniswap v4

`PoolManager` recorded by both contracts matched the docs (LIVE):

| Chain | PositionManager | StateView |
|---|---|---|
| 1 | `0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e` | `0x7ffe42c4a5deea5b0fec41c94c136cf115597227` |
| 10 | `0x3c3ea4b57a46241e54610e5f022e5c45859a1017` | `0xc18a3169788f4f75a170290584eca6395c75ecdb` |
| 56 | `0x7a4a5c919ae2541aed11041a1aeee68f1287f95b` | `0xd13dd3d6e93f276fafc9db9e6bb47c1180aee0c4` |
| 130 | `0x4529a01c7a0410167c5740c487a8de60232617bf` | `0x86e8631a016f9068c3f085faf484ee3f5fdee8f2` |
| 137 | `0x1ec2ebf4f37e7363fdfe3551602425af0b3ceef9` | `0x5ea1bd7974c8a611cbab0bdcafcb1d9cc9b3ba5a` |
| 143 | `0x5b7ec4a94ff9bedb700fb82ab09d5846972f4016` | `0x77395f3b2e73ae90843717371294fa97cc419d64` |
| 8453 | `0x7c5f5a4bbd8fd63184577525326123b519429bdc` | `0xa3c0c9b65bad0b08107aa264b0f3db444b867a71` |
| 42161 | `0xd88f38f930b7952f2db2432cb002e7abbf3dd869` | `0x76fd297e2d437cd7f76d50f01afe6160f86e9990` |
| 43114 | `0xb74b1f14d2754acfcbbe1a221023a5cf50ab8acd` | `0xc3c9e198c735a4b97e3e683f391ccbdd60b69286` |
| 57073 | `0x1b35d13a2e2528f192637f14b05f0dc0e7deb566` | `0x76fd297e2d437cd7f76d50f01afe6160f86e9990` |

```
PositionManager.getPoolAndPositionInfo(uint256 id) -> ((address c0,address c1,uint24 fee,int24 tickSpacing,address hooks), uint256 info)
  info bits: [255..56] top 200 bits of poolId | [55..32] int24 tickUpper | [31..8] int24 tickLower | [7..0] hasSubscriber
PositionManager.getPositionLiquidity(uint256 id) -> uint128
poolId = keccak256(abi.encode(poolKey))        // 5 words, 160 bytes; matched info's top 200 bits LIVE
StateView.getSlot0(bytes32 poolId) -> (uint160 sqrtPriceX96,int24 tick,uint24 protocolFee,uint24 lpFee)
StateView.getPositionInfo(bytes32 poolId,address owner=PositionManager,int24 lower,int24 upper,bytes32 salt=bytes32(id)) -> (uint128 L,uint256 fg0Last,uint256 fg1Last)
StateView.getFeeGrowthInside(bytes32 poolId,int24 lower,int24 upper) -> (uint256,uint256)
fees = L * (inside - last mod 2^256) / 2^128 ;  amounts as in v3;  currency 0x0 = native coin
```
If `info == 0`, skip the id (LIVE: 593828). **CORRECTED - now simulated (LIVE):** `eth_simulateV1` with `traceTransfers` of `modifyLiquidities([DECREASE_LIQUIDITY 0, TAKE_PAIR])` from the owner matched the formula to the last unit on all 5 hookless positions with non-zero fees, and on 5 of 6 hooked ones. The exception shows that hooks matter: Ethereum id 570146 computed 114549910157371 / 240450 but would pay 141577900569017 / 375875. Label fees "estimated" only when `hooks != 0x0`.

Fixtures (LIVE, block 26723289): id 582889, owner `0xcc24da06dd219706565b04951e26a46be7c5a59a`, native/STRATA, out of range -> 0 + 99999999999999999999999999. Id 595000, owner `0xa87f6e104a7465fbc9b221396b8b2f181857b989`, FUN(8)/USDT(6), out of range -> 0 + 306269984 (306.27 USDT).

**Finding ids.** `balanceOf(user)` works and says *how many* exist, so the app can show "N positions not resolved" instead of silently missing them.

| Option | Result |
|---|---|
| **Deployless `ownerOf` scan** (CORRECTED: missed earlier) | **LIVE, keyless, works on every chain tried.** See below. |
| Routescan `GET https://api.routescan.io/v2/network/mainnet/evm/1/etherscan/api?module=account&action=tokennfttx&contractaddress=<PM>&address=<user>&page=1&offset=100&sort=asc` | LIVE, keyless. Chain **1** works. **CORRECTED:** the earlier replay {593828, 582889} was wrong. It read only page 1 (exactly 100 rows, the cap). Page 2 has 22 more rows and gives {582889, 595400}, which `ownerOf` confirms. The count happened to equal `balanceOf` = 2, so a matching count proves nothing: page until fewer than `offset` rows come back, then check `ownerOf` for each id. 43114 and 5000 answered. **"chain not supported"** for 10, 56, 100, 130, 137, 143, 146, 480, 999, 4326, 8453, 9745, 42161, 42220, 57073, 59144, 80094, 534352, 747474. |
| Blockscout hosted instances | Cloudflare challenge, HTTP 403. Not usable from a native client. |
| Envio HyperSync | HTTP 401, needs a token |
| QuickNode `eth_getLogs`, topic2 = user | 10,000 blocks per call: about 500 calls for Ethereum, about 5,000 for Base, about 24,000 for Arbitrum. Reasonable once on Ethereum, not elsewhere. |
| Zerion optional key | returns v4 LPs with the NFT in `receipt.nft_info` (DOC) |
| Manual token id entry | always works |

**Deployless scan (LIVE).** Send `eth_call` with only `data` (no `to`). The init code loops `PM.ownerOf(i)` for `i` in `[a,b)`, ignores reverts (burned ids), and returns the ids equal to the user. No contract is deployed.

- 9,000-10,000 ids per call; 20,000 exceeds the 50M gas cap on Ethereum, Base, Optimism, BNB and Unichain. Output over 24 KB (about 750 ids) fails with `CreateContractSizeLimit`, so skip wallets with a huge `balanceOf`.
- Total ids (`nextTokenId()`): 1: 595,466; 10: 551,826; 56: 1,934,409; 130: 2,504,301; 137: 193,689; 143: 689,456; 8453: 3,466,057; 42161: 273,747; 43114: 13,200; 57073: 248,624.
- Full scans, publicnode: Ethereum 67 calls, 27.7 s serial or **4.8 s** with 6 in parallel; Base 386 calls, 298 s serial or **30.3 s** with 6 in parallel; Arbitrum (arb1) 31 calls, 19.6 s, found 88 of 88 ids for `0x30b4b07f3b2da829af6fc459b58906a16a5f979e`.
- Skip it when `balanceOf(user)` is 0. Scan newest ids first and stop at `balanceOf` hits. Afterwards scan only from the last seen `nextTokenId()`, re-check `ownerOf` on cached ids, and rescan fully only if the count disagrees (an older id was transferred in).

The same scan covers any NFT without an index, such as ether.fi withdrawals.

Recommendation (CORRECTED): the deployless scan everywhere as a one-off background job, incremental after that. Routescan is an optional shortcut on Ethereum; Zerion and manual id entry are fallbacks.

### 3.7 Compound v3

From `https://raw.githubusercontent.com/compound-finance/comet/main/deployments/<net>/<market>/roots.json`. All answered `baseToken()`, `numAssets()`, `totalSupply()` (LIVE). Ronin's two markets were not called.

| Chain / market | Comet | Rewards |
|---|---|---|
| arbitrum/usdc.e | `0xA5EDBDD9646f8dFF606d7448e414884C7d905dCA` | `0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae` |
| arbitrum/usdc | `0x9c4ec768c28520B50860ea7a15bd7213a9fF58bf` | `0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae` |
| arbitrum/usdt | `0xd98Be00b5D27fc98112BdE293e487f8D4cA57d07` | `0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae` |
| arbitrum/weth | `0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486` | `0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae` |
| base/aero | `0x784efeB622244d2348d4F2522f8860B96fbEcE89` | `0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1` |
| base/usdbc | `0x9c4ec768c28520B50860ea7a15bd7213a9fF58bf` | `0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1` |
| base/usdc | `0xb125E6687d4313864e53df431d5425969c15Eb2F` | `0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1` |
| base/usds | `0x2c776041CCFe903071AF44aa147368a9c8EEA518` | `0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1` |
| base/weth | `0x46e6b214b524310239732D51387075E0e70970bf` | `0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1` |
| linea/usdc | `0x8D38A3d6B3c3B7d96D6536DA7Eef94A9d7dbC991` | `0x2c7118c4C88B9841FCF839074c26Ae8f035f2921` |
| linea/weth | `0x60F2058379716A64a7A5d29219397e79bC552194` | `0x2c7118c4C88B9841FCF839074c26Ae8f035f2921` |
| mainnet/usdc | `0xc3d688B66703497DAA19211EEdff47f25384cdc3` | `0x1B0e765F6224C21223AeA2af16c1C46E38885a40` |
| mainnet/usds | `0x5D409e56D886231aDAf00c8775665AD0f9897b56` | `0x1B0e765F6224C21223AeA2af16c1C46E38885a40` |
| mainnet/usdt | `0x3Afdc9BCA9213A35503b077a6072F3D0d5AB0840` | `0x1B0e765F6224C21223AeA2af16c1C46E38885a40` |
| mainnet/wbtc | `0xe85Dc543813B8c2CFEaAc371517b925a166a9293` | `0x1B0e765F6224C21223AeA2af16c1C46E38885a40` |
| mainnet/weth | `0xA17581A9E3356d9A858b789D68B4d866e593aE94` | `0x1B0e765F6224C21223AeA2af16c1C46E38885a40` |
| mainnet/wsteth | `0x3D0bb1ccaB520A66e607822fC55BC921738fAFE3` | `0x1B0e765F6224C21223AeA2af16c1C46E38885a40` |
| mantle/usde | `0x606174f62cd968d8e684c645080fa694c1D7786E` | `0xCd83CbBFCE149d141A5171C3D6a0F0fCCeE225Ab` |
| optimism/usdc | `0x2e44e174f7D53F0212823acC11C01A11d58c5bCB` | `0x443EA0340cb75a160F31A440722dec7b5bc3C2E9` |
| optimism/usdt | `0x995E394b8B2437aC8Ce61Ee0bC610D617962B214` | `0x443EA0340cb75a160F31A440722dec7b5bc3C2E9` |
| optimism/weth | `0xE36A30D249f7761327fd973001A32010b521b6Fd` | `0x443EA0340cb75a160F31A440722dec7b5bc3C2E9` |
| polygon/usdc | `0xF25212E676D1F7F89Cd72fFEe66158f541246445` | `0x45939657d1CA34A8FA39A924B71D28Fe8431e581` |
| polygon/usdt | `0xaeB318360f27748Acb200CE616E389A6C9409a07` | `0x45939657d1CA34A8FA39A924B71D28Fe8431e581` |
| scroll/usdc | `0xB2f97c1Bd3bf02f5e74d13f02E3e26F93D77CE44` | `0x70167D30964cbFDc315ECAe02441Af747bE0c5Ee` |
| unichain/usdc | `0x2c7118c4C88B9841FCF839074c26Ae8f035f2921` | `0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486` |
| unichain/weth | `0x6C987dDE50dB1dcDd32Cd4175778C2a291978E2a` | `0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486` |

```
balanceOf(address) -> uint256            // base supplied, with interest, base decimals
borrowBalanceOf(address) -> uint256      // base owed
numAssets() -> uint8
getAssetInfo(uint8) -> (uint8 offset,address asset,address priceFeed,uint64 scale,uint64 borrowCF,uint64 liquidateCF,uint64 liquidationFactor,uint128 supplyCap)
collateralBalanceOf(address user,address asset) -> uint128
getPrice(address priceFeed) -> uint256   // 8 decimals
CometRewards.getRewardOwed(address comet,address user) -> (address token,uint256 owed)
```
A user either supplies base **or** borrows it. Collateral can exist with no debt, so also check `userBasic(address) -> (int104,uint64,uint64,uint16 assetsIn,uint8)`: `assetsIn != 0` means collateral. `assetsIn` is a 16-bit map and some markets have 16+ assets (WETH has 17), so for those query every collateral balance (bits 16-23 should be in the fifth field, `_reserved`; UNVERIFIED on a real holder). `getRewardOwed` is not `view` but works through `eth_call`.

Gotcha: `getPrice` is quoted in the market's unit, and the WETH markets quote in ETH: the mainnet WETH market's base price is exactly 100000000, i.e. 1 ETH (LIVE). **CORRECTED - it is not only WETH:** mainnet/wsteth also returns exactly 100000000 (unit is wstETH) and mainnet/wbtc returns 100032031 (unit is BTC). Read as USD, a WBTC debt would show as $1. base/aero is in USD (42214000). Use your own prices.

Fixture (LIVE, block 26723148), mainnet USDC, user `0x9c6787437e76e0cf2e9c0b26cfa0c15b3a7a0663`: debt 25273.884295 USDC; collateral 0.84605839 WBTC, 7.668 WETH, 652.67463427 LINK, 0.54696406 cbBTC. With Comet prices: collateral $86,749.80 - debt $25,270.39 = **$61,479.40**. Reward 2.088448 COMP.

### 3.8 Pendle

`GET https://api-v2.pendle.finance/core/v1/dashboard/positions/database/{user}`: all chains in one call, no key (LIVE). **CORRECTED:** the limits are *computing units*, and this call costs **4** (`x-computing-unit: 4`; `remaining` fell 199, 195, 191). So 200 units per window is about 50 calls, and 200,000 per week about 50,000 calls (LIVE). The data is a **snapshot**: `positions[].updatedAt` was 2026-12-27T07:30:17Z, over 10 hours old, so show that time. LP and YT balances for the fixture still matched `balanceOf` on chain. Chains: 1, 56, 143, 196, 999, 4663, 8453, 9745, 42161, 10, 146, 5000, 80094.
```json
{"positions":[{"chainId":1,"totalOpen":2,"totalClosed":3,"totalSy":5,"openPositions":[{"marketId":"1-0x081e16e607d66c87066ec56aa82dc98844bcb411",
"pt":{"valuation":0,"balance":"0"},"yt":{"valuation":875.9683222607006,"balance":"28833013257460353343052","claimTokenAmounts":[]},
"lp":{"valuation":1920.256082883519,"balance":"914428518693787920615","activeBalance":"914428518693787920615","claimTokenAmounts":[{"token":"1-0x808507121b80c02388fad14726482e061b8da827","amount":"215612947852094649"}]}}],"closedPositions":[],"syPositions":[]}]}
```
Fixture user: `0xd555b8e06c36c32001f1b7a7de871469c214cf0b`. `valuation` is USD, `balance` raw units; claimables are raw and need pricing. `closedPositions` may hold dust. Each open position also has `crossPtPositions[]` (empty in the test). Empty wallet: `{"positions":[]}`.
Metadata: `GET /core/v1/markets/all?chainId=1` (name, expiry, pt/yt/sy ids as `chainId-address`), `GET /core/v1/{chainId}/assets/all` (addresses, decimals, `price.usd`). Hide PT, YT, LP and SY tokens from the wallet. vePENDLE/sPENDLE and Boros are not in this response (UNVERIFIED).

### 3.9 Fluid

Keyless REST (LIVE; `x-ratelimit-limit: 200`, window not stated):
- `GET https://api.fluid.instadapp.io/v2/{chainId}/users/{user}/nfts` - vault (borrow) positions
- `GET https://api.fluid.instadapp.io/v2/lending/{chainId}/users/{user}/positions` - fTokens. It lists every fToken, including zeros: use `underlyingAssets`, not `underlyingBalance` (that is the wallet's idle balance).
- `GET https://api.fluid.instadapp.io/v2/{chainId}/vaults`

```json
[{"id":"20594","supply":"140220014","borrow":"35000686118","isLiquidated":false,"isSupplyPosition":false,"tick":"3585","dustBorrow":"16494776","ownerAddress":"0x8f8bf736E4c74bC0BFDecAf9Aec49746B089808a",
"vault":{"id":"21","type":"1","address":"0x6F72895Cf6904489Bcd862c941c3D02a3eE4f03e","supplyToken":{"token0":{"symbol":"WBTC","decimals":8,"price":"49988.184498656075"}},"borrowToken":{"token0":{"symbol":"USDC","price":"0.999754801758"}}}}]
```
**Vault types:** 1 = normal; 2 = smart collateral; 3 = smart debt; 4 = both (73/23/10/14 on Ethereum). For smart sides the amount is **DEX shares**, not tokens: multiply by `supplyDexData.token0PerShare/token1PerShare` (or `borrowDexData`). The type mapping matches the live data: the first type 2 vault has WBTC+cbBTC collateral and USDC debt, type 3 has ETH collateral and USDC+USDT debt, type 4 has two tokens on both sides. `token_i = shares * token_iPerShare / 1e18`, in token decimals. **CORRECTED, now checked (LIVE):** NFT 20305 (type 2, vault 164, owner `0xece9c5246a6bc5424121f885d92ee2cef4aa5cca`): 1568.778188 shares * (0.978495 reUSD + 1.002844 USDT) = 1535.04 reUSD + 1573.24 USDT, debt 2788.17 USDT. Value per share is 2.1002 USDT against the vault's own `oraclePriceOperate` of 2098393944558942 / 1e15 = 2.0984. NFT 20314 (type 4, vault 61): the supply/debt share price ratio is 0.9819 against the oracle's 0.9796. Per-share values also equal `token0RealReserves / totalShares`.

On-chain fallback, same addresses on 1, 8453, 42161, 9745: VaultResolver `0xA5C3E16523eeeDDcC34706b0E6bE88b4c6EA95cC` - `positionsNftIdOfUser(address) -> uint256[]` (LIVE), `positionByNftId(uint256)`: words 0 id, 1 owner, 2 isLiquidated, 3 isSupplyPosition, 4 tick, 5 tickId, 6 beforeSupply, 7 beforeBorrow, 8 beforeDustBorrow, 9 supply, 10 borrow, 11 dustBorrow (values LIVE, names from the matching API fields). Vault factory NFT `0x324c5Dc1fC42c7a4D43d92df1eBA58a54d13Bf2d`. LendingResolver (Ethereum) `0x48D32f49aFeAEC7AE66ad7B9264f446fc11a1569.getAllFTokens() -> address[]`. fTokens are ERC-4626: fUSDC `0x9Fb7b4477576Fe5B32be4C1843aFB1e55F251B33` (1), `0xf42f5795D9ac7e9D757dB633D693cD548Cfd9169` (8453), `0x1A996cb54bb95462040408C06122D45D6Cdb6096` (42161).

Fixture (LIVE, block 26723215): user `0x8f8bf736e4c74bc0bfdecaf9aec49746b089808a`, NFT 20594: 1.40219997 WBTC, debt 35,000.624793 USDC; about $70,093 - $34,992 = $35,102.

### 3.10 Curve and Convex

Pool list: `GET https://api.curve.finance/v1/getPools/all/{ethereum|arbitrum|...}` (LIVE for ethereum: 2,547 pools, 1,177 gauges; large, so refresh daily and strip). Useful fields: `address, lpTokenAddress, gaugeAddress, totalSupply, usdTotal, coins[{address,symbol,decimals,poolBalance,usdPrice}]`.
```
lp = lpToken.balanceOf(user) + gauge.balanceOf(user) + convexRewardPool.balanceOf(user)
usd = usdTotal * lp / totalSupply ;  tokenAmount_i = poolBalance_i * lp / totalSupply
gauge.claimable_tokens(address) -> CRV, 18 decimals (not view; call with eth_call)
```
Convex Booster `0xF403C135812408BFbE8713b5A23a04b3D48AAE31`: `poolLength()` = 612, `poolInfo(uint256) -> (lptoken,token,gauge,crvRewards,stash,shutdown)`; 467 are live. Cache `crvRewards`; `balanceOf(user)` on all of them took 1.1 s in one multicall batch set (LIVE). **CORRECTED: scan all 612, not just the 467 live ones.** 46 shutdown pools still have over 1,000 LP staked, for example pid 325 (3.46M shares) and pid 384 (2.65M) (LIVE). `earned(user)` = CRV. **CVX minting has ended:** CVX `totalSupply()` is exactly 100,000,000e18, so the CVX reward on CRV is 0 (LIVE); do not estimate it. 497 pools have `extraRewardsLength() > 0`; those amounts are not tested.

Fixture (LIVE, block ~26723284): `0xb4d82c9994943ef7d096de999270c90809b67bd4`, gauge `0xf69fb60b79e463384b40dbfdfb633ab5a863c9a2`, pool pyUSD/crvUSD `0x625E92624Bc2D88619ACCc1788365A69767f6200`: 33281.337157652736510810 LP -> 5,874.85 PYUSD + 27,724.28 crvUSD, about $33,548; claimable 3.007637 CRV.

Gotchas: a pool with a missing or manipulated `usdPrice` breaks `usdTotal`; prefer own prices on `coins`. Convex pid 344's LP (`0xccd37eb6374ae5b1f0b85ac97eff14770e0d0063`) is **not** in the Curve list, **CORRECTED:** do not mark it "unpriced". 35 Convex LPs (27 live) are missing from the list and 33 of them, pid 344 included, are Curve Lend ERC-4626 vaults: use `asset()` + `convertToAssets()`. One share is about 0.001 crvUSD (pid 344: 1133036190344396 per 1e18), so pricing a share at $1 would be 1,000 times too high (LIVE). The Curve API also has arbitrum 690, base 1,187, optimism 237, polygon 1,660, fraxtal 250, sonic 175 and hyperliquid 69 pools; `plasma` is an invalid name (LIVE).

### 3.11 Euler v2

`GET https://v3.euler.finance/v3/accounts/{owner}/portfolio?chainId=1` (one chain per call), keyless, 1,000 requests/min per IP (LIVE headers, DOC). OpenAPI at `/v3/openapi.json`. Returns `portfolio.savings[]` and `portfolio.borrows[]`, where each borrow has `borrow{account,vault{asset{symbol,decimals}},borrowed,borrowedValueUsd,liquidity}` and `collaterals[]`.

Use `/portfolio`, not `/positions`: Euler has **sub-accounts** that differ from the owner in the last address byte (LIVE; up to 256 per owner, from prior knowledge), and `portfolio` resolves them from the owner. Data is a cached snapshot (7,421 s old in the test), so show its `snapshot.timestamp`. Add `forceFresh=true` only on manual refresh.

Fixture (LIVE): owner `0x2775e695be91352af6c066e308d52a84b694f0ed`, position in sub-account `...f0EC`: debt 0.185221 WETH ($295.87), collateral 0.222179 weETH ($394.08). On-chain check: vault `0xD8b27CF359b7D15710a5BE299AF6e7Bf904984C2`, `debtOf(subAccount)` = 185222213200975525. EVC (Ethereum) `0x0C9a3dd6b8F28529d72d7f9cE918D493519EE383.getAccountOwner(address)` (LIVE). Fallback vault reads: `balanceOf`, `convertToAssets`, `debtOf`.

### 3.12 Pending withdrawals and rewards

These hold value that appears in no token balance:
- Lido queue `0x889edC2eDab5f40e902b864aD4d7AdE8E412F9B1`: `getWithdrawalRequests(address) -> uint256[]`, `getWithdrawalStatus(uint256[]) -> (uint256 stETH,uint256 shares,address owner,uint256 timestamp,bool finalized,bool claimed)[]`. LIVE: id 145322, owner `0xf4e997e044dd5397a7c1f1a134e2fe1ebef56afd`, 10.193505401995494402 stETH.
- Ethena sUSDe `cooldowns(address) -> (uint104 cooldownEnd,uint152 underlyingUSDe)`. `cooldownDuration()` is currently **0** (LIVE), so new cooldowns are not being created; keep it for old ones (the silo still holds 2,879 USDe, LIVE).
- ether.fi withdrawal NFT `0x7d5706f6ef3F89B3951E23e557CDFBC3239D4E2c`: `nextRequestId()` = 85622, `balanceOf` works (LIVE). **CORRECTED, valuation:** `getRequest(uint256) -> (uint96 amountOfEEth,uint96 shareOfEEth,bool isValid,uint32 fee)`, `isFinalized(uint256)`, `ownerOf(uint256)`. Value is about `amountOfEEth` ETH (id 85621: 999.4922 eETH, 899.2 shares * 1.111559 agrees). `tokenOfOwnerByIndex` fails, so find ids with the `ownerOf` scan in 3.6: 18 calls, 1.2 s, found id 85610 for its owner (LIVE).
- Kinetiq withdrawal requests: not researched.
- Merkl: `GET https://api.merkl.xyz/v4/users/{user}/rewards?chainId=1`, keyless, `x-ratelimit-limit: 2400` per 60 s (LIVE). `chainId` is required: leaving it out returns HTTP 400. `chainId=1,8453` is accepted, so one call can cover several chains (LIVE). Claimable = `amount - claimed` (raw units, `token.decimals`, `token.price`); `pending` is separate. Aave, Morpho and Euler incentives often come this way.

### 3.13 HyperEVM summary

HyperLend, HypurrFi: section 3.2. Morpho (including Felix-curated vaults): 3.4, chain 999. Kinetiq kHYPE, stHYPE: 3.1. Project X, HyperSwap: 3.5. Pendle: 3.8. Felix CDP: the feUSD token `0x02c6a2fA58cC01A18B8D9E00eA48d65E4dF26c70` answers (LIVE), but its trove contracts were not researched.

## 4. Aggregator APIs

No provider was called with a key, so response shapes here are DOC.

| Provider | Free tier now | Notes |
|---|---|---|
| **Zerion** | $0 Developer: 2K requests/day, 3 RPS on the current pricing page; DeFi positions limited to 25% of quota | Best fit. Other Zerion pages give different numbers, so read the `RateLimit-Org-*` headers. Max 3 free organizations per IP per day. |
| Mobula | 10,000 credits/month, 1 RPS; `defi-positions` = 10 credits | Beta. EVM coverage listed: Aave v3, Lido, ether.fi, EigenLayer on Ethereum only. Too narrow. |
| Moralis | "There is no self-serve free plan" (docs index) | Rejected |
| Octav | No free credits; from $10 for 400 credits, 1 credit per address per call, 360 req/min | Good pay-as-you-go backup |
| DeBank Cloud | Paid units, no free tier stated in the docs read | Best known coverage, paid |
| Zapper | Official pages returned HTTP 403 to me; a third-party page says pay-as-you-go | UNVERIFIED |

### Zerion

```
GET https://api.zerion.io/v1/wallets/{address}/positions/?currency=usd&filter[positions]=only_complex&sort=value
Authorization: Basic base64(API_KEY + ":")
```
One call, not paginated, all chains (including HyperEVM, Base, Monad, Katana, Ink, Plasma, Robinhood). `data[].attributes`: `protocol`, `protocol_module` (lending, liquidity_pool, staked, locked, farming, yield, rewards...), `position_type` (`deposit|staked|reward|locked|loan|investment|wallet`), `quantity{int,decimals,float}`, `value`, `price`, `group_id`, `pool_address`, `market_id`, `health_factor`, `receipt{fungible_info|nft_info,quantity}`, `application_metadata{name,icon,url}`, `proxy`, `updated_at`; chain in `relationships.chain.data.id`.

- `loan` values are positive: subtract them.
- LPs return one row per token: group by `group_id`; fees come as `reward` rows in the same group.
- Errors: 401 bad key, 429 throttled, 503 temporarily unavailable. Treat an exhausted daily quota as "keep stale".

### Avoiding double counting with direct adapters

1. Keep a `claims` table: which adapter owns `(chain, protocol family)`, e.g. `(1, aave-v3)`, `(8453, uniswap-v3)`.
2. Drop every Zerion row whose chain and protocol map to an owned family. Match on `relationships.dapp.data.id` or `protocol` after normalising, and confirm with `pool_address` / `market_id` / receipt address against addresses the adapters know.
3. Ownership is by *supported* adapter, not by whether it returned rows. If the adapter fails, keep its own stale data; do not swap in Zerion rows for one refresh.
4. Exception: for Uniswap v4 merge by NFT id from `receipt.nft_info`, so Zerion can fill ids the app could not find.
5. Remaining Zerion rows go to a "via Zerion" group. Add each `receipt.fungible_info` contract to the wallet hide-list, once per `group_id`.
6. Use only `only_complex`. Wallet tokens stay with the app's own scanner.
7. Unknown protocol strings: show them but flag a possible duplicate if chain, token and amount match a direct position within 0.5%.
8. Poll at most every 15-30 minutes plus manual refresh. **CORRECTED:** the 25% sublimit is on the plan's *monthly* quota (Zerion rate-limits page), not a 500/day cap; about 500/day is only the average, shared by all addresses.

## 5. Refresh plan

- Ship static address tables in the binary. Refresh pool, gauge and market lists at most daily (Curve list, Aero pools and gauges, Convex pools, Aave reserves).
- Per chain: one discovery multicall, then one detail multicall for non-zero hits. Most wallets need 1-2 calls per chain.
- REST sources (Morpho 3 calls, Pendle 1, Fluid 2 per chain, Euler 1 per chain, Merkl 1 per chain) run in parallel with their own timeout, timestamp and stale state.
- A failed call must never be read as zero. With `allowFailure=true`, `success=false` or empty return data means "unknown": keep the old value.

## 6. Not verified

- Uniswap v4 fee values on hooked pools (one of 6 differed; section 3.6).
- Old Aerodrome Sugar output, veAERO/veNFT, Aero reward token and basic pools.
- Which token Aero `earned` amounts are paid in, and its price.
- Convex extra rewards; valuing positions on Curve chains other than Ethereum.
- Venus (55 markets answered on `0xfD36E2c2a6789Db23113685031d7F16329158384`), EigenLayer, GMX, Yearn, Felix CDP, Kinetiq withdrawals.
- All keyed provider responses.

## 7. Sources

Aave address book (github.com/bgd-labs/aave-address-book), aave/aave-v4, compound-finance/comet, dromos-labs/metadex-slipstream-public and metadex-public, velodrome-finance/sugar, developers.uniswap.org/contracts/v4/deployments, docs.morpho.org/api.md, docs.pendle.finance/llms.txt, v3.euler.finance/v3/openapi.json, aave.com/docs/llms.txt, developers.zerion.io, zerion.io/api, docs.mobula.io/pricing.md, docs.octav.fi/api/pricing.md, docs.moralis.com/llms.txt, docs.cloud.debank.com, quicknode.com/docs/ethereum/eth_getLogs, api.llama.fi/protocols.

## 8. Still missing for a developer (from the verification pass)

- Curve Lend / crvUSD loans, Aura/Balancer, vote-locked tokens (veCRV, vlCVX, vePENDLE, veAERO), stkAAVE/Umbrella, EigenLayer, GMX, Venus and Uniswap v2: no adapter spec, so their value will be missing without an aggregator.
- Aero emission token and price; basic-pool (v2-style) gauges, which use `earned(address)`.
- A user-address fixture for old Aerodrome gauges.
- Prices for receipt-like collateral (PT, reUSD, sUSDai): Fluid, Morpho and Euler positions often use tokens the normal price source does not list.
- Kinetiq and stHYPE unstaking queues.
- Reorg/consistency rule: pin all sub-calls of one adapter to one block number, or debt and collateral can come from different blocks.
