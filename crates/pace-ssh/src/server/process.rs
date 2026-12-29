//! What a login runs: a shell or a command, in a pseudo-terminal or on
//! pipes, or SFTP, as the user `pace-host` runs as, and ended with the
//! login.

use super::{Shared, login_ended};
use crate::{
    gate::{Caller, Recorder, Use, Uses},
    sftp::Sftp,
};
use bytes::Buf;
use pace_network::{Fingerprint, tailscale};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use russh::{Channel, ChannelMsg, server::Msg};
use std::{
    io::{Read, Write},
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::io::AsyncWriteExt;

/// Environment a client may set, as OpenSSH's usual `AcceptEnv`, and
/// [`crate::START_DIR`].
pub(super) fn accepted_env(name: &str) -> bool {
    name == "LANG" || name.starts_with("LC_") || name == "COLORTERM" || name == crate::START_DIR
}

/// Where a shell starts: the folder the client asked for when it is one,
/// else home. The variable is not passed on to the shell.
pub(crate) fn start_dir(home: &std::path::Path, env: &mut Vec<(String, String)>) -> PathBuf {
    let asked = env
        .iter()
        .position(|(k, _)| k == crate::START_DIR)
        .map(|at| env.remove(at).1);
    asked
        .map(|dir| PathBuf::from(crate::names::to_os(&dir)))
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .unwrap_or_else(|| home.to_owned())
}

#[derive(Clone)]
pub(crate) struct ProcessContext {
    /// The device key the session logged in with, which kept shells check.
    pub(crate) device: Option<Fingerprint>,
    /// Where a device's use of a kept shell is noted, and who is calling.
    pub(crate) notes: Option<(Arc<dyn Recorder>, Caller)>,
    pub(crate) home: PathBuf,
    /// `SSH_CONNECTION`, which some tools read to know they are remote.
    pub(crate) connection: String,
    /// Turns true when the login ends: what it runs ends then, without
    /// waiting for the client to close anything ([`login_ended`]).
    pub(crate) ended: tokio::sync::watch::Receiver<bool>,
    /// Turns true when the client closes this channel, heard even while the
    /// channel's queue is left unread.
    pub(super) closed: tokio::sync::watch::Receiver<bool>,
    /// The login's line on the connected sign.
    pub(super) uses: Option<Uses>,
}

impl ProcessContext {
    /// Waits until the client wants nothing more of this channel: it closed
    /// it, or its login ended.
    fn given_up(&self) -> impl Future<Output = ()> + Send + 'static {
        let (mut ended, mut closed) = (self.ended.clone(), self.closed.clone());
        async move {
            tokio::select! {
                () = login_ended(&mut ended) => {}
                () = login_ended(&mut closed) => {}
            }
        }
    }
}

pub(crate) struct Pty {
    pub(crate) term: String,
    pub(crate) size: PtySize,
    /// The size the client asked for, columns by rows, when it was larger
    /// than [`MAX_TERMINAL`]: `size` holds it cut down.
    pub(crate) oversized: Option<(u32, u32)>,
}

/// The most columns, and the most rows, a terminal on this host may have.
/// A kept shell's screen is held in memory cell by cell (32 bytes each),
/// so a size is a request for memory: 1000 by 1000 is far beyond any
/// screen, and about 32 MB.
pub(crate) const MAX_TERMINAL: u16 = 1000;

/// A client with no terminal of its own (a script, `ssh -tt` from a pipe)
/// asks for a 0x0 pty. Unix programs fall back to 80x24 by themselves;
/// Windows' ConPTY would lay its output out one column wide, so an unknown
/// size becomes 80x24 here. Columns and rows are cut to [`MAX_TERMINAL`].
pub(crate) fn pty_size(cols: u32, rows: u32, px_w: u32, px_h: u32) -> PtySize {
    let clamp = |v: u32, unknown: u16, most: u16| match v {
        0 => unknown,
        v => v.min(most as u32) as u16,
    };
    PtySize {
        rows: clamp(rows, 24, MAX_TERMINAL),
        cols: clamp(cols, 80, MAX_TERMINAL),
        pixel_width: clamp(px_w, 0, u16::MAX),
        pixel_height: clamp(px_h, 0, u16::MAX),
    }
}

