use std::env::{self, consts::EXE_SUFFIX};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub struct Server {
    child: Child,
    pub url: String,
    _output: Box<dyn BufRead>,
}

impl Server {
    pub fn start_demo() -> Self {
        let mut child = Command::new(example_path("demo"))
            .arg("0")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        Self::wait_until_listening(child, output)
    }

    pub fn start_salip(arguments: &[&str], target: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_salip"))
            .args(arguments)
            .args(["--target", target, "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stderr.take().unwrap();
        Self::wait_until_listening(child, output)
    }

    fn wait_until_listening(child: Child, output: impl Read + 'static) -> Self {
        let mut output = BufReader::new(output);
        let mut line = String::new();
        loop {
            line.clear();
            let length = output.read_line(&mut line).unwrap();
            assert!(length > 0, "server stopped before listening");
            if let Some((_, rest)) = line.split_once("listening on ") {
                let url = rest.split([',', '\r', '\n']).next().unwrap().to_string();
                return Self {
                    child,
                    url,
                    _output: Box::new(output),
                };
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn example_path(name: &str) -> PathBuf {
    let test_binary = env::current_exe().unwrap();
    let profile_directory = test_binary.parent().and_then(Path::parent).unwrap();
    let path = profile_directory
        .join("examples")
        .join(format!("{name}{EXE_SUFFIX}"));
    assert!(path.exists(), "run cargo build --examples first");
    path
}

pub fn run_check(url: &str) -> (Option<i32>, String) {
    let output = Command::new(example_path("demo_check"))
        .env("SALIP_URL", url)
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.code(), message)
}
