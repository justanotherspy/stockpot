//! The bounded "have I already reported this?" sets the poller keeps per target.

use std::collections::BTreeSet;

/// Bounds the "already reported" lists: they suppress duplicates across a couple
/// of polls and are not a permanent record.
pub(crate) const MAX_REMEMBERED: usize = 200;

/// A job key's numeric order, oldest first. GitHub's job ids are decimals of
/// varying width, so text order would evict a newer job and report it again. A
/// key that does not parse ranks oldest.
fn job_rank(key: &str) -> (i128, i128) {
    let parsed = key
        .split_once('/')
        .and_then(|(id, attempt)| Some((id.parse::<i64>().ok()?, attempt.parse::<i64>().ok()?)));
    parsed.map_or((-1, -1), |(id, attempt)| (id.into(), attempt.into()))
}

/// Sorts job keys by age and keeps the newest `keep`.
pub(crate) fn trim_job_keys(mut keys: Vec<String>, keep: usize) -> Vec<String> {
    keys.sort_by(|a, b| job_rank(a).cmp(&job_rank(b)).then_with(|| a.cmp(b)));
    keys.dedup();
    let drop = keys.len().saturating_sub(keep);
    keys.split_off(drop)
}

/// Sorts ids ascending and keeps the newest [`MAX_REMEMBERED`]: GitHub's ids
/// increase over time.
pub(crate) fn trim_ids(ids: BTreeSet<u64>) -> Vec<u64> {
    let drop = ids.len().saturating_sub(MAX_REMEMBERED);
    ids.into_iter().skip(drop).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overflowing_set_drops_the_numerically_oldest_job() {
        let mut keys: Vec<String> =
            (0..MAX_REMEMBERED).map(|i| format!("{}/1", 123_456_789_012 + i)).collect();
        keys.push("9999999999/1".to_owned());
        keys.push("garbage".to_owned());
        let kept = trim_job_keys(keys, MAX_REMEMBERED);
        assert_eq!(kept.len(), MAX_REMEMBERED);
        assert!(!kept.contains(&"9999999999/1".to_owned()), "the shorter, older id goes first");
        assert!(!kept.contains(&"garbage".to_owned()));
        assert_eq!(kept[0], "123456789012/1");
    }

    #[test]
    fn ids_keep_the_newest() {
        let kept = trim_ids((1..=250).collect());
        assert_eq!((kept.len(), kept[0], kept[199]), (200, 51, 250));
    }
}
