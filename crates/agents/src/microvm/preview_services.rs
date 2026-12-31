use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};

use super::backend::{GuestLayerDisk, VmStream};
use super::preview::locked;
use super::preview_forward::{Gated, set_guest_read_timeout, set_guest_timeout};
use super::task_protocol::read_frame;

const REQUEST_MAGIC: &[u8; 4] = b"GVS1";
const BUSY_REPLY: &[u8] = b"BUS1";
const REFUSED_REPLY: &[u8] = b"LCH1";
pub const MAX_PREVIEW_SERVICES_REQUEST_BYTES: usize = 512 * 1024;
const MAX_FRAME_BYTES: usize = 128 * 1024;
const MAX_DETAIL_CHARS: usize = 300;
const POLL: Duration = Duration::from_millis(200);
const BUSY_WAIT: Duration = Duration::from_secs(10);
const FIRST_REPLY_WAIT: Duration = Duration::from_secs(60);
const START_WAIT: Duration = Duration::from_secs(15 * 60);
const FROZEN_LIMIT: Duration = Duration::from_secs(240);
const FREEZE_REQUEST: &[u8] = br#"{"action":"freeze"}"#;
const THAW_REQUEST: &[u8] = br#"{"action":"thaw"}"#;
const STATUS_PREFIX: &str = "gitvane: ";