/// Words for a terminal size the host will not make.
pub(crate) fn too_big(cols: u32, rows: u32) -> String {
    format!(
        "a terminal here is at most {MAX_TERMINAL} columns by {MAX_TERMINAL} rows, and this one \
         asked for {cols} by {rows}"
    )
}

/// One session channel: gathers the pty and environment requests, then
/// runs the shell, the command or SFTP the client asks for.
pub(super) async fn run_channel(mut channel: Channel<Msg>, context: ProcessContext) {
    let mut pty = None;
    let mut env = Vec::new();
    let mut ended = context.ended.clone();
    // The sign shows the login while this channel runs something.
    let using = |what| context.uses.as_ref().map(|uses| uses.using(what));
    loop {
        let msg = tokio::select! {
            biased;
            // A login that ended starts nothing more.
            () = login_ended(&mut ended) => return,
            msg = channel.wait() => msg,
        };
        let Some(msg) = msg else { return };
        match msg {
            ChannelMsg::RequestPty {
                term,
                col_width,
                row_height,
                pix_width,
                pix_height,
                ..
            } => {
                let oversized = (col_width > MAX_TERMINAL as u32
                    || row_height > MAX_TERMINAL as u32)
                    .then_some((col_width, row_height));
                pty = Some(Pty {
                    term,
                    size: pty_size(col_width, row_height, pix_width, pix_height),
                    oversized,
                })
            }
            ChannelMsg::SetEnv {
                variable_name,
                variable_value,
                ..
            } if accepted_env(&variable_name) => env.push((variable_name, variable_value)),
            ChannelMsg::RequestShell { .. } => {
                let _using = using(Use::Terminal);
                return run_process(channel, None, pty, env, context).await;
            }
            ChannelMsg::Exec { command, .. } => {
                let _using = using(Use::Terminal);
                let command = String::from_utf8_lossy(&command).into_owned();
                return run_process(channel, Some(command), pty, env, context).await;
            }
            ChannelMsg::RequestSubsystem { name, .. } => {
                if let Some(verb) = crate::kept::parse(&name) {
                    use crate::kept::Verb;
                    // Listing or ending kept shells is a question, over in a
                    // moment: only a shell in use shows on the sign.
                    let _using = matches!(verb, Ok(Verb::New(_) | Verb::Attach(_) | Verb::Open(_)))
                        .then(|| using(Use::Terminal));
                    crate::kept::host::serve_request(channel, verb, pty, env, context).await;
                    return;
                }
                if name == "sftp" {
                    let _using = using(Use::Files);
                    run_sftp(channel, context).await;
                } else {
                    let _ = channel.close().await;
                }
                return;
            }
            ChannelMsg::Close | ChannelMsg::Eof => return,
            _ => {}
        }
    }
}

/// Who the caller is on the tailnet, for an agent's grant. Without a
/// tailnet listener only this machine reaches the server (loopback), so
/// the caller is this machine's own node, if Tailscale runs here.
pub(super) async fn caller_of(shared: &Shared, peer: SocketAddr) -> Caller {
    let node = match &shared.tailnet {
        Some((api, _)) => api.whois(peer).await.ok().flatten(),
        None if peer.ip().is_loopback() => match tailscale::here() {
            Some(api) => api.status().await.ok().filter(|s| s.running).map(|s| s.me),
            None => None,
        },
        None => None,
    };
    match node {
        Some(n) => Caller {
            label: n.name.split('.').next().unwrap_or(&n.name).to_owned(),
        },
        None => Caller {
            label: peer.ip().to_string(),
        },
    }
}

