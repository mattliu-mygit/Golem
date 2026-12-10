//! Hill-climb scoring: each arm against the base arm on one metric, with a seeded percentile
//! bootstrap over items (the method of the voice hill-climb's `score6.py`), plus the verdict
//! sentence and the accept rule; and the measures a result's leaderboard ranks scorers by: a
//! bootstrap range for any mean or other statistic over items, how many strictly ordered pairs a
//! scorer orders right, Kendall's tau-b, Pearson's correlation, and a weighted kappa. Pure
//! computation; the same rows and seed give the same result.

use std::collections::BTreeMap;

/// One arm's answer to one item, with each judge's scores by metric.
#[derive(Debug, Clone, PartialEq)]
pub struct JudgedAnswer {
    pub item: String,
    pub source: String,
    pub arm: String,
    /// One map per judge, from metric to score.
    pub scores: Vec<BTreeMap<String, f64>>,
}

/// Which side of zero an arm's 95% range for its difference from the base lies on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clears {
    /// The whole range is above zero.
    Up,
    /// The whole range is below zero.
    Down,
    /// The range contains zero.
    None,
}

/// One arm against the base, over the items both have.
#[derive(Debug, Clone, PartialEq)]
pub struct ArmDiff {
    pub arm: String,
    /// Items both this arm and the base have scores for.
    pub n: usize,
    /// This arm's mean score on those items.
    pub mean: f64,
    /// Mean of this arm's score minus the base's, per item.
    pub delta: f64,
    /// 95% bootstrap range of `delta`.
    pub lo: f64,
    pub hi: f64,
    pub clears: Clears,
}

/// Every arm against the base on one metric, overall and per item source. Arms with no item
/// in common with the base are left out, as are sources where no arm has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub metric: String,
    pub base: String,
    /// In the order the arms first appear in the rows.
    pub arms: Vec<ArmDiff>,
    /// In the order the sources first appear in the rows.
    pub by_source: Vec<(String, Vec<ArmDiff>)>,
}

/// Compares every arm with `base` on `metric`. An item's score for an arm is the mean over the
/// judges that scored `metric`; an item counts for an arm only when the base has it too. The
/// range is the 2.5th to 97.5th percentile of `resamples` bootstrap means of the per-item
/// differences, drawn from a generator seeded with `seed`.
pub fn compare(
    rows: &[JudgedAnswer],
    base: &str,
    metric: &str,
    resamples: usize,
    seed: u64,
) -> Comparison {
    let mut arms: Vec<&str> = Vec::new();
    let mut sources: Vec<&str> = Vec::new();
    // item -> (its source, arm -> every judge's score for the metric)
    let mut judged: BTreeMap<&str, (&str, BTreeMap<&str, Vec<f64>>)> = BTreeMap::new();
    for row in rows {
        if row.arm != base && !arms.contains(&row.arm.as_str()) {
            arms.push(row.arm.as_str());
        }
        let entry = judged
            .entry(row.item.as_str())
            .or_insert_with(|| (row.source.as_str(), BTreeMap::new()));
        if !sources.contains(&entry.0) {
            sources.push(entry.0);
        }
        let judges = entry.1.entry(row.arm.as_str()).or_default();
        for judge in &row.scores {
            if let Some(&score) = judge.get(metric).filter(|score| score.is_finite()) {
                judges.push(score);
            }
        }
    }
    let scores: Scores = judged
        .into_iter()
        .map(|(item, (source, by_arm))| {
            let means: BTreeMap<&str, f64> = by_arm
                .into_iter()
                .filter(|(_, judges)| !judges.is_empty())
                .map(|(arm, judges)| (arm, mean(&judges)))
                .collect();
            (item, (source, means))
        })
        .collect();
    let mut by_source = Vec::new();
    for &source in &sources {
        let group = diffs(&scores, &arms, base, Some(source), resamples, seed);
        if !group.is_empty() {
            by_source.push((source.to_string(), group));
        }
    }
    Comparison {
        metric: metric.to_string(),
        base: base.to_string(),
        arms: diffs(&scores, &arms, base, None, resamples, seed),
        by_source,
    }
}

