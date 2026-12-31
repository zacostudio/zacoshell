//! 자식 프로세스에게 넘기는 상태: 열린 파일, 신호 처리 방법, 그리고 `fork`라면 주소 공간과 레지스터.
//!
//! 부모가 이것을 바이트로 적어 자기 메모리에 두면, 자식이 부모의 메모리에서 읽어 간다.

use crate::domain::port::{Access, Passed, Registers, Sharing};
use crate::domain::signals::Info;

pub(crate) struct PassedFile {
    pub(crate) passed: Passed,
    /// Linux식 경로 (없으면 빈 글).
    pub(crate) path: String,
    pub(crate) flags: u64,
    /// 디렉터리를 읽던 자리.
    pub(crate) entry_at: u64,
}

pub(crate) struct Fork {
    pub(crate) executable: String,
    pub(crate) heap: (u64, u64),
    pub(crate) map_ceiling: u64,
    /// (시작, 끝, 권한).
    pub(crate) mappings: Vec<(u64, u64, Access)>,
    /// 그 가운데 함께 보거나 파일을 붙인 것들.
    pub(crate) shared: Vec<Sharing>,
    /// 파일로 채운 범위와, 자식에게서 0으로 만들 범위.
    pub(crate) from_files: Vec<(u64, u64)>,
    pub(crate) wiped: Vec<(u64, u64)>,
    /// 이미 바꿔 써 둔 `syscall` 자리들.
    pub(crate) sites: Vec<u64>,
    /// 징검돌을 둔 곳들: (시작, 끝, 다음 자리).
    pub(crate) stones: Vec<(u64, u64, u64)>,
    pub(crate) registers: Registers,
    /// 자식이 자기 번호를 써 둘 주소와, 끝날 때 0을 써 줄 주소 (없으면 0).
    pub(crate) set_tid: u64,
    pub(crate) clear_tid: u64,
    /// 준비가 끝났음을 알릴 파이프(쓰는 쪽)의 핸들.
    pub(crate) ready: u64,
    pub(crate) ready_number: u64,
}

pub(crate) struct Handover {
    /// 새 프로그램이 부모로 알 프로세스 (`getppid`).
    pub(crate) parent: u32,
    /// 프로세스 그룹과, 부모가 이 프로그램을 아는 번호 (0이면 새 프로세스의 번호 그대로).
    pub(crate) group: u32,
    pub(crate) known_as: u32,
    /// 세션과 제어 터미널 ([`crate::domain::port::Member`]).
    pub(crate) session: u32,
    pub(crate) terminal: u32,
    /// 누구로 도는가 (사용자 번호).
    pub(crate) user: u32,
    /// 새 파일의 권한에서 뺄 비트 (`umask`).
    pub(crate) mask: u32,
    /// (파일 번호, `close_on_exec`, `opened`에서의 자리).
    pub(crate) files: Vec<(u32, bool, u32)>,
    pub(crate) opened: Vec<PassedFile>,
    pub(crate) actions: Vec<[u8; 32]>,
    pub(crate) blocked: u64,
    /// 와 있지만 아직 받지 않은 신호들. `execve`를 해도 남는다.
    pub(crate) pending: Vec<(u32, Info)>,
    /// 현재 디렉터리. Windows의 현재 폴더로 넘기지 않는다: 그러면 다른 프로세스가 그것을 지우지 못한다.
    pub(crate) directory: String,
    /// `execve`에서만: 물려받을 자식들 (번호와 핸들).
    pub(crate) children: Vec<(u32, u64)>,
    /// `execve`에서만: 부모가 끝나면 받을 신호.
    pub(crate) death: u32,
    /// `execve`에서만: 지금까지 이 프로세스가 쓴 CPU 시간과, 거둔 자식들이 쓴 것 (사용자, 커널).
    pub(crate) spent: [(u64, u64); 2],
    /// 최상위 디렉터리 (`chroot`).
    pub(crate) root: String,
    /// 이 프로세스가 쥔 잠금의 번호와 핸들, 그리고 잠근 파일들 (`execve`).
    pub(crate) keeper: (u64, u64),
    pub(crate) locked: Vec<(u64, u64)>,
    pub(crate) fork: Option<Fork>,
}

