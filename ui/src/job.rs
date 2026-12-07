//! What a G-code file says about its tools, read once as a stream.
//!
//! The machine only reports "line N of the file", so the index maps tool
//! changes to line numbers counted exactly as the firmware counts them.

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Tool {
    pub number: i32,
    pub name: String,
    pub diameter: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub tool: i32,
    /// 1-based line of the M6
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Index {
    pub file: String,
    pub bytes: u32,
    pub lines: u32,
    pub tools: Vec<Tool>,
    /// Tool changes that really change the tool, in order
    pub steps: Vec<Step>,
    /// Lowest X and Y the program goes to in absolute work coordinates
    pub origin: Option<(f32, f32)>,
}

/// Where in the job the machine is.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Place {
    /// Step being cut, None before the first tool change
    pub step: Option<usize>,
    pub next: Option<usize>,
    /// 0..1 from the start of this step to the next tool change (or the end)
    pub leg: f32,
    /// 0..1 of the whole job
    pub total: f32,
}

impl Index {
    pub fn tool(&self, n: i32) -> Option<&Tool> {
        self.tools.iter().find(|t| t.number == n)
    }
    /// `waiting` is the tool the machine is asking for right now.
    pub fn place(&self, line: i32, waiting: Option<i32>) -> Place {
        let l = line.max(0) as u32;
        let total = (l as f32 / self.lines.max(1) as f32).clamp(0.0, 1.0);
        if let Some(w) = waiting {
            // The M6 being waited on has been read but not executed, so the
            // reported line is still just before it.
            let from = self.steps.iter().take_while(|s| s.line < l).count().saturating_sub(1);
            if let Some(i) = (from..self.steps.len()).find(|&i| self.steps[i].tool == w && self.steps[i].line + 1 >= l) {
                return Place { step: i.checked_sub(1), next: Some(i), leg: 1.0, total };
            }
        }
        let cur = self.steps.iter().rposition(|s| s.line <= l);
        let next = cur.map_or(0, |c| c + 1);
        let next = (next < self.steps.len()).then_some(next);
        let a = cur.map_or(0, |c| self.steps[c].line);
        let b = next.map_or(self.lines, |n| self.steps[n].line);
        let leg = if b > a { (l.saturating_sub(a)) as f32 / (b - a) as f32 } else { 1.0 };
        Place { step: cur, next, leg: leg.clamp(0.0, 1.0), total }
    }
}

/// Feed it the file in pieces of any size.
#[derive(Default)]
pub struct Indexer {
    line: Vec<u8>,
    overflow: bool,
    idx: Index,
    last: Option<i32>,
    ended: bool,
    relative: bool,
    lo: [f32; 2],
}

