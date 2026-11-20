//! App shell: state shared by all workspaces, event routing, layout of the window.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bh3::config::AppConfig;
use bh3::library::Library;
use bh3::runtime::ModelName;
use bh3::server::{self, BonsaiInstall};
use bh3::service::{self, Command, Event, JobId, JobKind, ServiceHandle, StatusSnapshot};
use eframe::egui::{self, Align, Color32, Key, Layout, RichText};

use super::theme::{self, Palette};
use super::widgets::{self, icons};
use super::{
    camera_ws, chat, fix_ws, history_ws, library_ws, lora_panel, models_ws, nodes_ws, review_ws, server_ws, settings,
    setup, statusbar, topbar, write,
};

/// Area id of the toasts (a foreground layer that does not take Esc).
const TOASTS_ID: &str = "bh3-toasts";

/// The workspaces (icons in the sidebar).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Workspace {
    /// Pictures, what happens and a length: one button writes the prompt.
    Write,
    Review,
    Camera,
    Nodes,
    Fix,
    History,
    Chat,
    Library,
    /// LoRA trigger phrases: a message for Bonsai's chat that adds them to a prompt.
    Loras,
    /// A ComfyUI input copy of a video (24 fps, small, a part, with sound).
    Convert,
    /// A video to its prompt: Bonsai watches it shot by shot (its video input and still frames),
    /// then the prompt, the person or place changed when asked. First in the sidebar and the start
    /// page.
    #[default]
    Watch,
    /// A watched video's movements done by another subject, with no video in the render and no
    /// times inside a shot (Watch's video and watching, shared).
    CopyMotion,
    /// A watched video's motion on another subject WITH the video as <Video 1>, the ticked shots
    /// made into ComfyUI's input video (Watch's video and watching, shared).
    MotionTransfer,
    /// A prompt that works, written again with a new action.
    NewAction,
    Server,
    Settings,
}

