//! Public market data: spot marks, perp dexes, outcome and vault names.
use crate::api::{HEAVY, LIGHT, Num, VaultEquity, info};
use odb_core::{Address, Ctx, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};

pub const USDC: u32 = 0;
pub const HYPE: u32 = 150;
const HOUR: u64 = 3600;
/// Same limit as for wallet tokens.
const CHECK_ABOVE_USD: f64 = 1000.0;
/// The book shows only its best 20 levels.
const HIDDEN_DEPTH: f64 = 20.0;

#[derive(Deserialize)]
pub struct SpotMeta {
    pub universe: Vec<Pair>,
    pub tokens: Vec<Token>,
}
#[derive(Deserialize)]
pub struct Pair {
    pub name: String,
    /// Base, quote.
    pub tokens: [u32; 2],
}
#[derive(Deserialize)]
pub struct Token {
    pub index: u32,
    pub name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetCtx {
    pub coin: String,
    pub mark_px: Option<Num>,
    /// Traded in 24 hours, in the quote token.
    pub day_ntl_vlm: Option<Num>,
}

/// USD marks by token index and by outcome side.
pub struct Marks {
    tokens: HashMap<u32, f64>,
    /// The pair behind each mark and its volume in 24 hours, USD.
    pairs: HashMap<u32, (String, f64)>,
    symbols: HashMap<u32, String>,
    outcomes: HashMap<u32, f64>,
}
impl Marks {
    pub fn load(ctx: &Ctx) -> Result<Self> {
        let (meta, ctxs) = info(&ctx.http, &json!({"type": "spotMetaAndAssetCtxs"}), HEAVY)?;
        Ok(Self::new(meta, ctxs))
    }
    /// Contexts are joined by coin: their order does not follow `universe`.
    pub fn new(meta: SpotMeta, ctxs: Vec<AssetCtx>) -> Self {
        let by_coin: HashMap<&str, f64> =
            ctxs.iter().filter_map(|c| Some((c.coin.as_str(), c.mark_px?.0))).collect();
        let volumes: HashMap<&str, f64> =
            ctxs.iter().filter_map(|c| Some((c.coin.as_str(), c.day_ntl_vlm?.0))).collect();
        let mut tokens = HashMap::from([(USDC, 1.0)]);
        let mut pairs = HashMap::new();
        // USDC pairs first; other quotes only for tokens without one (their pairs can be dead).
        for via_usdc in [true, false] {
            for Pair { name, tokens: [base, quote] } in &meta.universe {
                if (*quote == USDC) == via_usdc
                    && !tokens.contains_key(base)
                    && let (Some(px), Some(quote_px)) = (by_coin.get(name.as_str()), tokens.get(quote))
                {
                    let volume = volumes.get(name.as_str()).copied().unwrap_or(0.0) * quote_px;
                    tokens.insert(*base, px * quote_px);
                    pairs.insert(*base, (name.clone(), volume));
                }
            }
        }
        let outcomes =
            by_coin.iter().filter_map(|(coin, px)| Some((coin.strip_prefix('#')?.parse().ok()?, *px))).collect();
        Self { tokens, pairs, outcomes, symbols: meta.tokens.into_iter().map(|t| (t.index, t.name)).collect() }
    }
    pub fn price(&self, token: u32) -> Option<f64> {
        self.tokens.get(&token).copied()
    }
    /// Whether a holding of this size could not be sold anywhere near its mark. Anyone can list a token, and a
    /// single trade sets its mark: 14,000 USD for a coin with 100 million units in circulation, for example.
    pub fn is_thin(&self, ctx: &Ctx, token: u32, amount: f64) -> Result<bool> {
        let (Some(px), Some((pair, volume))) = (self.price(token), self.pairs.get(&token)) else { return Ok(false) };
        let value = amount * px;
        if value <= CHECK_ABOVE_USD || value <= *volume {
            return Ok(false);
        }
        // Kept for a day, so that the verdict does not change from one refresh to the next.
        let depth = ctx.cache.get_or(&format!("hl-depth-{token}"), 24 * HOUR, || {
            #[derive(Deserialize)]
            struct Book {
                levels: Vec<Vec<Level>>,
            }
            #[derive(Deserialize)]
            struct Level {
                px: Num,
                sz: Num,
            }
            let book: Book = info(&ctx.http, &json!({"type": "l2Book", "coin": pair}), LIGHT)?;
            let bids = book.levels.first().ok_or_else(|| Error::decode("호가"))?;
            // Quoted in the pair's quote token, always a dollar coin.
            let near: f64 = bids.iter().filter(|l| l.px.0 >= px / 2.0).map(|l| l.px.0 * l.sz.0).sum();
            Ok(f64::max(near * HIDDEN_DEPTH, *volume))
        })?;
        Ok(value > depth)
    }
    pub fn symbol(&self, token: u32) -> String {
        self.symbols.get(&token).cloned().unwrap_or_else(|| format!("#{token}"))
    }
    pub fn outcome(&self, side_id: u32) -> Option<f64> {
        self.outcomes.get(&side_id).copied()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Dex {
    /// Empty for the main dex.
    pub name: String,
    pub collateral: u32,
}
/// New dexes appear without notice, so the list is kept for an hour only.
pub fn dexes(ctx: &Ctx) -> Result<Vec<Dex>> {
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Meta {
        collateral_token: u32,
    }
    ctx.cache.get_or("hl-dexes", HOUR, || {
        let names: Vec<Option<Named>> = info(&ctx.http, &json!({"type": "perpDexs"}), HEAVY)?;
        let metas: Vec<Meta> = info(&ctx.http, &json!({"type": "allPerpMetas"}), HEAVY)?;
        if names.is_empty() || names.len() != metas.len() {
            return Err(Error::decode("선물 거래소 목록이 맞지 않습니다"));
        }
        Ok(names
            .into_iter()
            .zip(metas)
            .map(|(n, m)| Dex { name: n.map_or_else(String::new, |n| n.name), collateral: m.collateral_token })
            .collect())
    })
}

/// Names of the vaults, largest first. They are only decoration but cost as much as real data, so a few new
/// ones are looked up per refresh; the others are absent.
pub fn vault_names(ctx: &Ctx, vaults: &[VaultEquity]) -> HashMap<Address, String> {
    #[derive(Deserialize)]
    struct Details {
        name: String,
    }
    let mut sorted: Vec<_> = vaults.iter().filter(|v| v.equity.0 > 0.0).collect();
    sorted.sort_by(|a, b| b.equity.0.total_cmp(&a.equity.0));
    let mut lookups = 8;
    let name = |v: &VaultEquity| {
        let key = format!("hl-vault-{}", v.vault_address);
        let old = ctx.cache.get::<String>(&key);
        if lookups == 0 || old.as_ref().is_some_and(|(_, age)| *age < 30 * 24 * HOUR) {
            return Some((v.vault_address, old?.0));
        }
        lookups -= 1;
        let body = json!({"type": "vaultDetails", "vaultAddress": v.vault_address});
        let name = match info::<Details>(&ctx.http, &body, HEAVY) {
            Ok(d) => d.name.trim().to_owned(),
            Err(_) => return Some((v.vault_address, old?.0)),
        };
        ctx.cache.put(&key, &name);
        Some((v.vault_address, name))
    };
    sorted.into_iter().filter_map(name).collect()
}

#[derive(Deserialize)]
pub struct OutcomeMeta {
    outcomes: Vec<OutcomeSpec>,
    questions: Vec<Question>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutcomeSpec {
    outcome: u32,
    name: String,
    description: String,
    side_specs: Vec<Side>,
}
#[derive(Deserialize)]
struct Side {
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Question {
    name: String,
    description: String,
    fallback_outcome: Option<u32>,
    named_outcomes: Vec<u32>,
}
#[derive(Deserialize)]
pub struct Template {
    id: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub name: String,
    /// Empty for a standalone outcome.
    pub question: String,
    pub sides: Vec<String>,
    pub fallback: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Outcomes(pub HashMap<u32, Outcome>);
impl Outcomes {
    /// `held` are outcome ids; an unknown one triggers a reload. Fails rather than miss a fallback outcome,
    /// whose mark is wrong.
    pub fn load(ctx: &Ctx, held: &HashSet<u32>) -> Result<Self> {
        const KEY: &str = "hl-outcomes";
        let cached = ctx.cache.get::<Self>(KEY);
        let known = cached.as_ref().is_some_and(|(o, _)| held.iter().all(|id| o.0.contains_key(id)));
        match cached {
            Some((o, age)) if age < HOUR / 6 || (known && age < 6 * HOUR) => Ok(o),
            cached => {
                let fresh = info(&ctx.http, &json!({"type": "outcomeMeta"}), HEAVY).map(|meta| {
                    let templates = info(&ctx.http, &json!({"type": "outcomeTemplates"}), HEAVY);
                    Self::new(meta, templates.unwrap_or_default())
                });
                match (fresh, cached) {
                    (Ok(o), _) => {
                        ctx.cache.put(KEY, &o);
                        Ok(o)
                    }
                    (Err(_), Some((o, _))) if known => Ok(o),
                    (Err(e), _) => Err(e),
                }
            }
        }
    }
    pub fn new(meta: OutcomeMeta, templates: Vec<Template>) -> Self {
        let templates: HashMap<String, String> = templates.into_iter().map(|t| (t.id, t.name)).collect();
        let mut questions = HashMap::new();
        let mut fallbacks = HashSet::new();
        for q in meta.questions {
            let name = render(&q.name, &q.description, &templates);
            for id in q.named_outcomes.into_iter().chain(q.fallback_outcome) {
                questions.insert(id, name.clone());
            }
            fallbacks.extend(q.fallback_outcome);
        }
        let outcome = |o: OutcomeSpec| {
            let fallback = fallbacks.contains(&o.outcome);
            let name = if fallback { "기타".into() } else { render(&o.name, &o.description, &templates) };
            let sides = o.side_specs.iter().map(|s| {
                let side = s.name.strip_prefix("template:").unwrap_or(&s.name);
                fill(side, &o.description)
            });
            let question = questions.get(&o.outcome).cloned().unwrap_or_default();
            (o.outcome, Outcome { name, question, sides: sides.collect(), fallback })
        };
        Self(meta.outcomes.into_iter().map(outcome).collect())
    }
}

/// `template:<id>` names take their text from the template and parameters from the description.
fn render(name: &str, description: &str, templates: &HashMap<String, String>) -> String {
    match name.strip_prefix("template:").and_then(|id| templates.get(id)) {
        Some(text) => fill(text, description),
        None if description.is_empty() => name.to_owned(),
        None => format!("{name} ({})", description.replace('|', ", ")),
    }
}
fn fill(text: &str, description: &str) -> String {
    description
        .split('|')
        .filter_map(|p| p.split_once(':'))
        .fold(text.to_owned(), |s, (key, value)| s.replace(&format!("{{{key}}}"), value.trim()))
}
