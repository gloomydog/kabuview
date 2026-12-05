//! Python データサーバー（python -m kabuview.server）との通信。標準入出力で JSON を1行ずつ。
use base64::Engine;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

pub enum Msg {
    Reply { id: u64, ok: bool, data: Value, error: String },
    Event(Value),
    Exited(String),
}

pub struct Bridge {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    pub rx: Receiver<Msg>,
    next_id: u64,
    #[allow(dead_code)]
    pub root: PathBuf,
    pub python: PathBuf,
}

/// kabuview パッケージ（kabuview/server.py）がある場所を探す
pub fn find_root() -> PathBuf {
    if let Ok(r) = std::env::var("KABUVIEW_ROOT") {
        return PathBuf::from(r);
    }
    let mut cands: Vec<PathBuf> = vec![];
    if let Ok(exe) = std::env::current_exe() {
        let mut p = exe.parent().map(Path::to_path_buf);
        while let Some(d) = p {
            cands.push(d.clone());
            p = d.parent().map(Path::to_path_buf);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.insert(0, cwd);
    }
    for d in cands {
        if d.join("kabuview").join("server.py").exists() {
            return d;
        }
    }
    PathBuf::from(".")
}

fn find_python(root: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("KABUVIEW_PYTHON") {
        return PathBuf::from(p);
    }
    let venv = root.join(".venv").join("bin").join("python");
    if venv.exists() {
        return venv;
    }
    PathBuf::from("python3")
}

impl Bridge {
    pub fn start(demo: bool, ctx: eframe::egui::Context) -> Bridge {
        let root = find_root();
        let python = find_python(&root);
        let (tx, rx) = channel::<Msg>();
        let mut cmd = Command::new(&python);
        cmd.arg("-m").arg("kabuview.server").current_dir(&root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .env("PYTHONUNBUFFERED", "1");
        if demo {
            cmd.arg("--demo");
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let stdin = child.stdin.take();
                let stdout = child.stdout.take().unwrap();
                spawn_reader(stdout, tx, ctx);
                Bridge { child: Some(child), stdin, rx, next_id: 1, root, python }
            }
            Err(e) => {
                let _ = tx.send(Msg::Exited(format!("cannot start {}: {e}", python.display())));
                Bridge { child: None, stdin: None, rx, next_id: 1, root, python }
            }
        }
    }

    pub fn send(&mut self, mut req: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        req["id"] = json!(id);
        if let Some(s) = self.stdin.as_mut() {
            let _ = writeln!(s, "{}", req);
            let _ = s.flush();
        }
        id
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn spawn_reader(stdout: std::process::ChildStdout, tx: Sender<Msg>, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        let rd = BufReader::new(stdout);
        for line in rd.lines() {
            let Ok(line) = line else { break };
            let Ok(mut v) = serde_json::from_str::<Value>(&line) else { continue };
            let msg = if let Some(id) = v.get("id").and_then(|x| x.as_u64()) {
                Msg::Reply {
                    id,
                    ok: v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false),
                    error: v.get("error").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    // 応答の本体（チャートなら数 MB の base64）はコピーせずに取り出す
                    data: v.get_mut("data").map(Value::take).unwrap_or(Value::Null),
                }
            } else {
                Msg::Event(v)
            };
            if tx.send(msg).is_err() {
                break;
            }
            ctx.request_repaint();
        }
        let _ = tx.send(Msg::Exited("data server exited".into()));
        ctx.request_repaint();
    });
}

pub fn dec_f64(v: &Value) -> Vec<f64> {
    let s = v.as_str().unwrap_or("");
    let b = base64::engine::general_purpose::STANDARD.decode(s).unwrap_or_default();
    b.chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect()
}

pub fn dec_i64(v: &Value) -> Vec<i64> {
    let s = v.as_str().unwrap_or("");
    let b = base64::engine::general_purpose::STANDARD.decode(s).unwrap_or_default();
    b.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap())).collect()
}

pub fn dec_u8(v: &Value) -> Vec<u8> {
    let s = v.as_str().unwrap_or("");
    base64::engine::general_purpose::STANDARD.decode(s).unwrap_or_default()
}
