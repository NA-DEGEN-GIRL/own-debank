use odb_core::Address;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
pub const INTERVAL: u64 = HOUR / 2;
const MAX_SHOWN: usize = 200;

/// Totals are kept per account: a sum is only comparable between points that hold the same accounts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub t: u64,
    /// Fingerprint of sources, chains and custom tokens in use.
    pub scope: String,
    pub usd: BTreeMap<Address, f64>,
}
impl Point {
    /// None unless every account is in this point.
    fn sum(&self, accounts: &[Address]) -> Option<f64> {
        accounts.iter().map(|a| self.usd.get(a)).sum()
    }
}

pub fn is_due(points: &[Point], now: u64) -> bool {
    points.last().is_none_or(|p| p.t > now || now - p.t >= INTERVAL)
}

pub fn push(points: &mut Vec<Point>, p: Point) {
    let now = p.t;
    // Points from the future come from a wrong clock.
    points.retain(|x| x.t < now);
    points.push(p);
    thin(points, now);
}

/// Half-hourly for 2 days, then every 6 hours for 30 days, then daily.
fn thin(points: &mut Vec<Point>, now: u64) {
    let mut seen = HashSet::new();
    points.retain(|p| {
        let step = match now - p.t {
            age if age < 2 * DAY => return true,
            age if age < 30 * DAY => 6 * HOUR,
            _ => DAY,
        };
        seen.insert((step, p.t / step))
    });
}

pub fn series(points: &[Point], accounts: &[Address]) -> Vec<(u64, f64)> {
    if accounts.is_empty() {
        return Vec::new();
    }
    let all: Vec<_> = points.iter().filter_map(|p| Some((p.t, p.sum(accounts)?))).collect();
    if all.len() <= MAX_SHOWN {
        return all;
    }
    (0..MAX_SHOWN).map(|i| all[i * (all.len() - 1) / (MAX_SHOWN - 1)]).collect()
}

/// Total about 24 h ago (20 to 30 h), measured with the same scope.
pub fn day_ago(points: &[Point], accounts: &[Address], scope: &str, now: u64) -> Option<f64> {
    if accounts.is_empty() {
        return None;
    }
    points
        .iter()
        .filter(|p| p.scope == scope && (20 * HOUR..=30 * HOUR).contains(&now.saturating_sub(p.t)))
        .filter_map(|p| Some((now.saturating_sub(p.t).abs_diff(DAY), p.sum(accounts)?)))
        .min_by_key(|x| x.0)
        .map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(t: u64, accounts: &[(u8, f64)]) -> Point {
        Point { t, scope: "s".into(), usd: accounts.iter().map(|(a, v)| (Address([*a; 20]), *v)).collect() }
    }

    #[test]
    fn new_account_is_no_gain() {
        let now = 100 * DAY;
        let (a, b) = (Address([1; 20]), Address([2; 20]));
        let pts = [point(now - DAY, &[(1, 100.0)]), point(now - HOUR, &[(1, 110.0), (2, 1000.0)])];
        assert_eq!(day_ago(&pts, &[a], "s", now), Some(100.0));
        assert_eq!(day_ago(&pts, &[a, b], "s", now), None);
        assert_eq!(day_ago(&pts, &[a], "other", now), None);
        assert_eq!(series(&pts, &[a, b]), [(now - HOUR, 1110.0)]);
        assert_eq!(series(&pts, &[a]).len(), 2);
    }

    #[test]
    fn thinned_over_time() {
        let mut pts = Vec::new();
        for i in 0..(60 * 48) {
            push(&mut pts, point(1000 * DAY + i * INTERVAL, &[(1, i as f64)]));
        }
        assert!((235..=250).contains(&pts.len()), "{}", pts.len());
        assert!(pts.windows(2).all(|w| w[0].t < w[1].t));
        let s = series(&pts, &[Address([1; 20])]);
        assert_eq!(s.len(), MAX_SHOWN);
        assert_eq!(s.last().map(|x| x.0), pts.last().map(|x| x.t));
    }
}
