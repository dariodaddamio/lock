//! Starts git so that lock always gets to its own answer. A repository can be so large or so
//! damaged that a git command does not end, or takes all the memory of the computer. Lock ends
//! such a git and goes on as after any other error of git.

use std::io::{Read, Write};
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

const MOST_MEMORY_OF_ALL_GITS: u64 = 3 << 30;
const LARGEST_ANSWER: u64 = 1 << 29;
const TOO_LATE: &str = "git did not finish in time";
const TOO_LARGE: &str = "git gave a larger answer than lock can hold";

type Shared = Arc<Mutex<Child>>;

struct Running {
    children: Vec<Weak<Mutex<Child>>>,
    ended_because: Option<&'static str>,
}

static RUNNING: Mutex<Running> = Mutex::new(Running {
    children: Vec::new(),
    ended_because: None,
});
static DEADLINE: OnceLock<Instant> = OnceLock::new();

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Ends every git that still runs after this time, and starts none later.
pub fn stop_after(time: Duration) {
    let deadline = *DEADLINE.get_or_init(|| Instant::now() + time);
    let _ = std::thread::Builder::new().spawn(move || {
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        end_all(TOO_LATE);
    });
}

fn end_all(why: &'static str) {
    let children = {
        let mut running = held(&RUNNING);
        running.ended_because.get_or_insert(why);
        std::mem::take(&mut running.children)
    };
    sys::end_all();
    for child in children.iter().filter_map(Weak::upgrade) {
        let _ = held(&child).kill();
    }
}

fn start(command: &mut Command) -> Result<Shared, String> {
    if DEADLINE.get().is_some_and(|end| Instant::now() >= *end) {
        return Err(TOO_LATE.into());
    }
    let child = command
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    sys::limit(&child);
    let child = Arc::new(Mutex::new(child));
    let ended_because = {
        let mut running = held(&RUNNING);
        running.children.retain(|child| child.strong_count() > 0);
        running.children.push(Arc::downgrade(&child));
        running.ended_because
    };
    match ended_because {
        None => Ok(child),
        Some(why) => {
            let mut child = held(&child);
            let _ = child.kill();
            let _ = child.wait();
            Err(why.into())
        }
    }
}

fn wait_for_the_end(child: &Shared) -> Result<ExitStatus, String> {
    let status = held(child)
        .wait()
        .map_err(|error| format!("could not run git: {error}"))?;
    match held(&RUNNING).ended_because {
        Some(why) if !status.success() => Err(why.into()),
        _ => Ok(status),
    }
}

/// Reads all of an answer that lock can hold.
pub fn read_answer(from: impl Read) -> Result<Vec<u8>, String> {
    let mut found = Vec::new();
    from.take(LARGEST_ANSWER + 1)
        .read_to_end(&mut found)
        .map_err(|error| format!("could not read from git: {error}"))?;
    match found.len() as u64 > LARGEST_ANSWER {
        true => Err(TOO_LARGE.into()),
        false => Ok(found),
    }
}

/// Runs a git command to its end, like `Command::output`.
pub fn output(command: &mut Command) -> Result<Output, String> {
    let child = start(command.stderr(Stdio::piped()))?;
    let (stdout, stderr) = {
        let mut child = held(&child);
        (child.stdout.take(), child.stderr.take())
    };
    let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
        return Err("could not talk to git".into());
    };
    let or_end = |answer: Result<Vec<u8>, String>| {
        answer.inspect_err(|_| {
            let _ = held(&child).kill();
        })
    };
    let (given, said) = std::thread::scope(|scope| {
        let said = std::thread::Builder::new().spawn_scoped(scope, || or_end(read_answer(stderr)));
        let said = said.map_err(|error| format!("could not read from git: {error}"));
        if said.is_err() {
            let _ = held(&child).kill();
        }
        let given = or_end(read_answer(stdout));
        let said = said.and_then(|thread| {
            thread
                .join()
                .unwrap_or_else(|_| Err("could not read from git".into()))
        });
        (given, said)
    });
    let status = wait_for_the_end(&child);
    Ok(Output {
        stdout: given?,
        stderr: said?,
        status: status?,
    })
}

