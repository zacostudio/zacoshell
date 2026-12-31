//! `df`의 표: 어느 칸을 보이고 어떻게 적는가. 순서와 폭, 머리말은 GNU coreutils 8.32의 것이다.

use super::units::Unit;
use zacosh_kernel::domain::mounts::{BLOCK, Room};

/// 표의 칸. 적힌 순서가 `--output`에 아무것도 고르지 않았을 때의 순서다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Source,
    Kind,
    Files,
    UsedFiles,
    FreeFiles,
    FilesPercent,
    Size,
    Used,
    Available,
    Percent,
    File,
    Target,
}

impl Field {
    /// (이름, 칸).
    const NAMES: [(&'static str, Self); 12] = [
        ("source", Self::Source),
        ("fstype", Self::Kind),
        ("itotal", Self::Files),
        ("iused", Self::UsedFiles),
        ("iavail", Self::FreeFiles),
        ("ipcent", Self::FilesPercent),
        ("size", Self::Size),
        ("used", Self::Used),
        ("avail", Self::Available),
        ("pcent", Self::Percent),
        ("file", Self::File),
        ("target", Self::Target),
    ];

    pub fn named(name: &str) -> Option<Self> {
        let found = Self::NAMES.iter().find(|(word, _)| *word == name);
        found.map(|(_, field)| *field)
    }

    pub fn all() -> Vec<Self> {
        Self::NAMES.iter().map(|(_, field)| *field).collect()
    }

    /// (가장 좁은 폭, 왼쪽에 맞추는가).
    fn shape(self) -> (usize, bool) {
        match self {
            Self::Source => (14, true),
            Self::Kind => (4, true),
            Self::File | Self::Target => (0, true),
            Self::Percent | Self::FilesPercent => (4, false),
            _ => (5, false),
        }
    }
}

/// 머리말을 정하는 것: 어떤 옵션으로 불렀나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Plain,
    Inodes,
    Human,
    Portable,
    Chosen,
}

/// 표의 한 줄. 모르는 것은 `None`이고 `-`로 보인다.
#[derive(Debug, Clone, Default)]
pub(super) struct Row {
    pub source: Option<String>,
    pub kind: Option<String>,
    pub file: Option<String>,
    pub target: String,
    pub room: Option<Room>,
}

pub(super) struct Table {
    pub fields: Vec<Field>,
    pub style: Style,
    pub unit: Unit,
    /// 붙은 자리 대신 물은 파일을 보인다 (`--direct`).
    pub direct: bool,
}

impl Table {
    fn title(&self, field: Field) -> String {
        match field {
            Field::Source => "Filesystem",
            Field::Kind => "Type",
            Field::Files => "Inodes",
            Field::UsedFiles => "IUsed",
            Field::FreeFiles => "IFree",
            Field::FilesPercent => "IUse%",
            Field::Size if self.style == Style::Human => "Size",
            Field::Size => return self.block_title(),
            Field::Used => "Used",
            Field::Available if matches!(self.style, Style::Human | Style::Chosen) => "Avail",
            Field::Available => "Available",
            Field::Percent if self.style == Style::Portable => "Capacity",
            Field::Percent => "Use%",
            Field::File => "File",
            Field::Target if self.direct => "File",
            Field::Target => "Mounted on",
        }
        .to_string()
    }

    /// 크기 칸의 머리말: `1K-blocks`.
    fn block_title(&self) -> String {
        match &self.unit {
            Unit::Human(_) => "Size".to_string(),
            Unit::Blocks { size, .. } if self.style == Style::Portable => format!("{size}-blocks"),
            Unit::Blocks { size, suffix } => format!("{}-blocks", block_name(*size, suffix)),
        }
    }

    fn cell(&self, row: &Row, field: Field) -> String {
        let unknown = || "-".to_string();
        let room = |told: &dyn Fn(&Room) -> String| row.room.as_ref().map_or_else(unknown, told);
        let size = |blocks: u64| self.unit.text(blocks.saturating_mul(BLOCK));
        match field {
            Field::Source => row.source.clone().unwrap_or_else(unknown),
            Field::Kind => row.kind.clone().unwrap_or_else(unknown),
            Field::File => row.file.clone().unwrap_or_else(unknown),
            Field::Target => row.target.clone(),
            Field::Files => room(&|room| self.unit.count_text(room.files)),
            Field::UsedFiles => room(&|room| self.unit.count_text(room.files - room.free_files)),
            Field::FreeFiles => room(&|room| self.unit.count_text(room.free_files)),
            Field::FilesPercent => {
                room(&|room| percent(room.files - room.free_files, room.free_files))
            }
            Field::Size => room(&|room| size(room.blocks)),
            Field::Used => room(&|room| size(room.blocks - room.free)),
            Field::Available => room(&|room| size(room.available)),
            Field::Percent => room(&|room| percent(room.blocks - room.free, room.available)),
        }
    }

