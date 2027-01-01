//! 백그라운드 작업(`명령 &`)과 작업 표.
//!
//! 작업은 쉘 상태를 복제한 서브쉘이고 스레드에서 돈다. 유닉스의 프로세스 ID에 해당하는 것이 없는
//! 작업(함수, 내장 명령, 복합 명령)에는 쉘이 가짜 번호를 붙인다. Windows의 프로세스 ID는 4의 배수라서
//! 홀수인 가짜 번호와 겹치지 않는다.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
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
    /// 작업이 무시하기로 한 신호들 (`(trap '' HUP; 명령) &`). 번호 자리의 비트다.
    ignored: AtomicU64,
    /// 작업의 맨 바깥이 도는 서브쉘 깊이. 그 안의 서브쉘이 건 `trap`은 작업의 것이 아니다.
    depth: AtomicUsize,
    /// 작업 제어(`set -m`, 대화형 쉘)로 띄워 제 프로세스 그룹을 이끈다. 아니면 쉘의 그룹에 든다.
    leads: AtomicBool,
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
            ignored: AtomicU64::new(0),
            depth: AtomicUsize::new(usize::MAX),
            leads: AtomicBool::new(false),
        }
    }

    /// 제 프로세스 그룹을 이끄는 작업인지 정한다.
    pub fn lead(&self, leads: bool) {
        self.leads.store(leads, Ordering::SeqCst);
    }

    pub fn leads(&self) -> bool {
        self.leads.load(Ordering::SeqCst)
    }

    /// 이 작업이 무시하는 신호들을 정한다.
    pub fn ignore(&self, mask: u64) {
        self.ignored.store(mask, Ordering::SeqCst);
    }

    /// 백그라운드 작업의 맨 바깥이 도는 서브쉘 깊이를 적어 둔다.
    pub fn settle(&self, depth: usize) {
        self.depth.store(depth, Ordering::SeqCst);
    }

    /// 깊이 `depth`의 쉘이 이 작업의 맨 바깥인가.
    pub fn is_top(&self, depth: usize) -> bool {
        self.depth.load(Ordering::SeqCst) == depth
    }

    pub fn group(&self) -> Option<&Arc<dyn ProcessGroup>> {
        self.group.as_ref()
    }

    /// 작업을 끝낸다: 작업의 외부 프로세스를 모두 끝내고, 쉘 쪽은 다음 명령을 실행하기 전에 멈춘다.
    ///
    /// 작업이 무시하기로 한 신호면 아무 일도 하지 않는다. `SIGKILL`은 무시할 수 없다.
    pub fn kill(&self, signal: u8) {
        if self.ignores(signal) {
            return;
        }
        self.mark(signal);
        if let Some(group) = &self.group {
            group.terminate(128 + u32::from(signal));
        }
    }

    /// 이 작업이 무시하기로 한 신호인가.
    pub fn ignores(&self, signal: u8) -> bool {
        !matches!(signal, 9 | 19)
            && signal < 64
            && self.ignored.load(Ordering::SeqCst) & 1 << signal != 0
    }

    /// 쉘 쪽만 멈추게 한다. 작업의 외부 프로세스는 건드리지 않는다.
    pub fn mark(&self, signal: u8) {
        self.signal.store(signal, Ordering::SeqCst);
    }

    /// 받은 신호를 `trap`이 처리했다. 작업은 이어서 돈다.
    pub fn acknowledge(&self) {
        self.signal.store(0, Ordering::SeqCst);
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
    /// 작업이 멈춰 있다 (Ctrl+Z, `kill -STOP`).
    stopped: AtomicBool,
    /// 쉘이 직접 띄운, 아직 끝나지 않은 이 작업의 프로세스들. 멈춘 앞쪽 작업에만 있다.
    members: Mutex<Members>,
}

#[derive(Debug, Default)]
struct Members {
    live: Vec<u32>,
    /// 작업의 종료 상태를 정하는 프로세스 (파이프라인의 마지막)와 그 종료 상태.
    lead: u32,
    result: Option<ExitStatus>,
    /// 멈출 때의 터미널 방식. `fg`가 되돌린다.
    modes: Option<(u32, u32)>,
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

    /// 멈춰 있는가.
    pub fn is_stopped(&self) -> bool {
        self.status().is_none() && self.completion.stopped.load(Ordering::SeqCst)
    }

    pub fn set_stopped(&self, stopped: bool) {
        self.completion.stopped.store(stopped, Ordering::SeqCst);
    }