const MAGIC: u64 = 0x7a62_7368_686f_0001;

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn number(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.number(text.len() as u64);
        self.0.extend_from_slice(text.as_bytes());
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn number(&mut self) -> Option<u64> {
        let (head, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*head))
    }

    fn count(&mut self) -> Option<usize> {
        // 남은 바이트보다 많은 항목은 있을 수 없다. 망가진 자료로 메모리를 크게 잡지 않는다.
        usize::try_from(self.number()?)
            .ok()
            .filter(|count| *count <= self.0.len())
    }

    fn text(&mut self) -> Option<String> {
        let length = self.count()?;
        let (head, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        String::from_utf8(head.to_vec()).ok()
    }
}

fn access_bits(access: Access) -> u64 {
    u64::from(access.read) | u64::from(access.write) << 1 | u64::from(access.execute) << 2
}

fn put_file(out: &mut Writer, file: &PassedFile) {
    match &file.passed {
        Passed::Standard(number) => {
            out.number(0);
            out.number(u64::from(*number));
        }
        Passed::Regular {
            handle,
            path,
            append,
            keeper,
        } => {
            out.number(1);
            out.number(*handle);
            out.text(path);
            out.number(u64::from(*append));
            out.number(keeper.0);
            out.number(keeper.1);
        }
        Passed::Pipe {
            reader,
            writer,
            number,
        } => {
            out.number(2);
            out.number(*reader);
            out.number(*writer);
            out.number(*number);
        }
        Passed::Keeper { handle } => {
            // 파일이 아니다. 핸들만 물려준다.
            out.number(9);
            out.number(*handle);
        }
        Passed::Directory { path, keeper } => {
            out.number(3);
            out.text(path);
            out.number(keeper.0);
            out.number(keeper.1);
        }
        Passed::Fifo {
            section,
            reader,
            writer,
            name,
            path,
        } => {
            out.number(7);
            out.number(*section);
            out.number(*reader);
            out.number(*writer);
            out.text(name);
            out.text(path);
        }
        Passed::Terminal {
            section,
            end,
            number,
            master,
        } => {
            out.number(8);
            out.number(*section);
            out.number(*end);
            out.number(u64::from(*number));
            out.number(u64::from(*master));
        }
        Passed::Device { kind, state } => {
            out.number(4);
            out.number(u64::from(*kind));
            out.number(*state);
        }
        Passed::Made { path, position } => {
            out.number(6);
            out.text(path);
            out.number(*position);
        }
        Passed::Socket {
            handle,
            domain,
            kind,
            protocol,
            paired,
            name,
            inode,
            sent,
            received,
            secret,
            end,
            gate,
            other,
            credentials,
            link,
        } => {
            out.number(5);
            out.number(*handle);
            out.number(u64::from(*domain));
            out.number(u64::from(*kind));
            out.number(u64::from(*protocol));
            out.number(u64::from(*paired));
            out.text(name);
            out.number(*inode);
            out.number(*sent);
            out.number(*received);
            out.text(secret);
            out.number(u64::from(*end));
            out.text(gate);
            for part in other {
                out.number(u64::from(*part));
            }
            out.number(u64::from(*credentials));
            out.text(link);
        }
    }
    out.text(&file.path);
    out.number(file.flags);
    out.number(file.entry_at);
}

fn take_file(input: &mut Reader<'_>) -> Option<PassedFile> {
    let passed = match input.number()? {
        0 => Passed::Standard(input.number()? as u32),
        1 => Passed::Regular {
            handle: input.number()?,
            path: input.text()?,
            append: input.number()? != 0,
            keeper: (input.number()?, input.number()?),
        },
        9 => Passed::Keeper {
            handle: input.number()?,
        },
        2 => Passed::Pipe {
            reader: input.number()?,
            writer: input.number()?,
            number: input.number()?,
        },
        3 => Passed::Directory {
            path: input.text()?,
            keeper: (input.number()?, input.number()?),
        },
        4 => Passed::Device {
            kind: input.number()? as u8,
            state: input.number()?,
        },
        7 => Passed::Fifo {
            section: input.number()?,
            reader: input.number()?,
            writer: input.number()?,
            name: input.text()?,
            path: input.text()?,
        },
        8 => Passed::Terminal {
            section: input.number()?,
            end: input.number()?,
            number: input.number()? as u32,
            master: input.number()? != 0,
        },
        6 => Passed::Made {
            path: input.text()?,
            position: input.number()?,
        },
        5 => Passed::Socket {
            handle: input.number()?,
            domain: input.number()? as u32,
            kind: input.number()? as u32,
            protocol: input.number()? as u32,
            paired: input.number()? != 0,
            name: input.text()?,
            inode: input.number()?,
            sent: input.number()?,
            received: input.number()?,
            secret: input.text()?,
            end: input.number()? as u32,
            gate: input.text()?,
            other: [
                input.number()? as u32,
                input.number()? as u32,
                input.number()? as u32,
            ],
            credentials: input.number()? != 0,
            link: input.text()?,
        },
        _ => return None,
    };
    Some(PassedFile {
        passed,
        path: input.text()?,
        flags: input.number()?,
        entry_at: input.number()?,
    })
}