impl Workspace {
    pub fn all() -> [Workspace; 16] {
        [
            Workspace::Watch,
            Workspace::MotionTransfer,
            Workspace::CopyMotion,
            Workspace::Write,
            Workspace::NewAction,
            Workspace::Review,
            Workspace::Camera,
            Workspace::Nodes,
            Workspace::Fix,
            Workspace::History,
            Workspace::Chat,
            Workspace::Library,
            Workspace::Loras,
            Workspace::Convert,
            Workspace::Server,
            Workspace::Settings,
        ]
    }
    pub fn label(&self) -> &'static str {
        match self {
            Workspace::Write => "Write",
            Workspace::Review => "Review",
            Workspace::Camera => "Camera",
            Workspace::Nodes => "Nodes",
            Workspace::Fix => "Fix",
            Workspace::Chat => "Chat",
            Workspace::Library => "Library",
            Workspace::Loras => "LoRAs",
            Workspace::Convert => "Convert",
            Workspace::Watch => "Watch",
            Workspace::CopyMotion => "Copy motion",
            Workspace::MotionTransfer => "Motion transfer",
            Workspace::NewAction => "New action",
            Workspace::History => "History",
            Workspace::Server => "Model",
            Workspace::Settings => "Settings",
        }
    }
    pub fn icon(&self) -> &'static str {
        use super::widgets::icons;
        match self {
            Workspace::Write => icons::WRITE,
            Workspace::Review => icons::REVIEW,
            Workspace::Camera => icons::CAMERA,
            Workspace::Nodes => icons::NODES,
            Workspace::Fix => icons::FIX,
            Workspace::Chat => icons::CHAT,
            Workspace::Library => icons::LIBRARY,
            Workspace::Loras => icons::LORAS,
            Workspace::Convert => icons::FILM_STRIP,
            Workspace::Watch => icons::WATCH,
            Workspace::CopyMotion => icons::COPY_MOTION,
            Workspace::MotionTransfer => icons::MOTION_TRANSFER,
            Workspace::NewAction => icons::NEW_ACTION,
            Workspace::History => icons::HISTORY,
            Workspace::Server => icons::SERVER,
            Workspace::Settings => icons::SETTINGS,
        }
    }
    /// What the workspace is for (shown next to its name in the top bar); `model` names the
    /// model the app talks to.
    pub fn subtitle(&self, model: &ModelName) -> String {
        let text = match self {
            Workspace::Write => "Pictures and what happens: one button writes and checks the H3 prompt",
            Workspace::Review => "A render beside its reference video: what each shot got wrong",
            Workspace::Camera => "Each shot's camera in 3D: where it stands, how high, how it moves",
            Workspace::Nodes => "Build a prompt as a graph of pictures, people and a shot",
            Workspace::Fix => "Fix a prompt, also from a render of it: every fix becomes a version",
            Workspace::Chat => "Talk with {model}",
            Workspace::Library => "System prompts, templates, fixes and guides",
            Workspace::Loras => "Your LoRAs, their trigger phrases, and rules to paste into the chat",
            Workspace::Convert => "A video as a ComfyUI input: 24 fps, small, one shot or all, with its sound",
            Workspace::Watch => "A video to its prompt, step by step: {model} watches it, you change what you like",
            Workspace::CopyMotion => {
                "A video's movements done by the subject of a picture: no video in ComfyUI, each movement given time"
            }
            Workspace::NewAction => "A prompt that works, written again with another action in your words",
            Workspace::MotionTransfer => {
                "A video's motion on the subject of a picture, with the video as reference: the prompt and ComfyUI's input video"
            }
            Workspace::History => "Every prompt written, with its check",
            Workspace::Server => "The model server: which model runs, its files and the GPU",
            Workspace::Settings => "Look, prompt writing and the model server",
        };
        model.fill(text)
    }
    /// From a name like `write`, `chat`, `model` / `server` (`bonsai`: the page's old name).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            // The Motion page is gone: a saved `motion` opens Write.
            "write" | "motion" => Some(Workspace::Write),
            "review" => Some(Workspace::Review),
            "camera" | "cameras" | "3d" => Some(Workspace::Camera),
            "nodes" | "node" => Some(Workspace::Nodes),
            "fix" => Some(Workspace::Fix),
            "chat" => Some(Workspace::Chat),
            "library" => Some(Workspace::Library),
            "loras" | "lora" => Some(Workspace::Loras),
            "convert" | "prep" => Some(Workspace::Convert),
            "watch" => Some(Workspace::Watch),
            "copy motion" | "copy" | "copy-motion" => Some(Workspace::CopyMotion),
            "motion transfer" | "transfer" | "motion-transfer" => Some(Workspace::MotionTransfer),
            "new action" | "action" | "new-action" => Some(Workspace::NewAction),
            "improve" => Some(Workspace::Fix),
            "history" => Some(Workspace::History),
            "server" | "model" | "bonsai" | "models" => Some(Workspace::Server),
            "settings" => Some(Workspace::Settings),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Ok,
    Warn,
    Error,
}

impl ToastKind {
    pub fn icon(&self) -> &'static str {
        match self {
            ToastKind::Info => icons::INFO,
            ToastKind::Ok => egui_phosphor::regular::CHECK_CIRCLE,
            ToastKind::Warn => icons::WARN,
            ToastKind::Error => egui_phosphor::regular::WARNING_CIRCLE,
        }
    }

    pub fn color(&self) -> Color32 {
        match self {
            ToastKind::Info => Palette::INFO,
            ToastKind::Ok => Palette::OK,
            ToastKind::Warn => Palette::WARN,
            ToastKind::Error => Palette::ERR,
        }
    }
}

/// A short message in the bottom-right corner.
#[derive(Clone, Debug)]
pub struct Toast {
    pub kind: ToastKind,
    pub text: String,
    /// `AppState::time` when it disappears.
    pub expires: f64,
}

