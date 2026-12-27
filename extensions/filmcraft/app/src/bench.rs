//! Spike-only measuring hooks (#109). With `FILMCRAFT_BENCH=1` the editor, after the clip opens,
//! waits for the first picture, plays for `FILMCRAFT_BENCH_PLAY_S` seconds (20), then jumps the
//! playhead to 20 random frames (fixed seed) and times each until its picture is on screen. The
//! results are logged as `BENCH` lines and written as JSON to `FILMCRAFT_BENCH_OUT`.

use std::time::{Duration, Instant};

use filmcraft_ui_egui::FilmcraftApp;
use serde_json::{Value, json};

use crate::editor::wall_ms;
use crate::mcp::control;

const SEEKS: usize = 20;

enum Phase {
    WaitPicture,
    ExportStart,
    ExportRun {
        job: u64,
        since: Instant,
        next_log: f64,
    },
    DeclineStart {
        since: Instant,
    },
    DeclineRun {
        job: u64,
        since: Instant,
        path: String,
    },
    CancelStart {
        since: Instant,
    },
    CancelRun {
        job: u64,
        since: Instant,
        path: String,
    },
    FindEnd,
    Settle(Instant),
    Play(Instant),
    Seek {
        index: usize,
        frame: i64,
        since: Instant,
    },
    Done,
}

pub struct Bench {
    export: bool,
    first_only: bool,
    export_dir: String,
    export_log: Vec<Value>,
    opened: Instant,
    phase: Phase,
    play_s: f64,
    rng: u64,
    last_frame: i64,
    first_picture_ms: Option<f64>,
    play_stats: Value,
    seek_ms: Vec<f64>,
    out: Option<String>,
    last_step: Option<Instant>,
    trace_next: Option<Instant>,
    /// One entry per UI step while playing: the data of the drop and sync analysis.
    ticks: Vec<Tick>,
    play_began: Option<Instant>,
    fps: f64,
    keep_ticks: bool,
}

/// What one UI step saw while playing.
struct Tick {
    at: Instant,
    shown: Option<i64>,
    due: Option<i64>,
    dropped: i64,
    shown_count: i64,
    played: Option<u64>,
    rate: u32,
}

