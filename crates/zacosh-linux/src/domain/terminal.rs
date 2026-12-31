//! 가상 터미널의 줄 규율: 주인 쪽(master)이 친 글자를 프로그램 쪽(slave)이 읽을 줄로 만들고, 메아리를 돌려주고, Ctrl+C를
//! 신호로 바꾸고, 프로그램이 쓴 것을 화면에 나갈 꼴로 바꾼다. Linux의 `n_tty`가 하는 일이다.
//!
//! 여기에는 규칙만 있다. 상태([`State`])와 두 버퍼([`Store`])는 여러 프로세스가 함께 보는 메모리에 있고, 부르는 쪽이
//! 한 번에 하나만 들어오게 지킨다. 그 값은 믿지 않는다: 쓸 때마다 범위를 다시 맞춘다.

/// 입력 버퍼의 칸 수와 출력 버퍼의 바이트 수.
pub const CAPACITY: usize = 65_536;
/// 끝나지 않은 줄 하나의 가장 긴 길이. 넘치면 마지막 글자를 바꿔 쓴다.
const LONGEST_LINE: usize = 4095;
/// 글자 하나를 처리하는 데 드는 가장 많은 칸.
const SPARE: usize = 8;

/// 입력 칸의 표시: 여기서 줄이 끝난다. 줄의 끝을 알릴 뿐 글자는 아니다(Ctrl+D).
const END: u16 = 0x100;
const NOTHING: u16 = 0x200;

/// `c_iflag`.
const PARMRK: u32 = 0x8;
const ISTRIP: u32 = 0x20;
const INLCR: u32 = 0x40;
const IGNCR: u32 = 0x80;
const ICRNL: u32 = 0x100;
const IUCLC: u32 = 0x200;
const IXON: u32 = 0x400;
const IXANY: u32 = 0x800;
const IUTF8: u32 = 0x4000;
/// `c_oflag`.
const OPOST: u32 = 0x1;
const OLCUC: u32 = 0x2;
const ONLCR: u32 = 0x4;
const OCRNL: u32 = 0x8;
const ONOCR: u32 = 0x10;
const ONLRET: u32 = 0x20;
const TABS: u32 = 0x1800;
/// `c_lflag`.
const ISIG: u32 = 0x1;
const ICANON: u32 = 0x2;
const ECHO: u32 = 0x8;
const ECHOE: u32 = 0x10;
const ECHOK: u32 = 0x20;
const ECHONL: u32 = 0x40;
const NOFLSH: u32 = 0x80;
const TOSTOP: u32 = 0x100;
const ECHOCTL: u32 = 0x200;
const ECHOPRT: u32 = 0x400;
const ECHOKE: u32 = 0x800;
const IEXTEN: u32 = 0x8000;

/// 특수 글자의 자리 (`c_cc`).
const INTR: usize = 0;
const QUIT: usize = 1;
const ERASE: usize = 2;
const KILL: usize = 3;
const EOF: usize = 4;
const TIME: usize = 5;
const MIN: usize = 6;
const START: usize = 8;
const STOP: usize = 9;
const SUSP: usize = 10;
const EOL: usize = 11;
const REPRINT: usize = 12;
const WERASE: usize = 14;
const LNEXT: usize = 15;
const EOL2: usize = 16;

/// 꾸러미 방식(`TIOCPKT`)이 알리는 일.
pub const PACKET_FLUSH_INPUT: u32 = 1;
pub const PACKET_FLUSH_OUTPUT: u32 = 2;
pub const PACKET_STOP: u32 = 4;
pub const PACKET_START: u32 = 8;
pub const PACKET_NO_STOP: u32 = 16;
pub const PACKET_DO_STOP: u32 = 32;

/// 터미널 설정: 커널의 `termios2` 44바이트. 앞의 36바이트가 `termios`다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings(pub [u8; 44]);

