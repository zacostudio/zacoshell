use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// 스레드: 잠금, 통로, 조건 변수, 시간을 정한 기다림.
fn threads() {
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    println!("cpus >= 1: {}", std::thread::available_parallelism().map_or(0, |n| n.get()) >= 1);
    let total = Arc::new(Mutex::new(0u64));
    let workers: Vec<_> = (0..8u64)
        .map(|number| {
            let total = Arc::clone(&total);
            std::thread::spawn(move || {
                for step in 0..10_000u64 {
                    *total.lock().unwrap() += step % 7;
                }
                number * 2
            })
        })
        .collect();
    let returned: Vec<u64> = workers.into_iter().map(|worker| worker.join().unwrap()).collect();
    println!("total = {}, returned = {returned:?}", total.lock().unwrap());
    let (sender, receiver) = mpsc::channel();
    let producer = std::thread::spawn(move || {
        for value in 0..1000u64 {
            sender.send(value).unwrap();
        }
    });
    println!("received = {}", receiver.iter().sum::<u64>());
    producer.join().unwrap();
    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let other = Arc::clone(&pair);
    let waker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        *other.0.lock().unwrap() = true;
        other.1.notify_all();
    });
    let (ready, timed_out) = {
        let guard = pair.0.lock().unwrap();
        let (guard, result) = pair
            .1
            .wait_timeout_while(guard, std::time::Duration::from_secs(20), |ready| !*ready)
            .unwrap();
        (*guard, result.timed_out())
    };
    waker.join().unwrap();
    println!("woken = {ready}, timed out = {timed_out}");
    let nobody = (Mutex::new(()), Condvar::new());
    let (_guard, result) = nobody
        .1
        .wait_timeout(nobody.0.lock().unwrap(), std::time::Duration::from_millis(20))
        .unwrap();
    println!("nobody woke us: {}", result.timed_out());
    // 첫 스레드가 먼저 끝나도 남은 스레드가 일을 마친다.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        println!("the last thread ends the program");
        std::process::exit(5);
    });
    unsafe { exit_this_thread() }
}

/// `exit` 시스템 콜: 이 스레드만 끝낸다.
unsafe fn exit_this_thread() -> ! {
    unsafe { std::arch::asm!("syscall", in("rax") 60, in("rdi") 0, options(noreturn)) }
}

/// 자식 프로세스: 만들기, 파이프로 주고받기, 종료 상태, 환경과 디렉터리, 끝내기.
fn children() {
    use std::process::{Command, Stdio};
    let own = std::env::current_exe().unwrap();
    println!("own program found: {}", own.is_absolute());
    // 출력 받기와 종료 상태.
    let output = Command::new(&own).args(["child", "첫째", "second arg"]).output().unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
    print!("{}", String::from_utf8_lossy(&output.stderr));
    println!("status = {:?}", output.status.code());
    // 입력 주기.
    let mut child = Command::new(&own)
        .arg("upper")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"sent through a pipe\n").unwrap();
    let mut text = String::new();
    child.stdout.take().unwrap().read_to_string(&mut text).unwrap();
    println!("{} / {:?}", text.trim(), child.wait().unwrap().code());
    // 큰 자료가 파이프를 막지 않는다.
    let mut child = Command::new(&own)
        .arg("count")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || input.write_all(&vec![b'x'; 3_000_000]).unwrap());
    let mut text = String::new();
    child.stdout.take().unwrap().read_to_string(&mut text).unwrap();
    writer.join().unwrap();
    println!("child counted {}", text.trim());
    child.wait().unwrap();
    // 환경 변수와 현재 디렉터리.
    std::fs::create_dir_all("inner").unwrap();
    let output = Command::new(&own)
        .arg("where")
        .env("GUEST_VALUE", "넘긴 값")
        .current_dir("inner")
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
    // 없는 프로그램.
    println!("missing: {:?}", Command::new("./no-such-program").spawn().map(|_| ()).map_err(|e| e.kind()));
    // 끝나지 않는 자식을 끝낸다.
    let mut child = Command::new(&own).arg("sleep").spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    println!("still running: {}", child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    let status = child.wait().unwrap();
    println!("killed: code {:?}, signal {:?}", status.code(), std::os::unix::process::ExitStatusExt::signal(&status));
    // 여러 자식을 한꺼번에.
    let many: Vec<_> = (0..6).map(|n| Command::new(&own).args(["exit", &n.to_string()]).spawn().unwrap()).collect();
    let codes: Vec<_> = many.into_iter().map(|mut child| child.wait().unwrap().code().unwrap()).collect();
    println!("codes = {codes:?}");
    std::process::exit(0);
}