/// Everything the workspaces share. Workspaces get `&mut AppState`.
pub struct AppState {
    pub config: AppConfig,
    pub library: Library,
    pub service: ServiceHandle,
    pub status: StatusSnapshot,
    pub workspace: Workspace,
    pub toasts: Vec<Toast>,
    /// Seconds since start (egui input time), updated every frame.
    pub time: f64,
    /// Show the first-run / change-folder dialog.
    pub show_setup: bool,
    pub setup: setup::SetupState,
    pub settings: settings::SettingsState,
    /// The Write page: pictures, what happens, length and its prompt.
    pub write: write::WriteState,
    /// The LoRAs ComfyUI has and the saved ones (the Nodes LoRA picker, the LoRAs page).
    pub loras: lora_panel::LoraLibrary,
    /// The Nodes canvas.
    pub nodes: nodes_ws::NodesState,
    /// The versions of the prompt being fixed.
    pub fix: fix_ws::FixState,
    /// A render, its reference video and the notes on it.
    pub review: review_ws::ReviewState,
    /// The prompt whose cameras the Camera workspace shows.
    pub camera: camera_ws::CameraState,
    pub chat: chat::ChatState,
    pub history: history_ws::HistoryState,
    pub library_ws: library_ws::LibraryState,
    /// The LoRAs workspace.
    pub loras_ws: super::loras_ws::LorasState,
    /// The Convert workspace.
    pub convert: super::convert_ws::ConvertState,
    pub watch: super::watch_ws::WatchState,
    /// The New action workspace.
    pub action: super::action_ws::ActionState,
    pub server_ws: server_ws::ServerWsState,
    /// Downloads, imports and the Models area.
    pub models: models_ws::ModelsState,
    /// What is happening right now, for the status bar (e.g. "Writing... 12 s"); workspaces set/clear it.
    pub activity: Option<String>,
    /// Speed/cache numbers of the last finished request (status bar).
    pub last_timings: Option<bh3::client::Timings>,
    /// The text of the request streaming now, for its speed in the status bar ([`LiveSpeed`]).
    pub live_speed: Option<LiveSpeed>,
    /// Esc may cancel a job this frame: no popup, menu or dialog was open and no text field had
    /// the keyboard (Esc closes or leaves those first).
    pub esc_free: bool,
    next_job: JobId,
    /// Submitted jobs that have not ended yet (`true` = chat answer, else a prompt).
    open_jobs: Vec<(JobId, bool)>,
    theme_applied: Option<([u8; 3], f32)>,
}

impl AppState {
    /// Fresh job id.
    pub fn new_job_id(&mut self) -> JobId {
        self.next_job += 1;
        self.next_job
    }

    /// Send a job to the service; returns its id. Prompt and chat jobs count as work a close
    /// would lose; a picture description does not (it is asked again next time).
    pub fn submit(&mut self, kind: JobKind) -> JobId {
        let id = self.new_job_id();
        let tracked = match kind {
            JobKind::Write(_) => Some(false),
            JobKind::Chat { .. } => Some(true),
            JobKind::Describe { .. } => None,
        };
        self.service.send(Command::Submit { id, kind });
        if let Some(chat) = tracked {
            self.open_jobs.push((id, chat));
        }
        id
    }

