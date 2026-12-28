"""Builds crates/wallet/data/tokens.bin. Run by a developer: python scripts/tokenlist/build.py [download-cache-dir]

Lists are only candidates. A token is kept when decimals() and balanceOf() answer on-chain; decimals always come
from the chain. The format is read by crates/wallet/src/tokens.rs. Downloads take about 5 minutes because
CoinGecko allows about 5 requests per minute; a cache directory makes reruns quick.
"""
import collections, concurrent.futures as cf, gzip, json, pathlib, re, struct, sys, time, unicodedata, urllib.error, urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "crates/wallet/data/tokens.bin"
CACHE = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None

COINGECKO = {
    1: "ethereum", 42161: "arbitrum-one", 8453: "base", 10: "optimistic-ethereum", 56: "binance-smart-chain",
    137: "polygon-pos", 43114: "avalanche", 999: "hyperevm", 100: "xdai", 59144: "linea", 534352: "scroll",
    146: "sonic", 130: "unichain", 5000: "mantle", 80094: "berachain", 4663: "robinhood", 57073: "ink",
    143: "monad", 9745: "plasma", 4326: "megaeth", 747474: "katana",
}
EXTRA_LISTS = [
    "https://tokens.uniswap.org",
    "https://static.optimism.io/optimism.tokenlist.json",
    "https://tokens.pancakeswap.finance/pancakeswap-extended.json",
]
MARKET_PAGES = 8
MAJOR_RANK = 300  # exempt from the liquidity check at run time
HOT_PER_CHAIN = 1200  # with the held tokens this stays inside one scanner call
MAX_SYMBOL = 24  # bytes
HOT, MAJOR = 0x80, 0x40