impl Indexer {
    pub fn new(file: &str) -> Indexer {
        Indexer { idx: Index { file: file.into(), ..Default::default() }, lo: [f32::MAX; 2], ..Default::default() }
    }
    pub fn feed(&mut self, data: &[u8]) {
        self.idx.bytes += data.len() as u32;
        for &b in data {
            match b {
                b'\n' => self.flush(),
                b'\r' => {}
                _ if self.line.len() < 400 => self.line.push(b),
                _ => self.overflow = true,
            }
        }
        self.ended = data.last() != Some(&b'\n');
    }
    pub fn finish(mut self) -> Index {
        if self.ended && !self.line.is_empty() {
            self.flush();
        }
        if self.lo[0] < 1e8 && self.lo[1] < 1e8 {
            self.idx.origin = Some((self.lo[0], self.lo[1]));
        }
        // Only list tools the job uses, in order of first use, then the rest.
        for s in &self.idx.steps {
            if !self.idx.tools.iter().any(|t| t.number == s.tool) {
                self.idx.tools.push(Tool { number: s.tool, ..Default::default() });
            }
        }
        self.idx
    }
    fn flush(&mut self) {
        self.idx.lines += 1;
        let l = std::mem::take(&mut self.line);
        let long = std::mem::take(&mut self.overflow);
        if l.first().is_some_and(|c| matches!(c, b'(' | b';')) {
            if !long || self.idx.lines < 200 {
                self.comment(&String::from_utf8_lossy(&l));
            }
        } else {
            self.bounds(&l);
        }
        if l.first().is_some_and(|c| matches!(c, b'(' | b';')) {
        } else if l.iter().any(|c| matches!(c, b'M' | b'm')) && l.iter().any(|c| matches!(c, b'T' | b't')) {
            if let Some(t) = m6(&l) {
                // M6 to the tool already loaded is a no-op in the firmware.
                if self.last != Some(t) && self.idx.steps.len() < 200 {
                    self.idx.steps.push(Step { tool: t, line: self.idx.lines });
                    self.last = Some(t);
                }
            }
        }
        // Keep the allocation for the next line.
        self.line = l;
        self.line.clear();
    }
    /// Track the lowest X and Y of absolute moves (not machine-coordinate ones).
    fn bounds(&mut self, l: &[u8]) {
        let mut xy = [None; 2];
        let mut g53 = false;
        for (c, v) in words(l) {
            match c {
                b'G' if v == 90.0 => self.relative = false,
                b'G' if v == 91.0 => self.relative = true,
                b'G' if v == 53.0 || v == 28.0 || v == 30.0 || v == 92.0 || (10.0..=10.9).contains(&v) => g53 = true,
                b'X' => xy[0] = Some(v),
                b'Y' => xy[1] = Some(v),
                _ => {}
            }
        }
        if g53 || self.relative {
            return;
        }
        for i in 0..2 {
            if let Some(v) = xy[i] {
                self.lo[i] = self.lo[i].min(v);
            }
        }
    }
    fn comment(&mut self, s: &str) {
        let t = tool_comment(s);
        if let Some(t) = t {
            if t.number >= 0 && self.idx.tools.len() < 64 && !self.idx.tools.iter().any(|x| x.number == t.number) {
                self.idx.tools.push(t);
            }
        }
    }
}

/// Letter and number pairs of a line, comments left out.
fn words(l: &[u8]) -> impl Iterator<Item = (u8, f32)> + '_ {
    let mut i = 0;
    let mut depth = 0;
    std::iter::from_fn(move || {
        while i < l.len() {
            let c = l[i].to_ascii_uppercase();
            i += 1;
            match c {
                b'(' => depth += 1,
                b')' => depth -= 1,
                b';' => return None,
                b'A'..=b'Z' if depth <= 0 => {
                    while i < l.len() && l[i] == b' ' {
                        i += 1;
                    }
                    let s = i;
                    while i < l.len() && (l[i].is_ascii_digit() || matches!(l[i], b'.' | b'-' | b'+')) {
                        i += 1;
                    }
                    if let Ok(v) = std::str::from_utf8(&l[s..i]).unwrap_or("").parse::<f32>() {
                        return Some((c, v));
                    }
                }
                _ => {}
            }
        }
        None
    })
}

