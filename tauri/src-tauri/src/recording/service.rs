//! Records real games: follows the client in and out of games, drives the
//! state machine in [`super::machine`], runs the capture, and writes the
//! game's files when it ends. One thread owns all of it, so nothing here
//! ever waits on the live poll or the poll on it.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::capture::{
    ActiveCapture, AudioInput, AudioRequest, CaptureEvent, GAME_WINDOW_TITLE, MuxMessage, MuxSink,
    PermissionState, Recorder, StartRequest, VideoFormat, WindowInfo, output_size,
};
use super::finish::{self, Sidecar};
use super::machine::{Action, Input, State, step};
use super::media::FragmentWriter;
use super::mixer::Mixer;
use super::pipeline::AudioPipeline;
use super::retention;
use super::settings::RecordingSettings;
use super::sync::GameZero;
use crate::db::Database;
use crate::lcu::LcuStatus;
use crate::log;

/// What the sidebar and Settings show about recording right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RecordingStatus {
    /// Recording is switched off in Settings
    Off,
    /// On, and waiting for a game
    Ready,
    /// A game is on; its window hasn't opened yet
    Waiting {
        game_id: i64,
    },
    Recording {
        game_id: i64,
    },
    Saving {
        game_id: i64,
    },
    /// The last game, or this one, wasn't recorded, and why
    NotRecorded {
        game_id: Option<i64>,
        reason: String,
    },
}

/// What the service needs from the app. The app's is in `lib.rs`; tests hold
/// their own.
pub trait RecordingEnv: Send + Sync + 'static {
    fn settings(&self) -> RecordingSettings;
    fn folder(&self, settings: &RecordingSettings) -> io::Result<PathBuf>;
    fn db(&self) -> Option<&Database>;
    fn now_ms(&self) -> i64;
    /// The game the client says is on, from its gameflow session
    fn live_game_id(&self) -> Option<i64>;
    fn status_changed(&self, status: &RecordingStatus);
    /// A game's media was written
    fn game_saved(&self, game_id: i64);
}

enum Message {
    Client(LcuStatus),
    Poll {
        game_id: i64,
        game_time_s: f64,
        asked_at: Instant,
    },
    Capture(CaptureEvent),
    SettingsChanged,
}

/// The handle the app keeps: it feeds the service thread and nothing else.
#[derive(Clone)]
pub struct RecordingService {
    tx: Sender<Message>,
    status: Arc<Mutex<RecordingStatus>>,
    /// The game's latest clock reading: (game, game seconds, when asked)
    last_poll: Arc<Mutex<Option<(i64, f64, Instant)>>>,
}

/// A clock reading older than this belongs to a game that has ended.
const CLOCK_STALE: Duration = Duration::from_secs(10);

impl RecordingService {
    pub fn start(recorder: Arc<dyn Recorder>, env: Arc<dyn RecordingEnv>) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(RecordingStatus::Off));
        let worker = Worker {
            recorder,
            env,
            tx: tx.clone(),
            status: status.clone(),
            state: State::Idle,
            session: None,
            window: None,
            client_gone: false,
            in_game: false,
            awaiting_game_id: false,
        };
        std::thread::Builder::new()
            .name("bmt-recording".into())
            .spawn(move || worker.run(rx))
            .expect("spawn the recording thread");
        let service = Self {
            tx,
            status,
            last_poll: Arc::default(),
        };
        service.settings_changed();
        service
    }

    pub fn client_status(&self, status: LcuStatus) {
        let _ = self.tx.send(Message::Client(status));
    }

    /// One answer from the game's live API: the game clock and when it was
    /// asked for.
    pub fn game_polled(&self, game_id: i64, game_time_s: f64, asked_at: Instant) {
        *self.last_poll.lock().expect("poll lock") = Some((game_id, game_time_s, asked_at));
        let _ = self.tx.send(Message::Poll {
            game_id,
            game_time_s,
            asked_at,
        });
    }

    pub fn settings_changed(&self) {
        let _ = self.tx.send(Message::SettingsChanged);
    }

    /// The running game and its clock now, carried forward from the latest
    /// poll; none outside a game.
    pub fn game_clock(&self) -> Option<(i64, i64)> {
        let (game_id, game_time_s, asked_at) = (*self.last_poll.lock().expect("poll lock"))?;
        let since = asked_at.elapsed();
        (since < CLOCK_STALE).then(|| {
            (
                game_id,
                (game_time_s * 1000.0) as i64 + since.as_millis() as i64,
            )
        })
    }

    pub fn status(&self) -> RecordingStatus {
        self.status.lock().expect("status lock").clone()
    }
}

/// The game being captured. It outlives any one capture: when the game's
/// window goes and comes back, a new capture writes into the same file on
/// the same clock, so the video keeps lining up with the game.
struct Session {
    game_id: i64,
    t0: Instant,
    /// None while the window is gone
    capture: Option<Box<dyn ActiveCapture>>,
    sink: MuxSink,
    /// The mixer's inputs, handed to each capture in turn
    inputs: Inputs,
    size: (u32, u32),
    /// Captures of this game that failed so far
    failures: u32,
    pipeline: Option<AudioPipeline>,
    mux: JoinHandle<io::Result<Option<VideoFormat>>>,
    /// µs since `t0` of the first keyframe written: video time 0
    origin_us: Arc<AtomicI64>,
    /// When the game clock read 0, from every poll since capture began
    game_zero: GameZero,
    partial: PathBuf,
    folder: PathBuf,
    sidecar: Sidecar,
}

const NO_ORIGIN: i64 = i64::MIN;

