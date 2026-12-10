//! Integer money arithmetic.
//!
//! Prices are micro-USD per million tokens, so a single request typically
//! costs a fraction of a micro-USD. Rounding is therefore part of the
//! contract, not an implementation detail:
//!
//! * every component is summed in `i128`, never rounded on its own;
//! * the sum is divided by one million once, **half away from zero**;
//! * the result is clamped to `i64::MAX`, and negative inputs count as zero.
//!
//! One rounding per request keeps the error bounded at 0.5 micro-USD
//! (1 USD = 1_000_000 micro-USD) regardless of how many components a price
//! table carries, and makes the same inputs produce the same bill every time.

pub const MICRO_PER_USD: i64 = 1_000_000;
pub const TOKENS_PER_MTOK: i64 = 1_000_000;

/// Price card for one model, in micro-USD per million tokens.
///
/// `cached_input` falls back to the input price when unset (a provider that
/// does not discount cache reads). `reasoning` falls back to the output price
/// when unset, so thinking tokens are never free by accident.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenPrices {
    pub input_micro_per_mtok: i64,
    pub output_micro_per_mtok: i64,
    pub cached_input_micro_per_mtok: Option<i64>,
    pub reasoning_micro_per_mtok: Option<i64>,
}

impl TokenPrices {
    pub fn is_free(&self) -> bool {
        self.input_micro_per_mtok <= 0
            && self.output_micro_per_mtok <= 0
            && self.cached_input_micro_per_mtok.unwrap_or(0) <= 0
            && self.reasoning_micro_per_mtok.unwrap_or(0) <= 0
    }
}

/// Token counts for one request. Negative values are treated as zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenCounts {
    pub prompt: i64,
    pub cached: i64,
    pub completion: i64,
    pub reasoning: i64,
}

/// Cost of one request in micro-USD.
pub fn cost_micro_usd(counts: TokenCounts, prices: TokenPrices) -> i64 {
    if prices.is_free() {
        return 0;
    }
    let prompt = counts.prompt.max(0);
    let cached = counts.cached.max(0).min(prompt);
    let billable_input = prompt - cached;
    let completion = counts.completion.max(0);
    let reasoning = if prices.reasoning_micro_per_mtok.is_some() {
        counts.reasoning.max(0).min(completion)
    } else {
        0
    };
    let billable_output = completion - reasoning;
    let cached_price = prices
        .cached_input_micro_per_mtok
        .unwrap_or(prices.input_micro_per_mtok)
        .max(0);
    let reasoning_price = prices
        .reasoning_micro_per_mtok
        .unwrap_or(prices.output_micro_per_mtok)
        .max(0);
    let total: i128 = i128::from(billable_input) * i128::from(prices.input_micro_per_mtok.max(0))
        + i128::from(cached) * i128::from(cached_price)
        + i128::from(billable_output) * i128::from(prices.output_micro_per_mtok.max(0))
        + i128::from(reasoning) * i128::from(reasoning_price);
    let denominator = i128::from(TOKENS_PER_MTOK);
    let rounded = (total + denominator / 2) / denominator;
    i64::try_from(rounded).unwrap_or(i64::MAX)
}

