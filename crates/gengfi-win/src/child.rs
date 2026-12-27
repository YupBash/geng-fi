//! A helper program that never outlives Geng-fi: it is stopped when its
//! [`TiedChild`] is dropped, and by the system if Geng-fi crashes or is killed.
//!
//! Windows: the program is in a job object whose last handle is ours; Windows
//! ends the job when that handle goes, however it goes. Elsewhere: a tiny shell
//! starts the program, then waits for the end of its input, a pipe only
//! Geng-fi holds the other end of; it stops the program when the pipe closes.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{Child, ChildStderr, Stdio};
use std::time::{Duration, Instant};

/// How long the program has to stop by itself before it is killed.
const GRACE: Duration = Duration::from_secs(3);

/// A running program tied to this process.
#[derive(Debug)]
pub struct TiedChild {
    child: Child,
    #[cfg(windows)]
    job: Option<imp::Job>,
}

impl TiedChild {
    /// Starts `program`, without a window. Returns its error output too, which
    /// must be read (a full pipe would block it) and ends when the program does.
    /// The variables of the environment `drop_env` accepts are not passed on.
    pub fn spawn(
        program: &Path,
        args: &[&OsStr],
        drop_env: impl Fn(&str) -> bool,
    ) -> io::Result<(TiedChild, ChildStderr)> {
        let mut command = imp::command(program, args);
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(&drop_env) {
                command.env_remove(name);
            }
        }
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let stderr = child.stderr.take().ok_or_else(|| io::Error::other("no error output"))?;
        #[cfg(windows)]
        {
            let job = match imp::Job::holding(&child) {
                Ok(job) => job,
                Err(e) => {
                    // Better no helper than one that could stay behind.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            };
            Ok((TiedChild { child, job: Some(job) }, stderr))
        }
        #[cfg(not(windows))]
        Ok((TiedChild { child }, stderr))
    }

    /// Stops the program and waits until it is gone.
    pub fn stop(&mut self) {
        #[cfg(windows)]
        drop(self.job.take());
        // The end of its input tells the shell to stop the program.
        #[cfg(not(windows))]
        drop(self.child.stdin.take());
        let until = Instant::now() + GRACE;
        while Instant::now() < until {
            match self.child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                _ => return,
            }
        }
        imp::kill(&mut self.child);
        let _ = self.child.wait();
    }
}

impl Drop for TiedChild {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(windows))]
mod imp {
    use std::ffi::OsStr;
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    /// `"$@"` is the program. Once it runs, the shell lets go of the error
    /// output (so that it ends with the program) and waits for its own input to
    /// end: `read` returns when Geng-fi closes the pipe or dies.
    const KEEPER: &str = r#""$@" </dev/null &
p=$!
exec 2>/dev/null
read -r _
kill "$p"
for _ in 1 2 3 4 5 6 7 8 9 10; do kill -0 "$p" || exit 0; sleep 0.1; done
kill -9 "$p""#;

    pub(super) fn command(program: &Path, args: &[&OsStr]) -> Command {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(KEEPER).arg("geng-fi-helper").arg(program).args(args).stdin(Stdio::piped());
        // A group of its own: Ctrl+C in a terminal goes to Geng-fi, which then
        // closes things in order.
        command.process_group(0);
        command
    }

    pub(super) fn kill(child: &mut Child) {
        // SAFETY: plain system call; the group is the one made above, and its
        // leader has not been waited for, so the number still stands for it.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
}

#[cfg(windows)]
mod imp {
    use crate::ffi::{AssignProcessToJobObject, CreateJobObjectW, SetInformationJobObject};
    use crate::util::OwnedHandle;
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use windows_sys::Win32::System::JobObjects::{
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub(super) fn command(program: &Path, args: &[&OsStr]) -> Command {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        command
    }

    pub(super) fn kill(child: &mut Child) {
        let _ = child.kill();
    }

    pub(super) struct Job(#[allow(dead_code, reason = "closing it ends the job")] OwnedHandle);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}
    // SAFETY: the handle is never used after creation, only closed.
    unsafe impl Sync for Job {}

    impl std::fmt::Debug for Job {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Job")
        }
    }

    impl Job {
        /// A job that ends `child` (and what it starts) when dropped.
        pub(super) fn holding(child: &Child) -> io::Result<Job> {
            // SAFETY: null attributes and name are allowed.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            let job = OwnedHandle::new(handle).ok_or_else(io::Error::last_os_error)?;
            // SAFETY: plain data, for which zeroes are valid.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: both handles are live and the structure has the announced size.
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) != 0
                    && AssignProcessToJobObject(job.0, child.as_raw_handle().cast()) != 0
            };
            if ok { Ok(Job(job)) } else { Err(io::Error::last_os_error()) }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only asks whether the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    fn gone(pid: i32) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while alive(pid) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        !alive(pid)
    }

    fn first_line(stderr: ChildStderr) -> (String, BufReader<ChildStderr>) {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        (line.trim().to_owned(), reader)
    }

    /// A program that says its process id, then stays; `deaf` ignores a polite stop.
    fn helper(deaf: bool) -> (TiedChild, ChildStderr) {
        let script = format!("{}echo $$ >&2; while :; do sleep 0.2; done", if deaf { "trap '' TERM; " } else { "" });
        let args = [OsStr::new("-c"), OsStr::new(&script)];
        TiedChild::spawn(Path::new("/bin/sh"), &args, |_| false).unwrap()
    }

    #[test]
    fn the_program_stops_with_its_owner() {
        for deaf in [false, true] {
            let (child, stderr) = helper(deaf);
            let (pid, _reader) = first_line(stderr);
            let pid: i32 = pid.parse().unwrap();
            assert!(alive(pid));
            drop(child);
            assert!(gone(pid), "deaf: {deaf}");
        }
    }

    #[test]
    fn its_error_output_ends_when_it_does() {
        let args =
            [OsStr::new("-c"), OsStr::new("echo \"$1|$KEPT|$TUNNEL_X\" >&2"), OsStr::new("x"), OsStr::new("a b")];
        // SAFETY: test-only variables nothing else reads.
        unsafe {
            std::env::set_var("KEPT", "kept");
            std::env::set_var("TUNNEL_X", "dropped");
        }
        let (_child, stderr) =
            TiedChild::spawn(Path::new("/bin/sh"), &args, |name| name.starts_with("TUNNEL_")).unwrap();
        let (line, mut reader) = first_line(stderr);
        assert_eq!(line, "a b|kept|");
        let mut rest = String::new();
        assert_eq!(reader.read_line(&mut rest).unwrap(), 0, "ended while the keeper still waits");
    }

    /// The owner is killed without a chance to clean up: run by the test below.
    #[test]
    #[ignore = "helper process of the next test"]
    fn owner_that_gets_killed() {
        if std::env::var_os("GENGFI_TEST_OWNER").is_none() {
            return;
        }
        let (_child, stderr) = helper(false);
        let (pid, _reader) = first_line(stderr);
        println!("pid={pid}");
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn the_program_stops_when_its_owner_is_killed() {
        let mut owner = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["child::tests::owner_that_gets_killed", "--exact", "--ignored", "--nocapture"])
            .env("GENGFI_TEST_OWNER", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(owner.stdout.take().unwrap());
        let pid: i32 = out
            .lines()
            .map_while(Result::ok)
            .find_map(|l| l.split_once("pid=").and_then(|(_, p)| p.trim().parse().ok()))
            .expect("the owner started its program");
        assert!(alive(pid));
        owner.kill().unwrap();
        owner.wait().unwrap();
        assert!(gone(pid), "still running after its owner was killed");
    }
}
