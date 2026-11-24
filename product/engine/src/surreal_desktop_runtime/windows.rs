use std::{
    env,
    ffi::{OsStr, OsString},
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN,
        TCP_TABLE_OWNER_PID_ALL,
    },
    System::{
        Console::{
            AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, GetConsoleProcessList,
            SetConsoleCtrlHandler, CTRL_C_EVENT,
        },
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
            InitializeProcThreadAttributeList, OpenProcess, QueryFullProcessImageNameW,
            ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
            CREATE_NEW_CONSOLE, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
            EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
            PROCESS_QUERY_LIMITED_INFORMATION, PROC_THREAD_ATTRIBUTE_JOB_LIST, STARTF_USESHOWWINDOW,
            STARTUPINFOEXW,
        },
    },
};

use super::{signal_through_helper, SHUTDOWN_TIMEOUT};

pub(super) fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

pub(super) struct OwnedServer {
    process: OwnedHandle,
    _job: OwnedHandle,
    pid: u32,
    cli: PathBuf,
}

impl OwnedServer {
    pub(super) fn start(cli: &Path, profile: &Path) -> io::Result<Self> {
        Self::launch(cli, profile, None)
    }

    /// Starts the server for a store that may not exist yet. SurrealDB applies the supplied
    /// root credentials only when the datastore has no root user, so a resumed bootstrap is safe.
    pub(super) fn start_initial(cli: &Path, profile: &Path, user: &str, password: &str) -> io::Result<Self> {
        Self::launch(cli, profile, Some((user, password)))
    }

    fn launch(cli: &Path, profile: &Path, initial_root: Option<(&str, &str)>) -> io::Result<Self> {
        let job = create_job()?;
        let job_handle = job.as_raw_handle();
        let attributes = AttributeList::new()?;
        if unsafe {
            UpdateProcThreadAttribute(attributes.pointer, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                std::ptr::from_ref(&job_handle).cast(), size_of::<std::os::windows::io::RawHandle>(),
                null_mut(), null())
        } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESHOWWINDOW;
        startup.StartupInfo.wShowWindow = 0; // SW_HIDE
        startup.lpAttributeList = attributes.pointer;
        let mut information: PROCESS_INFORMATION = unsafe { zeroed() };
        let program = wide(cli.as_os_str());
        let directory = wide(profile.as_os_str());
        let mut arguments = wide(OsStr::new(
            "surreal.exe start surrealkv:surrealkv --bind=127.0.0.1:0 --default-namespace=voxvulgi_trial \
             --default-database=copy --temporary-directory=surreal_temporary --deny-guests --deny-net --log=error",
        ));
        let environment = sanitized_environment(profile, initial_root);
        // Children inherit "ignore CTRL+C" from a launcher that started this app in a new process
        // group; the server would then ignore the graceful stop and never flush.
        unsafe { SetConsoleCtrlHandler(None, 0) };
        if unsafe {
            CreateProcessW(program.as_ptr(), arguments.as_mut_ptr(), null(), null(), 0,
                CREATE_NEW_CONSOLE | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(), directory.as_ptr(), &startup.StartupInfo, &mut information)
        } == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OwnedHandle::from_raw_handle(information.hProcess) };
        let thread = unsafe { OwnedHandle::from_raw_handle(information.hThread) };
        let result = Self { process, _job: job, pid: information.dwProcessId, cli: cli.to_path_buf() };
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            let error = io::Error::last_os_error();
            let _ = result.force_stop();
            return Err(error);
        }
        Ok(result)
    }

    pub(super) fn id(&self) -> u32 {
        self.pid
    }

    pub(super) fn has_exited(&self) -> io::Result<bool> {
        process_has_exited(&self.process)
    }

    pub(super) fn duplicate_process_handle(&self) -> io::Result<OwnedHandle> {
        self.process.try_clone()
    }

    fn force_stop(&self) -> io::Result<()> {
        if self.has_exited()? {
            return Ok(());
        }
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0 && !self.has_exited()? {
            return Err(io::Error::last_os_error());
        }
        if wait_for_exit(&self.process, Duration::from_secs(5))? {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::TimedOut, "owned server did not exit"))
        }
    }

    pub(super) fn shutdown(&mut self) -> Result<(), String> {
        let wait_error = "Could not verify isolated SurrealDB shutdown";
        if !self.has_exited().map_err(|_| wait_error)? {
            let result = signal_through_helper(self.pid, &self.cli).and_then(|()| {
                match wait_for_exit(&self.process, SHUTDOWN_TIMEOUT).map_err(|_| wait_error)? {
                    true => Ok(()),
                    false => Err("Isolated SurrealDB did not flush before the shutdown deadline".into()),
                }
            });
            if let Err(failure) = result {
                return match self.force_stop() {
                    Ok(()) => Err(format!("{failure}. Forced stop completed.")),
                    Err(_) => Err(format!("{failure}. Could not stop the owned isolated SurrealDB process.")),
                };
            }
        }
        let mut exit_code = 1;
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut exit_code) } == 0 {
            return Err(wait_error.into());
        }
        if exit_code != 0 {
            return Err("Isolated SurrealDB exited without a clean shutdown".into());
        }
        Ok(())
    }
}

impl Drop for OwnedServer {
    fn drop(&mut self) {
        if self.shutdown().is_err() {
            let _ = self.force_stop();
        }
    }
}

pub(super) fn process_has_exited(process: &OwnedHandle) -> io::Result<bool> {
    wait_for_exit(process, Duration::ZERO)
}