/// `M6 T1`, `T2M6`, `N10 T3 M06 (note)` → tool number.
fn m6(l: &[u8]) -> Option<i32> {
    let (mut tool, mut has, mut depth) = (None, false, 0);
    let mut i = 0;
    while i < l.len() {
        let c = l[i].to_ascii_uppercase();
        i += 1;
        match c {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b';' => break,
            b'A'..=b'Z' if depth <= 0 => {
                let s = i;
                while i < l.len() && (l[i].is_ascii_digit() || matches!(l[i], b'.' | b'-' | b'+' | b' ')) {
                    // Spaces may separate letter and number, but not numbers.
                    if l[i] == b' ' && i > s && l[i - 1] != b' ' {
                        break;
                    }
                    i += 1;
                }
                let n = std::str::from_utf8(&l[s..i]).unwrap_or("").trim();
                match c {
                    b'M' if n.parse::<f32>() == Ok(6.0) => has = true,
                    b'T' => tool = n.parse::<f32>().ok().map(|v| v as i32),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if has { tool } else { None }
}

fn field<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    s.split('|').find_map(|p| p.trim().strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().trim_end_matches(')'))
}

/// Tool tables as written by Makera Studio (`;@MKR|TOOL|…`), FreeCAD
/// (`(@FC|TOOL|…)`) and Fusion 360 (`(T1  name  D=3.175 … - flat end mill)`).
pub fn tool_comment(s: &str) -> Option<Tool> {
    let s = s.trim_matches(|c: char| matches!(c, '(' | ')' | ';') || c.is_whitespace());
    if s.contains("|TOOL|") {
        let number = field(s, "number")?.parse().ok()?;
        let raw = field(s, "name").filter(|n| !n.is_empty()).or_else(|| field(s, "type")).unwrap_or("");
        return Some(Tool {
            number,
            name: tidy(raw, field(s, "type").unwrap_or("")),
            diameter: field(s, "diameter").and_then(|d| d.parse().ok()).unwrap_or(0.0),
        });
    }
    let rest = s.strip_prefix('T').or_else(|| s.strip_prefix('t'))?;
    let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let number = n.parse().ok()?;
    let rest = &rest[n.len()..];
    if !rest.starts_with([' ', ':', ',', '-', '\t']) {
        return None;
    }
    let at = rest.find("D=")?;
    let d: String = rest[at + 2..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let kind = rest.rsplit(" - ").next().unwrap_or("").trim();
    Some(Tool { number, name: tidy(rest[..at].split("  ").map(str::trim).find(|p| !p.is_empty()).unwrap_or(""), kind), diameter: d.parse().unwrap_or(0.0) })
}

/// A short name the device font can draw.
fn tidy(name: &str, kind: &str) -> String {
    let drawable = |s: &str| !s.is_empty() && s.chars().all(|c| (c as u32) < 0x180);
    let name = name.trim_matches(|c: char| matches!(c, '-' | ' ' | ':'));
    if drawable(name) {
        return name.chars().take(40).collect();
    }
    let all = format!("{name} {kind}").to_lowercase();
    for (k, v) in [
        ("平头", "Flat end mill"), ("平底", "Flat end mill"), ("球头", "Ball end mill"), ("球刀", "Ball end mill"),
        ("圆鼻", "Bull nose mill"), ("倒角", "Chamfer mill"), ("钻", "Drill"), ("雕刻", "Engraving bit"),
        ("螺纹", "Thread mill"), ("锥", "Tapered mill"),
    ] {
        if all.contains(k) {
            return v.into();
        }
    }
    if drawable(kind) {
        let mut c = kind.chars();
        return c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    }
    String::new()
}

/// One entry of `ls -e -s`: name, size, timestamp.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub size: u32,
    pub stamp: u64,
}
pub fn parse_ls(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            if p.len() != 3 || p[0].starts_with(['.', '<']) || p[0].ends_with('/') {
                return None;
            }
            Some(Entry { name: p[0].replace('\x01', " "), size: p[1].parse().ok()?, stamp: p[2].parse().ok()? })
        })
        .collect()
}
pub fn is_gcode(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".nc", ".cnc", ".gcode", ".tap", ".ngc", ".gc", ".g"].iter().any(|e| n.ends_with(e))
}

/// File name from the `progress` answer.
pub fn parse_progress(text: &str) -> Option<String> {
    let a = text.find("file: ")? + 6;
    let e = a + text[a..].rfind(" % complete")?;
    let s = &text[a..e];
    Some(s[..s.rfind(", ")?].trim().to_string())
}

// ---- QuickLZ level 3 -------------------------------------------------------