/// `children`이 띄우는 자식이 하는 일.
fn child(arguments: &[String]) -> ! {
    match arguments[1].as_str() {
        "child" => {
            println!("child got {:?}", &arguments[2..]);
            eprintln!("child stderr");
            std::process::exit(9);
        }
        "upper" => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input).unwrap();
            print!("{}", input.to_uppercase());
            std::process::exit(0);
        }
        "count" => {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).unwrap();
            println!("{}", input.len());
            std::process::exit(0);
        }
        "where" => {
            let directory = std::env::current_dir().unwrap();
            println!(
                "child in {:?} with {:?}",
                directory.file_name().unwrap(),
                std::env::var("GUEST_VALUE")
            );
            std::process::exit(0);
        }
        "sleep" => {
            std::thread::sleep(std::time::Duration::from_secs(60));
            std::process::exit(1);
        }
        _ => std::process::exit(arguments[2].parse().unwrap()),
    }
}

// 신호. 표준 라이브러리에 딸린 C 라이브러리(musl)의 함수들을 직접 부른다.
#[repr(C)]
struct Action {
    handler: usize,
    mask: [u64; 16],
    flags: i32,
    restorer: usize,
}

#[repr(C)]
struct TimeValue {
    seconds: i64,
    micros: i64,
}

unsafe extern "C" {
    fn sigaction(signal: i32, new: *const Action, old: *mut Action) -> i32;
    fn raise(signal: i32) -> i32;
    fn kill(process: i32, signal: i32) -> i32;
    fn getpid() -> i32;
    fn alarm(seconds: u32) -> u32;
    fn pause() -> i32;
    fn setitimer(which: i32, new: *const [TimeValue; 2], old: *mut [TimeValue; 2]) -> i32;
    fn sigprocmask(how: i32, new: *const u64, old: *mut u64) -> i32;
    fn sigpending(set: *mut u64) -> i32;
    fn read(file: i32, buffer: *mut std::ffi::c_void, count: usize) -> isize;
    fn pipe(ends: *mut [i32; 2]) -> i32;
    fn fork() -> i32;
    fn waitpid(process: i32, status: *mut i32, options: i32) -> i32;
    fn _exit(status: i32) -> !;
    fn sigsuspend(mask: *const [u64; 16]) -> i32;
    fn ppoll(files: *mut [i32; 2], count: u64, limit: *const [i64; 2], mask: *const [u64; 16]) -> i32;
    fn pselect(
        count: i32,
        read: *mut [u64; 16],
        write: *mut [u64; 16],
        other: *mut [u64; 16],
        limit: *const [i64; 2],
        mask: *const [u64; 16],
    ) -> i32;
    fn epoll_create1(flags: i32) -> i32;
    fn epoll_ctl(poller: i32, what: i32, file: i32, event: *mut [u8; 12]) -> i32;
    fn epoll_pwait(
        poller: i32,
        events: *mut [u32; 3],
        room: i32,
        limit: i32,
        mask: *const [u64; 16],
    ) -> i32;
}

static SEEN: [AtomicUsize; 65] = [const { AtomicUsize::new(0) }; 65];
static INFO_SENDER: AtomicUsize = AtomicUsize::new(0);
static FAULT_AT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn note(signal: i32) {
    SEEN[signal as usize].fetch_add(1, Ordering::SeqCst);
}

/// `siginfo`와 `ucontext`를 받는 처리기. 잘못된 주소를 읽은 명령은 건너뛴다.
extern "C" fn detail(signal: i32, info: *const u32, context: *mut u64) {
    SEEN[signal as usize].fetch_add(1, Ordering::SeqCst);
    unsafe {
        if signal == 11 {
            FAULT_AT.store(*(info.add(4) as *const u64) as usize, Ordering::SeqCst);
            // `mov al, [rdi]`는 두 바이트다. `ucontext`의 rip는 40 + 16×8 바이트 자리에 있다.
            *context.add(5 + 16) += 2;
        } else {
            INFO_SENDER.store(*info.add(4) as usize, Ordering::SeqCst);
        }
    }
}

fn seen(signal: i32) -> usize {
    SEEN[signal as usize].load(Ordering::SeqCst)
}

fn handle(signal: i32, handler: usize, flags: i32) {
    let action = Action {
        handler,
        mask: [0; 16],
        flags,
        restorer: 0,
    };
    assert_eq!(unsafe { sigaction(signal, &action, std::ptr::null_mut()) }, 0);
}

