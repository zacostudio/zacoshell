//! x86-64 명령의 길이 해석.
//!
//! 코드를 올릴 때 `syscall` 명령을 찾아 바꿔 써야 한다. 바이트 `0F 05`는 다른 명령의 상수 안에도 나올 수
//! 있으므로, 명령을 처음부터 차례로 끊어 읽어 명령의 첫머리에 있는 것만 고른다. 뜻은 해석하지 않고 길이와
//! 몇 가지 표지만 알아낸다.

/// 끊어 읽은 명령 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    pub length: usize,
    /// 명령 표: 0은 한 바이트 표, 1은 `0F`, 2는 `0F 38`, 3은 `0F 3A`.
    pub map: u8,
    pub opcode: u8,
    /// `fs:` 접두사가 붙었다.
    pub fs: bool,
    /// VEX, EVEX, XOP로 부호화되었다.
    pub vector: bool,
    /// 피연산자가 `rip`에서 잰 주소면, 그 거리(4바이트)가 명령 안에서 놓인 자리.
    pub rip_displacement: Option<usize>,
    /// 거리로 적힌 뜀(`jmp`, `jcc`, `call`, `loop`)이면 그 거리의 크기(1 또는 4바이트). 거리는 명령의 끝에 있다.
    pub branch: Option<usize>,
    /// 다음 명령으로 이어지지 않는다 (`ret`, `jmp`, `ud2`, `hlt`, `int3`).
    pub ends: bool,
}

impl Instruction {
    pub fn is_syscall(&self) -> bool {
        !self.vector && self.map == 1 && self.opcode == 0x05
    }
}

/// 상수(immediate)의 크기를 정하는 규칙.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Immediate {
    None,
    Byte,
    Word,
    /// 늘 4바이트 (`call`, `jmp`, `jcc`의 거리).
    Dword,
    /// 피연산자 크기를 따른다: 4바이트, `66`이 붙으면 2바이트.
    Operand,
    /// `B8`~`BF`: `REX.W`면 8바이트.
    Full,
    /// `ENTER`: 2바이트와 1바이트.
    Enter,
    /// `A0`~`A3`: 주소 크기를 따른다. 8바이트, `67`이 붙으면 4바이트.
    Address,
    /// `F6`/`F7`: ModRM의 가운데 칸이 0이나 1일 때만 상수가 있다.
    TestByte,
    TestOperand,
}

/// 한 바이트 표: (ModRM이 있는가, 상수). 64비트에서 쓰지 않는 명령은 `None`.
fn primary(opcode: u8) -> Option<(bool, Immediate)> {
    use Immediate as I;
    Some(match opcode {
        0x00..=0x3F => match opcode & 7 {
            0..=3 => (true, I::None),
            4 => (false, I::Byte),
            5 => (false, I::Operand),
            _ => return None,
        },
        0x50..=0x5F => (false, I::None),
        0x63 => (true, I::None),
        0x68 => (false, I::Operand),
        0x69 => (true, I::Operand),
        0x6A => (false, I::Byte),
        0x6B => (true, I::Byte),
        0x6C..=0x6F => (false, I::None),
        0x70..=0x7F => (false, I::Byte),
        0x80 | 0x83 => (true, I::Byte),
        0x81 => (true, I::Operand),
        0x84..=0x8F => (true, I::None),
        0x90..=0x99 | 0x9B..=0x9F => (false, I::None),
        0xA0..=0xA3 => (false, I::Address),
        0xA4..=0xA7 | 0xAA..=0xAF => (false, I::None),
        0xA8 => (false, I::Byte),
        0xA9 => (false, I::Operand),
        0xB0..=0xB7 => (false, I::Byte),
        0xB8..=0xBF => (false, I::Full),
        0xC0 | 0xC1 | 0xC6 => (true, I::Byte),
        0xC2 | 0xCA => (false, I::Word),
        0xC3 | 0xC9 | 0xCB | 0xCC | 0xCF => (false, I::None),
        0xC7 => (true, I::Operand),
        0xC8 => (false, I::Enter),
        0xCD => (false, I::Byte),
        0xD0..=0xD3 | 0xD8..=0xDF => (true, I::None),
        0xD7 => (false, I::None),
        0xE0..=0xE7 | 0xEB => (false, I::Byte),
        0xE8 | 0xE9 => (false, I::Dword),
        0xEC..=0xEF | 0xF1 | 0xF4 | 0xF5 | 0xF8..=0xFD => (false, I::None),
        0xF6 => (true, I::TestByte),
        0xF7 => (true, I::TestOperand),
        0xFE | 0xFF => (true, I::None),
        _ => return None,
    })
}