/// Gives a git command some lines to read, and its answer to `read`. The answer counts only
/// when git took every line and ended well, which the last two fields say.
pub fn talk<T>(
    command: &mut Command,
    input: &str,
    read: impl FnOnce(ChildStdout) -> Result<T, String>,
) -> Result<(T, bool, ExitStatus), String> {
    let child = start(command.stdin(Stdio::piped()).stderr(Stdio::null()))?;
    let (stdin, stdout) = {
        let mut child = held(&child);
        (child.stdin.take(), child.stdout.take())
    };
    let (Some(mut stdin), Some(stdout)) = (stdin, stdout) else {
        return Err("could not talk to git".into());
    };
    let (read, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input.as_bytes()));
        let read_and_close = read(stdout);
        (read_and_close, matches!(writer.join(), Ok(Ok(()))))
    });
    let status = wait_for_the_end(&child)?;
    Ok((read?, written, status))
}

#[cfg(unix)]
mod sys {
    use super::{MOST_MEMORY_OF_ALL_GITS, RUNNING, end_all as end_every_git, held};
    use std::process::Child;
    use std::sync::{Once, Weak};
    use std::time::Duration;

    pub fn end_all() {}

    /// Looks at the memory of every git from the first one on. A limit that the system keeps,
    /// and that leaves out the files that git only looks into, is not there on macOS.
    pub fn limit(_child: &Child) {
        static LOOKING: Once = Once::new();
        LOOKING.call_once(|| {
            let _ = std::thread::Builder::new().spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_millis(20));
                    let children = held(&RUNNING).children.clone();
                    let used = children
                        .iter()
                        .filter_map(Weak::upgrade)
                        .filter_map(|child| Some(child.try_lock().ok()?.id()))
                        .filter_map(own_memory)
                        .sum::<u64>();
                    if used > MOST_MEMORY_OF_ALL_GITS {
                        end_every_git("git needed more memory than lock lets it take");
                    }
                }
            });
        });
    }

    #[cfg(target_os = "linux")]
    fn own_memory(pid: u32) -> Option<u64> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let mut pages = text.split(' ').skip(1).map(str::parse::<u64>);
        let (all, of_files) = (pages.next()?.ok()?, pages.next()?.ok()?);
        // SAFETY: this only asks for a number.
        let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
        Some(all.saturating_sub(of_files) * page)
    }

    #[cfg(target_os = "macos")]
    fn own_memory(pid: u32) -> Option<u64> {
        // SAFETY: the struct is plain numbers, and the call fills the version that it is told.
        unsafe {
            let mut found: libc::rusage_info_v0 = std::mem::zeroed();
            let into = (&raw mut found).cast();
            let failed = libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V0, into);
            (failed == 0).then_some(found.ri_phys_footprint)
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn own_memory(_pid: u32) -> Option<u64> {
        None
    }
}

#[cfg(windows)]
mod sys {
    use super::MOST_MEMORY_OF_ALL_GITS;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr::null;
    use std::sync::OnceLock;

    type Handle = *mut c_void;
    const EXTENDED_LIMIT_INFORMATION: u32 = 9;
    const JOB_OBJECT_LIMIT_JOB_MEMORY: u32 = 0x200;

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimitInformation {
        process_time: i64,
        job_time: i64,
        flags: u32,
        smallest_working_set: usize,
        largest_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
        io_counters: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    unsafe extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: u32, of: *const c_void, size: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, code: u32) -> i32;
    }

    fn job_of_all_gits() -> Option<Handle> {
        static JOB: OnceLock<usize> = OnceLock::new();
        // SAFETY: the job is checked before it is used, and it stays open until lock ends.
        let job = *JOB.get_or_init(|| unsafe {
            let job = CreateJobObjectW(null(), null());
            let limits = ExtendedLimitInformation {
                flags: JOB_OBJECT_LIMIT_JOB_MEMORY,
                job_memory: usize::try_from(MOST_MEMORY_OF_ALL_GITS).unwrap_or(usize::MAX),
                ..ExtendedLimitInformation::default()
            };
            if !job.is_null() {
                let size = std::mem::size_of_val(&limits) as u32;
                let limits = (&raw const limits).cast();
                SetInformationJobObject(job, EXTENDED_LIMIT_INFORMATION, limits, size);
            }
            job as usize
        });
        (job != 0).then_some(job as Handle)
    }

    /// Puts git into the one job for all of them. What `cmd\git.exe` starts is in it too.
    pub fn limit(child: &Child) {
        if let Some(job) = job_of_all_gits() {
            // SAFETY: both handles are open.
            unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) };
        }
    }

    /// Ends every process in the job.
    pub fn end_all() {
        if let Some(job) = job_of_all_gits() {
            // SAFETY: the handle is open, and lock itself is not in the job.
            unsafe { TerminateJobObject(job, 1) };
        }
    }
}
