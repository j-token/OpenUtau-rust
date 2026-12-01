//! Port of `DawSyncSchedulerTest.cs`: the debounce contract (§7). Time is an argument, so
//! nothing sleeps.

use std::time::{Duration, SystemTime};

use openutau_daw::manager::{DawSyncKind, DawSyncScheduler};

fn t0() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600)
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn fast_streams_become_due_one_second_after_the_edit() {
    let scheduler = DawSyncScheduler::default();

    scheduler.touch(DawSyncKind::Ustx, t0());

    assert!(scheduler.try_take(t0() + ms(999)).is_empty());
    assert_eq!(scheduler.try_take(t0() + ms(1000)), vec![DawSyncKind::Ustx]);
}

#[test]
fn part_layout_becomes_due_five_seconds_after_the_edit() {
    let scheduler = DawSyncScheduler::default();

    scheduler.touch(DawSyncKind::PartLayout, t0());

    assert!(scheduler.try_take(t0() + ms(4000)).is_empty());
    assert_eq!(scheduler.try_take(t0() + ms(5000)), vec![DawSyncKind::PartLayout]);
}

#[test]
fn taking_a_stream_clears_it() {
    let scheduler = DawSyncScheduler::default();
    scheduler.touch(DawSyncKind::Tracks, t0());
    assert_eq!(scheduler.try_take(t0() + ms(1000)).len(), 1);

    assert!(scheduler.try_take(t0() + ms(10_000)).is_empty());
    assert!(!scheduler.has_pending());
}

#[test]
fn each_edit_pushes_the_due_time_past_the_last_edit() {
    let scheduler = DawSyncScheduler::default();

    scheduler.touch(DawSyncKind::Ustx, t0());
    scheduler.touch(DawSyncKind::Ustx, t0() + ms(500));
    scheduler.touch(DawSyncKind::Ustx, t0() + ms(900));

    assert!(scheduler.try_take(t0() + ms(1800)).is_empty());
    assert_eq!(scheduler.try_take(t0() + ms(1900)).len(), 1);
}

#[test]
fn take_returns_ustx_then_tracks_then_layout() {
    let scheduler = DawSyncScheduler::default();

    scheduler.touch(DawSyncKind::PartLayout, t0());
    scheduler.touch(DawSyncKind::Tracks, t0());
    scheduler.touch(DawSyncKind::Ustx, t0());

    assert_eq!(
        scheduler.try_take(t0() + ms(5000)),
        vec![DawSyncKind::Ustx, DawSyncKind::Tracks, DawSyncKind::PartLayout]
    );
}

#[test]
fn playback_flush_makes_pending_streams_due_at_once() {
    let scheduler = DawSyncScheduler::default();
    scheduler.touch(DawSyncKind::Ustx, t0());
    scheduler.touch(DawSyncKind::PartLayout, t0());

    scheduler.flush_pending(t0() + ms(10));

    assert_eq!(scheduler.try_take(t0() + ms(10)), vec![DawSyncKind::Ustx, DawSyncKind::PartLayout]);
}

#[test]
fn playback_flush_when_idle_leaves_nothing_pending() {
    let scheduler = DawSyncScheduler::default();

    scheduler.flush_pending(t0());

    assert!(!scheduler.has_pending());
    assert!(scheduler.try_take(t0()).is_empty());
}

#[test]
fn full_sync_makes_every_stream_due() {
    let scheduler = DawSyncScheduler::default();

    scheduler.request_full_sync(t0());

    assert_eq!(
        scheduler.try_take(t0()),
        vec![DawSyncKind::Ustx, DawSyncKind::Tracks, DawSyncKind::PartLayout, DawSyncKind::ProjectInfo]
    );
}

#[test]
fn make_due_bypasses_the_debounce() {
    let scheduler = DawSyncScheduler::default();

    scheduler.make_due(DawSyncKind::PartLayout, t0());

    assert_eq!(scheduler.try_take(t0()), vec![DawSyncKind::PartLayout]);
}

#[test]
fn clear_drops_everything_pending() {
    let scheduler = DawSyncScheduler::default();
    scheduler.request_full_sync(t0());

    scheduler.clear();

    assert!(!scheduler.has_pending());
    assert!(scheduler.try_take(t0() + ms(60_000)).is_empty());
}

#[test]
fn injected_debounce_windows_apply_per_stream() {
    let scheduler = DawSyncScheduler::new(Some(ms(10)), Some(ms(20)));

    assert_eq!(scheduler.debounce_for(DawSyncKind::Ustx), ms(10));
    assert_eq!(scheduler.debounce_for(DawSyncKind::Tracks), ms(10));
    assert_eq!(scheduler.debounce_for(DawSyncKind::PartLayout), ms(20));
}
