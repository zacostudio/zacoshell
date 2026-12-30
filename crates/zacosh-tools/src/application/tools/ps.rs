//! `ps`: 돌고 있는 프로세스들을 보여 준다. 모양은 Linux의 procps를 따른다.
//!
//! Windows에서 알 수 있는 것만 채운다: 다른 사용자의 프로세스는 시각과 메모리를 알 수 없고,
//! 명령줄 대신 실행 파일의 경로를 보여 준다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::vpath;

use super::unix;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::ProcessRow;

pub(crate) const TOOL: Tool = Tool {
    name: "ps",
    run,
    help: "\
Usage: ps [OPTION]...
Report a snapshot of the current processes.

  -e, -A          select all processes
  -a, -x          select all processes (BSD style: ps ax, ps aux)
  -f              full-format listing
  -u              user-oriented format (BSD style: ps u, ps aux)
  -p, --pid LIST  select by process ID (comma or blank separated)
  -o FORMAT       user-defined format: a comma-separated list of
                  pid ppid comm args cmd command user uid tty time
                  stime start rss vsz pcpu pmem; NAME=HEADER renames a
                  column and NAME= removes its header
      --no-headers  print no header line
      --help      display this help and exit
      --version   output version information and exit

Without options, lists the processes attached to this terminal.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::short("e"),
    Spec::short("A"),
    Spec::short("a"),
    Spec::short("x"),
    Spec::short("f"),
    Spec::new("p", "pid").value(),
    Spec::new("u", "user").value(),
    Spec::new("U", "User").value(),
    Spec::new("o", "format").value(),
    Spec::long("no-headers"),
    Spec::long("no-heading"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Pid,
    Parent,
    Name,
    Arguments,
    User,
    UserId,
    Terminal,
    Time,
    ShortTime,
    Started,
    Resident,
    Virtual,
    CpuShare,
    CpuWhole,
    MemoryShare,
    State,
}

struct Column {
    field: Field,
    header: String,
    width: usize,
    left: bool,
}

fn column(field: Field, header: &str, width: usize, left: bool) -> Column {
    Column {
        field,
        header: header.to_string(),
        width,
        left,
    }
}

/// 프로세스 ID의 목록(쉼표나 빈칸으로 나눈 것)을 읽어 보탠다. 틀리면 거짓이다.
fn add_ids(context: &mut ToolContext<'_>, ids: &mut Option<Vec<u32>>, list: &str) -> bool {
    for word in list.split([',', ' ']).filter(|word| !word.is_empty()) {
        match word.parse() {
            Ok(id) => ids.get_or_insert_with(Vec::new).push(id),
            Err(_) => {
                context.error(format_args!("error: process ID list syntax error"));
                return false;
            }
        }
    }
    true
}

/// `-o`에 쓰는 이름의 칸.
fn named(name: &str) -> Option<Column> {
    Some(match name {
        "pid" | "tgid" => column(Field::Pid, "PID", 7, false),
        "ppid" => column(Field::Parent, "PPID", 7, false),
        "comm" | "ucmd" | "ucomm" => column(Field::Name, "COMMAND", 15, true),
        "args" | "command" => column(Field::Arguments, "COMMAND", 27, true),
        "cmd" => column(Field::Arguments, "CMD", 27, true),
        "user" | "euser" | "uname" | "ruser" => column(Field::User, "USER", 8, true),
        "uid" | "euid" | "ruid" => column(Field::UserId, "UID", 5, false),
        "tty" | "tt" => column(Field::Terminal, "TT", 8, true),
        "tname" => column(Field::Terminal, "TTY", 8, true),
        "time" | "cputime" => column(Field::Time, "TIME", 8, false),
        "stime" => column(Field::Started, "STIME", 5, false),
        "start" | "start_time" | "lstart" => column(Field::Started, "START", 5, false),
        "rss" | "rsz" => column(Field::Resident, "RSS", 5, false),
        "vsz" | "vsize" => column(Field::Virtual, "VSZ", 6, false),
        "pcpu" | "%cpu" => column(Field::CpuShare, "%CPU", 4, false),
        "c" => column(Field::CpuWhole, "C", 2, false),
        "pmem" | "%mem" => column(Field::MemoryShare, "%MEM", 4, false),
        "stat" | "state" | "s" => column(Field::State, "STAT", 4, true),
        _ => return None,
    })
}

struct View<'a> {
    user: &'a str,
    now: i64,
    today: String,
    this_year: String,
    memory: u64,
    clock: &'a dyn crate::domain::port::Clock,
}

