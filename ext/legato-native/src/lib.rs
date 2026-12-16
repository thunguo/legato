//! The desktop bridge serializes local operations on a dedicated worker.
//! No shell command, SQL statement or model credential crosses the TSX boundary.
use nsh_core::prelude::*;

#[native_module("legato-native")]
fn native(registry: &mut Registry) {
    registry.module::<Runtime>();
}

/// Local desktop session and task operations.
#[module]
pub struct Runtime;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod local {
    use futures_channel::oneshot;
    use legato_runtime::client::{Client, pick_folder};
    use std::sync::{OnceLock, mpsc};

    type Request = (String, oneshot::Sender<String>);
    static QUEUE: OnceLock<mpsc::Sender<Request>> = OnceLock::new();
    const ERROR: &str = r#"{"error":"无法打开本地会话服务，请检查数据目录及权限"}"#;

    pub async fn request(input: String) -> String {
        let queue = QUEUE.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Request>();
            std::thread::spawn(move || {
                let mut client = None;
                for (input, reply) in rx {
                    if client.is_none() {
                        match Client::open() {
                            Ok(c)=>client=Some(c),
                            Err(e)=>{
                                let _ = reply.send(if e.to_string().contains("旧版 Legato") {
                                    r#"{"error":"请先在旧版 Legato 的本机菜单停止 Runtime，等任务结束后再升级"}"#.into()
                                } else { ERROR.into() });
                                continue;
                            }
                        }
                    }
                    let answer = match &mut client {
                        Some(c) => c.request(&input),
                        None => ERROR.into(),
                    };
                    let _ = reply.send(answer);
                }
            });
            tx
        });
        let (reply, value) = oneshot::channel();
        if input == "pickFolder" {
            std::thread::spawn(move || {
                let answer = match pick_folder() {
                    Ok(value) => format!("{{\"data\":{value}}}"),
                    Err(_) => r#"{"error":"无法打开目录选择器"}"#.to_owned(),
                };
                let _ = reply.send(answer);
            });
        } else if ["models", "forge", "git"]
            .iter()
            .any(|op| input.starts_with(&format!(r#"{{"op":"{op}","#)))
        {
            std::thread::spawn(move || {
                let value = Client::open()
                    .map(|mut c| c.request(&input))
                    .unwrap_or_else(|_| ERROR.to_owned());
                let _ = reply.send(value);
            });
        } else if queue.send((input, reply)).is_err() {
            return ERROR.into();
        }
        value.await.unwrap_or_else(|_| ERROR.into())
    }
}

#[module]
impl Runtime {
    /// Exchange one JSON request with the local Legato Runtime.
    pub async fn request(input: String) -> String {
        #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
        {
            local::request(input).await
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            let _ = input;
            r#"{"error":"此设备尚未连接桌面 Runtime"}"#.into()
        }
    }
}