# Always hot and major, whatever the market-cap ranking says.
PINNED = {
    1: """0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2 0xae7ab96520de3a18e5e111b5eaab095312d7fe84
          0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0 0xae78736cd615f374d3085123a210448e74fc6393
          0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48 0xdac17f958d2ee523a2206206994597c13d831ec7
          0x6b175474e89094c44da98b954eedeac495271d0f 0x2260fac5e5542a773aa44fbcfedf7c193bc2c599""",
    42161: """0x82af49447d8a07e3bd95bd0d56f35241523fbab1 0xaf88d065e77c8cc2239327c5edb3a432268e5831
              0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9 0x5979d7b546e38e414f7e9822514be443a4800529""",
    8453: """0x4200000000000000000000000000000000000006 0x833589fcd6edb6e08f4c7c32d4f71b54bda02913
             0xc1cba3fcea344f92d9239c08c0568f6f2f0ee452 0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf""",
    10: """0x4200000000000000000000000000000000000006 0x0b2c639c533813f4aa9d7837caf62653d097ff85
           0x94b008aa00579c1307b0ef2c499ad98a8ce58e58 0x1f32b1c2345538c0c6f582fcb022739c4a194ebb""",
    56: """0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c 0x55d398326f99059ff775485246999027b3197955
           0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d""",
    137: """0x0d500b1d8e8ef31e21c99d1db9a6444d3adf1270 0x3c499c542cef5e3811e1192ce70d8cc03d5c3359
            0xc2132d05d31c914a87c6611c10748aeb04b58e8f""",
    43114: """0xb31f66aa3c1e785363f0875a1b74e27b85fd66c7 0xb97ef9ef8734c71904d8002f8b6bc66dd9c48a6e
              0x9702230a8ea53601f5cd2dc00fdbc13d4df4a8c7""",
    999: "0x5555555555555555555555555555555555555555",
}
# Also always hot and major: bridged forms of the largest coins. Their ranking is not that of the original, but a
# pool on a small chain says nothing about their price.
BRIDGED = {
    # WBTC, DAI, USDC.e
    42161: """0x2f2a2543b76a4166549f7aab2e75bef0aefc5b0f 0xda10009cbd5d07dd0cecc66161fc93d7c9000da1
              0xff970a61a04b1ca14834a43f5de4533ebddb5cc8""",
    # DAI, USDT
    8453: """0x50c5725949a6f0c72e6c4a641f24049a917db0cb 0xfde4c96c8593536e31f229ea8f37b2ada2699bb2""",
    # WBTC, DAI, USDT0, USDC.e
    10: """0x68f180fcce6836688e9084f035309e29bf0a2095 0xda10009cbd5d07dd0cecc66161fc93d7c9000da1
           0x01bff41798a0bcf287b996046ca68b395dbc1071 0x7f5c764cbc14f9669b88837ca1490cca17c31607""",
    # BTCB, ETH, DAI, XRP, ADA, DOGE, SOL
    56: """0x7130d2a12b9bcbfae4f2634d864a1ee1ce3ead9c 0x2170ed0880ac9a755fd29b2688956bd959f933f8
           0x1af3f329e8be154074d8769d1ffa4ee058b1dbc3 0x1d2f0da169ceb9fc7b3144628db156f3f6c60dbe
           0x3ee2200efb3400fabb9aacf31297cbdd1d435d47 0xba2ae424d960c26247dd6c32edc70b295c744c43
           0x570a5d26f7765ecb712c0924e4de545b89fd43df""",
    # WETH, WBTC, DAI, USDC.e
    137: """0x7ceb23fd6bc0add59e62ac25578270cff1b9f619 0x1bfd67037b42cf73acf2047067bd4f2c47d9bfd6
            0x8f3cf7ad23cd3cadbd9735aff958023239c6a063 0x2791bca1f2de4661ed88a30c99a7a9449aa84174""",
    # WETH.e, DAI.e, WBTC.e, BTC.b
    43114: """0x49d5c2bdffac6ce2bfdb6640f4f80f226bc10bab 0xd586e7f844cea2f87f50152665bcbc2c279d8d70
              0x50b7545627a5162f82a992c33b87adc75187b218 0x152b9d0fdc40c096757f570a51e494bd4b943e50""",
    # USDT0
    999: """0xb8ce59fc3717ada4c02eadf9682a9e934f625ebb""",
    # USDC, USDC.e, USDT, WETH, WBTC, WXDAI
    100: """0xddafbb505ad214d7b80b1f830fccc89b60fb7a83 0x2a22f9c3b484c3629090feed35f17ff8f88f76f0
            0x4ecaba5870353805a9f068101a40e0f32ed605c6 0x6a023ccd1ff6f2045c3309768ead9e68f978f6e1
            0x8e5bbbb09ed1ebde8674cda39a0c169401db4252 0xe91d153e0b41518a2ce8dd3d7944fa863463a97d""",
    # USDC, USDT, WETH, WBTC
    59144: """0x176211869ca2b568f2a7d4ee941e073a821ee1ff 0xa219439258ca9da29e9cc4ce5596924745e12b93
              0xe5d7c2a44ffddf6b295a15c148167daaaf5cf34f 0x3aab2285ddcddad8edf438c1bab47e1a9d05a9b4""",
    # USDC, USDT, WETH, WBTC
    534352: """0x06efdbff2a14a7c8e15944d1f4a48f9f95f663a4 0xf55bec9cafdbe8730f096aa55dad6d22d44099df
               0x5300000000000000000000000000000000000004 0x3c1bca5a656e69edcd0d4e36bebb3fcdaca60cf1""",
    # USDC, WETH, USDT, WS
    146: """0x29219dd400f2bf60e5a23d13be72b486d4038894 0x50c42deacd8fc9773493ed674b675be577f2634b
            0x6047828dc181963ba44974801ff68e538da5eaf9 0x039e2fb66102314ce7b64ce5ce3e5183bc94ad38""",
    # WETH, USDC, USDT0
    130: """0x4200000000000000000000000000000000000006 0x078d782b760474a361dda0af3839290b0ef57ad6
            0x9151434b16b9763660705744891fa906f660ecc5""",
    # USDC, USDT, WETH, USDT0
    5000: """0x09bc4e0d864854c6afb6eb9a9cdf58ac190d0df9 0x201eba5cc46d216ce6dc03f6a759e8e766e956ae
             0xdeaddeaddeaddeaddeaddeaddeaddeaddead1111 0x779ded0c9e1022225f8e0630b35a9b54be713736""",
    # USDT0, WETH
    80094: """0x779ded0c9e1022225f8e0630b35a9b54be713736 0x2f6f07cdcf3588944bf4c42ac74ff24bf56e7590""",
    # USDT0, WETH
    57073: """0x0200c29006150606b650577bbe7b6248f58470c1 0x4200000000000000000000000000000000000006""",
    # USDT0, WETH
    143: """0xe7cd86e13ac4309349f30b3435a9d337750fc82d 0xee8c0e9f1bffb4eb878d8f15f368a02a35481242""",
    # USDT0, WETH
    9745: """0xb8ce59fc3717ada4c02eadf9682a9e934f625ebb 0x9895d81bb462a195b4922ed7de0e3acd007c32cb""",
    # WETH, USDT0
    4326: """0x4200000000000000000000000000000000000006 0xb8ce59fc3717ada4c02eadf9682a9e934f625ebb""",
}
PINNED = {c: set((PINNED.get(c, "") + " " + BRIDGED.get(c, "")).split()) for c in PINNED | BRIDGED}