/// `0F` 표.
fn secondary(opcode: u8) -> Option<(bool, Immediate)> {
    use Immediate as I;
    Some(match opcode {
        0x00..=0x03 | 0x0D => (true, I::None),
        0x05..=0x09 | 0x0B | 0x0E => (false, I::None),
        // 3DNow!: ModRM 뒤에 명령을 고르는 바이트가 온다.
        0x0F => (true, I::Byte),
        0x10..=0x23 | 0x28..=0x2F => (true, I::None),
        0x30..=0x35 | 0x37 => (false, I::None),
        0x40..=0x6F => (true, I::None),
        0x70..=0x73 => (true, I::Byte),
        0x74..=0x76 | 0x78 | 0x79 | 0x7C..=0x7F => (true, I::None),
        0x77 => (false, I::None),
        0x80..=0x8F => (false, I::Dword),
        0x90..=0x9F => (true, I::None),
        0xA0..=0xA2 | 0xA8..=0xAA => (false, I::None),
        0xA3 | 0xA5 | 0xAB | 0xAD..=0xB9 | 0xBB..=0xC1 | 0xC3 | 0xC7 => (true, I::None),
        0xA4 | 0xAC | 0xBA | 0xC2 | 0xC4..=0xC6 => (true, I::Byte),
        0xC8..=0xCF => (false, I::None),
        0xD0..=0xFF => (true, I::None),
        _ => return None,
    })
}

/// `bytes`의 첫머리에 있는 명령 하나를 끊어 읽는다. 알 수 없는 명령이거나 끝이 잘렸으면 `None`.
pub fn decode(bytes: &[u8]) -> Option<Instruction> {
    let mut at = 0;
    let mut operand16 = false;
    let mut address32 = false;
    let mut fs = false;
    // 옛 접두사. 같은 것이 여러 번 와도 된다. 명령 하나는 15바이트를 넘지 못한다.
    loop {
        match *bytes.get(at)? {
            0x66 => operand16 = true,
            0x67 => address32 = true,
            0x64 => fs = true,
            0xF0 | 0xF2 | 0xF3 | 0x2E | 0x36 | 0x3E | 0x26 | 0x65 => {}
            _ => break,
        }
        at += 1;
        if at >= 14 {
            return None;
        }
    }
    let mut wide = false;
    let mut byte = *bytes.get(at)?;
    if (0x40..=0x4F).contains(&byte) {
        wide = byte & 8 != 0;
        at += 1;
        byte = *bytes.get(at)?;
    }
    let (map, opcode, vector, (has_modrm, immediate)) = match byte {
        // VEX 두 바이트 꼴: 늘 `0F` 표.
        0xC5 => {
            let opcode = *bytes.get(at + 2)?;
            at += 2;
            (1, opcode, true, vector_shape(1, opcode)?)
        }
        // VEX 세 바이트 꼴과 XOP.
        0xC4 | 0x8F if byte == 0xC4 || bytes.get(at + 1)? & 0x1F >= 8 => {
            let map = bytes.get(at + 1)? & 0x1F;
            let opcode = *bytes.get(at + 3)?;
            at += 3;
            let shape = if byte == 0x8F {
                // XOP: 표 8은 1바이트 상수, 9는 없음, 10은 4바이트 상수.
                match map {
                    8 => (true, Immediate::Byte),
                    9 => (true, Immediate::None),
                    10 => (true, Immediate::Dword),
                    _ => return None,
                }
            } else {
                vector_shape(map, opcode)?
            };
            (map, opcode, true, shape)
        }
        // EVEX.
        0x62 => {
            let map = bytes.get(at + 1)? & 7;
            let opcode = *bytes.get(at + 4)?;
            at += 4;
            // 표 5와 6(AVX512-FP16)은 표 1, 2와 같은 꼴이다.
            let like = match map {
                1..=3 => map,
                5 => 1,
                6 => 2,
                _ => return None,
            };
            (map, opcode, true, vector_shape(like, opcode)?)
        }
        0x0F => {
            let second = *bytes.get(at + 1)?;
            match second {
                0x38 => {
                    at += 2;
                    (2, *bytes.get(at)?, false, (true, Immediate::None))
                }
                0x3A => {
                    at += 2;
                    (3, *bytes.get(at)?, false, (true, Immediate::Byte))
                }
                _ => {
                    at += 1;
                    (1, second, false, secondary(second)?)
                }
            }
        }
        _ => (0, byte, false, primary(byte)?),
    };
    at += 1;
    let mut middle = 0;
    let mut rip_displacement = None;
    if has_modrm {
        let modrm = *bytes.get(at)?;
        at += 1;
        let (mode, rm) = (modrm >> 6, modrm & 7);
        middle = (modrm >> 3) & 7;
        if mode != 3 {
            let mut base = rm;
            if rm == 4 {
                base = *bytes.get(at)? & 7;
                at += 1;
            } else if mode == 0 && rm == 5 {
                rip_displacement = Some(at);
            }
            at += match mode {
                0 if base == 5 => 4,
                0 => 0,
                1 => 1,
                _ => 4,
            };
        }
    }
    at += match immediate {
        Immediate::None => 0,
        Immediate::Byte => 1,
        Immediate::Word => 2,
        Immediate::Dword => 4,
        Immediate::Enter => 3,
        Immediate::Operand if operand16 && !wide => 2,
        Immediate::Operand => 4,
        Immediate::Full if wide => 8,
        Immediate::Full if operand16 => 2,
        Immediate::Full => 4,
        Immediate::Address if address32 => 4,
        Immediate::Address => 8,
        Immediate::TestByte if middle < 2 => 1,
        Immediate::TestOperand if middle < 2 && operand16 && !wide => 2,
        Immediate::TestOperand if middle < 2 => 4,
        Immediate::TestByte | Immediate::TestOperand => 0,
    };
    if at > 15 || at > bytes.len() {
        return None;
    }
    let (branch, ends) = if vector {
        (None, false)
    } else {
        match (map, opcode) {
            (0, 0x70..=0x7F | 0xE0..=0xE3) => (Some(1), false),
            (0, 0xEB) => (Some(1), true),
            (0, 0xE8) => (Some(4), false),
            (0, 0xE9) => (Some(4), true),
            (1, 0x80..=0x8F) => (Some(4), false),
            // xbegin: 거리가 붙는다.
            (0, 0xC7) if middle == 7 => (Some(4), false),
            (0, 0xC2 | 0xC3 | 0xCA | 0xCB | 0xCC | 0xCF | 0xF4) => (None, true),
            // 간접 `jmp`.
            (0, 0xFF) if middle == 4 || middle == 5 => (None, true),
            (1, 0x0B) => (None, true),
            _ => (None, false),
        }
    };
    Some(Instruction {
        length: at,
        map,
        opcode,
        fs,
        vector,
        rip_displacement,
        branch,
        ends,
    })
}

