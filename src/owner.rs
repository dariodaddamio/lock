//! Which agent process a hook call belongs to, and whether it is still alive. A hook
//! runs as a child of the agent (Claude Code, Codex, Cursor), often through a shell, so
//! the owner is the nearest ancestor that is not a shell. A snapshot records its owner,
//! so that a snapshot whose agent has exited is known to belong to no running command:
//! such a snapshot no longer makes `lock approve` wait, and the sweep removes it.
//!
//! A process id can be reused, so the owner is recorded with its start time, and it
//! counts as alive only while a process with the same id and start time exists. When
//! lock cannot find out, it records nothing and falls back to the snapshot's age.

use serde_json::{Value, json};

/// Programs that start a hook on behalf of the agent and exit with it.
const LAUNCHERS: [&str; 11] = [
    "cmd",
    "bash",
    "sh",
    "dash",
    "zsh",
    "fish",
    "powershell",
    "pwsh",
    "conhost",
    "env",
    "lock",
];

/// How many ancestors lock looks through for the agent.
const DEPTH: usize = 6;

fn launcher(name: &str) -> bool {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    LAUNCHERS.contains(&name)
}

#[derive(Clone, Debug, PartialEq)]
struct Process {
    parent: u32,
    name: String,
    started: u64,
}

/// The agent process that started this hook, as `{"pid", "started", "name"}`.
pub fn current() -> Option<Value> {
    let mut processes = sys::Processes::default();
    let (pid, agent) = agent_above(std::process::id(), |pid| processes.find(pid))?;
    Some(json!({ "pid": pid, "started": sys::text(agent.started), "name": agent.name }))
}

fn agent_above(pid: u32, mut find: impl FnMut(u32) -> Option<Process>) -> Option<(u32, Process)> {
    let mut child = find(pid)?;
    for _ in 0..DEPTH {
        let pid = child.parent;
        let parent = find(pid)?;
        let took_over_the_id = parent.started > child.started;
        if took_over_the_id {
            return None;
        }
        if !launcher(&parent.name) {
            return Some((pid, parent));
        }
        child = parent;
    }
    None
}

/// Whether a recorded owner still runs. `None` when the record cannot be read.
pub fn alive(owner: &Value) -> Option<bool> {
    let pid = u32::try_from(owner.get("pid")?.as_u64()?).ok()?;
    let started = owner.get("started")?.as_str()?;
    Some(sys::started_like(pid, started).as_deref() == Some(started))
}

#[cfg(windows)]
mod sys {
    use super::Process;
    use std::collections::HashMap;
    use std::ffi::c_void;

