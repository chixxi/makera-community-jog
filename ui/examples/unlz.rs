//! unlz PACKED PLAIN: check the archive reader against a plain copy.
use knob_ui::job::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (p, plain) = (std::fs::read(&a[1]).unwrap(), std::fs::read(&a[2]).unwrap());
    for chunk in [1000, 8192, p.len()] {
        let (mut u, mut out, mut ix) = (Unpacker::new(), vec![], Indexer::new("f"));
        for c in p.chunks(chunk) {
            u.feed(c, |d| {
                out.extend_from_slice(d);
                ix.feed(d);
            })
            .expect("corrupt");
        }
        let ix = ix.finish();
        println!("match {} bytes {} lines {} steps {:?}", out == plain, ix.bytes, ix.lines, ix.steps.iter().map(|s| (s.tool, s.line)).collect::<Vec<_>>());
    }
}