/// 벡터 부호화(VEX, EVEX) 명령의 꼴. 표 번호는 옛 표와 같다.
fn vector_shape(map: u8, opcode: u8) -> Option<(bool, Immediate)> {
    Some(match map {
        1 => match opcode {
            0x77 => (false, Immediate::None),
            0x70..=0x73 | 0xC2 | 0xC4..=0xC6 => (true, Immediate::Byte),
            _ => (true, Immediate::None),
        },
        2 => (true, Immediate::None),
        3 => (true, Immediate::Byte),
        _ => return None,
    })
}

/// 코드 안에서 `syscall` 명령이 시작하는 자리들.
///
/// 처음부터 차례로 끊어 읽는다. 읽을 수 없는 바이트를 만나면 한 바이트씩 넘어가며 다시 맞춘다.
pub fn syscall_sites(code: &[u8]) -> Vec<usize> {
    let mut sites = Vec::new();
    let mut at = 0;
    while at < code.len() {
        match decode(&code[at..]) {
            Some(instruction) => {
                if instruction.is_syscall() {
                    sites.push(at);
                }
                at += instruction.length;
            }
            None => at += 1,
        }
    }
    sites
}

/// `syscall` 하나를 점프로 바꿔 쓰는 방법.
///
/// `syscall`은 2바이트이고 점프는 5바이트라서 이웃한 명령을 함께 덮어쓴다. 덮어쓴 명령은 다른 곳(징검돌)으로
/// 옮겨서 실행한다. `[start, end)`가 덮어쓰는 범위이고 그 안에 `syscall`이 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patch {
    pub start: usize,
    pub end: usize,
    /// `syscall` 명령의 자리.
    pub syscall: usize,
    /// 점프가 `syscall`의 두 바이트를 건드리지 않는다. 그 자리는 예외로 가로채는 꼴로 남겨서,
    /// 누가 거기로 곧장 뛰어도 시스템 콜이 된다.
    pub keeps_syscall: bool,
}

/// 코드 하나를 바꿔 쓸 계획.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub patches: Vec<Patch>,
    /// 점프로 바꾸지 못해 예외로 가로챌 `syscall` 자리들.
    pub sites: Vec<usize>,
}

impl Plan {
    /// 적어 둘 수 있는 글로 바꾼다. 같은 코드의 계획은 언제나 같으므로, 큰 프로그램은 한 번 세운 계획을
    /// 파일에 두고 다시 쓴다.
    pub fn to_text(&self) -> String {
        let mut text = String::from("zacosh-plan 1\n");
        for patch in &self.patches {
            text.push_str(&format!(
                "p {} {} {} {}\n",
                patch.start,
                patch.end,
                patch.syscall,
                u8::from(patch.keeps_syscall)
            ));
        }
        for site in &self.sites {
            text.push_str(&format!("s {site}\n"));
        }
        text.push_str(&format!(
            "end {} {}\n",
            self.patches.len(),
            self.sites.len()
        ));
        text
    }