/// Makera stores uploads as `[u32 BE length][QuickLZ block]…[u16 sum]`. This
/// turns such a stream back into text; plain files pass straight through.
pub struct Unpacker {
    buf: Vec<u8>,
    mode: Option<bool>,
}
impl Default for Unpacker {
    fn default() -> Self {
        Self::new()
    }
}
impl Unpacker {
    pub fn new() -> Self {
        Self { buf: vec![], mode: None }
    }
    /// Err means a corrupt archive.
    pub fn feed(&mut self, data: &[u8], mut out: impl FnMut(&[u8])) -> Result<(), ()> {
        if self.mode == Some(false) {
            out(data);
            return Ok(());
        }
        self.buf.extend_from_slice(data);
        if self.mode.is_none() {
            if self.buf.len() < 2 {
                return Ok(());
            }
            self.mode = Some(self.buf[..2] == [0, 0]);
            if self.mode == Some(false) {
                out(&std::mem::take(&mut self.buf));
                return Ok(());
            }
        }
        let mut p = 0;
        // Two bytes may be the trailing checksum, never a block.
        while self.buf.len() - p >= 4 {
            let n = u32::from_be_bytes(self.buf[p..p + 4].try_into().unwrap()) as usize;
            if n == 0 || n > 65536 {
                return Err(());
            }
            if self.buf.len() - p < 4 + n {
                break;
            }
            out(&qlz3(&self.buf[p + 4..p + 4 + n]).ok_or(())?);
            p += 4 + n;
        }
        self.buf.drain(..p);
        Ok(())
    }
    /// A plain file of fewer than two bytes is still pending here.
    pub fn finish(self, mut out: impl FnMut(&[u8])) {
        if self.mode.is_none() && !self.buf.is_empty() {
            out(&self.buf);
        }
    }
}

