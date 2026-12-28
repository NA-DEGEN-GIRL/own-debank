//! Concentrated liquidity: exact tick, amount and fee maths plus the display parts shared by v3 and v4.
use crate::reader::Meta;
use odb_core::{Address, Holding, Role, TokenRef, U256, U512, abi::units};

pub const MAX_TICK: i32 = 887_272;

/// `TickMath.getSqrtRatioAtTick`: sqrt(1.0001^tick) * 2^96, rounded up. None outside the valid range.
pub fn sqrt_ratio(tick: i32) -> Option<U256> {
    const FACTORS: [u128; 20] = [
        0xfffcb933bd6fad37aa2d162d1a594001,
        0xfff97272373d413259a46990580e213a,
        0xfff2e50f5f656932ef12357cf3c7fdcc,
        0xffe5caca7e10e4e61c3624eaa0941cd0,
        0xffcb9843d60f6159c9db58835c926644,
        0xff973b41fa98c081472e6896dfb254c0,
        0xff2ea16466c96a3843ec78b326b52861,
        0xfe5dee046a99a2a811c461f1969c3053,
        0xfcbe86c7900a88aedcffc83b479aa3a4,
        0xf987a7253ac413176f2b074cf7815e54,
        0xf3392b0822b70005940c7a398e4b70f3,
        0xe7159475a2c29b7443b29c7fa6e889d9,
        0xd097f3bdfd2022b8845ad8f792aa5825,
        0xa9f746462d870fdf8a65dc1f90e061e5,
        0x70d869a156d2a1b890bb3df62baf32f7,
        0x31be135f97d08fd981231505542fcfa6,
        0x9aa508b5b7a84e1c677de54f3e99bc9,
        0x5d6af8dedb81196699c329225ee604,
        0x2216e584f5fa1ea926041bedfe98,
        0x48a170391f7dc42444e8fa2,
    ];
    let abs = tick.unsigned_abs();
    if abs > MAX_TICK as u32 {
        return None;
    }
    let mut ratio = U256::from(1) << 128;
    for (bit, factor) in FACTORS.iter().enumerate() {
        if abs >> bit & 1 == 1 {
            ratio = (ratio * U256::from(*factor)) >> 128;
        }
    }
    if tick > 0 {
        ratio = U256::MAX / ratio;
    }
    let low: U256 = ratio & U256::from(u32::MAX);
    Some((ratio >> 32) + U256::from(!low.is_zero() as u8))
}

/// Raw token amounts behind `liquidity` at the current price, as `decreaseLiquidity` would pay them.
pub fn amounts(liquidity: u128, sqrt_price: U256, lower: i32, upper: i32) -> Option<(U256, U256)> {
    let (a, b) = (sqrt_ratio(lower)?, sqrt_ratio(upper)?);
    if a >= b {
        return None;
    }
    let p = sqrt_price.clamp(a, b);
    let l = U512::from(liquidity);
    // Both stay below 2^192, because every price is at least 2^32.
    let amount0: U512 = (l << 96) * U512::from(b - p) / (U512::from(b) * U512::from(p));
    let amount1: U512 = (l * U512::from(p - a)) >> 96;
    Some((amount0.wrapping_to(), amount1.wrapping_to()))
}

/// Fee growth inside a range. The counters overflow by design, so every step wraps.
pub fn growth_inside(tick: i32, lower: i32, upper: i32, global: U256, out_lower: U256, out_upper: U256) -> U256 {
    let below = if tick >= lower { out_lower } else { global.wrapping_sub(out_lower) };
    let above = if tick < upper { out_upper } else { global.wrapping_sub(out_upper) };
    global.wrapping_sub(below).wrapping_sub(above)
}

/// Fees accrued since the last checkpoint; truncated to 128 bits like the contracts do.
pub fn fees(liquidity: u128, inside: U256, last: U256) -> u128 {
    let accrued: U512 = (U512::from(liquidity) * U512::from(inside.wrapping_sub(last))) >> 128;
    accrued.wrapping_to()
}

/// One side of a position.
pub struct Leg<'a> {
    pub token: Address,
    pub meta: &'a Meta,
    pub amount: U256,
    pub fee: U256,
}

/// Asset and fee rows; zero rows are left out.
pub fn holdings(chain: u64, legs: &[Leg], fee_note: &str) -> Vec<Holding> {
    let row = |leg: &Leg, role, raw: U256| {
        (!raw.is_zero())
            .then(|| Holding::token(&leg.meta.symbol, role, units(raw, leg.meta.decimals), TokenRef::new(chain, leg.token)))
    };
    let assets = legs.iter().filter_map(|l| row(l, Role::Asset, l.amount));
    let fees = legs.iter().filter_map(|l| Some(row(l, Role::Reward, l.fee)?.note(fee_note)));
    assets.chain(fees).collect()
}

/// Worth showing: more than the few raw units that rounding leaves in emptied positions.
pub fn is_dust(holdings: &[Holding]) -> bool {
    holdings.iter().all(|h| h.amount < 1e-9)
}