/// Formats micro-USD as a USD string with six decimals (`1234` -> `0.001234`).
pub fn format_usd(micro: i64) -> String {
    let micro = micro.max(0);
    format!("{}.{:06}", micro / MICRO_PER_USD, micro % MICRO_PER_USD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prices(input: i64, output: i64) -> TokenPrices {
        TokenPrices {
            input_micro_per_mtok: input,
            output_micro_per_mtok: output,
            ..Default::default()
        }
    }

    #[test]
    fn zero_tokens_cost_nothing() {
        let p = prices(2_500_000, 10_000_000);
        assert_eq!(cost_micro_usd(TokenCounts::default(), p), 0);
    }

    #[test]
    fn one_million_tokens_costs_one_price_unit() {
        let p = prices(2_500_000, 0);
        assert_eq!(
            cost_micro_usd(
                TokenCounts {
                    prompt: TOKENS_PER_MTOK,
                    ..Default::default()
                },
                p
            ),
            2_500_000
        );
    }

    #[test]
    fn rounds_the_total_half_away_from_zero() {
        // 1 token at 0.4 micro-USD rounds down; 3 tokens at 0.5 rounds up.
        assert_eq!(
            cost_micro_usd(
                TokenCounts {
                    prompt: 1,
                    ..Default::default()
                },
                prices(400_000, 0)
            ),
            0
        );
        assert_eq!(
            cost_micro_usd(
                TokenCounts {
                    prompt: 3,
                    ..Default::default()
                },
                prices(500_000, 0)
            ),
            2
        );
    }

    #[test]
    fn components_are_summed_before_rounding() {
        // 1 input token at 0.4 + 1 output token at 0.4 = 0.8, rounds to 1.
        // Rounding each component first would wrongly yield 0.
        let counts = TokenCounts {
            prompt: 1,
            completion: 1,
            ..Default::default()
        };
        assert_eq!(cost_micro_usd(counts, prices(400_000, 400_000)), 1);
    }

    #[test]
    fn cached_tokens_are_not_billed_as_input() {
        let counts = TokenCounts {
            prompt: 1_000_000,
            cached: 1_000_000,
            ..Default::default()
        };
        let mut p = prices(3_000_000, 0);
        assert_eq!(cost_micro_usd(counts, p), 3_000_000);
        p.cached_input_micro_per_mtok = Some(300_000);
        assert_eq!(cost_micro_usd(counts, p), 300_000);
    }

    #[test]
    fn cached_count_cannot_exceed_prompt() {
        let counts = TokenCounts {
            prompt: 100,
            cached: 1_000,
            ..Default::default()
        };
        let p = TokenPrices {
            input_micro_per_mtok: 1_000_000,
            cached_input_micro_per_mtok: Some(0),
            ..Default::default()
        };
        assert_eq!(cost_micro_usd(counts, p), 0);
    }

    #[test]
    fn reasoning_tokens_bill_at_the_output_price_when_unpriced() {
        let counts = TokenCounts {
            completion: 1_000_000,
            reasoning: 1_000_000,
            ..Default::default()
        };
        assert_eq!(cost_micro_usd(counts, prices(0, 10_000_000)), 10_000_000);
    }

    #[test]
    fn reasoning_tokens_bill_at_their_own_price_when_set() {
        let counts = TokenCounts {
            completion: 1_000_000,
            reasoning: 1_000_000,
            ..Default::default()
        };
        let p = TokenPrices {
            output_micro_per_mtok: 10_000_000,
            reasoning_micro_per_mtok: Some(55_000_000),
            ..Default::default()
        };
        assert_eq!(cost_micro_usd(counts, p), 55_000_000);
    }

    #[test]
    fn reasoning_is_a_slice_of_completion_not_extra() {
        let counts = TokenCounts {
            completion: 1_000_000,
            reasoning: 400_000,
            ..Default::default()
        };
        let p = TokenPrices {
            output_micro_per_mtok: 10_000_000,
            reasoning_micro_per_mtok: Some(20_000_000),
            ..Default::default()
        };
        // 600k * 10 + 400k * 20 = 14 micro-USD, not 24.
        assert_eq!(cost_micro_usd(counts, p), 14_000_000);
    }

    #[test]
    fn negative_inputs_are_floored_at_zero() {
        let counts = TokenCounts {
            prompt: -5,
            completion: -5,
            ..Default::default()
        };
        assert_eq!(cost_micro_usd(counts, prices(1_000_000, 1_000_000)), 0);
    }

    #[test]
    fn absurd_prices_saturate_instead_of_wrapping() {
        let counts = TokenCounts {
            prompt: i64::MAX,
            ..Default::default()
        };
        let p = prices(i64::MAX, 0);
        assert_eq!(cost_micro_usd(counts, p), i64::MAX);
    }

    #[test]
    fn usd_formatting_keeps_six_decimals() {
        assert_eq!(format_usd(1), "0.000001");
        assert_eq!(format_usd(1_234_567), "1.234567");
        assert_eq!(format_usd(0), "0.000000");
    }
}
