//! 두 줄 목록의 차이를 찾는다.
//!
//! 가장 짧은 편집을 찾는 방법은 여럿이고 답도 여럿일 수 있다. GNU diff와 같은 답을 내려고 같은 차례로 계산한다:
//! 헷갈리는 줄 솎아내기 → 양쪽에서 좁혀 가는 가운데 뱀 찾기 → 바뀐 구간을 자연스러운 자리로 밀기.

/// 한 덩어리의 차이: 왼쪽의 `line0`부터 `deleted`줄이 오른쪽의 `line1`부터 `inserted`줄로 바뀌었다. 줄 번호는 0부터다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub line0: usize,
    pub line1: usize,
    pub deleted: usize,
    pub inserted: usize,
}

/// 줄마다 붙인 번호(같은 줄이면 같은 번호)의 두 목록을 견준다.
///
/// `prefix`와 `suffix`는 바이트까지 똑같아서 볼 필요가 없는 앞뒤 줄의 수다.
pub fn compare(left: &[u32], right: &[u32], prefix: usize, suffix: usize) -> Vec<Change> {
    let a = &left[prefix..left.len() - suffix];
    let b = &right[prefix..right.len() - suffix];
    let classes = a.iter().chain(b).max().map_or(0, |most| *most as usize + 1);
    let mut counts = [vec![0usize; classes], vec![0usize; classes]];
    for class in a {
        counts[0][*class as usize] += 1;
    }
    for class in b {
        counts[1][*class as usize] += 1;
    }
    // 바뀐 줄 표시. 앞뒤에 빈칸을 하나씩 둔다 (칸 k+1이 줄 k).
    let mut changed0 = vec![false; a.len() + 2];
    let mut changed1 = vec![false; b.len() + 2];
    let (kept0, real0) = keep(a, &counts[1], &mut changed0);
    let (kept1, real1) = keep(b, &counts[0], &mut changed1);

    let diagonals = kept0.len() + kept1.len() + 3;
    let mut too_expensive = 1usize;
    let mut left_over = diagonals;
    while left_over != 0 {
        too_expensive <<= 1;
        left_over >>= 2;
    }
    let mut search = Search {
        xv: &kept0,
        yv: &kept1,
        forward: vec![0; diagonals],
        backward: vec![0; diagonals],
        offset: kept1.len() as isize + 1,
        too_expensive: too_expensive.max(4096),
        changed0: &mut changed0,
        changed1: &mut changed1,
        real0: &real0,
        real1: &real1,
    };
    search.split(0, kept0.len() as isize, 0, kept1.len() as isize, false);

    shift(&mut changed0, &changed1, a);
    shift(&mut changed1, &changed0, b);

    let mut script = Vec::new();
    let (mut i0, mut i1) = (0, 0);
    while i0 < a.len() || i1 < b.len() {
        if changed0[i0 + 1] || changed1[i1 + 1] {
            let (line0, line1) = (i0, i1);
            while changed0[i0 + 1] {
                i0 += 1;
            }
            while changed1[i1 + 1] {
                i1 += 1;
            }
            script.push(Change {
                line0: line0 + prefix,
                line1: line1 + prefix,
                deleted: i0 - line0,
                inserted: i1 - line1,
            });
        }
        i0 += 1;
        i1 += 1;
    }
    script
}

