//! Numbers and ages as text.

/// Amounts of money in the chosen currency.
#[derive(Clone, Copy)]
pub struct Money {
    /// KRW per USD when won is chosen and the rate is known.
    pub krw: Option<f64>,
}
impl Money {
    fn split(self, usd: f64) -> (&'static str, f64) {
        self.krw.map_or(("$", usd), |r| ("₩", usd * r))
    }
    pub fn value(self, usd: f64) -> String {
        let (sign, v) = self.split(usd);
        let (digits, least) = if self.krw.is_some() { (0, 1.0) } else { (2, 0.01) };
        let minus = if v < 0.0 { "-" } else { "" };
        match v.abs() {
            0.0 => format!("{sign}0"),
            a if a < least => format!("{minus}<{sign}{least}"),
            a => format!("{minus}{sign}{}", grouped(a, digits)),
        }
    }
    /// With an explicit plus, for gains.
    pub fn signed(self, usd: f64) -> String {
        let plus = if usd > 0.0 { "+" } else { "" };
        format!("{plus}{}", self.value(usd))
    }
    pub fn price(self, usd: f64) -> String {
        let (sign, v) = self.split(usd);
        match v {
            0.0 => format!("{sign}0"),
            v if v >= 1000.0 && self.krw.is_some() => format!("{sign}{}", grouped(v, 0)),
            v if v >= 1.0 => format!("{sign}{}", grouped(v, 2)),
            v => format!("{sign}{}", small(v)),
        }
    }
}

pub fn amount(v: f64) -> String {
    let minus = if v < 0.0 { "-" } else { "" };
    let text = match v.abs() {
        0.0 => return "0".into(),
        a if a >= 1e15 => format!("{a:.2e}"),
        a if a >= 1000.0 => trimmed(grouped(a, 2)),
        a if a >= 1.0 => trimmed(grouped(a, 4)),
        a => small(a),
    };
    minus.to_owned() + &text
}

pub fn percent(v: f64) -> String {
    let v = if v.abs() < 0.005 { 0.0 } else { v };
    let plus = if v > 0.0 { "+" } else { "" };
    format!("{plus}{}%", grouped(v, 2))
}

/// Seconds since `at` in words; `at` is never 0 here.
pub fn age(now: u64, at: u64) -> String {
    match now.saturating_sub(at) {
        0..60 => "방금".into(),
        s @ 60..3600 => format!("{}분 전", s / 60),
        s @ 3600..86400 => format!("{}시간 전", s / 3600),
        s => format!("{}일 전", s / 86400),
    }
}

/// `1,234.50`; the sign of `v` is kept.
fn grouped(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
    let (minus, int) = int.strip_prefix('-').map_or(("", int), |i| ("-", i));
    let mut out = String::from(minus);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

fn trimmed(s: String) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

/// `0 < v < 1` with four significant digits. Long runs of zeros are counted: 0.0000012 is `0.0₅12`.
fn small(v: f64) -> String {
    let s = format!("{v:.3e}");
    let Some((digits, exp)) = s.split_once("e-") else { return trimmed(grouped(v, 4)) };
    let digits = digits.replace('.', "");
    let digits = digits.trim_end_matches('0');
    let zeros = exp.parse::<usize>().unwrap_or(1) - 1;
    if zeros < 4 {
        return format!("0.{}{digits}", "0".repeat(zeros));
    }
    let count: String = zeros.to_string().bytes().filter_map(|b| char::from_u32(0x2080 + u32::from(b - b'0'))).collect();
    format!("0.0{count}{digits}")
}

#[cfg(test)]
mod tests {
    use super::*;
    const USD: Money = Money { krw: None };
    const KRW: Money = Money { krw: Some(1400.0) };

    #[test]
    fn money() {
        assert_eq!(USD.value(1234567.891), "$1,234,567.89");
        assert_eq!(USD.value(999.999), "$1,000.00");
        assert_eq!(USD.value(-12.3), "-$12.30");
        assert_eq!(USD.value(0.004), "<$0.01");
        assert_eq!(USD.value(-0.004), "-<$0.01");
        assert_eq!(USD.value(0.0), "$0");
        assert_eq!(KRW.value(100.0), "₩140,000");
        assert_eq!(KRW.value(0.0001), "<₩1");
        assert_eq!(USD.signed(5.0), "+$5.00");
        assert_eq!(USD.signed(-5.0), "-$5.00");
    }
    #[test]
    fn prices() {
        assert_eq!(USD.price(97123.456), "$97,123.46");
        assert_eq!(USD.price(1.0), "$1.00");
        assert_eq!(USD.price(0.99987), "$0.9999");
        assert_eq!(USD.price(0.99999), "$1");
        assert_eq!(USD.price(0.1), "$0.1");
        assert_eq!(USD.price(0.012345), "$0.01235");
        assert_eq!(USD.price(0.0000123456), "$0.0₄1235");
        assert_eq!(USD.price(1.2e-13), "$0.0₁₂12");
        assert_eq!(KRW.price(3000.0), "₩4,200,000");
        assert_eq!(KRW.price(0.5), "₩700.00");
    }
    #[test]
    fn amounts() {
        assert_eq!(amount(0.0), "0");
        assert_eq!(amount(1.5), "1.5");
        assert_eq!(amount(100.0), "100");
        assert_eq!(amount(1000.0), "1,000");
        assert_eq!(amount(12345.678), "12,345.68");
        assert_eq!(amount(-0.25), "-0.25");
        assert_eq!(amount(0.000001), "0.0₅1");
        assert_eq!(amount(2.5e18), "2.50e18");
    }
    #[test]
    fn percents() {
        assert_eq!(percent(1.234), "+1.23%");
        assert_eq!(percent(-0.5), "-0.50%");
        assert_eq!(percent(-0.001), "0.00%");
        assert_eq!(percent(12345.0), "+12,345.00%");
    }
    #[test]
    fn ages() {
        assert_eq!(age(1000, 990), "방금");
        assert_eq!(age(1000, 1005), "방금");
        assert_eq!(age(1000, 700), "5분 전");
        assert_eq!(age(10_000, 1), "2시간 전");
        assert_eq!(age(300_000, 1), "3일 전");
    }
}
