//! Liquid staking and savings tokens held in the wallet, shown as the underlying amount by protocol.
//! Morpho, Euler and Fluid vaults belong to `odb-lending`.
use crate::common::{
    AVAX, Asset, ETH, HYPE, Part, Protocol, Reader, STETH, by_chain, need, sub_user,
};
use odb_core::{
    Address, Ctx, Error, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256, addr,
    abi::{Call, Data, units},
    chains::CHAINS,
    rpc::Sub,
};

/// Underlying per share.
enum Rate {
    /// Rebasing or redeemable 1:1.
    Same,
    /// The token's own ERC-4626 `convertToAssets`.
    Vault,
    /// Chain, contract and view function. Bridged tokens have no rate of their own and use the home chain.
    /// Functions with an argument take a share amount, the others return the rate with 18 decimals.
    At(u64, &'static str, &'static str),
}
struct Entry {
    protocol: &'static Protocol,
    chain: u64,
    symbol: &'static str,
    address: &'static str,
    decimals: u8,
    asset: &'static Asset,
    rate: Rate,
}
impl Entry {
    fn token(&self) -> TokenRef {
        TokenRef::new(self.chain, addr(self.address))
    }
    fn id(&self) -> String {
        format!("staking:{}:{}", self.chain, self.token().address)
    }
    /// Chain and call that give the rate.
    fn rate_call(&self) -> Option<(u64, Sub)> {
        let (chain, to, f) = match self.rate {
            Rate::Same => return None,
            Rate::Vault => (self.chain, self.address, ASSETS),
            Rate::At(chain, to, f) => (chain, to, f),
        };
        let mut call = Call::new(f);
        if !f.ends_with("()") {
            call = call.uint(PROBE);
        }
        Some((chain, Sub::new(addr(to), call)))
    }
    /// Underlying whole units per whole share.
    fn rate(&self, answer: Data) -> Result<f64> {
        let out = answer.uint(0)?;
        let takes_shares = !matches!(self.rate, Rate::At(_, _, f) if f.ends_with("()"));
        let rate = if takes_shares {
            f64::from(out) / f64::from(PROBE) * 10f64.powi(self.decimals as i32 - self.asset.decimals as i32)
        } else {
            units(out, 18)
        };
        if rate > 0.0 { Ok(rate) } else { Err(Error::other("교환비가 0입니다")) }
    }
    fn position(&self, shares: U256, rate: f64) -> Position {
        let amount = units(shares, self.decimals) * rate;
        let holding = self.asset.holding(self.chain, Role::Asset, amount);
        let mut p = self.protocol.position(self.id(), self.chain, self.kind(), self.symbol, vec![holding]);
        if !matches!(self.rate, Rate::Same) {
            p.note = format!("1 {} = {rate:.4} {}", self.symbol, self.asset.symbol);
        }
        p
    }
    fn kind(&self) -> Kind {
        let stable = !matches!(self.asset.symbol, "ETH" | "stETH" | "HYPE" | "BNB" | "AVAX" | "POL" | "S" | "MON" | "BERA");
        if stable { Kind::Vault } else { Kind::Staked }
    }
}

const ASSETS: &str = "convertToAssets(uint256)";
/// Shares used to ask for a rate: large enough for 6-decimal assets, small enough for a uint96 argument.
const PROBE: U256 = U256::from_limbs([11515845246265065472, 54210108, 0, 0]); // 10^27