impl Bench {
    pub fn from_env(opened: Instant) -> Option<Self> {
        std::env::var_os("FILMCRAFT_BENCH")?;
        let play_s = std::env::var("FILMCRAFT_BENCH_PLAY_S")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(20.0);
        if std::env::var("FILMCRAFT_BENCH_HW").as_deref() == Ok("off") {
            filmcraft_codecs::hw::set_hardware_decoding(false);
            log::info!("BENCH hardware decoding off");
        }
        let export = std::env::var("FILMCRAFT_BENCH").as_deref() == Ok("export");
        Some(Self {
            export,
            first_only: std::env::var("FILMCRAFT_BENCH").as_deref() == Ok("first"),
            export_dir: std::env::var("FILMCRAFT_BENCH_EXPORT_DIR")
                .unwrap_or_else(|_| "/tmp".into()),
            export_log: Vec::new(),
            opened,
            phase: Phase::WaitPicture,
            play_s,
            rng: 0x2545_F491_4F6C_DD1D,
            last_frame: 0,
            first_picture_ms: None,
            play_stats: Value::Null,
            seek_ms: Vec::new(),
            out: std::env::var("FILMCRAFT_BENCH_OUT").ok(),
            last_step: None,
            trace_next: None,
            ticks: Vec::new(),
            play_began: None,
            fps: std::env::var("FILMCRAFT_BENCH_FPS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30.0),
            keep_ticks: std::env::var_os("FILMCRAFT_BENCH_TRACE").is_some(),
        })
    }

    fn next_frame(&mut self) -> i64 {
        // xorshift64, fixed seed
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let span = self.last_frame.max(2) as u64;
        (self.rng % span) as i64
    }

    pub fn step(&mut self, app: &mut FilmcraftApp, ctx: &egui::Context) {
        if matches!(self.phase, Phase::Done) {
            return;
        }
        ctx.request_repaint();
        let stats = control(app, ctx, "perf.stats", Value::Null).unwrap_or(Value::Null);
        let shown = stats["monitor"]["frame"].as_i64();
        let due = stats["monitor"]["playheadFrame"].as_i64();
        match &self.phase {
            Phase::WaitPicture => {
                if shown.is_some() {
                    let ms = self.opened.elapsed().as_secs_f64() * 1000.0;
                    self.first_picture_ms = Some(ms);
                    log::info!(
                        "BENCH first picture {ms:.1} ms after open, wall_ms={}",
                        wall_ms()
                    );
                    if self.first_only {
                        self.finish();
                        return;
                    }
                    if self.export {
                        self.phase = Phase::ExportStart;
                        return;
                    }
                    let _ = control(
                        app,
                        ctx,
                        "engine.execute",
                        json!({"command": "playhead.end"}),
                    );
                    self.phase = Phase::FindEnd;
                }
            }
            Phase::ExportStart => {
                // Trim to 10 s, then export In to Out as H.264 MP4.
                // 10 s of the clip, starting at 10 s (`FILMCRAFT_BENCH_FPS` frames a second, 30 by default).
                let per_ten_s = (10.0 * self.fps).round() as i64;
                for (command, frame) in [
                    ("markers.markIn", per_ten_s),
                    ("markers.markOut", 2 * per_ten_s - 1),
                ] {
                    let r = control(
                        app,
                        ctx,
                        "engine.execute",
                        json!({"command": command, "params": {"frame": frame}}),
                    );
                    log::info!("BENCH {command} {frame}: {r:?}");
                }
                let path = format!("{}/trim.mp4", self.export_dir);
                let _ = std::fs::remove_file(&path);
                let r = control(
                    app,
                    ctx,
                    "engine.execute",
                    json!({"command": "file.exportMedia", "params": {"path": path, "format": "H.264", "range": "inOut", "wait": false}}),
                );
                log::info!("BENCH export start wall_ms={} {r:?}", wall_ms());
                match r.ok().and_then(|v| v["job"].as_u64()) {
                    Some(job) => {
                        self.phase = Phase::ExportRun {
                            job,
                            since: Instant::now(),
                            next_log: 0.0,
                        }
                    }
                    None => self.finish(),
                }
            }
            Phase::ExportRun {
                job,
                since,
                next_log,
            } => {
                let (job, since, next_log) = (*job, *since, *next_log);
                let jobs = control(app, ctx, "engine.execute", json!({"command": "jobs.list"}))
                    .unwrap_or(Value::Null);
                let found = find_job(&jobs, job);
                let progress = found
                    .as_ref()
                    .and_then(|j| j["progress"].as_f64())
                    .unwrap_or(0.0);
                let secs = since.elapsed().as_secs_f64();
                if progress >= next_log {
                    log::info!("BENCH export progress {progress:.2} at {secs:.2} s");
                    self.export_log
                        .push(json!({"progress": progress, "s": secs}));
                    self.phase = Phase::ExportRun {
                        job,
                        since,
                        next_log: progress + 0.1,
                    };
                }
                if found
                    .as_ref()
                    .is_some_and(|j| j["finished"].as_bool() == Some(true))
                {
                    let job_json = found.unwrap_or(Value::Null);
                    log::info!("BENCH export finished in {secs:.2} s: {job_json}");
                    self.play_stats = json!({"exportSeconds": secs, "job": job_json, "progressLog": self.export_log});
                    self.phase = Phase::DeclineStart {
                        since: Instant::now(),
                    };
                } else if secs > 600.0 {
                    log::error!("BENCH export timed out");
                    self.finish();
                }
            }
            Phase::DeclineStart { since } => {
                if since.elapsed() < Duration::from_millis(500) {
                    return;
                }
                // CRF is a setting the system encoder declines, and nothing else can encode it.
                let path = format!("{}/declined.mp4", self.export_dir);
                let _ = std::fs::remove_file(&path);
                let r = control(
                    app,
                    ctx,
                    "engine.execute",
                    json!({"command": "file.exportMedia", "params": {"path": path, "format": "H.264", "bitrateMode": "crf", "range": "inOut", "wait": false}}),
                );
                log::info!("BENCH declined export start {r:?}");
                let start_error = format!("{r:?}");
                match r.ok().and_then(|v| v["job"].as_u64()) {
                    Some(job) => {
                        self.phase = Phase::DeclineRun {
                            job,
                            since: Instant::now(),
                            path,
                        }
                    }
                    None => {
                        self.play_stats["declined"] = json!({"startError": start_error, "fileExists": std::fs::metadata(&path).is_ok()});
                        self.phase = Phase::CancelStart {
                            since: Instant::now(),
                        };
                    }
                }
            }
            Phase::DeclineRun { job, since, path } => {
                let (job, since, path) = (*job, *since, path.clone());
                let jobs = control(app, ctx, "engine.execute", json!({"command": "jobs.list"}))
                    .unwrap_or(Value::Null);
                let found = find_job(&jobs, job);
                if found
                    .as_ref()
                    .is_some_and(|j| j["finished"].as_bool() == Some(true))
                    || since.elapsed() > Duration::from_secs(30)
                {
                    let exists = std::fs::metadata(&path).is_ok();
                    log::info!("BENCH declined export job={found:?} file exists={exists}");
                    self.play_stats["declined"] = json!({"job": found, "fileExists": exists});
                    self.phase = Phase::CancelStart {
                        since: Instant::now(),
                    };
                }
            }
            Phase::CancelStart { since } => {
                if since.elapsed() < Duration::from_millis(500) {
                    return;
                }
                let path = format!("{}/cancelled.mp4", self.export_dir);
                let _ = std::fs::remove_file(&path);
                let r = control(
                    app,
                    ctx,
                    "engine.execute",
                    json!({"command": "file.exportMedia", "params": {"path": path, "format": "H.264", "range": "inOut", "wait": false}}),
                );
                match r.ok().and_then(|v| v["job"].as_u64()) {
                    Some(job) => {
                        self.phase = Phase::CancelRun {
                            job,
                            since: Instant::now(),
                            path,
                        }
                    }
                    None => self.finish(),
                }
            }
            Phase::CancelRun { job, since, path } => {
                let (job, since, path) = (*job, *since, path.clone());
                if since.elapsed() < Duration::from_millis(1200) {
                    return;
                }
                let r = control(
                    app,
                    ctx,
                    "engine.execute",
                    json!({"command": "jobs.cancel", "params": {"job": job}}),
                );
                if let Err(why) = &r {
                    log::error!("BENCH cancel was refused: {why}");
                }
                log::info!("BENCH cancel requested {r:?}");
                let jobs = control(app, ctx, "engine.execute", json!({"command": "jobs.list"}))
                    .unwrap_or(Value::Null);
                let found = find_job(&jobs, job);
                let finished = found
                    .as_ref()
                    .is_some_and(|j| j["finished"].as_bool() == Some(true));
                if finished || since.elapsed() > Duration::from_secs(10) {
                    let exists = std::fs::metadata(&path).is_ok();
                    let secs = since.elapsed().as_secs_f64();
                    log::info!(
                        "BENCH cancelled job after {secs:.2} s, file exists={exists}, job={found:?}"
                    );
                    if exists {
                        // a cancelled export removes its file (patch 8 in vendor/PATCHES.md)
                        log::error!("BENCH a cancelled export left {path}");
                    }
                    self.play_stats["cancel"] =
                        json!({"fileExists": exists, "job": found, "s": secs});
                    self.finish();
                }
            }
            Phase::FindEnd => {
                if let Some(end) = due.filter(|d| *d > 0) {
                    self.last_frame = end;
                    log::info!("BENCH last frame {end}");
                    let _ = control(
                        app,
                        ctx,
                        "engine.execute",
                        json!({"command": "playhead.start"}),
                    );
                    self.phase = Phase::Settle(Instant::now() + Duration::from_millis(1500));
                }
            }
            Phase::Settle(until) => {
                if Instant::now() >= *until {
                    log::info!("BENCH play start wall_ms={}", wall_ms());
                    crate::audio::trace::start();
                    self.play_began = Some(Instant::now());
                    let _ = control(app, ctx, "ui.playback", json!({"action": "play"}));
                    self.phase = Phase::Play(Instant::now() + Duration::from_secs_f64(self.play_s));
                }
            }
            Phase::Play(until) => {
                let now = Instant::now();
                if let Some(prev) = self.last_step {
                    let gap = now.duration_since(prev).as_secs_f64() * 1000.0;
                    if gap > 100.0 {
                        log::info!("BENCH stall: {gap:.0} ms between UI steps");
                    }
                }
                if self.trace_next.is_none_or(|t| now >= t) {
                    self.trace_next = Some(now + Duration::from_millis(500));
                    log::info!(
                        "BENCH trace shown={} dropped={} playhead={:?} frame={:?}",
                        stats["playback"]["shown"],
                        stats["playback"]["dropped"],
                        due,
                        shown
                    );
                }
                self.last_step = Some(now);
                self.ticks.push(Tick {
                    at: now,
                    shown,
                    due,
                    dropped: stats["playback"]["dropped"].as_i64().unwrap_or(0),
                    shown_count: stats["playback"]["shown"].as_i64().unwrap_or(0),
                    played: app.audio.as_ref().and_then(|a| a.played_frames()),
                    rate: app.audio.as_ref().map_or(0, |a| a.sample_rate()),
                });
                if Instant::now() >= *until {
                    let _ = control(app, ctx, "ui.playback", json!({"action": "stop"}));
                    self.play_stats = stats.clone();
                    self.play_stats["sync"] = self.sync_report();
                    if self.keep_ticks {
                        self.play_stats["ticks"] = self.tick_report();
                    }
                    let hw = filmcraft_codecs::hw::hw_stats();
                    self.play_stats["hw"] = json!({
                        "backend": filmcraft_codecs::hw::hw_backend(),
                        "frames": hw.frames,
                        "sessions": hw.sessions,
                        "declined": hw.declined,
                        "fallbacks": hw.fallbacks,
                    });
                    log::info!("BENCH play stats {}", self.play_stats);
                    self.begin_seek(app, ctx, 0);
                }
            }
            Phase::Seek {
                index,
                frame,
                since,
            } => {
                let (index, frame, since) = (*index, *frame, *since);
                let timeout = since.elapsed() > Duration::from_secs(10);
                if shown == Some(frame) || timeout {
                    let ms = since.elapsed().as_secs_f64() * 1000.0;
                    log::info!("BENCH seek {index} to frame {frame}: {ms:.1} ms timeout={timeout}");
                    self.seek_ms.push(if timeout { -1.0 } else { ms });
                    if index + 1 < SEEKS {
                        self.begin_seek(app, ctx, index + 1);
                    } else {
                        self.finish();
                    }
                }
            }
            Phase::Done => {}
        }
    }

    /// Frames per second of the sequence: `FILMCRAFT_BENCH_FPS`, else the last frame over the clip's
    /// length (`FILMCRAFT_BENCH_CLIP_S`, 30 s for the sync fixtures).
    fn fps(&self) -> f64 {
        let clip: f64 = std::env::var("FILMCRAFT_BENCH_CLIP_S")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30.0);
        if std::env::var_os("FILMCRAFT_BENCH_FPS").is_some() || self.last_frame <= 0 {
            self.fps
        } else {
            self.last_frame as f64 / clip
        }
    }

