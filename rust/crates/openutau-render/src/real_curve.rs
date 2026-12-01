//! Rendered real curves into the part's display-only curve points (C#
//! `Render/RealCurveUpdater.cs`). The render thread builds updates; the application applies them
//! to its document on its own thread.

use std::collections::HashSet;

use indexmap::IndexMap;
use openutau_core::ustx::{UCurve, UExpressionDescriptor, UTrack, UVoicePart};

use crate::phrase::RenderPhrase;
use crate::renderer::RenderRealCurveResult;

#[derive(Clone, Debug, PartialEq)]
pub struct RealCurveUpdate {
    pub abbr: String,
    pub phrase_hash: u64,
    /// Part-relative ticks.
    pub start_tick: i32,
    pub end_tick: i32,
    /// Starts with a `-1` separator point at the first tick.
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
}

impl RealCurveUpdate {
    pub fn is_valid(&self) -> bool {
        !self.abbr.is_empty() && self.end_tick >= self.start_tick && self.xs.len() == self.ys.len() && !self.xs.is_empty()
    }
}

pub fn load_phrase_updates(part_position: i32, phrase: &RenderPhrase) -> Vec<RealCurveUpdate> {
    if !phrase.renderer.supports_real_curve() {
        return Vec::new();
    }
    build_updates(part_position, phrase.position, phrase.hash, &phrase.renderer.load_rendered_real_curves(phrase))
}

pub fn build_updates(part_position: i32, phrase_position: i32, phrase_hash: u64, results: &[RenderRealCurveResult]) -> Vec<RealCurveUpdate> {
    let mut updates = Vec::new();
    for result in results {
        let count = result.ticks.len().min(result.values.len());
        if result.abbr.is_empty() || count == 0 {
            continue;
        }
        let ticks: Vec<i32> = result.ticks[..count].iter().map(|&tick| phrase_position - part_position + tick as i32).collect();
        let values = result.values[..count].iter().map(|&value| (value as f64 * 1000.0) as i32);
        let mut xs = Vec::with_capacity(count + 1);
        xs.push(ticks[0]);
        xs.extend_from_slice(&ticks);
        let mut ys = Vec::with_capacity(count + 1);
        ys.push(-1);
        ys.extend(values);
        updates.push(RealCurveUpdate {
            abbr: result.abbr.clone(),
            phrase_hash,
            start_tick: *ticks.iter().min().unwrap(),
            end_tick: *ticks.iter().max().unwrap(),
            xs,
            ys,
        });
    }
    updates
}

/// Applies the updates of phrases that are still current (`phrase_hashes`). A missing curve is
/// created when the track knows its expression.
pub fn apply(
    expressions: &IndexMap<String, UExpressionDescriptor>,
    track: &UTrack,
    part: &mut UVoicePart,
    updates: &[RealCurveUpdate],
    phrase_hashes: &HashSet<u64>,
) -> bool {
    let mut changed = false;
    for update in updates {
        if !update.is_valid() || !phrase_hashes.contains(&update.phrase_hash) {
            continue;
        }
        let index = match part.curves.iter().position(|c| c.abbr == update.abbr) {
            Some(index) => index,
            None => {
                if track.try_get_exp_descriptor(expressions, &update.abbr).is_none() {
                    continue;
                }
                part.curves.push(UCurve::new(&update.abbr));
                part.curves.len() - 1
            }
        };
        let curve = &mut part.curves[index];
        remove_range(&mut curve.real_xs, &mut curve.real_ys, update.start_tick, update.end_tick);
        insert_range(&mut curve.real_xs, &mut curve.real_ys, &update.xs, &update.ys);
        changed = true;
    }
    changed
}

/// Removes real points outside the union of `ranges`, the tick spans the renderer produced this
/// pass. Clears ghost real curves left behind when a phrase shrinks, moves, splits or is deleted.
pub fn trim_to_coverage(part: &mut UVoicePart, ranges: &[(i32, i32)]) -> bool {
    if ranges.is_empty() {
        return false;
    }
    let merged = merge_ranges(ranges);
    let mut changed = false;
    for curve in &mut part.curves {
        changed |= trim_curve(curve, &merged);
    }
    changed
}

/// `real_xs` is sorted, so one two-pointer walk decides each point.
fn trim_curve(curve: &mut UCurve, merged: &[(i32, i32)]) -> bool {
    let mut range = 0;
    let keep: Vec<bool> = curve
        .real_xs
        .iter()
        .map(|&x| {
            while range < merged.len() && merged[range].1 < x {
                range += 1;
            }
            range < merged.len() && x >= merged[range].0
        })
        .collect();
    if keep.iter().all(|&k| k) {
        return false;
    }
    let mut flags = keep.iter();
    curve.real_xs.retain(|_| *flags.next().unwrap());
    let mut flags = keep.iter();
    curve.real_ys.retain(|_| *flags.next().unwrap());
    true
}

