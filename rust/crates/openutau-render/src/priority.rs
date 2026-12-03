//! Render ordering (C# `Render/RenderPriority.cs`): lower buckets render first, then shorter
//! distances.

pub(crate) fn playback_bucket(source_start_ms: f64, source_end_ms: f64, playback_start_ms: f64) -> i32 {
    if source_start_ms <= playback_start_ms && source_end_ms > playback_start_ms {
        return 0;
    }
    if source_start_ms >= playback_start_ms {
        1
    } else {
        2
    }
}

pub(crate) fn playback_distance(source_start_ms: f64, source_end_ms: f64, playback_start_ms: f64) -> f64 {
    if source_start_ms <= playback_start_ms && source_end_ms > playback_start_ms {
        return (playback_start_ms - source_start_ms).max(0.0);
    }
    if source_start_ms >= playback_start_ms {
        return source_start_ms - playback_start_ms;
    }
    playback_start_ms - source_end_ms
}

pub(crate) fn pre_render_bucket(is_priority_part: bool, overlaps_priority: bool, is_after_priority_start: bool) -> i32 {
    match (is_priority_part, overlaps_priority, is_after_priority_start) {
        (true, true, _) => 0,
        (true, false, _) => 1,
        (false, _, true) => 2,
        (false, _, false) => 3,
    }
}

pub(crate) fn pre_render_distance(phrase_start_tick: i32, phrase_end_tick: i32, priority_start_tick: i32) -> i32 {
    if phrase_start_tick <= priority_start_tick && phrase_end_tick > priority_start_tick {
        return 0;
    }
    if phrase_start_tick >= priority_start_tick {
        return phrase_start_tick - priority_start_tick;
    }
    priority_start_tick - phrase_end_tick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_bucket_puts_the_phrase_under_the_cursor_first_then_later_then_earlier() {
        assert_eq!(playback_bucket(100.0, 200.0, 150.0), 0);
        assert_eq!(playback_bucket(200.0, 300.0, 150.0), 1);
        assert_eq!(playback_bucket(0.0, 100.0, 150.0), 2);
    }

    #[test]
    fn playback_distance_measures_from_the_nearest_edge() {
        assert_eq!(playback_distance(100.0, 200.0, 150.0), 50.0);
        assert_eq!(playback_distance(200.0, 300.0, 150.0), 50.0);
        assert_eq!(playback_distance(0.0, 100.0, 150.0), 50.0);
    }

    #[test]
    fn pre_render_bucket_prioritizes_the_focused_part_at_the_attention_tick() {
        assert_eq!(pre_render_bucket(true, true, true), 0);
        assert_eq!(pre_render_bucket(true, false, true), 1);
        assert_eq!(pre_render_bucket(false, false, true), 2);
        assert_eq!(pre_render_bucket(false, false, false), 3);
    }

    #[test]
    fn pre_render_distance_is_zero_under_the_attention_tick() {
        assert_eq!(pre_render_distance(100, 200, 150), 0);
        assert_eq!(pre_render_distance(200, 300, 150), 50);
        assert_eq!(pre_render_distance(0, 100, 150), 50);
    }
}
