//! Offline timing reports for the simulated audio device.

use std::time::Duration;

fn percentile(sorted: &[Duration], percent: usize) -> Duration {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted
        .get(rank.saturating_sub(1))
        .copied()
        .unwrap_or_default()
}

#[expect(clippy::disallowed_macros, reason = "report after the last callback")]
pub(crate) fn report(times: &mut [Duration]) -> Duration {
    times.sort_unstable();
    let median = percentile(times, 50);
    eprintln!(
        "{} buffers: median {median:?}, p95 {:?}, p99 {:?}, worst {:?}",
        times.len(),
        percentile(times, 95),
        percentile(times, 99),
        percentile(times, 100)
    );
    median
}

#[test]
fn the_slowest_buffer_does_not_disappear_into_the_median() {
    let mut times: Vec<_> = (1..=2000).rev().map(Duration::from_micros).collect();
    assert_eq!(report(&mut times), Duration::from_micros(1000));
    for (p, us) in [(95, 1900), (99, 1980), (100, 2000)] {
        assert_eq!(percentile(&times, p), Duration::from_micros(us));
    }
}

#[derive(Default)]
struct Deadlines {
    late_start: usize,
    slow_render: usize,
    missed: usize,
    episodes: usize,
    began_late: usize,
    consecutive: usize,
    longest: usize,
}

impl Deadlines {
    fn record(&mut self, delay: Duration, work: Duration, period: Duration) {
        self.late_start += usize::from(delay >= period);
        self.slow_render += usize::from(work >= period);
        if delay.saturating_add(work) < period {
            self.consecutive = 0;
            return;
        }
        // One stall can consume several periods on an absolute schedule.
        if self.consecutive == 0 {
            self.episodes += 1;
            self.began_late += usize::from(delay >= period);
        }
        self.missed += 1;
        self.consecutive += 1;
        self.longest = self.longest.max(self.consecutive);
    }
}

#[test]
fn a_miss_can_be_in_the_render_the_start_delay_or_both() {
    let mut counts = Deadlines::default();
    for (delay, work) in [(0, 4), (5, 1), (0, 5), (2, 3), (6, 6), (0, 6)] {
        counts.record(
            Duration::from_millis(delay),
            Duration::from_millis(work),
            Duration::from_millis(5),
        );
    }
    assert_eq!(
        (counts.late_start, counts.slow_render, counts.missed),
        (2, 3, 5)
    );
}

#[test]
fn a_recovered_buffer_separates_stalls_even_when_the_last_run_is_unfinished() {
    let mut counts = Deadlines::default();
    let ms = Duration::from_millis;
    for (delay, work) in [
        (1, 4),
        (7, 1),
        (6, 6),
        (1, 3),
        (5, 0),
        (0, 5),
        (0, 0),
        (0, 0),
        (6, 1),
    ] {
        counts.record(ms(delay), ms(work), ms(5));
    }
    assert_eq!(counts.missed, 6);
    assert_eq!(counts.episodes, 3);
    assert_eq!(counts.began_late, 2);
    assert_eq!(counts.longest, 3);
    assert_eq!(counts.consecutive, 1);
}

/// Report start delays and render times after the last callback. Each pair
/// is the delay from the scheduled start and the duration of the callback.
#[expect(clippy::disallowed_macros, reason = "report after the last callback")]
pub(crate) fn report_paced(samples: impl Iterator<Item = (Duration, Duration)>, period: Duration) {
    let mut counts = Deadlines::default();
    let (mut delays, mut times): (Vec<_>, Vec<_>) = samples
        .inspect(|&(delay, work)| {
            counts.record(delay, work, period);
        })
        .unzip();
    eprintln!("Start delay:");
    report(&mut delays);
    eprintln!("Render time:");
    report(&mut times);
    eprintln!(
        "budget {period:?}, missed {}, started a full period late {}, slow renders {}, episodes {} ({} began a full period late), longest {} buffers",
        counts.missed,
        counts.late_start,
        counts.slow_render,
        counts.episodes,
        counts.began_late,
        counts.longest
    );
}