/// The smallest window worth recording, in pixels.
const MIN_WINDOW_SIDE: u32 = 200;

/// Captures of one game that may fail and be started again before it ends.
const MAX_CAPTURE_FAILURES: u32 = 5;

#[derive(Clone)]
struct Inputs {
    desktop: Option<(Option<String>, AudioInput)>,
    mic: Option<(Option<String>, AudioInput)>,
}

impl Inputs {
    fn request(&self) -> AudioRequest {
        AudioRequest {
            desktop: self.desktop.clone(),
            mic: self.mic.clone(),
        }
    }
}

struct Worker {
    recorder: Arc<dyn Recorder>,
    env: Arc<dyn RecordingEnv>,
    tx: Sender<Message>,
    status: Arc<Mutex<RecordingStatus>>,
    state: State,
    session: Option<Session>,
    window: Option<WindowInfo>,
    /// The client's last word was that it went away
    client_gone: bool,
    /// The client's last word was that a game is on
    in_game: bool,
    /// The client says a game is on but hasn't named it yet: the status can
    /// arrive before the gameflow session that carries the game's id
    awaiting_game_id: bool,
}

impl Worker {
    fn run(mut self, rx: Receiver<Message>) {
        if self.env.settings().enabled {
            let caps = self.recorder.capabilities();
            log::info(format!(
                "Recording is on: screen {:?}, microphone {:?}",
                caps.screen, caps.microphone
            ));
        }
        self.recover();
        loop {
            let waiting = matches!(
                self.state,
                State::WaitingForWindow { .. } | State::Paused { .. }
            ) || self.awaiting_game_id;
            let message = if waiting {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Ok(message) => Some(message),
                    Err(_) => break,
                }
            };
            match message {
                None if self.awaiting_game_id => self.client(LcuStatus::Ingame),
                None => self.look_for_window(),
                Some(Message::Client(status)) => self.client(status),
                Some(Message::Poll {
                    game_id,
                    game_time_s,
                    asked_at,
                }) => self.poll(game_id, game_time_s, asked_at),
                Some(Message::Capture(event)) => self.capture_event(event),
                Some(Message::SettingsChanged) => self.settings_changed(),
            }
        }
    }

    /// Tells the page only about changes.
    fn set_status(&self, status: RecordingStatus) {
        let mut current = self.status.lock().expect("status lock");
        if *current != status {
            *current = status.clone();
            drop(current);
            if let RecordingStatus::NotRecorded { game_id, reason } = &status {
                let game = game_id.map_or("A game".into(), |id| format!("Game {id}"));
                log::info(format!("{game} is not being recorded: {reason}"));
            }
            self.env.status_changed(&status);
        }
    }

    fn feed(&mut self, input: Input) {
        let enabled = self.env.settings().enabled;
        let (next, action) = step(self.state, input, enabled);
        self.state = next;
        match action {
            Some(Action::WatchForWindow) => {
                if let State::WaitingForWindow { game_id } = next {
                    self.set_status(RecordingStatus::Waiting { game_id });
                    self.look_for_window();
                }
            }
            Some(Action::StartCapture { game_id }) => self.start_capture(game_id),
            Some(Action::PauseCapture) => self.pause_capture(),
            Some(Action::ResumeCapture) => self.resume_capture(),
            Some(Action::Finalize { game_id }) => self.finalize(game_id),
            None => {}
        }
        if self.state == State::Idle && matches!(input, Input::OutOfGame | Input::ClientGone) {
            self.idle_status();
        }
    }

    fn idle_status(&self) {
        let keep_problem = matches!(
            *self.status.lock().expect("status lock"),
            RecordingStatus::NotRecorded { .. }
        );
        if !keep_problem {
            self.set_status(if self.env.settings().enabled {
                RecordingStatus::Ready
            } else {
                RecordingStatus::Off
            });
        }
    }

    fn settings_changed(&mut self) {
        if self.state == State::Idle {
            let enabled = self.env.settings().enabled;
            self.set_status(if enabled {
                RecordingStatus::Ready
            } else {
                RecordingStatus::Off
            });
            // Switched on mid-game: record the rest of it
            if enabled && self.in_game {
                self.client(LcuStatus::Ingame);
            }
        }
    }

    fn client(&mut self, status: LcuStatus) {
        self.awaiting_game_id = false;
        self.client_gone = status == LcuStatus::Disconnected;
        if status != LcuStatus::Connecting {
            self.in_game = status == LcuStatus::Ingame;
        }
        let input = match status {
            LcuStatus::Ingame => {
                let game_id = self.env.live_game_id();
                if game_id.is_none() && self.state == State::Idle {
                    self.awaiting_game_id = true;
                    return;
                }
                if self.state == State::Idle && self.env.settings().enabled {
                    // Checked as each game starts: an update can take the grant away
                    let screen = self.recorder.capabilities().screen;
                    if !matches!(
                        screen,
                        PermissionState::Granted | PermissionState::NotNeeded
                    ) {
                        self.set_status(RecordingStatus::NotRecorded {
                            game_id,
                            reason: "Screen Recording permission is missing, so this game is not \
                                     being recorded. Allow it again in Settings."
                                .into(),
                        });
                        return;
                    }
                }
                Input::InGame { game_id }
            }
            LcuStatus::Connected => Input::OutOfGame,
            LcuStatus::Disconnected => Input::ClientGone,
            LcuStatus::Connecting => return,
        };
        self.feed(input);
    }

    fn look_for_window(&mut self) {
        match self.recorder.find_window(GAME_WINDOW_TITLE) {
            // League opens its window at 1x1 as the game loads; the game's
            // size is fixed from the first window recorded, so wait for a real one
            Ok(Some(window))
                if window.width < MIN_WINDOW_SIDE || window.height < MIN_WINDOW_SIDE => {}
            Ok(Some(window)) => {
                self.window = Some(window);
                self.feed(Input::WindowFound);
            }
            Ok(None) => {}
            Err(err) => log::info(format!("Looking for the game window failed: {}", err.0)),
        }
    }

    fn poll(&mut self, game_id: i64, game_time_s: f64, asked_at: Instant) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.game_id != game_id || asked_at < session.t0 {
            return;
        }
        let asked_at_us = asked_at.duration_since(session.t0).as_micros() as i64;
        session.game_zero.poll(asked_at_us, game_time_s);
        // The video's first keyframe may land after the first poll; the
        // offset waits for both, and the sidecar keeps the latest for a crash
        let origin = session.origin_us.load(Ordering::SeqCst);
        if origin == NO_ORIGIN {
            return;
        }
        let offset_ms = session.game_zero.video_offset_ms(origin);
        if session.sidecar.offset_ms != offset_ms {
            session.sidecar.offset_ms = offset_ms;
            if let Err(err) = finish::write_sidecar(&session.partial, &session.sidecar) {
                log::info(format!("Writing the capture's sidecar failed: {err}"));
            }
        }
    }

    fn capture_event(&mut self, event: CaptureEvent) {
        match event {
            CaptureEvent::WindowClosed => {
                self.feed(Input::WindowClosed);
                // With the client gone too, nothing will say the game ended
                if self.client_gone {
                    self.feed(Input::ClientGone);
                }
            }
            CaptureEvent::Failed(reason) => {
                log::info(format!("Recording failed: {reason}"));
                // A stream the system stopped (a display mode change as the
                // player tabs out) gets the window's next look, a few times
                let retry = self.session.as_mut().is_some_and(|session| {
                    session.failures += 1;
                    session.failures <= MAX_CAPTURE_FAILURES
                });
                self.feed(if retry {
                    Input::WindowClosed
                } else {
                    Input::CaptureFailed
                });
            }
            CaptureEvent::SourceLost(source) => {
                log::info(format!(
                    "Recording lost a source and goes on without it: {source}"
                ));
            }
        }
    }

    fn start_capture(&mut self, game_id: i64) {
        let Some(window) = self.window.take() else {
            return;
        };
        let found = format!("window {} at {}x{}", window.id, window.width, window.height);
        match self.open_session(game_id, window) {
            Ok(session) => {
                log::info(format!(
                    "Recording game {game_id} from {found}, encoded at {}x{}",
                    session.size.0, session.size.1
                ));
                if let Some(settings) = crate::diagnostics::league_display_settings() {
                    log::info(format!("League's display settings: {settings}"));
                }
                self.session = Some(session);
                self.set_status(RecordingStatus::Recording { game_id });
            }
            Err(reason) => {
                log::info(format!("Recording could not start: {reason}"));
                self.state = State::Idle;
                self.set_status(RecordingStatus::NotRecorded {
                    game_id: Some(game_id),
                    reason: format!("Recording could not start: {reason}"),
                });
            }
        }
    }

    fn open_session(&self, game_id: i64, window: WindowInfo) -> Result<Session, String> {
        let settings = self.env.settings();
        let folder = self.env.folder(&settings).map_err(|e| e.to_string())?;
        let partial = finish::partial_path(&folder, game_id);
        std::fs::create_dir_all(partial.parent().expect("in games/")).map_err(|e| e.to_string())?;
        let (width, height) = output_size((window.width, window.height), settings.quality);
        let sidecar = Sidecar {
            game_id,
            width,
            height,
            fps: settings.quality.fps(),
            offset_ms: None,
        };
        finish::write_sidecar(&partial, &sidecar).map_err(|e| e.to_string())?;

        let t0 = Instant::now();
        let (tx, rx) = mpsc::channel();
        let sink = MuxSink::new(tx);
        let origin_us = Arc::new(AtomicI64::new(NO_ORIGIN));

        let mut mixer = Mixer::new();
        let gain = |source: super::settings::AudioSource| {
            source.enabled.then_some(source.volume as f32 / 100.0)
        };
        let caps = self.recorder.capabilities();
        let desktop = gain(settings.desktop_audio).filter(|_| caps.desktop_audio);
        let inputs = Inputs {
            desktop: desktop.map(|g| (settings.desktop_device.clone(), mixer.input(g))),
            mic: gain(settings.mic_audio).map(|g| (settings.mic_device.clone(), mixer.input(g))),
        };
        let has_audio = inputs.desktop.is_some() || inputs.mic.is_some();
        let pipeline = if has_audio {
            let encoder = self.recorder.new_aac_encoder().map_err(|e| e.0)?;
            Some(AudioPipeline::start(mixer, encoder, sink.clone(), t0))
        } else {
            None
        };
        let mux = {
            let (partial, origin) = (partial.clone(), origin_us.clone());
            std::thread::Builder::new()
                .name("bmt-recording-mux".into())
                .spawn(move || mux(rx, &partial, &origin, has_audio))
                .map_err(|e| e.to_string())?
        };
        let mut session = Session {
            game_id,
            t0,
            capture: None,
            sink,
            inputs,
            size: (width, height),
            failures: 0,
            pipeline,
            mux,
            origin_us,
            game_zero: GameZero::default(),
            partial,
            folder,
            sidecar,
        };
        match self.capture(&session, window) {
            Ok(capture) => {
                session.capture = Some(capture);
                Ok(session)
            }
            Err(reason) => {
                // Ends the mux thread and drops the empty file
                self.close_session(session).ok();
                Err(reason)
            }
        }
    }

    /// A capture of `window` into the session's file, on its clock and size.
    fn capture(
        &self,
        session: &Session,
        window: WindowInfo,
    ) -> Result<Box<dyn ActiveCapture>, String> {
        let events = self.tx.clone();
        self.recorder
            .start(StartRequest {
                window,
                quality: self.env.settings().quality,
                size: session.size,
                t0: session.t0,
                sink: session.sink.clone(),
                audio: session.inputs.request(),
                on_event: Arc::new(move |event| {
                    let _ = events.send(Message::Capture(event));
                }),
            })
            .map_err(|e| e.0)
    }

    fn pause_capture(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Some(mut capture) = session.capture.take()
            && let Err(err) = capture.stop()
        {
            log::info(format!("Stopping the capture: {}", err.0));
        }
        log::info(format!(
            "Capture of game {} stopped; recording goes on when its window is back",
            session.game_id
        ));
    }

    fn resume_capture(&mut self) {
        let (Some(window), Some(session)) = (self.window.take(), self.session.as_ref()) else {
            return;
        };
        let found = format!("window {} at {}x{}", window.id, window.width, window.height);
        match self.capture(session, window) {
            Ok(capture) => {
                log::info(format!(
                    "The game's window is back ({found}); recording goes on"
                ));
                if let Some(session) = self.session.as_mut() {
                    session.capture = Some(capture);
                }
            }
            Err(reason) => {
                log::info(format!("Recording could not go on: {reason}"));
                self.feed(Input::CaptureFailed);
            }
        }
    }

    fn finalize(&mut self, game_id: i64) {
        self.set_status(RecordingStatus::Saving { game_id });
        let outcome = match self.session.take() {
            Some(session) => self.close_session(session),
            None => Err("nothing was captured".into()),
        };
        self.feed(Input::Finalized);
        match outcome {
            Ok(()) => {
                self.env.game_saved(game_id);
                self.idle_status();
            }
            Err(reason) => {
                log::info(format!("Game {game_id} was not saved: {reason}"));
                self.set_status(RecordingStatus::NotRecorded {
                    game_id: Some(game_id),
                    reason: format!("This game's recording could not be saved: {reason}"),
                });
            }
        }
    }

    fn close_session(&self, mut session: Session) -> Result<(), String> {
        if let Some(capture) = session.capture.as_mut()
            && let Err(err) = capture.stop()
        {
            log::info(format!("Stopping the capture: {}", err.0));
        }
        if let Some(mut pipeline) = session.pipeline.take() {
            pipeline.stop();
        }
        // Every sender is gone once these are dropped, which ends the mux thread
        drop(session.capture);
        drop(session.pipeline);
        drop(session.sink);
        drop(session.inputs);
        let format = session
            .mux
            .join()
            .map_err(|_| "the writer stopped unexpectedly".to_string())?
            .map_err(|e| e.to_string())?;
        let Some(format) = format else {
            finish::discard(&session.partial);
            return Err("no video reached the file".into());
        };
        let origin = session.origin_us.load(Ordering::SeqCst);
        let offset_ms = match (origin != NO_ORIGIN)
            .then(|| session.game_zero.video_offset_ms(origin))
            .flatten()
        {
            Some(offset_ms) => offset_ms,
            None => {
                log::info("No game clock reading during the recording; events line up at 0");
                0
            }
        };
        let sidecar = Sidecar {
            width: format.width,
            height: format.height,
            offset_ms: Some(offset_ms),
            ..session.sidecar
        };
        self.finish(&session.folder, &session.partial, &sidecar)
    }

    /// Clips, the full game if kept, then the folder brought within its limits.
    fn finish(&self, folder: &Path, partial: &Path, sidecar: &Sidecar) -> Result<(), String> {
        let settings = self.env.settings();
        let db = self.env.db().ok_or("the database is closed")?;
        let kept = finish::finish_game(db, &settings, folder, partial, sidecar, self.env.now_ms())
            .map_err(|e| e.to_string())?;
        log::info(format!(
            "Game {} saved: {} clip(s){}",
            sidecar.game_id,
            kept.clips,
            if kept.full_game {
                " and the full game"
            } else {
                ""
            }
        ));
        self.retention(folder, &settings);
        Ok(())
    }

    fn retention(&self, folder: &Path, settings: &RecordingSettings) {
        let Some(db) = self.env.db() else {
            return;
        };
        let now = self.env.now_ms();
        let result =
            db.with(|conn| retention::apply(conn, folder, settings.retention_limits(), now));
        match result {
            Ok(gone) if !gone.is_empty() => {
                log::info(format!(
                    "Retention deleted {} recording(s) or clip(s)",
                    gone.len()
                ));
            }
            Ok(_) => {}
            Err(err) => log::info(format!("Retention failed: {}", err.message)),
        }
    }

    /// At start: captures a crash left behind are finished as if their game
    /// had just ended, then the folder is brought within its limits.
    fn recover(&self) {
        let settings = self.env.settings();
        let Ok(folder) = self.env.folder(&settings) else {
            return;
        };
        for (partial, sidecar) in finish::leftover_captures(&folder) {
            match self.finish(&folder, &partial, &sidecar) {
                Ok(()) => self.env.game_saved(sidecar.game_id),
                Err(err) => {
                    log::info(format!(
                        "A capture left by a crash could not be saved: {err}"
                    ));
                    finish::discard(&partial);
                }
            }
        }
        self.retention(&folder, &settings);
    }
}