static LIDO: Protocol = Protocol { id: "lido", name: "Lido", url: "https://stake.lido.fi/" };
static ROCKET: Protocol = Protocol { id: "rocket-pool", name: "Rocket Pool", url: "https://stake.rocketpool.net/" };
static ETHERFI: Protocol = Protocol { id: "ether-fi", name: "ether.fi", url: "https://app.ether.fi/" };
static COINBASE: Protocol = Protocol { id: "coinbase-staking", name: "Coinbase Staking", url: "https://www.coinbase.com/cbeth" };
static BINANCE: Protocol = Protocol { id: "binance-staking", name: "Binance Staking", url: "https://www.binance.com/en/wbeth" };
static STAKEWISE: Protocol = Protocol { id: "stakewise", name: "StakeWise", url: "https://app.stakewise.io/" };
static RENZO: Protocol = Protocol { id: "renzo", name: "Renzo", url: "https://app.renzoprotocol.com/" };
static KELP: Protocol = Protocol { id: "kelp", name: "Kelp DAO", url: "https://kerneldao.com/kelp/" };
static METH: Protocol = Protocol { id: "meth", name: "mETH Protocol", url: "https://www.methprotocol.xyz/" };
static STADER: Protocol = Protocol { id: "stader", name: "Stader", url: "https://www.staderlabs.com/" };
static LIQUID: Protocol = Protocol { id: "liquid-collective", name: "Liquid Collective", url: "https://liquidcollective.io/" };
static SWELL: Protocol = Protocol { id: "swell", name: "Swell", url: "https://app.swellnetwork.io/" };
static ORIGIN: Protocol = Protocol { id: "origin", name: "Origin", url: "https://app.originprotocol.com/" };
static PUFFER: Protocol = Protocol { id: "puffer", name: "Puffer", url: "https://app.puffer.fi/" };
static FRAX: Protocol = Protocol { id: "frax", name: "Frax", url: "https://frax.com/" };
static AUTO: Protocol = Protocol { id: "auto-finance", name: "Auto Finance", url: "https://app.auto.finance/" };
static YO: Protocol = Protocol { id: "yo", name: "YO", url: "https://app.yo.xyz/" };
static ETHENA: Protocol = Protocol { id: "ethena", name: "Ethena", url: "https://app.ethena.fi/" };
static SKY: Protocol = Protocol { id: "sky", name: "Sky", url: "https://app.sky.money/" };
static SPARK: Protocol = Protocol { id: "spark", name: "Spark", url: "https://app.spark.fi/" };
static CURVE: Protocol = Protocol { id: "curve", name: "Curve", url: "https://www.curve.finance/crvusd/ethereum/scrvUSD" };
static MAPLE: Protocol = Protocol { id: "maple", name: "Maple", url: "https://app.maple.finance/earn" };
static FALCON: Protocol = Protocol { id: "falcon", name: "Falcon Finance", url: "https://app.falcon.finance/" };
static AAVE: Protocol = Protocol { id: "aave-staking", name: "Aave Staking", url: "https://app.aave.com/sgho/" };
static YEARN: Protocol = Protocol { id: "yearn", name: "Yearn", url: "https://yearn.fi/" };
static INVERSE: Protocol = Protocol { id: "inverse", name: "Inverse Finance", url: "https://www.inverse.finance/sDOLA" };
static FX: Protocol = Protocol { id: "fx-protocol", name: "f(x) Protocol", url: "https://fx.aladdin.club/" };
static CAP: Protocol = Protocol { id: "cap", name: "Cap", url: "https://cap.app/" };
static INFINIFI: Protocol = Protocol { id: "infinifi", name: "infiniFi", url: "https://app.infinifi.xyz/" };
static RESERVOIR: Protocol = Protocol { id: "reservoir", name: "Reservoir", url: "https://app.reservoir.xyz/" };
static NOON: Protocol = Protocol { id: "noon", name: "Noon", url: "https://app.noon.capital/" };
static NEUTRL: Protocol = Protocol { id: "neutrl", name: "Neutrl", url: "https://app.neutrl.fi/" };
static USDAI: Protocol = Protocol { id: "usd-ai", name: "USD.AI", url: "https://app.usd.ai/" };
static PENDLE: Protocol = Protocol { id: "pendle", name: "Pendle", url: "https://app.pendle.finance/sPENDLE" };
static AVANTIS: Protocol = Protocol { id: "avantis", name: "Avantis", url: "https://www.avantisfi.com/earn" };
static AVANT: Protocol = Protocol { id: "avant", name: "Avant", url: "https://app.avantprotocol.com/" };
static BENQI: Protocol = Protocol { id: "benqi", name: "BENQI", url: "https://staking.benqi.fi/" };
static HYPHA: Protocol = Protocol { id: "hypha", name: "Hypha", url: "https://app.hypha.sh/" };
static LISTA: Protocol = Protocol { id: "lista", name: "Lista DAO", url: "https://lista.org/liquid-staking/BNB" };
static BEETS: Protocol = Protocol { id: "beets", name: "Beets", url: "https://beets.fi/stake" };
static BERA: Protocol = Protocol { id: "berachain-staking", name: "Berachain Staking", url: "https://hub.berachain.com/" };
static INFRARED: Protocol = Protocol { id: "infrared", name: "Infrared", url: "https://infrared.finance/" };
static FASTLANE: Protocol = Protocol { id: "fastlane", name: "FastLane", url: "https://shmonad.xyz/" };
static KINTSU: Protocol = Protocol { id: "kintsu", name: "Kintsu", url: "https://kintsu.xyz/" };
static MAGMA: Protocol = Protocol { id: "magma", name: "Magma", url: "https://www.magmastaking.xyz/" };
static APRIORI: Protocol = Protocol { id: "apriori", name: "aPriori", url: "https://stake.apr.io/" };
static KINETIQ: Protocol = Protocol { id: "kinetiq", name: "Kinetiq", url: "https://kinetiq.xyz/" };
static STHYPE: Protocol = Protocol { id: "valantis-sthype", name: "stHYPE", url: "https://www.staked-hype.fi/" };
static HYPERBEAT: Protocol = Protocol { id: "hyperbeat", name: "Hyperbeat", url: "https://app.hyperbeat.org/" };

