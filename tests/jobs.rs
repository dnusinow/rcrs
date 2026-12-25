use rcrs::jobs::{self, Jobs, Started, WaitOutcome};
use std::io;

fn fork_child(launch: &mut jobs::Launch, code: i32) -> io::Result<i32> {
    // The child runs only async-signal-safe launch setup and `_exit` without
    // unwinding, running Rust destructors, or accessing test runner state.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        let code = if launch.in_child().is_ok() { code } else { 125 };
        unsafe { libc::_exit(code) };
    }
    launch.add_child(pid)?;
    Ok(pid)
}

#[test]
fn foreground_wait_reports_pipeline_members_in_launch_order() {
    let mut jobs = Jobs::new(None).unwrap();
    let mut launch = jobs.prepare_launch().unwrap();
    fork_child(&mut launch, 42).unwrap();
    fork_child(&mut launch, 7).unwrap();

    let result = jobs.start(launch, "first | second".into(), false).unwrap();
    assert_eq!(
        result,
        Started::Foreground(vec![WaitOutcome::Exited(42), WaitOutcome::Exited(7)])
    );
    assert_eq!(jobs.active_count(), 0);
}

#[test]
fn background_status_survives_polling_and_is_consumed_by_wait() {
    let mut jobs = Jobs::new(None).unwrap();
    let mut launch = jobs.prepare_launch().unwrap();
    let pid = fork_child(&mut launch, 11).unwrap();
    assert_eq!(
        jobs.start(launch, "background".into(), true).unwrap(),
        Started::Background { id: 1, pid }
    );
    for _ in 0..100 {
        jobs.poll().unwrap();
        if jobs.active_count() == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(jobs.active_count(), 0);
    assert_eq!(jobs.wait(Some(pid)).unwrap(), vec![WaitOutcome::Exited(11)]);
    assert!(jobs.wait(Some(pid)).is_err());
}

#[test]
fn dropping_a_partial_launch_reaps_the_children_it_owns() {
    let jobs = Jobs::new(None).unwrap();
    let mut launch = jobs.prepare_launch().unwrap();
    let pid = fork_child(&mut launch, 0).unwrap();
    drop(launch);

    assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) }, -1);
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume() {
    if std::env::var_os("RCRS_ISOLATED_JOBS_PTY").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume",
                "--test-threads=1",
                "--nocapture",
            ])
            .env("RCRS_ISOLATED_JOBS_PTY", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "isolated test failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        );
        return;
    }

    use std::io::{Read, Write};
    use std::os::fd::FromRawFd;
    use std::time::{Duration, Instant};

    let mut master = -1;
    let pid = unsafe {
        libc::forkpty(
            &mut master,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert!(pid >= 0, "{}", io::Error::last_os_error());
    if pid == 0 {
        let result = pty_session();
        if let Err(error) = &result {
            write_marker(format!("job test: {error}\n").as_bytes());
        }
        unsafe { libc::_exit(if result.is_ok() { 0 } else { 1 }) };
    }

    let mut master = unsafe { std::fs::File::from_raw_fd(master) };
    let mut transcript = Vec::new();
    let exercise = (|| -> io::Result<()> {
        expect_pty(&mut master, &mut transcript, b"READY")?;
        master.write_all(&[0x1a])?;
        expect_pty(&mut master, &mut transcript, b"STOPPED")?;
        expect_pty(&mut master, &mut transcript, b"BACKGROUND STOPPED")?;
        // The child session prints before calling fg. Wait until the job
        // actually acquires the terminal before injecting SIGINT.
        expect_pty(&mut master, &mut transcript, b"FOREGROUND AGAIN")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let foreground = unsafe { libc::tcgetpgrp(std::os::fd::AsRawFd::as_raw_fd(&master)) };
            if foreground > 0 && foreground != pid {
                break;
            }
            if Instant::now() > deadline {
                return Err(io::Error::other("foreground group never changed"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        master.write_all(&[0x03])?;
        expect_pty(&mut master, &mut transcript, b"RECOVERED")
    })();

    if exercise.is_err() {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    let mut status = 0;
    // Keep the controlling terminal open until the session leader exits.
    // Closing the PTY master can deliver SIGHUP after RECOVERED is written.
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
    drop(master);
    assert!(
        exercise.is_ok() && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "{exercise:?}, wait status {status}, transcript {}",
        String::from_utf8_lossy(&transcript)
    );

    fn expect_pty(
        master: &mut std::fs::File,
        transcript: &mut Vec<u8>,
        text: &[u8],
    ) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !transcript.windows(text.len()).any(|window| window == text) {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "PTY test timed out",
                ));
            }
            let mut poll = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut poll, 1, 100) } > 0 {
                let mut chunk = [0; 512];
                let len = master.read(&mut chunk)?;
                if len == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "PTY closed"));
                }
                transcript.extend_from_slice(&chunk[..len]);
            }
        }
        Ok(())
    }

    fn pty_session() -> io::Result<()> {
        let mut controller = Jobs::new(Some(0))?;
        let mut launch = controller.prepare_launch()?;
        let (mut release_reader, mut read_gate) = std::os::unix::net::UnixStream::pair()?;
        for reader in [true, false] {
            let pid = unsafe { libc::fork() };
            if pid < 0 {
                return Err(io::Error::last_os_error());
            }
            if pid == 0 {
                if launch.in_child().is_err() {
                    unsafe { libc::_exit(125) };
                }
                if reader {
                    let mut modes = current_modes()?;
                    modes.c_lflag &= !libc::ECHO;
                    unsafe {
                        libc::tcsetattr(0, libc::TCSANOW, &modes);
                        libc::write(1, c"READY\n".as_ptr().cast(), 6);
                    }
                    // Begin a fresh terminal read only after the controller has
                    // resumed the pipeline in the background.
                    read_gate.read_exact(&mut [0])?;
                    unsafe {
                        let mut byte = 0_u8;
                        while libc::read(0, (&mut byte as *mut u8).cast(), 1) < 0 {
                            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                                break;
                            }
                        }
                    }
                } else {
                    loop {
                        unsafe { libc::pause() };
                    }
                }
                unsafe { libc::_exit(0) };
            }
            launch.add_child(pid)?;
        }

        let result = controller.start(launch, "reader | sleeper".into(), false)?;
        if result != Started::Foreground(vec![WaitOutcome::Stopped(libc::SIGTSTP); 2])
            || controller.stopped_count() != 1
            || !terminal_is_restored()?
        {
            return Err(io::Error::other(format!(
                "did not stop and restore the terminal: {result:?}"
            )));
        }
        write_marker(b"STOPPED\n");
        controller.background(None)?;
        release_reader.write_all(&[1])?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if controller
                .poll()?
                .iter()
                .any(|line| line.contains("Stopped"))
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other("background read did not stop the job"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        write_marker(b"BACKGROUND STOPPED\n");
        write_marker(b"FOREGROUND AGAIN\n");
        let result = controller.foreground(None)?;
        if result.len() != 2
            || !result.iter().all(|outcome| {
                matches!(
                    outcome,
                    WaitOutcome::Signaled {
                        signal: libc::SIGINT,
                        ..
                    }
                )
            })
            || !terminal_is_restored()?
            || controller.active_count() != 0
            || controller.stopped_count() != 0
        {
            return Err(io::Error::other(format!(
                "did not interrupt and reap the job: {result:?}"
            )));
        }
        write_marker(b"RECOVERED\n");
        Ok(())
    }

    fn write_marker(marker: &[u8]) {
        unsafe { libc::write(1, marker.as_ptr().cast(), marker.len()) };
    }

    fn current_modes() -> io::Result<libc::termios> {
        let mut modes = std::mem::MaybeUninit::uninit();
        if unsafe { libc::tcgetattr(0, modes.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { modes.assume_init() })
    }

    fn terminal_is_restored() -> io::Result<bool> {
        Ok(unsafe { libc::tcgetpgrp(0) == libc::getpgrp() }
            && current_modes()?.c_lflag & libc::ECHO != 0)
    }
}

#[test]
fn exit_warns_for_a_child_that_stopped_since_last_poll() {
    let mut jobs = Jobs::new(None).unwrap();
    let mut launch = jobs.prepare_launch().unwrap();
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        // Only async-signal-safe setup (`signal`, `raise`) and `_exit`.
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            libc::raise(libc::SIGSTOP);
            libc::_exit(0);
        }
    }
    launch.add_child(pid).unwrap();
    jobs.start(launch, "stopped child".into(), true).unwrap();

    // Observe the stop without consuming its event, so the job table still
    // thinks the child is running when the shell tries to exit.
    let mut event = std::mem::MaybeUninit::uninit();
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                event.as_mut_ptr(),
                libc::WSTOPPED | libc::WNOWAIT,
            )
        },
        0,
        "{}",
        io::Error::last_os_error()
    );
    let first_exit = jobs.can_exit();
    let second_exit = jobs.can_exit();
    jobs.hang_up().unwrap();
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
    assert!(
        !first_exit,
        "the first exit should warn about the stopped job"
    );
    assert!(second_exit, "the second exit should confirm");
}
