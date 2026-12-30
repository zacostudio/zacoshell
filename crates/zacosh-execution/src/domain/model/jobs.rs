//! 백그라운드 작업(`명령 &`)과 작업 표.
//!
//! 작업은 쉘 상태를 복제한 서브쉘이고 스레드에서 돈다. 유닉스의 프로세스 ID에 해당하는 것이 없는
//! 작업(함수, 내장 명령, 복합 명령)에는 쉘이 가짜 번호를 붙인다. Windows의 프로세스 ID는 4의 배수라서
//! 홀수인 가짜 번호와 겹치지 않는다.

use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use zacosh_kernel::domain::ExitStatus;

use crate::domain::port::ProcessGroup;

/// 가짜 프로세스 번호의 시작. 홀수여야 한다.
const FIRST_PSEUDO_ID: u32 = 100_001;
/// 끝난 작업을 이만큼까지만 기억한다.
const MAX_FINISHED: usize = 1024;

/// 작업 하나를 밖에서 끝내는 손잡이. 작업 안에서 도는 서브쉘들이 함께 쥔다.
pub struct JobControl {
    /// 이 작업을 끝내라고 보낸 신호의 번호. 0이면 없다.
    signal: AtomicU8,
    /// 작업이 띄운 외부 프로세스들의 묶음.
    group: Option<Arc<dyn ProcessGroup>>,
}

impl fmt::Debug for JobControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobControl")
            .field("signal", &self.signal)
            .finish_non_exhaustive()
    }
}

impl JobControl {
    pub fn new(group: Option<Arc<dyn ProcessGroup>>) -> Self {
        Self {
            signal: AtomicU8::new(0),
            group,
        }
    }

    pub fn group(&self) -> Option<&Arc<dyn ProcessGroup>> {
        self.group.as_ref()
    }

    /// 작업을 끝낸다: 작업의 외부 프로세스를 모두 끝내고, 쉘 쪽은 다음 명령을 실행하기 전에 멈춘다.
    pub fn kill(&self, signal: u8) {
        self.signal.store(signal, Ordering::SeqCst);
        if let Some(group) = &self.group {
            group.terminate(128 + u32::from(signal));
        }
    }

    /// 이 작업을 끝내라고 보낸 신호.
    pub fn killed(&self) -> Option<u8> {
        match self.signal.load(Ordering::SeqCst) {
            0 => None,
            signal => Some(signal),
        }
    }
}

#[derive(Debug, Default)]
struct Completion {
    status: Mutex<Option<ExitStatus>>,
    finished: Condvar,
}

#[derive(Debug, Clone)]
pub struct Job {
    /// `%1`의 번호.
    pub number: usize,
    /// `$!`가 되는 번호. 외부 프로그램 하나를 띄운 작업이면 그 프로세스의 ID, 아니면 가짜 번호다.
    pub pid: u32,
    /// `jobs`가 보여 주는 명령.
    pub command: String,
    /// 이 작업을 시작한 쉘의 표. 인자 없는 `wait`는 자기가 시작한 작업만 기다린다.
    pub owner: u32,
    pub control: Arc<JobControl>,
    completion: Arc<Completion>,
}

