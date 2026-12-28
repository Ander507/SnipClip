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

#[cfg(windows)]
pub fn adopt(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    if let Some(job) = job_handle() {
        let result = unsafe {
            AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle()))
        };
        if let Err(e) = result {
            eprintln!("could not tie a helper process to SnipClip: {e}");
        }
    }
}

#[cfg(not(windows))]
pub fn adopt(_child: &Child) {}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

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
        adopt(&child);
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