fn signals() {
    const USR1: i32 = 10;
    const USR2: i32 = 12;
    const ALRM: i32 = 14;
    const TERM: i32 = 15;
    const CHLD: i32 = 17;
    const RESTART: i32 = 0x1000_0000;
    const SIGINFO: i32 = 4;
    unsafe {
        // 자기에게 보낸 신호는 돌아오기 전에 처리된다.
        handle(USR1, note as *const () as usize, 0);
        raise(USR1);
        println!("raise ran the handler: {}", seen(USR1) == 1);

        // 정보가 딸려 온다.
        handle(USR2, detail as *const () as usize, SIGINFO);
        kill(getpid(), USR2);
        println!(
            "handler saw the sender: {}",
            seen(USR2) == 1 && INFO_SENDER.load(Ordering::SeqCst) == getpid() as usize
        );

        // 막아 둔 신호는 풀 때까지 기다린다.
        let (block, mut pending) = (1u64 << (USR1 - 1), 0u64);
        sigprocmask(0, &block, std::ptr::null_mut());
        raise(USR1);
        sigpending(&mut pending);
        let held = seen(USR1) == 1 && pending == block;
        sigprocmask(1, &block, std::ptr::null_mut());
        println!("blocked until unblocked: {}", held && seen(USR1) == 2);

        // 알람이 `pause`를 깨운다.
        handle(ALRM, note as *const () as usize, 0);
        let started = Instant::now();
        alarm(1);
        let result = pause();
        let waited = started.elapsed();
        println!(
            "alarm woke pause: {}",
            result == -1 && seen(ALRM) == 1 && waited >= Duration::from_millis(900)
        );

        // 되풀이 타이머가 계산만 하는 반복문에 끼어든다.
        let every = [
            TimeValue { seconds: 0, micros: 20_000 },
            TimeValue { seconds: 0, micros: 20_000 },
        ];
        setitimer(0, &every, std::ptr::null_mut());
        let mut spins = 0u64;
        while seen(ALRM) < 6 {
            spins = std::hint::black_box(spins.wrapping_mul(31).wrapping_add(7));
        }
        let stop = [
            TimeValue { seconds: 0, micros: 0 },
            TimeValue { seconds: 0, micros: 0 },
        ];
        setitimer(0, &stop, std::ptr::null_mut());
        println!("timer interrupted a busy loop: {}", seen(ALRM) >= 6);

        // 멈춰 있는 읽기: 다시 하지 않는 처리기면 EINTR로 끝난다.
        let mut ends = [0i32; 2];
        pipe(&mut ends);
        let mut byte = 0u8;
        alarm(1);
        let got = read(ends[0], (&raw mut byte).cast(), 1);
        let error = std::io::Error::last_os_error().raw_os_error();
        println!("read was interrupted: {}", got == -1 && error == Some(4));

        // 다시 하는 처리기면 읽기가 이어진다: 자식이 조금 뒤에 써 준다.
        handle(ALRM, note as *const () as usize, RESTART);
        handle(CHLD, note as *const () as usize, RESTART);
        let before = seen(ALRM);
        let child = fork();
        if child == 0 {
            std::thread::sleep(Duration::from_millis(600));
            let _ = std::io::Write::write(&mut std::fs::File::from_raw_fd(ends[1]), b"z");
            _exit(7);
        }
        let every = [
            TimeValue { seconds: 0, micros: 0 },
            TimeValue { seconds: 0, micros: 150_000 },
        ];
        setitimer(0, &every, std::ptr::null_mut());
        let got = read(ends[0], (&raw mut byte).cast(), 1);
        println!(
            "read went on after the handler: {}",
            got == 1 && byte == b'z' && seen(ALRM) == before + 1
        );

        // 자식이 끝나면 SIGCHLD가 온다.
        let mut status = 0;
        let reaped = waitpid(child, &mut status, 0);
        let started = Instant::now();
        while seen(CHLD) == 0 && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        println!(
            "child end was announced: {}",
            reaped == child && status == 7 << 8 && seen(CHLD) == 1
        );

        // 자식에게 보낸 신호: 처리기가 있으면 처리기가, 없으면 기본 동작이 맡는다.
        let mut ready = [0i32; 2];
        pipe(&mut ready);
        let child = fork();
        if child == 0 {
            handle(TERM, note as *const () as usize, 0);
            let _ = std::io::Write::write(&mut std::fs::File::from_raw_fd(ready[1]), b"r");
            while seen(TERM) == 0 {
                pause();
            }
            _exit(42);
        }
        read(ready[0], (&raw mut byte).cast(), 1);
        kill(child, TERM);
        waitpid(child, &mut status, 0);
        println!("child handled TERM: {}", status == 42 << 8);
        let child = fork();
        if child == 0 {
            loop {
                pause();
            }
        }
        std::thread::sleep(Duration::from_millis(100));
        kill(child, TERM);
        waitpid(child, &mut status, 0);
        println!("child died of TERM: {}", status == TERM);

        // 잘못된 주소를 읽으면 처리기가 받는다.
        handle(11, detail as *const () as usize, SIGINFO);
        let value: u8;
        std::arch::asm!("mov al, [rdi]", in("rdi") 0x1234usize, out("al") value);
        let _ = value;
        println!(
            "fault reached the handler: {}",
            seen(11) == 1 && FAULT_AT.load(Ordering::SeqCst) == 0x1234
        );

        // 기본 동작: 프로세스가 그 신호로 죽는다.
        handle(TERM, 0, 0);
        println!("now dying of TERM");
        raise(TERM);
        println!("not reached");
    }
}

