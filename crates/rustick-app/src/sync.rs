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
            Err(TryRecvError::Empty) => None,
            // 线程没发结果就退出（崩溃），要报失败，否则界面会一直停在“正在同步”。
            Err(TryRecvError::Disconnected) => Some(SyncEvent::Failed {
                message: "sync stopped unexpectedly".into(),
            }),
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
                // 这次连上过，说明服务器可用，重新从 1 秒开始等。
                if saw_cursor {
                    delay = 1;
                }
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
                        // 新账号里没有数据；清空地址，让 rustick-sync/src/lib.rs sync_once 按换服务器处理。
                        meta.server_url.clear();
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
                        // 地址和账号留给 rustick-sync/src/lib.rs sync_once 比较后再保存。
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

#[cfg(test)]
mod tests {
    use super::*;
    use rustick_core::{Note, NoteStore};

    fn start_server() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move { rustick_server::run(addr, &data).await.unwrap() });
        });
        for _ in 0..100 {
            if std::net::TcpStream::connect(addr).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        (dir, format!("http://{addr}"))
    }

    #[test]
    fn connecting_to_another_server_uploads_and_pulls_everything() {
        let (_first_server, first) = start_server();
        let (_second_server, second) = start_server();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("rustick.db");
        let store = SqliteStore::open(&db).unwrap();
        let mine = Note::new("mine");
        store.upsert_note(&mine).unwrap();
        let mut settings = AppSettings {
            server_url: first,
            username: "alice".into(),
            password: "secret1".into(),
            ..Default::default()
        };
        let event = run_command(&db, &settings, SyncCommand::Register);
        assert!(matches!(event, SyncEvent::Connected { .. }), "{event:?}");

        let other_dir = tempfile::tempdir().unwrap();
        let other_db = other_dir.path().join("rustick.db");
        let other = SqliteStore::open(&other_db).unwrap();
        let theirs = Note::new("theirs");
        other.upsert_note(&theirs).unwrap();
        settings.server_url = second;
        let event = run_command(&other_db, &settings, SyncCommand::Register);
        assert!(matches!(event, SyncEvent::Connected { .. }), "{event:?}");

        let event = run_command(&db, &settings, SyncCommand::Connect);
        assert!(matches!(event, SyncEvent::Connected { .. }), "{event:?}");
        assert!(store.get_note(theirs.id).unwrap().is_some());
        run_command(&other_db, &settings, SyncCommand::SyncNow);
        assert!(other.get_note(mine.id).unwrap().is_some());
    }

    #[test]
    fn crashed_worker_reports_failure() {
        let (tx, rx) = mpsc::channel();
        let worker = SyncWorker { rx };
        assert!(worker.poll().is_none());
        drop(tx);
        assert!(matches!(worker.poll(), Some(SyncEvent::Failed { .. })));
    }

    #[test]
    fn reconnect_delay_resets_after_a_successful_connection() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let config = SyncConfig {
            server_url: format!("http://{}", listener.local_addr().unwrap()),
            username: "alice".into(),
            password: String::new(),
            token: "token".into(),
            device_id: Default::default(),
        };
        let (tx, connected) = mpsc::channel();
        // 每次都连接成功、推一次 cursor，然后断开。
        thread::spawn(move || {
            for conn in listener.incoming() {
                let mut conn = conn.unwrap();
                let _ = conn.read(&mut [0u8; 4096]);
                let _ = conn.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: 1\n\n",
                );
                if tx.send(()).is_err() {
                    break;
                }
            }
        });
        let _watch = LiveWatch::start(config);
        let started = std::time::Instant::now();
        for _ in 0..4 {
            connected.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        // 每次等 1 秒共约 3 秒；不重置则是 1+2+4 秒。
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }
}