macro_rules! assets { ($($name:ident $chain:literal $symbol:literal $decimals:literal $address:literal;)+) => {
    $(static $name: Asset = Asset { symbol: $symbol, chain: $chain, address: $address, decimals: $decimals };)+
}}
assets! {
    USDC 1 "USDC" 6 "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
    USDT 1 "USDT" 6 "0xdAC17F958D2ee523a2206206994597C13D831ec7";
    DAI 1 "DAI" 18 "0x6B175474E89094C44Da98b954EedeAC495271d0F";
    USDS 1 "USDS" 18 "0xdC035D45d973E3EC169d2276DDab16f1e407384F";
    USDE 1 "USDe" 18 "0x4c9EDD5852cd905f086C759E8383e09bff1E68B3";
    ENA 1 "ENA" 18 "0x57e114B691Db790C35207b2e685D4A43181e6061";
    GHO 1 "GHO" 18 "0x40D16FC0246aD3160Ccc09B8D0D3A2cD28aE6C2f";
    CRVUSD 1 "crvUSD" 18 "0xf939E0A03FB07F59A73314E73794Be0E57ac1b4E";
    FRXETH 1 "frxETH" 18 "0x5E8422345238F34275888049021821E8E08CAa1f";
    FRXUSD 1 "frxUSD" 18 "0xCAcd6fd266aF91b8AeD52aCCc382b4e165586E29";
    USDF 1 "USDf" 18 "0xFa2B947eEc368f42195f24F36d2aF29f7c24CeC2";
    DOLA 1 "DOLA" 18 "0x865377367054516e17014CcdED1e7d814EDC9ce4";
    FXSP 1 "fxSP" 18 "0x65C9A641afCEB9C0E6034e558A319488FA0FA3be";
    CUSD 1 "cUSD" 18 "0xcCcc62962d17b8914c62D74FfB843d73B2a3cccC";
    IUSD 1 "iUSD" 18 "0x48f9e38f3070AD8945DFEae3FA70987722E3D89c";
    RUSD 1 "rUSD" 18 "0x09D4214C03D01F49544C0448DBE3A27f768F2b34";
    USN 1 "USN" 18 "0xdA67B4284609d2d48e5d10cfAc411572727dc1eD";
    NUSD 1 "NUSD" 18 "0xE556ABa6fe6036275Ec1f87eda296BE72C811BCE";
    PENDLE_TOKEN 1 "PENDLE" 18 "0x808507121B80c02388fAd14726482e061B8da827";
    ARB_USDC 42161 "USDC" 6 "0xaf88d065e77c8cC2239327C5EDb3A432268e5831";
    ARB_USDAI 42161 "USDai" 18 "0x0A1a1A107E45b7Ced86833863f482BC5f4ed82EF";
    BASE_USDC 8453 "USDC" 6 "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
    BASE_BTC 8453 "cbBTC" 8 "0xcbB7C0000aB88B473b1f5aFd9ef808440eed33Bf";
    OP_USDC 10 "USDC" 6 "0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85";
    UNI_USDC 130 "USDC" 6 "0x078D782b760474a361dDA0AF3839290b0EF57AD6";
    AVAX_AVUSD 43114 "avUSD" 18 "0x24dE8771bC5DdB3362Db529Fc3358F2df3A0E346";
    AVAX_USDC 43114 "USDC" 6 "0xB97EF9Ef8734C71904D8002F8b6Bc66Dd9c48a6E";
    XDAI 100 "xDAI" 18 "";
    BNB 56 "BNB" 18 "";
    POL 137 "POL" 18 "";
    S 146 "S" 18 "";
    MON 143 "MON" 18 "";
    BERACHAIN 80094 "BERA" 18 "";
}

const WSTETH: Rate = Rate::At(1, "0x7f39C581F595B53c5cb19bD0b3f8dA6c935E2Ca0", "stEthPerToken()");
const RETH: Rate = Rate::At(1, "0xae78736Cd615f374D3085123A210448E74Fc6393", "getExchangeRate()");
const WEETH: Rate = Rate::At(1, "0xCd5fE23C85820F7B72D0926FC9b05b43E359b7ee", "getRate()");
const CBETH: Rate = Rate::At(1, "0xBe9895146f7AF43049ca1c1AE358B0541Ea49704", "exchangeRate()");
const EZETH: Rate = Rate::At(1, "0x387dBc0fB00b26fb085aa658527D5BE98302c84C", "getRate()");
const METH_RATE: Rate = Rate::At(1, "0xe3cBd06D7dadB3F4e6557bAb7EdD924CD1489E8f", "mETHToETH(uint256)");
const SUSDE: Rate = Rate::At(1, "0x9D39A5DE30e57443BfF2A8307A4256c8797A3497", ASSETS);
const SUSDS: Rate = Rate::At(1, "0xa3931d71877C0E7a3148CB7Eb4463524FEc27fbD", ASSETS);
const SFRXETH: Rate = Rate::At(1, "0xac3E018457B222d93114458476f3E3416Abbe38F", ASSETS);
const SYRUP_USDC: Rate = Rate::At(1, "0x80ac24aA929eaF5013f6436cdA2a7ba190f5Cc0b", ASSETS);
const SYRUP_USDT: Rate = Rate::At(1, "0x356B8d89c1e1239Cbbb9dE4815c39A1474d5BA7D", ASSETS);

const STHYPE_TOKEN: &str = "0xfFaa4a3D97fE9107Cef8a3F48c069F577Ff76cC1";
/// The same balance as stHYPE in another unit: hidden, never counted.
const WSTHYPE_TOKEN: &str = "0x94e8396e0869c9F2200760aF0621aFd240E1CF38";
/// Ethena's address on every chain it bridges to.
const SUSDE_OFT: &str = "0x211Cc4DD073734dA055fbF44a2b4667d5E5fE5d2";

