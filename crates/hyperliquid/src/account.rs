//! Turns the raw state of one address (master or sub-account) into positions.
//!
//! Which buckets overlap depends on the account mode:
//! - standard: spot, perp equity and manual lending are separate; all are added.
//! - unified: spot `total` already contains perp equity.
//! - portfolio margin: spot `total` contains perp equity and lending.
//!
//! For the last two the spot row shows `total - perp equity`, so that all rows still add up to the true total.
use crate::{
    api::{Balance, HEAVY, LIGHT, Lending, Num, PerpState, SpotState, Staking, VaultEquity, info_all, parse, portfolio_total, user_info},
    market::{Dex, HYPE, Marks, Outcomes, vault_names},
};
use odb_core::{Address, Ctx, Error, Holding, Kind, Perp, Position, Result, Role};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};

const PAGE: &str = "https://app.hyperliquid.xyz/portfolio";
/// Smaller than the smallest token unit: rounding left over from a subtraction.
const DUST: f64 = 1e-9;
/// Perp equity has six decimals, so this much of a fully used balance is not a real remainder.
const EQUITY_ROUNDING: f64 = 2e-6;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Standard,
    Unified,
    PortfolioMargin,
}

/// Everything read for one address. `lending` is None when it is not needed, `outcomes` when none are held.
pub struct Raw {
    pub mode: Mode,
    pub spot: Result<SpotState>,
    pub perps: Vec<Result<PerpState>>,
    pub vaults: Result<Vec<VaultEquity>>,
    pub vault_names: HashMap<Address, String>,
    pub staking: Result<Staking>,
    pub lending: Option<Result<Lending>>,
    pub outcomes: Option<Result<Outcomes>>,
    /// Tokens held in such amounts that their mark means nothing.
    pub thin: HashSet<u32>,
    /// Why some of them could not be judged.
    pub unsure: Option<Error>,
}

#[derive(Default)]
pub struct Part {
    pub positions: Vec<Position>,
    pub warnings: Vec<String>,
    /// A section could not be read.
    pub incomplete: bool,
}

pub struct Account<'a> {
    pub address: Address,
    /// Sub-account name; empty for the master.
    pub name: &'a str,
    pub marks: &'a Marks,
    pub dexes: &'a [Dex],
    /// Positions of the previous snapshot, of any address.
    pub prev: &'a [Position],
    pub at: u64,
}

