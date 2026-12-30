//! Job Object: 자식 프로세스와 그 자손을 한 묶음으로 끝낸다.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};

use crate::error::Win32Error;

/// 이름 없는 Job Object. 핸들을 닫아도 안의 프로세스는 계속 돈다.
#[derive(Debug)]
pub struct JobObject(OwnedHandle);

impl JobObject {
    pub fn new() -> Result<Self, Win32Error> {
        // SAFETY: 두 인자가 null이면 기본 보안 속성의 이름 없는 Job Object를 만든다.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(Win32Error::last());
        }
        // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    /// 끈 구실을 하는 묶음: 이 핸들이 닫히면(쥐고 있던 프로세스가 어떻게든 끝나면) 안에 넣은 프로세스도 끝난다.
    /// 넣은 프로세스가 만드는 자손은 묶음에 들어오지 않는다.
    pub fn tie() -> Result<Self, Win32Error> {
        let job = Self::new()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        // SAFETY: `limits`는 이 호출 동안 살아 있는, 정보 종류에 맞는 구조체이고 크기를 그대로 넘긴다.
        let ok = unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(Win32Error::last());
        }
        Ok(job)
    }

    /// 이 핸들이 닫힐 때 안의 프로세스를 끝낼지를 켜고 끈다.
    pub fn set_kill_on_close(&self, on: bool) -> Result<(), Win32Error> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = if on {
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        } else {
            0
        };
        // SAFETY: `limits`는 이 호출 동안 살아 있는, 정보 종류에 맞는 구조체이고 크기를 그대로 넘긴다.
        let ok = unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(Win32Error::last());
        }
        Ok(())
    }

    /// 프로세스를 이 묶음에 넣는다. 그 프로세스가 뒤에 만드는 자손도 함께 들어온다.
    pub(crate) fn assign(&self, process: &OwnedHandle) -> Result<(), Win32Error> {
        // SAFETY: 두 핸들은 각각의 소유자가 살아 있는 동안 유효하다.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process.as_raw_handle()) } == 0
        {
            return Err(Win32Error::last());
        }
        Ok(())
    }

    /// 묶음 안의 프로세스를 모두 끝낸다. 그 프로세스들의 종료 코드는 `exit_code`가 된다.
    pub fn terminate(&self, exit_code: u32) -> Result<(), Win32Error> {
        // SAFETY: `self.0`은 이 값이 소유한 유효한 Job Object 핸들이다.
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), exit_code) } == 0 {
            return Err(Win32Error::last());
        }
        Ok(())
    }
}