    /// [`Plan::to_text`]가 만든 글을 읽는다. 끝까지 온전히 적힌 것이 아니거나 `length` 바이트의 코드에
    /// 맞지 않으면 `None`이다.
    pub fn from_text(text: &str, length: usize) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != "zacosh-plan 1" {
            return None;
        }
        let mut plan = Self::default();
        let mut complete = false;
        for line in lines {
            let mut words = line.split(' ');
            let kind = words.next()?;
            let mut number = || words.next()?.parse::<usize>().ok();
            match kind {
                "p" => {
                    let (start, end, syscall, keeps) = (number()?, number()?, number()?, number()?);
                    if !(start <= syscall && syscall + 2 <= end && end <= length) {
                        return None;
                    }
                    plan.patches.push(Patch {
                        start,
                        end,
                        syscall,
                        keeps_syscall: keeps != 0,
                    });
                }
                "s" => {
                    let site = number()?;
                    if site + 2 > length {
                        return None;
                    }
                    plan.sites.push(site);
                }
                "end" => {
                    complete = number()? == plan.patches.len() && number()? == plan.sites.len();
                    break;
                }
                _ => return None,
            }
        }
        complete.then_some(plan)
    }
}

/// 점프 명령(`E9`)의 길이.
const JUMP: usize = 5;

/// 코드를 처음부터 명령 단위로 읽었을 때 `syscall` 명령이 하나라도 있는가.
fn has_system_call(code: &[u8]) -> bool {
    // `syscall`은 바이트 `0F 05`다. 그 두 바이트가 아예 없으면 읽어 볼 것도 없다.
    if !code.windows(2).any(|pair| pair == [0x0F, 0x05]) {
        return false;
    }
    let mut at = 0;
    while at < code.len() {
        match decode(&code[at..]) {
            Some(instruction) => {
                if instruction.is_syscall() {
                    return true;
                }
                at += instruction.length;
            }
            None => at += 1,
        }
    }
    false
}

/// 코드 안의 `syscall`들을 어떻게 가로챌지 정한다.
///
/// 처음부터 차례로 끊어 읽는다. 읽을 수 없는 바이트를 만나면 한 바이트씩 넘어가며 다시 맞춘다.
/// 옮겨도 되는 이웃 명령은 뜀이 아니고, 다른 뜀이 그 안으로 들어오지 않는 것이다.
pub fn plan(code: &[u8]) -> Plan {
    // 대부분의 코드에는 `syscall`이 없다 (libc와 ld.so에만 있다). 그런 코드는 아무것도 모으지 않고
    // 지나간다: 큰 프로그램(컴파일러는 수십 MB다)을 올릴 때마다 드는 시간이 여기서 갈린다.
    if !has_system_call(code) {
        return Plan::default();
    }
    // (자리, 명령, 바로 앞 명령과 이어지는가).
    let mut instructions: Vec<(usize, Instruction, bool)> = Vec::new();
    let mut targets = std::collections::HashSet::new();
    let mut at = 0;
    let mut joined = false;
    while at < code.len() {
        match decode(&code[at..]) {
            Some(instruction) => {
                let end = at + instruction.length;
                if let Some(size) = instruction.branch {
                    let distance = if size == 1 {
                        i64::from(code[end - 1] as i8)
                    } else {
                        i64::from(i32::from_le_bytes(
                            code[end - 4..end].try_into().unwrap_or([0; 4]),
                        ))
                    };
                    if let Ok(target) = usize::try_from(end as i64 + distance) {
                        targets.insert(target);
                    }
                }
                instructions.push((at, instruction, joined));
                joined = true;
                at = end;
            }
            None => {
                joined = false;
                at += 1;
            }
        }
    }
    let movable =
        |instruction: &Instruction| instruction.branch.is_none() && !instruction.is_syscall();
    // 범위 안으로(첫머리 말고) 들어오는 뜀이 있는가. `allowed`는 들어와도 되는 자리다.
    let entered = |start: usize, end: usize, allowed: Option<usize>| {
        (start + 1..end).any(|inside| Some(inside) != allowed && targets.contains(&inside))
    };
    let mut plan = Plan::default();
    let mut covered = 0;
    for (index, (site, instruction, joined)) in instructions.iter().enumerate() {
        if !instruction.is_syscall() {
            continue;
        }
        let site = *site;
        let previous = (index > 0 && *joined)
            .then(|| instructions[index - 1])
            .filter(|(start, previous, _)| {
                *start >= covered && movable(previous) && !previous.ends
            });
        let next = instructions
            .get(index + 1)
            .filter(|(_, next, joined)| *joined && movable(next));
        let after = site + 2;
        let mut chosen = None;
        // 1) 앞 명령 하나가 점프만큼 길다: `syscall`은 그대로 둔다.
        if let Some((start, previous, _)) = previous
            && previous.length >= JUMP
            && !entered(start, site, None)
        {
            chosen = Some(Patch {
                start,
                end: after,
                syscall: site,
                keeps_syscall: true,
            });
        }
        // 2) 뒤 명령 하나와 합쳐 점프만큼 된다.
        if chosen.is_none()
            && let Some((_, next, _)) = next
            && 2 + next.length >= JUMP
            && !entered(site, after + next.length, None)
        {
            chosen = Some(Patch {
                start: site,
                end: after + next.length,
                syscall: site,
                keeps_syscall: false,
            });
        }
        // 3) 앞 명령 하나, 모자라면 뒤 명령 하나까지 합친다.
        if chosen.is_none()
            && let Some((start, _, _)) = previous
        {
            let mut end = after;
            if end - start < JUMP
                && let Some((_, next, _)) = next
            {
                end += next.length;
            }
            if end - start >= JUMP && !entered(start, end, None) {
                chosen = Some(Patch {
                    start,
                    end,
                    syscall: site,
                    keeps_syscall: false,
                });
            }
        }
        match chosen {
            Some(patch) => {
                covered = patch.end;
                plan.patches.push(patch);
            }
            None => plan.sites.push(site),
        }
    }
    plan
}