/// Serves SFTP on the channel. The server runs on one end of a pipe and
/// the channel is carried to the other, so that when the client is done
/// the channel can report an exit status: scp counts a channel closed
/// without one as a failure.
async fn run_sftp(channel: Channel<Msg>, context: ProcessContext) {
    use tokio::io::AsyncReadExt;
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    russh_sftp::server::run(theirs, Sftp::new(context.home.clone())).await;
    let (mut input, output) = channel.split();
    let (mut from_sftp, mut to_sftp) = tokio::io::split(ours);
    let mut writer = output.make_writer();
    let replies = async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match from_sftp.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if writer.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = writer.flush().await;
    };
    let requests = async {
        loop {
            match input.wait().await {
                Some(ChannelMsg::Data { data }) => {
                    if to_sftp.write_all(&data).await.is_err() {
                        break;
                    }
                }
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                _ => {}
            }
        }
        let _ = to_sftp.shutdown().await;
    };
    let mut ended = context.ended.clone();
    tokio::select! {
        _ = async { tokio::join!(replies, requests) } => {}
        // The login ended: the server's end of the pipe goes with this.
        () = login_ended(&mut ended) => return,
    }
    let _ = output.exit_status(0).await;
    let _ = output.eof().await;
    let _ = output.close().await;
}

/// The user's shell, as the login records name it.
fn shell() -> String {
    CommandBuilder::new_default_prog().get_shell()
}

/// The arguments that make the shell run one command line.
#[cfg(not(windows))]
fn shell_command(command: &str) -> Vec<String> {
    vec!["-c".to_owned(), command.to_owned()]
}

/// Has the pseudo-terminal's shell run one command line, as it was sent.
#[cfg(not(windows))]
fn pty_command(cmd: &mut CommandBuilder, command: &str) {
    cmd.args(shell_command(command));
}

/// Has the pseudo-terminal's `cmd.exe` run one command line, as it was
/// sent. The pseudo-terminal quotes each argument the C runtime's way,
/// which `cmd.exe` does not read: `/S` has it take off exactly the outer
/// quotes. A quote of the line's own would arrive as `\"`, so each is a
/// variable, which `cmd.exe` expands before it reads quotes.
#[cfg(windows)]
fn pty_command(cmd: &mut CommandBuilder, command: &str) {
    cmd.env("PACE_REMOTE_QUOTE", "\"");
    cmd.args(["/S", "/C", &command.replace('"', "%PACE_REMOTE_QUOTE%")]);
}

async fn run_process(
    channel: Channel<Msg>,
    command: Option<String>,
    pty: Option<Pty>,
    env: Vec<(String, String)>,
    context: ProcessContext,
) {
    let result = match pty {
        Some(pty) => run_in_pty(channel, command, pty, env, context).await,
        None => run_piped(channel, command, env, context).await,
    };
    if let Err(e) = result {
        tracing::warn!("SSH session failed: {e:#}");
    }
}