    /// What closing the window now would lose, one line each (empty: nothing).
    pub fn unsaved_work(&self) -> Vec<&'static str> {
        let mut losses = close_losses(&self.open_jobs, self.library_ws.has_unsaved());
        if self.models.any_running() {
            losses.push("A download or import is running: it stops (a download continues next time).");
        }
        losses
    }

    pub fn cancel(&self, id: JobId) {
        self.service.send(Command::Cancel(id));
    }

    pub fn send(&self, cmd: Command) {
        self.service.send(cmd);
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        let secs = if kind == ToastKind::Error { 8.0 } else { 4.5 };
        self.toasts.push(Toast { kind, text: text.into(), expires: self.time + secs });
    }

    /// Save the config to disk and pass it to the service.
    pub fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.toast(ToastKind::Error, format!("Could not save settings: {e:#}"));
        }
        self.service.send(Command::UpdateConfig(Box::new(self.config.clone())));
    }

    /// Check `dir`, store it as the Bonsai folder and tell the service.
    /// Choosing a folder switches the app's own runtime off (its model is no longer used).
    pub fn set_bonsai_dir(&mut self, dir: PathBuf) -> anyhow::Result<BonsaiInstall> {
        let install = BonsaiInstall::detect(&dir)?;
        self.config.bonsai_dir = Some(dir);
        self.config.runtime.model = None;
        self.config.runtime.mmproj = None;
        self.save_config();
        self.service.send(Command::SetInstall(Some(install.clone())));
        Ok(install)
    }

    /// Save the config and give the service the install it now chooses (after a change of
    /// `config.runtime`: model, projector or server files).
    pub fn apply_runtime(&mut self) -> Option<BonsaiInstall> {
        self.save_config();
        let install = server::install_from_config(&self.config);
        self.service.send(Command::SetInstall(install.clone()));
        install
    }

    /// The short name texts use for the model the app talks to ([`bh3::runtime::model_name`]):
    /// the running server's model while it is up, else the chosen one, else "The model".
    pub fn model_name(&self) -> ModelName {
        let running = self.status.props.as_ref().filter(|_| self.status.state.is_ready());
        bh3::runtime::model_name(&self.config, running.map(|p| p.model_path.as_str()))
    }

    pub fn bonsai_ready(&self) -> bool {
        self.status.state.is_ready()
    }

    /// A Bonsai job runs or waits (writing, describing, a fix, Watch, chat), or a prompt / chat
    /// answer was sent and has not ended: switching the model now would cancel it.
    pub fn bonsai_job_running(&self) -> bool {
        self.status.busy || self.status.queued > 0 || !self.open_jobs.is_empty()
    }

    fn apply_theme_if_changed(&mut self, ctx: &egui::Context) {
        let key = (self.config.accent, self.config.ui_scale);
        if self.theme_applied != Some(key) {
            theme::apply(ctx, key.0, key.1);
            self.theme_applied = Some(key);
        }
    }
}

/// Screenshot request from `BH3_SCREENSHOT` (used to check the UI from scripts).
struct ScreenshotPlan {
    path: PathBuf,
    after_frames: u64,
    requested: bool,
}

/// What closing the window would lose: running prompt / chat jobs (`true` = chat) and unsaved
/// Library edits. The Write form and prompt are not on it: they are kept as a draft.
fn close_losses(open_jobs: &[(JobId, bool)], library_unsaved: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if open_jobs.iter().any(|(_, chat)| !chat) {
        out.push("A prompt is being written: it is cancelled.");
    }
    if open_jobs.iter().any(|(_, chat)| *chat) {
        out.push("A chat answer is being written: it is cancelled.");
    }
    if library_unsaved {
        out.push("The Library has unsaved edits: they are lost.");
    }
    out
}

/// The text of the request that streams now (any job: a prompt, a describe, a fix, chat), for an
/// estimate of its speed while it writes; llama-server's exact numbers come when it ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveSpeed {
    /// `AppState::time` of its first text.
    pub since: f64,
    /// Of its last text.
    pub last: f64,
    /// Characters so far (answer and reasoning).
    pub chars: usize,
}

impl LiveSpeed {
    /// Text streamed within this many seconds counts as writing now.
    pub const FRESH_SECS: f64 = 3.0;

    /// About how many tokens a second it writes (four characters a token), while it still writes
    /// (`None` before a second of text or after it stopped).
    pub fn tokens_per_second(&self, now: f64) -> Option<f64> {
        let secs = self.last - self.since;
        (now - self.last <= Self::FRESH_SECS && secs >= 1.0 && self.chars > 0).then(|| self.chars as f64 / 4.0 / secs)
    }

    /// The speed tracking after `ev` (at `now`): a new request (it reads its prompt) starts over,
    /// streamed text adds up, an ended job clears it.
    pub fn next(current: Option<LiveSpeed>, ev: &Event, now: f64) -> Option<LiveSpeed> {
        match ev {
            Event::JobPhase { phase, .. } if bh3::service::phase::same(bh3::service::phase::PROMPT, phase) => None,
            Event::JobDelta { reasoning, content, .. } => {
                let chars = reasoning.chars().count() + content.chars().count();
                if chars == 0 {
                    return current;
                }
                Some(match current {
                    Some(s) => LiveSpeed { last: now, chars: s.chars + chars, ..s },
                    None => LiveSpeed { since: now, last: now, chars },
                })
            }
            _ if ended_job(ev).is_some() => None,
            _ => current,
        }
    }
}