    /// 표 전체의 줄들.
    pub fn lines(&self, rows: &[Row]) -> Vec<String> {
        let mut lines = vec![String::new(); rows.len() + 1];
        for (index, field) in self.fields.iter().enumerate() {
            let (narrowest, left) = field.shape();
            let cells: Vec<String> = std::iter::once(self.title(*field))
                .chain(rows.iter().map(|row| printable(&self.cell(row, *field))))
                .collect();
            let widest = cells.iter().map(|cell| cell.chars().count()).max();
            let width = widest.unwrap_or(0).max(narrowest);
            for (line, cell) in lines.iter_mut().zip(cells) {
                if index > 0 {
                    line.push(' ');
                }
                if !left {
                    line.push_str(&format!("{cell:>width$}"));
                } else if index + 1 == self.fields.len() {
                    line.push_str(&cell);
                } else {
                    line.push_str(&format!("{cell:<width$}"));
                }
            }
        }
        lines
    }
}

/// 화면을 흐트러뜨릴 글자는 `?`로 적는다.
fn printable(cell: &str) -> String {
    let shown = |c: char| if c.is_control() { '?' } else { c };
    cell.chars().map(shown).collect()
}

/// 쓴 것의 백분율. 올려 적는다.
fn percent(used: u64, available: u64) -> String {
    let whole = u128::from(used) + u128::from(available);
    if whole == 0 {
        return "-".to_string();
    }
    format!("{}%", (u128::from(used) * 100).div_ceil(whole))
}

/// 블록의 크기를 적는 말 (`1K`, `512B`, `1.1MB`). `suffix`는 `-B`에 숫자 없이 적은 단위다.
///
/// 1000과 1024 가운데 여러 번 나누어떨어지는 쪽의 단위로 적고, 둘이 같으면 적은 단위를 따른다.
fn block_name(size: u64, suffix: &str) -> String {
    let times = |base: u64| {
        let mut left = size;
        std::iter::from_fn(|| {
            let divides = left > 0 && left.is_multiple_of(base);
            left /= base;
            divides.then_some(())
        })
        .count()
    };
    let by_letter = !suffix.is_empty() && (!suffix.ends_with('B') || suffix.ends_with("iB"));
    let binary = match times(1000).cmp(&times(1024)) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Greater => false,
        std::cmp::Ordering::Equal => by_letter,
    };
    let bytes = !binary || suffix.ends_with('B');
    let (base, letters) = if binary {
        (1024u128, "KMGTPEZY")
    } else {
        (1000, "kMGTPEZY")
    };
    let (mut unit, mut power) = (1u128, 0);
    while u128::from(size) >= unit * base {
        (unit, power) = (unit * base, power + 1);
    }
    let whole = u128::from(size).div_ceil(unit);
    let tenths = (u128::from(size) * 10).div_ceil(unit);
    let mut text = if tenths < 100 && !tenths.is_multiple_of(10) {
        format!("{}.{}", tenths / 10, tenths % 10)
    } else {
        whole.to_string()
    };
    if power > 0 {
        text.extend(letters.chars().nth(power - 1));
        if binary && bytes {
            text.push('i');
        }
    }
    if bytes {
        text.push('B');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 기댓값은 GNU coreutils 8.32의 `df -B`가 내는 것이다.
    #[test]
    fn blocks_are_named_by_the_unit_that_divides_them() {
        for (size, suffix, wanted) in [
            (1024, "", "1K"),
            (1, "", "1B"),
            (512, "", "512B"),
            (1000, "", "1kB"),
            (1_000_000, "MB", "1MB"),
            (1 << 20, "MiB", "1MiB"),
            (1 << 30, "G", "1G"),
            (2 << 20, "", "2M"),
            (1500, "", "1.5kB"),
            (1_048_577, "", "1.1MB"),
            (1_024_000, "", "1.1MB"),
        ] {
            assert_eq!(block_name(size, suffix), wanted, "{size} {suffix}");
        }
    }

    #[test]
    fn percentages_round_up() {
        assert_eq!(percent(0, 0), "-");
        assert_eq!(percent(0, 5), "0%");
        assert_eq!(percent(1, 999), "1%");
        assert_eq!(percent(1, 1), "50%");
    }
}
