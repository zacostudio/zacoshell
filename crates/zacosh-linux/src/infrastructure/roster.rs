//! 돌고 있는 Linux 프로세스들의 명부: 부모, 프로세스 그룹, 세션, 제어 터미널.
//!
//! Windows는 이런 것을 모르므로 함께 보는 메모리에 적어 둔다. 신호를 그룹에 보내고, 터미널의 앞쪽 작업을 정하고, 그룹이
//! 고아인지 보는 일이 모두 여기를 본다. 갑자기 죽은 프로세스의 줄은 번호와 태어난 때로 가려낸다.

use std::sync::OnceLock;

use zacosh_win32::shared::{Block, Grip, scope};
use zacosh_win32::system::{self, Verdict};
use zacosh_win32::{jobstate, process};

use crate::domain::errno::Errno;
use crate::domain::port::{CONSOLE, Courier, Member};
use crate::domain::signals::{Info, bit};

const MOST: usize = 2048;
/// 머리말: 쓰인 줄의 수.
const HEADER: usize = 16;
const ROW: usize = 96;
/// 멈춘 프로세스에게 온 신호들에 딸린 정보. 줄마다: 받을 이, 신호, 정보, 0.
const NOTES: usize = HEADER + MOST * ROW;
const NOTE: usize = 32;
const MOST_NOTES: usize = 1024;
const SIZE: usize = NOTES + MOST_NOTES * NOTE;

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
    /// 고아가 된 자손을 거두겠다고 했다 (`PR_SET_CHILD_SUBREAPER`).
    reaper: bool,
    /// 부모가 먼저 끝나 다른 프로세스가 거두게 되었다.
    orphan: bool,
    /// 새 부모가 가져갈, 이 프로세스의 핸들 (그 부모의 프로세스 안에서의 값). 없으면 0이다.
    handle: u64,
    /// 끝나면서 적은 CPU 시간: 저와 거둔 자식들이 쓴 것 (사용자, 커널). 100나노초.
    usage: (u64, u64),
    /// 스스로 지은 짧은 이름 (`PR_SET_NAME`). 없으면 모두 0이다.
    name: [u8; 16],
    /// 어느 루트 폴더의 것인가 ([`scope`]). 루트 폴더마다 다른 컴퓨터이므로 다른 것의 줄은 없는 것으로 본다.
    root: u64,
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
            u32::from(self.gone) | u32::from(self.reaper) << 1 | u32::from(self.orphan) << 2,
        ]
        .iter()
        .enumerate()
        {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes[32..40].copy_from_slice(&self.born.to_le_bytes());
        for (index, word) in [self.pending, self.handle, self.usage.0, self.usage.1]
            .iter()
            .enumerate()
        {
            let at = 40 + index * 8;
            bytes[at..at + 8].copy_from_slice(&word.to_le_bytes());
        }
        bytes[72..88].copy_from_slice(&self.name);
        bytes[88..].copy_from_slice(&self.root.to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Self {
        let word = |index: usize| {
            let at = index * 4;
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let long = |index: usize| u64::from(word(index)) | u64::from(word(index + 1)) << 32;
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
            gone: word(7) & 1 != 0,
            reaper: word(7) & 2 != 0,
            orphan: word(7) & 4 != 0,
            born: long(8),
            pending: long(10),
            handle: long(12),
            usage: (long(14), long(16)),
            name: std::array::from_fn(|index| bytes[72 + index]),
            root: long(22),
        }
    }

    /// 이 프로세스와 같은 루트 폴더의 것인가.
    fn is_near(&self) -> bool {
        self.root == scope()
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

/// 덩이의 이름. 줄의 꼴을 바꾸면 끝의 수를 올린다: 판이 다른 쉘이 함께 돌 때 서로의 줄을 잘못 읽지 않게 한다.
///
/// 명부는 모든 루트 폴더가 함께 쓴다. 다른 루트의 Linux 프로세스도 Windows의 프로세스로는 보이므로, 그것을 알아보고 가리려면
/// ([`strangers`]) 적혀 있어야 한다. 그 밖의 일은 모두 [`rows`]와 [`edit`]이 골라 준 이 루트의 줄만 본다.
const NAME: &str = "roster-4";

fn block() -> Option<&'static Block> {
    static BLOCK: OnceLock<Option<Block>> = OnceLock::new();
    BLOCK
        .get_or_init(|| Block::everywhere(NAME, SIZE).ok().map(|(block, _)| block))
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

/// 이 루트의 줄들.
fn rows() -> Vec<Row> {
    let mut rows = all_rows();
    rows.retain(Row::is_near);
    rows
}

/// 모든 루트의 줄들.
fn all_rows() -> Vec<Row> {
    block()
        .and_then(|block| block.hold().ok())
        .map(|grip| load(&grip))
        .unwrap_or_default()
}

/// 정보들의 자리를 차례로 본다. `work`가 참이면 거기서 멈춘다.
fn each_note(grip: &Grip<'_>, mut work: impl FnMut(usize, &[u8; NOTE]) -> bool) {
    for index in 0..MOST_NOTES {
        let at = NOTES + index * NOTE;
        let mut note = [0; NOTE];
        grip.read(at, &mut note);
        if work(at, &note) {
            return;
        }
    }
}

fn note_head(note: &[u8; NOTE]) -> (u32, u32) {
    let word = |at: usize| u32::from_le_bytes([note[at], note[at + 1], note[at + 2], note[at + 3]]);
    (word(0), word(4))
}

/// 멈춘 프로세스 `known_as`에게 온 신호의 정보를 적어 둔다. 자리가 없으면 정보 없이 신호만 남는다.
fn leave_note(known_as: u32, signal: u32, info: &Info) {
    let Some(grip) = block().and_then(|block| block.hold().ok()) else {
        return;
    };
    each_note(&grip, |at, note| {
        let free = note_head(note).0 == 0;
        if free {
            let mut bytes = [0; NOTE];
            bytes[..4].copy_from_slice(&known_as.to_le_bytes());
            bytes[4..8].copy_from_slice(&signal.to_le_bytes());
            bytes[8..8 + Info::SIZE].copy_from_slice(&info.encode());
            // 뒤에 온 것이 앞에 놓일 수 있으므로 온 차례를 함께 적는다.
            let mut turn = [0; 4];
            grip.read(8, &mut turn);
            let turn = u32::from_le_bytes(turn).wrapping_add(1);
            grip.write(8, &turn.to_le_bytes());
            bytes[28..].copy_from_slice(&turn.to_le_bytes());
            grip.write(at, &bytes);
        }
        free
    });
}

/// 프로세스 `known_as`에게 남긴 정보를 온 차례대로 꺼낸다.
fn take_notes(known_as: u32) -> Vec<(u32, Info)> {
    let Some(grip) = block().and_then(|block| block.hold().ok()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    each_note(&grip, |at, note| {
        let (whose, signal) = note_head(note);
        if whose == known_as {
            let turn = u32::from_le_bytes([note[28], note[29], note[30], note[31]]);
            found.extend(Info::decode(&note[8..]).map(|info| (turn, signal, info)));
            grip.write(at, &[0; NOTE]);
        }
        false
    });
    found.sort_by_key(|(turn, ..)| *turn);
    found
        .into_iter()
        .map(|(_, signal, info)| (signal, info))
        .collect()
}

/// 명부를 쥐고 이 루트의 줄들을 고친다.
fn edit<T>(work: impl FnOnce(&mut Vec<Row>) -> T) -> Option<T> {
    let grip = block()?.hold().ok()?;
    let (mut rows, others): (Vec<Row>, Vec<Row>) = load(&grip).into_iter().partition(Row::is_near);
    let before = rows.clone();
    let result = work(&mut rows);
    if rows != before {
        rows.extend(others);
        store(&grip, &rows);
    }
    Some(result)
}

/// 명부를 쥐고 모든 루트의 줄들을 고친다.
fn edit_all<T>(work: impl FnOnce(&mut Vec<Row>) -> T) -> Option<T> {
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
    // 갑자기 죽은 것의 줄은 어느 루트의 것이든 치운다. 물려받는 것은 이 루트의 줄에서만이다.
    edit_all(|rows| {
        // `execve`로 프로세스가 바뀌는 사이에 온 신호는 새 프로세스가 받는다.
        let (mut pending, mut reaper, mut orphan) = (0, false, false);
        let before = rows.iter().position(|row| {
            row.member.known_as == member.known_as && row.member.process != member.process
        });
        if let Some(at) = before {
            let row = rows.remove(at);
            if !row.gone && row.is_near() && row.is_alive() {
                member.group = row.member.group;
                member.session = row.member.session;
                member.terminal = row.member.terminal;
                // 그사이 부모가 끝났을 수도 있다.
                member.parent = row.member.parent;
                (pending, reaper, orphan) = (row.pending, row.reaper, row.orphan);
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
        // `fork`로 태어났으면 부모의 이름을 물려받는다. `execve`를 하면 지어 둔 이름은 없어진다.
        let name = rows
            .iter()
            .find(|row| before.is_none() && !row.gone && row.is_near() && row.is(member.parent))
            .map_or([0; 16], |row| row.name);
        rows.push(Row {
            member,
            name,
            born,
            pending,
            reaper,
            orphan,
            root: scope(),
            ..Row::default()
        });
    });
    member
}

/// 다른 루트 폴더에서 돌고 있는 Linux 프로세스들의 번호. `id`가 있으면 그것만 본다.
pub(super) fn strangers(id: Option<u32>) -> Vec<u32> {
    all_rows()
        .iter()
        .filter(|row| !row.gone && !row.is_near())
        .filter(|row| id.is_none_or(|id| row.is(id)) && row.is_alive())
        .flat_map(|row| [row.member.process, row.member.known_as])
        .collect()
}

/// 사용자 `user`가 프로세스 `id`에 신호를 보내도 되는가: 쉘의 `kill`과 도구가 쓰는, [`Member::may_signal`]과 같은 규칙. 명부에 없는
/// 것은 그 프로세스가 내건 것([`system::publish`])을 보고, 그것도 없으면(Windows 프로그램, 옛 판의 쉘) 막지 않는다.
pub(super) fn judge(user: u32, id: u32, signal: u32) -> Verdict {
    let me = Member {
        user,
        ..Member::default()
    };
    weigh(&me, id, signal)
}

pub(super) fn weigh(me: &Member, id: u32, signal: u32) -> Verdict {
    let rows = all_rows();
    let mut found = rows
        .iter()
        .filter(|row| !row.gone && row.is(id) && row.is_alive());
    let (user, session) = match found.clone().find(|row| row.is_near()) {
        Some(row) => (row.member.user, row.member.session),
        None if found.next().is_some() => return Verdict::Absent,
        None => match system::published(id) {
            Some((_, root)) if root != scope() => return Verdict::Absent,
            // 세션은 적지 않으므로, 저 혼자인 세션으로 본다.
            Some((user, _)) => (user, id),
            None => return Verdict::Allowed,
        },
    };
    let target = Member {
        user,
        session,
        ..Member::default()
    };
    if me.may_signal(&target, signal) {
        Verdict::Allowed
    } else {
        Verdict::Denied
    }
}

pub(super) fn member(id: u32) -> Option<Member> {
    rows()
        .iter()
        .find(|row| !row.gone && row.is(id))
        .map(|row| row.member)
}

/// 프로세스 `id`의 짧은 이름을 짓는다.
pub(super) fn rename(id: u32, name: [u8; 16]) {
    edit(|rows| {
        if let Some(row) = rows.iter_mut().find(|row| !row.gone && row.is(id)) {
            row.name = name;
        }
    });
}

/// 스스로 지은 이름이 있는 프로세스들.
pub(super) fn names() -> Vec<(u32, String)> {
    rows()
        .iter()
        .filter(|row| !row.gone && row.name[0] != 0)
        .map(|row| {
            let length = row.name.iter().position(|byte| *byte == 0).unwrap_or(16);
            let name = String::from_utf8_lossy(&row.name[..length]).into_owned();
            (row.member.known_as, name)
        })
        .collect()
}

/// [`member`]이되, 적힌 프로세스가 지금도 그 프로세스일 때만.
pub(super) fn living(id: u32) -> Option<Member> {
    rows()
        .iter()
        .find(|row| !row.gone && row.is(id) && row.is_alive())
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
    let noted = edit(|rows| {
        let mut noted = false;
        rows.retain(|row| {
            let kept = row.member.known_as != id;
            noted |= !kept && row.pending != 0;
            kept
        });
        noted
    });
    // 받지 못하고 끝난 신호의 정보를 치운다.
    if noted == Some(true) {
        take_notes(id);
    }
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

/// 부모가 거두기 전의 자식까지, 그 프로세스가 든 그룹.
pub(super) fn group_of(known_as: u32) -> Option<u32> {
    rows()
        .iter()
        .find(|row| row.member.known_as == known_as)
        .map(|row| row.member.group)
}

/// 끝난 자식이 적어 둔 CPU 시간.
pub(super) fn usage_of(known_as: u32) -> Option<(u64, u64)> {
    rows()
        .iter()
        .find(|row| row.gone && row.member.known_as == known_as)
        .map(|row| row.usage)
}

/// 프로세스 `at`(줄의 자리)의 자식들을 거둘 이: 자손을 거두겠다고 한 가장 가까운 조상. 없으면 `None`이고, 그때는
/// 1번(`init`)이 거둔다.
fn heir(rows: &[Row], at: usize) -> Option<usize> {
    let mut parent = rows[at].member.parent;
    // 적힌 것이 어긋나 돌고 돌지 않게 한다.
    for _ in 0..rows.len() {
        let above = rows.iter().position(|row| !row.gone && row.is(parent))?;
        if rows[above].reaper && above != at && rows[above].is_alive() {
            return Some(above);
        }
        parent = rows[above].member.parent;
    }
    None
}

/// 프로세스 `at`의 자식들에게 새 부모를 정해 준다. 1번이 맡은, 이미 끝난 것은 바로 거둔다. 새 부모가 있으면 그 번호다.
fn hand_on(rows: &mut Vec<Row>, at: usize) -> Option<u32> {
    let (id, known_as) = (rows[at].member.process, rows[at].member.known_as);
    let heir = heir(rows, at).map(|at| rows[at].member);
    let mut any = false;
    for row in rows
        .iter_mut()
        .filter(|row| row.member.parent == id || row.member.parent == known_as)
    {
        any = true;
        row.member.parent = heir.map_or(1, |heir| heir.known_as);
        row.orphan = true;
    }
    if heir.is_none() {
        rows.retain(|row| !(row.gone && row.orphan && row.member.parent == 1));
    }
    heir.filter(|_| any).map(|heir| heir.process)
}

/// `id`가 끝나면 그 자식들을 거둘 프로세스.
pub(super) fn heir_of(id: u32) -> Option<u32> {
    let rows = rows();
    let at = rows.iter().position(|row| !row.gone && row.is(id))?;
    heir(&rows, at).map(|at| rows[at].member.process)
}

/// 거둘 이에게 넘긴 자식들의 핸들을 적는다.
pub(super) fn leave_handles(handles: &[(u32, u64)]) {
    edit(|rows| {
        for (known_as, handle) in handles {
            if let Some(row) = rows.iter_mut().find(|row| row.member.known_as == *known_as) {
                row.handle = *handle;
            }
        }
    });
}

/// 자손을 거두는 프로세스 `id`에게 새로 온 자식들: 번호와 핸들.
pub(super) fn take_orphans(id: u32) -> Vec<(u32, u64)> {
    settle();
    edit(|rows| {
        let known_as = rows
            .iter()
            .find(|row| !row.gone && row.is(id))
            .map_or(id, |row| row.member.known_as);
        rows.iter_mut()
            .filter(|row| row.orphan && row.member.parent == known_as)
            .map(|row| {
                row.orphan = false;
                (row.member.known_as, std::mem::take(&mut row.handle))
            })
            .collect()
    })
    .unwrap_or_default()
}

/// 물러난다는 말 없이 죽은 프로세스(작업 관리자가 끝낸 것)를 끝난 것으로 적고, 그 자식들에게 새 부모를 정해 준다.
pub(super) fn settle() {
    let heirs = edit(|rows| {
        let dead: Vec<u32> = rows
            .iter()
            .filter(|row| !row.gone && !row.is_alive())
            .map(|row| row.member.process)
            .collect();
        let mut heirs = Vec::new();
        for id in dead {
            let Some(at) = rows
                .iter()
                .position(|row| !row.gone && row.member.process == id)
            else {
                continue;
            };
            // `execve`로 자리를 물려주는 사이에는 다음 프로그램이 곧 이 줄을 이어받는다.
            if process::is_running(rows[at].member.known_as) {
                continue;
            }
            rows[at].gone = true;
            heirs.extend(hand_on(rows, at));
        }
        heirs
    });
    for heir in heirs.unwrap_or_default() {
        let _ = super::windows_host::Mailman.signal(heir, 0);
    }
}

/// 지금의 부모. 적힌 부모가 없어졌으면 새로 정한다.
pub(super) fn parent_of(id: u32) -> Option<u32> {
    let find = || {
        let rows = rows();
        let row = *rows.iter().find(|row| !row.gone && row.is(id))?;
        let parent = rows
            .iter()
            .find(|other| !other.gone && other.is(row.member.parent));
        Some((row, parent.copied()))
    };
    let (row, parent) = find()?;
    match parent {
        Some(parent) if !parent.is_alive() => {
            settle();
            find().map(|(row, _)| row.member.parent)
        }
        // 쉘처럼 명부에 없는 부모다. 그것이 끝났거나 번호를 다른 프로세스가 쓰고 있으면 고아다.
        None if row.member.parent != 1
            && process::created(row.member.parent).is_none_or(|born| born > row.born) =>
        {
            edit(|rows| {
                for row in rows.iter_mut().filter(|row| row.is(id)) {
                    row.member.parent = 1;
                }
            });
            Some(1)
        }
        _ => Some(row.member.parent),
    }
}

/// 고아가 된 자손을 거둘 것인가를 정한다. `None`이면 묻기만 한다.
pub(super) fn reaps(id: u32, wanted: Option<bool>) -> bool {
    edit(|rows| {
        rows.iter_mut()
            .find(|row| !row.gone && row.is(id))
            .is_some_and(|row| {
                row.reaper = wanted.unwrap_or(row.reaper);
                row.reaper
            })
    })
    .unwrap_or(false)
}

/// `id`가 띄운 것들과 그것들이 띄운 것들 가운데 돌고 있는 것.
pub(super) fn below(id: u32) -> Vec<u32> {
    let rows = rows();
    let mut found: Vec<&Row> = rows.iter().filter(|row| !row.gone && row.is(id)).collect();
    let mut at = 0;
    while at < found.len() {
        let above = found[at];
        for row in rows
            .iter()
            .filter(|row| !row.gone && above.is(row.member.parent))
        {
            if found.iter().all(|other| !std::ptr::eq(*other, row)) {
                found.push(row);
            }
        }
        at += 1;
    }
    found
        .iter()
        .skip(1)
        .filter(|row| row.is_alive() && jobstate::stopped(row.member.known_as).is_none())
        .map(|row| row.member.process)
        .collect()
}

/// 돌고 있는 Linux 프로세스들.
pub(super) fn members() -> Vec<Member> {
    rows()
        .iter()
        .filter(|row| !row.gone)
        .map(|row| row.member)
        .collect()
}

/// 끝난다. `usage`는 저와 거둔 자식들이 쓴 CPU 시간이다. 이것이 끝나 고아가 된 그룹에 멈춘 것이 있으면 `SIGHUP`과 `SIGCONT`를 보낸다.
pub(super) fn depart(id: u32, usage: (u64, u64)) {
    let left = edit(|rows| {
        let at = rows
            .iter()
            .position(|row| !row.gone && row.member.process == id)?;
        rows[at].gone = true;
        rows[at].usage = usage;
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
        let heir = hand_on(rows, at);
        groups.retain(|group| !is_tended(rows, *group));
        // 1번이 부모면 거둘 이를 기다릴 것 없이 사라진다.
        rows.retain(|row| !(row.orphan && row.member.parent == 1 && row.member.process == id));
        Some((groups, rows.clone(), heir))
    });
    let Some(Some((groups, rows, heir))) = left else {
        return;
    };
    if let Some(heir) = heir {
        // 맡은 자식들이 있으니 보라는 알림.
        let _ = super::windows_host::Mailman.signal(heir, 0);
    }
    for group in groups {
        let stopped = rows.iter().any(|row| {
            row.member.group == group && jobstate::stopped(row.member.known_as).is_some()
        });
        if stopped {
            let _ = signal_group(group, SIGHUP, &Info::from_kernel(), 0, None);
            let _ = signal_group(group, SIGCONT, &Info::from_kernel(), 0, None);
        }
    }
}

/// 지금 받지 못하는 프로세스에게 온 신호를 그 줄에 적는다.
pub(super) fn leave(known_as: u32, signal: u32, info: &Info) {
    if !(1..=64).contains(&signal) {
        return;
    }
    // 다시 돌리는 신호와 멈추는 신호는 서로 와 있던 상대를 지운다.
    let opposite: u64 = match signal {
        SIGCONT => 0b1111 << 18,
        19..=22 => bit(SIGCONT),
        _ => 0,
    };
    leave_note(known_as, signal, info);
    edit(|rows| {
        for other in rows.iter_mut().filter(|other| other.is(known_as)) {
            other.pending = other.pending & !opposite | bit(signal);
        }
    });
}

fn send(row: &Row, signal: u32, info: &Info) -> bool {
    let courier = super::windows_host::Mailman;
    let known_as = row.member.known_as;
    let wakes = matches!(signal, SIGCONT | SIGKILL);
    // 밖에서 멈춰 세운 프로세스는 편지를 읽지 못한다. 명부에 적어 두면 다시 돌 때 하던 일보다 먼저 본다.
    let leave = || {
        if jobstate::stopped(known_as).is_none() {
            return false;
        }
        if !(1..=64).contains(&signal) {
            return true;
        }
        let mark = bit(signal);
        self::leave(known_as, signal, info);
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
    // 스스로 멈춘 프로세스는 멈춰 있어도 편지를 받는다. 길이 하나여야 멈추고 다시 돌리는 신호의 앞뒤가 바뀌지 않는다.
    if !jobstate::rests(known_as) && leave() {
        return true;
    }
    let sent = courier.send(row.member.process, signal, info)
        || known_as != row.member.process && courier.send(known_as, signal, info);
    // 받지 못했으면 그사이 밖에서 멈춰 세워졌을 수 있다.
    if !sent {
        return leave();
    }
    sent
}

/// 멈춰 있는 동안 온 신호들을 꺼낸다. 알면 딸린 정보도.
pub(super) fn take_pending(id: u32) -> Vec<(u32, Option<Info>)> {
    let (known_as, pending) = edit(|rows| {
        rows.iter_mut()
            .find(|row| row.is(id))
            .map_or((id, 0), |row| {
                (row.member.known_as, std::mem::take(&mut row.pending))
            })
    })
    .unwrap_or((id, 0));
    if pending == 0 {
        return Vec::new();
    }
    let notes = take_notes(known_as);
    (1..=64)
        .filter(|signal| pending & bit(*signal) != 0)
        .flat_map(|signal| {
            let mut told: Vec<_> = notes
                .iter()
                .filter(|(other, _)| *other == signal)
                .map(|(_, info)| (signal, Some(*info)))
                .collect();
            if told.is_empty() {
                told.push((signal, None));
            }
            told
        })
        .collect()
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
pub(super) fn signal(id: u32, signal: u32, info: &Info) -> bool {
    rows()
        .iter()
        .find(|row| !row.gone && row.is(id))
        .is_some_and(|row| send(row, signal, info))
}

/// 그룹의 모두에게(`except`는 빼고). `sender`가 보내는 것이면 하나하나 보낼 수 있는지 본다 ([`Courier::signal_group`]).
pub(super) fn signal_group(
    group: u32,
    signal: u32,
    info: &Info,
    except: u32,
    sender: Option<&Member>,
) -> Result<(), Errno> {
    if group == 0 {
        return Err(Errno::ESRCH);
    }
    let (reached, denied) = signal_each(
        &rows(),
        |row| row.member.group == group,
        signal,
        info,
        except,
        sender,
    );
    match (reached, denied) {
        (true, _) => Ok(()),
        (_, true) => Err(Errno::EPERM),
        _ => Err(Errno::ESRCH),
    }
}

/// 쉘의 `kill`이 그룹에 보낸다 ([`system::signal_members`]).
pub(super) fn signal_members(
    user: u32,
    groups: &[u32],
    processes: &[u32],
    signal: u32,
) -> system::Told {
    let rows = rows();
    let me = Member {
        user,
        ..Member::default()
    };
    let asked = |row: &Row| !row.gone && processes.iter().any(|id| row.is(*id));
    // 쉘이 바로 띄운 것은 부모가 명부에 없다. 그런 것이 든 그룹이 곧 그 작업의 것이고, `setsid`나 `setpgid`로 나간 것은 그
    // 그룹에 없다.
    let homes: Vec<u32> = rows
        .iter()
        .filter(|row| asked(row) && !row.orphan)
        .filter(|row| !rows.iter().any(|other| other.is(row.member.parent)))
        .map(|row| row.member.group)
        .collect();
    let picked = |row: &Row| {
        let group = row.member.group;
        group != 0 && (groups.contains(&group) || asked(row) && homes.contains(&group))
    };
    let info = Info::sent_by(process::own_id(), user);
    let (reached, denied) = signal_each(&rows, picked, signal, &info, 0, Some(&me));
    system::Told {
        reached,
        denied,
        seen: rows
            .iter()
            .filter(|row| asked(row))
            .flat_map(|row| [row.member.process, row.member.known_as])
            .collect(),
    }
}

/// 고른 것들 하나하나에게 보낸다. 받은 것이 있는가와, 보낼 수 없어 지나친 것이 있는가를 돌려준다.
fn signal_each(
    rows: &[Row],
    picked: impl Fn(&Row) -> bool,
    signal: u32,
    info: &Info,
    except: u32,
    sender: Option<&Member>,
) -> (bool, bool) {
    let allowed = |row: &Row| sender.is_none_or(|sender| sender.may_signal(&row.member, signal));
    let of_group = |row: &&Row| !row.gone && picked(row) && allowed(row);
    let (mut reached, mut denied) = (false, false);
    for row in rows.iter().filter(|row| picked(row)) {
        // 끝났지만 거두지 않은 것도 그룹에 든다. 받지는 못한다.
        if row.is(except) || !(row.gone || row.is_alive()) {
            continue;
        }
        if !allowed(row) {
            denied = true;
            continue;
        }
        reached = true;
        if row.gone {
            continue;
        }
        // 멈추는 프로세스는 제가 띄운 것들도 함께 멈춘다. 그것들에게 따로 보내면 다시 돌 때 또 멈춘다.
        let follows = (19..=22).contains(&signal)
            && rows
                .iter()
                .filter(of_group)
                .any(|other| other.is(row.member.parent));
        if !follows {
            send(row, signal, info);
        }
    }
    (reached, denied)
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
        let info = Info::sent_by(7, 1000);
        leave_note(old, 15, &info);
        assert_eq!(take_pending(new), [(15, Some(info))]);
        assert_eq!(take_pending(new), []);
        edit(|rows| rows.retain(|row| !row.is(old)));
    }

    #[test]
    fn a_program_outside_the_table_is_judged_by_what_it_published() {
        let own = process::own_id();
        system::publish(0);
        assert_eq!(judge(1000, own, 15), Verdict::Denied);
        assert_eq!(judge(1000, own, 0), Verdict::Denied);
        assert_eq!(judge(0, own, 15), Verdict::Allowed);
        system::publish(1000);
        assert_eq!(judge(1000, own, 15), Verdict::Allowed);
        assert_eq!(judge(1001, own, 9), Verdict::Denied);
        // 아무것도 내걸지 않은 것은 막지 않는다. 프로세스의 번호는 4의 배수다.
        assert_eq!(judge(1000, 0x7fff_fff3, 15), Verdict::Allowed);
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
            reaper: true,
            orphan: true,
            handle: 0x1_0000_0004,
            usage: (7, 0x2_0000_0009),
            name: *b"a name, 15 long\0",
            root: 0xfedc_ba98_7654_3211,
        };
        assert_eq!(Row::decode(&row.encode()), row);
    }

    #[test]
    fn rows_of_another_root_are_out_of_reach() {
        let own = process::own_id();
        // 다른 루트의 살아 있는 프로세스: 테스트가 띄운 것.
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let id = child.id();
        let row = |root, user| Row {
            member: Member {
                process: id,
                known_as: id,
                group: id,
                session: id,
                user,
                ..Member::default()
            },
            born: process::created(id).unwrap(),
            root,
            ..Row::default()
        };
        let info = Info::from_kernel();
        edit_all(|rows| rows.push(row(scope() ^ 1, 1000)));
        assert_eq!(member(id), None);
        assert_eq!(session_of(id), None);
        assert!(!signal(id, 0, &info));
        assert!(members().iter().all(|member| member.process != id));
        assert!(!running().contains(&id));
        assert_eq!(signal_group(id, 0, &info, own, None), Err(Errno::ESRCH));
        assert_eq!(strangers(Some(id)), [id, id]);
        // 이 루트의 줄을 고쳐도 남의 줄은 그대로다.
        edit(|rows| rows.retain(|row| !row.is(id)));
        assert_eq!(strangers(Some(id)), [id, id]);

        // 같은 루트의 `root`의 그룹에는 그 사용자나 `root`만 보낸다. 다시 돌리는 신호는 같은 세션에서도 된다.
        edit_all(|rows| {
            rows.retain(|row| !row.is(id));
            rows.push(row(scope(), 0));
        });
        let sender = |user, session| Member {
            user,
            session,
            ..Member::default()
        };
        let send = |signal, user, session| {
            signal_group(id, signal, &info, own, Some(&sender(user, session)))
        };
        assert_eq!(strangers(Some(id)), []);
        assert_eq!(send(0, 1000, id), Err(Errno::EPERM));
        assert_eq!(send(SIGKILL, 1000, 1), Err(Errno::EPERM));
        assert_eq!(send(SIGCONT, 1000, 1), Err(Errno::EPERM));
        assert_eq!(send(SIGCONT, 1000, id), Ok(()));
        assert_eq!(send(0, 0, 1), Ok(()));
        assert!(child.try_wait().unwrap().is_none());
        edit_all(|rows| rows.retain(|row| !row.is(id)));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn orphans_go_to_the_nearest_reaper() {
        let own = std::process::id();
        let row = |process: u32, parent| Row {
            member: Member {
                process,
                known_as: process,
                parent,
                ..Member::default()
            },
            ..Row::default()
        };
        let reaper = Row {
            reaper: true,
            born: process::created(own).unwrap(),
            ..row(own, 1)
        };
        // 거두는 이 - 부모(9) - 끝나는 것(17) - 자식(25)과 끝난 자식(33).
        let zombie = Row {
            gone: true,
            ..row(33, 17)
        };
        let mut rows = vec![reaper, row(9, own), row(17, 9), row(25, 17), zombie];
        assert_eq!(hand_on(&mut rows, 2), Some(own));
        assert_eq!(rows[3].member.parent, own);
        assert_eq!(rows[4].member.parent, own);
        // 거두겠다는 조상이 없으면 1번이 맡고, 끝난 것은 사라진다.
        let mut rows = vec![row(9, 1), row(17, 9), row(25, 17), zombie];
        assert_eq!(hand_on(&mut rows, 1), None);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].member.parent, 1);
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
            born,
            ..Row::default()
        };
        let shell = row(own, 1, own, own);
        assert!(is_tended(&[shell, row(8, own, 8, own)], 8));
        assert!(!is_tended(&[shell, row(8, own, 8, 8)], 8));
        assert!(!is_tended(&[shell, row(8, own, own, own)], own));
        assert!(!is_tended(&[row(8, own, 8, own)], 8));
    }
}
