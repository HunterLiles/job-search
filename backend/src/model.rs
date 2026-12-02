use crate::AppResult;
use reqwest::Client;
use std::{env, io, net::TcpStream, path::Path, process::Stdio, time::Duration};
use tokio::{process::Child, process::Command, time};

pub struct Model {
    pub child: Child,
    pub client: Client,
    pub url: String,
}

impl Model {
    pub fn start() -> AppResult<Self> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("models/Qwen3.5-4B-Q4_K_M.gguf");
        if !path.is_file() {
            return Err(format!("Model file missing: {}", path.display()).into());
        }
        // Never reuse or stop a model server owned by another application
        if TcpStream::connect_timeout(&"127.0.0.1:8081".parse()?, Duration::from_secs(1)).is_ok() {
            return Err("Model port 8081 is already in use".into());
        }
        let binary = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join("llama-server"))
            .find(|path| path.is_file())
            .unwrap_or_else(|| "llama".into());
        let mut command = Command::new(&binary);
        if Path::new(&binary)
            .file_name()
            .is_some_and(|name| name == "llama")
        {
            command.arg("serve");
        }
        command.arg("--model").arg(path);
        command.args([
            "--host",
            "127.0.0.1",
            "--port",
            "8081",
            "--alias",
            "job-search",
            "--ctx-size",
            "8192",
            "--parallel",
            "1",
            "--reasoning",
            "off",
            "--no-mmproj",
            "--no-webui",
            "--n-gpu-layers",
            "all",
        ]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id();
            // Also stop the child if Linux kills the backend without running cleanup
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != parent {
                        return Err(io::Error::other("Backend exited during model startup"));
                    }
                    Ok(())
                });
            }
        }
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(120))
            .build()?;
        let child = command
            .spawn()
            .map_err(|error| format!("Could not start llama.cpp: {error}"))?;
        Ok(Self {
            child,
            client,
            url: "http://127.0.0.1:8081".into(),
        })
    }
}

pub async fn wait_ready(client: &Client, url: &str) -> AppResult<()> {
    time::timeout(Duration::from_secs(120), async {
        loop {
            if client
                .get(format!("{url}/health"))
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success())
            {
                return;
            }
            time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .map_err(|_| "Model startup timed out")?;
    Ok(())
}

pub async fn shutdown_signal() -> io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