    fn members(&self) -> std::sync::MutexGuard<'_, Members> {
        self.completion
            .members
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 멈추거나 다시 돌릴 프로세스들. 프로그램 하나를 띄운 백그라운드 작업이면 그 프로세스다.
    pub fn processes(&self) -> Vec<u32> {
        let live = self.members().live.clone();
        if live.is_empty() && !self.is_in_process() && self.status().is_none() {
            return vec![self.pid];
        }
        live
    }

    /// 앞쪽에서 돌던 프로세스가 이 작업에 들어온다.
    pub fn adopt(&self, process: u32) {
        let mut members = self.members();
        if !members.live.contains(&process) {
            members.live.push(process);
        }
        members.lead = process;
    }

    /// 작업의 프로세스 하나가 끝났다. 마지막 것이 끝나면 작업도 끝난다.
    pub fn process_done(&self, process: u32, status: ExitStatus) {
        let finished = {
            let mut members = self.members();
            members.live.retain(|live| *live != process);
            if process == members.lead || members.result.is_none() {
                members.result = Some(status);
            }
            members
                .live
                .is_empty()
                .then(|| members.result.unwrap_or(status))
        };
        if let Some(status) = finished {
            self.finish(status);
        }
    }

    pub fn has(&self, process: u32) -> bool {
        self.members().live.contains(&process)
    }

    pub fn terminal_modes(&self) -> Option<(u32, u32)> {
        self.members().modes
    }

    pub fn set_terminal_modes(&self, modes: Option<(u32, u32)>) {
        self.members().modes = modes;
    }

    /// 쉘 안에서 스레드로만 도는 작업인가 (가짜 번호를 받았다).
    pub fn is_in_process(&self) -> bool {
        self.pid % 2 == 1
    }
}

/// 터미널의 앞쪽에서 도는 명령. 대화형 쉘과 그 파이프라인의 단계들이 함께 쥔다.
///
/// 멈춤 글쇠(Ctrl+Z)를 누르면 여기 적힌 프로세스들이 멈추고, 기다리던 쪽은 그것을 작업 표로 넘긴 뒤
/// 프롬프트로 돌아간다.
#[derive(Debug, Default)]
pub struct Foreground {
    inner: Mutex<ForegroundInner>,
}

#[derive(Debug, Default)]
struct ForegroundInner {
    /// 쉘이 끝나기를 기다리고 있는 프로세스들.
    running: Vec<u32>,
    /// 프로세스를 기다리는 중이 아닌 파이프라인 단계의 수. 이런 단계는 멈출 수 없어서(쉘 안에서 도는
    /// 코드다), 하나라도 있으면 멈춤 글쇠를 받지 않는다.
    busy: usize,
    /// 지금 멈추고 있는 명령이 넘어간 작업.
    job: Option<Job>,
    /// 작업 표에 보일 명령의 글 (파이프라인 전체).
    label: Option<String>,
}

impl Foreground {
    fn inner(&self) -> std::sync::MutexGuard<'_, ForegroundInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 프로세스를 기다리기 시작한다. `stage`는 파이프라인의 단계 안에서 기다린다는 뜻이다.
    pub fn enter(&self, process: u32, stage: bool) {
        let mut inner = self.inner();
        inner.running.push(process);
        if stage {
            inner.busy = inner.busy.saturating_sub(1);
        }
    }

    /// 기다리기가 끝났다: 프로세스가 끝났거나(`status`) 작업으로 넘어갔다.
    pub fn leave(&self, process: u32, stage: bool, status: Option<ExitStatus>) {
        let mut inner = self.inner();
        inner.running.retain(|running| *running != process);
        if stage {
            inner.busy += 1;
        }
        if let (Some(job), Some(status)) = (&inner.job, status)
            && job.has(process)
        {
            job.process_done(process, status);
        }
        if inner.running.is_empty() {
            inner.job = None;
        }
    }

    /// 파이프라인의 단계 하나가 시작했다 / 끝났다.
    pub fn stage_started(&self) {
        self.inner().busy += 1;
    }

    pub fn stage_finished(&self) {
        let mut inner = self.inner();
        inner.busy = inner.busy.saturating_sub(1);
    }

    /// 파이프라인을 시작하면서 작업 표에 보일 글을 정한다. 끝나면 `None`으로 지운다.
    pub fn set_label(&self, label: Option<String>) {
        self.inner().label = label;
    }

    /// 멈춤 글쇠를 받아도 되면 멈출 프로세스들.
    pub fn stoppable(&self) -> Option<Vec<u32>> {
        let inner = self.inner();
        (inner.busy == 0 && !inner.running.is_empty()).then(|| inner.running.clone())
    }