/// llama-server's numbers of a finished request, when the event carries them.
fn finished_timings(ev: &Event) -> Option<&bh3::client::Timings> {
    match ev {
        Event::WriteDone { outcome, .. } => outcome.result.timings.as_ref(),
        Event::ChatDone { result, .. } => result.timings.as_ref(),
        Event::DescribeDone { outcome, .. } => outcome.timings.as_ref(),
        _ => None,
    }
}

/// The job an event ends (its last event).
fn ended_job(ev: &Event) -> Option<JobId> {
    match ev {
        Event::WriteDone { id, .. }
        | Event::ChatDone { id, .. }
        | Event::DescribeDone { id, .. }
        | Event::JobFailed { id, .. } => Some(*id),
        Event::JobCancelled(id) => Some(*id),
        _ => None,
    }
}

/// A popup, menu or dialog was shown last frame (asked before anything is drawn this frame).
/// Toasts do not count; tooltips are not on the foreground layer.
fn overlay_open(ctx: &egui::Context) -> bool {
    let toasts = egui::LayerId::new(egui::Order::Foreground, egui::Id::new(TOASTS_ID));
    ctx.is_context_menu_open()
        || ctx.memory(|m| {
            m.any_popup_open()
                || m.areas().visible_layer_ids().iter().any(|l| l.order == egui::Order::Foreground && *l != toasts)
        })
}

/// The eframe app.
pub struct BonsaiApp {
    state: AppState,
    frame: u64,
    screenshot: Option<ScreenshotPlan>,
    /// The "Quit anyway?" dialog is open.
    close_confirm: bool,
    /// Closing is allowed (Quit anyway, or a screenshot run).
    allow_close: bool,
    /// A widget had the keyboard at the end of the last frame (egui drops the focus at the start
    /// of the frame in which Esc is pressed, so this frame cannot tell).
    focus_last_frame: bool,
}