impl Default for Settings {
    /// 새 가상 터미널의 설정.
    fn default() -> Self {
        let mut bytes = [0; 44];
        for (at, value) in [
            (0, 0x500u32),
            (4, 0x5),
            (8, 0xbf),
            (12, 0x8a3b),
            // 빠르기. 쓰이지는 않지만 `stty`가 보여 준다.
            (36, 38_400),
            (40, 38_400),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (index, value) in [
            (INTR, 0x03),
            (QUIT, 0x1c),
            (ERASE, 0x7f),
            (KILL, 0x15),
            (EOF, 0x04),
            (MIN, 1),
            (START, 0x11),
            (STOP, 0x13),
            (SUSP, 0x1a),
            (REPRINT, 0x12),
            (13, 0x0f),
            (WERASE, 0x17),
            (LNEXT, 0x16),
        ] {
            bytes[17 + index] = value;
        }
        Self(bytes)
    }
}

impl Settings {
    fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.0[at], self.0[at + 1], self.0[at + 2], self.0[at + 3]])
    }

    fn input(&self, bit: u32) -> bool {
        self.word(0) & bit != 0
    }

    fn output(&self, bit: u32) -> bool {
        self.word(4) & bit != 0
    }

    fn local(&self, bit: u32) -> bool {
        self.word(12) & bit != 0
    }

    fn key(&self, index: usize) -> u8 {
        self.0[17 + index]
    }

    /// `byte`가 그 자리의 특수 글자인가. 0은 "쓰지 않음"이다.
    fn is(&self, byte: u8, index: usize) -> bool {
        byte != 0 && self.key(index) == byte
    }

    /// 글자를 하나도 바꾸지 않고, 메아리도 신호도 없이 주고받는 설정 (`cfmakeraw`).
    pub fn raw(&self) -> Self {
        /// `BRKINT`, `PARMRK`, `ISTRIP`, `INLCR`, `IGNCR`, `ICRNL`, `IXON`.
        const INPUT: u32 = 0x5ea;
        /// `ISIG`, `ICANON`, `ECHO`, `ECHONL`, `IEXTEN`.
        const LOCAL: u32 = 0x804b;
        let mut raw = *self;
        for (at, off) in [(0, INPUT), (4, OPOST), (12, LOCAL)] {
            raw.0[at..at + 4].copy_from_slice(&(self.word(at) & !off).to_le_bytes());
        }
        raw.0[17 + MIN] = 1;
        raw.0[17 + TIME] = 0;
        raw
    }

    /// `byte`를 치면 앞쪽 작업이 멈추는가.
    pub fn suspends(&self, byte: u8) -> bool {
        self.local(ISIG) && self.is(byte, SUSP)
    }

    /// 줄 단위로 읽는가.
    pub fn is_canonical(&self) -> bool {
        self.local(ICANON)
    }

    /// 뒤에서 도는 작업이 쓰면 멈추는가 (`TOSTOP`).
    pub fn stops_writers(&self) -> bool {
        self.local(TOSTOP)
    }

    /// 줄 단위가 아닐 때 적어도 이만큼은 기다린다 (`VMIN`)와, 10분의 1초로 센 기다릴 시간 (`VTIME`).
    pub fn patience(&self) -> (usize, u32) {
        (usize::from(self.key(MIN)), u32::from(self.key(TIME)))
    }
}

/// 가상 터미널 하나의 상태.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct State {
    pub settings: Settings,
    /// 줄 수, 칸 수, 가로와 세로의 점 수 (`struct winsize`).
    pub size: [u16; 4],
    /// 아직 프로그램 쪽을 열 수 없다 (`TIOCSPTLCK`).
    pub locked: bool,
    pub packet: bool,
    /// Ctrl+S로 출력을 멈췄다.
    pub stopped: bool,
    pub exclusive: bool,
    /// 주인이 떠났다.
    pub hung_up: bool,
    /// 다음 글자는 특수 글자가 아니다 (Ctrl+V).
    literal: bool,
    /// 지운 글자를 `\글자/`로 보여 주는 중이다 (`ECHOPRT`).
    erasing: bool,
    /// 화면의 칸과, 지금 고치는 줄이 시작된 칸.
    column: u32,
    start: u32,
    /// 앞쪽 프로세스 그룹과 이 터미널을 쥔 세션. 없으면 0이다.
    pub group: u32,
    pub session: u32,
    /// 장치 파일의 주인, 그룹, 권한.
    pub user: u32,
    pub owner_group: u32,
    pub mode: u32,
    /// 프로그램 쪽을 연 횟수.
    pub opens: u32,
    /// 입력 버퍼: 읽을 자리, 든 칸, 그 가운데 아직 끝나지 않은 줄의 칸.
    head: u32,
    length: u32,
    unfinished: u32,
    /// 출력 버퍼: 읽을 자리와 든 바이트.
    out_head: u32,
    out_length: u32,
    /// 꾸러미 방식으로 알릴 일.
    pub events: u32,
    /// 지금까지 들어온 횟수와 나간 횟수. 가장자리 방식의 `epoll`이 본다.
    pub fed: u32,
    pub sent: u32,
    /// 만들어진 때.
    pub born: u32,
}