    /// The sync marks (one flash and one tone burst a second, from second 1) against each other: the
    /// offset of a mark is when its tone reaches the device minus when its flash frame is first
    /// shown, in ms (positive: the sound is behind the picture).
    fn sync_report(&self) -> Value {
        let Some(log) = crate::audio::trace::stop() else {
            return Value::Null;
        };
        let Some(began) = self.play_began else {
            return Value::Null;
        };
        let ms = |t: Instant| t.duration_since(began).as_secs_f64() * 1000.0;
        let mut marks = Vec::new();
        for (i, onset) in log.onsets.iter().enumerate() {
            let k = (i + 1) as f64;
            let frame = (k * self.fps()).round() as i64;
            let Some(tick) = self
                .ticks
                .iter()
                .find(|t| t.shown.is_some_and(|f| f >= frame))
            else {
                break;
            };
            let (video, audio) = (ms(tick.at), ms(*onset));
            marks.push(json!({"mark": i + 1, "videoMs": video, "audioMs": audio, "offsetMs": audio - video}));
        }
        let mut offsets: Vec<f64> = marks
            .iter()
            .filter_map(|m| m["offsetMs"].as_f64())
            .collect();
        offsets.sort_by(f64::total_cmp);
        let rms_dbfs = if log.samples > 0 && log.sum_squares > 0.0 {
            10.0 * (log.sum_squares / log.samples as f64).log10()
        } else {
            -200.0
        };
        json!({
            "marks": marks,
            "onsets": log.onsets.len(),
            "offsetMedianMs": offsets.get(offsets.len() / 2),
            "offsetMinMs": offsets.first(),
            "offsetMaxMs": offsets.last(),
            "rmsDbfs": rms_dbfs,
            "callbacks": log.callbacks,
            "longestCallbackGapMs": log.longest_gap_ms,
        })
    }