DROP = {
    # ERC-20 view of the native coin: it would be counted twice.
    (137, "0x0000000000000000000000000000000000001010"),
    (5000, "0xdeaddeaddeaddeaddeaddeaddeaddeaddead0000"),
    # Old Monerium EURe contracts showing the same balance as their successors.
    (1, "0x3231cb76718cdef2155fc47b5286d82e6eda273f"),
    (137, "0x18ec0a6e18e5bc3784fdd3a3634b31245ab704f6"),
    (100, "0xcb444e90d8198415266c6a2724b7900fb12fc56e"),
}
# Wallets with many tokens, used to test balanceOf() and to find mirrors by equal balances.
PROBES = [
    "0xd8da6bf26964af9d7eed9e03e53415d37aa96045",
    "0x28c6c06298d514db089934071355e5743bf21d60",
    "0x0d0707963952f2fba59dd06f2b425ace40b492fe",
]
MULTICALL3 = "0xca11bde05977b3631167028862be2a173976ca11"
DECIMALS, SUPPLY, BALANCE_OF = "313ce567", "18160ddd", "70a08231"
ADDRESS = re.compile(r"0x[0-9a-f]{40}")


def http(url, body=None, tries=5):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Content-Type": "application/json", "User-Agent": "own-debank/0.1", "Accept-Encoding": "gzip"}
    for i in range(tries):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, data, headers), timeout=60) as r:
                raw = r.read()
                return json.loads(gzip.decompress(raw) if r.headers.get("Content-Encoding") == "gzip" else raw)
        except (OSError, ValueError) as e:
            if i == tries - 1:
                raise
            time.sleep(65 if getattr(e, "code", 0) == 429 else 2 + 2 * i)


def download(url, pause=2):
    name = re.sub(r"\W+", "_", url)[-150:] + ".json"
    if CACHE and (CACHE / name).exists():
        return json.loads((CACHE / name).read_text("utf-8"))
    print("download", url, flush=True)
    v = http(url)
    time.sleep(pause)
    if CACHE:
        CACHE.mkdir(parents=True, exist_ok=True)
        (CACHE / name).write_text(json.dumps(v), "utf-8")
    return v


def clean_symbol(s):
    s = "".join(c for c in str(s) if unicodedata.category(c)[0] != "C" and unicodedata.category(c) not in ("Zl", "Zp"))
    s = " ".join(s.split())
    while len(s.encode()) > MAX_SYMBOL:
        s = s[:-1]
    return s


def candidates():
    """{chain: {address: symbol}}; the first list wins."""
    out = {c: {} for c in COINGECKO}
    lists = [(c, f"https://tokens.coingecko.com/{slug}/all.json") for c, slug in COINGECKO.items()]
    for chain, url in lists + [(None, u) for u in EXTRA_LISTS]:
        for t in download(url)["tokens"]:
            c, a, s = chain or t["chainId"], str(t["address"]).lower(), clean_symbol(t["symbol"])
            if c in out and ADDRESS.fullmatch(a) and int(a, 16) and s and (c, a) not in DROP:
                out[c].setdefault(a, s)
    return out


def ranks():
    """{(chain, address): market-cap rank}"""
    api = "https://api.coingecko.com/api/v3/coins"
    order = {}
    for p in range(1, MARKET_PAGES + 1):
        for m in download(f"{api}/markets?vs_currency=usd&order=market_cap_desc&per_page=250&page={p}", 14):
            order.setdefault(m["id"], len(order))
    slugs = {v: k for k, v in COINGECKO.items()}
    return {
        (slugs[p], a.lower()): order[coin["id"]]
        for coin in download(f"{api}/list?include_platform=true", 14) if coin["id"] in order
        for p, a in coin["platforms"].items() if p in slugs and a
    }


def endpoints():
    src = (ROOT / "crates/core/src/chains.rs").read_text("utf-8")
    rows = re.findall(r'^\s+(\d+) "[^"]+" "\w+" "\w+" \[(.*)\];', src, re.M)
    return {int(c): re.findall(r'"(https[^"]+)"', urls) for c, urls in rows}


RPCS = endpoints()


