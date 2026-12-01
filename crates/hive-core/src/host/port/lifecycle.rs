use super::*;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::SocketAddr,
    sync::mpsc,
    time::Instant,
};

const LIMIT: Duration = Duration::from_secs(8);

// Replace only the SSH executable in the hermetic test. The listener, child supervision,
// stdio descriptors, error callback, cancellation and reconnection are the production path.
const LOCAL_CHANNEL: &str = r#"
import socket, sys
with socket.create_connection(('127.0.0.1', int(sys.argv[1])), timeout=8) as remote:
    stream = remote.makefile('rb')
    for line in sys.stdin.buffer:
        remote.sendall(line)
        sys.stdout.buffer.write(stream.readline())
        sys.stdout.buffer.flush()
"#;

#[test]
fn occupied_port_reconnects_after_interruption_and_stop_reaps_the_active_channel() {
    lifecycle(|remote| {
        let mut cmd = Command::new("python3");
        cmd.args(["-I", "-c", LOCAL_CHANNEL, &remote.to_string()]);
        cmd
    });
}

#[test]
#[ignore = "scripts/test-ssh-workspace.py --sshd supplies the disposable server and client keys"]
fn openssh_forward_lifecycle() {
    let args: Vec<String> =
        serde_json::from_str(&std::env::var("HIVE_TEST_SSH_OPTIONS").unwrap()).unwrap();
    lifecycle(move |remote| {
        let channel = channel("127.0.0.1", remote);
        let mut ssh = Command::new(channel.get_program());
        ssh.args(&args).args(channel.get_args());
        ssh
    });
}

fn lifecycle(make_channel: impl Fn(NonZeroU16) -> Command + Send + 'static) {
    let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let remote = NonZeroU16::new(origin.local_addr().unwrap().port()).unwrap();
    let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let preferred = NonZeroU16::new(occupied.local_addr().unwrap().port()).unwrap();
    let (observed, events) = mpsc::channel();

    // exec preserves the spawned child's PID, including with a real OpenSSH channel.
    let listener = Forward::with_channels(
        preferred,
        move || {
            let channel = make_channel(remote);
            let mut launcher = Command::new("/bin/sh");
            launcher
                .args(["-c", r#"printf '%s\n' "$$"; exec "$@""#, "sh"])
                .arg(channel.get_program())
                .args(channel.get_args());
            launcher
        },
        move |event| {
            let _ = observed.send(event);
        },
    )
    .unwrap();
    assert_ne!(listener.local(), preferred.get());
    let local = SocketAddr::from((Ipv4Addr::LOCALHOST, listener.local()));

    let (mut client, mut peer, interrupted) = request(local, &origin);
    kill_process(interrupted, Signal::KILL).unwrap();
    closed(&mut client);
    closed(&mut peer);
    let error = events.recv_timeout(LIMIT).unwrap().unwrap();
    assert!(error.contains("SSH forwarding failed"), "{error}");

    let (mut client, mut peer, active) = request(local, &origin);
    drop(listener);
    closed(&mut client);
    closed(&mut peer);

    // Drop wakes the listener without joining network threads on GPUI's foreground thread.
    // Wait for the worker to reap its child and the listener to close its bound descriptor.
    let deadline = Instant::now() + LIMIT;
    loop {
        match TcpStream::connect_timeout(&local, LIMIT) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                if test_kill_process(active) == Err(rustix::io::Errno::SRCH) {
                    break;
                }
            }
            // Linux can reset a connect that races the listening socket's close.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) => {}
            Err(e) => panic!("checking the stopped listener: {e}"),
            Ok(_) => {}
        }
        assert!(
            Instant::now() < deadline,
            "channel or listener survived Stop"
        );
        thread::yield_now();
    }
}

fn request(local: SocketAddr, origin: &TcpListener) -> (TcpStream, TcpStream, Pid) {
    let mut client = TcpStream::connect_timeout(&local, LIMIT).unwrap();
    client.set_read_timeout(Some(LIMIT)).unwrap();
    client.set_write_timeout(Some(LIMIT)).unwrap();
    let mut pid = String::new();
    BufReader::new(&client).read_line(&mut pid).unwrap();
    let pid = Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
    client.write_all(b"ping\n").unwrap();
    let mut inbound = [PollFd::new(origin, PollFlags::IN)];
    assert_eq!(
        poll(&mut inbound, Some(&LIMIT.try_into().unwrap())).unwrap(),
        1
    );
    let (mut peer, _) = origin.accept().unwrap();
    peer.set_read_timeout(Some(LIMIT)).unwrap();
    peer.set_write_timeout(Some(LIMIT)).unwrap();
    let mut data = [0; 5];
    peer.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"ping\n");
    peer.write_all(b"pong\n").unwrap();
    client.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"pong\n");
    (client, peer, pid)
}

fn closed(stream: &mut TcpStream) {
    match stream.read(&mut [0]) {
        Ok(0) => {}
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
        result => panic!("expected channel closure, got {result:?}"),
    }
}