    /// Every step of the playing phase, for the drop analysis (`FILMCRAFT_BENCH_TRACE`).
    fn tick_report(&self) -> Value {
        let Some(began) = self.play_began else {
            return Value::Null;
        };
        Value::Array(
            self.ticks
                .iter()
                .map(|t| {
                    let clock = t
                        .played
                        .filter(|_| t.rate > 0)
                        .map(|p| p as f64 / f64::from(t.rate));
                    json!([
                        t.at.duration_since(began).as_secs_f64() * 1000.0,
                        clock,
                        t.due,
                        t.shown,
                        t.dropped,
                        t.shown_count
                    ])
                })
                .collect(),
        )
    }

    fn begin_seek(&mut self, app: &mut FilmcraftApp, ctx: &egui::Context, index: usize) {
        let frame = self.next_frame();
        let _ = control(
            app,
            ctx,
            "engine.execute",
            json!({"command": "playhead.set", "params": {"frame": frame}}),
        );
        self.phase = Phase::Seek {
            index,
            frame,
            since: Instant::now(),
        };
    }

    fn finish(&mut self) {
        let mut sorted: Vec<f64> = self.seek_ms.iter().copied().filter(|m| *m >= 0.0).collect();
        sorted.sort_by(f64::total_cmp);
        let median = sorted.get(sorted.len() / 2).copied();
        let worst = sorted.last().copied();
        let result = json!({
            "firstPictureMs": self.first_picture_ms,
            "play": self.play_stats,
            "seekMs": self.seek_ms,
            "seekMedianMs": median,
            "seekWorstMs": worst,
        });
        log::info!("BENCH done seek median {median:?} worst {worst:?}");
        if let Some(path) = &self.out
            && let Err(error) = std::fs::write(path, result.to_string())
        {
            log::error!("BENCH could not write {path}: {error}");
        }
        self.phase = Phase::Done;
    }
}

/// The job with `id` in a `jobs.list` answer, which is a list or an object holding one.
fn find_job(jobs: &Value, id: u64) -> Option<Value> {
    let list = jobs.as_array().or_else(|| jobs["jobs"].as_array())?;
    list.iter().find(|j| j["id"].as_u64() == Some(id)).cloned()
}