/// 기다리는 동안만 막아 둔 신호를 푸는 시스템 콜들. 막아 둔 `SIGCHLD`로 자식이 끝난 것을 아는 프로그램(GNU make)이 쓴다.
fn masks() {
    const CHLD: i32 = 17;
    const RESTART: i32 = 0x1000_0000;
    const EINTR: Option<i32> = Some(4);
    let open = [0u64; 16];
    let block = 1u64 << (CHLD - 1);
    let mut ends = [0i32; 2];
    let poller = unsafe {
        pipe(&mut ends);
        sigprocmask(0, &block, std::ptr::null_mut());
        let poller = epoll_create1(0);
        epoll_ctl(poller, 1, ends[0], &mut [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        poller
    };
    let wait = |way: usize, millis: i64| -> (i32, Option<i32>) {
        let limit = [millis / 1000, millis % 1000 * 1_000_000];
        let result = unsafe {
            match way {
                0 => {
                    let mut set = [0u64; 16];
                    set[ends[0] as usize / 64] |= 1 << (ends[0] % 64);
                    let none = std::ptr::null_mut;
                    pselect(ends[0] + 1, &mut set, none(), none(), &limit, &open)
                }
                1 => ppoll(&mut [ends[0], 1], 1, &limit, &open),
                2 => epoll_pwait(poller, &mut [0; 3], 1, millis as i32, &open),
                _ => sigsuspend(&open),
            }
        };
        let error = std::io::Error::last_os_error().raw_os_error();
        (result, if result < 0 { error } else { None })
    };
    let pending = || {
        let mut set = 0u64;
        unsafe { sigpending(&mut set) };
        set & block != 0
    };
    let blocked = || {
        let mut set = 0u64;
        unsafe { sigprocmask(0, std::ptr::null(), &mut set) };
        set & block != 0
    };
    for (way, name) in ["pselect", "ppoll", "epoll_pwait", "sigsuspend"].into_iter().enumerate() {
        handle(CHLD, note as *const () as usize, RESTART);
        // 자식이 기다리기 전에 끝났든 기다리는 동안 끝나든, 기다림은 그 신호로 끝난다.
        for late in [false, true] {
            let before = seen(CHLD);
            let child = unsafe { fork() };
            if child == 0 {
                if late {
                    std::thread::sleep(Duration::from_millis(300));
                }
                unsafe { _exit(0) };
            }
            while !late && !pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let held = seen(CHLD) == before;
            let started = Instant::now();
            let ended = wait(way, 10_000);
            let soon = started.elapsed() < Duration::from_secs(8);
            println!(
                "{name}, signal {}: {}",
                if late { "during the wait" } else { "before the wait" },
                held && soon && ended == (-1, EINTR) && seen(CHLD) == before + 1 && blocked()
            );
            unsafe { waitpid(child, std::ptr::null_mut(), 0) };
        }
        if way == 3 {
            break;
        }
        // 읽을 것이 있으면 그것을 알리고, 신호는 막힌 채로 남는다.
        let before = seen(CHLD);
        let mut byte = 0u8;
        let found = unsafe {
            let mut writer = std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(ends[1]));
            writer.write_all(b"x").unwrap();
            raise(CHLD);
            let found = wait(way, 10_000);
            read(ends[0], (&raw mut byte).cast(), 1);
            found
        };
        println!("{name}, ready: {}", found == (1, None) && seen(CHLD) == before && pending());
        // 기다리지 않아도 `pselect`와 `ppoll`은 신호를 받고, `epoll_pwait`는 받지 않는다.
        let found = wait(way, 0);
        let taken = seen(CHLD) - before;
        let right = if way == 2 {
            found == (0, None) && taken == 0 && pending()
        } else {
            found == (-1, EINTR) && taken == 1 && !pending()
        };
        println!("{name}, no wait: {right}");
        // 처리기가 없으면 버려지는 신호는 기다림을 끝내지 않는다.
        handle(CHLD, 0, 0);
        unsafe { raise(CHLD) };
        let started = Instant::now();
        let found = wait(way, 300);
        let waited = started.elapsed() >= Duration::from_millis(290);
        println!("{name}, ignored signal: {}", found == (0, None) && waited && blocked());
    }
}

/// 소켓: 이 컴퓨터 안에서 주고받는다.
fn sockets() {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    println!("listening on loopback: {}", at.ip().is_loopback() && at.port() != 0);
    let server = std::thread::spawn(move || {
        let (mut stream, from) = listener.accept().unwrap();
        let mut total = 0usize;
        let mut buffer = [0u8; 4096];
        loop {
            let count = stream.read(&mut buffer).unwrap();
            if count == 0 {
                break;
            }
            total += count;
        }
        stream.write_all(format!("got {total}").as_bytes()).unwrap();
        from
    });
    let mut client = TcpStream::connect(at).unwrap();
    client.set_nodelay(true).unwrap();
    println!("nodelay is kept: {}", client.nodelay().unwrap());
    client.write_all(&vec![7u8; 500_000]).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    println!("server answered: {answer}");
    let from = server.join().unwrap();
    println!("server saw the client: {}", from == client.local_addr().unwrap());

    // 듣는 곳이 없는 포트.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let refused = TcpStream::connect(closed).map(|_| ()).unwrap_err();
    println!("refused: {:?}", refused.kind());

    let (first, second) = (
        UdpSocket::bind("127.0.0.1:0").unwrap(),
        UdpSocket::bind("127.0.0.1:0").unwrap(),
    );
    first.send_to(b"datagram", second.local_addr().unwrap()).unwrap();
    let mut buffer = [0u8; 64];
    let (count, sender) = second.recv_from(&mut buffer).unwrap();
    println!(
        "datagram: {} from the sender: {}",
        String::from_utf8_lossy(&buffer[..count]),
        sender == first.local_addr().unwrap()
    );
    second.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let late = second.recv_from(&mut buffer).unwrap_err();
    println!("timed out: {:?}", late.kind());

    // 이어진 한 쌍은 자식에게 넘어간다.
    let (mut ours, mut theirs) = UnixStream::pair().unwrap();
    // SAFETY: 자식은 쓰고 바로 끝난다.
    let child = unsafe { fork() };
    if child == 0 {
        drop(ours);
        let mut word = [0u8; 4];
        theirs.read_exact(&mut word).unwrap();
        theirs.write_all(&word.to_ascii_uppercase()).unwrap();
        std::process::exit(0);
    }
    drop(theirs);
    ours.write_all(b"pair").unwrap();
    let mut word = String::new();
    ours.read_to_string(&mut word).unwrap();
    println!("child answered over the pair: {word}");
    let mut status = 0;
    // SAFETY: 자식 하나를 기다린다.
    unsafe { waitpid(child, &mut status, 0) };

    ours.set_nonblocking(true).unwrap();
    let (mut a, b) = UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    println!("nothing yet: {:?}", a.read(&mut buffer).unwrap_err().kind());
    drop(b);
    std::thread::sleep(Duration::from_millis(50));
    println!("end after close: {:?}", a.read(&mut buffer).ok());

    // epoll과 eventfd.
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn epoll_create1(flags: i32) -> i32;
        fn epoll_ctl(poller: i32, operation: i32, file: i32, event: *mut [u8; 12]) -> i32;
        fn epoll_wait(poller: i32, events: *mut [u8; 12], room: i32, timeout: i32) -> i32;
        fn eventfd(initial: u32, flags: i32) -> i32;
        fn write(file: i32, bytes: *const std::ffi::c_void, count: usize) -> isize;
    }
    let (mut near, far) = UnixStream::pair().unwrap();
    let event = |events: u32, data: u64| {
        let mut bytes = [0u8; 12];
        bytes[..4].copy_from_slice(&events.to_le_bytes());
        bytes[4..].copy_from_slice(&data.to_le_bytes());
        bytes
    };
    // SAFETY: 버퍼들은 호출 동안 살아 있고 적은 크기만큼 있다.
    unsafe {
        let poller = epoll_create1(0);
        let counter = eventfd(0, 0);
        epoll_ctl(poller, 1, far.as_raw_fd(), &mut event(1, 11));
        epoll_ctl(poller, 1, counter, &mut event(1, 22));
        let mut found = [[0u8; 12]; 4];
        println!("epoll is quiet: {}", epoll_wait(poller, found.as_mut_ptr(), 4, 50));
        let waker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            write(counter, 1u64.to_le_bytes().as_ptr().cast(), 8);
        });
        let count = epoll_wait(poller, found.as_mut_ptr(), 4, 5000);
        println!("the counter woke epoll: {}", (count, &found[0]) == (1, &event(1, 22)));
        waker.join().unwrap();
        near.write_all(b"x").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        println!("both are ready: {}", epoll_wait(poller, found.as_mut_ptr(), 4, 1000));
    }
}

