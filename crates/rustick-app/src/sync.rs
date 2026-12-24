use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustick_core::AppSettings;
use rustick_store::SqliteStore;
use rustick_sync::{disconnect, listen_cursors, login, register, sync_once, SyncConfig};

#[derive(Debug, Clone)]
pub enum SyncCommand {
    Register,
    Connect,
    Disconnect,
    SyncNow,
}

#[derive(Debug, Clone)]
pub enum SyncEvent {
    Connected {
        message: String,
        pulled: usize,
        conflicts: usize,
    },
    Disconnected,
    Synced {
        message: String,
        pulled: usize,
        conflicts: usize,
    },
    Failed { message: String },
}

#[derive(Debug, Clone)]
pub enum LiveEvent {
    Online,
    Reconnecting,
    Cursor(i64),
}

pub struct LiveWatch {
    rx: Receiver<LiveEvent>,
    stop: Arc<AtomicBool>,
    key: String,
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

impl LiveWatch {
    pub fn start(config: SyncConfig) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let key = format!("{}:{}", config.server_url, config.token);
        thread::spawn(move || {
            let mut delay = 1u64;
            while !stop_flag.load(Ordering::Relaxed) {
                let _ = tx.send(LiveEvent::Reconnecting);
                let mut saw_cursor = false;
                // rustick-sync/src/lib.rs listen_cursors
                let result = listen_cursors(
                    &config,
                    |cursor| {
                        if stop_flag.load(Ordering::Relaxed) {
                            return false;
                        }
                        if !saw_cursor {
                            saw_cursor = true;
                            let _ = tx.send(LiveEvent::Online);
                        }
                        tx.send(LiveEvent::Cursor(cursor)).is_ok()
                    },
                    || !stop_flag.load(Ordering::Relaxed),
                );
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                let _ = result;
                let _ = tx.send(LiveEvent::Reconnecting);
                for _ in 0..delay.saturating_mul(10) {
                    if stop_flag.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                delay = (delay.saturating_mul(2)).min(30);
            }
        });
        Self { rx, stop, key }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn poll(&self) -> Option<LiveEvent> {
        match self.rx.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for LiveWatch {
    fn drop(&mut self) {
        self.stop();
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
                            pulled: report.pulled,
                            conflicts: report.conflicts,
                        }
                    } else {
                        SyncEvent::Connected {
                            message: format!(
                                "pulled {}, pushed {}, conflicts {}",
                                report.pulled, report.pushed, report.conflicts
                            ),
                            pulled: report.pulled,
                            conflicts: report.conflicts,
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