/// One line per arm, such as
/// `labeled vs base: +0.15 (95% range −0.01 to +0.31), within noise`.
pub fn verdict(c: &Comparison) -> String {
    if c.arms.is_empty() {
        return format!("no arm shares an item with {}", c.base);
    }
    c.arms
        .iter()
        .map(|d| {
            let state = match d.clears {
                Clears::Up => format!("beats {}", c.base),
                Clears::Down => format!("worse than {}", c.base),
                Clears::None => "within noise".to_string(),
            };
            format!(
                "{} vs {}: {} (95% range {} to {}), {state}",
                d.arm,
                c.base,
                signed(d.delta),
                signed(d.lo),
                signed(d.hi),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An arm is accepted when its whole range is above zero and its gain is at least `min_gain`.
pub fn accepts(d: &ArmDiff, min_gain: f64) -> bool {
    d.lo > 0.0 && d.delta >= min_gain
}

/// item -> (its source, arm -> mean over judges)
type Scores<'a> = BTreeMap<&'a str, (&'a str, BTreeMap<&'a str, f64>)>;

fn diffs(
    scores: &Scores<'_>,
    arms: &[&str],
    base: &str,
    source: Option<&str>,
    resamples: usize,
    seed: u64,
) -> Vec<ArmDiff> {
    let mut out = Vec::new();
    for &arm in arms {
        let mut pairs = Vec::new();
        for (item_source, by_arm) in scores.values() {
            if source.is_some_and(|s| s != *item_source) {
                continue;
            }
            if let (Some(a), Some(b)) = (by_arm.get(arm), by_arm.get(base)) {
                pairs.push((*a, *b));
            }
        }
        if let Some(d) = arm_diff(arm, &pairs, resamples, seed) {
            out.push(d);
        }
    }
    out
}

/// `pairs` holds (arm score, base score) per item; `None` when there are none.
fn arm_diff(arm: &str, pairs: &[(f64, f64)], resamples: usize, seed: u64) -> Option<ArmDiff> {
    if pairs.is_empty() {
        return None;
    }
    let n = pairs.len();
    let differences: Vec<f64> = pairs.iter().map(|(a, b)| a - b).collect();
    let delta = mean(&differences);
    let (lo, hi) = bootstrap_mean(&differences, resamples, seed);
    let clears = if lo > 0.0 {
        Clears::Up
    } else if hi < 0.0 {
        Clears::Down
    } else {
        Clears::None
    };
    Some(ArmDiff {
        arm: arm.to_string(),
        n,
        mean: pairs.iter().map(|(a, _)| a).sum::<f64>() / n as f64,
        delta,
        lo,
        hi,
        clears,
    })
}

/// The 95% range of the mean of `values`: the 2.5th to 97.5th percentile of `resamples`
/// bootstrap means, drawn from a generator seeded with `seed`; the mean itself with no
/// resamples. `values` must not be empty.
pub fn bootstrap_mean(values: &[f64], resamples: usize, seed: u64) -> (f64, f64) {
    let n = values.len();
    if resamples == 0 {
        let point = mean(values);
        return (point, point);
    }
    let mut rng = SplitMix64(seed);
    let mut means: Vec<f64> = (0..resamples)
        .map(|_| (0..n).map(|_| values[rng.below(n)]).sum::<f64>() / n as f64)
        .collect();
    means.sort_by(f64::total_cmp);
    let (low, high) = bound_indices(resamples);
    (means[low], means[high])
}

/// How one scorer orders the pairs of answers a reference orders strictly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PairCounts {
    /// Pairs the scorer orders the same way as the reference.
    pub right: usize,
    /// Pairs the scorer scores the same.
    pub ties: usize,
    /// Pairs the scorer orders the other way.
    pub wrong: usize,
}

impl PairCounts {
    pub fn total(&self) -> usize {
        self.right + self.ties + self.wrong
    }
}

/// Counts, over every pair of `(score, reference)` points, how the scores order the pairs the
/// reference orders strictly (higher is better in both). Pairs the reference ties are skipped;
/// a pair the scores tie is not right.
pub fn pair_order(points: &[(f64, f64)]) -> PairCounts {
    let mut counts = PairCounts::default();
    for (i, (score_a, reference_a)) in points.iter().enumerate() {
        for (score_b, reference_b) in &points[i + 1..] {
            let reference = reference_a.total_cmp(reference_b);
            if reference.is_eq() {
                continue;
            }
            match score_a.total_cmp(score_b) {
                order if order.is_eq() => counts.ties += 1,
                order if order == reference => counts.right += 1,
                _ => counts.wrong += 1,
            }
        }
    }
    counts
}

/// Kendall's tau-b between the scores and the reference of `points`, which corrects for ties on
/// either side; `None` when either side ties every pair, as with fewer than two points.
pub fn kendall_tau_b(points: &[(f64, f64)]) -> Option<f64> {
    let (mut concordant, mut discordant) = (0_i64, 0_i64);
    let (mut tied_scores, mut tied_reference, mut pairs) = (0_i64, 0_i64, 0_i64);
    for (i, (score_a, reference_a)) in points.iter().enumerate() {
        for (score_b, reference_b) in &points[i + 1..] {
            pairs += 1;
            let scores = score_a.total_cmp(score_b);
            let reference = reference_a.total_cmp(reference_b);
            if scores.is_eq() {
                tied_scores += 1;
            }
            if reference.is_eq() {
                tied_reference += 1;
            }
            if scores.is_ne() && reference.is_ne() {
                if scores == reference {
                    concordant += 1;
                } else {
                    discordant += 1;
                }
            }
        }
    }
    let denominator = (((pairs - tied_scores) * (pairs - tied_reference)) as f64).sqrt();
    (denominator > 0.0).then(|| (concordant - discordant) as f64 / denominator)
}

/// The 95% range of a statistic over items that isn't a mean, such as a correlation over every
/// item's points: the 2.5th to 97.5th percentile of `stat` on `resamples` bootstrap draws of `n`
/// item indices, from a generator seeded with `seed`. Draws where `stat` is undefined are
/// skipped; `None` when it is undefined on every draw.
pub fn bootstrap_items(
    n: usize,
    resamples: usize,
    seed: u64,
    stat: impl Fn(&[usize]) -> Option<f64>,
) -> Option<(f64, f64)> {
    if n == 0 {
        return None;
    }
    let mut rng = SplitMix64(seed);
    let mut draw = vec![0; n];
    let mut values: Vec<f64> = (0..resamples)
        .filter_map(|_| {
            for slot in &mut draw {
                *slot = rng.below(n);
            }
            stat(&draw)
        })
        .collect();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let (low, high) = bound_indices(values.len());
    Some((values[low], values[high]))
}

/// Pearson's correlation between the two sides of `points`; `None` when either side is constant,
/// as with fewer than two points.
pub fn pearson(points: &[(f64, f64)]) -> Option<f64> {
    let n = points.len() as f64;
    let (mean_x, mean_y) = (
        points.iter().map(|p| p.0).sum::<f64>() / n,
        points.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for (x, y) in points {
        xy += (x - mean_x) * (y - mean_y);
        xx += (x - mean_x).powi(2);
        yy += (y - mean_y).powi(2);
    }
    (xx > 0.0 && yy > 0.0).then(|| xy / (xx * yy).sqrt())
}

/// Quadratic-weighted kappa between two raters' scores of the same answers: 1 minus their mean
/// squared difference over the mean squared difference of every score of one with every score
/// of the other, which is what chance pairing would give. For integer scores it equals Cohen's
/// weighted kappa with quadratic weights; it also takes averaged, non-integer scores. `None`
/// when chance pairing never differs, as when both score everything the same.
pub fn quadratic_kappa(points: &[(f64, f64)]) -> Option<f64> {
    let n = points.len() as f64;
    let observed = points.iter().map(|(a, b)| (a - b).powi(2)).sum::<f64>() / n;
    let chance = points
        .iter()
        .flat_map(|(a, _)| points.iter().map(move |(_, b)| (a - b).powi(2)))
        .sum::<f64>()
        / (n * n);
    (chance > 0.0).then(|| 1.0 - observed / chance)
}

/// Indices of the 2.5th and 97.5th percentiles in `resamples` sorted means; for 4,000 these are
/// `score6.py`'s 100 and 3,900.
fn bound_indices(resamples: usize) -> (usize, usize) {
    (resamples / 40, (resamples * 39 / 40).min(resamples - 1))
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// `+0.15`, `−0.01`: two decimals, always signed, with a true minus sign.
fn signed(x: f64) -> String {
    format!("{x:+.2}").replacen('-', "\u{2212}", 1)
}

/// SplitMix64, a small seeded generator; enough for resampling, and it keeps results repeatable
/// without a dependency.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A uniform index below `n` (multiply-shift; its bias is negligible for item counts).
    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pearson_and_kappa_tell_correlation_from_agreement() {
        // One scorer is the other plus a point: perfectly correlated, but never equal.
        let shifted = [(1.0, 2.0), (2.0, 3.0), (3.0, 4.0), (4.0, 5.0)];
        assert!((pearson(&shifted).unwrap() - 1.0).abs() < 1e-12);
        let kappa = quadratic_kappa(&shifted).unwrap();
        // Observed mean squared difference 1; chance, (a - b)^2 over all 16 pairs, averages
        // var(a) + var(b) + (mean gap)^2 = 1.25 + 1.25 + 1 = 3.5.
        assert!((kappa - (1.0 - 1.0 / 3.5)).abs() < 1e-12, "{kappa}");
        let same = [(1.0, 1.0), (3.0, 3.0), (5.0, 5.0)];
        assert_eq!(quadratic_kappa(&same), Some(1.0));
        assert_eq!(pearson(&[(1.0, 2.0), (1.0, 3.0)]), None);
        assert_eq!(quadratic_kappa(&[(3.0, 3.0), (3.0, 3.0)]), None);
    }

    #[test]
    fn bootstrap_items_skips_undefined_draws_and_repeats_with_its_seed() {
        let values = [1.0, 2.0, 3.0, 4.0];
        let mean_of = |draw: &[usize]| Some(draw.iter().map(|&i| values[i]).sum::<f64>() / 4.0);
        assert_eq!(
            bootstrap_items(4, 4000, 0, mean_of),
            Some(bootstrap_mean(&values, 4000, 0))
        );
        assert_eq!(bootstrap_items(4, 100, 0, |_| None), None);
        assert_eq!(bootstrap_items(0, 100, 0, mean_of), None);
    }

    const METRIC: &str = "reasoning";

    fn judges(scores: &[f64]) -> Vec<BTreeMap<String, f64>> {
        scores
            .iter()
            .map(|score| BTreeMap::from([(METRIC.to_string(), *score)]))
            .collect()
    }

    fn row(item: &str, source: &str, arm: &str, scores: &[f64]) -> JudgedAnswer {
        JudgedAnswer {
            item: item.to_string(),
            source: source.to_string(),
            arm: arm.to_string(),
            scores: judges(scores),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    fn only_arm(c: &Comparison) -> &ArmDiff {
        assert_eq!(c.arms.len(), 1, "{c:?}");
        &c.arms[0]
    }

    #[test]
    fn averages_judges_per_item_and_differences_with_the_base() {
        let rows = [
            row("i1", "slack", "base", &[3.0, 5.0]),
            row("i2", "slack", "base", &[2.0]),
            row("i3", "slack", "base", &[3.0]),
            row("i1", "slack", "a", &[5.0, 5.0]),
            row("i2", "slack", "a", &[3.0]),
            row("i3", "slack", "a", &[3.0]),
        ];
        let c = compare(&rows, "base", METRIC, 4000, 0);
        assert_eq!((c.metric.as_str(), c.base.as_str()), (METRIC, "base"));
        let d = only_arm(&c);
        // Differences per item: 5 - 4, 3 - 2, 3 - 3.
        assert_eq!((d.arm.as_str(), d.n), ("a", 3));
        assert!(close(d.mean, 11.0 / 3.0), "{d:?}");
        assert!(close(d.delta, 2.0 / 3.0), "{d:?}");
        assert!(d.lo >= 0.0 && d.lo <= d.delta, "{d:?}");
        assert!(d.delta <= d.hi && d.hi <= 1.0, "{d:?}");
    }

    #[test]
    fn a_constant_gain_has_a_zero_width_range_and_clears_up() {
        let rows = [
            row("i1", "s", "base", &[2.0]),
            row("i2", "s", "base", &[3.0]),
            row("i1", "s", "a", &[2.5]),
            row("i2", "s", "a", &[3.5]),
        ];
        let c = compare(&rows, "base", METRIC, 1000, 3);
        let d = only_arm(&c);
        assert_eq!((d.delta, d.lo, d.hi), (0.5, 0.5, 0.5));
        assert_eq!(d.clears, Clears::Up);
    }

    #[test]
    fn a_constant_loss_clears_down() {
        let rows = [
            row("i1", "s", "base", &[2.0]),
            row("i2", "s", "base", &[3.0]),
            row("i1", "s", "a", &[1.0]),
            row("i2", "s", "a", &[2.0]),
        ];
        let d = compare(&rows, "base", METRIC, 1000, 3).arms[0].clone();
        assert_eq!((d.delta, d.lo, d.hi), (-1.0, -1.0, -1.0));
        assert_eq!(d.clears, Clears::Down);
    }

    #[test]
    fn opposite_differences_are_within_noise() {
        let rows = [
            row("i1", "s", "base", &[3.0]),
            row("i2", "s", "base", &[3.0]),
            row("i1", "s", "a", &[4.0]),
            row("i2", "s", "a", &[2.0]),
        ];
        let c = compare(&rows, "base", METRIC, 4000, 0);
        let d = only_arm(&c);
        // Each resample's mean is -1, 0, or +1 with chances 1/4, 1/2, 1/4.
        assert_eq!((d.delta, d.lo, d.hi), (0.0, -1.0, 1.0));
        assert_eq!(d.clears, Clears::None);
    }

    #[test]
    fn items_missing_an_arm_are_dropped_from_that_pair() {
        let rows = [
            row("i1", "s", "base", &[2.0]),
            row("i2", "s", "base", &[4.0]),
            row("i4", "s", "base", &[1.0]),
            row("i1", "s", "a", &[3.0]),
            row("i2", "s", "a", &[4.0]),
            row("i3", "s", "a", &[100.0]),
        ];
        let c = compare(&rows, "base", METRIC, 500, 0);
        let d = only_arm(&c);
        assert_eq!(d.n, 2);
        assert!(close(d.mean, 3.5) && close(d.delta, 0.5), "{d:?}");
    }

    #[test]
    fn judges_without_the_metric_are_skipped_and_an_answer_with_none_is_missing() {
        let other = |score: f64| BTreeMap::from([("wording".to_string(), score)]);
        let mut base_i1 = row("i1", "s", "base", &[4.0]);
        base_i1.scores.push(other(1.0));
        let mut a_i2 = row("i2", "s", "a", &[]);
        a_i2.scores.push(other(5.0));
        let rows = [
            base_i1,
            row("i1", "s", "a", &[5.0]),
            row("i2", "s", "base", &[3.0]),
            a_i2,
        ];
        let c = compare(&rows, "base", METRIC, 500, 0);
        let d = only_arm(&c);
        assert_eq!((d.n, d.delta), (1, 1.0));
    }

    #[test]
    fn the_same_seed_repeats_and_another_seed_differs() {
        let differences = [
            0.1, -0.3, 0.7, 0.2, -0.5, 1.1, 0.4, -0.2, 0.9, 0.05, -0.8, 0.6,
        ];
        let rows: Vec<JudgedAnswer> = differences
            .iter()
            .enumerate()
            .flat_map(|(i, difference)| {
                let item = format!("i{i}");
                [
                    row(&item, "s", "base", &[3.0]),
                    row(&item, "s", "a", &[3.0 + *difference]),
                ]
            })
            .collect();
        let first = compare(&rows, "base", METRIC, 500, 7);
        assert_eq!(first, compare(&rows, "base", METRIC, 500, 7));
        let other = compare(&rows, "base", METRIC, 500, 8);
        assert_eq!(first.arms[0].delta, other.arms[0].delta);
        assert_ne!(
            (first.arms[0].lo, first.arms[0].hi),
            (other.arms[0].lo, other.arms[0].hi)
        );
    }

    #[test]
    fn arms_keep_their_first_order_and_leave_out_the_base() {
        let rows = [
            row("i1", "s", "z", &[1.0]),
            row("i1", "s", "base", &[1.0]),
            row("i1", "s", "a", &[1.0]),
            row("i1", "s", "lonely", &[]),
        ];
        let c = compare(&rows, "base", METRIC, 100, 0);
        let arms: Vec<&str> = c.arms.iter().map(|d| d.arm.as_str()).collect();
        assert_eq!(arms, ["z", "a"]);
    }

    #[test]
    fn by_source_groups_items_by_their_source() {
        let rows = [
            row("i1", "slack", "base", &[2.0]),
            row("i1", "slack", "a", &[3.0]),
            row("i2", "github", "base", &[2.0]),
            row("i2", "github", "a", &[1.0]),
            row("i3", "slack", "base", &[2.0]),
            row("i3", "slack", "a", &[4.0]),
            row("i4", "agent", "a", &[4.0]),
        ];
        let c = compare(&rows, "base", METRIC, 500, 0);
        assert_eq!(only_arm(&c).n, 3);
        let groups: Vec<(&str, usize, f64)> = c
            .by_source
            .iter()
            .map(|(source, diffs)| (source.as_str(), diffs[0].n, diffs[0].delta))
            .collect();
        assert_eq!(groups, [("slack", 2, 1.5), ("github", 1, -1.0)]);
    }

    #[test]
    fn zero_resamples_give_the_point_estimate() {
        let rows = [row("i1", "s", "base", &[2.0]), row("i1", "s", "a", &[3.0])];
        let d = compare(&rows, "base", METRIC, 0, 0).arms[0].clone();
        assert_eq!((d.lo, d.hi, d.clears), (1.0, 1.0, Clears::Up));
    }

    #[test]
    fn pair_order_skips_reference_ties_and_counts_score_ties_as_not_right() {
        // A ladder 3 = 3 > 2 > 1 (the first two tied) scored 5, 4, 4, 1: the reference orders
        // five of the six pairs; the scores tie the second 3 with the 2 and get the other four
        // right.
        let points = [(5.0, 3.0), (4.0, 3.0), (4.0, 2.0), (1.0, 1.0)];
        assert_eq!(
            pair_order(&points),
            PairCounts {
                right: 4,
                ties: 1,
                wrong: 0
            }
        );
        let reversed = [(1.0, 3.0), (2.0, 2.0), (3.0, 1.0)];
        assert_eq!(
            pair_order(&reversed),
            PairCounts {
                right: 0,
                ties: 0,
                wrong: 3
            }
        );
        assert_eq!(pair_order(&[(1.0, 2.0), (5.0, 2.0)]).total(), 0);
    }

    #[test]
    fn kendall_tau_b_corrects_for_ties_and_is_undefined_without_order() {
        let order = [(3.0, 3.0), (2.0, 2.0), (1.0, 1.0)];
        assert_eq!(kendall_tau_b(&order), Some(1.0));
        let reversed = [(1.0, 3.0), (2.0, 2.0), (3.0, 1.0)];
        assert_eq!(kendall_tau_b(&reversed), Some(-1.0));
        // Scores 5, 5, 3, 1 against a strict order 4 > 3 > 2 > 1: 5 concordant pairs, 1 tied
        // in the scores, so tau-b = 5 / sqrt((6 - 1) * 6).
        let tied = [(5.0, 4.0), (5.0, 3.0), (3.0, 2.0), (1.0, 1.0)];
        let tau = kendall_tau_b(&tied).unwrap();
        assert!(close(tau, 5.0 / 30.0_f64.sqrt()), "{tau}");
        assert_eq!(kendall_tau_b(&[(2.0, 1.0), (2.0, 2.0)]), None);
        assert_eq!(kendall_tau_b(&[(2.0, 1.0)]), None);
    }

    #[test]
    fn bootstrap_mean_of_a_constant_is_that_constant() {
        assert_eq!(bootstrap_mean(&[0.5, 0.5, 0.5], 1000, 0), (0.5, 0.5));
        assert_eq!(bootstrap_mean(&[0.0, 1.0], 0, 0), (0.5, 0.5));
    }

    #[test]
    fn bounds_match_score6_percentiles() {
        assert_eq!(bound_indices(4000), (100, 3900));
        assert_eq!(bound_indices(40), (1, 39));
        assert_eq!(bound_indices(1), (0, 0));
    }

    fn diff(arm: &str, delta: f64, lo: f64, hi: f64, clears: Clears) -> ArmDiff {
        ArmDiff {
            arm: arm.to_string(),
            n: 40,
            mean: 3.0,
            delta,
            lo,
            hi,
            clears,
        }
    }

    #[test]
    fn verdict_names_each_arm_its_range_and_whether_it_clears() {
        let c = Comparison {
            metric: METRIC.to_string(),
            base: "base".to_string(),
            arms: vec![
                diff("labeled", 0.15, -0.01, 0.31, Clears::None),
                diff("annot", 0.4, 0.2, 0.6, Clears::Up),
                diff("prior", -0.3, -0.5, -0.1, Clears::Down),
            ],
            by_source: vec![],
        };
        assert_eq!(
            verdict(&c),
            "labeled vs base: +0.15 (95% range −0.01 to +0.31), within noise\n\
             annot vs base: +0.40 (95% range +0.20 to +0.60), beats base\n\
             prior vs base: −0.30 (95% range −0.50 to −0.10), worse than base"
        );
    }

    #[test]
    fn verdict_says_when_no_arm_shares_an_item() {
        let c = compare(&[row("i1", "s", "a", &[1.0])], "base", METRIC, 100, 0);
        assert_eq!(verdict(&c), "no arm shares an item with base");
    }

    #[test]
    fn accepts_needs_the_range_above_zero_and_the_minimum_gain() {
        assert!(accepts(&diff("a", 0.1, 0.01, 0.2, Clears::Up), 0.0));
        assert!(accepts(&diff("a", 0.1, 0.01, 0.2, Clears::Up), 0.1));
        assert!(!accepts(&diff("a", 0.1, 0.01, 0.2, Clears::Up), 0.11));
        assert!(!accepts(&diff("a", 0.1, 0.0, 0.2, Clears::None), 0.0));
        assert!(!accepts(&diff("a", 0.1, -0.01, 0.2, Clears::None), 0.0));
    }
}