/// 누구로 도는가, 파일이 누구 것인가, 거기에 쓸 수 있는가. 마지막에, 사용자를 전하는 환경 변수를 지우고 띄운 자식도 같은 사용자인지 본다.
fn owner(arguments: &[String]) {
    use std::os::unix::fs::MetadataExt;
    unsafe extern "C" {
        fn getuid() -> u32;
        fn geteuid() -> u32;
        fn getgid() -> u32;
        fn access(path: *const u8, mode: i32) -> i32;
        fn setuid(user: u32) -> i32;
    }
    let (user, effective, group) = unsafe { (getuid(), geteuid(), getgid()) };
    println!("uid={user} euid={effective} gid={group}");
    if arguments.get(2).map(String::as_str) == Some("--child") {
        return;
    }
    for path in &arguments[2..] {
        let found = std::fs::metadata(path).map(|found| (found.uid(), found.gid(), found.mode() & 0o7777));
        let probe = format!("{path}/probe");
        let made = match std::fs::write(&probe, "x") {
            Ok(()) => {
                std::fs::remove_file(&probe).unwrap();
                "wrote".to_string()
            }
            Err(error) => format!("{:?}", error.kind()),
        };
        let text = format!("{path}\0");
        let writable = unsafe { access(text.as_ptr(), 2) } == 0;
        println!("{path}: {found:?} {made} writable={writable}");
    }
    println!("setuid(0) = {}", unsafe { setuid(0) });
    let own = std::env::current_exe().unwrap();
    let output = std::process::Command::new(&own).args(["owner", "--child"]).env_remove("ZACOSH_EUID").output().unwrap();
    print!("child: {}", String::from_utf8_lossy(&output.stdout));
}

