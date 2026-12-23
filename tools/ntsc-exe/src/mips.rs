//! Minimal MIPS I (R3000A) disassembler and structural fingerprint, enough
//! to read and align the two retail WipEout executables.

pub const REG: [&str; 32] = [
    "zero", "at", "v0", "v1", "a0", "a1", "a2", "a3", "t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "s0", "s1", "s2",
    "s3", "s4", "s5", "s6", "s7", "t8", "t9", "k0", "k1", "gp", "sp", "fp", "ra",
];

fn r(n: u32) -> &'static str {
    REG[(n & 31) as usize]
}

/// Disassembles one word fetched from `pc`.
pub fn disasm(w: u32, pc: u32) -> String {
    let op = w >> 26;
    let (rs, rt, rd, sh, fun) = ((w >> 21) & 31, (w >> 16) & 31, (w >> 11) & 31, (w >> 6) & 31, w & 63);
    let imm = (w & 0xffff) as i16;
    let uimm = w & 0xffff;
    let target = pc.wrapping_add(4).wrapping_add((imm as i32 as u32) << 2);
    let mem = |n: &str| format!("{n} {}, {}({})", r(rt), imm, r(rs));
    match op {
        0 => match fun {
            0 if w == 0 => "nop".into(),
            0 => format!("sll {}, {}, {}", r(rd), r(rt), sh),
            2 => format!("srl {}, {}, {}", r(rd), r(rt), sh),
            3 => format!("sra {}, {}, {}", r(rd), r(rt), sh),
            4 => format!("sllv {}, {}, {}", r(rd), r(rt), r(rs)),
            6 => format!("srlv {}, {}, {}", r(rd), r(rt), r(rs)),
            7 => format!("srav {}, {}, {}", r(rd), r(rt), r(rs)),
            8 => format!("jr {}", r(rs)),
            9 => format!("jalr {}, {}", r(rd), r(rs)),
            12 => "syscall".into(),
            13 => "break".into(),
            16 => format!("mfhi {}", r(rd)),
            17 => format!("mthi {}", r(rs)),
            18 => format!("mflo {}", r(rd)),
            19 => format!("mtlo {}", r(rs)),
            24 => format!("mult {}, {}", r(rs), r(rt)),
            25 => format!("multu {}, {}", r(rs), r(rt)),
            26 => format!("div {}, {}", r(rs), r(rt)),
            27 => format!("divu {}, {}", r(rs), r(rt)),
            32 => format!("add {}, {}, {}", r(rd), r(rs), r(rt)),
            33 => format!("addu {}, {}, {}", r(rd), r(rs), r(rt)),
            34 => format!("sub {}, {}, {}", r(rd), r(rs), r(rt)),
            35 => format!("subu {}, {}, {}", r(rd), r(rs), r(rt)),
            36 => format!("and {}, {}, {}", r(rd), r(rs), r(rt)),
            37 => format!("or {}, {}, {}", r(rd), r(rs), r(rt)),
            38 => format!("xor {}, {}, {}", r(rd), r(rs), r(rt)),
            39 => format!("nor {}, {}, {}", r(rd), r(rs), r(rt)),
            42 => format!("slt {}, {}, {}", r(rd), r(rs), r(rt)),
            43 => format!("sltu {}, {}, {}", r(rd), r(rs), r(rt)),
            _ => format!(".word 0x{w:08x}"),
        },
        1 => {
            let n = match rt {
                0 => "bltz",
                1 => "bgez",
                16 => "bltzal",
                17 => "bgezal",
                _ => return format!(".word 0x{w:08x}"),
            };
            format!("{n} {}, 0x{target:08x}", r(rs))
        }
        2 => format!("j 0x{:08x}", (pc & 0xf000_0000) | ((w & 0x03ff_ffff) << 2)),
        3 => format!("jal 0x{:08x}", (pc & 0xf000_0000) | ((w & 0x03ff_ffff) << 2)),
        4 => format!("beq {}, {}, 0x{target:08x}", r(rs), r(rt)),
        5 => format!("bne {}, {}, 0x{target:08x}", r(rs), r(rt)),
        6 => format!("blez {}, 0x{target:08x}", r(rs)),
        7 => format!("bgtz {}, 0x{target:08x}", r(rs)),
        8 => format!("addi {}, {}, {}", r(rt), r(rs), imm),
        9 => format!("addiu {}, {}, {}", r(rt), r(rs), imm),
        10 => format!("slti {}, {}, {}", r(rt), r(rs), imm),
        11 => format!("sltiu {}, {}, {}", r(rt), r(rs), imm),
        12 => format!("andi {}, {}, 0x{uimm:x}", r(rt), r(rs)),
        13 => format!("ori {}, {}, 0x{uimm:x}", r(rt), r(rs)),
        14 => format!("xori {}, {}, 0x{uimm:x}", r(rt), r(rs)),
        15 => format!("lui {}, 0x{uimm:x}", r(rt)),
        16 => match rs {
            0 => format!("mfc0 {}, c0_{}", r(rt), rd),
            4 => format!("mtc0 {}, c0_{}", r(rt), rd),
            _ => format!("cop0 0x{w:08x}"),
        },
        18 => match rs {
            0 => format!("mfc2 {}, c2d{}", r(rt), rd),
            2 => format!("cfc2 {}, c2c{}", r(rt), rd),
            4 => format!("mtc2 {}, c2d{}", r(rt), rd),
            6 => format!("ctc2 {}, c2c{}", r(rt), rd),
            _ => format!("gte 0x{:07x}", w & 0x1ff_ffff),
        },
        32 => mem("lb"),
        33 => mem("lh"),
        34 => mem("lwl"),
        35 => mem("lw"),
        36 => mem("lbu"),
        37 => mem("lhu"),
        38 => mem("lwr"),
        40 => mem("sb"),
        41 => mem("sh"),
        42 => mem("swl"),
        43 => mem("sw"),
        46 => mem("swr"),
        50 => format!("lwc2 c2d{}, {}({})", rt, imm, r(rs)),
        58 => format!("swc2 c2d{}, {}({})", rt, imm, r(rs)),
        _ => format!(".word 0x{w:08x}"),
    }
}

/// Structure of an instruction with immediates, branch offsets and jump
/// targets erased, so equal code at different addresses or with different
/// literals fingerprints identically.
pub fn skeleton(w: u32) -> u32 {
    match w >> 26 {
        0 if w & 63 < 4 => w & !(0x1f << 6),
        0 => w,
        2 | 3 => w & 0xfc00_0000,
        _ => w & 0xffff_0000,
    }
}

/// True for instructions whose 16-bit immediate is a plain small constant
/// (the kind a region switch changes).
pub fn imm_value(w: u32) -> Option<i32> {
    match w >> 26 {
        8..=11 => Some((w & 0xffff) as i16 as i32),
        12..=14 => Some((w & 0xffff) as i32),
        _ => None,
    }
}