impl BonsaiApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        theme::install_fonts(&cc.egui_ctx);

        let (config, config_warning) = AppConfig::load_with_warning();
        let library = Library::load();
        let repaint_ctx = cc.egui_ctx.clone();
        let service = service::spawn(config.clone(), Arc::new(move || repaint_ctx.request_repaint()));

        let install = server::install_from_config(&config);
        let show_setup = install.as_ref().map(|i| !i.is_usable()).unwrap_or(true);
        service.send(Command::SetInstall(install));

        let mut state = AppState {
            config,
            library,
            service,
            status: StatusSnapshot::default(),
            workspace: Workspace::default(),
            toasts: Vec::new(),
            time: 0.0,
            show_setup,
            setup: setup::SetupState::default(),
            settings: settings::SettingsState::default(),
            write: write::WriteState::default(),
            loras: lora_panel::LoraLibrary::default(),
            nodes: nodes_ws::NodesState::default(),
            fix: fix_ws::FixState::default(),
            review: review_ws::ReviewState::default(),
            camera: camera_ws::CameraState::default(),
            chat: chat::ChatState::default(),
            history: history_ws::HistoryState::default(),
            library_ws: library_ws::LibraryState::default(),
            loras_ws: Default::default(),
            convert: Default::default(),
            watch: Default::default(),
            action: Default::default(),
            server_ws: server_ws::ServerWsState::default(),
            models: models_ws::ModelsState::default(),
            activity: None,
            last_timings: None,
            live_speed: None,
            esc_free: true,
            next_job: 0,
            open_jobs: Vec::new(),
            theme_applied: None,
        };
        state.apply_theme_if_changed(&cc.egui_ctx);
        if let Some(warning) = config_warning {
            state.toast(ToastKind::Warn, warning);
        }
        // The Write page of the last session (or the demo) before any workspace is shown.
        write::init(&mut state);

        // The page shown last (Watch the first time).
        if let Some(ws) = Workspace::from_name(&state.config.last_workspace) {
            state.workspace = ws;
        }
        if let Ok(name) = std::env::var("BH3_WORKSPACE") {
            if let Some(ws) = Workspace::from_name(&name) {
                state.workspace = ws;
            }
            if name.trim().eq_ignore_ascii_case("models") {
                state.server_ws.show_models();
            }
        }
        match std::env::var("BH3_SETUP").as_deref() {
            Ok("1") => state.show_setup = true,
            Ok("0") => state.show_setup = false,
            _ => {}
        }
        let screenshot = std::env::var_os("BH3_SCREENSHOT").map(|p| ScreenshotPlan {
            path: PathBuf::from(p),
            after_frames: std::env::var("BH3_SCREENSHOT_FRAMES").ok().and_then(|f| f.parse().ok()).unwrap_or(45),
            requested: false,
        });
        Self { state, frame: 0, screenshot, close_confirm: false, allow_close: false, focus_last_frame: false }
    }

    /// Keep the page shown in the settings, so the next start opens it (not in screenshot runs).
    fn remember_workspace(&mut self) {
        let name = self.state.workspace.label().to_ascii_lowercase();
        if self.screenshot.is_none() && !widgets::demo_mode() && self.state.config.last_workspace != name {
            self.state.config.last_workspace = name;
            self.state.save_config();
        }
    }

    fn route_events(&mut self) {
        for ev in self.state.service.drain() {
            if let Some(id) = ended_job(&ev) {
                self.state.open_jobs.retain(|(j, _)| *j != id);
            }
            // The speed in the status bar, for every job.
            self.state.live_speed = LiveSpeed::next(self.state.live_speed, &ev, self.state.time);
            if let Some(timings) = finished_timings(&ev) {
                self.state.last_timings = Some(timings.clone());
            }
            match ev {
                Event::Status(s) => self.state.status = *s,
                Event::Notice(text) => self.state.toast(ToastKind::Info, text),
                Event::Error(text) => self.state.toast(ToastKind::Error, text),
                Event::ShutdownComplete => {}
                other => {
                    write::on_event(&mut self.state, &other);
                    nodes_ws::on_event(&mut self.state, &other);
                    fix_ws::on_event(&mut self.state, &other);
                    review_ws::on_event(&mut self.state, &other);
                    chat::on_event(&mut self.state, &other);
                    library_ws::on_event(&mut self.state, &other);
                    super::loras_ws::on_event(&mut self.state, &other);
                    super::watch_ws::on_event(&mut self.state, &other);
                    super::action_ws::on_event(&mut self.state, &other);
                    history_ws::on_event(&mut self.state, &other);
                    server_ws::on_event(&mut self.state, &other);
                    models_ws::on_event(&mut self.state, &other);
                }
            }
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = self.state.time;
        self.state.toasts.retain(|t| t.expires > now);
        if self.state.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::new(TOASTS_ID))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -34.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                let mut close = None;
                for (i, t) in self.state.toasts.iter().enumerate() {
                    egui::Frame::new()
                        .fill(Palette::DIALOG)
                        .stroke(egui::Stroke::new(1.0_f32, t.kind.color().gamma_multiply(0.45)))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .shadow(egui::Shadow {
                            offset: [0, 6],
                            blur: 18,
                            spread: 0,
                            color: Color32::from_black_alpha(120),
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(t.kind.icon()).size(15.0).color(t.kind.color()));
                                ui.label(&t.text);
                                if ui.small_button(icons::CLOSE).clicked() {
                                    close = Some(i);
                                }
                            });
                        });
                    ui.add_space(4.0);
                }
                if let Some(i) = close {
                    self.state.toasts.remove(i);
                }
            });
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.screenshot.as_mut() else { return };
        if !plan.requested && self.frame >= plan.after_frames {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            plan.requested = true;
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                if let Err(e) = buf.save(&plan.path) {
                    eprintln!("screenshot: {e}");
                }
            }
            // A screenshot run ends without asking (the demo has unsaved Library edits).
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }

    /// Closing the window while a prompt or chat answer is being written, or with unsaved Library
    /// edits, asks first; `keys` = Enter or Esc was pressed for the dialog (both keep the app open).
    fn guard_close(&mut self, ctx: &egui::Context, keys: bool) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && !self.allow_close && (self.close_confirm || !self.state.unsaved_work().is_empty()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.close_confirm {
                // A text field behind the dialog must not keep the keyboard.
                ctx.memory_mut(|m| m.stop_text_input());
                self.close_confirm = true;
            }
        }
        if !self.close_confirm {
            return;
        }
        match close_dialog(ctx, &self.state.unsaved_work(), keys) {
            Some(true) => {
                self.close_confirm = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(false) => self.close_confirm = false,
            None => {}
        }
    }
}