/// 권한과 주인을 파일에 적고 다시 읽는다: umask, chmod, chown, mkdir.
fn modes() {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    unsafe extern "C" {
        fn umask(mask: u32) -> u32;
        fn chown(path: *const u8, user: u32, group: u32) -> i32;
        fn getuid() -> u32;
    }
    let show = |path: &str| {
        let found = std::fs::metadata(path).unwrap();
        println!("{path}: {} {} {:o}", found.uid(), found.gid(), found.mode() & 0o7777);
    };
    println!("old umask = {:o}", unsafe { umask(0o027) });
    std::fs::write("made", "x").unwrap();
    show("made");
    std::fs::OpenOptions::new().write(true).create(true).mode(0o600).open("private").unwrap();
    show("private");
    std::fs::DirBuilder::new().mode(0o777).create("folder").unwrap();
    show("folder");
    std::fs::set_permissions("made", std::fs::Permissions::from_mode(0o4755)).unwrap();
    show("made");
    // 그룹은 자기가 든 그룹으로만, 주인은 root만 바꾼다.
    println!("chgrp wheel = {}", unsafe { chown("made\0".as_ptr(), u32::MAX, 10) });
    show("made");
    println!("chown root = {}", unsafe { chown("made\0".as_ptr(), 0, u32::MAX) });
    show("made");
    std::fs::set_permissions("private", std::fs::Permissions::from_mode(0)).unwrap();
    let read = std::fs::read("private").map(|bytes| bytes.len()).map_err(|error| error.kind());
    println!("uid {} reads a file without permissions: {read:?}", unsafe { getuid() });
}