/// `from`에 놓여 `to`로 뛰는 점프 명령. 너무 멀면 `None`.
pub fn jump(from: u64, to: u64) -> Option<[u8; JUMP]> {
    let distance = i32::try_from(to.wrapping_sub(from + JUMP as u64) as i64).ok()?;
    let mut bytes = [0xE9, 0, 0, 0, 0];
    bytes[1..].copy_from_slice(&distance.to_le_bytes());
    Some(bytes)
}

/// 명령들을 `to`로 옮겨 적는다. `rip`에서 잰 주소는 옮긴 자리에 맞게 고친다. 고칠 수 없으면 `None`.
fn relocate(code: &[u8], range: std::ops::Range<usize>, base: u64, to: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = range.start;
    while at < range.end {
        let instruction = decode(&code[at..range.end])?;
        let mut bytes = code[at..at + instruction.length].to_vec();
        if let Some(slot) = instruction.rip_displacement {
            let old = i64::from(i32::from_le_bytes(bytes[slot..slot + 4].try_into().ok()?));
            let next = base + (at + instruction.length) as u64;
            let moved = to + (out.len() + instruction.length) as u64;
            let target = next.wrapping_add(old as u64);
            let new = i32::try_from(target.wrapping_sub(moved) as i64).ok()?;
            bytes[slot..slot + 4].copy_from_slice(&new.to_le_bytes());
        }
        out.extend(bytes);
        at += instruction.length;
    }
    Some(out)
}

/// 바꿔 쓴 자리가 뛰어오는 징검돌의 기계어.
///
/// `base`는 `code`가 놓인 주소, `at`은 징검돌이 놓일 주소, `cell`은 문(시스템 콜을 받는 곳)의 주소가 적힌
/// 8바이트의 주소다. 징검돌은 덮어쓴 앞 명령을 실행하고, 돌아올 주소를 `r11`에 담아 문으로 뛴다
/// (`rcx`와 `r11`은 `syscall`이 본래 망가뜨리는 레지스터다). 문은 일을 마치면 그 주소로 돌아오고,
/// 거기서 덮어쓴 뒤 명령을 실행한 다음 본래 코드로 돌아간다. 스택은 건드리지 않는다.
pub fn thunk(code: &[u8], patch: &Patch, base: u64, at: u64, cell: u64) -> Option<Vec<u8>> {
    let mut out = relocate(code, patch.start..patch.syscall, base, at)?;
    let after = patch.syscall + 2;
    // mov r11, 돌아올 주소 (10바이트); jmp [rip + 거리] (6바이트).
    let entry_end = at + out.len() as u64 + 16;
    let resume = if after == patch.end {
        base + after as u64
    } else {
        entry_end
    };
    out.extend([0x49, 0xBB]);
    out.extend(resume.to_le_bytes());
    let distance = i32::try_from(cell.wrapping_sub(entry_end) as i64).ok()?;
    out.extend([0xFF, 0x25]);
    out.extend(distance.to_le_bytes());
    if after < patch.end {
        let tail = relocate(code, after..patch.end, base, entry_end)?;
        let ends = decode_last(&code[after..patch.end]).is_some_and(|last| last.ends);
        out.extend(tail);
        if !ends {
            let from = at + out.len() as u64;
            out.extend(jump(from, base + patch.end as u64)?);
        }
    }
    Some(out)
}

