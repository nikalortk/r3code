//! Adds up a summary as T3 Code's `mergeUsage` does, for the one environment this client reads.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{Bucket, Fingerprint, Provider, Source, Summary, Tokens};

/// Cost and tokens of one provider, in one day or hour or in the whole window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Amount {
    pub cost: f64,
    pub tokens: f64,
}

impl Amount {
    fn add(&mut self, bucket: &Bucket) {
        self.cost += bucket.cost_usd;
        self.tokens += bucket.tokens();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderTotals {
    pub provider: Provider,
    pub cost: f64,
    pub tokens: f64,
    pub records: u64,
    pub sessions: u64,
    pub cost_share: f64,
    pub token_share: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelTotals {
    pub provider: Provider,
    pub model: Arc<str>,
    pub cost: f64,
    pub tokens: f64,
    pub types: Tokens,
    pub records: u64,
    pub unpriced_records: u64,
    pub unpriced_tokens: f64,
    pub cost_share: f64,
    pub token_share: f64,
}

impl ModelTotals {
    /// When no record has a rate, the cost is unknown and is no dollar figure.
    pub fn is_cost_unknown(&self) -> bool {
        self.records > 0 && self.unpriced_records >= self.records
    }
}

/// A day, or the hour starting at `key`.
#[derive(Clone, Debug, PartialEq)]
pub struct PeriodTotals {
    pub key: Arc<str>,
    pub total: Amount,
    pub providers: [Amount; Provider::ALL.len()],
}

impl PeriodTotals {
    pub fn empty(key: Arc<str>) -> Self {
        Self { key, total: Amount::default(), providers: [Amount::default(); Provider::ALL.len()] }
    }

    pub fn of(&self, provider: Provider) -> Amount {
        self.providers[provider.index()]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SavingsStatus {
    Complete,
    Partial,
    #[default]
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CostQuality {
    pub provider_reported_share: f64,
    pub model_priced_share: f64,
    pub unpriced_share: f64,
    pub cache_savings: f64,
    pub cache_savings_status: SavingsStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CategoryCost {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
    /// Cost from records that were not split by kind of token.
    pub unsplit: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpeedCost {
    pub standard: f64,
    pub fast: f64,
    pub ultrafast: f64,
    /// What fast modes cost on top of the standard rate.
    pub premium: f64,
}

/// What the page shows of a summary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub cost: f64,
    pub types: Tokens,
    pub tokens: f64,
    pub records: u64,
    pub sessions: u64,
    /// Most expensive first.
    pub providers: Vec<ProviderTotals>,
    /// Most expensive first, then most tokens.
    pub models: Vec<ModelTotals>,
    /// Oldest first, only days with use.
    pub daily: Vec<PeriodTotals>,
    /// Oldest first, only hours with use.
    pub hourly: Vec<PeriodTotals>,
    pub quality: CostQuality,
    pub category: CategoryCost,
    pub speed: SpeedCost,
}

impl Usage {
    /// Leaves out the providers the user hid, and folders that another reading of the same folder
    /// already counts.
    pub fn of(summary: &Summary, hidden: &[Provider]) -> Self {
        let shown = |provider: Provider| !hidden.contains(&provider);
        let sources: Vec<&Source> =
            summary.sources.iter().filter(|source| shown(source.fingerprint.provider)).collect();
        let identity = Identity::new(sources.iter().map(|source| &source.fingerprint));

        // Each folder counts once: the best reading of it wins.
        let mut owners: HashMap<String, usize> = HashMap::new();
        for status in ["ok", "partial", "failed"] {
            for (index, source) in sources.iter().enumerate() {
                if &*source.status == status {
                    owners.entry(identity.of(&source.fingerprint)).or_insert(index);
                }
            }
        }
        let mut owned_providers = HashSet::new();
        let mut owned_folders = HashSet::new();
        let mut sessions_by_provider = [0u64; Provider::ALL.len()];
        for (index, source) in sources.iter().enumerate() {
            if &*source.status == "missing" || owners.get(&identity.of(&source.fingerprint)) != Some(&index) {
                continue;
            }
            let provider = source.fingerprint.provider;
            owned_providers.insert(provider);
            owned_folders.insert((provider, source.fingerprint.resolved_home_path.clone()));
            sessions_by_provider[provider.index()] += source.distinct_sessions;
        }

        let mut usage = Self::default();
        let mut savings = Savings::default();
        let mut provider_reported = 0;
        let mut unpriced = 0;
        let mut providers: [Option<ProviderTotals>; Provider::ALL.len()] = Default::default();
        let mut models: HashMap<(Provider, Arc<str>), ModelTotals> = HashMap::new();
        let mut daily: HashMap<Arc<str>, PeriodTotals> = HashMap::new();
        let mut hourly: HashMap<Arc<str>, PeriodTotals> = HashMap::new();
        let totals = |provider| ProviderTotals {
            provider,
            cost: 0.,
            tokens: 0.,
            records: 0,
            sessions: 0,
            cost_share: 0.,
            token_share: 0.,
        };

        for provider in Provider::ALL {
            let sessions = sessions_by_provider[provider.index()];
            usage.sessions += sessions;
            if sessions > 0 {
                providers[provider.index()].get_or_insert_with(|| totals(provider)).sessions += sessions;
            }
        }

        let buckets = summary.buckets.iter().filter(|bucket| {
            shown(bucket.provider)
                && match &bucket.source_path {
                    None => owned_providers.contains(&bucket.provider),
                    Some(path) => owned_folders.contains(&(bucket.provider, path.clone())),
                }
        });
        for bucket in buckets {
            let tokens = bucket.tokens();
            usage.cost += bucket.cost_usd;
            savings.add(bucket);
            usage.types.add(&bucket.totals);
            usage.records += bucket.records;
            unpriced += bucket.unpriced_records;
            if bucket.cost_source.as_deref() == Some("providerReported") {
                provider_reported += bucket.records;
            }
            if let Some(category) = bucket.category_cost_usd {
                usage.category.input += category.input;
                usage.category.cache_read += category.cache_read;
                usage.category.cache_write += category.cache_write;
                usage.category.output += category.output;
            }
            usage.speed.fast += bucket.fast_cost_usd.unwrap_or(0.);
            usage.speed.ultrafast += bucket.ultrafast_cost_usd.unwrap_or(0.);
            usage.speed.premium += bucket.speed_premium_usd.unwrap_or(0.);

            let provider = providers[bucket.provider.index()].get_or_insert_with(|| totals(bucket.provider));
            provider.cost += bucket.cost_usd;
            provider.tokens += tokens;
            provider.records += bucket.records;

            let model = models.entry((bucket.provider, bucket.model.clone())).or_insert_with(|| ModelTotals {
                provider: bucket.provider,
                model: bucket.model.clone(),
                cost: 0.,
                tokens: 0.,
                types: Tokens::default(),
                records: 0,
                unpriced_records: 0,
                unpriced_tokens: 0.,
                cost_share: 0.,
                token_share: 0.,
            });
            model.cost += bucket.cost_usd;
            model.tokens += tokens;
            model.types.add(&bucket.totals);
            model.records += bucket.records;
            model.unpriced_records += bucket.unpriced_records;
            match bucket.unpriced_tokens {
                Some(unpriced) => model.unpriced_tokens += unpriced as f64,
                None if bucket.records > 0 => {
                    model.unpriced_tokens += tokens * bucket.unpriced_records as f64 / bucket.records as f64;
                }
                None => {}
            }

            let day = daily.entry(bucket.day.clone()).or_insert_with(|| PeriodTotals::empty(bucket.day.clone()));
            day.total.add(bucket);
            day.providers[bucket.provider.index()].add(bucket);
            if let Some(start) = &bucket.hour_start {
                let hour = hourly.entry(start.clone()).or_insert_with(|| PeriodTotals::empty(start.clone()));
                hour.total.add(bucket);
                hour.providers[bucket.provider.index()].add(bucket);
            }
        }

        usage.tokens = usage.types.uncached_input_tokens as f64
            + usage.types.cached_input_tokens as f64
            + usage.types.cache_creation_tokens as f64
            + usage.types.output_tokens as f64;
        let share = |part: f64, whole: f64| if whole == 0. { 0. } else { part / whole };
        usage.providers = providers.into_iter().flatten().collect();
        for provider in &mut usage.providers {
            provider.cost_share = share(provider.cost, usage.cost);
            provider.token_share = share(provider.tokens, usage.tokens);
        }
        // Stable, so equal costs keep T3 Code's order of providers.
        usage.providers.sort_by(|a, b| b.cost.total_cmp(&a.cost));
        usage.models = models.into_values().collect();
        for model in &mut usage.models {
            model.cost_share = share(model.cost, usage.cost);
            model.token_share = share(model.tokens, usage.tokens);
        }
        usage.models.sort_by(|a, b| {
            b.cost.total_cmp(&a.cost).then(b.tokens.total_cmp(&a.tokens)).then_with(|| a.model.cmp(&b.model))
        });
        usage.daily = daily.into_values().collect();
        usage.daily.sort_by(|a, b| a.key.cmp(&b.key));
        usage.hourly = hourly.into_values().collect();
        usage.hourly.sort_by(|a, b| a.key.cmp(&b.key));

        let records = usage.records as f64;
        usage.quality = CostQuality {
            provider_reported_share: share(provider_reported as f64, records),
            unpriced_share: share(unpriced as f64, records),
            model_priced_share: share(records - provider_reported as f64 - unpriced as f64, records),
            cache_savings: savings.amount,
            cache_savings_status: savings.status(),
        };
        let category = usage.category;
        usage.category.unsplit =
            (usage.cost - category.input - category.cache_read - category.cache_write - category.output).max(0.);
        usage.speed.standard = (usage.cost - usage.speed.fast - usage.speed.ultrafast).max(0.);
        usage
    }

    /// The providers that used anything, in T3 Code's order.
    pub fn active_providers(&self) -> Vec<Provider> {
        let mut active: Vec<Provider> = self
            .providers
            .iter()
            .filter(|provider| provider.tokens > 0. || provider.cost > 0.)
            .map(|provider| provider.provider)
            .collect();
        active.sort();
        active
    }

    pub fn provider(&self, provider: Provider) -> Option<&ProviderTotals> {
        self.providers.iter().find(|totals| totals.provider == provider)
    }
}

/// Names one folder, as T3 Code's `sourceIdentity` does: folders are one when their paths match,
/// or when the server knows them to be one folder read two ways.
struct Identity {
    parent: HashMap<String, String>,
}

impl Identity {
    fn new<'a>(fingerprints: impl Iterator<Item = &'a Fingerprint>) -> Self {
        let mut identity = Self { parent: HashMap::new() };
        for fingerprint in fingerprints {
            let Some(physical) = &fingerprint.physical_source_id else { continue };
            let legacy = identity.find(&key(fingerprint));
            let physical = identity.find(&format!("\0{:?}\0{physical}", fingerprint.provider));
            if legacy != physical {
                identity.parent.insert(legacy, physical);
            }
        }
        identity
    }

    fn find(&self, key: &str) -> String {
        let mut key = key.to_owned();
        while let Some(next) = self.parent.get(&key) {
            if *next == key {
                break;
            }
            key = next.clone();
        }
        key
    }

    fn of(&self, fingerprint: &Fingerprint) -> String {
        self.find(&key(fingerprint))
    }
}

fn key(fingerprint: &Fingerprint) -> String {
    format!(
        "{} {:?} {} {}",
        fingerprint.host_id, fingerprint.provider, fingerprint.resolved_home_path, fingerprint.volume_id
    )
}

/// What reading cached input saved, and whether every record's rate is known.
#[derive(Default)]
struct Savings {
    records: bool,
    priced: bool,
    unknown: bool,
    amount: f64,
}

impl Savings {
    fn add(&mut self, bucket: &Bucket) {
        self.records |= bucket.records > 0;
        let cached = bucket.totals.cached_input_tokens;
        if cached == 0 {
            return;
        }
        self.amount += bucket.cache_savings_usd;
        if let Some(priced) = bucket.priced_cached_input_tokens {
            self.priced |= priced > 0;
            self.unknown |= priced < cached;
            return;
        }
        // Older summaries price savings only for records split by kind, so other cost is unknown.
        let known = bucket.unpriced_records == 0
            && match bucket.category_cost_usd {
                None => bucket.cost_source.as_deref() == Some("modelPriced"),
                Some(category) => {
                    bucket.cost_usd - (category.input + category.cache_read + category.cache_write + category.output)
                        < 1e-5
                }
            };
        self.priced |= known || bucket.cache_savings_usd != 0.;
        self.unknown |= !known;
    }

    fn status(&self) -> SavingsStatus {
        if !self.records {
            SavingsStatus::Unavailable
        } else if !self.unknown {
            SavingsStatus::Complete
        } else if self.priced {
            SavingsStatus::Partial
        } else {
            SavingsStatus::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> Summary {
        Summary::parse(
            r#"{"contractVersion":6,"buckets":[
                {"day":"2026-12-30","provider":"claude","model":"opus","sourcePath":"/home/a/.claude","totals":{"uncachedInputTokens":100,"cachedInputTokens":900,"cacheCreationTokens":0,"outputTokens":50,"reasoningTokens":20},"costUsd":2,"cacheSavingsUsd":0.5,"pricedCachedInputTokens":900,"categoryCostUsd":{"input":0.5,"cacheRead":0.5,"cacheWrite":0,"output":0.5},"costSource":"modelPriced","records":4,"unpricedRecords":0,"sessions":1},
                {"day":"2026-12-31","provider":"claude","model":"opus","sourcePath":"/home/a/.claude","totals":{"uncachedInputTokens":10,"cachedInputTokens":0,"cacheCreationTokens":0,"outputTokens":10,"reasoningTokens":0},"costUsd":1,"records":1,"unpricedRecords":0,"sessions":1},
                {"day":"2026-12-31","provider":"claude","model":"opus","sourcePath":"/mnt/copy/.claude","totals":{"uncachedInputTokens":10,"cachedInputTokens":0,"cacheCreationTokens":0,"outputTokens":10,"reasoningTokens":0},"costUsd":1,"records":1,"unpricedRecords":0,"sessions":1},
                {"day":"2026-12-31","provider":"codex","model":"gpt-5","totals":{"uncachedInputTokens":1000,"cachedInputTokens":0,"cacheCreationTokens":0,"outputTokens":0,"reasoningTokens":0},"costUsd":0,"records":2,"unpricedRecords":2,"sessions":1}
            ],"sources":[
                {"fingerprint":{"hostId":"h","provider":"claude","resolvedHomePath":"/home/a/.claude","volumeId":"1","physicalSourceId":"p"},"status":"ok","distinctSessions":3},
                {"fingerprint":{"hostId":"h","provider":"claude","resolvedHomePath":"/mnt/copy/.claude","volumeId":"2","physicalSourceId":"p"},"status":"partial","distinctSessions":3},
                {"fingerprint":{"hostId":"h","provider":"codex","resolvedHomePath":"/home/a/.codex","volumeId":"1"},"status":"ok","distinctSessions":2}
            ]}"#,
        )
        .unwrap()
    }

    #[test]
    fn one_folder_read_twice_counts_once() {
        let usage = Usage::of(&summary(), &[]);
        assert_eq!(usage.cost, 3.);
        assert_eq!(usage.tokens, 1000. + 1050. + 20.);
        assert_eq!(usage.sessions, 5);
        assert_eq!(usage.providers.iter().map(|p| p.provider).collect::<Vec<_>>(), [Provider::Claude, Provider::Codex]);
        assert_eq!(usage.provider(Provider::Claude).unwrap().sessions, 3);
        assert_eq!(usage.daily.len(), 2);
        assert_eq!(usage.daily[1].of(Provider::Codex).tokens, 1000.);
        assert_eq!(usage.quality.unpriced_share, 2. / 7.);
        assert_eq!(usage.quality.cache_savings_status, SavingsStatus::Complete);
        assert!((usage.category.unsplit - 1.5).abs() < 1e-9);
        assert!(usage.models.iter().any(|model| model.is_cost_unknown() && model.unpriced_tokens == 1000.));
    }

    #[test]
    fn hidden_providers_are_left_out() {
        let usage = Usage::of(&summary(), &[Provider::Claude]);
        assert_eq!(usage.cost, 0.);
        assert_eq!(usage.tokens, 1000.);
        assert_eq!(usage.active_providers(), [Provider::Codex]);
        // Nothing was read from a cache, so nothing is missing from the savings.
        assert_eq!(usage.quality.cache_savings_status, SavingsStatus::Complete);
    }
}