macro_rules! entries { ($($protocol:ident $chain:literal $symbol:literal $decimals:literal $address:tt $asset:ident $rate:expr;)+) => {
    static ENTRIES: &[Entry] = &[$(Entry {
        protocol: &$protocol, chain: $chain, symbol: $symbol, address: $address, decimals: $decimals,
        asset: &$asset, rate: $rate,
    }),+];
}}
// Left out on purpose, so the wallet prices them on the market: bridged rsETH/wrsETH (trades about 11% under its
// rate) and wstUSR (its USR is broken).
entries! {
    LIDO 1 "stETH" 18 "0xae7ab96520DE3A18E5e111B5EaAb095312D7fE84" STETH Rate::Same;
    LIDO 1 "wstETH" 18 "0x7f39C581F595B53c5cb19bD0b3f8dA6c935E2Ca0" STETH WSTETH;
    LIDO 8453 "wstETH" 18 "0xc1CBa3fCea344f92D9239c08C0568f6F2F0ee452" STETH WSTETH;
    LIDO 42161 "wstETH" 18 "0x5979D7b546E38E414F7E9822514be443A4800529" STETH WSTETH;
    LIDO 10 "wstETH" 18 "0x1F32b1c2345538c0c6f582fCB022739c4A194Ebb" STETH WSTETH;
    LIDO 56 "wstETH" 18 "0x26c5e01524d2E6280A48F2c50fF6De7e52E9611C" STETH WSTETH;
    LIDO 137 "wstETH" 18 "0x03b54A6e9a984069379fae1a4fC4dBAE93B3bCCD" STETH WSTETH;
    LIDO 100 "wstETH" 18 "0x6C76971f98945AE98dD7d4DFcA8711ebea946eA6" STETH WSTETH;
    LIDO 59144 "wstETH" 18 "0xB5beDd42000b71FddE22D3eE8a79Bd49A568fC8F" STETH WSTETH;
    LIDO 534352 "wstETH" 18 "0xf610A9dfB7C89644979b4A0f27063E9e7d7Cda32" STETH WSTETH;
    LIDO 130 "wstETH" 18 "0xc02fE7317D4eb8753a02c35fe019786854A92001" STETH WSTETH;
    LIDO 143 "wstETH" 18 "0x10Aeaf63194db8d453d4D85a06E5eFE1dd0b5417" STETH WSTETH;
    ROCKET 1 "rETH" 18 "0xae78736Cd615f374D3085123A210448E74Fc6393" ETH RETH;
    ROCKET 8453 "rETH" 18 "0xB6fe221Fe9EeF5aBa221c348bA20A1Bf5e73624c" ETH RETH;
    ROCKET 42161 "rETH" 18 "0xEC70Dcb4A1EFa46b8F2D97C310C9c4790ba5ffA8" ETH RETH;
    ROCKET 10 "rETH" 18 "0x9Bcef72be871e61ED4fBbc7630889beE758eb81D" ETH RETH;
    ETHERFI 1 "eETH" 18 "0x35fA164735182de50811E8e2E824cFb9B6118ac2" ETH Rate::Same;
    ETHERFI 1 "weETH" 18 "0xCd5fE23C85820F7B72D0926FC9b05b43E359b7ee" ETH WEETH;
    ETHERFI 8453 "weETH" 18 "0x04C0599Ae5A44757c0af6F9eC3b93da8976c150A" ETH WEETH;
    ETHERFI 42161 "weETH" 18 "0x35751007a407ca6FEFfE80b3cB397736D2cf4dbe" ETH WEETH;
    ETHERFI 10 "weETH" 18 "0x5A7fACB970D094B6C7FF1df0eA68D99E6e73CBFF" ETH WEETH;
    ETHERFI 59144 "weETH" 18 "0x1Bf74C010E6320bab11e2e5A532b5AC15e0b8aA6" ETH WEETH;
    ETHERFI 534352 "weETH" 18 "0x01f0a31698C4d065659b9bdC21B3610292a1c506" ETH WEETH;
    ETHERFI 130 "weETH" 18 "0x7DCC39B4d1C53CB31e1aBc0e358b43987FEF80f7" ETH WEETH;
    ETHERFI 9745 "weETH" 18 "0xA3D68b74bF0528fdD07263c60d6488749044914b" ETH WEETH;
    COINBASE 1 "cbETH" 18 "0xBe9895146f7AF43049ca1c1AE358B0541Ea49704" ETH CBETH;
    COINBASE 8453 "cbETH" 18 "0x2Ae3F1Ec7F1F5012CFEab0185bfc7aa3cf0DEc22" ETH CBETH;
    COINBASE 42161 "cbETH" 18 "0x1DEBd73E752bEaF79865Fd6446b0c970EaE7732f" ETH CBETH;
    BINANCE 1 "wBETH" 18 "0xa2E3356610840701BDf5611a53974510Ae27E2e1" ETH Rate::At(1, "0xa2E3356610840701BDf5611a53974510Ae27E2e1", "exchangeRate()");
    BINANCE 56 "wBETH" 18 "0xa2E3356610840701BDf5611a53974510Ae27E2e1" ETH Rate::At(56, "0xa2E3356610840701BDf5611a53974510Ae27E2e1", "exchangeRate()");
    STAKEWISE 1 "osETH" 18 "0xf1C9acDc66974dFB6dEcB12aA385b9cD01190E38" ETH Rate::At(1, "0x2A261e60FB14586B474C208b1B7AC6D0f5000306", ASSETS);
    RENZO 1 "ezETH" 18 "0xbf5495Efe5DB9ce00f80364C8B423567e58d2110" ETH EZETH;
    RENZO 8453 "ezETH" 18 "0x2416092f143378750bb29b79eD961ab195CcEea5" ETH EZETH;
    RENZO 42161 "ezETH" 18 "0x2416092f143378750bb29b79eD961ab195CcEea5" ETH EZETH;
    RENZO 59144 "ezETH" 18 "0x2416092f143378750bb29b79eD961ab195CcEea5" ETH EZETH;
    KELP 1 "rsETH" 18 "0xA1290d69c65A6Fe4DF752f95823fae25cB99e5A7" ETH Rate::At(1, "0x349A73444b1a310BAe67ef67973022020d70020d", "rsETHPrice()");
    METH 1 "mETH" 18 "0xd5F7838F5C461fefF7FE49ea5ebaF7728bB0ADfa" ETH METH_RATE;
    METH 5000 "mETH" 18 "0xcDA86A272531e8640cD7F1a92c01839911B90bb0" ETH METH_RATE;
    STADER 1 "ETHx" 18 "0xA35b1B31Ce002FBF2058D22F30f95D405200A15b" ETH Rate::At(1, "0xcf5EA1b38380f6aF39068375516Daf40Ed70D299", "getExchangeRate()");
    STADER 56 "BNBx" 18 "0x1bdd3Cf7F79cfB8EdbB955f20ad99211551BA275" BNB Rate::At(56, "0x3b961e83400D51e6E1AF5c450d3C7d7b80588d28", "convertBnbXToBnb(uint256)");
    STADER 137 "MaticX" 18 "0xfa68FB4628DFF1028CFEc22b4162FCcd0d45efb6" POL Rate::At(137, "0xfd225C9e6601C9d38d8F98d8731BF59eFcF8C0E3", "convertMaticXToMatic(uint256)");
    LIQUID 1 "LsETH" 18 "0x8c1BEd5b9a0928467c9B1341Da1D7BD5e10b6549" ETH Rate::At(1, "0x8c1BEd5b9a0928467c9B1341Da1D7BD5e10b6549", "underlyingBalanceFromShares(uint256)");
    SWELL 1 "swETH" 18 "0xf951E335afb289353dc249e82926178EaC7DEd78" ETH Rate::At(1, "0xf951E335afb289353dc249e82926178EaC7DEd78", "getRate()");
    SWELL 1 "rswETH" 18 "0xFAe103DC9cf190eD75350761e95403b7b8aFa6c0" ETH Rate::At(1, "0xFAe103DC9cf190eD75350761e95403b7b8aFa6c0", "getRate()");
    ORIGIN 1 "OETH" 18 "0x856c4Efb76C1D1AE02e20CEB03A2A6a08b0b8dC3" ETH Rate::Same;
    ORIGIN 1 "wOETH" 18 "0xDcEe70654261AF21C44c093C300eD3Bb97b78192" ETH Rate::Vault;
    ORIGIN 8453 "superOETHb" 18 "0xDBFeFD2e8460a6Ee4955A68582F85708BAEA60A3" ETH Rate::Same;
    ORIGIN 8453 "wsuperOETHb" 18 "0x7FcD174E80f264448ebeE8c88a7C4476AAF58Ea6" ETH Rate::Vault;
    PUFFER 1 "pufETH" 18 "0xD9A442856C234a39a81a089C06451EBAa4306a72" ETH Rate::Vault;
    FRAX 1 "sfrxETH" 18 "0xac3E018457B222d93114458476f3E3416Abbe38F" FRXETH SFRXETH;
    FRAX 42161 "sfrxETH" 18 "0x95aB45875cFFdba1E5f451B950bC2E42c0053f39" FRXETH SFRXETH;
    FRAX 1 "sfrxUSD" 18 "0xcf62F905562626CfcDD2261162a51fd02Fc9c5b6" FRXUSD Rate::Vault;
    AUTO 1 "autoETH" 18 "0x0A2b94F6871c1D7A32Fe58E1ab5e6deA2f114E56" ETH Rate::Vault;
    YO 1 "yoETH" 18 "0x3a43aec53490cb9fa922847385d82fe25d0e9de7" ETH Rate::Vault;
    YO 8453 "yoETH" 18 "0x3a43aec53490cb9fa922847385d82fe25d0e9de7" ETH Rate::Vault;
    YO 1 "yoUSD" 6 "0x0000000f2eB9f69274678c76222B35eEc7588a65" USDC Rate::Vault;
    YO 8453 "yoUSD" 6 "0x0000000f2eB9f69274678c76222B35eEc7588a65" BASE_USDC Rate::Vault;
    YO 8453 "yoBTC" 8 "0xbCbc8cb4D1e8ED048a6276a5E94A3e952660BcbC" BASE_BTC Rate::Vault;
    ETHENA 1 "sUSDe" 18 "0x9D39A5DE30e57443BfF2A8307A4256c8797A3497" USDE SUSDE;
    ETHENA 42161 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 8453 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 10 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 56 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 43114 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 999 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 5000 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 80094 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 9745 "sUSDe" 18 SUSDE_OFT USDE SUSDE;
    ETHENA 1 "sENA" 18 "0x8bE3460A480c80728a8C4D7a5D5303c85ba7B3b9" ENA Rate::Vault;
    SKY 1 "sUSDS" 18 "0xa3931d71877C0E7a3148CB7Eb4463524FEc27fbD" USDS SUSDS;
    SKY 8453 "sUSDS" 18 "0x5875eEE11Cf8398102FdAd704C9E96607675467a" USDS SUSDS;
    SKY 42161 "sUSDS" 18 "0xdDb46999F8891663a8F2828d25298f70416d7610" USDS SUSDS;
    SKY 10 "sUSDS" 18 "0xb5B2dc7fd34C249F4be7fB1fCea07950784229e0" USDS SUSDS;
    SKY 130 "sUSDS" 18 "0xA06b10Db9F390990364A3984C04FaDf1c13691b5" USDS SUSDS;
    SKY 1 "stUSDS" 18 "0x99CD4Ec3f88A45940936F469E4bB72A2A701EEB9" USDS Rate::Vault;
    SKY 1 "sDAI" 18 "0x83F20F44975D03b1b09e64809B757c47f942BEeA" DAI Rate::Vault;
    SKY 100 "sDAI" 18 "0xaf204776c7245bF4147c2612BF6e5972Ee483701" XDAI Rate::Vault;
    SPARK 42161 "sUSDC" 18 "0x940098b108fB7D0a7E374f6eDED7760787464609" ARB_USDC Rate::Vault;
    SPARK 8453 "sUSDC" 18 "0x3128a0F7f0ea68E7B7c9B00AFa7E41045828e858" BASE_USDC Rate::Vault;
    SPARK 10 "sUSDC" 18 "0xCF9326e24EBfFBEF22ce1050007A43A3c0B6DB55" OP_USDC Rate::Vault;
    SPARK 130 "sUSDC" 18 "0x14d9143BEcC348920b68D123687045db49a016C6" UNI_USDC Rate::Vault;
    SPARK 1 "spUSDC" 6 "0x28B3a8fb53B741A8Fd78c0fb9A6B2393d896a43d" USDC Rate::Vault;
    SPARK 43114 "spUSDC" 6 "0x28B3a8fb53B741A8Fd78c0fb9A6B2393d896a43d" AVAX_USDC Rate::Vault;
    SPARK 1 "spUSDT" 6 "0xe2e7a17dFf93280dec073C995595155283e3C372" USDT Rate::Vault;
    SPARK 1 "spETH" 18 "0xfE6eb3b609a7C8352A241f7F3A21CEA4e9209B8f" ETH Rate::Vault;
    CURVE 1 "scrvUSD" 18 "0x0655977FEb2f289A4aB78af67BAB0d17aAb84367" CRVUSD Rate::Vault;
    MAPLE 1 "syrupUSDC" 6 "0x80ac24aA929eaF5013f6436cdA2a7ba190f5Cc0b" USDC SYRUP_USDC;
    MAPLE 8453 "syrupUSDC" 6 "0x660975730059246A68521a3e2FBD4740173100f5" USDC SYRUP_USDC;
    MAPLE 42161 "syrupUSDC" 6 "0x41CA7586cC1311807B4605fBB748a3B8862b42b5" USDC SYRUP_USDC;
    MAPLE 1 "syrupUSDT" 6 "0x356B8d89c1e1239Cbbb9dE4815c39A1474d5BA7D" USDT SYRUP_USDT;
    MAPLE 9745 "syrupUSDT" 6 "0xC4374775489CB9C56003BF2C9b12495fC64F0771" USDT SYRUP_USDT;
    FALCON 1 "sUSDf" 18 "0xc8CF6D7991f15525488b2A83Df53468D682Ba4B0" USDF Rate::Vault;
    AAVE 1 "sGHO" 18 "0xE1753F2e00940cC31213dd92013cF019DFE4ca1d" GHO Rate::Vault;
    AAVE 1 "stkGHO" 18 "0x1a88Df1cFe15Af22B3c4c783D4e6F7F9e0C1885d" GHO Rate::Same;
    YEARN 1 "yvUSDC-1" 6 "0xBe53A109B494E5c9f97b9Cd39Fe969BE68BF6204" USDC Rate::Vault;
    YEARN 1 "yvUSDT-1" 6 "0x310B7Ea7475A0B449Cfd73bE81522F1B88eFAFaa" USDT Rate::Vault;
    YEARN 1 "yvUSDS-1" 18 "0x182863131F9a4630fF9E27830d945B1413e347E8" USDS Rate::Vault;
    YEARN 1 "yvDAI-1" 18 "0x028eC7330ff87667b6dfb0D94b954c820195336c" DAI Rate::Vault;
    YEARN 1 "yvWETH-1" 18 "0xc56413869c6CDf96496f2b1eF801fEDBdFA7dDB0" ETH Rate::Vault;
    INVERSE 1 "sDOLA" 18 "0xb45ad160634c528Cc3D2926d9807104FA3157305" DOLA Rate::Vault;
    FX 1 "fxSAVE" 18 "0x7743e50F534a7f9F1791DdE7dCD89F7783Eefc39" FXSP Rate::Vault;
    CAP 1 "stcUSD" 18 "0x88887bE419578051FF9F4eb6C858A951921D8888" CUSD Rate::Vault;
    INFINIFI 1 "siUSD" 18 "0xDBDC1Ef57537E34680B898E1FEBD3D68c7389bCB" IUSD Rate::Vault;
    RESERVOIR 1 "wsrUSD" 18 "0xd3fD63209FA2D55B07A0f6db36C2f43900be3094" RUSD Rate::Vault;
    NOON 1 "sUSN" 18 "0xE24a3DC889621612422A64E6388927901608B91D" USN Rate::Vault;
    NEUTRL 1 "sNUSD" 18 "0x08EFCC2F3e61185D0EA7F8830B3FEc9Bfa2EE313" NUSD Rate::Vault;
    PENDLE 1 "sPENDLE" 18 "0x999999999991E178D52Cd95AFd4b00d066664144" PENDLE_TOKEN Rate::Same;
    USDAI 42161 "sUSDai" 18 "0x0B2b2B2076d95dda7817e785989fE353fe955ef9" ARB_USDAI Rate::Vault;
    AVANTIS 8453 "avUSDC" 6 "0x944766f715b51967E56aFdE5f0Aa76cEaCc9E7f9" BASE_USDC Rate::Vault;
    AVANT 43114 "savUSD" 18 "0x06d47F3fb376649c3A9Dafe069B3D6E35572219E" AVAX_AVUSD Rate::Vault;
    BENQI 43114 "sAVAX" 18 "0x2b2C81e08f1Af8835a78Bb2A90AE924ACE0eA4bE" AVAX Rate::At(43114, "0x2b2C81e08f1Af8835a78Bb2A90AE924ACE0eA4bE", "getPooledAvaxByShares(uint256)");
    HYPHA 43114 "stAVAX" 18 "0xA25EaF2906FA1a3a13EdAc9B9657108Af7B703e3" AVAX Rate::Vault;
    LISTA 56 "slisBNB" 18 "0xB0b84D294e0C75A6abe60171b70edEb2EFd14A1B" BNB Rate::At(56, "0x1adB950d8bB3dA4bE104211D5AB038628e477fE6", "convertSnBnbToBnb(uint256)");
    BEETS 146 "stS" 18 "0xE5DA20F15420aD15DE0fa650600aFc998bbE3955" S Rate::At(146, "0xE5DA20F15420aD15DE0fa650600aFc998bbE3955", ASSETS);
    BERA 80094 "sWBERA" 18 "0x118D2cEeE9785eaf70C15Cd74CD84c9f8c3EeC9a" BERACHAIN Rate::Vault;
    INFRARED 80094 "iBERA" 18 "0x9b6761bf2397Bb5a6624a856cC84A3A14Dcd3fe5" BERACHAIN Rate::Vault;
    FASTLANE 143 "shMON" 18 "0x1B68626dCa36c7fE922fD2d55E4f631d962dE19c" MON Rate::Vault;
    KINTSU 143 "sMON" 18 "0xA3227C5969757783154C60bF0bC1944180ed81B9" MON Rate::At(143, "0xA3227C5969757783154C60bF0bC1944180ed81B9", "convertToAssets(uint96)");
    MAGMA 143 "gMON" 18 "0x8498312A6B3CbD158bf0c93AbdCF29E6e4F55081" MON Rate::Vault;
    APRIORI 143 "aprMON" 18 "0x0c65A0BC65a5D819235B71F554D210D3F80E0852" MON Rate::Vault;
    KINETIQ 999 "kHYPE" 18 "0xfD739d4e423301CE9385c1fb8850539D657C296D" HYPE Rate::At(999, "0x9209648Ec9D448EF57116B73A2f081835643dc7A", "kHYPEToHYPE(uint256)");
    STHYPE 999 "stHYPE" 18 STHYPE_TOKEN HYPE Rate::Same;
    HYPERBEAT 999 "beHYPE" 18 "0xd8FC8F0b03eBA61F64D08B0bef69d80916E5DdA9" HYPE Rate::At(999, "0xCeaD893b162D38e714D82d06a7fe0b0dc3c38E0b", "BeHYPEToHYPE(uint256)");
    HYPERBEAT 999 "hbHYPE" 18 "0x96C6cBB6251Ee1c257b2162ca0f39AA5Fa44B1FB" HYPE Rate::Vault;
}