impl State {
    /// 바이트로 적었을 때의 크기.
    pub const SIZE: usize = 44 + 8 + 4 * 20;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..44].copy_from_slice(&self.settings.0);
        for (index, value) in self.size.iter().enumerate() {
            bytes[44 + index * 2..46 + index * 2].copy_from_slice(&value.to_le_bytes());
        }
        let flags = [
            self.locked,
            self.packet,
            self.stopped,
            self.exclusive,
            self.hung_up,
            self.literal,
            self.erasing,
        ]
        .iter()
        .enumerate()
        .fold(0, |flags, (index, on)| flags | u32::from(*on) << index);
        let words = [
            // 만들어진 것임을 나타내는 표시. 갓 만든 섹션은 0이다.
            1,
            flags,
            self.column,
            self.start,
            self.group,
            self.session,
            self.user,
            self.owner_group,
            self.mode,
            self.opens,
            self.head,
            self.length,
            self.unfinished,
            self.out_head,
            self.out_length,
            self.events,
            self.fed,
            self.sent,
            self.born,
            0,
        ];
        for (index, word) in words.iter().enumerate() {
            bytes[52 + index * 4..56 + index * 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    /// 아직 만들어지지 않은 것이면 `None`이다. 말이 되지 않는 자리는 비운 것으로 본다.
    pub fn decode(bytes: &[u8; Self::SIZE]) -> Option<Self> {
        let word = |index: usize| {
            let at = 52 + index * 4;
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        if word(0) != 1 {
            return None;
        }
        let mut settings = [0; 44];
        settings.copy_from_slice(&bytes[..44]);
        let flag = |index: u32| word(1) >> index & 1 != 0;
        let fits = |head: u32, length: u32| {
            if (head as usize) < CAPACITY && length as usize <= CAPACITY {
                (head, length)
            } else {
                (0, 0)
            }
        };
        let (head, length) = fits(word(10), word(11));
        let (out_head, out_length) = fits(word(13), word(14));
        Some(Self {
            settings: Settings(settings),
            size: std::array::from_fn(|index| {
                u16::from_le_bytes([bytes[44 + index * 2], bytes[45 + index * 2]])
            }),
            locked: flag(0),
            packet: flag(1),
            stopped: flag(2),
            exclusive: flag(3),
            hung_up: flag(4),
            literal: flag(5),
            erasing: flag(6),
            column: word(2),
            start: word(3),
            group: word(4),
            session: word(5),
            user: word(6),
            owner_group: word(7),
            mode: word(8),
            opens: word(9),
            head,
            length,
            unfinished: word(12).min(length),
            out_head,
            out_length,
            events: word(15),
            fed: word(16),
            sent: word(17),
            born: word(18),
        })
    }
}

/// 두 버퍼. 자리는 언제나 [`CAPACITY`]보다 작다.
pub trait Store {
    fn cell(&self, at: usize) -> u16;
    fn set_cell(&mut self, at: usize, value: u16);
    /// 출력 버퍼의 `at`부터. 끝을 넘어가지 않게 부른다.
    fn take_out(&self, at: usize, buffer: &mut [u8]);
    fn put_out(&mut self, at: usize, bytes: &[u8]);
}

/// 글자가 낳은 신호: SIGINT(2), SIGQUIT(3), SIGTSTP(20).
pub type Signals = Vec<u32>;

fn is_control(byte: u8) -> bool {
    byte < 0x20 || byte == 0x7f
}

/// 터미널을 쥐고 하는 일.
pub struct Line<'a> {
    pub state: &'a mut State,
    pub store: &'a mut dyn Store,
}

impl Line<'_> {
    // ---- 나가는 쪽 ----

    fn out_room(&self) -> usize {
        CAPACITY - self.state.out_length as usize
    }

    /// 출력 버퍼에 그대로 넣는다. 자리가 없으면 버린다.
    fn emit(&mut self, bytes: &[u8]) {
        if self.out_room() < bytes.len() {
            return;
        }
        let tail = (self.state.out_head as usize + self.state.out_length as usize) % CAPACITY;
        let first = bytes.len().min(CAPACITY - tail);
        self.store.put_out(tail, &bytes[..first]);
        self.store.put_out(0, &bytes[first..]);
        self.state.out_length += bytes.len() as u32;
        self.state.sent = self.state.sent.wrapping_add(1);
    }

    fn is_continuation(&self, byte: u8) -> bool {
        self.state.settings.input(IUTF8) && byte & 0xc0 == 0x80
    }

    /// 글자 하나를 화면에 나갈 꼴로 바꿔 내보낸다.
    fn output(&mut self, mut byte: u8) {
        let settings = self.state.settings;
        if !settings.output(OPOST) {
            return self.emit(&[byte]);
        }
        match byte {
            b'\n' => {
                if settings.output(ONLRET) {
                    self.state.column = 0;
                }
                if settings.output(ONLCR) {
                    (self.state.column, self.state.start) = (0, 0);
                    return self.emit(b"\r\n");
                }
                self.state.start = self.state.column;
            }
            b'\r' => {
                if settings.output(ONOCR) && self.state.column == 0 {
                    return;
                }
                if settings.output(OCRNL) {
                    byte = b'\n';
                    if settings.output(ONLRET) {
                        (self.state.column, self.state.start) = (0, 0);
                    }
                } else {
                    (self.state.column, self.state.start) = (0, 0);
                }
            }
            b'\t' => {
                let spaces = 8 - self.state.column % 8;
                self.state.column = self.state.column.wrapping_add(spaces);
                if settings.word(4) & TABS == TABS {
                    return self.emit(&b"        "[..spaces as usize]);
                }
            }
            0x08 => self.state.column = self.state.column.saturating_sub(1),
            _ if !is_control(byte) => {
                if settings.output(OLCUC) {
                    byte = byte.to_ascii_uppercase();
                }
                if !self.is_continuation(byte) {
                    self.state.column = self.state.column.wrapping_add(1);
                }
            }
            _ => {}
        }
        self.emit(&[byte]);
    }

    /// 프로그램이 쓴다. 받은 만큼을 답한다. 0이면 기다려야 한다.
    pub fn write(&mut self, bytes: &[u8]) -> usize {
        if self.state.stopped {
            return 0;
        }
        if !self.state.settings.output(OPOST) {
            let count = bytes.len().min(self.out_room());
            self.emit(&bytes[..count]);
            return count;
        }
        let mut done = 0;
        for byte in bytes {
            if self.out_room() < SPARE {
                break;
            }
            self.output(*byte);
            done += 1;
        }
        done
    }

    /// 주인이 읽는다. 아무것도 없으면 `None`이다.
    pub fn take_output(&mut self, buffer: &mut [u8]) -> Option<usize> {
        if self.state.packet && !buffer.is_empty() {
            if self.state.events != 0 {
                buffer[0] = self.state.events as u8;
                self.state.events = 0;
                return Some(1);
            }
            let count = self.take_plain(&mut buffer[1..])?;
            buffer[0] = 0;
            return Some(count + 1);
        }
        self.take_plain(buffer)
    }

    fn take_plain(&mut self, buffer: &mut [u8]) -> Option<usize> {
        // 멈춘 동안에도 이미 나온 것은 읽을 수 있다.
        let length = self.state.out_length as usize;
        if length == 0 {
            return None;
        }
        let head = self.state.out_head as usize;
        let count = length.min(buffer.len());
        let first = count.min(CAPACITY - head);
        self.store.take_out(head, &mut buffer[..first]);
        self.store.take_out(0, &mut buffer[first..count]);
        self.state.out_head = ((head + count) % CAPACITY) as u32;
        self.state.out_length = (length - count) as u32;
        Some(count)
    }

    /// 주인이 읽을 것이 있는가.
    pub fn has_output(&self) -> bool {
        self.state.out_length > 0 || self.state.packet && self.state.events != 0
    }

    pub fn output_pending(&self) -> usize {
        self.state.out_length as usize
    }

    /// 주인이 칠 자리가 있는가.
    pub fn can_receive(&self) -> bool {
        CAPACITY - (self.state.length as usize) >= SPARE
    }

    /// 프로그램이 쓸 자리가 있는가.
    pub fn has_room(&self) -> bool {
        !self.state.stopped && self.out_room() > 256
    }

    // ---- 메아리 ----

    fn echo(&mut self, byte: u8) {
        if self.state.settings.local(ECHOCTL) && is_control(byte) && byte != b'\t' {
            self.output(b'^');
            self.output(byte ^ 0x40);
        } else {
            self.output(byte);
        }
    }

    fn finish_erasing(&mut self) {
        if self.state.erasing {
            self.output(b'/');
            self.state.erasing = false;
        }
    }

    // ---- 들어오는 쪽 ----

    fn place(&self, index: u32) -> usize {
        (self.state.head as usize + index as usize) % CAPACITY
    }

    fn push(&mut self, cell: u16) {
        // 끝나지 않은 줄이 너무 길면 마지막 글자를 바꿔 쓴다.
        let full = self.state.settings.is_canonical()
            && self.state.unfinished as usize >= LONGEST_LINE
            && cell & END == 0;
        if self.state.length as usize >= CAPACITY {
            return;
        }
        if !full {
            self.state.length += 1;
            self.state.unfinished += 1;
        }
        let at = self.place(self.state.length - 1);
        self.store.set_cell(at, cell);
        if cell & END != 0 {
            self.state.unfinished = 0;
        }
        self.state.fed = self.state.fed.wrapping_add(1);
    }

    /// 읽지 않은 입력을 버린다.
    pub fn flush_input(&mut self) {
        (self.state.head, self.state.length, self.state.unfinished) = (0, 0, 0);
        (self.state.literal, self.state.erasing) = (false, false);
        self.state.events |= PACKET_FLUSH_INPUT;
    }

    /// 아직 가는 중인 출력을 버린다. Linux에서는 주인 쪽의 읽기 버퍼(4096바이트)에 이미 닿은 것은 남는다.
    pub fn flush_output(&mut self) {
        const ARRIVED: u32 = 4096;
        self.state.out_length = self.state.out_length.min(ARRIVED);
        self.state.events |= PACKET_FLUSH_OUTPUT;
    }

    /// 주인이 제가 받은 출력을 버린다.
    pub fn discard_output(&mut self) {
        (self.state.out_head, self.state.out_length) = (0, 0);
    }

    /// 출력을 멈추거나(`false`) 다시 흐르게 한다.
    pub fn set_flowing(&mut self, flowing: bool) {
        if self.state.stopped == flowing {
            self.state.stopped = !flowing;
            self.state.events &= !(PACKET_STOP | PACKET_START);
            self.state.events |= if flowing { PACKET_START } else { PACKET_STOP };
        }
    }

    /// 주인이 친 글자들을 받는다. 받은 수와, 앞쪽 작업에 보낼 신호를 답한다. 0이면 프로그램이 읽을 때까지 기다려야 한다.
    pub fn receive(&mut self, bytes: &[u8]) -> (usize, Signals) {
        let mut signals = Vec::new();
        let mut done = 0;
        for byte in bytes {
            if CAPACITY - (self.state.length as usize) < SPARE {
                break;
            }
            if let Some(signal) = self.receive_one(*byte) {
                signals.push(signal);
            }
            done += 1;
        }
        (done, signals)
    }

    fn receive_one(&mut self, mut byte: u8) -> Option<u32> {
        let settings = self.state.settings;
        if settings.input(ISTRIP) {
            byte &= 0x7f;
        }
        if settings.input(IUCLC) && settings.local(IEXTEN) {
            byte = byte.to_ascii_lowercase();
        }
        if self.state.literal {
            self.state.literal = false;
            self.ordinary(byte);
            return None;
        }
        if settings.input(IXON) {
            if settings.is(byte, START) {
                self.set_flowing(true);
                return None;
            }
            if settings.is(byte, STOP) {
                self.set_flowing(false);
                return None;
            }
        }
        if settings.local(ISIG) {
            for (key, signal) in [(INTR, 2), (QUIT, 3), (SUSP, 20)] {
                if settings.is(byte, key) {
                    if !settings.local(NOFLSH) {
                        self.flush_input();
                        self.flush_output();
                    }
                    if settings.input(IXON) {
                        self.set_flowing(true);
                    }
                    if settings.local(ECHO) {
                        self.echo(byte);
                    }
                    return Some(signal);
                }
            }
        }
        if self.state.stopped && settings.input(IXON) && settings.input(IXANY) {
            self.set_flowing(true);
        }
        if byte == b'\r' {
            if settings.input(IGNCR) {
                return None;
            }
            if settings.input(ICRNL) {
                byte = b'\n';
            }
        } else if byte == b'\n' && settings.input(INLCR) {
            byte = b'\r';
        }
        if settings.is_canonical() && self.edit(byte) {
            return None;
        }
        self.ordinary(byte);
        None
    }

    /// 줄 단위로 읽을 때의 특수 글자. 여기서 다 했으면 `true`다.
    fn edit(&mut self, byte: u8) -> bool {
        let settings = self.state.settings;
        let (echo, extended) = (settings.local(ECHO), settings.local(IEXTEN));
        if settings.is(byte, ERASE)
            || settings.is(byte, KILL)
            || extended && settings.is(byte, WERASE)
        {
            self.erase(byte);
        } else if extended && settings.is(byte, LNEXT) {
            self.state.literal = true;
            if echo {
                self.finish_erasing();
                if settings.local(ECHOCTL) {
                    self.output(b'^');
                    self.output(0x08);
                }
            }
        } else if extended && echo && settings.is(byte, REPRINT) {
            self.finish_erasing();
            self.echo(byte);
            self.output(b'\n');
            for index in self.state.length - self.state.unfinished..self.state.length {
                let cell = self.store.cell(self.place(index));
                self.echo(cell as u8);
            }
        } else if byte == b'\n' {
            if echo || settings.local(ECHONL) {
                self.output(b'\n');
            }
            self.push(u16::from(byte) | END);
        } else if settings.is(byte, EOF) {
            self.push(NOTHING | END);
        } else if settings.is(byte, EOL) || extended && settings.is(byte, EOL2) {
            if echo {
                if self.state.unfinished == 0 {
                    self.state.start = self.state.column;
                }
                self.echo(byte);
            }
            self.push(u16::from(byte) | END);
        } else {
            return false;
        }
        true
    }

    /// 보통 글자.
    fn ordinary(&mut self, byte: u8) {
        let settings = self.state.settings;
        if settings.local(ECHO) {
            self.finish_erasing();
            if byte == b'\n' {
                self.output(b'\n');
            } else {
                if self.state.unfinished == 0 {
                    self.state.start = self.state.column;
                }
                self.echo(byte);
            }
        }
        if byte == 0xff && settings.input(PARMRK) {
            self.push(u16::from(byte));
        }
        self.push(u16::from(byte));
    }

    fn drop_last(&mut self) {
        self.state.length -= 1;
        self.state.unfinished -= 1;
    }

    /// 끝나지 않은 줄의 뒤에서 `back`번째 (0이 마지막) 글자.
    fn near_end(&self, back: u32) -> u8 {
        self.store.cell(self.place(self.state.length - 1 - back)) as u8
    }

    /// 한 글자(`ERASE`), 한 낱말(`WERASE`), 줄 전체(`KILL`)를 지운다.
    fn erase(&mut self, byte: u8) {
        let settings = self.state.settings;
        if self.state.unfinished == 0 {
            return;
        }
        let echo = settings.local(ECHO);
        let kind = if settings.is(byte, ERASE) {
            ERASE
        } else if settings.is(byte, WERASE) {
            WERASE
        } else {
            KILL
        };
        if kind == KILL {
            let quiet = !echo;
            if quiet || !settings.local(ECHOK) || !settings.local(ECHOKE) || !settings.local(ECHOE)
            {
                self.state.length -= self.state.unfinished;
                self.state.unfinished = 0;
                if !quiet {
                    self.finish_erasing();
                    self.echo(byte);
                    if settings.local(ECHOK) {
                        self.output(b'\n');
                    }
                }
                return;
            }
        }
        let mut seen = false;
        while self.state.unfinished > 0 {
            // UTF-8의 이어지는 바이트들은 글자 하나다.
            let mut count = 1;
            while count < self.state.unfinished && self.is_continuation(self.near_end(count - 1)) {
                count += 1;
            }
            let found = self.near_end(count - 1);
            if self.is_continuation(found) {
                break;
            }
            if kind == WERASE {
                if found.is_ascii_alphanumeric() || found == b'_' || found >= 0x80 {
                    seen = true;
                } else if seen {
                    break;
                }
            }
            let rest: Vec<u8> = (0..count - 1)
                .rev()
                .map(|back| self.near_end(back))
                .collect();
            for _ in 0..count {
                self.drop_last();
            }
            if echo {
                self.show_erased(found, &rest, kind == ERASE);
            }
            if kind == ERASE {
                break;
            }
        }
        if self.state.unfinished == 0 && echo {
            self.finish_erasing();
        }
    }

    /// 지운 글자 `found`(와 이어지는 바이트들)를 화면에서도 지운다.
    fn show_erased(&mut self, found: u8, rest: &[u8], single: bool) {
        let settings = self.state.settings;
        if settings.local(ECHOPRT) {
            if !self.state.erasing {
                self.output(b'\\');
                self.state.erasing = true;
            }
            self.echo(found);
            for byte in rest {
                self.emit(&[*byte]);
            }
        } else if single && !settings.local(ECHOE) {
            self.echo(settings.key(ERASE));
        } else if found == b'\t' {
            // 앞의 탭까지(없으면 줄의 시작까지)의 칸을 세어 탭이 차지한 만큼 되돌아간다.
            let mut width = 0;
            let mut after_tab = false;
            for back in 0..self.state.unfinished {
                let byte = self.near_end(back);
                if byte == b'\t' {
                    after_tab = true;
                    break;
                }
                if is_control(byte) {
                    width += if settings.local(ECHOCTL) { 2 } else { 0 };
                } else if !self.is_continuation(byte) {
                    width += 1;
                }
            }
            if !after_tab {
                width += self.state.start;
            }
            for _ in 0..8 - width % 8 {
                self.output(0x08);
            }
        } else {
            let wide = is_control(found) && settings.local(ECHOCTL);
            let shown = u32::from(wide) + u32::from(!is_control(found) || wide);
            for _ in 0..shown {
                for byte in *b"\x08 \x08" {
                    self.output(byte);
                }
            }
        }
    }

    // ---- 프로그램이 읽기 ----

    /// 읽을 수 있는 칸의 수.
    fn readable(&self) -> usize {
        if self.state.settings.is_canonical() {
            (self.state.length - self.state.unfinished) as usize
        } else {
            self.state.length as usize
        }
    }

    /// 읽을 것이 있는가. 줄 단위가 아니고 `VTIME`이 없으면 `VMIN`만큼 모여야 있는 것이다.
    pub fn is_ready(&self) -> bool {
        let least = match self.state.settings.patience() {
            _ if self.state.settings.is_canonical() => 1,
            (least, 0) => least.max(1),
            _ => 1,
        };
        self.readable() >= least
    }

    /// 기다리지 않고 읽을 수 있는 바이트의 수 (`FIONREAD`).
    pub fn input_pending(&self) -> usize {
        (0..self.readable() as u32)
            .filter(|index| {
                !self.state.settings.is_canonical()
                    || self.store.cell(self.place(*index)) & NOTHING == 0
            })
            .count()
    }

    fn drop_first(&mut self) {
        self.state.head = ((self.state.head as usize + 1) % CAPACITY) as u32;
        self.state.length -= 1;
        self.state.unfinished = self.state.unfinished.min(self.state.length);
    }

    /// 읽는다. 읽을 것이 없으면 `None`이고, 줄 단위에서 `Some(0)`은 파일의 끝(Ctrl+D)이다.
    pub fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        if self.readable() == 0 {
            return None;
        }
        let canonical = self.state.settings.is_canonical();
        let mut count = 0;
        while self.readable() > 0 {
            let cell = self.store.cell(self.place(0));
            if count == buffer.len() {
                // 버퍼가 꼭 찬 바로 뒤가 Ctrl+D면 함께 가져간다. 아니면 다음 읽기가 끝으로 잘못 안다.
                if canonical && cell & NOTHING != 0 && count > 0 {
                    self.drop_first();
                }
                break;
            }
            self.drop_first();
            if !canonical || cell & NOTHING == 0 {
                buffer[count] = cell as u8;
                count += 1;
            }
            if canonical && cell & END != 0 {
                break;
            }
        }
        Some(count)
    }

    /// 가져갔다가 쓰지 않은 것을 앞에 돌려놓는다. 줄바꿈마다 줄이 끝난 것으로 본다.
    pub fn put_back(&mut self, bytes: &[u8]) {
        for (index, byte) in bytes.iter().enumerate().rev() {
            if self.state.length as usize >= CAPACITY {
                return;
            }
            self.state.head = ((self.state.head as usize + CAPACITY - 1) % CAPACITY) as u32;
            self.state.length += 1;
            let ends = *byte == b'\n' || index + 1 == bytes.len();
            let at = self.place(0);
            self.store
                .set_cell(at, u16::from(*byte) | if ends { END } else { 0 });
        }
    }

    /// 설정을 바꾼다.
    pub fn set(&mut self, settings: Settings) {
        let before = self.state.settings;
        self.state.settings = settings;
        if before.is_canonical() != settings.is_canonical() {
            // 줄 단위가 되면 와 있던 것은 한 줄로 치고, 아니게 되면 모두 읽을 수 있다.
            for index in 0..self.state.length {
                let at = self.place(index);
                let ends = settings.is_canonical() && index + 1 == self.state.length;
                let cell = self.store.cell(at) & 0xff | if ends { END } else { 0 };
                self.store.set_cell(at, cell);
            }
            self.state.unfinished = 0;
            (self.state.literal, self.state.erasing) = (false, false);
        }
        if before.input(IXON) && !settings.input(IXON) {
            self.set_flowing(true);
        }
        // 꾸러미 방식의 주인에게 Ctrl+S를 스스로 처리해도 되는지 알린다.
        let stops = |settings: &Settings| {
            settings.input(IXON) && settings.key(START) == 0x11 && settings.key(STOP) == 0x13
        };
        if stops(&before) != stops(&settings) {
            self.state.events &= !(PACKET_DO_STOP | PACKET_NO_STOP);
            self.state.events |= if stops(&settings) {
                PACKET_DO_STOP
            } else {
                PACKET_NO_STOP
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(Vec<u16>, Vec<u8>);

    impl Store for Memory {
        fn cell(&self, at: usize) -> u16 {
            self.0[at]
        }

        fn set_cell(&mut self, at: usize, value: u16) {
            self.0[at] = value;
        }

        fn take_out(&self, at: usize, buffer: &mut [u8]) {
            buffer.copy_from_slice(&self.1[at..at + buffer.len()]);
        }

        fn put_out(&mut self, at: usize, bytes: &[u8]) {
            self.1[at..at + bytes.len()].copy_from_slice(bytes);
        }
    }

    struct Terminal(State, Memory);

    impl Terminal {
        fn new() -> Self {
            Self(
                State::default(),
                Memory(vec![0; CAPACITY], vec![0; CAPACITY]),
            )
        }

        fn line(&mut self) -> Line<'_> {
            Line {
                state: &mut self.0,
                store: &mut self.1,
            }
        }

        fn with(mut self, change: impl FnOnce(&mut [u8; 44])) -> Self {
            self.set(change);
            self
        }

        fn set(&mut self, change: impl FnOnce(&mut [u8; 44])) {
            let mut settings = self.0.settings;
            change(&mut settings.0);
            self.line().set(settings);
        }

        fn typed(&mut self, bytes: &[u8]) -> Vec<u32> {
            let (count, signals) = self.line().receive(bytes);
            assert_eq!(count, bytes.len());
            signals
        }

        fn shown(&mut self) -> String {
            let mut buffer = vec![0; CAPACITY];
            let count = self.line().take_output(&mut buffer).unwrap_or(0);
            String::from_utf8_lossy(&buffer[..count]).into_owned()
        }

        fn read(&mut self, length: usize) -> Option<Vec<u8>> {
            let mut buffer = vec![0; length];
            let count = self.line().read(&mut buffer)?;
            buffer.truncate(count);
            Some(buffer)
        }
    }

    /// `c_lflag`에서 비트를 끈다.
    fn without(bits: u32) -> impl FnOnce(&mut [u8; 44]) {
        move |bytes| {
            let local = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) & !bits;
            bytes[12..16].copy_from_slice(&local.to_le_bytes());
        }
    }

    #[test]
    fn a_line_is_read_when_it_ends() {
        let mut terminal = Terminal::new();
        terminal.typed(b"ab");
        assert_eq!(terminal.read(10), None);
        assert!(!terminal.line().is_ready());
        terminal.typed(b"c\rnext\n");
        assert_eq!(terminal.shown(), "abc\r\nnext\r\n");
        assert_eq!(terminal.line().input_pending(), 9);
        assert_eq!(terminal.read(2).unwrap(), b"ab");
        assert_eq!(terminal.read(10).unwrap(), b"c\n");
        assert_eq!(terminal.read(10).unwrap(), b"next\n");
        assert_eq!(terminal.read(10), None);
    }

    #[test]
    fn end_of_file_ends_a_read_once() {
        let mut terminal = Terminal::new();
        terminal.typed(b"\x04");
        assert_eq!(terminal.read(10).unwrap(), b"");
        terminal.typed(b"ab\x04\x04");
        assert_eq!(terminal.line().input_pending(), 2);
        // 버퍼가 꼭 차도 그 뒤의 Ctrl+D는 함께 간다.
        assert_eq!(terminal.read(2).unwrap(), b"ab");
        assert_eq!(terminal.read(2).unwrap(), b"");
        assert_eq!(terminal.read(2), None);
        assert_eq!(terminal.shown(), "ab");
    }

    #[test]
    fn letters_words_and_lines_are_erased() {
        let mut terminal = Terminal::new();
        terminal.typed(b"ab\x7f\x7f\x7f");
        assert_eq!(terminal.shown(), "ab\x08 \x08\x08 \x08");
        terminal.typed(b"one two  \x17x\n");
        assert_eq!(terminal.read(20).unwrap(), b"one x\n");
        terminal.shown();
        terminal.typed(b"a\x01\x7f");
        assert_eq!(terminal.shown(), "a^A\x08 \x08\x08 \x08");
        terminal.typed(b"\x15\n");
        assert_eq!(terminal.read(20).unwrap(), b"\n");
        terminal.shown();
        terminal.typed(b"ab\t\x7f");
        assert_eq!(terminal.shown(), format!("ab\t{}", "\x08".repeat(6)));
    }

    #[test]
    fn a_wide_letter_goes_as_one() {
        let mut terminal = Terminal::new().with(|bytes| bytes[1] |= 0x40);
        terminal.typed("a한\x7fb\n".as_bytes());
        assert_eq!(terminal.read(20).unwrap(), b"ab\n");
        assert_eq!(terminal.shown(), "a한\x08 \x08b\r\n");
    }

    #[test]
    fn keys_become_signals_and_drop_what_waits() {
        let mut terminal = Terminal::new();
        terminal.line().write(b"old");
        assert_eq!(terminal.typed(b"abc\x03\x1a\x1cd\n"), [2, 20, 3]);
        // 주인에게 이미 닿은 출력은 신호가 와도 남는다.
        assert_eq!(terminal.shown(), "oldabc^C^Z^\\d\r\n");
        assert_eq!(terminal.read(20).unwrap(), b"d\n");
        // Ctrl+V 뒤의 것은 보통 글자다.
        assert_eq!(terminal.typed(b"\x16\x03\n"), []);
        assert_eq!(terminal.read(20).unwrap(), b"\x03\n");
        let mut raw = Terminal::new().with(without(ISIG | ICANON | ECHO));
        assert_eq!(raw.typed(b"\x03\x04"), []);
        assert_eq!(raw.read(20).unwrap(), b"\x03\x04");
        assert_eq!(raw.shown(), "");
    }

    #[test]
    fn letters_come_one_by_one_without_lines() {
        let mut terminal = Terminal::new().with(without(ICANON));
        terminal.typed(b"a");
        assert!(terminal.line().is_ready());
        assert_eq!(terminal.read(20).unwrap(), b"a");
        terminal.set(|bytes| bytes[17 + MIN] = 3);
        terminal.typed(b"xy");
        assert!(!terminal.line().is_ready());
        terminal.typed(b"z");
        assert!(terminal.line().is_ready());
        // 와 있던 것은 줄 단위로 돌아가도 읽을 수 있다.
        terminal.set(|bytes| bytes[12] |= ICANON as u8);
        assert_eq!(terminal.read(20).unwrap(), b"xyz");
        terminal.typed(b"half");
        assert_eq!(terminal.read(20), None);
        terminal.set(without(ICANON));
        assert_eq!(terminal.read(20).unwrap(), b"half");
    }

    #[test]
    fn output_is_stopped_and_shaped() {
        let mut terminal = Terminal::new();
        assert_eq!(terminal.line().write(b"a\tb\n"), 4);
        assert_eq!(terminal.shown(), "a\tb\r\n");
        terminal.typed(b"\x13");
        assert_eq!(terminal.line().write(b"x"), 0);
        assert!(!terminal.line().has_room());
        terminal.typed(b"\x11");
        assert_eq!(terminal.line().write(b"x"), 1);
        terminal.shown();
        terminal.set(|bytes| bytes[4..8].copy_from_slice(&(OPOST | TABS).to_le_bytes()));
        terminal.line().write(b"\tz\n");
        assert_eq!(terminal.shown(), "       z\n");
        terminal.set(|bytes| bytes[4..8].fill(0));
        terminal.line().write(b"\n");
        assert_eq!(terminal.shown(), "\n");
    }

    #[test]
    fn a_full_terminal_waits_and_a_long_line_is_cut() {
        let mut terminal = Terminal::new().with(without(ECHO));
        terminal.typed(&vec![b'a'; 5000]);
        terminal.typed(b"\n");
        let line = terminal.read(9000).unwrap();
        assert_eq!(line.len(), LONGEST_LINE + 1);
        terminal.set(without(ICANON));
        let (count, _) = terminal.line().receive(&vec![b'b'; CAPACITY]);
        assert!(count > CAPACITY - 2 * SPARE && count < CAPACITY);
        assert_eq!(terminal.line().receive(b"c").0, 0);
        assert_eq!(terminal.read(CAPACITY).unwrap().len(), count);
        let mut wrote = 0;
        loop {
            match terminal.line().write(&[b'\n'; 1000]) {
                0 => break,
                count => wrote += count,
            }
        }
        assert!(wrote > CAPACITY / 2 - 10);
        assert_eq!(terminal.shown().len(), wrote * 2);
    }

    #[test]
    fn unread_bytes_go_back_to_the_front() {
        let mut terminal = Terminal::new();
        terminal.typed(b"three\nfo");
        terminal.line().put_back(b"one\ntwo\n");
        for wanted in ["one\n", "two\n", "three\n"] {
            assert_eq!(terminal.read(20).unwrap(), wanted.as_bytes());
        }
        assert_eq!(terminal.read(20), None);
        terminal.typed(b"ur\n");
        assert_eq!(terminal.read(20).unwrap(), b"four\n");
    }

    #[test]
    fn packets_carry_what_happened() {
        let mut terminal = Terminal::new();
        terminal.0.packet = true;
        terminal.line().write(b"hi");
        assert_eq!(terminal.shown(), "\0hi");
        terminal.typed(b"\x13");
        assert_eq!(terminal.shown(), "\x04");
        assert_eq!(terminal.shown(), "");
    }

    #[test]
    fn a_state_survives_being_written_down() {
        let mut terminal = Terminal::new();
        terminal.0.locked = true;
        terminal.0.size = [24, 80, 1, 2];
        terminal.0.group = 77;
        terminal.typed(b"abc\nd");
        let bytes = terminal.0.encode();
        assert_eq!(State::decode(&bytes), Some(terminal.0));
        assert_eq!(State::decode(&[0; State::SIZE]), None);
        // 망가진 자리는 빈 것으로 본다.
        let mut broken = bytes;
        broken[52 + 40..52 + 44].fill(0xff);
        let state = State::decode(&broken).unwrap();
        assert_eq!((state.head, state.length, state.unfinished), (0, 0, 0));
    }
}