    /// 멈춘 프로세스가 들어갈 작업. 이 명령에서 처음 멈춘 것이면 `create`로 작업을 만든다
    /// (`create`는 명령의 글을 받는다). 돌려주는 둘째 값은 새로 만들었는가이다.
    pub fn job_for(
        &self,
        process: u32,
        command: &str,
        create: impl FnOnce(String) -> Job,
    ) -> (Job, bool) {
        let mut inner = self.inner();
        let (job, created) = match &inner.job {
            Some(job) => (job.clone(), false),
            None => {
                let label = inner.label.clone().unwrap_or_else(|| command.to_string());
                let job = create(label);
                inner.job = Some(job.clone());
                (job, true)
            }
        };
        job.adopt(process);
        (job, created)
    }
}

/// 끝난 뒤에도 기억해 두는 보이지 않는 작업의 수.
const MAX_HIDDEN: usize = 16;

#[derive(Debug)]
pub struct JobTable {
    jobs: Vec<Job>,
    /// 표에서 뺐지만(`disown`) 아직 돌고 있는 작업들. 쉘 안에서 도는 것은 쉘이 끝날 때 마저 기다린다.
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

    /// 앞쪽에서 돌다가 멈춘 프로세스를 작업으로 올린다. `$!`는 바꾸지 않는다.
    pub fn add_process(
        &mut self,
        command: String,
        control: Arc<JobControl>,
        owner: u32,
        pid: u32,
    ) -> Job {
        let number = self.add(command, control, owner).number;
        self.set_pid(number, pid);
        let job = self.jobs.last().cloned();
        job.expect("the job was just added")
    }

    /// 멈춘 작업이 있는가.
    pub fn any_stopped(&self) -> bool {
        self.jobs.iter().any(Job::is_stopped)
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
            if job.status().is_none() {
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

    /// 목록에서 뺀 것과 보이지 않는 것까지, 이 쉘이 띄운 작업 모두.
    pub fn all(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().chain(&self.disowned).chain(&self.hidden)
    }

    /// 아직 쉘 안에서 스레드로 돌고 있는 작업들. 쉘이 끝나기 전에 이들을 기다려야 한다:
    /// 프로세스가 끝나면 스레드도 사라지기 때문이다.
    pub fn in_process(&self) -> Vec<Job> {
        self.all()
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
    fn a_stopped_foreground_command_becomes_a_job() {
        let table = Mutex::new(JobTable::default());
        let front = Foreground::default();
        front.set_label(Some("ping host | cat".to_string()));
        front.enter(400, false);
        front.enter(404, false);
        assert_eq!(front.stoppable(), Some(vec![400, 404]));
        let create = |label: String| table.lock().unwrap().add_process(label, control(), 0, 400);
        let (job, created) = front.job_for(400, "ping host", create);
        assert!(created && job.command == "ping host | cat" && !job.is_in_process());
        let (same, created) = front.job_for(404, "cat", |_| unreachable!());
        assert!(!created && same.number == job.number);
        job.set_stopped(true);
        assert!(job.is_stopped() && table.lock().unwrap().any_stopped());
        assert_eq!(job.processes(), vec![400, 404]);
        front.leave(400, false, None);
        front.leave(404, false, None);
        assert_eq!(front.stoppable(), None);
        // 마지막에 들어온 프로세스(파이프라인의 끝)의 종료 상태가 작업의 종료 상태다.
        job.process_done(404, ExitStatus::new(7));
        assert_eq!(job.status(), None);
        job.process_done(400, ExitStatus::new(1));
        assert_eq!(job.status(), Some(ExitStatus::new(7)));
        assert!(!job.is_stopped());
    }

    #[test]
    fn a_stage_running_shell_code_blocks_the_stop_key() {
        let front = Foreground::default();
        front.stage_started();
        front.stage_started();
        // 한 단계는 프로세스를 기다리고, 다른 단계는 쉘 안에서 돈다.
        front.enter(400, true);
        assert_eq!(front.stoppable(), None);
        front.stage_finished();
        assert_eq!(front.stoppable(), Some(vec![400]));
        front.leave(400, true, Some(ExitStatus::SUCCESS));
        front.stage_finished();
        assert_eq!(front.stoppable(), None);
    }

    #[test]
    fn killing_records_the_signal() {
        let control = control();
        assert_eq!(control.killed(), None);
        control.kill(15);
        assert_eq!(control.killed(), Some(15));
    }
}