/// 이어진 명령들 가운데 마지막 것.
fn decode_last(code: &[u8]) -> Option<Instruction> {
    let mut at = 0;
    let mut last = None;
    while at < code.len() {
        let instruction = decode(&code[at..])?;
        at += instruction.length;
        last = Some(instruction);
    }
    last
}

#[cfg(test)]
mod plan_text_tests {
    use super::*;

    #[test]
    fn a_plan_survives_being_written_down() {
        let plan = Plan {
            patches: vec![
                Patch {
                    start: 10,
                    end: 17,
                    syscall: 12,
                    keeps_syscall: false,
                },
                Patch {
                    start: 40,
                    end: 45,
                    syscall: 43,
                    keeps_syscall: true,
                },
            ],
            sites: vec![43, 90],
        };
        let text = plan.to_text();
        assert_eq!(Plan::from_text(&text, 100), Some(plan));
        assert_eq!(
            Plan::from_text(&Plan::default().to_text(), 0),
            Some(Plan::default())
        );
        // 덜 적힌 것, 코드보다 큰 자리, 모르는 줄은 받지 않는다.
        assert_eq!(Plan::from_text(&text[..text.len() - 8], 100), None);
        assert_eq!(Plan::from_text(&text, 50), None);
        assert_eq!(Plan::from_text("zacosh-plan 1\nx 1\nend 0 0\n", 100), None);
        assert_eq!(Plan::from_text("", 100), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn length(bytes: &[u8]) -> Option<usize> {
        // 뒤에 다른 바이트가 이어져도 길이는 같아야 한다.
        let mut longer = bytes.to_vec();
        longer.extend_from_slice(&[0x90; 16]);
        let found = decode(&longer).map(|instruction| instruction.length);
        if found == Some(bytes.len()) {
            assert_eq!(decode(bytes).map(|i| i.length), found, "exact slice");
        }
        found
    }

    #[test]
    fn common_instructions_have_their_lengths() {
        let cases: &[&[u8]] = &[
            &[0x48, 0x89, 0xE5],                               // mov rbp, rsp
            &[0xB8, 1, 0, 0, 0],                               // mov eax, 1
            &[0x48, 0xB8, 1, 2, 3, 4, 5, 6, 7, 8],             // movabs rax, imm64
            &[0x66, 0xB8, 0x34, 0x12],                         // mov ax, 0x1234
            &[0x0F, 0x05],                                     // syscall
            &[0x64, 0x48, 0x8B, 0x04, 0x25, 0x28, 0, 0, 0],    // mov rax, fs:[0x28]
            &[0x48, 0x8D, 0x35, 1, 2, 3, 4],                   // lea rsi, [rip+x]
            &[0xE8, 1, 2, 3, 4],                               // call
            &[0x66, 0xE8, 1, 2, 3, 4],                         // call (66은 무시된다)
            &[0xEB, 0x10],                                     // jmp short
            &[0x0F, 0x84, 1, 2, 3, 4],                         // je near
            &[0xF3, 0x0F, 0x1E, 0xFA],                         // endbr64
            &[0xC5, 0xF8, 0x77],                               // vzeroupper
            &[0xC5, 0xFD, 0x6F, 0x07],                         // vmovdqa ymm0, [rdi]
            &[0xC4, 0xE3, 0x7D, 0x06, 0xC1, 0x20],             // vperm2f128
            &[0x62, 0xF1, 0x7C, 0x48, 0x10, 0x07],             // vmovups zmm0, [rdi]
            &[0xF6, 0xC1, 0x01],                               // test cl, 1
            &[0xF7, 0xD8],                                     // neg eax
            &[0xF7, 0xC7, 0, 1, 0, 0],                         // test edi, 0x100
            &[0x66, 0xF7, 0xC7, 0, 1],                         // test di, 0x100
            &[0x48, 0xC7, 0xC0, 0x3C, 0, 0, 0],                // mov rax, 60
            &[0x41, 0xFF, 0xCC],                               // dec r12d
            &[0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00],             // nop word [rax+rax]
            &[0x0F, 0x1F, 0x84, 0x00, 0, 0, 0, 0],             // nop dword [rax+rax+0]
            &[0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0, 0, 0, 0], // 긴 nop
            &[0xC8, 0x10, 0x00, 0x00],                         // enter
            &[0xA1, 1, 2, 3, 4, 5, 6, 7, 8],                   // mov eax, [moffs64]
            &[0x67, 0xA1, 1, 2, 3, 4],                         // mov eax, [moffs32]
            &[0x48, 0x8B, 0x44, 0x24, 0x08],                   // mov rax, [rsp+8]
            &[0x8B, 0x04, 0x85, 0, 0, 0, 0],                   // mov eax, [rax*4+disp32]
            &[0x66, 0x0F, 0x3A, 0x0F, 0xC1, 0x08],             // palignr
            &[0x66, 0x0F, 0x38, 0x00, 0xC1],                   // pshufb
            &[0x48, 0x81, 0xEC, 0x88, 0, 0, 0],                // sub rsp, 0x88
            &[0x48, 0x83, 0xEC, 0x18],                         // sub rsp, 0x18
            &[0xC3],                                           // ret
            &[0x0F, 0xB6, 0x07],                               // movzx eax, byte [rdi]
            &[0xF3, 0x48, 0x0F, 0xAE, 0xD0],                   // wrfsbase rax
            &[0x64, 0x8B, 0x00],                               // mov eax, fs:[rax]
            &[0x0F, 0x0B],                                     // ud2
            &[0xF0, 0x48, 0x0F, 0xB1, 0x0F],                   // lock cmpxchg [rdi], rcx
            &[0x48, 0x0F, 0xBA, 0xE0, 0x05],                   // bt rax, 5
        ];
        for case in cases {
            assert_eq!(length(case), Some(case.len()), "{case:02x?}");
        }
    }

    #[test]
    fn flags_are_reported() {
        let syscall = decode(&[0x0F, 0x05]).unwrap();
        assert!(syscall.is_syscall());
        let read = decode(&[0x64, 0x48, 0x8B, 0x04, 0x25, 0x28, 0, 0, 0]).unwrap();
        assert!(read.fs && !read.is_syscall());
        // VEX의 표 1, 명령 05는 `syscall`이 아니다.
        assert!(!decode(&[0xC5, 0xF8, 0x05, 0xC0]).is_some_and(|i| i.is_syscall()));
    }

    #[test]
    fn invalid_or_cut_bytes_are_rejected() {
        assert_eq!(decode(&[]), None);
        assert_eq!(decode(&[0x06]), None);
        assert_eq!(decode(&[0xB8, 1, 2]), None);
        assert_eq!(decode(&[0x48]), None);
        assert_eq!(decode(&[0x0F]), None);
    }

    #[test]
    fn only_real_syscalls_are_found() {
        let mut code = Vec::new();
        // mov eax, 0x050F0000: 상수 안에 0F 05가 있다.
        code.extend_from_slice(&[0xB8, 0x00, 0x00, 0x0F, 0x05]);
        code.extend_from_slice(&[0xB8, 1, 0, 0, 0]);
        let first = code.len();
        code.extend_from_slice(&[0x0F, 0x05]);
        // movabs rax, …0F 05…
        code.extend_from_slice(&[0x48, 0xB8, 0x0F, 0x05, 0x0F, 0x05, 0x0F, 0x05, 0x0F, 0x05]);
        let second = code.len();
        code.extend_from_slice(&[0x0F, 0x05, 0xC3]);
        assert_eq!(syscall_sites(&code), vec![first, second]);
    }

    #[test]
    fn neighbours_are_described_for_moving() {
        // mov rax, [rip+0x10]
        let found = decode(&[0x48, 0x8B, 0x05, 0x10, 0, 0, 0]).unwrap();
        assert_eq!(found.rip_displacement, Some(3));
        assert_eq!((found.branch, found.ends), (None, false));
        // mov rax, [rsp+8]: SIB가 있으면 rip에서 재지 않는다.
        assert_eq!(
            decode(&[0x48, 0x8B, 0x44, 0x24, 0x08])
                .unwrap()
                .rip_displacement,
            None
        );
        assert_eq!(
            decode(&[0x8B, 0x04, 0x25, 0, 0, 0, 0])
                .unwrap()
                .rip_displacement,
            None
        );
        for (bytes, branch, ends) in [
            (&[0x74u8, 0x05][..], Some(1), false),
            (&[0xEB, 0x05][..], Some(1), true),
            (&[0xE8, 0, 0, 0, 0][..], Some(4), false),
            (&[0xE9, 0, 0, 0, 0][..], Some(4), true),
            (&[0x0F, 0x87, 0, 0, 0, 0][..], Some(4), false),
            (&[0xC3][..], None, true),
            (&[0xFF, 0xE0][..], None, true),
            (&[0xFF, 0xD0][..], None, false),
            (&[0x0F, 0x0B][..], None, true),
            (&[0x90][..], None, false),
        ] {
            let found = decode(bytes).unwrap();
            assert_eq!((found.branch, found.ends), (branch, ends), "{bytes:02x?}");
        }
    }

    #[test]
    fn system_calls_are_turned_into_jumps_where_it_is_safe() {
        // mov eax, 60; syscall: 앞 명령이 넉넉하다.
        let code = [0xB8, 60, 0, 0, 0, 0x0F, 0x05, 0xC3];
        assert_eq!(
            plan(&code),
            Plan {
                patches: vec![Patch {
                    start: 0,
                    end: 7,
                    syscall: 5,
                    keeps_syscall: true
                }],
                sites: vec![],
            }
        );
        // jne +0; syscall; cmp rax, -4096; ja …: 앞은 뜀이라 못 쓰고 뒤 명령을 쓴다.
        let code = [
            0x75, 0x00, 0x0F, 0x05, 0x48, 0x3D, 0x00, 0xF0, 0xFF, 0xFF, 0x77, 0x10,
        ];
        assert_eq!(
            plan(&code).patches,
            [Patch {
                start: 2,
                end: 10,
                syscall: 2,
                keeps_syscall: false
            }]
        );
        // xor eax, eax; syscall; ret: 셋을 합쳐야 다섯 바이트다.
        let code = [0x31, 0xC0, 0x0F, 0x05, 0xC3];
        assert_eq!(
            plan(&code).patches,
            [Patch {
                start: 0,
                end: 5,
                syscall: 2,
                keeps_syscall: false
            }]
        );
        // 그 사이로 뛰어드는 곳이 있으면 건드리지 않는다: jmp +2 (syscall로); xor eax, eax; syscall; ret.
        let code = [0xEB, 0x02, 0x31, 0xC0, 0x0F, 0x05, 0xC3];
        assert_eq!(
            plan(&code),
            Plan {
                patches: vec![],
                sites: vec![4]
            }
        );
        // 이웃이 없거나 모자라면 예외로 가로챈다.
        assert_eq!(plan(&[0x0F, 0x05]).sites, [0]);
        assert_eq!(plan(&[0xC3, 0x0F, 0x05, 0xC3]).sites, [1]);
        // 잇단 syscall은 서로를 옮기지 않는다.
        assert_eq!(plan(&[0x0F, 0x05, 0x0F, 0x05, 0x90]).sites, [0, 2]);
    }

    #[test]
    fn stepping_stones_run_the_moved_instructions() {
        // mov eax, 60; syscall → 징검돌: mov eax, 60; mov r11, 되돌아갈 곳; jmp [문].
        let code = [0xB8, 60, 0, 0, 0, 0x0F, 0x05, 0xC3];
        let patch = plan(&code).patches[0];
        let (base, at, cell) = (0x40_0000u64, 0x3F_0010u64, 0x3F_0000u64);
        let stone = thunk(&code, &patch, base, at, cell).unwrap();
        let mut expected = vec![0xB8, 60, 0, 0, 0, 0x49, 0xBB];
        expected.extend((base + 7).to_le_bytes());
        expected.extend([0xFF, 0x25]);
        expected.extend((cell.wrapping_sub(at + 21) as i32).to_le_bytes());
        assert_eq!(stone, expected);

        // syscall; mov rax, [rip+0x100]: 뒤 명령의 주소를 옮긴 자리에 맞게 고치고 본래 코드로 돌아간다.
        let code = [0x0F, 0x05, 0x48, 0x8B, 0x05, 0x00, 0x01, 0x00, 0x00, 0x90];
        let patch = plan(&code).patches[0];
        assert_eq!((patch.start, patch.end), (0, 9));
        let stone = thunk(&code, &patch, base, at, cell).unwrap();
        assert_eq!(&stone[..2], [0x49, 0xBB]);
        assert_eq!(stone[2..10], (at + 16).to_le_bytes());
        assert_eq!(&stone[16..19], [0x48, 0x8B, 0x05]);
        let target = base + 9 + 0x100;
        let moved = i64::from(i32::from_le_bytes(stone[19..23].try_into().unwrap()));
        assert_eq!((at + 23).wrapping_add(moved as u64), target);
        assert_eq!(stone[23], 0xE9);
        let back = i64::from(i32::from_le_bytes(stone[24..28].try_into().unwrap()));
        assert_eq!((at + 28).wrapping_add(back as u64), base + 9);

        // syscall; ret (앞에 xor): 옮긴 ret으로 끝나므로 돌아가는 점프가 없다.
        let code = [0x31, 0xC0, 0x0F, 0x05, 0xC3];
        let patch = plan(&code).patches[0];
        let stone = thunk(&code, &patch, base, at, cell).unwrap();
        assert_eq!(&stone[..2], [0x31, 0xC0]);
        assert_eq!(stone.last(), Some(&0xC3));
        assert_eq!(stone.len(), 2 + 16 + 1);
        // 너무 멀면 만들지 못한다.
        assert_eq!(thunk(&code, &patch, base, at, cell + (1 << 40)), None);
        assert_eq!(jump(0x1000, 0x1005), Some([0xE9, 0, 0, 0, 0]));
        assert_eq!(jump(0x1000, 0x1_0000_0000_0000), None);
    }
}
