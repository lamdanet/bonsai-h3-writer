//! Desktop UI (eframe/egui): an icon sidebar with the workspaces, a top bar with the workspace's
//! title and the Bonsai switch, editor areas with headers, side regions with collapsible cards,
//! and a status bar.

pub mod app;
pub mod camera_ws;
pub mod chat;
pub mod convert_ws;
pub mod fix_ws;
pub mod frames_ws;
pub mod history_ws;
pub mod improve_ws;
pub mod library_ws;
pub mod lora_panel;
pub mod loras_ws;
pub mod markdown;
pub mod models_ws;
pub mod motion_text_ws;
pub mod nodes_ws;
pub mod review_ws;
pub mod server_ws;
pub mod settings;
pub mod setup;
pub mod statusbar;
pub mod theme;
pub mod topbar;
pub mod util;
pub mod video_panel;
pub mod watch_ws;
pub mod widgets;
pub mod write;

pub use app::BonsaiApp;
