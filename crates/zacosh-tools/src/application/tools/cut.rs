//! `cut`: 줄마다 정한 바이트, 글자, 필드만 남긴다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Lines, Opening};
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "cut",
    run,
    help: "\
Usage: cut OPTION... [FILE]...
Print selected parts of lines from each FILE to standard output.
With no FILE, or when FILE is -, read standard input.

  -b, --bytes=LIST        select only these bytes
  -c, --characters=LIST   select only these characters
  -d, --delimiter=DELIM   use DELIM instead of TAB for field delimiter
  -f, --fields=LIST       select only these fields;  also print any line
                            that contains no delimiter character, unless
                            the -s option is specified
  -n                      (ignored)
      --complement        complement the set of selected bytes, characters
                            or fields
  -s, --only-delimited    do not print lines not containing delimiters
      --output-delimiter=STRING  use STRING as the output delimiter
                            the default is to use the input delimiter
  -z, --zero-terminated   line delimiter is NUL, not newline
      --help              display this help and exit
      --version           output version information and exit

Use one, and only one of -b, -c or -f.  Each LIST is made up of one
range, or many ranges separated by commas.  Selected input is written
in the same order that it is read, and is written exactly once.
Each range is one of:

  N     N'th byte, character or field, counted from 1
  N-    from N'th byte, character or field, to end of line
  N-M   from N'th to M'th (included) byte, character or field
  -M    from first to M'th (included) byte, character or field

Characters are whole UTF-8 characters, not bytes.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "bytes").value(),
    Spec::new("c", "characters").value(),
    Spec::new("d", "delimiter").value(),
    Spec::new("f", "fields").value(),
    Spec::short("n"),
    Spec::long("complement"),
    Spec::new("s", "only-delimited"),
    Spec::long("output-delimiter").value(),
    Spec::new("z", "zero-terminated"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Bytes,
    Characters,
    Fields,
}

/// 고른 자리들. 1부터 세고 양 끝을 포함한다. 정렬되어 있고 겹치지 않는다.
struct Selection {
    ranges: Vec<(usize, usize)>,
}

impl Selection {
    fn parse(list: &str, fields: bool) -> Result<Self, String> {
        let invalid = |word: &str| {
            if fields {
                format!("invalid field value '{word}'")
            } else {
                format!("invalid byte/character position '{word}'")
            }
        };
        let number = |word: &str| -> Result<usize, String> {
            match word.parse::<usize>() {
                Ok(0) if fields => Err("fields are numbered from 1".to_string()),
                Ok(0) => Err("byte/character positions are numbered from 1".to_string()),
                Ok(number) => Ok(number),
                Err(_) => Err(invalid(word)),
            }
        };
        let mut ranges = Vec::new();
        for word in list.split([',', ' ', '\t']) {
            let range = match word.split_once('-') {
                None if word.is_empty() => {
                    return Err(if fields {
                        "fields are numbered from 1".to_string()
                    } else {
                        "byte/character positions are numbered from 1".to_string()
                    });
                }
                None => {
                    let at = number(word)?;
                    (at, at)
                }
                Some(("", "")) => return Err("invalid range with no endpoint: -".to_string()),
                Some((first, last)) => {
                    let first = if first.is_empty() { 1 } else { number(first)? };
                    let last = if last.is_empty() {
                        usize::MAX
                    } else {
                        number(last)?
                    };
                    if first > last {
                        return Err("invalid decreasing range".to_string());
                    }
                    (first, last)
                }
            };
            ranges.push(range);
        }
        ranges.sort_unstable();
        // 겹치거나 맞닿은 범위는 하나로 합친다.
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (first, last) in ranges {
            match merged.last_mut() {
                Some(previous) if first <= previous.1.saturating_add(1) => {
                    previous.1 = previous.1.max(last);
                }
                _ => merged.push((first, last)),
            }
        }
        Ok(Self { ranges: merged })
    }

    fn complement(&self) -> Self {
        let mut ranges = Vec::new();
        let mut next = 1usize;
        for (first, last) in &self.ranges {
            if *first > next {
                ranges.push((next, first - 1));
            }
            next = last.saturating_add(1);
        }
        if next != usize::MAX {
            ranges.push((next, usize::MAX));
        }
        Self { ranges }
    }

