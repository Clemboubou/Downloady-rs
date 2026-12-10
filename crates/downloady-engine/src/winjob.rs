//! Job Objects Windows : un processus et TOUTE sa descendance meurent ensemble.
//!
//! POURQUOI : yt-dlp.exe est un bundle PyInstaller qui relance le vrai programme
//! dans un processus fils, lequel lance ffmpeg. Tuer le seul parent laissait le
//! téléchargement continuer en orphelin. `taskkill /T` est remplacé par
//! `TerminateJobObject`, et `KILL_ON_JOB_CLOSE` garantit qu'aucun processus ne
//! survit à l'application, même en cas de plantage.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{SetPriorityClass, SetProcessAffinityMask, HIGH_PRIORITY_CLASS};

    pub struct Job(isize);
    // Un HANDLE de job est utilisable depuis n'importe quel thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        /// Place le processus dans un job neuf ; règle priorité et affinité.
        pub fn attach(process: *mut c_void, high_priority: bool, affinity: Option<u64>) -> Option<Job> {
            unsafe {
                let ph = HANDLE(process);
                if high_priority {
                    let _ = SetPriorityClass(ph, HIGH_PRIORITY_CLASS);
                }
                if let Some(mask) = affinity {
                    let _ = SetProcessAffinityMask(ph, mask as usize);
                }
                let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if AssignProcessToJobObject(job, ph).is_err() {
                    let _ = CloseHandle(job);
                    return None;
                }
                Some(Job(job.0 as isize))
            }
        }

        pub fn terminate(&self) {
            unsafe {
                let _ = TerminateJobObject(HANDLE(self.0 as *mut c_void), 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(HANDLE(self.0 as *mut c_void));
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct Job;
    impl Job {
        pub fn attach(_p: *mut std::ffi::c_void, _h: bool, _a: Option<u64>) -> Option<Job> {
            None
        }
        pub fn terminate(&self) {}
    }
}

pub use imp::Job;