/// 컴퓨터와 프로세스의 상태를 `/proc`에서 읽는다. 값은 컴퓨터마다 다르므로 맞는 꼴인지만 적는다.
fn machine() {
    unsafe extern "C" {
        fn statfs(path: *const u8, buffer: *mut u64) -> i32;
        fn tcgetattr(file: i32, buffer: *mut u8) -> i32;
    }
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_else(|error| format!("{path}: {error}"));
    let field = |text: &str, name: &str| -> u64 {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    };
    let own = std::process::id();
    let memory = read("/proc/meminfo");
    let (total, available) = (field(&memory, "MemTotal:"), field(&memory, "MemAvailable:"));
    println!("memory: {}", total > 0 && available > 0 && available <= total);
    let stat = read("/proc/stat");
    let cores = stat.lines().filter(|line| line.starts_with("cpu") && !line.starts_with("cpu ")).count();
    let counted = std::thread::available_parallelism().map_or(0, |count| count.get());
    println!("processors: {} {}", stat.starts_with("cpu  "), cores == counted && cores > 0);
    println!("cpuinfo: {}", read("/proc/cpuinfo").matches("processor\t: ").count() == cores);
    let up: f64 = read("/proc/uptime").split(' ').next().unwrap().parse().unwrap_or(0.0);
    println!("uptime: {} loadavg: {}", up > 0.0, read("/proc/loadavg").split(' ').count() == 5);
    let stat = read("/proc/self/stat");
    let fields: Vec<&str> = stat.trim_end().split(' ').collect();
    println!("stat: {} {} {} fields", fields[0] == own.to_string(), fields[1], fields.len());
    let status = read("/proc/self/status");
    println!("status: Pid {} Uid {} Threads {}", field(&status, "Pid:") == u64::from(own), field(&status, "Uid:"), field(&status, "Threads:") >= 1);
    println!("self -> own: {}", std::fs::read_link("/proc/self").unwrap().to_str() == Some(own.to_string().as_str()));
    println!("exe: {:?}", std::fs::read_link("/proc/self/exe").unwrap().file_name().unwrap());
    println!("cwd: {}", std::fs::read_link(format!("/proc/{own}/cwd")).unwrap() == std::env::current_dir().unwrap());
    let names: Vec<String> = std::fs::read_dir("/proc").unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    let has = |name: &str| names.iter().any(|found| found == name);
    println!("listing: {} {} {}", has("meminfo"), has("self"), has(&own.to_string()));
    let others = names.iter().filter(|name| name.parse::<u32>().is_ok()).count();
    println!("other processes: {}", others > 5);
    let system = std::fs::read_to_string("/proc/4/status").unwrap_or_default();
    println!("the kernel belongs to root: {}", system.contains("Uid:\t0\t0"));
    println!("mounts: {}", read("/proc/mounts").lines().any(|line| line.split(' ').nth(1) == Some("/")));
    println!("write: {:?}", std::fs::write("/proc/meminfo", "x").map_err(|error| error.kind()));
    println!("missing: {:?}", std::fs::read("/proc/none").map_err(|error| error.kind()));
    println!("mkdir: {:?}", std::fs::create_dir("/proc/made").map_err(|error| error.kind()));
    println!("rename: {:?}", std::fs::rename("/proc/self/stat", "/proc/x").map_err(|error| error.kind()));
    println!("own binary: {}", std::fs::metadata("/proc/self/exe").unwrap().len() == std::fs::metadata(std::env::current_exe().unwrap()).unwrap().len());
    println!("kind: {} {}", std::fs::metadata("/proc").unwrap().is_dir(), std::fs::metadata("/proc/self/stat").unwrap().is_file());
    let mut space = [0u64; 15];
    let found = unsafe { statfs("/\0".as_ptr(), space.as_mut_ptr()) };
    println!("space: {found} {} {}", space[2] > 0, space[3] <= space[2]);
    let mut settings = [0u8; 64];
    println!("not a terminal: {}", unsafe { tcgetattr(0, settings.as_mut_ptr()) });
    network();
    let load = read("/proc/loadavg");
    let loads: Vec<f64> = load.split(' ').take(3).filter_map(|word| word.parse().ok()).collect();
    println!("load: {} {}", loads.len(), loads.iter().all(|load| (0.0..=counted as f64).contains(load)));
    let line = read("/proc/self/cmdline");
    println!("cmdline: {:?}", line.split('\0').skip(1).collect::<Vec<_>>());
    println!("sys: {} {}", read("/sys/devices/system/cpu/online").trim() == format!("0-{}", counted - 1) || counted == 1, read("/proc/sys/kernel/ostype").trim());
}