/// Decompress one QuickLZ 1.5 level-3 block.
pub fn qlz3(src: &[u8]) -> Option<Vec<u8>> {
    let flags = *src.first()?;
    let (hdr, clen, dlen) = if flags & 2 != 0 {
        (9, u32::from_le_bytes(src.get(1..5)?.try_into().ok()?) as usize, u32::from_le_bytes(src.get(5..9)?.try_into().ok()?) as usize)
    } else {
        (3, *src.get(1)? as usize, *src.get(2)? as usize)
    };
    if clen > src.len() || dlen > 1 << 20 {
        return None;
    }
    let src = &src[..clen];
    if flags & 1 == 0 {
        return Some(src.get(hdr..hdr + dlen)?.to_vec());
    }
    if flags >> 2 & 3 != 3 {
        return None;
    }
    let rd = |p: usize| -> u32 {
        let mut v = 0;
        for i in 0..4 {
            v |= (src.get(p + i).copied().unwrap_or(0) as u32) << (8 * i);
        }
        v
    };
    let mut out: Vec<u8> = Vec::with_capacity(dlen);
    let (mut p, mut cword) = (hdr, 1u32);
    while out.len() < dlen {
        if cword == 1 {
            if p + 4 > src.len() {
                return None;
            }
            cword = rd(p);
            p += 4;
        }
        if cword & 1 == 1 {
            cword >>= 1;
            let f = rd(p);
            let (off, len, n) = if f & 3 == 0 {
                ((f & 0xff) >> 2, 3, 1)
            } else if f & 2 == 0 {
                ((f & 0xffff) >> 2, 3, 2)
            } else if f & 1 == 0 {
                ((f & 0xffff) >> 6, ((f >> 2) & 15) + 3, 2)
            } else if f & 127 != 3 {
                ((f >> 7) & 0x1ffff, ((f >> 2) & 0x1f) + 2, 3)
            } else {
                (f >> 15, ((f >> 7) & 255) + 3, 4)
            };
            p += n;
            let off = off as usize;
            if off == 0 || off > out.len() || p > src.len() {
                return None;
            }
            for _ in 0..len {
                out.push(out[out.len() - off]);
            }
        } else {
            // The last bytes are stored one per control bit like any literal.
            out.push(*src.get(p)?);
            p += 1;
            cword >>= 1;
        }
    }
    out.truncate(dlen);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(s: &str, chunk: usize) -> Index {
        let mut i = Indexer::new("x");
        for c in s.as_bytes().chunks(chunk) {
            i.feed(c);
        }
        i.finish()
    }

    const JOB: &str = "(ABS-Base)\n(T1  D=3.175 CR=0 - ZMIN=-21.4 - 平头立铣刀)\n(T2  D=2 CR=0 TAPER=118deg - ZMIN=-10 - 钻孔)\nG90\n\nT1 M6\nS10000 M3\nG1 X1\nG1 X2\nT2M6\nG1 X3\nM6 T2\nM600 T9\n(M6 T7)\nG1 X4 ; M6 T8\nN10 T1 M06 (back)\nG1 X5";

    #[test]
    fn steps_and_lines() {
        for chunk in [1, 7, 4096] {
            let i = index(JOB, chunk);
            assert_eq!(i.lines, 17);
            assert_eq!(i.steps, vec![Step { tool: 1, line: 6 }, Step { tool: 2, line: 10 }, Step { tool: 1, line: 16 }]);
            assert_eq!(i.tool(1).unwrap().name, "Flat end mill");
            assert_eq!(i.tool(2).unwrap().name, "Drill");
            assert_eq!(i.tool(2).unwrap().diameter, 2.0);
        }
    }
    #[test]
    fn place_through_the_job() {
        let i = index(JOB, 64);
        assert_eq!(i.place(2, None).step, None);
        assert_eq!(i.place(2, None).next, Some(0));
        let p = i.place(8, None);
        assert_eq!((p.step, p.next), (Some(0), Some(1)));
        assert!((p.leg - 0.5).abs() < 0.01);
        // Waiting for T2: line has not passed the M6 yet.
        let p = i.place(9, Some(2));
        assert_eq!((p.step, p.next, p.leg), (Some(0), Some(1), 1.0));
        // Waiting for T1 the second time, not the first.
        let p = i.place(15, Some(1));
        assert_eq!((p.step, p.next), (Some(1), Some(2)));
        let p = i.place(17, None);
        assert_eq!((p.step, p.next, p.leg, p.total), (Some(2), None, 1.0, 1.0));
        // Waiting for the very first tool.
        let p = i.place(0, Some(1));
        assert_eq!((p.step, p.next), (None, Some(0)));
    }
    #[test]
    fn tool_tables() {
        let t = tool_comment(";@MKR|TOOL|number=3|id=a|name=3.175mm Flat|type=FlatEndMill|diameter=3.175|angle=0").unwrap();
        assert_eq!((t.number, t.name.as_str(), t.diameter), (3, "3.175mm Flat", 3.175));
        let t = tool_comment("(@FC|TOOL|number=4|name=V-Bit 60|vendor=|type=VBit|diameter=6.0)").unwrap();
        assert_eq!((t.number, t.name.as_str(), t.diameter), (4, "V-Bit 60", 6.0));
        let t = tool_comment("(T1  D6*18*50L*3T - 6mm 3-Flute Carbide DLC End Mill  B09S3PJFKB  D=6. CR=0. - ZMIN=-0.1 - flat end mill)").unwrap();
        assert_eq!((t.number, t.diameter), (1, 6.0));
        assert!(t.name.contains("3-Flute"));
        assert!(tool_comment("(Tool path 3)").is_none());
        assert!(tool_comment("(T-slot)").is_none());
    }
    #[test]
    fn listing_and_progress() {
        let l = parse_ls("a\x01b.nc 120 20261201101500\r\ndir/ 0 20261201101500\r\n.hid 1 2\r\n<Idle|x>\r\nc.cnc 5 20261202000000\n");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name, "a b.nc");
        assert!(l[1].stamp > l[0].stamp);
        assert_eq!(parse_progress("file: /sd/gcodes/My, part.nc, 43 % complete, elapsed time: 00:12:04, est time: 00:10:00\r\n").unwrap(), "/sd/gcodes/My, part.nc");
        assert!(parse_progress("Not currently playing").is_none());
    }
    #[test]
    fn garbage_archives_do_not_panic() {
        let mut x = 12345u32;
        for n in 0..3000 {
            let v: Vec<u8> = (0..n % 90)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 24) as u8
                })
                .collect();
            let _ = qlz3(&v);
            let mut u = Unpacker::new();
            let _ = u.feed(&[&[0, 0, 0, (n % 80) as u8][..], &v].concat(), |_| {});
        }
    }
}
