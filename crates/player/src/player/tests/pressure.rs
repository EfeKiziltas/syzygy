//! Exercise the real callback without opening a device. Time only the work
//! inside the simulated device period, keeping start delay separate.

use super::*;
use syzygy_engine::Beats;

pub(super) use crate::timing::report;

fn grid(lane: usize) -> StepDuration {
    StepDuration::SIXTEENTH.swung(if lane.is_multiple_of(2) {
        Swing::Eighth(SwingAmount::TRIPLET)
    } else {
        Swing::Sixteenth(SwingAmount::DEFAULT)
    })
}

fn edit(player: &mut Player, mix: &mut DenseMix, index: usize) -> TestResult {
    if index % 50 == 24 {
        player.stop()?;
    }
    if index.is_multiple_of(3) {
        let gain = 0.6 + f32::from(u8::try_from(index % 31)?) / 100.0;
        let lane = index % mix.strips.len();
        let strip = StripSettings::new(gain, EqSettings::new(3.0, -4.0, 6.0));
        *mix.strips.get_mut(lane).ok_or("lane")? = strip;
        if !index.is_multiple_of(25) {
            player.set_track_strip(lane, strip)?;
        }
    }
    if index.is_multiple_of(25) {
        let tempo = Tempo::new(if index.is_multiple_of(50) { 310 } else { 300 })?;
        player.set_arrangement(mix.arrange(tempo, grid)?)?;
        player.set_tempo(tempo)?;
    }
    if index % 50 == 25 {
        player.play()?;
    }
    Ok(())
}

fn start(
    player: &mut Player,
    mix: &DenseMix,
) -> Result<(Arrangement, Tempo, StripSettings), Box<dyn Error>> {
    let tempo = Tempo::new(300)?;
    let arrangement = mix.arrange(tempo, grid)?;
    let master = StripSettings::new(0.8, EqSettings::new(6.0, -4.0, 8.0));
    player.set_arrangement(arrangement.clone())?;
    player.set_tempo(tempo)?;
    player.set_master(master)?;
    player.play()?;
    Ok((arrangement, tempo, master))
}

#[test]
fn mixed_edits_and_restarts_keep_the_callback_allocation_free() -> TestResult {
    let (mut callback, mut player) = wired()?;
    let mut mix = DenseMix::new();
    start(&mut player, &mix)?;
    let mut out = [0.0; BUFFER_FRAMES * 2];
    for _ in 0..200 {
        let used = allocation_counter::measure(|| callback.process(&mut out));
        assert_eq!((used.count_total, used.count_current), (0, 0));
    }
    for i in 0..100 {
        edit(&mut player, &mut mix, i)?;
        let used = allocation_counter::measure(|| callback.process(&mut out));
        assert_eq!((used.count_total, used.count_current), (0, 0), "buffer {i}");
        assert_eq!(player.transport() == Transport::Stopped, i % 50 == 24);
    }
    Ok(())
}

#[test]
#[expect(clippy::disallowed_macros, reason = "report after the last callback")]
fn paced_buffers_during_edits_and_export() -> TestResult {
    let (mut callback, mut player) = wired()?;
    let mut mix = DenseMix::new();
    let (arrangement, tempo, master) = start(&mut player, &mix)?;
    let mut out = [0.0; BUFFER_FRAMES * 2];
    for _ in 0..200 {
        callback.process(&mut out);
    }
    let full = env::var_os("SYZYGY_PACED").is_some();
    let count = if full { 2000 } else { 100 };
    let beats = if full { 512_u32 } else { 8 };
    let period = Duration::from_secs(1) * REQUESTED_BUFFER_FRAMES / RATE;
    let mut intervals = Vec::with_capacity(count);
    let mut stopped = 0;
    std::thread::scope(|scope| -> TestResult {
        let export = scope.spawn(|| {
            let span = Beats::from_integer(u64::from(beats));
            let began = Instant::now();
            let wav = syzygy_export::wav_bytes(&arrangement, tempo, span, RATE, master);
            (began, Instant::now(), wav)
        });
        let start = Instant::now() + period;
        for i in 0..count {
            edit(&mut player, &mut mix, i)?;
            let target = start
                + Duration::from_secs(1) * (u32::try_from(i)? * REQUESTED_BUFFER_FRAMES) / RATE;
            #[expect(
                clippy::disallowed_methods,
                reason = "the simulated device waits outside the callback"
            )]
            std::thread::sleep(target.saturating_duration_since(Instant::now()));
            let began = Instant::now();
            callback.process(&mut out);
            let work = began.elapsed();
            stopped += usize::from(player.transport() == Transport::Stopped);
            intervals.push((began, began.duration_since(target), work));
        }
        let (from, until, wav) = export.join().or(Err("export worker failed"))?;
        let wav = wav?;
        let mut concurrent: Vec<_> = intervals
            .iter()
            .filter(|(at, _, work)| *at < until && *at + *work > from)
            .map(|(_, _, work)| *work)
            .collect();
        eprintln!("During WAV export ({:?}):", until - from);
        assert!(
            !full || !concurrent.is_empty(),
            "no callbacks overlapped WAV export"
        );
        if !concurrent.is_empty() {
            report(&mut concurrent);
        }
        assert!(wav.starts_with(b"RIFF"));
        // 300 BPM gives five beats per second, plus one second of tail.
        assert_eq!(
            wav.len(),
            44 + 2 * (usize::try_from(beats)? * (RATE as usize / 5) + RATE as usize)
        );
        Ok(())
    })?;
    assert_eq!(stopped, count / 50);
    assert!(out.iter().any(|sample| *sample != 0.0));
    crate::timing::report_paced(
        intervals.into_iter().map(|(_, delay, work)| (delay, work)),
        period,
    );
    Ok(())
}

#[test]
fn the_pressure_fixture_keeps_local_grids_and_sends_the_mix_before_play() -> TestResult {
    let (mut callback, mut player) = wired()?;
    let mut mix = DenseMix::new();
    start(&mut player, &mix)?;
    for master in [300, 310] {
        render(&mut callback, 256);
        let clocks = player.playback();
        assert_eq!(clocks.tracks.iter().flatten().count(), 16);
        for (index, track) in clocks.tracks.iter().flatten().enumerate() {
            let (tempo, swing) = if index.is_multiple_of(2) {
                (290, Swing::Eighth(SwingAmount::TRIPLET))
            } else {
                (master, Swing::Sixteenth(SwingAmount::DEFAULT))
            };
            assert_eq!(track.tempo, Tempo::new(tempo)?);
            assert_eq!(track.step, StepDuration::SIXTEENTH.swung(swing));
        }
        if master == 300 {
            edit(&mut player, &mut mix, 0)?;
        }
    }
    edit(&mut player, &mut mix, 3)?;
    let expected = mix.strips.get(3).copied().ok_or("missing strip")?;
    assert!(
        matches!(callback.commands.pop(), Ok(Command::SetTrackStrip(3, strip)) if strip==expected)
    );
    edit(&mut player, &mut mix, 25)?;
    assert!(
        matches!(callback.commands.pop(), Ok(Command::SetArrangement(updated)) if updated.strip(3)==expected)
    );
    let names = std::iter::from_fn(|| callback.commands.pop().ok().map(|cmd| name_of(&cmd)))
        .collect::<Vec<_>>();
    assert_eq!(names, ["SetTempo", "Play"]);
    Ok(())
}
