# own-debank

[한국어](#한국어) | [English](#english)

## 한국어

지갑 주소만 넣으면 토큰, DeFi 포지션, 거래소(Hyperliquid·Lighter·Arcus) 잔액을 한 화면에 모아 보여 주는 개인용 조회 앱입니다.
Rust와 Slint로 만든 네이티브 앱이며 Windows와 Android에서 같은 코드로 동작합니다. 웹뷰, 자체 서버, 백그라운드 서비스는 없습니다.

읽기 전용입니다. 개인 키, 시드 문구, 서명을 요구하는 기능이 없습니다.

| Windows | Android |
|---|---|
| ![Windows](docs/screenshots/win-overview.png) | ![Android](docs/screenshots/android-overview.png) |

### 보여 주는 것

- **지갑**: 21개 체인의 네이티브 코인과 내장 목록의 토큰. 목록에 없는 토큰은 설정에서 주소로 추가합니다.
- **거래소**: Hyperliquid(현물, 선물, 볼트, 스테이킹, 대출, 하위 계정, 예측 시장), Lighter(Core와 Robinhood, 하위 계정, 풀, 옵션), Arcus(선물, 토큰 담보, 하위 계정)
- **대출**: Aave V3·V4, Spark, HyperLend, Compound V3, Morpho, Euler, Fluid
- **유동성**: Uniswap V3·V4, PancakeSwap V3, Aerodrome, Velodrome, Project X, HyperSwap, Curve, Convex, Pendle
- **스테이킹·예치**: Lido, Rocket Pool, ether.fi, Ethena, Sky, Kinetiq 등의 토큰, 락업, 출금 대기, Merkl 보상
- 총액(USD/KRW), 체인별·계정별 필터, 24시간 변동과 총액 추이
- 계정 순서는 계정 목록의 손잡이(=)를 끌어 바꾸고, 토큰을 누르면 컨트랙트 주소를 보고 복사할 수 있습니다
- 여러 계정에 있는 토큰은 한 줄로 합치고, 누르면 계정별 수량이 펼쳐집니다

앱을 켜면 저장된 마지막 결과를 먼저 그리고 새로 조회합니다. 자동 새로고침은 화면이 켜져 있을 때만 하며 기본 5분입니다.

### 실행과 설치

실행 파일은 저장소에 없습니다. 아래 [빌드](#빌드)를 하면 `out\`에 생깁니다.

- **Windows**: `out\own-debank.exe`를 실행합니다. 설치가 필요 없습니다.
- **Android**(8.0 이상, arm64): `out\own-debank-arm64.apk`를 기기로 옮겨 설치하거나 `adb install -r out\own-debank-arm64.apk`를 실행합니다.

처음 켜면 **계정 추가**에서 `0x` 주소나 ENS 이름(예: `vitalik.eth`)을 넣습니다. 계정은 여러 개 추가할 수 있습니다.

### 빌드

PowerShell 7과 Rust 1.92 이상이 필요합니다.

```powershell
.\scripts\build-windows.ps1     # out\own-debank.exe
.\scripts\build-apk.ps1 -Out own-debank-arm64.apk
cargo test --workspace
cargo run -p own-debank-cli -- vitalik.eth   # 콘솔에서 확인
```

APK를 만들려면 추가로 JDK(`JAVA_HOME`), Android SDK(platform 36, build-tools 36.0.0), NDK 30.0.16248370, `cargo-ndk`,
Rust 타깃 `aarch64-linux-android`가 필요합니다. Gradle은 쓰지 않습니다.
네트워크를 쓰는 테스트는 `cargo test -p <크레이트> -- --ignored --test-threads=1`로 따로 돌립니다.

#### 서명 키 백업

첫 APK 빌드 때 `%USERPROFILE%\.own-debank`에 서명 키(`release.keystore`)와 비밀번호(`release.password`)가 생깁니다.
**두 파일을 함께 안전한 곳에 백업하세요.** 잃어버리면 설치된 앱을 업데이트할 수 없고, 지우고 새로 설치해야 합니다.

### 선택 설정

둘 다 비워 두어도 동작합니다.

- **QuickNode 주소**: `https://이름.quiknode.pro/토큰/` 형식의 주소 하나를 넣으면 나머지 체인의 주소를 만들어 공개 RPC보다 먼저 씁니다.
  다른 체인까지 쓰려면 QuickNode에서 그 엔드포인트의 Multichain을 켜야 합니다. 실패한 체인은 공개 RPC로 넘어갑니다.
  QuickNode를 쓰면 한 번에 더 많이 조회합니다. 모든 체인을 합쳐 초당 80건을 넘지 않으며, 요금제 한도에 걸리면(429) 스스로 속도를 낮춥니다.
- **Zerion 키**: 이 앱이 직접 읽지 않는 프로토콜의 포지션을 보완합니다. 실제 키로 시험하지는 못했습니다.

### 데이터와 개인정보

- 설정, 마지막 결과, 총액 기록은 기기에만 저장합니다. Windows는 `%LOCALAPPDATA%\own-debank`, Android는 앱 전용 저장소입니다.
- QuickNode 주소와 Zerion 키는 암호화하지 않은 채 `settings.json`에 저장됩니다. 화면과 오류 메시지에는 나오지 않습니다.
- 조회하려면 지갑 주소를 외부에 보내야 합니다. 받는 곳은 공개 RPC(또는 내 QuickNode), Hyperliquid, Lighter, Arcus, Morpho, Euler, Fluid, Merkl이고,
  키를 넣었다면 Zerion도 받습니다. 가격 조회(DefiLlama, DexScreener, CoinGecko)에는 주소가 아니라 보유 토큰 목록이 갑니다.
- 앱에서 계정을 삭제하면 그 계정의 저장 데이터도 지웁니다. 추적이나 분석 기능은 없습니다.

### 한계

- 금액은 공개 데이터로 계산한 추정치입니다. 위에 없는 프로토콜, NFT, EVM이 아닌 체인은 보이지 않습니다.
- 내장 목록에 없는 토큰은 자동으로 찾지 못합니다.
- 가격이 없거나, 보유액이 가장 깊은 풀의 절반을 넘을 만큼 유동성이 부족한 토큰은 보여 주되 합계에서 뺍니다. 대형 코인은 예외입니다.
  DexScreener에 풀 정보가 없는 토큰은 유동성을 확인할 수 없어 가격이 있으면 그대로 더합니다.
  Hyperliquid 현물도 거래량과 호가에 비해 너무 크면 뺍니다. 그래서 거래소 화면의 총액과 다를 수 있습니다.
- 조회하지 못한 부분은 0이 아니라 이전 값과 그 시각으로 남습니다. 화면의 '확인 필요'에서 무엇이 빠졌는지 볼 수 있습니다.
- 새 Curve 풀과 Pendle 마켓은 목록을 하루에 한 번 받으므로 최대 하루 늦게 보입니다.
- 24시간 변동은 앱을 켜 두거나 열어 본 기록이 있어야 나옵니다.

구조와 규칙은 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), 조사 자료는 `docs/research`에 있습니다.

---

## English

A personal, read-only portfolio viewer. Enter a wallet address and it shows your tokens, DeFi positions and exchange balances (Hyperliquid, Lighter and Arcus) on one screen.
It is a native app written in Rust with Slint, and the same code runs on Windows and Android. There is no web view, no server of its own and no background service.

It never asks for a private key, a seed phrase or a signature. The app's interface is in Korean.

### What it shows

- **Wallet**: native coins and tokens from the built-in list on 21 chains. Tokens outside the list can be added by address in the settings.
- **Exchanges**: Hyperliquid (spot, perps, vaults, staking, lending, sub-accounts, prediction markets), Lighter (Core and Robinhood, sub-accounts, pools, options) and Arcus (perps, token collateral, sub-accounts)
- **Lending**: Aave V3 and V4, Spark, HyperLend, Compound V3, Morpho, Euler, Fluid
- **Liquidity**: Uniswap V3 and V4, PancakeSwap V3, Aerodrome, Velodrome, Project X, HyperSwap, Curve, Convex, Pendle
- **Staking and deposits**: tokens from Lido, Rocket Pool, ether.fi, Ethena, Sky, Kinetiq and others, locked tokens, pending withdrawals, Merkl rewards
- Total value (USD/KRW), filters by chain and account, 24-hour change and history of the total
- Drag the handle (=) in the account list to reorder accounts; tap a token to see and copy its contract address
- A token held by several accounts is one line; tap it to see what each account holds

On launch the app draws the last saved result first, then refreshes it. Automatic refresh runs only while the app is on screen, every 5 minutes by default.

### Run and install

The repository does not contain binaries. [Build](#build) creates them in `out\`.

- **Windows**: run `out\own-debank.exe`. No installation is needed.
- **Android** (8.0 or later, arm64): copy `out\own-debank-arm64.apk` to the device and install it, or run `adb install -r out\own-debank-arm64.apk`.

On first launch, choose **계정 추가** (Add account) and enter a `0x` address or an ENS name such as `vitalik.eth`. You can add several accounts.

### Build

You need PowerShell 7 and Rust 1.92 or later.

```powershell
.\scripts\build-windows.ps1     # out\own-debank.exe
.\scripts\build-apk.ps1 -Out own-debank-arm64.apk
cargo test --workspace
cargo run -p own-debank-cli -- vitalik.eth   # check in the console
```

The APK also needs a JDK (`JAVA_HOME`), the Android SDK (platform 36, build-tools 36.0.0), NDK 30.0.16248370, `cargo-ndk`
and the Rust target `aarch64-linux-android`. Gradle is not used.
Tests that use the network run separately: `cargo test -p <crate> -- --ignored --test-threads=1`.

#### Back up the signing key

The first APK build creates a signing key (`release.keystore`) and its password (`release.password`) in `%USERPROFILE%\.own-debank`.
**Back up both files together in a safe place.** If you lose them, you cannot update the installed app and have to uninstall and reinstall it.

### Optional settings

The app works with both left empty.

- **QuickNode URL**: enter one URL of the form `https://name.quiknode.pro/token/`. The app derives the URLs of the other chains from it and tries them before public RPCs.
  Other chains need Multichain turned on for that endpoint in QuickNode. Chains that fail fall back to public RPCs.
  With QuickNode the app reads more at once: up to 80 requests per second over all chains, less when the plan's limit is hit (429).
- **Zerion key**: adds positions in protocols the app does not read itself. This has not been tested with a real key.

### Data and privacy

- Settings, last results and the history of the total stay on the device: `%LOCALAPPDATA%\own-debank` on Windows, the app's private storage on Android.
- The QuickNode URL and the Zerion key are stored unencrypted in `settings.json`. They do not appear on screen or in error messages.
- Lookups have to send your wallet address to outside services: public RPCs (or your QuickNode), Hyperliquid, Lighter, Arcus, Morpho, Euler, Fluid and Merkl,
  plus Zerion if you set a key. Price lookups (DefiLlama, DexScreener, CoinGecko) receive the list of tokens held, not the address.
- Deleting an account in the app also deletes its stored data. There is no tracking or analytics.

### Limits

- Amounts are estimates based on public data. Protocols not listed above, NFTs and non-EVM chains are not shown.
- Tokens outside the built-in list are not found automatically.
- A token with no price, or with too little liquidity (your holding is worth more than half of its deepest pool), is shown but left out of the total. Major coins are exempt.
  If DexScreener has no pool data for a token, its liquidity cannot be checked, so it counts in full when it has a price.
  Hyperliquid spot holdings that are too large for their volume and order book are also left out, so the total can differ from the exchange's own page.
- Anything that could not be read keeps its previous value and time instead of becoming zero. The **확인 필요** (Needs attention) tag on screen lists what is missing.
- New Curve pools and Pendle markets can appear up to a day late, because their lists are downloaded once a day.
- The 24-hour change needs history from earlier use of the app.

The structure and rules are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), and the research notes are in `docs/research`.
