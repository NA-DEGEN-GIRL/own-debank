pub struct Chain {
    pub id: u64,
    pub name: &'static str,
    pub native: &'static str,
    /// DefiLlama coins prefix.
    pub llama: &'static str,
    /// Keyless endpoints in order of preference.
    pub rpcs: &'static [&'static str],
}
macro_rules! chains { ($($id:literal $name:literal $native:literal $llama:literal [$($rpc:literal),+];)+) => {
    pub static CHAINS: &[Chain] = &[$(Chain { id: $id, name: $name, native: $native, llama: $llama, rpcs: &[$($rpc),+] }),+];
}}
chains! {
    1 "Ethereum" "ETH" "ethereum" ["https://ethereum-rpc.publicnode.com", "https://cloudflare-eth.com"];
    42161 "Arbitrum" "ETH" "arbitrum" ["https://arbitrum-one-rpc.publicnode.com", "https://arb1.arbitrum.io/rpc", "https://arbitrum.drpc.org"];
    8453 "Base" "ETH" "base" ["https://base-rpc.publicnode.com", "https://mainnet.base.org", "https://base.drpc.org"];
    10 "Optimism" "ETH" "optimism" ["https://optimism-rpc.publicnode.com", "https://optimism.drpc.org", "https://mainnet.optimism.io"];
    56 "BNB Chain" "BNB" "bsc" ["https://bsc-rpc.publicnode.com", "https://bsc-dataseed.bnbchain.org"];
    137 "Polygon" "POL" "polygon" ["https://polygon-bor-rpc.publicnode.com", "https://polygon.drpc.org"];
    43114 "Avalanche" "AVAX" "avax" ["https://avalanche-c-chain-rpc.publicnode.com", "https://api.avax.network/ext/bc/C/rpc", "https://avalanche.drpc.org"];
    999 "HyperEVM" "HYPE" "hyperliquid" ["https://rpc.hyperlend.finance", "https://hyperliquid.drpc.org", "https://rpc.hyperliquid.xyz/evm"];
    100 "Gnosis" "xDAI" "xdai" ["https://gnosis-rpc.publicnode.com", "https://rpc.gnosischain.com"];
    59144 "Linea" "ETH" "linea" ["https://linea-rpc.publicnode.com", "https://rpc.linea.build"];
    534352 "Scroll" "ETH" "scroll" ["https://scroll-rpc.publicnode.com", "https://rpc.scroll.io"];
    146 "Sonic" "S" "sonic" ["https://sonic-rpc.publicnode.com", "https://rpc.soniclabs.com"];
    130 "Unichain" "ETH" "unichain" ["https://unichain-rpc.publicnode.com", "https://mainnet.unichain.org"];
    5000 "Mantle" "MNT" "mantle" ["https://mantle-rpc.publicnode.com", "https://rpc.mantle.xyz"];
    80094 "Berachain" "BERA" "berachain" ["https://berachain-rpc.publicnode.com", "https://rpc.berachain.com"];
    4663 "Robinhood Chain" "ETH" "robinhood" ["https://robinhood-rpc.publicnode.com", "https://rpc.mainnet.chain.robinhood.com"];
    57073 "Ink" "ETH" "ink" ["https://ink-rpc.publicnode.com", "https://rpc-gel.inkonchain.com"];
    143 "Monad" "MON" "monad" ["https://rpc.monad.xyz"];
    9745 "Plasma" "XPL" "plasma" ["https://rpc.plasma.to"];
    4326 "MegaETH" "ETH" "megaeth" ["https://mainnet.megaeth.com/rpc"];
    747474 "Katana" "ETH" "katana" ["https://rpc.katana.network"];
}
pub fn chain(id: u64) -> Option<&'static Chain> {
    CHAINS.iter().find(|c| c.id == id)
}
pub fn chain_name(id: u64) -> &'static str {
    chain(id).map_or("?", |c| c.name)
}
