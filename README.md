# own-debank

지갑 주소만 넣으면 토큰, DeFi 포지션, 거래소(Hyperliquid·Lighter) 잔액을 한 화면에 모아 보여 주는 개인용 조회 앱입니다.
Rust와 Slint로 만든 네이티브 앱이며 Windows와 Android에서 같은 코드로 동작합니다. 웹뷰, 자체 서버, 백그라운드 서비스는 없습니다.

읽기 전용입니다. 개인 키, 시드 문구, 서명을 요구하는 기능이 없습니다.

| Windows | Android |
|---|---|
| ![Windows](docs/screenshots/win-overview.png) | ![Android](docs/screenshots/android-overview.png) |

## 보여 주는 것

- **지갑**: 21개 체인의 네이티브 코인과 내장 목록의 토큰. 목록에 없는 토큰은 설정에서 주소로 추가합니다.
- **거래소**: Hyperliquid(현물, 선물, 볼트, 스테이킹, 대출, 하위 계정, 예측 시장), Lighter(Core와 Robinhood, 하위 계정, 풀, 옵션)
- **대출**: Aave V3·V4, Spark, HyperLend, Compound V3, Morpho, Euler, Fluid
- **유동성**: Uniswap V3·V4, PancakeSwap V3, Aerodrome, Velodrome, Project X, HyperSwap, Curve, Convex, Pendle
- **스테이킹·예치**: Lido, Rocket Pool, ether.fi, Ethena, Sky, Kinetiq 등의 토큰, 락업, 출금 대기, Merkl 보상
- 총액(USD/KRW), 체인별·계정별 필터, 24시간 변동과 총액 추이

앱을 켜면 저장된 마지막 결과를 먼저 그리고 새로 조회합니다. 자동 새로고침은 화면이 켜져 있을 때만 하며 기본 5분입니다.

## 실행과 설치

실행 파일은 저장소에 없습니다. 아래 [빌드](#빌드)를 하면 `out\`에 생깁니다.

- **Windows**: `out\own-debank.exe`를 실행합니다. 설치가 필요 없습니다.
- **Android**(8.0 이상, arm64): `out\own-debank-arm64.apk`를 기기로 옮겨 설치하거나 `adb install -r out\own-debank-arm64.apk`를 실행합니다.

처음 켜면 **계정 추가**에서 `0x` 주소나 ENS 이름(예: `vitalik.eth`)을 넣습니다. 계정은 여러 개 추가할 수 있습니다.

## 빌드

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

### 서명 키 백업

첫 APK 빌드 때 `%USERPROFILE%\.own-debank`에 서명 키(`release.keystore`)와 비밀번호(`release.password`)가 생깁니다.
**두 파일을 함께 안전한 곳에 백업하세요.** 잃어버리면 설치된 앱을 업데이트할 수 없고, 지우고 새로 설치해야 합니다.

## 선택 설정

둘 다 비워 두어도 동작합니다.

- **QuickNode 주소**: `https://이름.quiknode.pro/토큰/` 형식의 주소 하나를 넣으면 나머지 체인의 주소를 만들어 공개 RPC보다 먼저 씁니다.
  다른 체인까지 쓰려면 QuickNode에서 그 엔드포인트의 Multichain을 켜야 합니다. 실패한 체인은 공개 RPC로 넘어갑니다.
- **Zerion 키**: 이 앱이 직접 읽지 않는 프로토콜의 포지션을 보완합니다. 실제 키로 시험하지는 못했습니다.

## 데이터와 개인정보

- 설정, 마지막 결과, 총액 기록은 기기에만 저장합니다. Windows는 `%LOCALAPPDATA%\own-debank`, Android는 앱 전용 저장소입니다.
- QuickNode 주소와 Zerion 키는 암호화하지 않은 채 `settings.json`에 저장됩니다. 화면과 오류 메시지에는 나오지 않습니다.
- 조회하려면 지갑 주소를 외부에 보내야 합니다. 받는 곳은 공개 RPC(또는 내 QuickNode), Hyperliquid, Lighter, Morpho, Euler, Fluid, Merkl이고,
  키를 넣었다면 Zerion도 받습니다. 가격 조회(DefiLlama, DexScreener, CoinGecko)에는 주소가 아니라 보유 토큰 목록이 갑니다.
- 앱에서 계정을 삭제하면 그 계정의 저장 데이터도 지웁니다. 추적이나 분석 기능은 없습니다.

## 한계

- 금액은 공개 데이터로 계산한 추정치입니다. 위에 없는 프로토콜, NFT, EVM이 아닌 체인은 보이지 않습니다.
- 내장 목록에 없는 토큰은 자동으로 찾지 못합니다.
- 가격이 없거나, 보유액이 가장 깊은 풀의 절반을 넘을 만큼 유동성이 부족한 토큰은 보여 주되 합계에서 뺍니다. 대형 코인은 예외입니다.
  DexScreener에 풀 정보가 없는 토큰은 유동성을 확인할 수 없어 가격이 있으면 그대로 더합니다.
  Hyperliquid 현물도 거래량과 호가에 비해 너무 크면 뺍니다. 그래서 거래소 화면의 총액과 다를 수 있습니다.
- 조회하지 못한 부분은 0이 아니라 이전 값과 그 시각으로 남습니다. 화면의 '확인 필요'에서 무엇이 빠졌는지 볼 수 있습니다.
- 새 Curve 풀과 Pendle 마켓은 목록을 하루에 한 번 받으므로 최대 하루 늦게 보입니다.
- 24시간 변동은 앱을 켜 두거나 열어 본 기록이 있어야 나옵니다.

구조와 규칙은 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), 조사 자료는 `docs/research`에 있습니다.