/// 견줄 줄만 남긴다. 저쪽에 없는 줄은 바로 "바뀜"으로 치고, 너무 흔한 줄(빈 줄 같은 것)은
/// 바뀐 줄들 사이에 끼어 있을 때 함께 솎아낸다. 남긴 줄의 번호와 원래 자리를 돌려준다.
fn keep(lines: &[u32], other_counts: &[usize], changed: &mut [bool]) -> (Vec<u32>, Vec<usize>) {
    let end = lines.len();
    let mut many = 5;
    let mut tem = end / 64;
    loop {
        tem >>= 2;
        if tem == 0 {
            break;
        }
        many *= 2;
    }
    // 0: 남김, 1: 솎아냄, 2: 일단 솎아냄.
    let mut discards: Vec<u8> = lines
        .iter()
        .map(|class| match other_counts[*class as usize] {
            0 => 1,
            matches if matches > many => 2,
            _ => 0,
        })
        .collect();

    let mut i = 0;
    while i < end {
        if discards[i] == 2 {
            // 솎아낸 줄들의 한가운데가 아니면 되살린다.
            discards[i] = 0;
        } else if discards[i] != 0 {
            let mut j = i;
            let mut provisional = 0;
            while j < end {
                if discards[j] == 0 {
                    break;
                }
                if discards[j] == 2 {
                    provisional += 1;
                }
                j += 1;
            }
            while j > i && discards[j - 1] == 2 {
                j -= 1;
                discards[j] = 0;
                provisional -= 1;
            }
            let length = j - i;
            if provisional * 4 > length {
                while j > i {
                    j -= 1;
                    if discards[j] == 2 {
                        discards[j] = 0;
                    }
                }
            } else {
                let mut minimum = 1;
                let mut tem = length >> 2;
                loop {
                    tem >>= 2;
                    if tem == 0 {
                        break;
                    }
                    minimum <<= 1;
                }
                minimum += 1;
                let mut consec = 0usize;
                let mut j = 0isize;
                while (j as usize) < length {
                    let at = i + j as usize;
                    if discards[at] != 2 {
                        consec = 0;
                    } else {
                        consec += 1;
                        if minimum == consec {
                            // 이 줄들의 처음으로 돌아가 모두 되살린다.
                            j -= consec as isize;
                        } else if minimum < consec {
                            discards[at] = 0;
                        }
                    }
                    j += 1;
                }
                let mut consec = 0;
                for j in 0..length {
                    if j >= 8 && discards[i + j] == 1 {
                        break;
                    }
                    match discards[i + j] {
                        2 => {
                            consec = 0;
                            discards[i + j] = 0;
                        }
                        0 => consec = 0,
                        _ => consec += 1,
                    }
                    if consec == 3 {
                        break;
                    }
                }
                i += length - 1;
                let mut consec = 0;
                for j in 0..length {
                    if j >= 8 && discards[i - j] == 1 {
                        break;
                    }
                    match discards[i - j] {
                        2 => {
                            consec = 0;
                            discards[i - j] = 0;
                        }
                        0 => consec = 0,
                        _ => consec += 1,
                    }
                    if consec == 3 {
                        break;
                    }
                }
            }
        }
        i += 1;
    }

    let mut kept = Vec::new();
    let mut real = Vec::new();
    for (index, class) in lines.iter().enumerate() {
        if discards[index] == 0 {
            kept.push(*class);
            real.push(index);
        } else {
            changed[index + 1] = true;
        }
    }
    (kept, real)
}

struct Search<'a> {
    xv: &'a [u32],
    yv: &'a [u32],
    /// 대각선마다 앞에서부터 가장 멀리 간 x. 칸 `d + offset`이 대각선 d다.
    forward: Vec<isize>,
    /// 대각선마다 뒤에서부터 가장 멀리 온 x.
    backward: Vec<isize>,
    offset: isize,
    too_expensive: usize,
    changed0: &'a mut [bool],
    changed1: &'a mut [bool],
    real0: &'a [usize],
    real1: &'a [usize],
}

struct Middle {
    x: isize,
    y: isize,
    low_minimal: bool,
    high_minimal: bool,
}