def rpc(chain, method, params):
    error = None
    for _ in range(3):
        for url in RPCS[chain]:
            try:
                r = http(url, {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, tries=1)
                if "result" in r:
                    return r["result"]
                error = r.get("error")
            except (OSError, ValueError) as e:
                error = e
        time.sleep(2)
    raise RuntimeError(f"{chain} {method}: {str(error)[:200]}")


def word(n):
    return f"{n:064x}"


def aggregate(chain, calls, block):
    """[(address, calldata hex)] -> [int or None] (first returned word), split in halves on errors."""
    heads, bodies, off = [], [], len(calls) * 32
    for to, data in calls:
        padded = data.ljust((len(data) + 63) // 64 * 64, "0")
        heads.append(word(off))
        bodies.append(word(int(to, 16)) + word(1) + word(96) + word(len(data) // 2) + padded)
        off += 128 + len(padded) // 2
    data = "0x82ad56cb" + word(32) + word(len(calls)) + "".join(heads) + "".join(bodies)
    try:
        r = bytes.fromhex(rpc(chain, "eth_call", [{"to": MULTICALL3, "data": data}, block])[2:])
    except RuntimeError:
        if len(calls) <= 20:
            raise
        half = len(calls) // 2
        return aggregate(chain, calls[:half], block) + aggregate(chain, calls[half:], block)
    at = lambda i: int.from_bytes(r[i:i + 32], "big")
    assert at(32) == len(calls)
    out = []
    for i in range(len(calls)):
        t = 64 + at(64 + 32 * i)
        ok, b = at(t), t + at(t + 32)
        out.append(at(b + 32) if ok and at(b) >= 32 else None)
    return out


def verify(chain, tokens):
    """Tokens whose reads work: {address: (decimals, supply, probe balances)}, plus the probes' native balances."""
    block = rpc(chain, "eth_blockNumber", [])
    native = [int(rpc(chain, "eth_getBalance", [p, block]), 16) for p in PROBES]
    calls = [DECIMALS, SUPPLY] + [BALANCE_OF + word(int(p, 16)) for p in PROBES]
    out, addresses = {}, sorted(tokens)
    for i in range(0, len(addresses), 80):
        part = addresses[i:i + 80]
        try:
            r = aggregate(chain, [(a, c) for a in part for c in calls], block)
        except RuntimeError:  # the block may have left the node's window
            r = aggregate(chain, [(a, c) for a in part for c in calls], "latest")
        for j, a in enumerate(part):
            decimals, supply, *balances = r[j * len(calls):(j + 1) * len(calls)]
            if decimals is not None and decimals <= 77 and None not in balances:
                out[a] = (decimals, supply, balances)
    return out, native


def round_number(n):
    return n % 10 ** max(len(str(n)) - 5, 0) == 0


def duplicates(chain, tokens, good, native, rank):
    """Contracts that show the native coin's balances, or those of a token with the same symbol and supply."""
    drop, groups = {}, collections.defaultdict(list)
    for a, (_, supply, balances) in good.items():
        if any(b and not round_number(b) and b == n for b, n in zip(balances, native)):
            drop[a] = "native mirror"
        elif supply and not round_number(supply):
            groups[tokens[a].lower(), supply, *balances].append(a)
    for same in groups.values():
        same.sort(key=lambda a: (a not in PINNED.get(chain, ()), rank.get((chain, a), 1 << 30)))
        for a in same[1:]:
            drop[a] = f"same balances as {same[0]}"
    return drop


def build_chain(chain, tokens, rank):
    good, native = verify(chain, tokens)
    dup = duplicates(chain, tokens, good, native, rank)
    kept = sorted(a for a in good if a not in dup)
    pinned = PINNED.get(chain, set())
    assert pinned <= set(kept), f"{chain}: pinned token missing {pinned - set(kept)}"
    ranked = sorted((a for a in kept if (chain, a) in rank and a not in pinned), key=lambda a: rank[chain, a])
    hot = pinned | set(ranked[:HOT_PER_CHAIN - len(pinned)])
    # Addresses first: the scanner copies them as they are.
    symbols, seen, meta = bytearray(), {}, bytearray()
    for a in kept:
        s = tokens[a].encode()
        if s not in seen:
            seen[s] = len(symbols)
            symbols += s
        major = a in pinned or rank.get((chain, a), 1 << 30) < MAJOR_RANK
        meta += struct.pack("<HBB", seen[s], len(s) | (HOT if a in hot else 0) | (MAJOR if major else 0), good[a][0])
    blob = struct.pack("<III", chain, len(kept), len(symbols))
    blob += b"".join(bytes.fromhex(a[2:]) for a in kept) + meta + symbols
    log = [f"{chain}: {len(tokens)} listed, {len(kept)} kept, {len(hot)} hot, {len(tokens) - len(good)} unreadable"]
    log += [f"  dropped {tokens[a]} {a}: {why}" for a, why in dup.items()]
    return blob, "\n".join(log)


def main():
    tokens, rank = candidates(), ranks()
    with cf.ThreadPoolExecutor(6) as pool:
        jobs = [pool.submit(build_chain, c, tokens[c], rank) for c in RPCS]
        blobs = []
        for j in jobs:
            blob, log = j.result()
            blobs.append(blob)
            print(log, flush=True)
    OUT.write_bytes(b"".join(blobs))
    print(OUT, OUT.stat().st_size, "bytes")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
