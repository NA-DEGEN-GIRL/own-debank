use std::collections::HashMap;

/// Chain, host segment and path suffix of QuickNode multichain endpoints.
const NETWORKS: &[(u64, &str, &str)] = &[
    (1, "", ""),
    (42161, "arbitrum-mainnet", ""),
    (8453, "base-mainnet", ""),
    (10, "optimism", ""),
    (56, "bsc", ""),
    (137, "matic", ""),
    (43114, "avalanche-mainnet", "/ext/bc/C/rpc"),
    (999, "hype-mainnet", "/evm"),
    (100, "xdai", ""),
    (59144, "linea-mainnet", ""),
    (534352, "scroll-mainnet", ""),
    (146, "sonic-mainnet", ""),
    (130, "unichain-mainnet", ""),
    (5000, "mantle-mainnet", ""),
    (80094, "bera-mainnet", ""),
    (4663, "robinhood-mainnet", ""),
    (57073, "ink-mainnet", ""),
    (143, "monad-mainnet", ""),
    (9745, "plasma-mainnet", ""),
    (4326, "megaeth-mainnet", ""),
    (747474, "katana-mainnet", ""),
];

/// Endpoints of every known chain from one pasted `https://{name}[.{network}].quiknode.pro/{token}` URL. Empty when it
/// is no such URL. The hosts are guesses until `RpcPool` has confirmed their chain ids.
pub fn quicknode_urls(url: &str) -> HashMap<u64, Vec<String>> {
    let Some((name, token)) = parse(url) else { return HashMap::new() };
    let urls = NETWORKS.iter().map(|(chain, network, suffix)| {
        let dot = if network.is_empty() { "" } else { "." };
        (*chain, vec![format!("https://{name}{dot}{network}.quiknode.pro/{token}{suffix}")])
    });
    urls.collect()
}

fn parse(url: &str) -> Option<(&str, &str)> {
    let rest = url.trim().strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let name = host.strip_suffix(".quiknode.pro")?.split('.').next()?;
    let token = path.split(['/', '?', '#']).next()?;
    let ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    (ok(name) && ok(token)).then_some((name, token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_all_chains_from_any_of_them() {
        let urls = quicknode_urls(" https://cool-name.quiknode.pro/abc123/ ");
        assert_eq!(urls.len(), NETWORKS.len());
        assert_eq!(urls[&1], ["https://cool-name.quiknode.pro/abc123"]);
        assert_eq!(urls[&137], ["https://cool-name.matic.quiknode.pro/abc123"]);
        assert_eq!(urls[&43114], ["https://cool-name.avalanche-mainnet.quiknode.pro/abc123/ext/bc/C/rpc"]);
        assert_eq!(quicknode_urls("https://cool-name.hype-mainnet.quiknode.pro/abc123/evm"), urls);
    }

    /// The public host of QuickNode's documentation has every network, so it proves the names.
    #[test]
    #[ignore = "live"]
    fn live_documentation_hosts() {
        use odb_core::{chains::CHAINS, http::Http};
        assert_eq!(NETWORKS.len(), CHAINS.len());
        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]});
        for (chain, urls) in quicknode_urls("https://docs-demo.quiknode.pro/x") {
            // The documentation host takes no token.
            let r = Http::new().post(&urls[0].replacen("/x", "", 1), &body, 1.0).unwrap();
            let v: serde_json::Value = serde_json::from_slice(&r).unwrap();
            assert_eq!(v["result"], format!("0x{chain:x}"));
        }
    }

    #[test]
    fn rejects_other_urls() {
        for u in ["", "https://quiknode.pro/x", "https://a.quiknode.pro", "https://a.quiknode.pro/", "http://a.quiknode.pro/x",
            "https://a.quiknode.pro.evil.com/x", "https://eth-mainnet.g.alchemy.com/v2/x", "https://u@a.quiknode.pro/x"] {
            assert!(quicknode_urls(u).is_empty(), "{u}");
        }
    }
}