impl View<'_> {
    fn cell(&self, field: Field, row: &ProcessRow) -> String {
        let cpu = row.cpu.map_or(0, |cpu| cpu.as_secs());
        let share = || match (row.cpu, row.started) {
            (Some(cpu), Some(started)) if self.now > started => {
                cpu.as_secs_f64() / (self.now - started) as f64 * 100.0
            }
            _ => 0.0,
        };
        match field {
            Field::Pid => row.id.to_string(),
            Field::Parent => row.parent.to_string(),
            Field::Name => {
                let name = &row.name;
                let cut = name.len().saturating_sub(4);
                if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".exe") {
                    name[..cut].to_string()
                } else {
                    name.clone()
                }
            }
            Field::Arguments => match &row.path {
                Some(path) => vpath::mounts().to_virtual(&path.replace('\\', "/")),
                None => row.name.clone(),
            },
            // 열 수 없는 프로세스는 다른 계정(대개 시스템)의 것이다.
            Field::User if row.started.is_some() => self.user.to_string(),
            Field::User => "SYSTEM".to_string(),
            Field::UserId if row.started.is_some() => {
                zacosh_kernel::domain::account::USER.to_string()
            }
            Field::UserId => "0".to_string(),
            Field::Terminal if row.same_terminal => "pts/0".to_string(),
            Field::Terminal => "?".to_string(),
            Field::Time => format!("{:02}:{:02}:{:02}", cpu / 3600, cpu / 60 % 60, cpu % 60),
            Field::ShortTime => format!("{}:{:02}", cpu / 60, cpu % 60),
            Field::Started => match row.started {
                Some(started) => {
                    let moment = DateTime::new(started, self.clock.zone_at(started));
                    if moment.format("%Y%m%d") == self.today {
                        moment.format("%H:%M")
                    } else if moment.format("%Y") == self.this_year {
                        moment.format("%b%d")
                    } else {
                        moment.format("%Y")
                    }
                }
                None => "-".to_string(),
            },
            Field::Resident => (row.resident / 1024).to_string(),
            Field::Virtual => (row.committed / 1024).to_string(),
            Field::CpuShare => format!("{:.1}", share()),
            Field::CpuWhole => format!("{:.0}", share().min(99.0)),
            Field::MemoryShare if self.memory > 0 => {
                format!("{:.1}", row.resident as f64 / self.memory as f64 * 100.0)
            }
            Field::MemoryShare => "0.0".to_string(),
            Field::State => "S".to_string(),
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    // 프로세스는 Windows에서 쉘을 쓰는 사람의 것이다 (`sudo` 아래에서도).
    let user = unix::login(context);
    let mut everyone = ["e", "A", "a", "x"].into_iter().any(|key| parsed.has(key));
    let mut user_format = false;
    let mut ids: Option<Vec<u32>> = None;
    let mut only_mine = false;
    let mut custom: Vec<Column> = Vec::new();
    for (name, value) in &parsed.options {
        let value = value.as_deref().unwrap_or("");
        match *name {
            "pid" => {
                if !add_ids(context, &mut ids, value) {
                    return Ok(FAILURE);
                }
            }
            "user" | "User" => {
                everyone = true;
                // 사용자는 하나다. 다른 이름을 대면 아무것도 고르지 않는다.
                if value != user && value != zacosh_kernel::domain::account::USER.to_string() {
                    ids = Some(Vec::new());
                } else {
                    only_mine = true;
                }
            }
            "format" => {
                for word in value.split([',', ' ']).filter(|word| !word.is_empty()) {
                    let (key, header) = match word.split_once('=') {
                        Some((key, header)) => (key, Some(header)),
                        None => (word, None),
                    };
                    let Some(mut made) = named(&key.to_ascii_lowercase()) else {
                        context.error(format_args!(
                            "error: unknown user-defined format specifier \"{key}\""
                        ));
                        return Ok(FAILURE);
                    };
                    if let Some(header) = header {
                        made.header = header.to_string();
                        made.width = made.width.max(header.chars().count());
                    }
                    custom.push(made);
                }
            }
            _ => {}
        }
    }
    // BSD 방식: `ps aux`, `ps ax`, `ps 1234`.
    for operand in &parsed.operands {
        if operand.bytes().all(|byte| byte.is_ascii_digit()) {
            if !add_ids(context, &mut ids, operand) {
                return Ok(FAILURE);
            }
        } else if operand
            .bytes()
            .all(|byte| matches!(byte, b'a' | b'u' | b'x' | b'w'))
        {
            everyone |= operand.contains(['a', 'x']);
            user_format |= operand.contains('u');
        } else {
            context.error(format_args!("error: unsupported option (BSD syntax)"));
            return Ok(FAILURE);
        }
    }
    let columns = if !custom.is_empty() {
        custom
    } else if user_format {
        vec![
            column(Field::User, "USER", 8, true),
            column(Field::Pid, "PID", 7, false),
            column(Field::CpuShare, "%CPU", 4, false),
            column(Field::MemoryShare, "%MEM", 4, false),
            column(Field::Virtual, "VSZ", 6, false),
            column(Field::Resident, "RSS", 5, false),
            column(Field::Terminal, "TTY", 8, true),
            column(Field::State, "STAT", 4, true),
            column(Field::Started, "START", 5, false),
            column(Field::ShortTime, "TIME", 6, false),
            column(Field::Arguments, "COMMAND", 0, true),
        ]
    } else if parsed.has("f") {
        vec![
            column(Field::User, "UID", 8, true),
            column(Field::Pid, "PID", 7, false),
            column(Field::Parent, "PPID", 7, false),
            column(Field::CpuWhole, "C", 2, false),
            column(Field::Started, "STIME", 5, false),
            column(Field::Terminal, "TTY", 8, true),
            column(Field::Time, "TIME", 8, false),
            column(Field::Arguments, "CMD", 0, true),
        ]
    } else {
        vec![
            column(Field::Pid, "PID", 7, false),
            column(Field::Terminal, "TTY", 8, true),
            column(Field::Time, "TIME", 8, false),
            column(Field::Name, "CMD", 0, true),
        ]
    };

    let mut rows = context.machine.processes();
    rows.sort_by_key(|row| row.id);
    rows.retain(|row| match &ids {
        Some(ids) => ids.contains(&row.id),
        None if only_mine => row.started.is_some(),
        None => everyone || row.same_terminal,
    });
    let (now, _) = unix::epoch(context.clock.now());
    let today = DateTime::new(now, context.clock.zone_at(now));
    let view = View {
        user: &user,
        now,
        today: today.format("%Y%m%d"),
        this_year: today.format("%Y"),
        memory: context.machine.total_memory(),
        clock: context.clock,
    };
    let mut out = String::new();
    let last = columns.len() - 1;
    let mut line = |cells: Vec<String>| {
        let mut text = String::new();
        for (index, (cell, column)) in cells.into_iter().zip(&columns).enumerate() {
            if index > 0 {
                text.push(' ');
            }
            let width = column.width;
            if index == last && column.left {
                text.push_str(&cell);
            } else if column.left {
                text.push_str(&format!("{cell:<width$}"));
            } else {
                text.push_str(&format!("{cell:>width$}"));
            }
        }
        out.push_str(text.trim_end());
        out.push('\n');
    };
    let headers = !(parsed.has("no-headers") || parsed.has("no-heading"))
        && columns.iter().any(|column| !column.header.is_empty());
    if headers {
        line(columns.iter().map(|column| column.header.clone()).collect());
    }
    for row in &rows {
        line(
            columns
                .iter()
                .map(|column| view.cell(column.field, row))
                .collect(),
        );
    }
    context.stdout.write_all(out.as_bytes())?;
    // procps처럼 고른 것이 하나도 없으면 1이다.
    Ok(if rows.is_empty() {
        FAILURE
    } else {
        ExitStatus::SUCCESS
    })
}
