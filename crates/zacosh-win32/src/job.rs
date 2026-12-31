//! Job Object: 자식 프로세스와 그 자손을 한 묶음으로 끝낸다.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, OpenJobObjectW,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::wide::to_wide_null;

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

    /// 이름 붙은 묶음을 만든다. 같은 사용자의 다른 프로세스가 그 이름으로 열 수 있다. 그 이름의 묶음이
    /// 이미 있으면 `None`이다 (다른 프로세스가 쓰고 있다).
    pub fn named(name: &str) -> Result<Option<Self>, Win32Error> {
        let wide =
            to_wide_null(std::ffi::OsStr::new(name)).map_err(|_| Win32Error::from_code(87))?;
        // SAFETY: `wide`는 NUL로 끝나는 UTF-16 문자열이고, 보안 속성은 기본값(null)이다.
        let (handle, code) = unsafe {
            let handle = CreateJobObjectW(ptr::null(), wide.as_ptr());
            (handle, GetLastError())
        };
        if handle.is_null() {
            return Err(Win32Error::from_code(code));
        }
        // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        Ok((code != ERROR_ALREADY_EXISTS).then_some(job))
    }

    /// 이름 붙은 묶음을 연다 (안을 보고 끝낼 수 있게). 그런 묶음이 없으면 `None`이다.
    pub fn open(name: &str) -> Option<Self> {
        const JOB_OBJECT_TERMINATE: u32 = 0x0008;
        const JOB_OBJECT_QUERY: u32 = 0x0004;
        let wide = to_wide_null(std::ffi::OsStr::new(name)).ok()?;
        // SAFETY: `wide`는 NUL로 끝나는 UTF-16 문자열이다.
        let handle =
            unsafe { OpenJobObjectW(JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE, 0, wide.as_ptr()) };
        // SAFETY: null이 아니면 이 프로세스가 새로 소유한 유효한 핸들이다.
        (!handle.is_null()).then(|| Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    /// 이 프로세스를 묶음에 넣는다. 뒤에 만드는 자손도 함께 들어온다.
    pub fn join_self(&self) -> Result<(), Win32Error> {
        // SAFETY: `self.0`은 유효한 묶음이고 `GetCurrentProcess`는 항상 유효한 의사 핸들을 돌려준다.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), GetCurrentProcess()) } == 0 {
            return Err(Win32Error::last());
        }
        Ok(())
    }

    /// 묶음 안에서 돌고 있는 프로세스들의 번호.
    pub fn members(&self) -> Vec<u32> {
        // 머리(개수 둘) 뒤에 번호들이 포인터 크기로 이어진다.
        let mut capacity = 64usize;
        loop {
            let words = 2 + capacity;
            let mut buffer = vec![0usize; words];
            // SAFETY: `buffer`는 적은 바이트 수만큼 쓸 수 있고 포인터 정렬을 만족한다.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    (words * size_of::<usize>()) as u32,
                    ptr::null_mut(),
                )
            };
            // SAFETY: 버퍼의 앞은 이 구조체의 머리다 (`u32` 둘). 정렬과 크기가 맞는다.
            let head = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            let (assigned, listed) = (
                head.NumberOfAssignedProcesses as usize,
                head.NumberOfProcessIdsInList as usize,
            );
            if ok == 0 && assigned > capacity && capacity < 1 << 16 {
                capacity = assigned + 64;
                continue;
            }
            let offset = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
                / size_of::<usize>();
            return buffer[offset..]
                .iter()
                .take(listed.min(capacity))
                .map(|id| *id as u32)
                .collect();
        }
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

    /// 안의 프로세스가 자식을 묶음 밖에 만들 수 있게 한다 (`CREATE_BREAKAWAY_FROM_JOB`으로 만들 때만이다).
    /// SIGHUP을 무시하고 도는 명령(`nohup`)이 작업의 나머지와 함께 끝나지 않게 하는 데 쓴다.
    pub fn allow_breakaway(&self) -> Result<(), Win32Error> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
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
