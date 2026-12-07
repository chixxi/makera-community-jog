//! ESP32-S3 vector (PIE) kernels for the two per-pixel stages, placed in IRAM.
//! All buffers are 16-byte aligned; row windows are multiples of 8 pixels.

use core::arch::global_asm;

#[repr(C, align(16))]
pub struct Consts([u32; 4 * 5]);
const fn splat(v: [u32; 5]) -> Consts {
    let mut o = [0; 20];
    let mut i = 0;
    while i < 20 {
        o[i] = v[i / 4];
        i += 1;
    }
    Consts(o)
}
pub static HALF: Consts = splat([0x00fe_fefe, 0, 0, 0, 0]);
pub static PACK: Consts = splat([0x8080_8080, 0xf800, 0x07e0, 0x001f, 0]);

#[repr(C)]
pub struct OrbRun {
    pub x: i32,
    pub uu: i32,
    pub vv: i32,
    pub dx: i32,
    pub du: i32,
    pub dv: i32,
    pub yy: i32,
    pub rad: *const u32,
    pub tail: *const u8,
    pub w: *const u8,
    pub tone: *const u8,
    /// 256 << 14
    pub centre: i32,
}

#[repr(C, align(16))]
pub struct Dither(pub [[u32; 4]; 4]);

extern "C" {
    /// dst[8n] <- a[4n+1], horizontal 2x.
    pub fn knob_up_even(dst: *mut u32, a: *const u32, n: u32, k: *const Consts);
    /// Same, from the average of two rows.
    pub fn knob_up_odd(dst: *mut u32, a: *const u32, b: *const u32, n: u32, k: *const Consts);
    /// dst[4n] = dst * ia / 256 + add, per byte. k = [add, ia splat].
    pub fn knob_fill(dst: *mut u32, n: u32, k: *const u32);
    /// n + 1 orb samples into every other word of `out`.
    pub fn knob_orb_run(out: *mut u32, n: u32, p: *const OrbRun);
    /// Dither and pack 8n pixels to byte-swapped RGB565. Clobbers src.
    pub fn knob_pack(dst: *mut u16, src: *mut u32, n: u32, k: *const Consts, dither: *const u32);
    /// Reverse 8n 16-bit pixels in place; `end` is one past the last.
    pub fn knob_reverse(start: *mut u32, end: *mut u32, n: u32);
}