impl Search<'_> {
    fn same(&self, x: isize, y: isize) -> bool {
        self.xv[x as usize] == self.yv[y as usize]
    }

    /// 구간을 가운데 뱀에서 둘로 나눠 가며 바뀐 줄을 표시한다.
    fn split(
        &mut self,
        mut xoff: isize,
        mut xlim: isize,
        mut yoff: isize,
        mut ylim: isize,
        mut find_minimal: bool,
    ) {
        loop {
            while xoff < xlim && yoff < ylim && self.same(xoff, yoff) {
                xoff += 1;
                yoff += 1;
            }
            while xoff < xlim && yoff < ylim && self.same(xlim - 1, ylim - 1) {
                xlim -= 1;
                ylim -= 1;
            }
            if xoff == xlim {
                for y in yoff..ylim {
                    self.changed1[self.real1[y as usize] + 1] = true;
                }
                return;
            }
            if yoff == ylim {
                for x in xoff..xlim {
                    self.changed0[self.real0[x as usize] + 1] = true;
                }
                return;
            }
            let middle = self.middle(xoff, xlim, yoff, ylim, find_minimal);
            self.split(xoff, middle.x, yoff, middle.y, middle.low_minimal);
            xoff = middle.x;
            yoff = middle.y;
            find_minimal = middle.high_minimal;
        }
    }

    fn middle(
        &mut self,
        xoff: isize,
        xlim: isize,
        yoff: isize,
        ylim: isize,
        find_minimal: bool,
    ) -> Middle {
        let offset = self.offset;
        let at = |d: isize| (d + offset) as usize;
        let dmin = xoff - ylim;
        let dmax = xlim - yoff;
        let fmid = xoff - yoff;
        let bmid = xlim - ylim;
        let (mut fmin, mut fmax) = (fmid, fmid);
        let (mut bmin, mut bmax) = (bmid, bmid);
        let odd = (fmid - bmid) & 1 != 0;
        self.forward[at(fmid)] = xoff;
        self.backward[at(bmid)] = xlim;
        let mut cost = 1;
        loop {
            // 앞에서부터의 탐색을 대각선마다 한 걸음 넓힌다.
            if fmin > dmin {
                fmin -= 1;
                self.forward[at(fmin - 1)] = -1;
            } else {
                fmin += 1;
            }
            if fmax < dmax {
                fmax += 1;
                self.forward[at(fmax + 1)] = -1;
            } else {
                fmax -= 1;
            }
            let mut d = fmax;
            while d >= fmin {
                let low = self.forward[at(d - 1)];
                let high = self.forward[at(d + 1)];
                let mut x = if low < high { high } else { low + 1 };
                let mut y = x - d;
                while x < xlim && y < ylim && self.same(x, y) {
                    x += 1;
                    y += 1;
                }
                self.forward[at(d)] = x;
                if odd && bmin <= d && d <= bmax && self.backward[at(d)] <= x {
                    return Middle {
                        x,
                        y,
                        low_minimal: true,
                        high_minimal: true,
                    };
                }
                d -= 2;
            }
            // 뒤에서부터의 탐색도 같게 넓힌다.
            if bmin > dmin {
                bmin -= 1;
                self.backward[at(bmin - 1)] = isize::MAX;
            } else {
                bmin += 1;
            }
            if bmax < dmax {
                bmax += 1;
                self.backward[at(bmax + 1)] = isize::MAX;
            } else {
                bmax -= 1;
            }
            let mut d = bmax;
            while d >= bmin {
                let low = self.backward[at(d - 1)];
                let high = self.backward[at(d + 1)];
                let mut x = if low < high { low } else { high - 1 };
                let mut y = x - d;
                while xoff < x && yoff < y && self.same(x - 1, y - 1) {
                    x -= 1;
                    y -= 1;
                }
                self.backward[at(d)] = x;
                if !odd && fmin <= d && d <= fmax && x <= self.forward[at(d)] {
                    return Middle {
                        x,
                        y,
                        low_minimal: true,
                        high_minimal: true,
                    };
                }
                d -= 2;
            }
            if !find_minimal && cost >= self.too_expensive {
                // 너무 오래 걸린다. 가장 멀리 간 대각선에서 끊고 양쪽을 따로 푼다 (가장 짧은 답이 아닐 수 있다).
                let mut forward_best = -1;
                let mut forward_x = 0;
                let mut d = fmax;
                while d >= fmin {
                    let mut x = self.forward[at(d)].min(xlim);
                    let mut y = x - d;
                    if ylim < y {
                        x = ylim + d;
                        y = ylim;
                    }
                    if forward_best < x + y {
                        forward_best = x + y;
                        forward_x = x;
                    }
                    d -= 2;
                }
                let mut backward_best = isize::MAX;
                let mut backward_x = 0;
                let mut d = bmax;
                while d >= bmin {
                    let mut x = self.backward[at(d)].max(xoff);
                    let mut y = x - d;
                    if y < yoff {
                        x = yoff + d;
                        y = yoff;
                    }
                    if x + y < backward_best {
                        backward_best = x + y;
                        backward_x = x;
                    }
                    d -= 2;
                }
                return if (xlim + ylim) - backward_best < forward_best - (xoff + yoff) {
                    Middle {
                        x: forward_x,
                        y: forward_best - forward_x,
                        low_minimal: true,
                        high_minimal: false,
                    }
                } else {
                    Middle {
                        x: backward_x,
                        y: backward_best - backward_x,
                        low_minimal: false,
                        high_minimal: true,
                    }
                };
            }
            cost += 1;
        }
    }
}