impl Job {
    /// 끝났으면 종료 상태, 아직 돌고 있으면 `None`.
    pub fn status(&self) -> Option<ExitStatus> {
        *self
            .completion
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 작업이 끝났음을 알린다. 기다리던 쪽이 깨어난다.
    pub fn finish(&self, status: ExitStatus) {
        let mut slot = self
            .completion
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(status);
        self.completion.finished.notify_all();
    }

    /// 작업이 끝나기를 `timeout`까지 기다린다.
    pub fn wait_for(&self, timeout: Duration) -> Option<ExitStatus> {
        let slot = self
            .completion
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (slot, _) = self
            .completion
            .finished
            .wait_timeout_while(slot, timeout, |status| status.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot
    }

    /// 쉘 안에서 스레드로만 도는 작업인가 (가짜 번호를 받았다).
    pub fn is_in_process(&self) -> bool {
        self.pid % 2 == 1
    }
}

/// 끝난 뒤에도 기억해 두는 보이지 않는 작업의 수.
const MAX_HIDDEN: usize = 16;

#[derive(Debug)]
pub struct JobTable {
    jobs: Vec<Job>,
    /// 표에서 뺐지만(`disown`) 아직 쉘 안에서 돌고 있는 작업들. 쉘이 끝날 때 마저 기다린다.
    disowned: Vec<Job>,
    /// 작업 목록에 보이지 않는 작업들 (프로세스 치환). `wait $!`와 쉘의 종료가 기다린다.
    hidden: Vec<Job>,
    next_pseudo_id: u32,
    next_owner: u32,
}

impl Default for JobTable {
    fn default() -> Self {
        Self {
            jobs: Vec::new(),
            disowned: Vec::new(),
            hidden: Vec::new(),
            next_pseudo_id: FIRST_PSEUDO_ID,
            next_owner: 1,
        }
    }
}

impl JobTable {
    /// 새 작업을 표에 올린다. 번호는 지금 있는 작업들보다 하나 크다.
    pub fn add(&mut self, command: String, control: Arc<JobControl>, owner: u32) -> Job {
        // 끝난 작업이 너무 많이 쌓이면 오래된 것부터 잊는다.
        let finished = self
            .jobs
            .iter()
            .filter(|job| job.status().is_some())
            .count();
        if finished > MAX_FINISHED {
            let mut excess = finished - MAX_FINISHED;
            self.jobs.retain(|job| {
                let drop = excess > 0 && job.status().is_some();
                excess -= usize::from(drop);
                !drop
            });
        }
        let number = self.jobs.iter().map(|job| job.number).max().unwrap_or(0) + 1;
        let pid = self.next_pseudo_id;
        self.next_pseudo_id += 2;
        let job = Job {
            number,
            pid,
            command,
            owner,
            control,
            completion: Arc::default(),
        };
        self.jobs.push(job.clone());
        job
    }

    /// 작업이 띄운 프로세스의 ID를 알게 되었다.
    pub fn set_pid(&mut self, number: usize, pid: u32) {
        if let Some(job) = self.jobs.iter_mut().find(|job| job.number == number) {
            job.pid = pid;
        }
    }

    /// 시작한 순서대로의 작업들.
    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub fn by_pid(&self, pid: u32) -> Option<&Job> {
        self.jobs
            .iter()
            .chain(&self.hidden)
            .find(|job| job.pid == pid)
    }

    /// 작업 목록에 보이지 않는 작업을 적어 둔다. 작업 번호는 0이다.
    pub fn add_hidden(&mut self, command: String, control: Arc<JobControl>, owner: u32) -> Job {
        // 끝난 것은 최근 몇 개만 기억한다 (`wait $!`가 종료 상태를 물을 수 있게).
        while self.hidden.len() >= MAX_HIDDEN {
            let Some(index) = self.hidden.iter().position(|job| job.status().is_some()) else {
                break;
            };
            self.hidden.remove(index);
        }
        let pid = self.next_pseudo_id;
        self.next_pseudo_id += 2;
        let job = Job {
            number: 0,
            pid,
            command,
            owner,
            control,
            completion: Arc::default(),
        };
        self.hidden.push(job.clone());
        job
    }

    /// `%1`, `%%`, `%+`, `%-`, `%이름`, `%?글자`가 가리키는 작업. `spec`은 `%`를 뗀 부분이다.
    pub fn by_spec(&self, spec: &str) -> Option<&Job> {
        match spec {
            "" | "%" | "+" => self.jobs.last(),
            "-" => self.jobs.iter().rev().nth(1).or(self.jobs.last()),
            _ => {
                if let Ok(number) = spec.parse::<usize>() {
                    return self.jobs.iter().find(|job| job.number == number);
                }
                match spec.strip_prefix('?') {
                    Some(text) => self
                        .jobs
                        .iter()
                        .rev()
                        .find(|job| job.command.contains(text)),
                    None => self
                        .jobs
                        .iter()
                        .rev()
                        .find(|job| job.command.starts_with(spec)),
                }
            }
        }
    }

    pub fn remove(&mut self, number: usize) {
        if let Some(index) = self.jobs.iter().position(|job| job.number == number) {
            let job = self.jobs.remove(index);
            if job.status().is_none() && job.is_in_process() {
                self.disowned.retain(|job| job.status().is_none());
                self.disowned.push(job);
            }
        }
    }

    /// 백그라운드 작업 안의 쉘에 줄 새 표.
    pub fn new_owner(&mut self) -> u32 {
        let owner = self.next_owner;
        self.next_owner += 1;
        owner
    }

    /// 아직 쉘 안에서 스레드로 돌고 있는 작업들. 쉘이 끝나기 전에 이들을 기다려야 한다:
    /// 프로세스가 끝나면 스레드도 사라지기 때문이다.
    pub fn in_process(&self) -> Vec<Job> {
        self.jobs
            .iter()
            .chain(&self.disowned)
            .chain(&self.hidden)
            .filter(|job| job.status().is_none() && job.is_in_process())
            .cloned()
            .collect()
    }

    /// `jobs`의 `+`와 `-` 표시: 가장 최근 작업과 그 앞의 작업의 번호.
    pub fn current(&self) -> (Option<usize>, Option<usize>) {
        let mut recent = self.jobs.iter().rev().map(|job| job.number);
        (recent.next(), recent.next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control() -> Arc<JobControl> {
        Arc::new(JobControl::new(None))
    }

    #[test]
    fn jobs_are_numbered_and_found() {
        let mut table = JobTable::default();
        let first = table.add("sleep 5".to_string(), control(), 0);
        let second = table.add("make all".to_string(), control(), 0);
        assert_eq!((first.number, second.number), (1, 2));
        assert!(first.is_in_process() && first.pid != second.pid);
        assert_eq!(table.by_spec("1").map(|job| job.number), Some(1));
        assert_eq!(table.by_spec("%").map(|job| job.number), Some(2));
        assert_eq!(table.by_spec("-").map(|job| job.number), Some(1));
        assert_eq!(table.by_spec("sl").map(|job| job.number), Some(1));
        assert_eq!(table.by_spec("?all").map(|job| job.number), Some(2));
        assert_eq!(table.by_spec("9").map(|job| job.number), None);
        table.set_pid(1, 4320);
        assert_eq!(table.by_pid(4320).map(|job| job.number), Some(1));
        assert!(!table.by_pid(4320).is_some_and(Job::is_in_process));
        table.remove(1);
        table.remove(2);
        assert_eq!(table.add("again".to_string(), control(), 0).number, 1);
    }

    #[test]
    fn finishing_wakes_waiters() {
        let mut table = JobTable::default();
        let job = table.add("work".to_string(), control(), 0);
        assert_eq!(job.status(), None);
        assert_eq!(job.wait_for(Duration::from_millis(1)), None);
        let waiter = {
            let job = job.clone();
            std::thread::spawn(move || job.wait_for(Duration::from_secs(30)))
        };
        job.finish(ExitStatus::new(3));
        assert_eq!(waiter.join().unwrap(), Some(ExitStatus::new(3)));
        // 표 안의 사본도 같은 결과를 본다.
        assert_eq!(table.jobs()[0].status(), Some(ExitStatus::new(3)));
    }

    #[test]
    fn killing_records_the_signal() {
        let control = control();
        assert_eq!(control.killed(), None);
        control.kill(15);
        assert_eq!(control.killed(), Some(15));
    }
}