/// The mux thread: everything the capture and the audio thread encode, into
/// one crash-safe fragmented file. Waits for the video's format (and the
/// audio's, when there is audio) before creating the file. Answers the
/// video format once the file holds video, none when nothing arrived.
fn mux(
    rx: Receiver<MuxMessage>,
    path: &Path,
    origin_us: &AtomicI64,
    has_audio: bool,
) -> io::Result<Option<VideoFormat>> {
    let mut video_format = None;
    let mut audio_format = None;
    let mut early = Vec::new();
    let mut writer: Option<FragmentWriter> = None;
    for message in rx {
        if writer.is_none() {
            match message {
                MuxMessage::VideoFormat(format) => video_format = Some(format),
                MuxMessage::AudioFormat(format) => audio_format = Some(format),
                other => early.push(other),
            }
            let ready = video_format.is_some() && (audio_format.is_some() || !has_audio);
            if ready {
                let created = FragmentWriter::create(
                    path,
                    video_format.as_ref().expect("checked"),
                    audio_format.as_ref(),
                )?;
                writer = Some(created);
                for message in early.drain(..) {
                    push(writer.as_mut().expect("just made"), message, origin_us)?;
                }
            }
            continue;
        }
        if let MuxMessage::VideoFormat(format) = &message
            && video_format
                .as_ref()
                .is_some_and(|first| first.avcc != format.avcc)
        {
            log::warn(format!(
                "recording: the video format changed mid-game ({}x{}); the file keeps its first",
                format.width, format.height
            ));
        }
        push(writer.as_mut().expect("checked"), message, origin_us)?;
    }
    match writer {
        Some(writer) => {
            writer.finish()?;
            Ok(video_format)
        }
        None => Ok(None),
    }
}

