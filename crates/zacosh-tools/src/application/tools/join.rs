//! `join`: 같은 키를 가진 두 파일의 줄을 잇는다.

use std::cmp::Ordering;
use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "join",
    run,
    help: "\
Usage: join [OPTION]... FILE1 FILE2
For each pair of input lines with identical join fields, write a line to
standard output.  The default join field is the first, delimited by blanks.
When FILE1 or FILE2 (not both) is -, read standard input.

  -a FILENUM        also print unpairable lines from file FILENUM, where
                      FILENUM is 1 or 2, corresponding to FILE1 or FILE2
  -e EMPTY          replace missing input fields with EMPTY
  -i, --ignore-case  ignore differences in case when comparing fields
  -j FIELD          equivalent to '-1 FIELD -2 FIELD'
  -o FORMAT         obey FORMAT while constructing output line
  -t CHAR           use CHAR as input and output field separator
  -v FILENUM        like -a FILENUM, but suppress joined output lines
  -1 FIELD          join on this FIELD of file 1
  -2 FIELD          join on this FIELD of file 2
      --check-order     check that the input is correctly sorted
      --nocheck-order   do not check that the input is correctly sorted
      --header          treat the first line in each file as field headers,
                          print them without trying to pair them
  -z, --zero-terminated     line delimiter is NUL, not newline
      --help            display this help and exit
      --version         output version information and exit

FORMAT is one or more comma or blank separated specifications, each being
'FILENUM.FIELD' or '0'.  Default FORMAT outputs the join field, the remaining
fields from FILE1, the remaining fields from FILE2, all separated by CHAR.
If FORMAT is the keyword 'auto', then the first line of each file determines
the number of fields output for each line.

Join fields are compared byte by byte, as with LC_ALL=C.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::short("a").value(),
    Spec::short("e").value(),
    Spec::new("i", "ignore-case"),
    Spec::short("j").value(),
    Spec::short("o").value(),
    Spec::short("t").value(),
    Spec::short("v").value(),
    Spec::short("1").value(),
    Spec::short("2").value(),
    Spec::long("check-order"),
    Spec::long("nocheck-order"),
    Spec::long("header"),
    Spec::new("z", "zero-terminated"),
];

/// 출력 형식의 한 칸: 키(`0`)이거나 (파일, 필드).
#[derive(Clone, Copy)]
enum Slot {
    Key,
    Field(usize, usize),
}

struct Rules {
    separator: Option<Vec<u8>>,
    join_fields: [usize; 2],
    ignore_case: bool,
    empty: Vec<u8>,
    format: Option<Vec<Slot>>,
}