/// While the close dialog is open, its keys: Enter / Esc (returned as pressed); every other key
/// is dropped so the workspaces behind it do not act on it.
fn take_dialog_keys(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| {
        let pressed = i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape);
        i.events.retain(|e| {
            !matches!(
                e,
                egui::Event::Key { .. }
                    | egui::Event::Text(_)
                    | egui::Event::Paste(_)
                    | egui::Event::Copy
                    | egui::Event::Cut
            )
        });
        pressed
    })
}

/// "Quit anyway?" with what would be lost. `Some(true)`: Quit anyway; `Some(false)`: Cancel
/// (also Enter, Esc or a click outside); `None`: still open.
fn close_dialog(ctx: &egui::Context, losses: &[&str], keys: bool) -> Option<bool> {
    let modal = egui::Modal::new(egui::Id::new("bh3-close-confirm")).frame(widgets::dialog_frame()).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.style_mut().interaction.selectable_labels = false;
        let title = format!("{} Quit {}?", icons::WARN, bh3::APP_NAME);
        ui.label(RichText::new(title).size(15.5).strong().color(Palette::TEXT));
        ui.add_space(6.0);
        if losses.is_empty() {
            ui.label("Nothing would be lost now.");
        }
        for loss in losses {
            ui.label(format!("•  {loss}"));
        }
        if !widgets::demo_mode() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("The pictures, the text and the prompt in Write are kept for the next start.")
                    .color(Palette::TEXT_DIM),
            );
        }
        ui.add_space(14.0);
        let mut choice = None;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let quit = egui::Button::new(RichText::new("Quit anyway").strong().color(Color32::WHITE))
                .fill(Palette::ERR.lerp_to_gamma(Palette::WIDGET, 0.3))
                .min_size(egui::vec2(110.0, 26.0));
            if ui.add(quit).clicked() {
                choice = Some(true);
            }
            let cancel = egui::Button::new("Cancel").min_size(egui::vec2(90.0, 26.0));
            if ui.add(cancel).on_hover_text("Enter / Esc").clicked() {
                choice = Some(false);
            }
        });
        choice
    });
    match modal.inner {
        Some(choice) => Some(choice),
        None if keys || modal.should_close() => Some(false),
        None => None,
    }
}