/// Whether this source reports the token. Aggregators must not report it again.
pub fn covers(t: TokenRef) -> bool {
    t == TokenRef::new(999, addr(WSTHYPE_TOKEN)) || ENTRIES.iter().any(|e| e.token() == t)
}

pub struct Staking;
impl Source for Staking {
    fn id(&self) -> &str {
        "staking"
    }
    fn label(&self) -> &str {
        "스테이킹·이자 토큰"
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let chains: Vec<u64> =
            CHAINS.iter().map(|c| c.id).filter(|c| ENTRIES.iter().any(|e| e.chain == *c)).collect();
        by_chain(ctx, prev, "staking", &chains, |r| read(r, account))
    }
}

fn read(r: &Reader, account: Address) -> Result<Part> {
    let entries: Vec<&Entry> = ENTRIES.iter().filter(|e| e.chain == r.chain).collect();
    // Balances and the chain's own rates in one call.
    let mut calls: Vec<Sub> = entries.iter().map(|e| sub_user(e.address, "balanceOf(address)", account)).collect();
    let rate_calls: Vec<_> = entries.iter().map(|e| e.rate_call()).collect();
    let local = |c: &Option<(u64, Sub)>| c.as_ref().filter(|c| c.0 == r.chain).map(|c| c.1.clone());
    calls.extend(rate_calls.iter().filter_map(local));
    let answers = r.read(&calls)?;
    let (balances, local_rates) = answers.split_at(entries.len());
    let mut local_rates = local_rates.iter();

    let mut part = Part::default();
    if r.chain == 999 {
        // Also when stHYPE could not be read: the wallet lists both tokens then.
        part.claimed.push(TokenRef::new(999, addr(WSTHYPE_TOKEN)));
    }
    let mut remote = Vec::new();
    for ((e, balance), rate_call) in entries.into_iter().zip(balances).zip(rate_calls) {
        let local_rate = local(&rate_call).and_then(|_| local_rates.next());
        let shares = match need(balance).and_then(|d| d.uint(0)) {
            Ok(b) if b.is_zero() => continue,
            Ok(b) => b,
            Err(err) => {
                part.unread(e.id(), e.symbol, &err);
                continue;
            }
        };
        match (rate_call, local_rate) {
            (None, _) => add(&mut part, e, shares, Ok(1.0)),
            (_, Some(a)) => add(&mut part, e, shares, need(a).and_then(|d| e.rate(d))),
            (Some((chain, call)), None) => remote.push((e, shares, chain, call)),
        }
    }
    // Rates of bridged tokens. Every one lives on Ethereum, which is asked even when it is switched off as a chain.
    for (e, shares, chain, call) in remote {
        let rate = r.ctx.rpc.eth_call(chain, call.to, &call.data, "latest").and_then(|a| e.rate(Data(&a)));
        add(&mut part, e, shares, rate);
    }
    Ok(part)
}

