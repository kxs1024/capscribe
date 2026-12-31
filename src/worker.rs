//! The thread that owns the microphone and the speech model, so that the keyboard hook never waits for them.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::asr::{DEFAULT_THREADS, LoadError, Recognizer};
use crate::devices::Device;
use crate::dictionary::Entries;
use crate::meter::Meter;
use crate::microphone::{MicError, Microphone};
use crate::models::Speech;
use crate::priority::Raised;

/// How often a running recording is read.
const POLL: Duration = Duration::from_millis(20);

/// The number names the recording: events of a discarded one may still be on their way.
pub enum Command {
    /// The language of the next dictations, not of one that has begun. Also loads its model if it could not be loaded before
    /// or if there is a newer one.
    Use(Speech),
    /// The user's own words, from the next recognition on.
    Words(Entries),
    /// From this microphone, or from the default one.
    Start(u32, Option<Device>),
    Finish(u32),
    Discard,
}

pub enum Event {
    /// A model has been loaded for this language, or not. Comes once at the start and after a `Use` that starts
    /// loading, but not if a newer model has quietly taken the place of one that worked.
    Loaded(Result<&'static str, LoadError>),
    /// The bar for the next 40 ms, see [`Meter`].
    Level(u32, f32),
    MicFailed(u32, MicError),
    /// The answer to every `Finish`.
    Recognized(u32, Result<String, LoadError>),
}

/// `emit` is called on other threads. They end when the sender is dropped.
pub fn spawn(speech: Speech, emit: impl Fn(Event) + Send + Sync + 'static) -> std::io::Result<Sender<Command>> {
    let (sender, commands) = channel();
    std::thread::Builder::new().name("worker".to_owned()).spawn(move || run(speech, &commands, &Arc::new(emit)))?;
    Ok(sender)
}

fn load(speech: Speech) -> Result<Recognizer, LoadError> {
    let Some(file) = speech.file() else {
        let missing = LoadError::Read(ErrorKind::NotFound.into());
        return Err(if speech.model.is_outdated() { LoadError::Outdated } else { missing });
    };
    let result = Recognizer::load(&file, speech.language, DEFAULT_THREADS);
    match result {
        Err(LoadError::Format(_)) if speech.model.is_right(&file) => {
            speech.model.discard(&file, None);
            return result;
        }
        Err(LoadError::Format(_)) => speech.model.discard(&file, None),
        Err(LoadError::Language(_)) if !speech.model.is_right(&file) => {
            speech.model.discard(&file, Some(speech.language));
        }
        _ => return result,
    }
    load(speech) // there may be another one of another version
}

/// At most one model is in memory.
struct Engine {
    speech: Speech,
    /// The model of `speech` when it was loaded.
    file: Option<PathBuf>,
    recognizer: Option<Recognizer>,
    loading: Option<JoinHandle<Option<Recognizer>>>,
}

impl Engine {
    /// On its own thread, so that the microphone already works meanwhile.
    fn start(speech: Speech, previous: Option<Self>, emit: &Arc<impl Fn(Event) + Send + Sync + 'static>) -> Self {
        let emit = Arc::clone(emit);
        let file = speech.file();
        let loading = std::thread::spawn(move || {
            // The previous one leaves the memory before the new one takes its own.
            let worked = previous.is_some_and(|mut engine| engine.loaded().is_some() && engine.speech == speech);
            match load(speech) {
                Ok(recognizer) => {
                    if !worked {
                        emit(Event::Loaded(Ok(speech.language)));
                    }
                    Some(recognizer)
                }
                Err(e) => {
                    emit(Event::Loaded(Err(e)));
                    None
                }
            }
        });
        Self { speech, file, recognizer: None, loading: Some(loading) }
    }

    /// The model, unless it could not be loaded.
    fn loaded(&mut self) -> Option<Recognizer> {
        if let Some(loading) = self.loading.take() {
            self.recognizer = loading.join().ok().flatten();
        }
        self.recognizer.take()
    }

    fn transcribe(&mut self, audio: &[f32], words: &Entries) -> Result<String, LoadError> {
        // The user may have added the missing model by now.
        let recognizer = match self.loaded() {
            Some(recognizer) => recognizer,
            None => {
                self.file = self.speech.file();
                load(self.speech)?
            }
        };
        let recognizer = self.recognizer.insert(recognizer);
        recognizer.set_words(words);
        Ok(recognizer.transcribe(audio))
    }

    /// The model, unless it is still loading or could not be loaded.
    fn ready(&mut self) -> Option<&Recognizer> {
        if self.loading.as_ref().is_some_and(JoinHandle::is_finished) {
            self.recognizer = self.loaded();
        }
        self.recognizer.as_ref()
    }

    /// True if there is something to load for this language.
    fn needs(&mut self, speech: Speech) -> bool {
        let file = speech.file();
        if speech != self.speech || file.is_some() && file != self.file {
            return true;
        }
        // Waiting for one that is still loading would keep the microphone waiting too.
        self.ready().is_none() && self.loading.is_none() && file.is_some()
    }
}

fn run(speech: Speech, commands: &Receiver<Command>, emit: &Arc<impl Fn(Event) + Send + Sync + 'static>) {
    let mut engine = Engine::start(speech, None, emit);
    let mut words = Entries::default();
    // Chosen during a recording, which is still in the language before.
    let mut next = None;
    // Recognizing has much to do, so the priority is only raised until then.
    let mut recording: Option<(u32, Microphone, Raised)> = None;
    // What a microphone has recorded before it failed, until `Finish` or `Discard`.
    let mut rest = Vec::new();
    let mut meter = Meter::new();
    loop {
        let command = if recording.is_some() {
            match commands.recv_timeout(POLL) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            }
        };
        match command {
            Some(Command::Use(speech)) => next = Some(speech),
            Some(Command::Words(new)) => words = new,
            Some(Command::Start(id, device)) => {
                recording = None;
                rest.clear();
                match Microphone::start(device.as_ref()) {
                    Ok(mic) => {
                        meter = Meter::new();
                        recording = Some((id, mic, Raised::new()));
                    }
                    Err(e) => emit(Event::MicFailed(id, e)),
                }
            }
            Some(Command::Finish(id)) => {
                let rest = std::mem::take(&mut rest);
                let audio = recording.take().map_or(rest, |(_, mic, _)| mic.finish());
                emit(Event::Recognized(id, engine.transcribe(&audio, &words)));
            }
            Some(Command::Discard) => {
                recording = None;
                rest = Vec::new();
            }
            None => {}
        }
        if let Some((id, mut mic, raised)) = recording.take() {
            let detector = engine.ready().map(Recognizer::detector);
            let mut height = |samples: &[f32]| detector.as_ref().map_or(0.0, |detector| meter.height(samples, detector));
            match mic.poll(|samples| emit(Event::Level(id, height(samples)))) {
                Ok(()) => recording = Some((id, mic, raised)),
                Err(e) => {
                    rest = mic.finish();
                    emit(Event::MicFailed(id, e));
                }
            }
        }
        if recording.is_none()
            && rest.is_empty()
            && let Some(speech) = next.take()
            && engine.needs(speech)
        {
            engine = Engine::start(speech, Some(engine), emit);
        }
    }
}
