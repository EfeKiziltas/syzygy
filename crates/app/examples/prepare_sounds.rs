//! Compare the same edits on the caller and on a worker. See TESTING.md.

use std::error::Error;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use syzygy::preparation::{self, Preparation};
use syzygy_audio::{Design, StripSettings, Transport};
use syzygy_document::arrangement::{Snapshot, arrange};
use syzygy_document::fixtures::four_tracks;
use syzygy_document::sound_library::SoundLibrary;
use syzygy_engine::Beats;
use syzygy_player::timing::{self, RATE, offset};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const EDITS: u32 = 14;
const BUFFERS: u32 = 750;

fn wait_until(at: Instant) {
    thread::sleep(at.saturating_duration_since(Instant::now()));
}

fn playback(start: Instant, mut render: impl FnMut()) -> Vec<(Instant, Duration, Duration)> {
    let mut times = Vec::with_capacity(BUFFERS as usize);
    for i in 0..BUFFERS {
        let target = start + offset(i);
        wait_until(target);
        let began = Instant::now();
        render();
        let work = began.elapsed();
        times.push((began, began.duration_since(target), work));
    }
    times
}

struct Edit {
    caller: Duration,
    began: Instant,
    sent: Instant,
}

fn prepare(
    worker: bool,
    snapshot: &Snapshot,
    library: &mut SoundLibrary,
    preparation: &mut Preparation,
    player: &mut syzygy_player::Player,
) -> Result<Edit> {
    // Give each edit a fresh wake so egui cannot coalesce two requests.
    let ctx = egui::Context::default();
    let (wake, rx) = mpsc::channel();
    ctx.set_request_repaint_callback(move |_| {
        let _ = wake.send(());
    });
    let tracks = snapshot.playback().tracks;
    let builds = library.synchronous_builds();
    let mut launches = 0;
    let mut launch = |work| {
        launches += 1;
        preparation::start(&ctx, work)
    };
    let mut waiting = Duration::ZERO;
    let began = Instant::now();
    if worker && !preparation.ready(library, tracks, RATE, None, &mut launch) {
        let wait = Instant::now();
        rx.recv_timeout(Duration::from_secs(10))?;
        waiting = wait.elapsed();
        assert!(preparation.ready(library, tracks, RATE, None, &mut launch));
    }
    let (mix, errors) = arrange(snapshot, library, RATE);
    player.set_arrangement(mix)?;
    let sent = Instant::now();
    let ready = sent - began;
    assert_eq!(errors.len(), 0, "{errors:?}");
    assert_eq!(launches, usize::from(worker));
    assert_eq!(library.synchronous_builds() - builds, usize::from(!worker));
    Ok(Edit {
        caller: ready.saturating_sub(waiting),
        began,
        sent,
    })
}

fn run(worker: bool, export: bool) -> Result<()> {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let tempo = model.bpm;
    let mut library = SoundLibrary::new();
    let mut preparation = Preparation::default();
    let (mix, errors) = arrange(&Snapshot::of(&model), &mut library, RATE);
    assert_eq!(errors.len(), 0, "{errors:?}");
    let (mut player, render) = timing::primed(mix.clone(), tempo)?;
    let initial = player.position_beats();
    let mut edits = Vec::with_capacity(EDITS as usize);
    let (times, wav) = thread::scope(|scope| -> Result<_> {
        let start = Instant::now() + Duration::from_millis(50);
        let audio = scope.spawn(move || playback(start, render));
        let encoding = export.then(|| {
            scope.spawn(move || {
                wait_until(start);
                let began = Instant::now();
                let wav = syzygy_export::wav_bytes(
                    &mix,
                    tempo,
                    Beats::from_integer(512),
                    RATE,
                    StripSettings::NEUTRAL,
                );
                (began, Instant::now(), wav)
            })
        });
        for i in 0..EDITS {
            wait_until(start + Duration::from_millis(70 + 250 * u64::from(i)));
            let before = model.made_of(0).ok_or("no Ride")?;
            let mut next = (*before).clone();
            let Design::Cymbal(ride) = &mut next.sounds.get_mut(0).design else {
                return Err("expected a cymbal".into());
            };
            ride.brightness = f64::from(52 + i) / 100.0;
            model.edit_instrument(0, &before, &next);
            edits.push(prepare(
                worker,
                &Snapshot::of(&model),
                &mut library,
                &mut preparation,
                &mut player,
            )?);
            library.retain_used(&model.rows);
        }
        let times = audio.join().or(Err("callback failed"))?;
        let wav = encoding
            .map(thread::ScopedJoinHandle::join)
            .transpose()
            .or(Err("export failed"))?;
        Ok((times, wav))
    })?;
    assert_eq!(player.transport(), Transport::Playing);
    let elapsed = player.position_beats() - initial;
    let beats = offset(BUFFERS).as_secs_f64() * f64::from(tempo.bpm()) / 60.0;
    assert!(
        (elapsed - beats).abs() < 1e-7,
        "expected {beats} beats, got {elapsed}"
    );
    assert!(edits.last().ok_or("no edits")?.sent < times.last().ok_or("no callbacks")?.0);
    eprintln!(
        "{} with WAV={export}, {EDITS} edits, whole-run median caller {:?}, median ready {:?}",
        if worker { "worker" } else { "direct" },
        timing::median(&mut edits.iter().map(|edit| edit.caller).collect::<Vec<_>>()),
        timing::median(
            &mut edits
                .iter()
                .map(|edit| edit.sent - edit.began)
                .collect::<Vec<_>>()
        )
    );
    if let Some((from, until, wav)) = wav {
        assert!(wav?.starts_with(b"RIFF"));
        let overlap = times
            .iter()
            .filter(|(at, _, work)| *at < until && *at + *work > from)
            .count();
        assert!(overlap > 0);
        let concurrent = edits
            .iter()
            .filter(|edit| edit.began < until && edit.sent > from)
            .count();
        eprintln!(
            "{overlap} buffers and {concurrent} edits during WAV encoding ({:?})",
            until - from
        );
    }
    timing::report_paced(
        times.into_iter().map(|(_, delay, work)| (delay, work)),
        offset(1),
    );
    Ok(())
}

fn main() -> Result<()> {
    let cases = [(false, false), (true, false), (true, true), (false, true)];
    for (worker, export) in cases.into_iter().chain(cases.into_iter().rev()) {
        run(worker, export)?;
    }
    Ok(())
}