    type Handle = *mut c_void;
    const SNAPSHOT_PROCESSES: u32 = 0x2;
    const QUERY_LIMITED: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut Entry) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            form: u32,
            name: *mut u16,
            length: *mut u32,
        ) -> i32;
        fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
        fn GetProcessTimes(
            process: Handle,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process: Handle,
            class: u32,
            into: *mut c_void,
            length: u32,
            needed: *mut u32,
        ) -> i32;
    }

    /// Asks each process for its parent. Only when one does not answer lock has Windows list
    /// all of them, once: that takes a hundred times as long.
    #[derive(Default)]
    pub struct Processes(Option<HashMap<u32, (u32, String)>>);

    impl Processes {
        /// What is known about a process that runs.
        pub fn find(&mut self, pid: u32) -> Option<Process> {
            let started = created(pid)?;
            let (parent, name) = match asked(pid) {
                Some(found) => found,
                None => {
                    if self.0.is_none() {
                        self.0 = listed();
                    }
                    self.0.as_ref()?.get(&pid).cloned()?
                }
            };
            Some(Process {
                parent,
                name,
                started,
            })
        }
    }

    pub(super) fn asked(pid: u32) -> Option<(u32, String)> {
        // SAFETY: the handle is checked and closed. `basic` has the size and alignment of
        // PROCESS_BASIC_INFORMATION, six fields as large as a pointer, of which the last is the
        // parent. `length` says how many letters fit into `name`.
        unsafe {
            let process = OpenProcess(QUERY_LIMITED, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut code = 0u32;
            let mut basic = [0usize; 6];
            let size = std::mem::size_of_val(&basic) as u32;
            let mut name = [0u16; 1024];
            let mut length = name.len() as u32;
            let known = GetExitCodeProcess(process, &mut code) != 0
                && code == STILL_ACTIVE
                && NtQueryInformationProcess(process, 0, basic.as_mut_ptr().cast(), size, &mut 0)
                    == 0
                && QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut length) != 0;
            CloseHandle(process);
            let path = String::from_utf16_lossy(name.get(..length as usize)?);
            let name = path.rsplit('\\').next()?;
            (known && !name.is_empty()).then(|| (basic[5] as u32, name.to_string()))
        }
    }

    /// Every process that runs, with its parent and the name of its program.
    pub(super) fn listed() -> Option<HashMap<u32, (u32, String)>> {
        // SAFETY: the snapshot handle is checked and closed; `entry` is a properly
        // sized, initialized struct that the calls only write into.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(SNAPSHOT_PROCESSES, 0);
            if snapshot.is_null() || snapshot as isize == -1 {
                return None;
            }
            let mut entry: Entry = std::mem::zeroed();
            entry.size = std::mem::size_of::<Entry>() as u32;
            let mut found = HashMap::new();
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more {
                let len = entry.exe.iter().position(|&c| c == 0).unwrap_or(260);
                let name = String::from_utf16_lossy(&entry.exe[..len]);
                found.entry(entry.pid).or_insert((entry.parent, name));
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            Some(found)
        }
    }

    /// The time as the record of a snapshot has it.
    pub fn text(started: u64) -> String {
        started.to_string()
    }

    /// When a process started, in the form of an earlier record.
    pub fn started_like(pid: u32, _recorded: &str) -> Option<String> {
        created(pid).map(text)
    }

    /// When `pid` started, or `None` when no such process runs.
    pub fn created(pid: u32) -> Option<u64> {
        // SAFETY: the process handle is checked and closed; the out parameters are
        // local values that outlive the calls.
        unsafe {
            let process = OpenProcess(QUERY_LIMITED, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut code = 0u32;
            let (mut created, mut exited, mut kernel, mut user) = Default::default();
            let ok = GetExitCodeProcess(process, &mut code) != 0
                && code == STILL_ACTIVE
                && GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
            CloseHandle(process);
            let created: FileTime = created;
            ok.then(|| (u64::from(created.high) << 32) | u64::from(created.low))
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::Process;
    use std::process::Command;

    const START: &str = "start ";

    /// Has nothing to keep here. The empty field lets `default` make it, as on Windows.
    #[derive(Default)]
    pub struct Processes(());

    impl Processes {
        /// What is known about a process that runs.
        pub fn find(&mut self, pid: u32) -> Option<Process> {
            process(pid)
        }
    }

    /// The time as the record of a snapshot has it.
    pub fn text(started: u64) -> String {
        format!("{START}{started}")
    }

    /// When a process started, in the form of an earlier record. Up to 0.5.0 that was the time
    /// that `ps` shows.
    pub fn started_like(pid: u32, recorded: &str) -> Option<String> {
        if recorded.starts_with(START) {
            return process(pid).map(|found| text(found.started));
        }
        let output = Command::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let shown = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (output.status.success() && !shown.is_empty()).then_some(shown)
    }

    #[cfg(target_os = "linux")]
    fn process(pid: u32) -> Option<Process> {
        const PARENT: usize = 1;
        const STARTED: usize = 19;
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        let (start, after_name) = stat.rsplit_once(") ")?;
        let fields: Vec<&str> = after_name.split(' ').collect();
        Some(Process {
            parent: fields.get(PARENT)?.parse().ok()?,
            name: start.split_once('(')?.1.to_string(),
            started: fields.get(STARTED)?.parse().ok()?,
        })
    }

    #[cfg(target_os = "macos")]
    fn process(pid: u32) -> Option<Process> {
        // SAFETY: the struct is plain numbers and letters, and the call gets its size and
        // tells how much of it was filled.
        let found = unsafe {
            let mut found: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of_val(&found) as i32;
            let into = (&raw mut found).cast();
            let filled = libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, into, size);
            (filled == size).then_some(found)?
        };
        let letters = found.pbi_comm.iter().map(|letter| *letter as u8);
        let name: Vec<u8> = letters.take_while(|letter| *letter != 0).collect();
        Some(Process {
            parent: found.pbi_ppid,
            name: String::from_utf8_lossy(&name).into_owned(),
            started: found.pbi_start_tvsec * 1_000_000 + found.pbi_start_tvusec,
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn process(_pid: u32) -> Option<Process> {
        None
    }
}

/// The recorded start time of a process, for tests in other modules.
#[cfg(test)]
pub fn tests_started(pid: u32) -> String {
    let found = sys::Processes::default().find(pid);
    sys::text(found.expect("a process that runs").started)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: a snapshot whose agent exited must stop counting as a running command, and
    /// a process that still runs must keep counting.
    #[test]
    fn a_running_process_is_alive_and_an_exited_one_is_not() {
        let me = std::process::id();
        let record = json!({ "pid": me, "started": tests_started(me) });
        assert_eq!(alive(&record), Some(true));
        let mut child = std::process::Command::new("git")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("git runs");
        let pid = child.id();
        let started = sys::Processes::default().find(pid);
        let started = started.map(|found| sys::text(found.started));
        child.wait().expect("git exits");
        let gone = json!({ "pid": pid, "started": started.unwrap_or_else(|| "0".into()) });
        assert_eq!(alive(&gone), Some(false));
        let reused = json!({ "pid": me, "started": "1" });
        assert_eq!(alive(&reused), Some(false));
    }

    /// Why: lock asks each process for its parent, and the answer has to be the one that the
    /// list of all processes gives.
    #[cfg(windows)]
    #[test]
    fn a_process_that_is_asked_names_the_same_parent_as_the_list() {
        let all = sys::listed().expect("processes");
        let me = std::process::id();
        let (parent, name) = sys::asked(me).expect("this process");
        assert_eq!(all.get(&me), Some(&(parent, name)));
        assert_eq!(sys::asked(parent), all.get(&parent).cloned());
        assert_eq!(sys::asked(3), None, "no process has an odd id");
    }

    #[test]
    fn a_process_that_started_after_its_child_is_not_the_parent() {
        let process = |parent, name: &str, started| Process {
            parent,
            name: name.into(),
            started,
        };
        let agent_started = |agent, shell| {
            let found = agent_above(3, |pid| match pid {
                3 => Some(process(2, "lock", 300)),
                2 => Some(process(1, "bash", shell)),
                1 => Some(process(0, "claude", agent)),
                _ => None,
            });
            found.map(|(pid, _)| pid)
        };
        assert_eq!(agent_started(100, 200), Some(1));
        assert_eq!(agent_started(200, 200), Some(1), "in the same moment");
        assert_eq!(
            agent_started(201, 200),
            None,
            "a new process with the id of the agent"
        );
        assert_eq!(
            agent_started(100, 301),
            None,
            "a new process with the id of the shell"
        );
    }

    #[test]
    fn the_system_names_the_parent_of_this_process() {
        let mut child = std::process::Command::new("git")
            .args(["cat-file", "--batch"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("git runs");
        let mut processes = sys::Processes::default();
        let me = processes.find(std::process::id()).expect("this process");
        let found = processes.find(child.id());
        drop(child.stdin.take());
        child.wait().expect("git ends");
        if let Some(found) = found {
            assert_eq!(found.parent, std::process::id());
            assert!(found.started >= me.started);
            assert!(!found.name.is_empty());
        }
        assert!(!me.name.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_record_of_an_earlier_version_still_counts() {
        let output = std::process::Command::new("ps")
            .args(["-o", "lstart=", "-p", &std::process::id().to_string()])
            .output();
        let Some(shown) = output.ok().filter(|output| output.status.success()) else {
            return;
        };
        let shown = String::from_utf8_lossy(&shown.stdout).trim().to_string();
        let record = json!({ "pid": std::process::id(), "started": shown });
        assert_eq!(alive(&record), Some(true));
    }

    #[test]
    fn shells_and_lock_itself_are_not_the_agent() {
        assert!(launcher("C:\\Windows\\System32\\cmd.exe"));
        assert!(launcher("bash"));
        assert!(launcher("pwsh.exe"));
        assert!(!launcher("claude.exe"));
        assert!(!launcher("node"));
        assert!(!launcher("Cursor.exe"));
    }
}