fn wait_for_exit(process: &OwnedHandle, timeout: Duration) -> io::Result<bool> {
    match unsafe { WaitForSingleObject(process.as_raw_handle(), timeout.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

fn create_job() -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32)
    } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

struct AttributeList {
    pointer: LPPROC_THREAD_ATTRIBUTE_LIST,
    _buffer: Vec<usize>,
}

impl AttributeList {
    fn new() -> io::Result<Self> {
        let mut required = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut required) };
        if required == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; required.div_ceil(size_of::<usize>())];
        let pointer = buffer.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(pointer, 1, 0, &mut required) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { pointer, _buffer: buffer })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.pointer) };
    }
}

fn sanitized_environment(profile: &Path, initial_root: Option<(&str, &str)>) -> Vec<u16> {
    let temporary = profile.join("surreal_temporary").into_os_string();
    let mut environment: Vec<_> = env::vars_os().filter(|(key, _)| {
        let key = key.to_string_lossy().to_ascii_uppercase();
        !key.starts_with("SURREAL_") && key != "TEMP" && key != "TMP"
    }).collect();
    environment.extend([(OsString::from("TEMP"), temporary.clone()), (OsString::from("TMP"), temporary)]);
    if let Some((user, password)) = initial_root {
        environment.extend([
            (OsString::from("SURREAL_USER"), OsString::from(user)),
            (OsString::from("SURREAL_PASS"), OsString::from(password)),
        ]);
    }
    environment.sort_unstable_by_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut result = Vec::new();
    for (key, value) in environment {
        result.extend(key.encode_wide());
        result.push(u16::from(b'='));
        result.extend(wide(&value));
    }
    result.push(0);
    result
}

const LOOPBACK: u32 = u32::from_ne_bytes([127, 0, 0, 1]);

fn tcp_rows() -> io::Result<Vec<MIB_TCPROW_OWNER_PID>> {
    let mut required = 0;
    // AF_INET
    let mut error = unsafe { GetExtendedTcpTable(null_mut(), &mut required, 0, 2, TCP_TABLE_OWNER_PID_ALL, 0) };
    for _ in 0..3 {
        if error != ERROR_INSUFFICIENT_BUFFER || !(4..=8 * 1024 * 1024).contains(&required) {
            break;
        }
        let mut buffer = vec![0u32; (required as usize).div_ceil(size_of::<u32>())];
        error = unsafe { GetExtendedTcpTable(buffer.as_mut_ptr().cast(), &mut required, 0, 2, TCP_TABLE_OWNER_PID_ALL, 0) };
        if error == 0 {
            let count = buffer.first().copied().unwrap_or_default() as usize;
            if count > buffer.len().saturating_sub(1) * size_of::<u32>() / size_of::<MIB_TCPROW_OWNER_PID>() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid TCP owner table"));
            }
            let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(1).cast(), count) };
            return Ok(rows.to_vec());
        }
    }
    Err(io::Error::from_raw_os_error(error as i32))
}

pub(super) fn owned_loopback_port(pid: u32) -> io::Result<Option<u16>> {
    let mut port = None;
    for row in tcp_rows()? {
        if row.dwOwningPid == pid && row.dwState == MIB_TCP_STATE_LISTEN as u32 {
            if row.dwLocalAddr != LOOPBACK || port.is_some() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected owned TCP listener"));
            }
            port = Some(u16::from_be(row.dwLocalPort as u16));
        }
    }
    Ok(port)
}

pub(super) fn peer_is_owned(pid: u32, port: u16, client_port: u16) -> io::Result<bool> {
    Ok(tcp_rows()?.into_iter().any(|row| {
        row.dwOwningPid == pid && row.dwState == MIB_TCP_STATE_ESTAB as u32
            && row.dwLocalAddr == LOOPBACK && row.dwRemoteAddr == LOOPBACK
            && u16::from_be(row.dwLocalPort as u16) == port
            && u16::from_be(row.dwRemotePort as u16) == client_port
    }))
}

pub(super) fn signal_owned_sibling(pid: u32, cli: &Path) -> io::Result<()> {
    let this = std::process::id();
    let denied = || io::Error::new(io::ErrorKind::PermissionDenied, "unexpected private console owner");
    if pid == 0 || pid == this {
        return Err(denied());
    }
    let parent = sibling_parent(this, pid)?.ok_or_else(denied)?;
    if process_image(parent)?.canonicalize()? != env::current_exe()?.canonicalize()? {
        return Err(denied());
    }
    if process_image(pid)?.canonicalize()? != cli || !cli.is_absolute() {
        return Err(denied());
    }
    unsafe { FreeConsole() };
    if unsafe { AttachConsole(pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        let mut peers = [0u32; 2];
        let count = unsafe { GetConsoleProcessList(peers.as_mut_ptr(), peers.len() as u32) };
        if count != 2 || !peers.contains(&pid) || !peers.contains(&this) {
            return Err(denied());
        }
        if unsafe { SetConsoleCtrlHandler(None, 1) } == 0 || unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    unsafe { FreeConsole() };
    result
}

fn sibling_parent(this: u32, sibling: u32) -> io::Result<Option<u32>> {
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut row: PROCESSENTRY32W = unsafe { zeroed() };
    row.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut parents = (None, None);
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut row) };
    while found != 0 {
        if row.th32ProcessID == this {
            parents.0 = Some(row.th32ParentProcessID);
        } else if row.th32ProcessID == sibling {
            parents.1 = Some(row.th32ParentProcessID);
        }
        if parents.0.is_some() && parents.1.is_some() {
            break;
        }
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut row) };
    }
    Ok(parents.0.filter(|parent| *parent != 0 && parents.1 == Some(*parent)))
}

fn process_image(pid: u32) -> io::Result<PathBuf> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut buffer = vec![0u16; 32_768];
    let mut len = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
}
