//! Ядро процессора Intel 8080.
//!
//! Реализованы все документированные команды. Недокументированные коды
//! (08, 10, 18, 20, 28, 30, 38 — NOP; CB — JMP; D9 — RET; DD/ED/FD — CALL)
//! ведут себя так же, как на реальном кристалле.

pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, val: u8);
    fn port_in(&mut self, port: u8) -> u8;
    fn port_out(&mut self, port: u8, val: u8);
}

pub const FS: u8 = 0x80;
pub const FZ: u8 = 0x40;
pub const FA: u8 = 0x10;
pub const FP: u8 = 0x04;
pub const FC: u8 = 0x01;

const A: usize = 7;

#[derive(Clone, Debug)]
pub struct Cpu {
    /// B, C, D, E, H, L, (индекс 6 не используется — это M), A
    pub r: [u8; 8],
    pub f: u8,
    pub sp: u16,
    pub pc: u16,
    pub inte: bool,
    pub halted: bool,
    pub cycles: u64,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

fn pair(h: u8, l: u8) -> u16 {
    (h as u16) << 8 | l as u16
}

impl Cpu {
    pub fn new() -> Self {
        Cpu { r: [0; 8], f: 0x02, sp: 0, pc: 0, inte: false, halted: false, cycles: 0 }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn bc(&self) -> u16 {
        pair(self.r[0], self.r[1])
    }
    pub fn de(&self) -> u16 {
        pair(self.r[2], self.r[3])
    }
    pub fn hl(&self) -> u16 {
        pair(self.r[4], self.r[5])
    }
    fn set_hl(&mut self, v: u16) {
        self.r[4] = (v >> 8) as u8;
        self.r[5] = v as u8;
    }

    fn rp(&self, i: u8) -> u16 {
        match i {
            0 => self.bc(),
            1 => self.de(),
            2 => self.hl(),
            _ => self.sp,
        }
    }
    fn set_rp(&mut self, i: u8, v: u16) {
        match i {
            0 => {
                self.r[0] = (v >> 8) as u8;
                self.r[1] = v as u8
            }
            1 => {
                self.r[2] = (v >> 8) as u8;
                self.r[3] = v as u8
            }
            2 => self.set_hl(v),
            _ => self.sp = v,
        }
    }

    fn fetch<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    fn fetch16<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = self.fetch(bus);
        let hi = self.fetch(bus);
        pair(hi, lo)
    }
    fn push16<B: Bus>(&mut self, bus: &mut B, v: u16) {
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, (v >> 8) as u8);
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, v as u8);
    }
    fn pop16<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = bus.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        let hi = bus.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        pair(hi, lo)
    }

    fn get_r<B: Bus>(&self, bus: &mut B, i: usize) -> u8 {
        if i == 6 {
            bus.read(self.hl())
        } else {
            self.r[i]
        }
    }
    fn set_r<B: Bus>(&mut self, bus: &mut B, i: usize, v: u8) {
        if i == 6 {
            bus.write(self.hl(), v)
        } else {
            self.r[i] = v
        }
    }

    fn set_flags(&mut self, v: u8, cy: bool, ac: bool) {
        let mut f = 0x02 | (v & FS);
        if v == 0 {
            f |= FZ;
        }
        if v.count_ones() & 1 == 0 {
            f |= FP;
        }
        if cy {
            f |= FC;
        }
        if ac {
            f |= FA;
        }
        self.f = f;
    }

    fn carry(&self) -> u8 {
        self.f & FC
    }

    fn add(&mut self, v: u8, c: u8) {
        let a = self.r[A];
        let res = a as u16 + v as u16 + c as u16;
        let ac = (a & 0xF) + (v & 0xF) + c > 0xF;
        self.set_flags(res as u8, res > 0xFF, ac);
        self.r[A] = res as u8;
    }

    /// Вычитание реализовано как сложение с дополнением, как в самом 8080.
    fn sub(&mut self, v: u8, borrow: u8, store: bool) {
        let a = self.r[A];
        let nv = !v;
        let c = 1 - borrow;
        let res = a as u16 + nv as u16 + c as u16;
        let ac = (a & 0xF) + (nv & 0xF) + c > 0xF;
        self.set_flags(res as u8, res <= 0xFF, ac);
        if store {
            self.r[A] = res as u8;
        }
    }

    fn alu(&mut self, op: usize, v: u8) {
        let a = self.r[A];
        match op {
            0 => self.add(v, 0),
            1 => {
                let c = self.carry();
                self.add(v, c)
            }
            2 => self.sub(v, 0, true),
            3 => {
                let c = self.carry();
                self.sub(v, c, true)
            }
            4 => {
                let res = a & v;
                self.set_flags(res, false, (a | v) & 0x08 != 0);
                self.r[A] = res;
            }
            5 => {
                let res = a ^ v;
                self.set_flags(res, false, false);
                self.r[A] = res;
            }
            6 => {
                let res = a | v;
                self.set_flags(res, false, false);
                self.r[A] = res;
            }
            _ => self.sub(v, 0, false),
        }
    }

    fn daa(&mut self) {
        let a = self.r[A];
        let mut adj = 0u8;
        let mut cy = self.f & FC != 0;
        if self.f & FA != 0 || (a & 0xF) > 9 {
            adj |= 0x06;
        }
        if cy || a > 0x99 {
            adj |= 0x60;
            cy = true;
        }
        let res = a.wrapping_add(adj);
        let ac = (a & 0xF) + (adj & 0xF) > 0xF;
        self.set_flags(res, cy, ac);
        self.r[A] = res;
    }

    fn cond(&self, c: usize) -> bool {
        match c {
            0 => self.f & FZ == 0,
            1 => self.f & FZ != 0,
            2 => self.f & FC == 0,
            3 => self.f & FC != 0,
            4 => self.f & FP == 0,
            5 => self.f & FP != 0,
            6 => self.f & FS == 0,
            _ => self.f & FS != 0,
        }
    }

    /// Выполнить одну команду, вернуть число тактов.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        if self.halted {
            self.cycles += 4;
            return 4;
        }
        let op = self.fetch(bus);
        let c = self.exec(op, bus);
        self.cycles += c as u64;
        c
    }

    fn exec<B: Bus>(&mut self, op: u8, bus: &mut B) -> u32 {
        let d = ((op >> 3) & 7) as usize;
        let s = (op & 7) as usize;
        let rpi = (op >> 4) & 3;
        match op {
            0x76 => {
                self.halted = true;
                7
            }
            0x40..=0x7F => {
                let v = self.get_r(bus, s);
                self.set_r(bus, d, v);
                if s == 6 || d == 6 {
                    7
                } else {
                    5
                }
            }
            0x80..=0xBF => {
                let v = self.get_r(bus, s);
                self.alu(d, v);
                if s == 6 {
                    7
                } else {
                    4
                }
            }
            0x00 | 0x08 | 0x10 | 0x18 | 0x20 | 0x28 | 0x30 | 0x38 => 4,
            0x01 | 0x11 | 0x21 | 0x31 => {
                let v = self.fetch16(bus);
                self.set_rp(rpi, v);
                10
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let sum = self.hl() as u32 + self.rp(rpi) as u32;
                self.set_hl(sum as u16);
                self.f = (self.f & !FC) | if sum > 0xFFFF { FC } else { 0 };
                10
            }
            0x02 => {
                bus.write(self.bc(), self.r[A]);
                7
            }
            0x12 => {
                bus.write(self.de(), self.r[A]);
                7
            }
            0x0A => {
                self.r[A] = bus.read(self.bc());
                7
            }
            0x1A => {
                self.r[A] = bus.read(self.de());
                7
            }
            0x22 => {
                let a = self.fetch16(bus);
                bus.write(a, self.r[5]);
                bus.write(a.wrapping_add(1), self.r[4]);
                16
            }
            0x2A => {
                let a = self.fetch16(bus);
                self.r[5] = bus.read(a);
                self.r[4] = bus.read(a.wrapping_add(1));
                16
            }
            0x32 => {
                let a = self.fetch16(bus);
                bus.write(a, self.r[A]);
                13
            }
            0x3A => {
                let a = self.fetch16(bus);
                self.r[A] = bus.read(a);
                13
            }
            0x03 | 0x13 | 0x23 | 0x33 => {
                let v = self.rp(rpi).wrapping_add(1);
                self.set_rp(rpi, v);
                5
            }
            0x0B | 0x1B | 0x2B | 0x3B => {
                let v = self.rp(rpi).wrapping_sub(1);
                self.set_rp(rpi, v);
                5
            }
            _ if op & 0xC7 == 0x04 => {
                let v = self.get_r(bus, d).wrapping_add(1);
                self.set_r(bus, d, v);
                let cy = self.f & FC != 0;
                self.set_flags(v, cy, v & 0xF == 0);
                if d == 6 {
                    10
                } else {
                    5
                }
            }
            _ if op & 0xC7 == 0x05 => {
                let v = self.get_r(bus, d).wrapping_sub(1);
                self.set_r(bus, d, v);
                let cy = self.f & FC != 0;
                self.set_flags(v, cy, v & 0xF != 0xF);
                if d == 6 {
                    10
                } else {
                    5
                }
            }
            _ if op & 0xC7 == 0x06 => {
                let v = self.fetch(bus);
                self.set_r(bus, d, v);
                if d == 6 {
                    10
                } else {
                    7
                }
            }
            0x07 => {
                let a = self.r[A];
                let c = a >> 7;
                self.r[A] = a << 1 | c;
                self.f = (self.f & !FC) | c;
                4
            }
            0x0F => {
                let a = self.r[A];
                let c = a & 1;
                self.r[A] = a >> 1 | c << 7;
                self.f = (self.f & !FC) | c;
                4
            }
            0x17 => {
                let a = self.r[A];
                let c = a >> 7;
                self.r[A] = a << 1 | self.carry();
                self.f = (self.f & !FC) | c;
                4
            }
            0x1F => {
                let a = self.r[A];
                let c = a & 1;
                self.r[A] = a >> 1 | self.carry() << 7;
                self.f = (self.f & !FC) | c;
                4
            }
            0x27 => {
                self.daa();
                4
            }
            0x2F => {
                self.r[A] = !self.r[A];
                4
            }
            0x37 => {
                self.f |= FC;
                4
            }
            0x3F => {
                self.f ^= FC;
                4
            }
            0xC9 | 0xD9 => {
                self.pc = self.pop16(bus);
                10
            }
            0xC3 | 0xCB => {
                self.pc = self.fetch16(bus);
                10
            }
            0xCD | 0xDD | 0xED | 0xFD => {
                let a = self.fetch16(bus);
                let pc = self.pc;
                self.push16(bus, pc);
                self.pc = a;
                17
            }
            0xD3 => {
                let p = self.fetch(bus);
                bus.port_out(p, self.r[A]);
                10
            }
            0xDB => {
                let p = self.fetch(bus);
                self.r[A] = bus.port_in(p);
                10
            }
            0xE3 => {
                let lo = bus.read(self.sp);
                let hi = bus.read(self.sp.wrapping_add(1));
                bus.write(self.sp, self.r[5]);
                bus.write(self.sp.wrapping_add(1), self.r[4]);
                self.r[5] = lo;
                self.r[4] = hi;
                18
            }
            0xE9 => {
                self.pc = self.hl();
                5
            }
            0xEB => {
                self.r.swap(2, 4);
                self.r.swap(3, 5);
                4
            }
            0xF3 => {
                self.inte = false;
                4
            }
            0xFB => {
                self.inte = true;
                4
            }
            0xF9 => {
                self.sp = self.hl();
                5
            }
            _ if op & 0xC7 == 0xC0 => {
                if self.cond(d) {
                    self.pc = self.pop16(bus);
                    11
                } else {
                    5
                }
            }
            _ if op & 0xC7 == 0xC2 => {
                let a = self.fetch16(bus);
                if self.cond(d) {
                    self.pc = a;
                }
                10
            }
            _ if op & 0xC7 == 0xC4 => {
                let a = self.fetch16(bus);
                if self.cond(d) {
                    let pc = self.pc;
                    self.push16(bus, pc);
                    self.pc = a;
                    17
                } else {
                    11
                }
            }
            _ if op & 0xCF == 0xC1 => {
                let v = self.pop16(bus);
                if rpi == 3 {
                    self.r[A] = (v >> 8) as u8;
                    self.f = (v as u8 & 0xD7) | 0x02;
                } else {
                    self.set_rp(rpi, v);
                }
                10
            }
            _ if op & 0xCF == 0xC5 => {
                let v = if rpi == 3 {
                    pair(self.r[A], (self.f & 0xD7) | 0x02)
                } else {
                    self.rp(rpi)
                };
                self.push16(bus, v);
                11
            }
            _ if op & 0xC7 == 0xC6 => {
                let v = self.fetch(bus);
                self.alu(d, v);
                7
            }
            _ => {
                // RST n
                let pc = self.pc;
                self.push16(bus, pc);
                self.pc = (op & 0x38) as u16;
                11
            }
        }
    }
}
