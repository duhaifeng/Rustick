use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use rustick_core::AppSettings;
use rustick_store::SqliteStore;
use rustick_sync::{disconnect, login, register, sync_once, SyncConfig};

#[derive(Debug, Clone)]
pub enum SyncCommand {
    Register,
    Connect,
    Disconnect,
    SyncNow,
}

#[derive(Debug, Clone)]
pub enum SyncEvent {
    Connected { message: String },
    Disconnected,
    Synced { message: String },
    Failed { message: String },
}

pub struct SyncWorker {
    rx: Receiver<SyncEvent>,
}

impl SyncWorker {
    pub fn start(db_path: std::path::PathBuf, settings: AppSettings, command: SyncCommand) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let event = run_command(&db_path, &settings, command);
            let _ = tx.send(event);
        });
        Self { rx }
    }

    pub fn poll(&self) -> Option<SyncEvent> {
        match self.rx.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }
}

fn run_command(db_path: &std::path::Path, settings: &AppSettings, command: SyncCommand) -> SyncEvent {
    let store = match SqliteStore::open(db_path) {
        Ok(store) => store,
        Err(err) => {
            return SyncEvent::Failed {
                message: err.to_string(),
            }
        }
    };
    match command {
        SyncCommand::Disconnect => match disconnect(&store) {
            Ok(()) => SyncEvent::Disconnected,
            Err(err) => SyncEvent::Failed {
                message: err.to_string(),
            },
        },
        SyncCommand::Register | SyncCommand::Connect | SyncCommand::SyncNow => {
            let mut meta = store.get_sync_meta().unwrap_or_default();
            if settings.server_url.trim().is_empty() || settings.username.trim().is_empty() {
                return SyncEvent::Failed {
                    message: "missing server or username".into(),
                };
            }
            if settings.password.is_empty() && meta.token.is_empty() {
                return SyncEvent::Failed {
                    message: "missing password".into(),
                };
            }
            let config = SyncConfig {
                server_url: settings.server_url.clone(),
                username: settings.username.clone(),
                password: settings.password.clone(),
                token: meta.token.clone(),
                device_id: settings.device_id,
            };
            if matches!(command, SyncCommand::Register) {
                match register(&config) {
                    Ok(auth) => {
                        meta.token = auth.token;
                        meta.username = auth.username;
                        meta.server_url = rustick_sync::normalize_url(&settings.server_url);
                        meta.cursor = 0;
                        let _ = store.save_sync_meta(&meta);
                    }
                    Err(err) => {
                        return SyncEvent::Failed {
                            message: err.to_string(),
                        }
                    }
                }
            } else if matches!(command, SyncCommand::Connect) || meta.token.is_empty() {
                match login(&config) {
                    Ok(auth) => {
                        meta.token = auth.token;
                        meta.username = auth.username;
                        meta.server_url = rustick_sync::normalize_url(&settings.server_url);
                        if meta.username != settings.username
                            || meta.server_url != rustick_sync::normalize_url(&settings.server_url)
                        {
                            meta.cursor = 0;
                        }
                        let _ = store.save_sync_meta(&meta);
                    }
                    Err(err) => {
                        return SyncEvent::Failed {
                            message: err.to_string(),
                        }
                    }
                }
            }
            let meta = store.get_sync_meta().unwrap_or_default();
            let config = SyncConfig {
                server_url: settings.server_url.clone(),
                username: settings.username.clone(),
                password: settings.password.clone(),
                token: meta.token.clone(),
                device_id: settings.device_id,
            };
            match sync_once(&store, &config) {
                Ok(report) => {
                    if matches!(command, SyncCommand::SyncNow) {
                        SyncEvent::Synced {
                            message: format!(
                                "pulled {}, pushed {}, conflicts {}",
                                report.pulled, report.pushed, report.conflicts
                            ),
                        }
                    } else {
                        SyncEvent::Connected {
                            message: format!(
                                "pulled {}, pushed {}, conflicts {}",
                                report.pulled, report.pushed, report.conflicts
                            ),
                        }
                    }
                }
                Err(err) => SyncEvent::Failed {
                    message: err.to_string(),
                },
            }
        }
    }
}