global_asm!(
    r#"
    .section .iram1.knob,"ax"
    .align 4
    .global knob_up_even
    .type knob_up_even,@function
knob_up_even:
    entry a1, 32
    ssai 1
    movi.n a6, 4
    wur.sar_byte a6
    ee.vld.128.ip q7, a5, 0
    ee.vld.128.ip q0, a3, 16
    loopnez a4, 1f
    ee.vld.128.ip q1, a3, 16
    ee.src.q q2, q0, q1
    ee.andq q3, q0, q2
    ee.xorq q4, q0, q2
    ee.andq q4, q4, q7
    ee.vsr.32 q4, q4
    ee.vadds.s32 q3, q3, q4
    ee.vzip.32 q0, q3
    ee.vst.128.ip q0, a2, 16
    ee.vst.128.ip q3, a2, 16
    ee.orq q0, q1, q1
1:
    retw.n

    .align 4
    .global knob_up_odd
    .type knob_up_odd,@function
knob_up_odd:
    entry a1, 32
    ssai 1
    movi.n a7, 4
    wur.sar_byte a7
    ee.vld.128.ip q7, a6, 0
    ee.vld.128.ip q0, a3, 16
    ee.vld.128.ip q1, a4, 16
    ee.andq q2, q0, q1
    ee.xorq q0, q0, q1
    ee.andq q0, q0, q7
    ee.vsr.32 q0, q0
    ee.vadds.s32 q0, q0, q2
    loopnez a5, 1f
    ee.vld.128.ip q1, a3, 16
    ee.vld.128.ip q2, a4, 16
    ee.andq q3, q1, q2
    ee.xorq q1, q1, q2
    ee.andq q1, q1, q7
    ee.vsr.32 q1, q1
    ee.vadds.s32 q1, q1, q3
    ee.src.q q2, q0, q1
    ee.andq q3, q0, q2
    ee.xorq q4, q0, q2
    ee.andq q4, q4, q7
    ee.vsr.32 q4, q4
    ee.vadds.s32 q3, q3, q4
    ee.vzip.32 q0, q3
    ee.vst.128.ip q0, a2, 16
    ee.vst.128.ip q3, a2, 16
    ee.orq q0, q1, q1
1:
    retw.n

    .align 4
    .global knob_orb_run
    .type knob_orb_run,@function
knob_orb_run:
    entry a1, 32
    l32i a5, a4, 0
    l32i a6, a4, 4
    l32i a7, a4, 8
    l32i a8, a4, 28
    l32i a9, a4, 36
    l32i a10, a4, 32
    addi a3, a3, 1
    loopnez a3, 1f
    srai a12, a5, 8
    mull a12, a12, a12
    l32i a13, a4, 24
    add a12, a12, a13
    extui a12, a12, 14, 10
    addx4 a12, a12, a8
    l32i a12, a12, 0
    srai a13, a6, 6
    extui a14, a12, 19, 13
    mull a13, a13, a14
    srai a3, a7, 6
    mull a14, a3, a14
    l32i a15, a4, 44
    add a13, a13, a15
    extui a13, a13, 14, 9
    srai a14, a14, 12
    add a14, a14, a10
    addx2 a13, a13, a13
    addx8 a13, a13, a9
    l16ui a15, a13, 6
    extui a12, a12, 9, 10
    add a15, a15, a14
    l8ui a15, a15, 0
    l32i a3, a13, 0
    l16ui a11, a13, 4
    mull a3, a3, a15
    mul.aa.ll a11, a15
    l16ui a15, a13, 14
    l32i a11, a13, 8
    add a15, a15, a14
    l8ui a15, a15, 0
    mull a11, a11, a15
    add a3, a3, a11
    l16ui a11, a13, 12
    mula.aa.ll a11, a15
    l16ui a15, a13, 22
    l32i a11, a13, 16
    add a15, a15, a14
    l8ui a15, a15, 0
    l16ui a13, a13, 20
    mull a11, a11, a15
    mula.aa.ll a13, a15
    add a3, a3, a11
    rsr.acclo a11
    extui a13, a3, 16, 16
    extui a14, a3, 0, 16
    mull a11, a11, a12
    mull a13, a13, a12
    mull a14, a14, a12
    l32i a15, a4, 40
    extui a11, a11, 16, 16
    extui a13, a13, 16, 16
    extui a14, a14, 16, 16
    add a11, a11, a15
    add a13, a13, a15
    add a14, a14, a15
    l8ui a11, a11, 0
    l8ui a13, a13, 0
    l8ui a14, a14, 0
    slli a11, a11, 8
    slli a13, a13, 16
    or a11, a11, a14
    or a13, a13, a11
    s32i a13, a2, 0
    l32i a12, a4, 12
    l32i a13, a4, 16
    l32i a14, a4, 20
    add a5, a5, a12
    add a6, a6, a13
    add a7, a7, a14
    addi a2, a2, 8
1:
    retw.n

    .align 4
    .global knob_fill
    .type knob_fill,@function
knob_fill:
    entry a1, 32
    ssai 8
    ee.vldbc.32.ip q1, a4, 4
    ee.vldbc.32.ip q2, a4, 0
    mov.n a5, a2
    loopnez a3, 1f
    ee.vld.128.ip q0, a2, 16
    ee.vmul.u8 q0, q0, q2
    ee.vadds.s32 q0, q0, q1
    ee.vst.128.ip q0, a5, 16
1:
    retw.n

    .align 4
    .global knob_pack
    .type knob_pack,@function
knob_pack:
    entry a1, 32
    ee.vld.128.ip q7, a6, 0
    ee.vld.128.ip q6, a5, 16
    ee.vld.128.ip q5, a5, 16
    ee.vld.128.ip q4, a5, 16
    ee.vld.128.ip q3, a5, 16
    mov.n a7, a3
    mov.n a8, a3
    slli a9, a4, 1
    loopnez a9, 1f
    ee.vld.128.ip q0, a7, 16
    ee.xorq q0, q0, q6
    ee.vadds.s8 q0, q0, q7
    ee.xorq q0, q0, q6
    ssai 8
    ee.vsr.32 q1, q0
    ee.andq q1, q1, q5
    ssai 5
    ee.vsr.32 q2, q0
    ee.andq q2, q2, q4
    ee.orq q1, q1, q2
    ssai 3
    ee.vsr.32 q0, q0
    ee.andq q0, q0, q3
    ee.orq q0, q0, q1
    ee.vst.128.ip q0, a8, 16
1:
    loopnez a4, 2f
    ee.vld.128.ip q0, a3, 16
    ee.vld.128.ip q1, a3, 16
    ee.vunzip.16 q0, q1
    ee.orq q1, q0, q0
    ee.vunzip.8 q0, q1
    ee.vzip.8 q1, q0
    ee.vst.128.ip q1, a2, 16
2:
    retw.n

    .align 4
    .global knob_reverse
    .type knob_reverse,@function
knob_reverse:
    entry a1, 32
    ssai 16
    loopnez a4, 1f
    addi a3, a3, -8
    l32i.n a5, a2, 0
    l32i.n a6, a2, 4
    l32i.n a7, a3, 0
    l32i.n a8, a3, 4
    src a5, a5, a5
    src a6, a6, a6
    src a7, a7, a7
    src a8, a8, a8
    s32i.n a8, a2, 0
    s32i.n a7, a2, 4
    s32i.n a6, a3, 0
    s32i.n a5, a3, 4
    addi.n a2, a2, 8
1:
    retw.n
"#
);
