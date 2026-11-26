//! Дизассемблер 8080 (мнемоники Intel).

const R: [&str; 8] = ["B", "C", "D", "E", "H", "L", "M", "A"];
const RP: [&str; 4] = ["B", "D", "H", "SP"];
const RP2: [&str; 4] = ["B", "D", "H", "PSW"];
const CC: [&str; 8] = ["NZ", "Z", "NC", "C", "PO", "PE", "P", "M"];
const ALU: [&str; 8] = ["ADD", "ADC", "SUB", "SBB", "ANA", "XRA", "ORA", "CMP"];
const ALUI: [&str; 8] = ["ADI", "ACI", "SUI", "SBI", "ANI", "XRI", "ORI", "CPI"];

/// Возвращает (текст, длина команды в байтах).
pub fn disasm(rd: &dyn Fn(u16) -> u8, pc: u16) -> (String, u16) {
    let op = rd(pc);
    let d = ((op >> 3) & 7) as usize;
    let s = (op & 7) as usize;
    let rp = ((op >> 4) & 3) as usize;
    let b = rd(pc.wrapping_add(1));
    let w = b as u16 | (rd(pc.wrapping_add(2)) as u16) << 8;
    let one = |t: &str| (t.to_string(), 1u16);

    match op {
        0x76 => one("HLT"),
        0x40..=0x7F => (format!("MOV   {},{}", R[d], R[s]), 1),
        0x80..=0xBF => (format!("{:<5} {}", ALU[d], R[s]), 1),
        0x00 | 0x08 | 0x10 | 0x18 | 0x20 | 0x28 | 0x30 | 0x38 => one("NOP"),
        0x01 | 0x11 | 0x21 | 0x31 => (format!("LXI   {},{:04X}H", RP[rp], w), 3),
        0x09 | 0x19 | 0x29 | 0x39 => (format!("DAD   {}", RP[rp]), 1),
        0x02 => one("STAX  B"),
        0x12 => one("STAX  D"),
        0x0A => one("LDAX  B"),
        0x1A => one("LDAX  D"),
        0x22 => (format!("SHLD  {:04X}H", w), 3),
        0x2A => (format!("LHLD  {:04X}H", w), 3),
        0x32 => (format!("STA   {:04X}H", w), 3),
        0x3A => (format!("LDA   {:04X}H", w), 3),
        0x03 | 0x13 | 0x23 | 0x33 => (format!("INX   {}", RP[rp]), 1),
        0x0B | 0x1B | 0x2B | 0x3B => (format!("DCX   {}", RP[rp]), 1),
        _ if op & 0xC7 == 0x04 => (format!("INR   {}", R[d]), 1),
        _ if op & 0xC7 == 0x05 => (format!("DCR   {}", R[d]), 1),
        _ if op & 0xC7 == 0x06 => (format!("MVI   {},{:02X}H", R[d], b), 2),
        0x07 => one("RLC"),
        0x0F => one("RRC"),
        0x17 => one("RAL"),
        0x1F => one("RAR"),
        0x27 => one("DAA"),
        0x2F => one("CMA"),
        0x37 => one("STC"),
        0x3F => one("CMC"),
        0xC3 | 0xCB => (format!("JMP   {:04X}H", w), 3),
        0xC9 | 0xD9 => one("RET"),
        0xCD | 0xDD | 0xED | 0xFD => (format!("CALL  {:04X}H", w), 3),
        0xD3 => (format!("OUT   {:02X}H", b), 2),
        0xDB => (format!("IN    {:02X}H", b), 2),
        0xE3 => one("XTHL"),
        0xE9 => one("PCHL"),
        0xEB => one("XCHG"),
        0xF3 => one("DI"),
        0xFB => one("EI"),
        0xF9 => one("SPHL"),
        _ if op & 0xC7 == 0xC0 => (format!("R{}", CC[d]), 1),
        _ if op & 0xC7 == 0xC2 => (format!("J{:<4} {:04X}H", CC[d], w), 3),
        _ if op & 0xC7 == 0xC4 => (format!("C{:<4} {:04X}H", CC[d], w), 3),
        _ if op & 0xCF == 0xC1 => (format!("POP   {}", RP2[rp]), 1),
        _ if op & 0xCF == 0xC5 => (format!("PUSH  {}", RP2[rp]), 1),
        _ if op & 0xC7 == 0xC6 => (format!("{:<5} {:02X}H", ALUI[d], b), 2),
        _ => (format!("RST   {}", d), 1),
    }
}
