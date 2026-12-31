//! 돌고 있는 Linux 프로세스들의 명부: 부모, 프로세스 그룹, 세션, 제어 터미널.
//!
//! Windows는 이런 것을 모르므로 함께 보는 메모리에 적어 둔다. 신호를 그룹에 보내고, 터미널의 앞쪽 작업을 정하고, 그룹이
//! 고아인지 보는 일이 모두 여기를 본다. 갑자기 죽은 프로세스의 줄은 번호와 태어난 때로 가려낸다.

use std::sync::OnceLock;

use zacosh_win32::shared::{Block, Grip};
use zacosh_win32::{jobstate, process};

use crate::domain::port::{CONSOLE, Courier, Member};

const MOST: usize = 2048;
/// 머리말: 쓰인 줄의 수.
const HEADER: usize = 16;
const ROW: usize = 48;
const SIZE: usize = HEADER + MOST * ROW;

const SIGHUP: u32 = 1;
const SIGKILL: u32 = 9;
const SIGCONT: u32 = 18;

/// 명부의 한 줄.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Row {
    member: Member,
    /// 끝났지만 부모가 아직 거두지 않았다.
    gone: bool,
    /// 프로세스가 태어난 때. 번호는 다시 쓰인다.
    born: u64,
    /// 멈춰 있는 동안 온 신호들.
    pending: u64,
}