/// 네트워크 장치를 세 길로 본다: `getifaddrs`(netlink), `/sys/class/net`, `/proc/net/dev`.
fn network() {
    #[repr(C)]
    struct Found {
        next: *mut Found,
        name: *const std::ffi::c_char,
        flags: u32,
        address: *const u16,
        mask: *const u16,
        other: *const u16,
        data: *const u8,
    }
    unsafe extern "C" {
        fn getifaddrs(list: *mut *mut Found) -> i32;
        fn freeifaddrs(list: *mut Found);
        fn if_nametoindex(name: *const u8) -> u32;
    }
    let mut list = std::ptr::null_mut();
    let result = unsafe { getifaddrs(&mut list) };
    let (mut names, mut loopback, mut families) = (Vec::new(), false, std::collections::BTreeSet::new());
    let mut next = list;
    while let Some(found) = unsafe { next.as_ref() } {
        let name = unsafe { std::ffi::CStr::from_ptr(found.name) }.to_string_lossy().into_owned();
        if let Some(family) = unsafe { found.address.as_ref() } {
            families.insert(*family);
            // 127.0.0.1은 `lo`에 붙어 있다.
            let bytes = unsafe { std::slice::from_raw_parts(found.address.cast::<u8>(), 8) };
            if *family == 2 && bytes[4..8] == [127, 0, 0, 1] {
                loopback = name == "lo" && found.flags & 0x9 == 0x9;
            }
        }
        if !names.contains(&name) {
            names.push(name);
        }
        next = found.next;
    }
    unsafe { freeifaddrs(list) };
    println!("getifaddrs: {result} lo first: {} loopback address: {loopback} packet and inet: {}", names.first().is_some_and(|name| name == "lo"), families.contains(&17) && families.contains(&2));
    let mut listed: Vec<String> = std::fs::read_dir("/sys/class/net").unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    listed.sort();
    names.sort();
    println!("sysfs lists the same: {}", listed == names);
    let number = |path: &str| std::fs::read_to_string(path).ok().and_then(|text| text.trim().parse::<u64>().ok());
    println!("lo: mtu {:?} rx {} index {}", number("/sys/class/net/lo/mtu"), number("/sys/class/net/lo/statistics/rx_bytes").is_some(), unsafe { if_nametoindex("lo\0".as_ptr()) } == number("/sys/class/net/lo/ifindex").unwrap_or(0) as u32);
    let table = std::fs::read_to_string("/proc/net/dev").unwrap();
    println!("net/dev: {}", table.lines().skip(2).all(|line| line.split_whitespace().count() == 17) && table.lines().count() == names.len() + 2);
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    match arguments.get(1).map(String::as_str) {
        Some("threads") => return threads(),
        Some("children") => return children(),
        Some("signals") => return signals(),
        Some("masks") => return masks(),
        Some("sockets") => return sockets(),
        Some("owner") => return owner(&arguments),
        Some("modes") => return modes(),
        Some("machine") => return machine(),
        Some("child" | "upper" | "count" | "where" | "sleep" | "exit") => child(&arguments),
        _ => {}
    }
    println!("hello from rust on linux, args = {:?}", &arguments[1..]);
    println!("cwd = {:?}", std::env::current_dir().map(|p| p.display().to_string()));
    println!("HOME set = {}", std::env::var("HOME").is_ok() || std::env::var("USERPROFILE").is_ok());
    let mut counts: HashMap<String, usize> = HashMap::new();
    for word in "the quick brown fox jumps over the lazy dog the end".split(' ') {
        *counts.entry(word.to_string()).or_default() += 1;
    }
    let mut pairs: Vec<_> = counts.into_iter().collect();
    pairs.sort();
    println!("{pairs:?}");
    // 큰 메모리.
    let big: Vec<u64> = (0..2_000_000).collect();
    println!("sum = {}", big.iter().sum::<u64>());
    // 파일 쓰고 읽기.
    let name = "guest-test.txt";
    std::fs::write(name, "line one\nline two\n").unwrap();
    let mut text = String::new();
    std::fs::File::open(name).unwrap().read_to_string(&mut text).unwrap();
    print!("{text}");
    let meta = std::fs::metadata(name).unwrap();
    println!("size = {}, is_file = {}", meta.len(), meta.is_file());
    let mut names: Vec<String> = std::fs::read_dir(".").unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    println!("dir has guest-test.txt: {}", names.contains(&name.to_string()));
    std::fs::remove_file(name).unwrap();
    println!("removed: {}", std::fs::metadata(name).is_err());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    println!("year >= 2026: {}", now > 1_767_225_600);
    let started = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(20));
    println!("slept >= 20ms: {}", started.elapsed().as_millis() >= 20);
    println!("float: {:.3}", (2.0f64).sqrt() * 1e3);
    eprintln!("to stderr");
    std::io::stdout().flush().unwrap();
    if arguments.len() > 1 && arguments[1] == "stdin" {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        println!("stdin had {} bytes: {:?}", input.len(), input.trim());
    }
    std::process::exit(3);
}