impl Rules {
    fn fields<'l>(&self, line: &'l [u8]) -> Vec<&'l [u8]> {
        match &self.separator {
            Some(separator) => {
                let mut fields = Vec::new();
                let mut rest = line;
                while let Some(at) = rest
                    .windows(separator.len())
                    .position(|window| window == separator.as_slice())
                {
                    fields.push(&rest[..at]);
                    rest = &rest[at + separator.len()..];
                }
                fields.push(rest);
                fields
            }
            None => line
                .split(|byte| matches!(byte, b' ' | b'\t'))
                .filter(|field| !field.is_empty())
                .collect(),
        }
    }

    fn key(&self, fields: &[&[u8]], file: usize) -> Vec<u8> {
        let mut key = fields
            .get(self.join_fields[file] - 1)
            .map(|field| field.to_vec())
            .unwrap_or_default();
        if self.ignore_case {
            key.make_ascii_lowercase();
        }
        key
    }

    /// 줄 하나를 만든다. 짝이 없는 쪽은 `None`이다.
    fn line(&self, sides: [Option<&[&[u8]]>; 2], out: &mut Vec<u8>) {
        let joiner: &[u8] = self.separator.as_deref().unwrap_or(b" ");
        let mut first = true;
        let mut put = |field: Option<&[u8]>, out: &mut Vec<u8>| {
            if !first {
                out.extend_from_slice(joiner);
            }
            first = false;
            match field {
                Some(field) if !field.is_empty() => out.extend_from_slice(field),
                _ => out.extend_from_slice(&self.empty),
            }
        };
        let key_of = |file: usize| -> Option<&[u8]> {
            sides[file].and_then(|fields| fields.get(self.join_fields[file] - 1).copied())
        };
        match &self.format {
            Some(slots) => {
                for slot in slots {
                    match slot {
                        Slot::Key => put(key_of(0).or_else(|| key_of(1)), out),
                        Slot::Field(file, field) => {
                            put(
                                sides[*file].and_then(|fields| fields.get(field - 1).copied()),
                                out,
                            );
                        }
                    }
                }
            }
            None => {
                let key = if sides[0].is_some() {
                    key_of(0)
                } else {
                    key_of(1)
                };
                put(Some(key.unwrap_or_default()), out);
                for (file, fields) in sides.iter().enumerate() {
                    let Some(fields) = fields else { continue };
                    for (index, field) in fields.iter().enumerate() {
                        if index != self.join_fields[file] - 1 {
                            put(Some(field), out);
                        }
                    }
                }
            }
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut rules = Rules {
        separator: None,
        join_fields: [1, 1],
        ignore_case: parsed.has("ignore-case"),
        empty: Vec::new(),
        format: None,
    };
    let mut unpaired = [false, false];
    let mut paired = true;
    let mut auto_format = false;
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        match *key {
            "a" | "v" => {
                match given {
                    "1" => unpaired[0] = true,
                    "2" => unpaired[1] = true,
                    _ => {
                        context.error(format_args!("invalid field number: '{given}'"));
                        return Ok(FAILURE);
                    }
                }
                if *key == "v" {
                    paired = false;
                }
            }
            "e" => rules.empty = given.as_bytes().to_vec(),
            "j" | "1" | "2" => match given.parse::<usize>() {
                Ok(field) if field > 0 => {
                    if *key != "2" {
                        rules.join_fields[0] = field;
                    }
                    if *key != "1" {
                        rules.join_fields[1] = field;
                    }
                }
                _ => {
                    context.error(format_args!("invalid field number: '{given}'"));
                    return Ok(FAILURE);
                }
            },
            "t" => {
                rules.separator = Some(match given {
                    "" | "\\0" => vec![0],
                    _ if given.chars().count() == 1 => given.as_bytes().to_vec(),
                    _ => {
                        context.error(format_args!("multi-character tab '{given}'"));
                        return Ok(FAILURE);
                    }
                })
            }
            "o" if given == "auto" => auto_format = true,
            "o" => {
                let slots = rules.format.get_or_insert_with(Vec::new);
                for word in given
                    .split([',', ' ', '\t'])
                    .filter(|word| !word.is_empty())
                {
                    let slot = match word.split_once('.') {
                        None if word == "0" => Some(Slot::Key),
                        Some((file @ ("1" | "2"), field)) => field
                            .parse::<usize>()
                            .ok()
                            .filter(|field| *field > 0)
                            .map(|field| Slot::Field(usize::from(file == "2"), field)),
                        Some((_, _)) => {
                            context
                                .error(format_args!("invalid file number in field spec: '{word}'"));
                            return Ok(FAILURE);
                        }
                        _ => None,
                    };
                    match slot {
                        Some(slot) => slots.push(slot),
                        None => {
                            context.error(format_args!("invalid field specifier: '{word}'"));
                            return Ok(FAILURE);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    match parsed.operands.as_slice() {
        [] => return Ok(context.usage_error(format_args!("missing operand"))),
        [only] => {
            return Ok(context.usage_error(format_args!("missing operand after '{only}'")));
        }
        [_, _] => {}
        [_, _, extra, ..] => {
            return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
        }
    }
    let end = if parsed.has("zero-terminated") {
        0
    } else {
        b'\n'
    };
    let mut contents: Vec<Vec<u8>> = Vec::new();
    for name in &parsed.operands[..2] {
        match text::read_all(context, name) {
            Ok(bytes) => contents.push(bytes),
            Err(error) => {
                context.check()?;
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        }
    }
    let split = |bytes: &'_ [u8]| -> Vec<Vec<u8>> {
        let mut lines: Vec<Vec<u8>> = bytes
            .split(|byte| *byte == end)
            .map(<[u8]>::to_vec)
            .collect();
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
    };
    let lines = [split(&contents[0]), split(&contents[1])];
    let fields: [Vec<Vec<&[u8]>>; 2] = [
        lines[0].iter().map(|line| rules.fields(line)).collect(),
        lines[1].iter().map(|line| rules.fields(line)).collect(),
    ];
    if auto_format {
        // 첫 줄의 필드 수만큼 적는다: 키, 파일 1의 나머지, 파일 2의 나머지.
        let mut slots = vec![Slot::Key];
        for file in 0..2 {
            let count = fields[file].first().map_or(0, Vec::len);
            slots.extend(
                (1..=count)
                    .filter(|field| *field != rules.join_fields[file])
                    .map(|field| Slot::Field(file, field)),
            );
        }
        rules.format = Some(slots);
    }
    let keys: [Vec<Vec<u8>>; 2] = [
        fields[0].iter().map(|line| rules.key(line, 0)).collect(),
        fields[1].iter().map(|line| rules.key(line, 1)).collect(),
    ];

    let mut out = Vec::new();
    let emit = |sides: [Option<&[&[u8]]>; 2], out: &mut Vec<u8>| {
        rules.line(sides, out);
        out.push(end);
    };
    let (mut first, mut second) = (0usize, 0usize);
    if parsed.has("header") && (!fields[0].is_empty() || !fields[1].is_empty()) {
        emit(
            [
                fields[0].first().map(Vec::as_slice),
                fields[1].first().map(Vec::as_slice),
            ],
            &mut out,
        );
        first = usize::from(!fields[0].is_empty());
        second = usize::from(!fields[1].is_empty());
    }
    // 순서가 어긋난 첫 줄을 파일마다 하나씩, 그 줄을 읽었을 때 알린다. 따로 적지 않으면 짝 없는 줄이
    // 나온 뒤부터만 본다. 뒤에 적은 옵션이 이긴다.
    let order_option = parsed
        .options
        .iter()
        .rev()
        .find(|(name, _)| matches!(*name, "check-order" | "nocheck-order"))
        .map(|(name, _)| *name);
    let check = order_option != Some("nocheck-order");
    let strict = order_option == Some("check-order");
    let mut order = Order {
        starts: [first, second],
        reported: [!check; 2],
        always: strict,
        unpaired_seen: false,
    };
    let mut disordered = false;
    // `file`의 `index`번째 줄을 읽는다. 순서가 어긋났으면 지금까지의 출력 뒤에 알린다. `--check-order`면
    // 거기서 끝난다.
    macro_rules! read {
        ($file:expr, $index:expr) => {
            if order.breaks($file, $index, &keys[$file]) {
                context.stdout.write_all(&out)?;
                out.clear();
                context.error(format_args!(
                    "{}:{}: is not sorted: {}",
                    parsed.operands[$file],
                    $index + 1,
                    String::from_utf8_lossy(&lines[$file][$index])
                ));
                if strict {
                    return Ok(FAILURE);
                }
                disordered = true;
            }
        };
    }
    while first < keys[0].len() && second < keys[1].len() {
        match keys[0][first].cmp(&keys[1][second]) {
            Ordering::Less => {
                if unpaired[0] {
                    emit([Some(&fields[0][first]), None], &mut out);
                }
                first += 1;
                read!(0, first);
                order.unpaired_seen = true;
            }
            Ordering::Greater => {
                if unpaired[1] {
                    emit([None, Some(&fields[1][second])], &mut out);
                }
                second += 1;
                read!(1, second);
                order.unpaired_seen = true;
            }
            Ordering::Equal => {
                let key = &keys[0][first];
                let mut ends = [first, second];
                for file in 0..2 {
                    loop {
                        ends[file] += 1;
                        read!(file, ends[file]);
                        if keys[file].get(ends[file]) != Some(key) {
                            break;
                        }
                    }
                }
                if paired {
                    for left in first..ends[0] {
                        for right in second..ends[1] {
                            emit([Some(&fields[0][left]), Some(&fields[1][right])], &mut out);
                        }
                    }
                }
                [first, second] = ends;
            }
        }
        if out.len() >= 64 * 1024 {
            context.stdout.write_all(&out)?;
            out.clear();
        }
    }
    // 한쪽이 끝났다. 남은 줄은 모두 짝이 없다.
    for (file, start) in [first, second].into_iter().enumerate() {
        for (index, line) in fields[file].iter().enumerate().skip(start) {
            if index > start {
                read!(file, index);
            }
            if unpaired[file] {
                let sides = if file == 0 {
                    [Some(line.as_slice()), None]
                } else {
                    [None, Some(line.as_slice())]
                };
                emit(sides, &mut out);
            }
        }
    }
    context.stdout.write_all(&out)?;
    if disordered {
        context.error(format_args!("input is not in sorted order"));
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}

/// 두 입력이 키의 차례대로인지 보는 자리.
struct Order {
    /// 처음 볼 줄. 제목 줄은 견주지 않는다.
    starts: [usize; 2],
    /// 이미 알렸거나 볼 필요가 없다.
    reported: [bool; 2],
    /// 짝 없는 줄이 나오기 전에도 본다 (`--check-order`).
    always: bool,
    unpaired_seen: bool,
}

impl Order {
    /// 이 줄이 앞줄보다 작은가. 파일마다 한 번만 그렇다고 한다.
    fn breaks(&mut self, file: usize, index: usize, keys: &[Vec<u8>]) -> bool {
        let broken = !self.reported[file]
            && (self.always || self.unpaired_seen)
            && index > self.starts[file]
            && keys.get(index).is_some_and(|key| *key < keys[index - 1]);
        self.reported[file] |= broken;
        broken
    }
}