impl Row {
    fn encode(&self) -> [u8; ROW] {
        let member = &self.member;
        let mut bytes = [0; ROW];
        for (index, word) in [
            member.process,
            member.known_as,
            member.parent,
            member.group,
            member.session,
            member.terminal,
            member.user,
            u32::from(self.gone),
        ]
        .iter()
        .enumerate()
        {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes[32..40].copy_from_slice(&self.born.to_le_bytes());
        bytes[40..].copy_from_slice(&self.pending.to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Self {
        let word = |index: usize| {
            let at = index * 4;
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        Self {
            member: Member {
                process: word(0),
                known_as: word(1),
                parent: word(2),
                group: word(3),
                session: word(4),
                terminal: word(5),
                user: word(6),
            },
            gone: word(7) != 0,
            born: u64::from(word(8)) | u64::from(word(9)) << 32,
            pending: u64::from(word(10)) | u64::from(word(11)) << 32,
        }
    }

    fn is(&self, id: u32) -> bool {
        self.member.process == id || self.member.known_as == id
    }

    /// 적힌 프로세스가 지금도 그 프로세스인가.
    fn is_alive(&self) -> bool {
        process::created(self.member.process) == Some(self.born)
            && process::is_running(self.member.process)
    }
}

fn block() -> Option<&'static Block> {
    static BLOCK: OnceLock<Option<Block>> = OnceLock::new();
    BLOCK
        .get_or_init(|| Block::create("roster", SIZE).ok().map(|(block, _)| block))
        .as_ref()
}

fn load(grip: &Grip<'_>) -> Vec<Row> {
    let mut count = [0; 4];
    grip.read(0, &mut count);
    let count = (u32::from_le_bytes(count) as usize).min(MOST);
    let mut bytes = vec![0; count * ROW];
    grip.read(HEADER, &mut bytes);
    bytes
        .as_chunks::<ROW>()
        .0
        .iter()
        .map(|row| Row::decode(row))
        .collect()
}

fn store(grip: &Grip<'_>, rows: &[Row]) {
    let rows = &rows[..rows.len().min(MOST)];
    let bytes: Vec<u8> = rows.iter().flat_map(Row::encode).collect();
    grip.write(HEADER, &bytes);
    grip.write(0, &(rows.len() as u32).to_le_bytes());
}

fn rows() -> Vec<Row> {
    block()
        .and_then(|block| block.hold().ok())
        .map(|grip| load(&grip))
        .unwrap_or_default()
}

/// 명부를 쥐고 고친다.
fn edit<T>(work: impl FnOnce(&mut Vec<Row>) -> T) -> Option<T> {
    let grip = block()?.hold().ok()?;
    let mut rows = load(&grip);
    let before = rows.clone();
    let result = work(&mut rows);
    if rows != before {
        store(&grip, &rows);
    }
    Some(result)
}

/// 이 프로세스를 적는다. `execve`로 자리를 이은 것이면 그 줄을 이어받는다: 그사이 부모가 그룹을 옮겼을 수 있다.
pub(super) fn join(mut member: Member) -> Member {
    let born = process::created(member.process).unwrap_or(0);
    edit(|rows| {
        // `execve`로 프로세스가 바뀌는 사이에 온 신호는 새 프로세스가 받는다.
        let mut pending = 0;
        let before = rows.iter().position(|row| {
            row.member.known_as == member.known_as && row.member.process != member.process
        });
        if let Some(at) = before {
            let row = rows.remove(at);
            if !row.gone && row.is_alive() {
                member.group = row.member.group;
                member.session = row.member.session;
                member.terminal = row.member.terminal;
                pending = row.pending;
            }
        }
        // 같은 번호를 쓰던 옛 프로세스의 줄.
        rows.retain(|row| !row.is(member.process));
        if rows.len() >= 64 {
            // 갑자기 죽었고 거둘 부모도 없는 것들을 치운다.
            let crowded = rows.len() >= MOST / 2;
            let alive: Vec<bool> = rows.iter().map(Row::is_alive).collect();
            let parents: Vec<u32> = rows
                .iter()
                .zip(&alive)
                .filter(|(_, alive)| **alive)
                .flat_map(|(row, _)| [row.member.process, row.member.known_as])
                .collect();
            let mut alive = alive.into_iter();
            rows.retain(|row| {
                alive.next().unwrap_or(false) || !crowded && parents.contains(&row.member.parent)
            });
        }
        rows.push(Row {
            member,
            gone: false,
            born,
            pending,
        });
    });
    member
}

pub(super) fn member(id: u32) -> Option<Member> {
    rows()
        .iter()
        .find(|row| !row.gone && row.is(id))
        .map(|row| row.member)
}

pub(super) fn change(id: u32, work: &mut dyn FnMut(&mut Member)) {
    edit(|rows| {
        if let Some(row) = rows.iter_mut().find(|row| !row.gone && row.is(id)) {
            work(&mut row.member);
        }
    });
}

/// 그룹 `group`에 든 것의 세션. 끝났지만 거두지 않은 것도 센다: 그동안은 그룹이 남아 있다.
pub(super) fn session_of(group: u32) -> Option<u32> {
    rows()
        .iter()
        .find(|row| row.member.group == group && (row.gone || row.is_alive()))
        .map(|row| row.member.session)
}

/// 부모가 자식을 거뒀다.
pub(super) fn bury(id: u32) {
    edit(|rows| rows.retain(|row| row.member.known_as != id));
}

/// 그룹 안의 누군가의 부모가 같은 세션의 다른 그룹에 있는가. 아니면 고아다: 멈춰도 다시 돌릴 이가 없다.
fn is_tended(rows: &[Row], group: u32) -> bool {
    rows.iter()
        .filter(|row| !row.gone && row.member.group == group)
        .any(|row| {
            rows.iter().any(|other| {
                !other.gone
                    && other.is(row.member.parent)
                    && other.member.session == row.member.session
                    && other.member.group != group
                    && other.is_alive()
            })
        })
}

/// 터미널이 낸 신호로 `id`가 멈춰도 되는가: 다시 돌릴 이가 있는가.
pub(super) fn may_stop(id: u32) -> bool {
    let rows = rows();
    match rows.iter().find(|row| !row.gone && row.is(id)) {
        Some(row) => {
            is_tended(&rows, row.member.group)
                || row.member.terminal == CONSOLE && jobstate::foreground().is_some()
        }
        None => jobstate::foreground().is_some(),
    }
}

/// 끝난다. 이것이 끝나 고아가 된 그룹에 멈춘 것이 있으면 `SIGHUP`과 `SIGCONT`를 보낸다.
pub(super) fn depart(id: u32) {
    let left = edit(|rows| {
        let at = rows
            .iter()
            .position(|row| !row.gone && row.member.process == id)?;
        rows[at].gone = true;
        let (own, known_as) = (rows[at].member, rows[at].member.known_as);
        let mut groups: Vec<u32> = rows
            .iter()
            .filter(|row| {
                !row.gone
                    && (row.member.parent == id || row.member.parent == known_as)
                    && row.member.session == own.session
                    && row.member.group != own.group
            })
            .map(|row| row.member.group)
            .collect();
        groups.sort_unstable();
        groups.dedup();
        groups.retain(|group| !is_tended(rows, *group));
        Some((groups, rows.clone()))
    });
    let Some(Some((groups, rows))) = left else {
        return;
    };
    for group in groups {
        let stopped = rows.iter().any(|row| {
            row.member.group == group && jobstate::stopped(row.member.known_as).is_some()
        });
        if stopped {
            signal_group(group, SIGHUP, 0);
            signal_group(group, SIGCONT, 0);
        }
    }
}

fn send(row: &Row, signal: u32) -> bool {
    let courier = super::windows_host::Mailman;
    let known_as = row.member.known_as;
    let wakes = matches!(signal, SIGCONT | SIGKILL);
    // 멈춘 프로세스는 편지를 읽지 못한다. 명부에 적어 두면 다시 돌 때 하던 일보다 먼저 본다.
    let leave = || {
        if jobstate::stopped(known_as).is_none() {
            return false;
        }
        if !(1..=64).contains(&signal) {
            return true;
        }
        let mark = 1 << (signal - 1);
        // 다시 돌리는 신호와 멈추는 신호는 서로 와 있던 상대를 지운다.
        let opposite: u64 = match signal {
            SIGCONT => 0b1111 << 18,
            19..=22 => 1 << (SIGCONT - 1),
            _ => 0,
        };
        edit(|rows| {
            for other in rows.iter_mut().filter(|other| other.is(known_as)) {
                other.pending = other.pending & !opposite | mark;
            }
        });
        if wakes {
            jobstate::continue_tree(known_as);
            // 스스로 멈춘 프로세스는 깨면서 꺼내 간다. 밖에서 멈춘 것은 꺼낼 때를 모르므로 알려 준다.
            let _ = courier.signal(row.member.process, 0)
                || known_as != row.member.process && courier.signal(known_as, 0);
            return true;
        }
        if jobstate::stopped(known_as).is_some() {
            return true;
        }
        // 적는 사이에 다른 쪽이 다시 돌렸다. 이미 꺼내 갔으면 됐고, 아니면 거두어 편지로 보낸다.
        let left = edit(|rows| {
            let mut left = false;
            for other in rows.iter_mut().filter(|other| other.is(known_as)) {
                left |= other.pending & mark != 0;
                other.pending &= !mark;
            }
            left
        });
        left != Some(true)
    };
    if leave() {
        return true;
    }
    let sent = courier.signal(row.member.process, signal)
        || known_as != row.member.process && courier.signal(known_as, signal);
    // 보내는 사이에 스스로 멈췄을 수 있다.
    if wakes {
        leave();
    }
    sent
}

/// 멈춰 있는 동안 온 신호들을 꺼낸다.
pub(super) fn take_pending(id: u32) -> u64 {
    edit(|rows| {
        rows.iter_mut()
            .find(|row| row.is(id))
            .map_or(0, |row| std::mem::take(&mut row.pending))
    })
    .unwrap_or(0)
}

/// 돌고 있는(멈춰 있지 않은) 프로세스들의 번호.
pub(super) fn running() -> Vec<u32> {
    rows()
        .iter()
        .filter(|row| {
            !row.gone && row.is_alive() && jobstate::stopped(row.member.known_as).is_none()
        })
        .map(|row| row.member.process)
        .collect()
}

/// 한 프로세스에게.
pub(super) fn signal(id: u32, signal: u32) -> bool {
    rows()
        .iter()
        .find(|row| !row.gone && row.is(id))
        .is_some_and(|row| send(row, signal))
}

/// 그룹의 모두에게(`except`는 빼고). 받은 것이 있으면 `true`다.
pub(super) fn signal_group(group: u32, signal: u32, except: u32) -> bool {
    if group == 0 {
        return false;
    }
    let rows = rows();
    let of_group = |row: &&Row| !row.gone && row.member.group == group;
    let mut found = false;
    for row in rows.iter().filter(of_group) {
        if row.member.process == except || !row.is_alive() {
            continue;
        }
        found = true;
        // 멈추는 프로세스는 제가 띄운 것들도 함께 멈춘다. 그것들에게 따로 보내면 다시 돌 때 또 멈춘다.
        let follows = (19..=22).contains(&signal)
            && rows
                .iter()
                .filter(of_group)
                .any(|other| other.is(row.member.parent));
        if !follows {
            send(row, signal);
        }
    }
    found
}

/// 세션이 터미널을 잃었다.
pub(super) fn forget_terminal(session: u32, terminal: u32) {
    edit(|rows| {
        for row in rows.iter_mut() {
            if row.member.session == session && row.member.terminal == terminal {
                row.member.terminal = 0;
            }
        }
    });
}

/// 명부를 쥔 채로 `work`를 한다: 명부를 쥔 프로세스가 멈춰 세워지는 일이 없게 한다.
pub(super) fn quietly(work: impl FnOnce()) {
    let _grip = block().and_then(|block| block.hold().ok());
    work();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_that_come_during_exec_reach_the_new_process() {
        let old = process::own_id();
        // 있을 수 없는 번호(4의 배수가 아니다)라 다른 프로세스와 겹치지 않는다.
        let new = 0x7fff_fff1;
        let member = |process| Member {
            process,
            known_as: old,
            ..Member::default()
        };
        join(member(old));
        edit(|rows| {
            for row in rows.iter_mut().filter(|row| row.is(old)) {
                row.pending = 1 << 14;
            }
        });
        join(member(new));
        assert_eq!(take_pending(new), 1 << 14);
        assert_eq!(take_pending(new), 0);
        edit(|rows| rows.retain(|row| !row.is(old)));
    }

    #[test]
    fn a_row_survives_being_written_down() {
        let row = Row {
            member: Member {
                process: 1,
                known_as: 2,
                parent: 3,
                group: 4,
                session: 5,
                terminal: CONSOLE,
                user: 1000,
            },
            gone: true,
            born: 0x1234_5678_9abc_def0,
            pending: 0x8000_0001_0000_0100,
        };
        assert_eq!(Row::decode(&row.encode()), row);
    }

    #[test]
    fn a_group_is_tended_by_a_parent_in_the_session() {
        let own = std::process::id();
        let born = process::created(own).unwrap();
        let row = |process, parent, group, session| Row {
            member: Member {
                process,
                known_as: process,
                parent,
                group,
                session,
                ..Member::default()
            },
            gone: false,
            born,
            pending: 0,
        };
        let shell = row(own, 1, own, own);
        assert!(is_tended(&[shell, row(8, own, 8, own)], 8));
        assert!(!is_tended(&[shell, row(8, own, 8, 8)], 8));
        assert!(!is_tended(&[shell, row(8, own, own, own)], own));
        assert!(!is_tended(&[row(8, own, 8, own)], 8));
    }
}