    /// `position`이 든 범위의 번호.
    fn range_of(&self, position: usize) -> Option<usize> {
        self.ranges
            .iter()
            .position(|(first, last)| (*first..=*last).contains(&position))
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut chosen: Option<(Unit, &str)> = None;
    for (key, value) in &parsed.options {
        let unit = match *key {
            "bytes" => Unit::Bytes,
            "characters" if context.counts_bytes() => Unit::Bytes,
            "characters" => Unit::Characters,
            "fields" => Unit::Fields,
            _ => continue,
        };
        if chosen.is_some() {
            return Ok(context.usage_error(format_args!("only one type of list may be specified")));
        }
        chosen = Some((unit, value.as_deref().unwrap_or_default()));
    }
    let Some((unit, list)) = chosen else {
        return Ok(context.usage_error(format_args!(
            "you must specify a list of bytes, characters, or fields"
        )));
    };
    if unit != Unit::Fields {
        if parsed.has("delimiter") {
            return Ok(context.usage_error(format_args!(
                "an input delimiter may be specified only when operating on fields"
            )));
        }
        if parsed.has("only-delimited") {
            return Ok(context.usage_error(format_args!(
                "suppressing non-delimited lines makes sense\n\tonly when operating on fields"
            )));
        }
    }
    let delimiter = parsed.value("delimiter").unwrap_or("\t");
    if delimiter.chars().count() > 1 {
        return Ok(context.usage_error(format_args!("the delimiter must be a single character")));
    }
    // 빈 구분자는 NUL이다.
    let delimiter: Vec<u8> = if delimiter.is_empty() {
        vec![0]
    } else {
        delimiter.as_bytes().to_vec()
    };
    let selection = match Selection::parse(list, unit == Unit::Fields) {
        Ok(selection) if parsed.has("complement") => selection.complement(),
        Ok(selection) => selection,
        Err(message) => return Ok(context.usage_error(format_args!("{message}"))),
    };
    let output_delimiter: Option<Vec<u8>> = parsed
        .value("output-delimiter")
        .map(|text| text.as_bytes().to_vec());
    let only_delimited = parsed.has("only-delimited");
    let end = if parsed.has("zero-terminated") {
        0
    } else {
        b'\n'
    };

    let names = text::inputs(&parsed.operands);
    text::for_each_input(context, &names, Opening::Plain, &mut |_, reader, writer| {
        let mut lines = Lines::new();
        let mut line = Vec::new();
        let mut out = Vec::new();
        while lines.next(reader, end, &mut line)? {
            let body = text::chop(&line, end);
            out.clear();
            if unit == Unit::Fields {
                let mut pieces: Vec<&[u8]> = Vec::new();
                let mut rest = body;
                while let Some(at) = rest
                    .windows(delimiter.len())
                    .position(|window| window == delimiter.as_slice())
                {
                    pieces.push(&rest[..at]);
                    rest = &rest[at + delimiter.len()..];
                }
                if pieces.is_empty() {
                    // 구분자가 없는 줄은 통째로 나간다.
                    if only_delimited {
                        continue;
                    }
                    out.extend_from_slice(body);
                } else {
                    pieces.push(rest);
                    let joiner = output_delimiter.as_deref().unwrap_or(&delimiter);
                    let mut first = true;
                    for (index, piece) in pieces.iter().enumerate() {
                        if selection.range_of(index + 1).is_none() {
                            continue;
                        }
                        if !first {
                            out.extend_from_slice(joiner);
                        }
                        first = false;
                        out.extend_from_slice(piece);
                    }
                }
            } else {
                let units: Vec<&[u8]> = if unit == Unit::Bytes {
                    body.chunks(1).collect()
                } else {
                    text::characters(body).collect()
                };
                // 떨어져 있는 범위 사이에는 출력 구분자가 들어간다 (주었을 때만).
                let mut previous: Option<usize> = None;
                for (index, piece) in units.iter().enumerate() {
                    let Some(range) = selection.range_of(index + 1) else {
                        continue;
                    };
                    if let (Some(joiner), Some(before)) = (&output_delimiter, previous)
                        && before != range
                    {
                        out.extend_from_slice(joiner);
                    }
                    previous = Some(range);
                    out.extend_from_slice(piece);
                }
            }
            out.push(end);
            writer.write_all(&out)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_merged_and_sorted() {
        let selection = Selection::parse("5,1-2,2-3,7-", false).unwrap();
        assert_eq!(selection.ranges, [(1, 3), (5, 5), (7, usize::MAX)]);
        assert_eq!(Selection::parse("-3", true).unwrap().ranges, [(1, 3)]);
    }

    #[test]
    fn complements_cover_the_rest() {
        let selection = Selection::parse("2-3,6", true).unwrap().complement();
        assert_eq!(selection.ranges, [(1, 1), (4, 5), (7, usize::MAX)]);
    }

    #[test]
    fn bad_lists_are_rejected() {
        assert!(Selection::parse("0", true).is_err());
        assert!(Selection::parse("3-1", true).is_err());
        assert!(Selection::parse("-", true).is_err());
        assert!(Selection::parse("a", false).is_err());
    }
}