impl eframe::App for BonsaiApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        nodes_ws::wheel_zoom(&mut self.state, ctx, raw_input);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame += 1;
        self.state.time = ctx.input(|i| i.time);
        // Asked before anything is drawn: popups and menus close on Esc while they are drawn.
        self.state.esc_free = !self.close_confirm && !self.focus_last_frame && !overlay_open(ctx);
        let dialog_keys = self.close_confirm && take_dialog_keys(ctx);
        self.state.apply_theme_if_changed(ctx);
        self.route_events();
        // The elapsed time of a running prompt counts on every workspace.
        write::update_activity(&mut self.state);
        chat::refresh_activity(&mut self.state);
        // Launch settings of the running server and library files changed on disk, on any workspace.
        server_ws::track_run(&mut self.state);
        library_ws::check_disk(&mut self.state);
        if self.state.workspace != Workspace::Chat {
            chat::flush_pending(&mut self.state);
        }

        topbar::show(&mut self.state, ctx);
        statusbar::show(&mut self.state, ctx);
        match self.state.workspace {
            Workspace::Write => write::show(&mut self.state, ctx),
            Workspace::Review => review_ws::show(&mut self.state, ctx),
            Workspace::Camera => camera_ws::show(&mut self.state, ctx),
            Workspace::Nodes => nodes_ws::show(&mut self.state, ctx),
            Workspace::Fix => fix_ws::show(&mut self.state, ctx),
            Workspace::Chat => chat::show(&mut self.state, ctx),
            Workspace::Library => library_ws::show(&mut self.state, ctx),
            Workspace::Loras => super::loras_ws::show(&mut self.state, ctx),
            Workspace::Convert => super::convert_ws::show(&mut self.state, ctx),
            Workspace::Watch => super::watch_ws::show(&mut self.state, ctx),
            Workspace::CopyMotion => super::watch_ws::show_copy(&mut self.state, ctx),
            Workspace::MotionTransfer => super::watch_ws::show_transfer(&mut self.state, ctx),
            Workspace::NewAction => super::action_ws::show(&mut self.state, ctx),
            Workspace::History => history_ws::show(&mut self.state, ctx),
            Workspace::Server => server_ws::show(&mut self.state, ctx),
            Workspace::Settings => settings::show(&mut self.state, ctx),
        }
        if self.state.show_setup {
            setup::show(&mut self.state, ctx);
        }
        self.remember_workspace();
        models_ws::delete_dialog(&mut self.state, ctx);
        self.guard_close(ctx, dialog_keys);
        self.show_toasts(ctx);
        self.handle_screenshot(ctx);
        write::autosave(&mut self.state, false);
        nodes_ws::autosave(&mut self.state, false);
        self.focus_last_frame = ctx.memory(|m| m.focused().is_some());
        // Status (server state, GPU, idle timer) changes without input: refresh twice a second.
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    /// Folded panels and the like are kept between starts (not in screenshot runs).
    fn persist_egui_memory(&self) -> bool {
        self.screenshot.is_none()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        write::autosave(&mut self.state, true);
        nodes_ws::autosave(&mut self.state, true);
        chat::flush_pending(&mut self.state);
        super::watch_ws::flush(&mut self.state);
        self.state.service.send(Command::Shutdown);
        // Give the service time to stop a server we started (stop-on-exit).
        self.state.service.wait_shutdown(Duration::from_secs(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_asks_only_when_something_would_be_lost() {
        assert!(close_losses(&[], false).is_empty());
        assert_eq!(close_losses(&[(3, false)], false).len(), 1);
        let all = close_losses(&[(3, false), (4, true), (5, true)], true);
        assert_eq!(all.len(), 3, "{all:?}");
        assert!(all[1].contains("chat") && all[2].contains("Library"));
    }

    /// The status bar's speed: estimated from any job's streamed text while it writes, a new
    /// request starts over, an ended job or a pause clears it.
    #[test]
    fn the_speed_follows_the_text_of_any_job() {
        let delta = |reasoning: &str, content: &str| Event::JobDelta {
            id: 1,
            reasoning: reasoning.to_string(),
            content: content.to_string(),
        };
        let mut s = LiveSpeed::next(None, &delta("", "a 25-year-old "), 10.0);
        s = LiveSpeed::next(s, &delta("thinking ", "woman with"), 12.0);
        let live = s.expect("tracking");
        assert_eq!(live.chars, "a 25-year-old ".len() + "thinking ".len() + "woman with".len());
        let speed = live.tokens_per_second(12.0).expect("speed");
        assert!((speed - live.chars as f64 / 4.0 / 2.0).abs() < 1e-9, "{speed}");
        assert_eq!(live.tokens_per_second(12.0 + LiveSpeed::FRESH_SECS + 0.1), None, "stopped writing");
        assert_eq!(LiveSpeed::next(None, &delta("", "a"), 1.0).and_then(|s| s.tokens_per_second(1.0)), None);
        let prompt = Event::JobPhase { id: 1, phase: bh3::service::phase::PROMPT.to_string() };
        assert_eq!(LiveSpeed::next(s, &prompt, 13.0), None, "a new request starts over");
        assert_eq!(LiveSpeed::next(s, &Event::JobCancelled(1), 13.0), None);
        let other = Event::JobPhase { id: 1, phase: bh3::service::phase::WRITING.to_string() };
        assert_eq!(LiveSpeed::next(s, &other, 13.0), s);
    }

    #[test]
    fn only_final_events_end_a_job() {
        assert_eq!(ended_job(&Event::JobCancelled(7)), Some(7));
        assert_eq!(ended_job(&Event::JobFailed { id: 8, error: String::new() }), Some(8));
        assert_eq!(ended_job(&Event::JobQueued(9)), None);
        assert_eq!(ended_job(&Event::JobPhase { id: 9, phase: String::new() }), None);
    }
}