pub(crate) fn merge_ranges(ranges: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|r| r.0);
    let mut merged = vec![sorted[0]];
    for &(start, end) in &sorted[1..] {
        let last = merged.last_mut().unwrap();
        if start <= last.1 {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn remove_range(xs: &mut Vec<i32>, ys: &mut Vec<i32>, start_tick: i32, end_tick: i32) {
    for i in (0..xs.len()).rev() {
        if xs[i] >= start_tick && xs[i] <= end_tick {
            xs.remove(i);
            ys.remove(i);
        }
    }
}

fn insert_range(target_xs: &mut Vec<i32>, target_ys: &mut Vec<i32>, xs: &[i32], ys: &[i32]) {
    let Some(&first) = xs.first() else {
        return;
    };
    let index = target_xs.partition_point(|&x| x <= first);
    target_xs.splice(index..index, xs.iter().copied());
    target_ys.splice(index..index, ys.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UProject;

    fn part_with_curve(xs: &[i32], ys: &[i32]) -> UVoicePart {
        let mut part = UVoicePart::default();
        let mut curve = UCurve::new("ene");
        curve.real_xs = xs.to_vec();
        curve.real_ys = ys.to_vec();
        part.curves.push(curve);
        part
    }

    #[test]
    fn build_updates_converts_ticks_to_part_local_coordinates() {
        let result = RenderRealCurveResult { abbr: "ene".into(), ticks: vec![0.0, 5.0, 10.0], values: vec![0.1, 0.2, 0.3] };

        let updates = build_updates(100, 250, 42, &[result]);

        assert_eq!(
            updates,
            vec![RealCurveUpdate {
                abbr: "ene".into(),
                phrase_hash: 42,
                start_tick: 150,
                end_tick: 160,
                xs: vec![150, 150, 155, 160],
                ys: vec![-1, 100, 200, 300],
            }]
        );
    }

    #[test]
    fn apply_replaces_the_matching_phrase_range_only() {
        let project = UProject::default();
        let mut part = part_with_curve(&[0, 0, 10, 100, 100, 110], &[-1, 10, 20, -1, 30, 40]);
        let update = RealCurveUpdate {
            abbr: "ene".into(),
            phrase_hash: 42,
            start_tick: 100,
            end_tick: 110,
            xs: vec![100, 100, 105, 110],
            ys: vec![-1, 300, 400, 500],
        };

        let changed = apply(&project.expressions, &project.tracks[0], &mut part, &[update], &HashSet::from([42]));

        assert!(changed);
        assert_eq!(part.curves[0].real_xs, vec![0, 0, 10, 100, 100, 105, 110]);
        assert_eq!(part.curves[0].real_ys, vec![-1, 10, 20, -1, 300, 400, 500]);
    }

    #[test]
    fn apply_skips_a_stale_phrase_hash() {
        let project = UProject::default();
        let mut part = part_with_curve(&[0, 0, 10], &[-1, 10, 20]);
        let update =
            RealCurveUpdate { abbr: "ene".into(), phrase_hash: 42, start_tick: 0, end_tick: 10, xs: vec![0, 0, 5], ys: vec![-1, 300, 400] };

        let changed = apply(&project.expressions, &project.tracks[0], &mut part, &[update], &HashSet::from([43]));

        assert!(!changed);
        assert_eq!(part.curves[0].real_xs, vec![0, 0, 10]);
        assert_eq!(part.curves[0].real_ys, vec![-1, 10, 20]);
    }

    #[test]
    fn trim_to_coverage_removes_ghost_points_outside_coverage() {
        let mut part = part_with_curve(&[0, 0, 25, 50, 60, 80, 100], &[-1, 10, 20, 30, 40, 50, 60]);

        let changed = trim_to_coverage(&mut part, &[(0, 50)]);

        assert!(changed);
        assert_eq!(part.curves[0].real_xs, vec![0, 0, 25, 50]);
        assert_eq!(part.curves[0].real_ys, vec![-1, 10, 20, 30]);
    }

    #[test]
    fn trim_to_coverage_keeps_points_when_all_are_inside() {
        let mut part = part_with_curve(&[0, 0, 25, 50], &[-1, 10, 20, 30]);

        let changed = trim_to_coverage(&mut part, &[(0, 50)]);

        assert!(!changed);
        assert_eq!(part.curves[0].real_xs, vec![0, 0, 25, 50]);
    }

    #[test]
    fn trim_to_coverage_skips_when_there_are_no_ranges() {
        let mut part = part_with_curve(&[0, 50, 100], &[-1, 30, 60]);

        let changed = trim_to_coverage(&mut part, &[]);

        assert!(!changed);
        assert_eq!(part.curves[0].real_xs.len(), 3);
    }
}