/// "범위 안 · 1,900 ~ 2,100 USDC/WETH"
pub fn range_note(tick: i32, lower: i32, upper: i32, m0: &Meta, m1: &Meta) -> String {
    let state = if (lower..upper).contains(&tick) { "범위 안" } else { "범위 밖" };
    // The outermost usable tick depends on the tick spacing (at most 32,767).
    const EDGE: i32 = MAX_TICK - 32_768;
    if lower < -EDGE && upper > EDGE {
        return format!("{state} · 전체 범위");
    }
    let price = |t: i32| {
        if t < -EDGE {
            0.0
        } else if t > EDGE {
            f64::INFINITY
        } else {
            1.0001f64.powi(t) * 10f64.powi(m0.decimals as i32 - m1.decimals as i32)
        }
    };
    let (lo, hi, base, quote) = if price(tick) >= 1.0 {
        (price(lower), price(upper), m0, m1)
    } else {
        (1.0 / price(upper), 1.0 / price(lower), m1, m0)
    };
    format!("{state} · {} ~ {} {}/{}", number(lo), number(hi), quote.symbol, base.symbol)
}

/// About five significant digits, thousands separated.
fn number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.is_infinite() {
        return "∞".into();
    }
    if !(1e-9..1e15).contains(&v) {
        return format!("{v:.2e}");
    }
    let decimals = (4 - v.log10().floor() as i32).clamp(0, 14) as usize;
    let text = format!("{v:.decimals$}");
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::with_capacity(text.len() + 4);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let frac = frac.trim_end_matches('0');
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqrt_ratio_matches_contract_limits() {
        assert_eq!(sqrt_ratio(-MAX_TICK).unwrap(), U256::from(4_295_128_739u64));
        assert_eq!(sqrt_ratio(MAX_TICK).unwrap().to_string(), "1461446703485210103287273052203988822378723970342");
        assert_eq!(sqrt_ratio(0).unwrap(), U256::from(1) << 96);
        assert!(sqrt_ratio(MAX_TICK + 1).is_none());
        // Every factor bit against floating point.
        for bit in 0..20 {
            for tick in [1i32 << bit, -(1i32 << bit)].into_iter().filter(|t| t.abs() <= MAX_TICK) {
                let got = f64::from(sqrt_ratio(tick).unwrap()) / 2f64.powi(96);
                let want = (tick as f64 * 1.0001f64.ln() / 2.0).exp();
                assert!((got / want - 1.0).abs() < 1e-9, "tick {tick}");
            }
        }
    }

    #[test]
    fn amounts_outside_the_range_are_one_sided() {
        let l = 10u128.pow(18);
        let below = amounts(l, sqrt_ratio(-200).unwrap(), -100, 100).unwrap();
        let above = amounts(l, sqrt_ratio(200).unwrap(), -100, 100).unwrap();
        assert!(below.1.is_zero() && !below.0.is_zero());
        assert!(above.0.is_zero() && !above.1.is_zero());
        assert!(amounts(l, sqrt_ratio(0).unwrap(), 100, -100).is_none());
        assert!(amounts(u128::MAX, sqrt_ratio(0).unwrap(), -MAX_TICK, MAX_TICK).is_some());
    }

    #[test]
    fn fee_growth_wraps() {
        let near_max = U256::MAX - U256::from(5);
        let q128 = U256::from(1) << 128;
        assert_eq!(fees(7, near_max.wrapping_add(q128), near_max), 7);
        // Outside counters above the global one are normal.
        let inside = growth_inside(0, -10, 10, U256::from(100), U256::from(150), U256::MAX);
        assert_eq!(inside, U256::from(100).wrapping_sub(U256::from(150)).wrapping_add(U256::from(1)));
        assert_eq!(growth_inside(-20, -10, 10, U256::from(100), U256::from(30), U256::from(10)), U256::from(20));
    }

    #[test]
    fn notes() {
        let m = |s: &str, decimals| Meta { symbol: s.into(), decimals };
        let (weth, usdt) = (m("WETH", 18), m("USDT", 6));
        assert_eq!(range_note(-202_500, -203_040, -202_140, &weth, &usdt), "범위 안 · 1,522.4 ~ 1,665.8 USDT/WETH");
        assert_eq!(range_note(202_500, 202_140, 203_040, &usdt, &weth), "범위 안 · 1,522.4 ~ 1,665.8 USDT/WETH");
        assert_eq!(range_note(5, -887_220, 887_220, &weth, &usdt), "범위 안 · 전체 범위");
        assert_eq!(range_note(5, 0, 887_270, &m("A", 18), &m("B", 18)), "범위 안 · 1 ~ ∞ B/A");
        assert_eq!(range_note(-5, -887_270, 0, &m("A", 18), &m("B", 18)), "범위 안 · 1 ~ ∞ A/B");
        assert!(range_note(-202_140, -203_040, -202_140, &weth, &usdt).starts_with("범위 밖"));
        assert_eq!(number(0.000123456), "0.00012346");
        assert_eq!(number(1234567.0), "1,234,567");
    }
}