/// 바뀐 구간을 민다. `a b [c b] d`와 `a [b c] b d`는 같은 차이인데, 뒤로 끝까지 민 것을 고르고
/// 저쪽 파일의 바뀐 구간과 맞닿을 수 있으면 거기에 맞춘다.
fn shift(changed: &mut [bool], other: &[bool], equivs: &[u32]) {
    let end = equivs.len() as isize;
    let at = |line: isize| (line + 1) as usize;
    let other_at = |line: isize| other.get((line + 1) as usize).copied().unwrap_or(false);
    let (mut i, mut j) = (0isize, 0isize);
    loop {
        // 다음 바뀐 구간의 처음을 찾는다. 저쪽 파일의 같은 자리도 따라간다.
        while i < end && !changed[at(i)] {
            while other_at(j) {
                j += 1;
            }
            j += 1;
            i += 1;
        }
        if i == end {
            break;
        }
        let mut start = i;
        loop {
            i += 1;
            if !changed[at(i)] {
                break;
            }
        }
        while other_at(j) {
            j += 1;
        }
        let mut corresponding;
        loop {
            let run = i - start;
            // 앞의 안 바뀐 줄이 구간의 마지막 줄과 같으면 구간을 앞으로 당긴다. 앞 구간과 붙을 수 있다.
            while start > 0 && equivs[(start - 1) as usize] == equivs[(i - 1) as usize] {
                start -= 1;
                changed[at(start)] = true;
                i -= 1;
                changed[at(i)] = false;
                while changed[at(start - 1)] {
                    start -= 1;
                }
                loop {
                    j -= 1;
                    if !other_at(j) {
                        break;
                    }
                }
            }
            corresponding = if other_at(j - 1) { i } else { end };
            // 구간의 첫 줄이 뒤의 안 바뀐 줄과 같으면 구간을 뒤로 민다.
            while i != end && equivs[start as usize] == equivs[i as usize] {
                changed[at(start)] = false;
                start += 1;
                changed[at(i)] = true;
                i += 1;
                while changed[at(i)] {
                    i += 1;
                }
                loop {
                    j += 1;
                    if !other_at(j) {
                        break;
                    }
                    corresponding = i;
                }
            }
            if run == i - start {
                break;
            }
        }
        // 저쪽의 바뀐 구간과 맞닿는 자리가 있었으면 거기로 되돌린다.
        while corresponding < i {
            start -= 1;
            changed[at(start)] = true;
            i -= 1;
            changed[at(i)] = false;
            loop {
                j -= 1;
                if !other_at(j) {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(left: &str, right: &str) -> Vec<(usize, usize, usize, usize)> {
        let numbers = |text: &str| text.bytes().map(u32::from).collect::<Vec<_>>();
        compare(&numbers(left), &numbers(right), 0, 0)
            .into_iter()
            .map(|change| (change.line0, change.deleted, change.line1, change.inserted))
            .collect()
    }

    /// 차이를 왼쪽에 적용하면 오른쪽이 되는가.
    fn applies(left: &str, right: &str) {
        let numbers = |text: &str| text.bytes().map(u32::from).collect::<Vec<_>>();
        let (a, b) = (numbers(left), numbers(right));
        let mut made = Vec::new();
        let mut at = 0;
        for change in compare(&a, &b, 0, 0) {
            made.extend_from_slice(&a[at..change.line0]);
            assert_eq!(made.len(), change.line1, "{left} -> {right}");
            made.extend_from_slice(&b[change.line1..change.line1 + change.inserted]);
            at = change.line0 + change.deleted;
        }
        made.extend_from_slice(&a[at..]);
        assert_eq!(made, b, "{left} -> {right}");
    }

    #[test]
    fn finds_changes_insertions_and_deletions() {
        assert_eq!(script("abc", "abc"), []);
        assert_eq!(script("abc", "aXc"), [(1, 1, 1, 1)]);
        assert_eq!(script("abc", "abXc"), [(2, 0, 2, 1)]);
        assert_eq!(script("abc", "ac"), [(1, 1, 1, 0)]);
        assert_eq!(script("", "ab"), [(0, 0, 0, 2)]);
        assert_eq!(script("ab", ""), [(0, 2, 0, 0)]);
        assert_eq!(script("abcdefgh", "aBcdefGh"), [(1, 1, 1, 1), (6, 1, 6, 1)]);
    }

    #[test]
    fn a_repeated_line_is_added_as_late_as_possible() {
        // `a } b }`에 `c }`를 붙이면 마지막 두 줄이 더해진 것으로 본다.
        assert_eq!(script("a}b}", "a}b}c}"), [(4, 0, 4, 2)]);
        assert_eq!(script("xaay", "xaaay"), [(3, 0, 3, 1)]);
    }

    #[test]
    fn every_script_turns_the_left_into_the_right() {
        let words = [
            "",
            "a",
            "ab",
            "ba",
            "abcabba",
            "cbabac",
            "aaaa",
            "aabaa",
            "abababab",
            "xyzzy",
            "the quick brown fox",
            "the quack brown fix jumps",
            "mississippi",
            "missouri",
        ];
        for left in words {
            for right in words {
                applies(left, right);
            }
        }
        let long_left: String = (0..3000)
            .map(|n| char::from(b'a' + (n * 7 % 23) as u8))
            .collect();
        let long_right: String = (0..3100)
            .map(|n| char::from(b'a' + (n * 5 % 19) as u8))
            .collect();
        applies(&long_left, &long_right);
    }
}