#[derive(Clone)]
pub struct PreviewServicesLaunch {
    pub disk: GuestLayerDisk,
    pub plan: Vec<u8>,
    pub names: Vec<String>,
    pub directory: String,
    pub ports: Vec<PreviewServicePort>,
    pub state: Option<PreviewStateSlot>,
    pub script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewStateSlot {
    pub app_data: PathBuf,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewServicePort {
    pub service: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewServiceLine {
    Status(String),
    Output(Vec<u8>),
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum State {
    Starting,
    Running,
    Ready,
    Completed,
    Restarting,
    Failed,
    Stopped,
    LogEnded,
    Frozen,
    Listening,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    service: Option<String>,
    state: Option<State>,
    log: Option<String>,
    seconds: Option<f64>,
    unanswered: Option<u16>,
    code: Option<i64>,
    memory: Option<bool>,
    detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewServicesProgress {
    Waiting,
    Ready,
    Frozen,
    Failed(String),
}

pub struct PreviewServiceBoard {
    states: BTreeMap<String, Option<State>>,
    failed: Option<String>,
    open_line: Option<String>,
    frozen: bool,
    on_request: bool,
    listening: bool,
}

impl PreviewServiceBoard {
    pub fn new(names: &[String]) -> Self {
        Self {
            states: names.iter().map(|name| (name.clone(), None)).collect(),
            failed: None,
            open_line: None,
            frozen: false,
            on_request: false,
            listening: false,
        }
    }

    pub fn on_request(names: &[String]) -> Self {
        Self { on_request: true, ..Self::new(names) }
    }

    pub fn progress(&self) -> PreviewServicesProgress {
        if let Some(name) = &self.failed {
            return PreviewServicesProgress::Failed(name.clone());
        }
        if self.frozen {
            return PreviewServicesProgress::Frozen;
        }
        if self.on_request && !self.listening {
            return PreviewServicesProgress::Waiting;
        }
        match self.waiting().next() {
            Some(_) => PreviewServicesProgress::Waiting,
            None => PreviewServicesProgress::Ready,
        }
    }

    fn waiting(&self) -> impl Iterator<Item = &String> {
        self.states
            .iter()
            .filter(|(_, state)| match state {
                Some(State::Ready | State::Completed) => false,
                Some(_) => true,
                None => !self.on_request,
            })
            .map(|(name, _)| name)
    }

    fn first_waiting(&self) -> String {
        self.waiting().take(1).cloned().collect()
    }

    fn every_name(&self) -> String {
        self.states.keys().cloned().collect::<Vec<_>>().join(", ")
    }

    pub fn apply(&mut self, frame: &[u8]) -> Result<Vec<PreviewServiceLine>> {
        let message: Message = serde_json::from_slice(frame).map_err(|_| invalid())?;
        let detail = message.detail.as_deref().map(shown);
        let Some(name) = message.service else {
            self.frozen |= message.state == Some(State::Frozen);
            self.listening |= message.state == Some(State::Listening);
            if message.state != Some(State::Failed) {
                return Ok(Vec::new());
            }
            let every_name = self.every_name();
            self.failed.get_or_insert(every_name);
            self.open_line = None;
            let mut lines = vec![status("the services could not be started".to_owned())];
            lines.extend(
                detail.map(|detail| PreviewServiceLine::Output(format!("{detail}\n").into_bytes())),
            );
            return Ok(lines);
        };
        if !self.states.contains_key(&name) {
            return Err(invalid());
        }
        if let Some(text) = message.log {
            return Ok(vec![self.output(&name, &text)]);
        }
        let state = message.state.ok_or_else(invalid)?;
        let line = match state {
            State::Listening => return Err(invalid()),
            State::Starting => "is starting".to_owned(),
            State::Running => "is running".to_owned(),
            State::Ready => match (message.unanswered, message.seconds) {
                (Some(port), _) => format!("did not answer on port {port}, continuing"),
                (None, Some(seconds)) => format!("is ready after {seconds:.1} s"),
                (None, None) => "is ready".to_owned(),
            },
            State::Completed => "has finished".to_owned(),
            State::Restarting | State::Failed => {
                let ended = match message.code {
                    Some(code) => format!(" with exit code {code}"),
                    None => String::new(),
                };
                let memory = match message.memory {
                    Some(true) => ", it ran out of memory",
                    Some(false) | None => "",
                };
                match state {
                    State::Failed => format!("failed{ended}{memory}"),
                    _ => format!("ended{ended}{memory}, restarting"),
                }
            }
            State::Stopped => "has stopped".to_owned(),
            State::LogEnded => "wrote too much, its later output is left out".to_owned(),
            State::Frozen => return Err(invalid()),
        };
        if state != State::LogEnded {
            self.states.insert(name.clone(), Some(state));
        }
        if state == State::Failed {
            self.failed.get_or_insert_with(|| name.clone());
        }
        self.open_line = None;
        let mut lines = vec![status(format!("service {name} {line}"))];
        lines.extend(detail.map(|detail| self.output(&name, &format!("{detail}\n"))));
        Ok(lines)
    }

    fn output(&mut self, name: &str, text: &str) -> PreviewServiceLine {
        let mut shown = String::with_capacity(text.len());
        if self.open_line.as_deref().is_some_and(|open| open != name) {
            shown.push('\n');
            self.open_line = None;
        }
        for segment in text.split_inclusive('\n') {
            if self.open_line.is_none() {
                shown.push('[');
                shown.push_str(name);
                shown.push_str("] ");
            }
            shown.push_str(segment);
            self.open_line = (!segment.ends_with('\n')).then(|| name.to_owned());
        }
        PreviewServiceLine::Output(shown.into_bytes())
    }
}

fn status(line: String) -> PreviewServiceLine {
    PreviewServiceLine::Status(format!("{STATUS_PREFIX}{line}\n"))
}

fn shown(detail: &str) -> String {
    detail.chars().filter(|character| !character.is_control()).take(MAX_DETAIL_CHARS).collect()
}

type ProgressReport = (PreviewServicesProgress, String);

#[derive(Default)]
struct ReportSlot {
    latest: Option<ProgressReport>,
    ended: bool,
}

#[derive(Default)]
struct Reports {
    slot: Mutex<ReportSlot>,
    changed: Condvar,
}

impl Reports {
    fn next(&self) -> Result<Option<ProgressReport>> {
        let quiet = |slot: &mut ReportSlot| slot.latest.is_none() && !slot.ended;
        let waited = self.changed.wait_timeout_while(locked(&self.slot), POLL, quiet);
        let (mut slot, _) = waited.map_err(|_| closed())?;
        match slot.latest.take() {
            None if slot.ended => Err(closed()),
            latest => Ok(latest),
        }
    }
}

struct Reporter(Arc<Reports>);

impl Reporter {
    fn replace(&self, report: ProgressReport) {
        locked(&self.0.slot).latest = Some(report);
        self.0.changed.notify_all();
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        locked(&self.0.slot).ended = true;
        self.0.changed.notify_all();
    }
}

pub struct PreviewServicesWatch {
    open: Arc<AtomicBool>,
    control: Mutex<Box<dyn VmStream>>,
    reports: Arc<Reports>,
}

impl PreviewServicesWatch {
    pub fn settle(
        &self,
        names: &[String],
        stopped: &dyn Fn() -> bool,
        tick: &dyn Fn(),
    ) -> Result<()> {
        let latest = locked(&self.reports.slot).latest.take();
        let every_name = names.join(", ");
        match latest {
            None | Some((PreviewServicesProgress::Ready | PreviewServicesProgress::Frozen, _)) => {
                Ok(())
            }
            Some((PreviewServicesProgress::Failed(service), _)) => {
                Err(Error::PreviewServiceFailed { service })
            }
            Some((PreviewServicesProgress::Waiting, next)) => {
                self.await_ready((next, &every_name), stopped, tick)
            }
        }
    }

    fn await_ready(
        &self,
        (mut waiting, every_name): (String, &str),
        stopped: &dyn Fn() -> bool,
        tick: &dyn Fn(),
    ) -> Result<()> {
        let deadline = Instant::now() + START_WAIT;
        loop {
            if stopped() {
                return Err(closed());
            }
            tick();
            let failed = |service: String| Error::PreviewServiceFailed { service };
            match self.reports.next().map_err(|_| failed(every_name.to_owned()))? {
                Some((PreviewServicesProgress::Ready | PreviewServicesProgress::Frozen, _)) => {
                    return Ok(());
                }
                Some((PreviewServicesProgress::Failed(name), _)) => return Err(failed(name)),
                Some((PreviewServicesProgress::Waiting, next)) => waiting = next,
                None => {}
            }
            if Instant::now() >= deadline {
                return Err(failed(waiting));
            }
        }
    }

    fn wait_frozen(&self, stopped: &dyn Fn() -> bool) -> Result<()> {
        let asked = Instant::now();
        while !stopped() && asked.elapsed() < FIRST_REPLY_WAIT {
            match self.reports.next()? {
                Some((PreviewServicesProgress::Frozen, _)) => return Ok(()),
                Some((PreviewServicesProgress::Failed(service), _)) => {
                    return Err(Error::PreviewServiceFailed { service });
                }
                Some(_) | None => {}
            }
        }
        Err(closed())
    }

    pub fn while_frozen(
        &self,
        stopped: &dyn Fn() -> bool,
        keep: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let mut stream = self.control.lock().map_err(|_| closed())?;
        send_action(&mut **stream, FREEZE_REQUEST)?;
        let held = self.wait_frozen(stopped);
        let frozen = Instant::now();
        let kept = held.and_then(|()| keep());
        send_action(&mut **stream, THAW_REQUEST)?;
        kept?;
        if frozen.elapsed() >= FROZEN_LIMIT {
            return Err(closed());
        }
        Ok(())
    }
}

fn send_action(stream: &mut dyn VmStream, action: &[u8]) -> Result<()> {
    let prefix = u32::try_from(action.len()).map_err(|_| invalid())?.to_be_bytes();
    stream.write_all(&[&prefix[..], action].concat()).map_err(|_| closed())
}

impl Drop for PreviewServicesWatch {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
    }
}

fn invalid() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

fn closed() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Stream, reason: MicroVmRefusal::GuestStreamClosed }
}

fn request(plan: &[u8]) -> Result<Vec<u8>> {
    let length = REQUEST_MAGIC.len() + plan.len();
    if length > MAX_PREVIEW_SERVICES_REQUEST_BYTES {
        return Err(invalid());
    }
    let prefix = u32::try_from(length).map_err(|_| invalid())?.to_be_bytes();
    Ok([&prefix[..], REQUEST_MAGIC, plan].concat())
}

fn frame(stream: &mut Box<dyn VmStream>, open: &dyn Fn() -> bool) -> Result<Vec<u8>> {
    read_frame(&mut Gated { inner: stream, open }, MAX_FRAME_BYTES, None)
}

fn follow(
    mut stream: Box<dyn VmStream>,
    first: Vec<u8>,
    mut board: PreviewServiceBoard,
    open: &AtomicBool,
    lines: &(dyn Fn(PreviewServiceLine) + Send + Sync),
    report: &Reporter,
) {
    let mut next = Ok(first);
    let mut reported = None;
    while let Ok(message) = next {
        let shown = match board.apply(&message) {
            Ok(shown) => shown,
            Err(error) => {
                lines(status(format!("the services sent an unreadable message: {error}")));
                return;
            }
        };
        for line in shown {
            lines(line);
        }
        let update = (board.progress(), board.first_waiting());
        if reported.as_ref() != Some(&update) {
            report.replace(update.clone());
            reported = Some(update);
        }
        next = frame(&mut stream, &|| open.load(Ordering::SeqCst));
    }
}

pub fn start_preview_services(
    connect: &dyn Fn() -> Result<Box<dyn VmStream>>,
    services: &PreviewServicesLaunch,
    lines: Arc<dyn Fn(PreviewServiceLine) + Send + Sync>,
    stopped: &dyn Fn() -> bool,
    tick: &dyn Fn(),
) -> Result<PreviewServicesWatch> {
    let request = request(&services.plan)?;
    let started = Instant::now();
    let (stream, first) = loop {
        let mut stream = connect()?;
        set_guest_timeout(&*stream, libc::SO_SNDTIMEO, FIRST_REPLY_WAIT)?;
        stream.write_all(&request).map_err(|_| closed())?;
        set_guest_read_timeout(&*stream, POLL)?;
        let asked = Instant::now();
        let waiting = || !stopped() && asked.elapsed() < FIRST_REPLY_WAIT;
        let reply = frame(&mut stream, &waiting)?;
        if reply != BUSY_REPLY {
            break (stream, reply);
        }
        if started.elapsed() >= BUSY_WAIT || stopped() {
            return Err(invalid());
        }
        std::thread::sleep(POLL);
    };
    if first == REFUSED_REPLY {
        return Err(invalid());
    }
    let board = match services.script {
        Some(_) => PreviewServiceBoard::on_request(&services.names),
        None => PreviewServiceBoard::new(&services.names),
    };
    let every_name = board.every_name();
    let open = Arc::new(AtomicBool::new(true));
    let writer = stream.try_clone_stream().map_err(|_| closed())?;
    let reports = Arc::new(Reports::default());
    let report = Reporter(Arc::clone(&reports));
    let follower = Arc::clone(&open);
    std::thread::Builder::new()
        .name("gitvane-preview-services".to_owned())
        .spawn(move || follow(stream, first, board, &follower, &*lines, &report))
        .map_err(|_| closed())?;
    let watch = PreviewServicesWatch { open, control: Mutex::new(writer), reports };
    watch.await_ready((every_name.clone(), &every_name), stopped, tick)?;
    Ok(watch)
}