fn add(part: &mut Part, e: &Entry, shares: U256, rate: Result<f64>) {
    match rate {
        Ok(rate) => {
            part.positions.push(e.position(shares, rate));
            part.claimed.push(e.token());
        }
        Err(err) => part.unread(e.id(), e.symbol, &err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{VITALIK, all_chains, ctx, find, first, near, show};
    use std::collections::HashSet;

    fn entry(chain: u64, symbol: &str) -> &'static Entry {
        ENTRIES.iter().find(|e| e.chain == chain && e.symbol == symbol).unwrap()
    }
    fn answer(v: &str) -> Vec<u8> {
        Call(vec![]).uint(v.parse::<U256>().unwrap()).0
    }

    #[test]
    fn table_is_well_formed() {
        assert_eq!(PROBE, "1000000000000000000000000000".parse::<U256>().unwrap());
        let mut seen = HashSet::new();
        for e in ENTRIES {
            assert!(seen.insert(e.token()), "{} twice", e.symbol);
            assert!(CHAINS.iter().any(|c| c.id == e.chain));
            e.asset.token();
            e.rate_call();
        }
        assert!(covers(TokenRef::new(999, addr(WSTHYPE_TOKEN))) && !covers(TokenRef::native(1)));
    }

    /// Holders and amounts recorded at Ethereum block 26723284 and HyperEVM block 55039086. The rates were read up to
    /// two hours later, or have six digits (weETH), hence the tolerance.
    #[test]
    fn recorded_amounts() {
        for (chain, symbol, shares, rate, expected) in [
            (1, "sUSDe", "2752511623217452928419", "1265736337489928545517943498", 3483.936660984639),
            (1, "weETH", "2660560663072315071983", "1111559000000000000", 2957.370370513593),
            (999, "kHYPE", "409740655316217096614919", "1030514955617724433000000000", 422243.844661082),
        ] {
            let e = entry(chain, symbol);
            let p = e.position(shares.parse().unwrap(), e.rate(Data(&answer(rate))).unwrap());
            near(first(&p, Role::Asset).amount, expected, 1e-5);
        }
    }

    #[test]
    fn vault_and_asset_decimals_may_differ() {
        // Base sUSDC has 18 decimals over 6-decimal USDC: 1e27 shares are 1121256.5 * 1e9.
        let e = entry(8453, "sUSDC");
        near(e.rate(Data(&answer("1121256500000000"))).unwrap(), 1.1212565, 1e-12);
        assert!(e.rate(Data(&answer("0"))).is_err());
    }

    #[test]
    fn ether_takes_the_chain_of_the_position() {
        let token = |chain, symbol| first(&entry(chain, symbol).position(U256::from(1), 1.0), Role::Asset).token.unwrap();
        assert_eq!(token(8453, "weETH"), TokenRef::native(8453));
        assert_eq!(token(9745, "weETH"), TokenRef::native(1));
        assert_eq!(token(42161, "wstETH"), STETH.token());
    }

    /// Every address answers with the symbol and decimals of the table, and every rate is sane.
    #[test]
    #[ignore = "live"]
    fn live_table() {
        let ctx = all_chains();
        for c in CHAINS {
            let entries: Vec<_> = ENTRIES.iter().filter(|e| e.chain == c.id).collect();
            if entries.is_empty() {
                continue;
            }
            let r = Reader::latest(&ctx, c.id).unwrap();
            let sub = |a: &str, f| Sub::new(addr(a), Call::new(f));
            let mut calls = Vec::new();
            for e in &entries {
                calls.extend([sub(e.address, "symbol()"), sub(e.address, "decimals()")]);
            }
            let meta = r.read(&calls).unwrap();
            for (e, m) in entries.iter().zip(meta.chunks(2)) {
                let symbol = need(&m[0]).unwrap().string(0).unwrap();
                assert!(symbol.eq_ignore_ascii_case(e.symbol), "{symbol} {}", e.symbol);
                assert_eq!(need(&m[1]).unwrap().u64(0).unwrap(), e.decimals as u64);
                if matches!(e.rate, Rate::Vault) {
                    let a = need(&r.read(&[sub(e.address, "asset()")]).unwrap()[0]).unwrap().address(0).unwrap();
                    println!("{} {symbol} asset {a} = {}", c.name, e.asset.symbol);
                    // Wrapped coins are reported as the coin, Origin's rebasing tokens as ether.
                    assert!(e.asset.address.is_empty() || a == addr(e.asset.address));
                }
                if let Some((chain, call)) = e.rate_call() {
                    let rate = e.rate(Data(&ctx.rpc.eth_call(chain, call.to, &call.data, "latest").unwrap())).unwrap();
                    println!("{} {symbol} {rate}", c.name);
                    assert!((1.0..1.8).contains(&rate));
                }
            }
        }
    }

    #[test]
    #[ignore = "live"]
    fn live_holders() {
        let ctx = all_chains();
        show(&Staking, &ctx, VITALIK);
        for holder in [
            "0x29b4002507220fad2e80a616ca83f28b97fc5738", "0xdb74dfdd3bb46be8ce6c33dc9d82777bcfc3ded5",
            "0xbc65ad17c5c0a2a4d159fa5a503f4992c7b545fe",
        ] {
            show(&Staking, &ctx, holder);
        }
    }

    #[test]
    #[ignore = "live"]
    fn live_sthype_is_counted_once() {
        let s = show(&Staking, &ctx(&[999]), "0x1a4623841028c1b0a6f75e77d024d6df3b51ce96");
        let p = find(&s, "staking:999:0xffaa4a3d97fe9107cef8a3f48c069f577ff76cc1");
        assert!(first(p, Role::Asset).amount > 0.0);
        assert!(s.claimed.contains(&TokenRef::new(999, addr(WSTHYPE_TOKEN))));
        assert!(!s.positions.iter().any(|p| p.title == "wstHYPE"));
    }
}
