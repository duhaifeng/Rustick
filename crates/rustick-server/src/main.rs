use std::net::SocketAddr;
use std::path::PathBuf;

use directories::ProjectDirs;

fn default_data_dir() -> PathBuf {
    ProjectDirs::from("dev", "Rustick", "rustick-server")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("./rustick-server-data"))
}

fn parse_args() -> (SocketAddr, PathBuf) {
    let mut bind: SocketAddr = "127.0.0.1:8787".parse().expect("bind");
    let mut data = default_data_dir();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(value) = args.next() {
                    bind = value.parse().unwrap_or(bind);
                }
            }
            "--data" => {
                if let Some(value) = args.next() {
                    data = PathBuf::from(value);
                }
            }
            "--help" | "-h" => {
                eprintln!("Usage: rustick-server [--bind 127.0.0.1:8787] [--data DIR]");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    (bind, data)
}

#[tokio::main]
async fn main() {
    let (bind, data) = parse_args();
    eprintln!("rustick-server listening on http://{bind}");
    eprintln!("data dir: {}", data.display());
    if let Err(err) = rustick_server::run(bind, &data).await {
        eprintln!("server error: {err}");
        std::process::exit(1);
    }
}