fn push(writer: &mut FragmentWriter, message: MuxMessage, origin_us: &AtomicI64) -> io::Result<()> {
    match message {
        MuxMessage::Video(packet) => writer.push_video(packet)?,
        MuxMessage::Audio(packet) => writer.push_audio(packet)?,
        // Each capture after a window comes back announces its format again;
        // every capture encodes at the game's one size, so it matches
        MuxMessage::VideoFormat(_) | MuxMessage::AudioFormat(_) => {}
    }
    if origin_us.load(Ordering::SeqCst) == NO_ORIGIN
        && let Some(origin) = writer.video_origin_us()
    {
        origin_us.store(origin, Ordering::SeqCst);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;
    use crate::recording::capture::{
        AacEncoder, AudioDevice, AudioFormat, Capabilities, CaptureError, Packet,
    };
    use crate::recording::media;
    use crate::recording::settings::Keep;

    const AVCC: &str =
        "0142c00dffe100186742c00dd90141fb0110000003001000000303c0f142a48001000568cb83cb20";

    /// A window that turns up on the second look, and a capture that sends 30
    /// frames a second with a keyframe each second, plus a tone on game audio.
    type OnEvent = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

    struct FakeRecorder {
        screen: PermissionState,
        looks: AtomicUsize,
        /// The window is gone from the list: closed, or not back yet
        hidden: AtomicBool,
        starts: AtomicUsize,
        /// The latest capture's way to report, so a test can close its window
        events: Mutex<Option<OnEvent>>,
        /// Looks that see the window at 1x1 before its real size
        tiny_looks: usize,
    }

    impl FakeRecorder {
        fn new(screen: PermissionState, looks: usize) -> Self {
            Self {
                screen,
                looks: AtomicUsize::new(looks),
                hidden: AtomicBool::new(false),
                starts: AtomicUsize::new(0),
                events: Mutex::default(),
                tiny_looks: 0,
            }
        }
    }

    struct FakeCapture {
        running: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl ActiveCapture for FakeCapture {
        fn stop(&mut self) -> Result<(), CaptureError> {
            self.running.store(false, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                thread.join().ok();
            }
            Ok(())
        }
    }

    struct FakeAac(usize);

    impl AacEncoder for FakeAac {
        fn format(&self) -> AudioFormat {
            AudioFormat {
                sample_rate: 48_000,
                channels: 2,
                asc: vec![0x11, 0x90],
            }
        }
        fn encode(&mut self, pcm: &[f32]) -> Result<Vec<Vec<u8>>, CaptureError> {
            self.0 += pcm.len();
            let frames = self.0 / 2048;
            self.0 %= 2048;
            Ok((0..frames).map(|_| vec![0x21, 0x10, 0x04]).collect())
        }
    }

    impl Recorder for FakeRecorder {
        fn find_window(&self, title: &str) -> Result<Option<WindowInfo>, CaptureError> {
            assert_eq!(title, GAME_WINDOW_TITLE);
            let looks = self.looks.fetch_add(1, Ordering::SeqCst);
            let shown = looks >= 1 && !self.hidden.load(Ordering::SeqCst);
            // The first looks after the window opens can see it at 1x1
            let tiny = looks < 1 + self.tiny_looks;
            Ok(shown.then_some(WindowInfo {
                id: 1,
                pid: 2,
                width: if tiny { 1 } else { 1280 },
                height: if tiny { 1 } else { 720 },
            }))
        }
        fn start(&self, request: StartRequest) -> Result<Box<dyn ActiveCapture>, CaptureError> {
            assert_eq!(request.size, (1280, 720));
            self.starts.fetch_add(1, Ordering::SeqCst);
            *self.events.lock().unwrap() = Some(request.on_event.clone());
            let running = Arc::new(AtomicBool::new(true));
            let alive = running.clone();
            let thread = std::thread::spawn(move || {
                let avcc = (0..AVCC.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&AVCC[i..i + 2], 16).unwrap())
                    .collect();
                request.sink.video_format(VideoFormat {
                    width: 320,
                    height: 240,
                    avcc,
                });
                // On the session's clock: a capture that resumes picks up
                // at the time it starts, with a keyframe as an encoder does
                let mut frame = (request.t0.elapsed().as_micros() / 33_333) as i64;
                let first = frame;
                while alive.load(Ordering::SeqCst) {
                    let due = request.t0 + Duration::from_micros(frame as u64 * 33_333);
                    if let Some(wait) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                    request.sink.video(Packet {
                        pts_us: frame * 33_333,
                        keyframe: frame == first || frame % 30 == 0,
                        data: vec![0, 0, 0, 2, 0x65, frame as u8],
                    });
                    if let Some((_, desktop)) = &request.audio.desktop {
                        desktop.push(&[0.25; 1600]);
                    }
                    frame += 1;
                }
            });
            Ok(Box::new(FakeCapture {
                running,
                thread: Some(thread),
            }))
        }
        fn new_aac_encoder(&self) -> Result<Box<dyn AacEncoder>, CaptureError> {
            Ok(Box::new(FakeAac(0)))
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                screen: self.screen,
                microphone: PermissionState::Granted,
                keyboard: PermissionState::NotNeeded,
                desktop_audio: true,
                desktop_audio_reason: None,
                supported: true,
                unsupported_reason: None,
            }
        }
        fn request_screen_permission(&self) -> PermissionState {
            self.screen
        }
        fn request_microphone_permission(&self) -> PermissionState {
            PermissionState::Granted
        }
        fn mic_devices(&self) -> Vec<AudioDevice> {
            Vec::new()
        }
    }

    struct TestEnv {
        dir: PathBuf,
        db: Database,
        statuses: Mutex<Vec<RecordingStatus>>,
        saved: Mutex<Sender<i64>>,
        /// Lookups of the game's id that answer none before one answers 42
        unnamed_lookups: AtomicUsize,
        /// The Settings switch
        enabled: AtomicBool,
    }

    impl RecordingEnv for TestEnv {
        fn settings(&self) -> RecordingSettings {
            RecordingSettings {
                enabled: self.enabled.load(Ordering::SeqCst),
                keep: Keep::Both,
                ..Default::default()
            }
        }
        fn folder(&self, _: &RecordingSettings) -> io::Result<PathBuf> {
            Ok(self.dir.join("recordings"))
        }
        fn db(&self) -> Option<&Database> {
            Some(&self.db)
        }
        fn now_ms(&self) -> i64 {
            1_700_000_000_000
        }
        fn live_game_id(&self) -> Option<i64> {
            let left = self.unnamed_lookups.load(Ordering::SeqCst);
            if left > 0 {
                self.unnamed_lookups.store(left - 1, Ordering::SeqCst);
                return None;
            }
            Some(42)
        }
        fn status_changed(&self, status: &RecordingStatus) {
            self.statuses.lock().unwrap().push(status.clone());
        }
        fn game_saved(&self, game_id: i64) {
            self.saved.lock().unwrap().send(game_id).unwrap();
        }
    }

    fn env(name: &str) -> (Arc<TestEnv>, Receiver<i64>) {
        let dir = std::env::temp_dir().join(format!("bmt-rec-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let env = Arc::new(TestEnv {
            db: Database::open(&dir, 0).unwrap(),
            dir,
            statuses: Mutex::default(),
            saved: Mutex::new(tx),
            unnamed_lookups: AtomicUsize::new(0),
            enabled: AtomicBool::new(true),
        });
        (env, rx)
    }

    #[test]
    fn a_game_is_captured_and_kept_as_a_seekable_file_with_its_clock_offset() {
        let (env, saved) = env("game");
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 0));
        // A bookmark at game time 1 s: inside the 2 s video
        env.db
            .with(|conn| {
                conn.execute(
                    "INSERT INTO game_events (game_id, seq, kind, game_time_ms)
                     VALUES (42, 1000000, 'Bookmark', 1000)",
                    [],
                )
            })
            .unwrap();
        let service = RecordingService::start(recorder, env.clone());
        service.client_status(LcuStatus::Connected);
        service.client_status(LcuStatus::Ingame);
        // The window turns up on the next second's look
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(service.status(), RecordingStatus::Recording { .. }) {
            assert!(
                Instant::now() < deadline,
                "never started: {:?}",
                service.status()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let recording = Instant::now();
        // The loading screen: the game answers, its clock not started
        service.game_polled(42, 0.0, recording);
        std::thread::sleep(Duration::from_millis(500));
        let polled = Instant::now();
        service.game_polled(42, 0.25, polled);
        // How far into the video the poll came, as the clock measured it: a
        // busy machine oversleeps
        let into_video = (polled - recording).as_millis() as i64;
        std::thread::sleep(Duration::from_millis(1800));
        service.client_status(LcuStatus::Connected);
        assert_eq!(saved.recv_timeout(Duration::from_secs(10)), Ok(42));

        let games = env.dir.join("recordings/games");
        assert!(!games.join("42.partial.mp4").exists());
        assert!(!games.join("42.partial.json").exists());
        let movie = media::read(&games.join("42.mp4")).unwrap();
        let duration = media::duration_ms(&movie);
        assert!((1800..=2800).contains(&duration), "{duration} ms");
        assert!(movie.audio.as_ref().is_some_and(|a| !a.samples.is_empty()));
        let (offset, stored_ms, fps): (i64, i64, u32) = env
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT video_offset_ms, duration_ms, fps FROM recordings WHERE game_id = 42",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
            })
            .unwrap();
        assert_eq!((stored_ms, fps), (duration as i64, 60));
        // Asked at game time 0.25 s, that far into the video: the video
        // began a moment before its status said so. The loading screen's
        // poll, read with the clock still at 0, doesn't count
        let expected = into_video - 250;
        assert!(
            (expected - 50..=expected + 300).contains(&offset),
            "{offset} against {expected}"
        );
        // The bookmark's clip: cut from the start (15 s before it is before
        // the video), linked to the kept full game
        let (kind, start, end, linked, clip_path): (String, i64, i64, bool, String) = env
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT kind, start_ms, end_ms,
                            recording_id = (SELECT id FROM recordings WHERE game_id = 42), path
                     FROM clips WHERE game_id = 42",
                    [],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
            })
            .unwrap();
        assert_eq!((kind.as_str(), start, linked), ("bookmark", 0, true));
        assert!(end > 1000 && end as u64 <= duration + 50, "{end}");
        assert!(media::read(Path::new(&clip_path)).is_ok());
        let statuses = env.statuses.lock().unwrap().clone();
        let names: Vec<_> = statuses
            .iter()
            .map(|s| {
                format!("{s:?}")
                    .split([' ', '{'])
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(names, ["Ready", "Waiting", "Recording", "Saving", "Ready"]);
        std::fs::remove_dir_all(&env.dir).ok();
    }

    /// League replaces its window as it goes fullscreen, and again each time
    /// the player tabs out and back: one file covers the game, and the time
    /// the window was gone stays in it, so events still line up.
    #[test]
    fn a_window_that_goes_and_comes_back_mid_game_stays_one_recording() {
        let (env, saved) = env("window-back");
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 1));
        let service = RecordingService::start(recorder.clone(), env.clone());
        service.client_status(LcuStatus::Ingame);
        let deadline = Instant::now() + Duration::from_secs(5);
        while recorder.starts.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        let started = Instant::now();
        std::thread::sleep(Duration::from_millis(300));
        let polled = Instant::now();
        service.game_polled(42, 30.0, polled);
        let into_video = (polled - started).as_millis() as i64;
        std::thread::sleep(Duration::from_millis(900));
        recorder.hidden.store(true, Ordering::SeqCst);
        let close = recorder.events.lock().unwrap().clone().unwrap();
        close(CaptureEvent::WindowClosed);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            recorder.starts.load(Ordering::SeqCst),
            1,
            "waits while gone"
        );
        assert_eq!(service.status(), RecordingStatus::Recording { game_id: 42 });
        recorder.hidden.store(false, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(5);
        while recorder.starts.load(Ordering::SeqCst) < 2 {
            assert!(Instant::now() < deadline, "never resumed");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(1000));
        let wall = started.elapsed().as_millis() as u64;
        service.client_status(LcuStatus::Connected);
        assert_eq!(saved.recv_timeout(Duration::from_secs(10)), Ok(42));

        let movie = media::read(&env.dir.join("recordings/games/42.mp4")).unwrap();
        let duration = media::duration_ms(&movie);
        // The gap is kept, not closed up: the file runs as long as the game did
        assert!(
            duration + 300 >= wall && duration <= wall + 300,
            "{duration} ms of {wall} ms"
        );
        let (rows, offset): (i64, i64) = env
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT COUNT(*), MAX(video_offset_ms) FROM recordings WHERE game_id = 42",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
            })
            .unwrap();
        assert_eq!(rows, 1);
        // Read at game time 30 s, as far into the video as the clock measured
        let expected = into_video - 30_000;
        assert!(
            (expected - 50..=expected + 300).contains(&offset),
            "{offset} against {expected}"
        );
        std::fs::remove_dir_all(&env.dir).ok();
    }

    /// League's window is 1x1 for a moment as the game loads. Recording waits
    /// for its real size, which the whole game is then encoded at.
    #[test]
    fn a_window_still_at_1x1_is_not_recorded_from() {
        let (env, _saved) = env("tiny");
        let recorder = Arc::new(FakeRecorder {
            tiny_looks: 2,
            ..FakeRecorder::new(PermissionState::Granted, 1)
        });
        let service = RecordingService::start(recorder.clone(), env.clone());
        service.client_status(LcuStatus::Ingame);
        let deadline = Instant::now() + Duration::from_secs(6);
        while recorder.starts.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        // The fake asserts every capture's size is the real window's
        assert!(recorder.looks.load(Ordering::SeqCst) >= 3);
        std::fs::remove_dir_all(&env.dir).ok();
    }

    /// The client's status can say "in game" a moment before its session
    /// names the game; the recorder waits for the name instead of skipping.
    #[test]
    fn a_game_named_after_its_status_still_records() {
        let (env, _saved) = env("unnamed");
        env.unnamed_lookups.store(2, Ordering::SeqCst);
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 1));
        let service = RecordingService::start(recorder, env.clone());
        service.client_status(LcuStatus::Ingame);
        let deadline = Instant::now() + Duration::from_secs(6);
        while service.status() != (RecordingStatus::Recording { game_id: 42 }) {
            assert!(
                Instant::now() < deadline,
                "never started: {:?}",
                service.status()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Leaving the game before it's named records nothing
        let (left, _saved) = super::tests::env("unnamed-left");
        left.unnamed_lookups.store(usize::MAX, Ordering::SeqCst);
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 1));
        let quiet = RecordingService::start(recorder, left.clone());
        quiet.client_status(LcuStatus::Ingame);
        quiet.client_status(LcuStatus::Connected);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(quiet.status(), RecordingStatus::Ready);
        drop(service);
    }

    /// Recording switched on in the middle of a game records the rest of it.
    #[test]
    fn a_game_already_on_is_recorded_once_recording_is_switched_on() {
        let (env, _saved) = env("switched-on");
        env.enabled.store(false, Ordering::SeqCst);
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 1));
        let service = RecordingService::start(recorder.clone(), env.clone());
        service.client_status(LcuStatus::Ingame);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            recorder.starts.load(Ordering::SeqCst),
            0,
            "recording is off"
        );
        assert_eq!(service.status(), RecordingStatus::Off);
        env.enabled.store(true, Ordering::SeqCst);
        service.settings_changed();
        let deadline = Instant::now() + Duration::from_secs(6);
        while service.status() != (RecordingStatus::Recording { game_id: 42 }) {
            assert!(
                Instant::now() < deadline,
                "never started: {:?}",
                service.status()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Out of the game, switching it on starts nothing
        let (idle, _saved) = super::tests::env("switched-on-idle");
        idle.enabled.store(false, Ordering::SeqCst);
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 1));
        let quiet = RecordingService::start(recorder.clone(), idle.clone());
        quiet.client_status(LcuStatus::Ingame);
        quiet.client_status(LcuStatus::Connected);
        // Both read while the switch is still off
        std::thread::sleep(Duration::from_millis(500));
        idle.enabled.store(true, Ordering::SeqCst);
        quiet.settings_changed();
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(recorder.starts.load(Ordering::SeqCst), 0);
        assert_eq!(quiet.status(), RecordingStatus::Ready);
        drop(service);
        std::fs::remove_dir_all(&env.dir).ok();
        std::fs::remove_dir_all(&idle.dir).ok();
    }

    /// A force-quit mid-game leaves the fragmented capture and its sidecar;
    /// the next start finishes it like any other game.
    #[test]
    fn a_capture_a_crash_left_is_finished_at_the_next_start() {
        let (env, saved) = env("crash");
        let folder = env.dir.join("recordings");
        let partial = finish::partial_path(&folder, 42);
        std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
        let avcc = (0..AVCC.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&AVCC[i..i + 2], 16).unwrap())
            .collect();
        let format = VideoFormat {
            width: 320,
            height: 240,
            avcc,
        };
        let mut writer = FragmentWriter::create(&partial, &format, None).unwrap();
        for frame in 0..100i64 {
            writer
                .push_video(Packet {
                    pts_us: frame * 33_333,
                    keyframe: frame % 30 == 0,
                    data: vec![0, 0, 0, 2, 0x65, frame as u8],
                })
                .unwrap();
        }
        // Killed here: no finish, so only the closed fragments are on disk
        drop(writer);
        finish::write_sidecar(
            &partial,
            &Sidecar {
                game_id: 42,
                width: 320,
                height: 240,
                fps: 30,
                offset_ms: Some(-29_000),
            },
        )
        .unwrap();
        env.db
            .with(|conn| {
                conn.execute(
                    "INSERT INTO game_events (game_id, seq, kind, game_time_ms)
                     VALUES (42, 1000000, 'Bookmark', 30000)",
                    [],
                )
            })
            .unwrap();
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 0));
        let _service = RecordingService::start(recorder, env.clone());
        assert_eq!(saved.recv_timeout(Duration::from_secs(10)), Ok(42));
        assert!(!partial.exists());
        let (duration, offset, clips): (i64, i64, i64) = env
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT duration_ms, video_offset_ms,
                            (SELECT COUNT(*) FROM clips WHERE game_id = 42)
                     FROM recordings WHERE game_id = 42",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
            })
            .unwrap();
        // Three whole seconds were closed into fragments before the kill
        assert!((1900..=3100).contains(&duration), "{duration} ms");
        assert_eq!((offset, clips), (-29_000, 1));
        std::fs::remove_dir_all(&env.dir).ok();
    }

    #[test]
    fn the_game_clock_runs_on_from_the_last_poll_and_goes_quiet_after_it() {
        let (env, _saved) = env("clock");
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Granted, 0));
        let service = RecordingService::start(recorder, env.clone());
        assert_eq!(service.game_clock(), None);
        service.game_polled(42, 100.0, Instant::now() - Duration::from_millis(1500));
        let (game, ms) = service.game_clock().unwrap();
        assert_eq!(game, 42);
        assert!((101_500..=101_700).contains(&ms), "{ms}");
        service.game_polled(42, 100.0, Instant::now() - Duration::from_secs(11));
        assert_eq!(
            service.game_clock(),
            None,
            "a reading this old is a finished game"
        );
        std::fs::remove_dir_all(&env.dir).ok();
    }

    #[test]
    fn a_missing_screen_grant_skips_the_game_and_says_so() {
        let (env, saved) = env("lost");
        let recorder = Arc::new(FakeRecorder::new(PermissionState::Denied, 1));
        let service = RecordingService::start(recorder, env.clone());
        service.client_status(LcuStatus::Ingame);
        std::thread::sleep(Duration::from_millis(1500));
        match service.status() {
            RecordingStatus::NotRecorded { game_id, reason } => {
                assert_eq!(game_id, Some(42));
                assert!(reason.contains("not being recorded"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
        service.client_status(LcuStatus::Connected);
        assert!(saved.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(!env.dir.join("recordings/games").exists());
        std::fs::remove_dir_all(&env.dir).ok();
    }
}