/// Runs in a pseudo-terminal: an interactive shell, or `ssh -t host cmd`.
async fn run_in_pty(
    channel: Channel<Msg>,
    command: Option<String>,
    pty: Pty,
    mut env: Vec<(String, String)>,
    context: ProcessContext,
) -> anyhow::Result<()> {
    let (mut input, output) = channel.split();
    let pair = native_pty_system().openpty(pty.size)?;
    let dir = start_dir(&context.home, &mut env);
    let mut cmd = match &command {
        None => CommandBuilder::new_default_prog(),
        Some(command) => {
            let mut cmd = CommandBuilder::new(shell());
            pty_command(&mut cmd, command);
            cmd
        }
    };
    cmd.cwd(&dir);
    cmd.env("TERM", &pty.term);
    cmd.env("SSH_CONNECTION", &context.connection);
    for (k, v) in &env {
        cmd.env(k, v);
    }
    let started = pair.slave.spawn_command(cmd);
    drop(pair.slave);
    let mut child = match started {
        Ok(child) => child,
        Err(e) => {
            let _ = output
                .extended_data_bytes(1, format!("can't start the shell: {e}\r\n"))
                .await;
            let _ = output.exit_status(127).await;
            let _ = output.eof().await;
            let _ = output.close().await;
            return Ok(());
        }
    };
    // On Windows the shell's job ends what it starts when the login ends
    // first (`job`); on Linux and macOS the shell leads a session of its
    // own, whose processes the terminal's hang-up ends.
    #[cfg(windows)]
    let mut job = child.as_raw_handle().and_then(crate::job::Job::adopt);
    let master = pair.master;
    let mut reader = master.try_clone_reader()?;
    let mut writer = master.take_writer()?;
    let mut killer = child.clone_killer();

    // The terminal's reads and writes block, so each has a thread.
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let (in_tx, in_rx) = std::sync::mpsc::channel::<bytes::Bytes>();
    std::thread::spawn(move || {
        for data in in_rx {
            if writer
                .write_all(&data)
                .and_then(|_| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    let (exit_tx, mut exit_rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = exit_tx.send(child.wait());
    });

    let mut exit_code = None;
    let mut output_done = false;
    let mut ended = context.ended.clone();
    loop {
        // After the shell exits, wait briefly for its last output: a
        // background job that still holds the terminal must not keep the
        // session open.
        let drain = async {
            if exit_code.is_some() {
                tokio::time::sleep(Duration::from_millis(300)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            msg = input.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    let _ = in_tx.send(data);
                }
                Some(ChannelMsg::WindowChange { col_width, row_height, pix_width, pix_height }) => {
                    let _ = master.resize(pty_size(col_width, row_height, pix_width, pix_height));
                }
                Some(ChannelMsg::Close) | None => {
                    let _ = killer.kill();
                    return Ok(());
                }
                _ => {}
            },
            // The login ended: the shell ends with it (and on Windows its
            // job, as `job` is dropped armed).
            () = login_ended(&mut ended), if exit_code.is_none() => {
                let _ = killer.kill();
                return Ok(());
            }
            chunk = out_rx.recv(), if !output_done => match chunk {
                Some(chunk) => {
                    if output.data_bytes(chunk).await.is_err() {
                        let _ = killer.kill();
                        return Ok(());
                    }
                }
                None => output_done = true,
            },
            status = &mut exit_rx, if exit_code.is_none() => {
                exit_code = Some(match status {
                    Ok(Ok(status)) => status.exit_code(),
                    _ => 255,
                });
            }
            _ = drain => break,
        }
        if exit_code.is_some() && output_done {
            break;
        }
    }
    #[cfg(windows)]
    if let (Some(job), Some(_)) = (&mut job, exit_code) {
        job.let_go();
    }
    let _ = output.exit_status(exit_code.unwrap_or(255)).await;
    let _ = output.eof().await;
    let _ = output.close().await;
    Ok(())
}

/// Runs with plain pipes: `ssh host cmd`, and what scp, rsync and Git run.
async fn run_piped(
    channel: Channel<Msg>,
    command: Option<String>,
    mut env: Vec<(String, String)>,
    context: ProcessContext,
) -> anyhow::Result<()> {
    use std::process::Stdio;
    let (mut input, output) = channel.split();
    let dir = start_dir(&context.home, &mut env);
    let mut cmd = tokio::process::Command::new(shell());
    if let Some(command) = &command {
        #[cfg(windows)]
        {
            // cmd.exe parses its own command line; Rust's quoting would
            // change what the client sent.
            cmd.arg("/C").raw_arg(command);
        }
        #[cfg(not(windows))]
        cmd.args(shell_command(command));
    }
    cmd.current_dir(&dir)
        .env("SSH_CONNECTION", &context.connection)
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // A group of its own, so that what the command started ends with it
    // when the login does (a grant revoked, a device removed): killing
    // the shell alone left `sleep 300` behind it running.
    #[cfg(unix)]
    cmd.process_group(0);
    // On Windows a job of its own does the same (`job`); the command
    // starts suspended so that it is in the job before it starts anything.
    #[cfg(windows)]
    cmd.creation_flags(crate::job::SUSPENDED);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = output
                .extended_data_bytes(1, format!("can't start {}: {e}\n", shell()))
                .await;
            let _ = output.exit_status(127).await;
            let _ = output.eof().await;
            let _ = output.close().await;
            return Ok(());
        }
    };
    // Ends the group if the login ends before the command does: the
    // channel closes, or this is dropped with its connection.
    #[cfg(unix)]
    let mut group = EndGroup(child.id());
    #[cfg(windows)]
    let job = match (child.raw_handle(), child.id()) {
        (Some(process), Some(pid)) => crate::job::Job::start(process, pid),
        _ => Err(std::io::Error::other("it was gone as it started")),
    };
    #[cfg(windows)]
    let mut job = match job {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill().await;
            let _ = output
                .extended_data_bytes(1, format!("can't start {}: {e}\n", shell()))
                .await;
            let _ = output.exit_status(127).await;
            let _ = output.eof().await;
            let _ = output.close().await;
            return Ok(());
        }
    };
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let mut out_writer = output.make_writer();
    let mut err_writer = output.make_writer_ext(Some(1));
    let copy_out = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut stdout, &mut out_writer).await;
        let _ = out_writer.flush().await;
    });
    let copy_err = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut stderr, &mut err_writer).await;
        let _ = err_writer.flush().await;
    });

    let given_up = context.given_up();
    tokio::pin!(given_up);
    // Input the command has not taken yet. No more is read until it has,
    // which holds back the client and nothing else on its connection.
    let mut untaken = bytes::Bytes::new();
    let status = loop {
        let feed = async {
            match stdin.as_mut() {
                Some(pipe) => pipe.write(&untaken).await,
                None => Ok(untaken.len()),
            }
        };
        tokio::select! {
            taken = feed, if !untaken.is_empty() => match taken {
                Ok(n) if n > 0 => untaken.advance(n),
                _ => {
                    stdin = None;
                    untaken.clear();
                }
            },
            msg = input.wait(), if untaken.is_empty() => match msg {
                Some(ChannelMsg::Data { data }) => untaken = data,
                Some(ChannelMsg::Eof) => stdin = None,
                Some(ChannelMsg::Close) | None => {
                    let _ = child.kill().await;
                    return Ok(());
                }
                _ => {}
            },
            // The command's group (or job) ends as this returns, whatever
            // the client does.
            () = &mut given_up => {
                let _ = child.kill().await;
                return Ok(());
            }
            status = child.wait() => break status,
        }
    };
    // The command ended by itself: what it left running in the background
    // on purpose (`nohup … &`) stays, as with any SSH server.
    #[cfg(unix)]
    {
        group.0 = None;
    }
    #[cfg(windows)]
    if let Some(job) = &mut job {
        job.let_go();
    }
    drop(stdin);
    // What it left running may hold its output open, for as long as the
    // client cares to listen.
    tokio::select! {
        _ = async { tokio::join!(copy_out, copy_err) } => {}
        () = &mut given_up => return Ok(()),
    }
    let code = match status {
        Ok(status) => exit_code(status),
        Err(_) => 255,
    };
    let _ = output.exit_status(code).await;
    let _ = output.eof().await;
    let _ = output.close().await;
    Ok(())
}

/// The process group of a command run with plain pipes, ended when this
/// is dropped while it still names one: the login ended (a grant revoked,
/// a device removed, the client gone) before the command did.
#[cfg(unix)]
struct EndGroup(Option<u32>);

#[cfg(unix)]
impl Drop for EndGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // SAFETY: kill() only sends a signal; the negative PID names
            // the process group the command was started as the leader of
            // (`process_group(0)`), which keeps that number for as long
            // as any process is in it.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

fn exit_code(status: std::process::ExitStatus) -> u32 {
    if let Some(code) = status.code() {
        return code as u32;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal as u32;
        }
    }
    255
}