/// 소켓에 딸려 보내는 파일들(`SCM_RIGHTS`)을 적은 글: 보내는 프로세스의 번호와 파일들.
pub(crate) fn encode_letter(sender: u32, files: &[PassedFile]) -> Vec<u8> {
    let mut out = Writer::default();
    out.number(u64::from(sender));
    out.number(files.len() as u64);
    for file in files {
        put_file(&mut out, file);
    }
    out.0
}

/// [`encode_letter`]가 적은 글을 읽는다. 다른 프로세스가 쓴 것이므로 망가졌으면 `None`이다.
pub(crate) fn decode_letter(bytes: &[u8]) -> Option<(u32, Vec<PassedFile>)> {
    let mut input = Reader(bytes);
    let sender = u32::try_from(input.number()?).ok()?;
    let mut files = Vec::new();
    for _ in 0..input.count()? {
        files.push(take_file(&mut input)?);
    }
    Some((sender, files))
}

impl Handover {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Writer::default();
        out.number(MAGIC);
        out.number(u64::from(self.parent));
        out.number(u64::from(self.group) | (u64::from(self.known_as) << 32));
        out.number(u64::from(self.session) | (u64::from(self.terminal) << 32));
        out.number(u64::from(self.user) | (u64::from(self.mask) << 32));
        out.number(self.files.len() as u64);
        for (number, close_on_exec, at) in &self.files {
            out.number(u64::from(*number));
            out.number(u64::from(*close_on_exec));
            out.number(u64::from(*at));
        }
        out.number(self.opened.len() as u64);
        for file in &self.opened {
            put_file(&mut out, file);
        }
        out.number(self.actions.len() as u64);
        for action in &self.actions {
            out.0.extend_from_slice(action);
        }
        out.number(self.blocked);
        out.number(self.pending.len() as u64);
        for (signal, info) in &self.pending {
            out.number(u64::from(*signal) | u64::from(info.code as u32) << 32);
            out.number(u64::from(info.first) | u64::from(info.second) << 32);
            out.number(info.third);
        }
        out.text(&self.directory);
        out.text(&self.root);
        out.number(self.children.len() as u64);
        for (id, handle) in &self.children {
            out.number(u64::from(*id));
            out.number(*handle);
        }
        out.number(u64::from(self.death));
        for (user, kernel) in self.spent {
            out.number(user);
            out.number(kernel);
        }
        out.number(self.keeper.0);
        out.number(self.keeper.1);
        out.number(self.locked.len() as u64);
        for (volume, number) in &self.locked {
            out.number(*volume);
            out.number(*number);
        }
        match &self.fork {
            None => out.number(0),
            Some(fork) => {
                out.number(1);
                out.text(&fork.executable);
                out.number(fork.heap.0);
                out.number(fork.heap.1);
                out.number(fork.map_ceiling);
                out.number(fork.mappings.len() as u64);
                for (start, end, access) in &fork.mappings {
                    out.number(*start);
                    out.number(*end);
                    out.number(access_bits(*access));
                }
                out.number(fork.shared.len() as u64);
                for one in &fork.shared {
                    out.number(one.start);
                    out.number(one.end);
                    out.number(access_bits(one.access));
                    out.number(one.offset);
                    out.number(u64::from(one.writable) | (u64::from(one.private) << 1));
                    out.text(&one.name);
                    out.number(one.value);
                }
                for spans in [&fork.from_files, &fork.wiped] {
                    out.number(spans.len() as u64);
                    for (start, end) in spans {
                        out.number(*start);
                        out.number(*end);
                    }
                }
                out.number(fork.sites.len() as u64);
                for site in &fork.sites {
                    out.number(*site);
                }
                out.number(fork.stones.len() as u64);
                for (start, end, next) in &fork.stones {
                    out.number(*start);
                    out.number(*end);
                    out.number(*next);
                }
                for register in fork.registers.general {
                    out.number(register);
                }
                out.number(fork.registers.resume);
                out.number(fork.registers.fs_base);
                out.number(fork.set_tid);
                out.number(fork.clear_tid);
                out.number(fork.ready);
                out.number(fork.ready_number);
            }
        }
        out.0
    }

    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut input = Reader(bytes);
        if input.number()? != MAGIC {
            return None;
        }
        let parent = input.number()? as u32;
        let packed = input.number()?;
        let (group, known_as) = (packed as u32, (packed >> 32) as u32);
        let packed = input.number()?;
        let (session, terminal) = (packed as u32, (packed >> 32) as u32);
        let packed = input.number()?;
        let (user, mask) = (packed as u32, (packed >> 32) as u32 & 0o777);
        let mut files = Vec::new();
        for _ in 0..input.count()? {
            files.push((
                input.number()? as u32,
                input.number()? != 0,
                input.number()? as u32,
            ));
        }
        let mut opened = Vec::new();
        for _ in 0..input.count()? {
            opened.push(take_file(&mut input)?);
        }
        let mut actions = Vec::new();
        for _ in 0..input.count()? {
            let (head, rest) = input.0.split_first_chunk::<32>()?;
            input.0 = rest;
            actions.push(*head);
        }
        let blocked = input.number()?;
        let mut pending = Vec::new();
        for _ in 0..input.count()? {
            let (head, who, third) = (input.number()?, input.number()?, input.number()?);
            let info = Info {
                code: (head >> 32) as i32,
                first: who as u32,
                second: (who >> 32) as u32,
                third,
            };
            pending.push((head as u32, info));
        }
        let directory = input.text()?;
        let root = input.text()?;
        let mut children = Vec::new();
        for _ in 0..input.count()? {
            children.push((input.number()? as u32, input.number()?));
        }
        let death = input.number()? as u32;
        let spent = [
            (input.number()?, input.number()?),
            (input.number()?, input.number()?),
        ];
        let keeper = (input.number()?, input.number()?);
        let mut locked = Vec::new();
        for _ in 0..input.count()? {
            locked.push((input.number()?, input.number()?));
        }
        let fork = match input.number()? {
            0 => None,
            _ => {
                let executable = input.text()?;
                let heap = (input.number()?, input.number()?);
                let map_ceiling = input.number()?;
                let mut mappings = Vec::new();
                for _ in 0..input.count()? {
                    let (start, end) = (input.number()?, input.number()?);
                    mappings.push((start, end, Access::from_bits(input.number()?)));
                }
                let mut shared = Vec::new();
                for _ in 0..input.count()? {
                    let (start, end) = (input.number()?, input.number()?);
                    let access = Access::from_bits(input.number()?);
                    let offset = input.number()?;
                    let marks = input.number()?;
                    shared.push(Sharing {
                        start,
                        end,
                        access,
                        offset,
                        writable: marks & 1 != 0,
                        private: marks & 2 != 0,
                        name: input.text()?,
                        value: input.number()?,
                    });
                }
                let mut spans = || {
                    (0..input.count()?)
                        .map(|_| Some((input.number()?, input.number()?)))
                        .collect::<Option<Vec<_>>>()
                };
                let (from_files, wiped) = (spans()?, spans()?);
                let mut sites = Vec::new();
                for _ in 0..input.count()? {
                    sites.push(input.number()?);
                }
                let mut stones = Vec::new();
                for _ in 0..input.count()? {
                    stones.push((input.number()?, input.number()?, input.number()?));
                }
                let mut general = [0; 16];
                for register in &mut general {
                    *register = input.number()?;
                }
                Some(Fork {
                    executable,
                    heap,
                    map_ceiling,
                    mappings,
                    shared,
                    from_files,
                    wiped,
                    sites,
                    stones,
                    registers: Registers {
                        general,
                        resume: input.number()?,
                        fs_base: input.number()?,
                    },
                    set_tid: input.number()?,
                    clear_tid: input.number()?,
                    ready: input.number()?,
                    ready_number: input.number()?,
                })
            }
        };
        Some(Self {
            parent,
            group,
            known_as,
            session,
            terminal,
            user,
            mask,
            files,
            opened,
            actions,
            blocked,
            pending,
            directory,
            root,
            children,
            death,
            spent,
            keeper,
            locked,
            fork,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_of_files_survives_the_trip_and_a_broken_one_is_refused() {
        let files = vec![
            PassedFile {
                passed: Passed::Regular {
                    handle: 0x1234,
                    path: "C:/data/log.txt".to_string(),
                    append: true,
                    keeper: (5, 0x2c0),
                },
                path: "/var/log/log.txt".to_string(),
                flags: 0o2001,
                entry_at: 0,
            },
            PassedFile {
                passed: Passed::Socket {
                    handle: 0x88,
                    domain: 1,
                    kind: 1,
                    protocol: 0,
                    paired: true,
                    name: String::new(),
                    inode: 77,
                    sent: 320,
                    received: 16,
                    secret: "0f".repeat(16),
                    end: 2,
                    gate: "gate".to_string(),
                    other: [7, 0, 1000],
                    credentials: true,
                    link: String::new(),
                },
                path: String::new(),
                flags: 2,
                entry_at: 0,
            },
        ];
        let letter = encode_letter(4321, &files);
        let (sender, read) = decode_letter(&letter).expect("the letter reads back");
        assert_eq!(sender, 4321);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].passed, files[0].passed);
        assert_eq!(read[0].path, "/var/log/log.txt");
        assert_eq!(read[1].passed, files[1].passed);
        // 잘린 글, 수를 부풀린 글, 모르는 종류는 읽지 않는다.
        assert!(decode_letter(&letter[..letter.len() - 3]).is_none());
        let mut many = letter.clone();
        many[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(decode_letter(&many).is_none());
        let mut unknown = letter;
        unknown[16..24].copy_from_slice(&99u64.to_le_bytes());
        assert!(decode_letter(&unknown).is_none());
        assert!(decode_letter(&[]).is_none());
    }

    #[test]
    fn a_handover_survives_the_trip() {
        let handover = Handover {
            parent: 77,
            group: 4040,
            known_as: 5000,
            session: 4000,
            terminal: 3,
            user: 0,
            mask: 0o022,
            files: vec![(0, false, 0), (5, true, 1), (9, false, 1)],
            opened: vec![
                PassedFile {
                    passed: Passed::Standard(0),
                    path: String::new(),
                    flags: 0,
                    entry_at: 0,
                },
                PassedFile {
                    passed: Passed::Regular {
                        handle: 0x1a4,
                        path: "C:/tmp/한글.txt".to_string(),
                        append: true,
                        keeper: (5, 0x2c0),
                    },
                    path: "/tmp/한글.txt".to_string(),
                    flags: 0x401,
                    entry_at: 3,
                },
            ],
            actions: vec![[7; 32]; 3],
            blocked: 0x4000,
            pending: vec![(10, Info::sent_by(77, 1000))],
            directory: "/home/user".to_string(),
            root: "/srv/jail".to_string(),
            children: vec![(12, 0x44)],
            death: 15,
            spent: [(1, 2), (3, 4)],
            keeper: (7, 0x2d0),
            locked: vec![(1, 2)],
            fork: Some(Fork {
                executable: "/usr/bin/python3".to_string(),
                heap: (0x1000, 0x3000),
                map_ceiling: 0x7e00_0000_0000,
                mappings: vec![
                    (0x1000, 0x2000, Access::READ_WRITE),
                    (0x8000, 0x9000, Access::NONE),
                ],
                shared: vec![Sharing {
                    start: 0x1000,
                    end: 0x2000,
                    access: Access::READ_WRITE,
                    offset: 0x3000,
                    writable: true,
                    private: false,
                    name: "anon-7-1".to_string(),
                    value: 0x5000,
                }],
                from_files: vec![(0x8000, 0x9000)],
                wiped: Vec::new(),
                sites: vec![0x1234, 0x5678],
                stones: vec![(0x9000, 0xa000, 0x9040)],
                registers: Registers {
                    general: [3; 16],
                    resume: 0x4010,
                    fs_base: 0x7000,
                },
                set_tid: 0x10,
                clear_tid: 0x18,
                ready: 0x2b0,
                ready_number: 9,
            }),
        };
        let bytes = handover.encode();
        let back = Handover::decode(&bytes).unwrap();
        assert_eq!(back.encode(), bytes);
        assert_eq!(
            back.fork.as_ref().unwrap().shared,
            handover.fork.as_ref().unwrap().shared
        );
        assert_eq!(back.files, handover.files);
        assert_eq!(back.opened[1].passed, handover.opened[1].passed);
        assert_eq!(back.fork.as_ref().unwrap().mappings[1].2, Access::NONE);
        // 잘린 자료와 엉뚱한 자료는 받지 않는다.
        for length in [0, 7, 8, 40, bytes.len() - 1] {
            assert!(Handover::decode(&bytes[..length]).is_none(), "{length}");
        }
        let mut wrong = bytes.clone();
        wrong[0] ^= 1;
        assert!(Handover::decode(&wrong).is_none());
    }
}