impl Account<'_> {
    pub fn read(&self, ctx: &Ctx) -> Result<Part> {
        let mode: String = user_info(&ctx.http, "userAbstraction", self.address)?;
        let (mode, note) = match mode.as_str() {
            "default" | "disabled" => (Mode::Standard, None),
            "unifiedAccount" => (Mode::Unified, None),
            "portfolioMargin" => (Mode::PortfolioMargin, None),
            "dexAbstraction" => (Mode::Standard, Some("폐지된 계정 방식이라 총액이 근사값입니다")),
            _ => {
                let mut part = self.read_total(ctx)?;
                part.warnings.push(self.labelled("새로운 계정 방식이라 총액만 표시합니다"));
                return Ok(part);
            }
        };
        let raw = self.read_raw(ctx, mode)?;
        let mut part = self.value(raw);
        part.warnings.extend(note.map(|n| self.labelled(n)));
        Ok(part)
    }

    /// The exchange's own total, as one row.
    pub fn read_total(&self, ctx: &Ctx) -> Result<Part> {
        let total = portfolio_total(&ctx.http, self.address)?;
        let rows = row("USD".into(), total, Some(1.0)).map(|h| h.note("세부 내역 없음"));
        Ok(Part {
            positions: self.position("summary", Kind::Other, "총액", rows.into_iter().collect()).into_iter().collect(),
            ..Part::default()
        })
    }

    fn read_raw(&self, ctx: &Ctx, mode: Mode) -> Result<Raw> {
        let user = self.address;
        // Spot next to the perps: in the shared modes one is subtracted from the other.
        let mut requests = vec![(json!({"type": "spotClearinghouseState", "user": user}), LIGHT)];
        requests.extend(
            self.dexes.iter().map(|d| (json!({"type": "clearinghouseState", "user": user, "dex": d.name}), LIGHT)),
        );
        requests.push((json!({"type": "userVaultEquities", "user": user}), HEAVY));
        requests.push((json!({"type": "delegatorSummary", "user": user}), HEAVY));
        if mode != Mode::PortfolioMargin {
            requests.push((json!({"type": "borrowLendUserState", "user": user}), HEAVY));
        }
        let answers = info_all(&ctx.http, &requests);
        if let Some(Err(e)) = answers.first()
            && answers.iter().all(Result::is_err)
        {
            return Err(e.clone());
        }
        let mut answers = answers.into_iter();
        let mut next = || answers.next().unwrap_or_else(|| Err(Error::decode("응답 누락")));

        let spot: Result<SpotState> = parse(next());
        let perps = self.dexes.iter().map(|_| parse(next())).collect();
        let vaults: Result<Vec<VaultEquity>> = parse(next());
        let staking = parse(next());
        let lending = (mode != Mode::PortfolioMargin).then(|| parse(next()));

        let held: HashSet<u32> =
            spot.iter().flat_map(|s| &s.balances).filter_map(|b| Some(outcome_side(b)? / 10)).collect();
        let (mut thin, mut unsure) = (HashSet::new(), None);
        for b in spot.iter().flat_map(|s| &s.balances) {
            // Collateral is a dollar coin whether it is traded or not.
            let Some(token) = b.token.filter(|t| self.dexes.iter().all(|d| d.collateral != *t)) else { continue };
            match self.marks.is_thin(ctx, token, b.total.0) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(e) => unsure = Some(e),
            }
            thin.insert(token);
        }
        let vault_names = vaults.as_ref().map_or_else(|_| HashMap::new(), |v| vault_names(ctx, v));
        Ok(Raw {
            mode,
            outcomes: (!held.is_empty()).then(|| Outcomes::load(ctx, &held)),
            spot,
            perps,
            vaults,
            vault_names,
            staking,
            lending,
            thin,
            unsure,
        })
    }

    pub fn value(&self, raw: Raw) -> Part {
        let mut part = Part::default();
        match (raw.spot, raw.mode) {
            (Err(e), Mode::Unified | Mode::PortfolioMargin) => {
                // Spot, perps and lending only make sense as a set here, so the whole old set stays.
                let old = self.prev.iter().filter(|p| {
                    self.part_of(p).is_some_and(|k| matches!(k, "spot" | "outcomes" | "lending") || k.starts_with("perp:"))
                });
                part.positions.extend(old.cloned());
                part.incomplete = true;
                part.warnings.push(self.labelled(&format!("현물·선물: {e}")));
            }
            (spot, mode) => {
                let mut perp_equity: BTreeMap<u32, f64> = BTreeMap::new();
                for (dex, state) in self.dexes.iter().zip(raw.perps) {
                    let key = format!("perp:{}", dex.name);
                    let before = part.positions.len();
                    self.add(&mut part, &key, &perp_title(dex), state.and_then(|s| self.perps(dex, &key, s)));
                    let equity: f64 = part.positions[before..].iter().flat_map(|p| &p.holdings).map(signed_amount).sum();
                    *perp_equity.entry(dex.collateral).or_default() += equity;
                }
                if mode == Mode::Standard {
                    perp_equity.clear();
                }
                match spot {
                    Ok(spot) => {
                        if let Some(outcomes) = raw.outcomes {
                            let position = outcomes.map(|o| self.outcomes(&spot.balances, &o));
                            self.add(&mut part, "outcomes", "예측 시장", position);
                        }
                        part.positions.extend(self.spot(mode, spot, perp_equity, &raw.thin));
                        if let Some(e) = raw.unsure {
                            part.warnings.push(self.labelled(&format!("호가를 읽지 못한 토큰을 합계에서 뺐습니다: {e}")));
                        }
                    }
                    Err(e) => {
                        part.positions.extend(self.old("outcomes"));
                        self.add(&mut part, "spot", "현물", Err(e));
                    }
                }
                if let Some(lending) = raw.lending {
                    self.add(&mut part, "lending", "빌려주기/빌리기", lending.map(|l| self.lending(l)));
                }
            }
        }
        self.add(&mut part, "vaults", "볼트", raw.vaults.map(|v| self.vaults(v, &raw.vault_names)));
        self.add(&mut part, "staking", "HYPE 스테이킹", raw.staking.map(|s| self.staking(s)));
        part
    }

    /// Adds a freshly read section, or the old one with a warning.
    pub fn add(&self, part: &mut Part, key: &str, title: &str, read: Result<Option<Position>>) {
        match read {
            Ok(position) => part.positions.extend(position),
            Err(e) => {
                part.positions.extend(self.old(key));
                part.incomplete = true;
                part.warnings.push(self.labelled(&format!("{title}: {e}")));
            }
        }
    }

    fn old(&self, key: &str) -> Option<Position> {
        self.prev.iter().find(|p| self.part_of(p) == Some(key)).cloned()
    }

    /// The section key of a position when it belongs to this address.
    fn part_of<'p>(&self, p: &'p Position) -> Option<&'p str> {
        owner(p).filter(|o| *o == self.address).and(p.id.split_once(':')).map(|(_, key)| key)
    }

    fn labelled(&self, text: &str) -> String {
        if self.name.is_empty() { text.to_owned() } else { format!("{} · {text}", self.name) }
    }

    pub fn position(&self, key: &str, kind: Kind, title: &str, holdings: Vec<Holding>) -> Option<Position> {
        (!holdings.is_empty()).then(|| Position {
            id: format!("{}:{key}", self.address),
            protocol: "hyperliquid".into(),
            protocol_name: "Hyperliquid".into(),
            chain: None,
            kind,
            title: self.labelled(title),
            holdings,
            perps: Vec::new(),
            health_factor: None,
            note: String::new(),
            url: PAGE.into(),
            as_of: self.at,
        })
    }

    pub fn token_row(&self, token: u32, amount: f64) -> Option<Holding> {
        row(self.marks.symbol(token), amount, self.marks.price(token))
    }

    fn spot(&self, mode: Mode, state: SpotState, perp_equity: BTreeMap<u32, f64>, thin: &HashSet<u32>) -> Option<Position> {
        let mut holdings = Vec::new();
        let mut unseen = perp_equity.clone();
        for b in state.balances.iter().filter(|b| outcome_side(b).is_none()) {
            let Some(token) = b.token else {
                holdings.extend(row(b.coin.clone(), b.total.0, None));
                continue;
            };
            unseen.remove(&token);
            if thin.contains(&token) {
                holdings.extend(row(self.marks.symbol(token), b.total.0, None).map(|h| h.note("유동성 부족")));
                continue;
            }
            let in_perps = perp_equity.get(&token).copied().unwrap_or(0.0);
            let rest = b.total.0 - in_perps;
            if in_perps != 0.0 && rest.abs() < EQUITY_ROUNDING {
                continue;
            }
            let note = match (b.supplied.0 > 0.0, b.borrowed.0 > 0.0) {
                (true, _) => "공급",
                (_, true) => "차입",
                _ if in_perps != 0.0 => "선물 증거금 제외",
                _ => "",
            };
            holdings.extend(self.token_row(token, rest).map(|h| h.note(note)));
        }
        // Perp equity in a token without a spot balance still has to cancel out.
        holdings.extend(unseen.into_iter().filter_map(|(t, v)| Some(self.token_row(t, -v)?.note("선물 증거금 조정"))));

        let mut position = self.position("spot", Kind::Spot, "현물", holdings)?;
        position.note = match (mode, state.portfolio_margin_ratio) {
            (Mode::Standard, _) => String::new(),
            (Mode::Unified, _) => "통합 계정".into(),
            (_, Some(Num(ratio))) => format!("포트폴리오 마진 · 사용률 {:.1}%", ratio * 100.0),
            (_, None) => "포트폴리오 마진".into(),
        };
        Some(position)
    }

    fn outcomes(&self, balances: &[Balance], known: &Outcomes) -> Option<Position> {
        let rows = balances.iter().filter_map(|b| {
            let side_id = outcome_side(b)?;
            let (id, side) = (side_id / 10, side_id % 10);
            let Some(o) = known.0.get(&id) else {
                return row(format!("예측 #{id} · {side}"), b.total.0, self.marks.outcome(side_id));
            };
            // The catch-all outcome of a question shows a 0.5 mark without trading; the exchange counts it as 0.
            let price = if o.fallback && side == 0 { Some(0.0) } else { self.marks.outcome(side_id) };
            let side = o.sides.get(side as usize).map_or("?", String::as_str);
            Some(row(format!("{} · {side}", o.name), b.total.0, price)?.note(o.question.as_str()))
        });
        self.position("outcomes", Kind::Other, "예측 시장", rows.collect())
    }

    fn perps(&self, dex: &Dex, key: &str, state: PerpState) -> Result<Option<Position>> {
        let px = self.marks.price(dex.collateral).ok_or_else(|| Error::other("담보 가격을 알 수 없습니다"))?;
        let equity = state.margin_summary.account_value.0;
        if equity == 0.0 && state.asset_positions.is_empty() {
            return Ok(None);
        }
        let mut holding = Holding::priced(self.marks.symbol(dex.collateral), Role::Asset, equity, px).note("선물 자산");
        if equity < 0.0 {
            (holding.role, holding.amount) = (Role::Debt, -equity);
        }
        let mut position = self.position(key, Kind::Perps, &perp_title(dex), vec![holding]);
        if let Some(p) = &mut position {
            p.perps = state
                .asset_positions
                .into_iter()
                .map(|a| a.position)
                .filter(|p| p.szi.0 != 0.0)
                .map(|p| {
                    let (size, pnl) = (p.szi.0, p.unrealized_pnl.0);
                    let mark = p.position_value.0 / size.abs();
                    Perp {
                        size,
                        entry: p.entry_px.map_or(mark - pnl / size, |e| e.0),
                        mark,
                        notional: p.position_value.0 * px,
                        unrealized_pnl: pnl * px,
                        funding: p.cum_funding.map(|f| -f.since_open.0 * px),
                        leverage: Some(p.leverage.value),
                        liquidation: p.liquidation_px.map(|l| l.0),
                        isolated: p.leverage.kind == "isolated",
                        market: p.coin,
                    }
                })
                .collect();
        }
        Ok(position)
    }

    fn vaults(&self, vaults: Vec<VaultEquity>, names: &HashMap<Address, String>) -> Option<Position> {
        let rows = vaults.into_iter().filter_map(|v| {
            let mut note = names.get(&v.vault_address).cloned().unwrap_or_else(|| v.vault_address.short());
            let locked = (v.locked_until_timestamp.unwrap_or(0) / 1000).saturating_sub(self.at);
            match locked {
                0 => {}
                1..86_400 => note += &format!(" · {}시간 뒤 출금 가능", locked.div_ceil(3600)),
                _ => note += &format!(" · {}일 뒤 출금 가능", locked.div_ceil(86_400)),
            }
            Some(row("USDC".into(), v.equity.0, Some(1.0))?.note(note))
        });
        self.position("vaults", Kind::Vault, "볼트", rows.collect())
    }

    fn staking(&self, s: Staking) -> Option<Position> {
        let rows = [
            (s.delegated, "위임".to_owned()),
            (s.undelegated, "미위임".to_owned()),
            (s.total_pending_withdrawal, format!("출금 대기 {}건", s.n_pending_withdrawals)),
        ];
        let rows = rows.into_iter().filter_map(|(v, note)| Some(self.token_row(HYPE, v.0)?.note(note)));
        self.position("staking", Kind::Staked, "HYPE 스테이킹", rows.collect())
    }

    fn lending(&self, l: Lending) -> Option<Position> {
        let rows = l.token_to_state.iter().flat_map(|(token, s)| {
            let supply = self.token_row(*token, s.supply.value.0).map(|h| h.note("공급"));
            let borrow = self.token_row(*token, -s.borrow.value.0).map(|h| h.note("차입"));
            supply.into_iter().chain(borrow)
        });
        let mut position = self.position("lending", Kind::Lending, "빌려주기/빌리기", rows.collect())?;
        position.health_factor = l.health_factor.map(|h| h.0);
        Some(position)
    }
}

/// The address a position was read from: ids are `<address>:<section>`.
pub fn owner(p: &Position) -> Option<Address> {
    p.id.split_once(':')?.0.parse().ok()
}

/// A negative amount becomes debt; nothing is None.
fn row(symbol: String, amount: f64, price_usd: Option<f64>) -> Option<Holding> {
    let role = if amount < 0.0 { Role::Debt } else { Role::Asset };
    let holding = Holding { symbol, role, amount: amount.abs(), token: None, price_usd, note: String::new() };
    (holding.amount > DUST).then_some(holding)
}
fn signed_amount(h: &Holding) -> f64 {
    if h.role == Role::Debt { -h.amount } else { h.amount }
}
/// `+<10 * outcome + side>`
fn outcome_side(b: &Balance) -> Option<u32> {
    b.coin.strip_prefix('+')?.parse().ok()
}
fn perp_title(dex: &Dex) -> String {
    if dex.name.is_empty() { "선물".into() } else { format!("선물 {}", dex.name) }
}
