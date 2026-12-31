//! Ties helper processes to SnipClip's own lifetime.
//!
//! ffmpeg used to outlive a crash or a forced close, and an orphaned one kept recording the
//! screen to disk with nothing left to stop it. Windows ends every process in this job as soon
//! as SnipClip's handle to it closes, which happens however SnipClip goes away.

use std::process::Child;

#[cfg(windows)]
fn job_handle() -> Option<usize> {
    use std::sync::OnceLock;
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // kept open on purpose until the process ends
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(None, None).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of_val(&info) as u32,
        )
        .ok()?;
        Some(job.0 as usize)
    })
}

/// A helper process with everything it started. The ffmpeg on PATH can be a small launcher
/// (Chocolatey installs one) that runs the real program as a second process. Ending only the
/// launcher would leave the real one recording, and holding on to the pipes we read.
pub struct Family {
    /// A job of its own, inside the one for all helpers.
    #[cfg(windows)]
    job: Option<usize>,
}

impl Family {
    pub fn end(&self, child: &mut Child) {
        #[cfg(windows)]
        if let Some(job) = self.job {
            use windows::Win32::{Foundation::HANDLE, System::JobObjects::TerminateJobObject};
            if let Err(e) = unsafe { TerminateJobObject(HANDLE(job as *mut _), 1) } {
                eprintln!("could not end everything a helper process started: {e}");
            }
        }
        let _ = child.kill();
    }
}

#[cfg(windows)]
impl Drop for Family {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        // Closing it ends nothing: this job has no such limit
        if let Some(job) = self.job {
            let _ = unsafe { CloseHandle(HANDLE(job as *mut _)) };
        }
    }
}

#[cfg(windows)]
pub fn adopt(child: &Child) -> Family {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
    if let Some(job) = job_handle() {
        let result = unsafe {
            AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle()))
        };
        if let Err(e) = result {
            eprintln!("could not tie a helper process to SnipClip: {e}");
        }
    }
    let job = unsafe { CreateJobObjectW(None, None) }.ok();
    let mut family = Family { job: job.map(|j| j.0 as usize) };
    if let Some(job) = job {
        if let Err(e) = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) } {
            // One that has already finished can't join, and there is nothing left to end
            eprintln!("could not group a helper process: {e}");
            drop(std::mem::replace(&mut family, Family { job: None }));
        }
    }
    family
}

#[cfg(not(windows))]
pub fn adopt(_child: &Child) -> Family {
    Family {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn ending_a_launcher_ends_the_program_it_started() {
        use std::io::Read;
        use std::time::{Duration, Instant};
        // cmd waits for ping, which holds the same output pipe
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let family = adopt(&child);
        let mut output = child.stdout.take().unwrap();
        // the first line comes from ping, so it is running
        output.read_exact(&mut [0; 20]).unwrap();
        let ended = Instant::now();
        family.end(&mut child);
        child.wait().unwrap();
        output.read_to_end(&mut Vec::new()).unwrap();
        assert!(ended.elapsed() < Duration::from_secs(10), "{:?}", ended.elapsed());
    }

    #[test]
    fn adopted_processes_are_in_a_job_that_ends_with_us() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            JobObjectExtendedLimitInformation, QueryInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        // a process that asks which job limits apply to a sibling is not possible, so check the
        // child's membership and the limit flag of the job itself
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let _family = adopt(&child);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let mut in_job = windows::core::BOOL(0);
        unsafe {
            windows::Win32::System::JobObjects::IsProcessInJob(
                HANDLE(child.as_raw_handle()),
                Some(HANDLE(job_handle().unwrap() as *mut _)),
                &mut in_job,
            )
            .unwrap();
            QueryInformationJobObject(
                Some(HANDLE(job_handle().unwrap() as *mut _)),
                JobObjectExtendedLimitInformation,
                &mut info as *mut _ as *mut _,
                std::mem::size_of_val(&info) as u32,
                None,
            )
            .unwrap();
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(in_job.as_bool());
        assert!(info.BasicLimitInformation.LimitFlags.0 & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.0 != 0);
    }
}
