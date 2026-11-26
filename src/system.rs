//! Память, порты ввода-вывода Altair 8800 и загрузчики файлов.
//!
//! Порты:
//!   00h/01h — плата 88-SIO (статус / данные), статус с инверсной логикой
//!   10h/11h — плата 88-2SIO, канал A (статус / данные)
//!   06h/07h — кассетный интерфейс 88-ACR (статус / данные)
//!   12h/13h — 88-2SIO, канал B: та же «лента»
//!   FFh     — тумблеры sense switches (A8–A15)

use crate::cpu::Bus;
use crate::term::{self, ReadResult};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::Ordering;

pub struct System {
    pub mem: Vec<u8>,
    pub switches: u8,
    pub input: VecDeque<u8>,
    out: Vec<u8>,
    /// Если задано — вывод копится здесь, а не уходит в stdout (для тестов).
    pub capture: Option<Vec<u8>>,
    pub upper: bool,
    pub break_req: bool,
    pub tty_in: bool,
    pub live_stdin: bool,
    /// Дескриптор, откуда читается ввод консоли (0 — stdin).
    pub fd: i32,
    /// Отдельный терминал для вывода консоли (None — stdout).
    pub out_file: Option<std::fs::File>,
    /// «Лента»: что читается с кассеты и куда пишется.
    pub tape_in: Vec<u8>,
    pub tape_pos: usize,
    pub tape_out: Option<std::fs::File>,
    /// Копия всего вывода консоли в файл.
    pub log: Option<std::fs::File>,
    eof: bool,
}

impl System {
    pub fn new() -> Self {
        System {
            mem: vec![0; 0x10000],
            switches: 0,
            input: VecDeque::new(),
            out: Vec::new(),
            capture: None,
            upper: false,
            break_req: false,
            tty_in: false,
            live_stdin: false,
            fd: 0,
            out_file: None,
            tape_in: Vec::new(),
            tape_pos: 0,
            tape_out: None,
            log: None,
            eof: false,
        }
    }

    fn emit(&mut self, b: u8) {
        let b = b & 0x7F;
        if let Some(l) = self.log.as_mut() {
            let _ = l.write_all(&[b]);
        }
        match self.capture.as_mut() {
            Some(c) => c.push(b),
            None => self.out.push(b),
        }
    }

    pub fn flush(&mut self) {
        if !self.out.is_empty() {
            if let Some(f) = self.out_file.as_mut() {
                let _ = f.write_all(&self.out);
            } else {
                let so = std::io::stdout();
                let mut so = so.lock();
                let _ = so.write_all(&self.out);
                let _ = so.flush();
            }
            self.out.clear();
        }
    }

    pub fn push_key(&mut self, b: u8) {
        if b == 0x1D {
            // Ctrl-]  — вызов монитора
            self.break_req = true;
            return;
        }
        let mut b = b;
        if !self.tty_in && b == b'\n' {
            b = b'\r';
        }
        if self.upper {
            b = b.to_ascii_uppercase();
        }
        self.input.push_back(b);
    }

    /// Подтянуть нажатые клавиши с stdin.
    pub fn poll_input(&mut self) {
        if term::SIGINT_FLAG.swap(false, Ordering::Relaxed) {
            self.break_req = true;
        }
        if !self.live_stdin || self.eof {
            return;
        }
        let mut buf = [0u8; 256];
        match term::read_nonblock(self.fd, &mut buf) {
            ReadResult::None => {}
            ReadResult::Eof => self.eof = true,
            ReadResult::Data(n) => {
                for &b in &buf[..n] {
                    self.push_key(b);
                }
            }
        }
    }

    /// Загрузить файл: Intel HEX (по расширению .hex/.ihx или по ':' в начале)
    /// либо «сырой» бинарник по адресу `addr`.
    pub fn load_file(&mut self, path: &str, addr: u16) -> Result<String, String> {
        let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let lower = path.to_ascii_lowercase();
        let is_hex = lower.ends_with(".hex") || lower.ends_with(".ihx") || data.first() == Some(&b':');
        if is_hex {
            let text = String::from_utf8_lossy(&data);
            let (n, lo) = parse_ihex(&text, &mut self.mem).map_err(|e| format!("{path}: {e}"))?;
            Ok(format!("{path}: Intel HEX, {n} байт, начиная с {lo:04X}"))
        } else {
            let end = addr as usize + data.len();
            if end > 0x10000 {
                return Err(format!("{path}: {} байт по адресу {addr:04X} не помещаются в 64K", data.len()));
            }
            self.mem[addr as usize..end].copy_from_slice(&data);
            Ok(format!("{path}: {} байт по адресу {addr:04X}–{:04X}", data.len(), end.saturating_sub(1)))
        }
    }

    /// Вставить кассету для чтения (с начала).
    pub fn tape_load_in(&mut self, path: &str) -> Result<String, String> {
        self.tape_in = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        self.tape_pos = 0;
        Ok(format!("лента для чтения: {path}, {} байт", self.tape_in.len()))
    }

    /// Вставить кассету для записи (файл создаётся заново).
    pub fn tape_open_out(&mut self, path: &str) -> Result<String, String> {
        self.tape_out = Some(std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?);
        Ok(format!("лента для записи: {path}"))
    }

    pub fn tape_status(&self) -> String {
        format!(
            "чтение: {}/{} байт, запись: {}",
            self.tape_pos,
            self.tape_in.len(),
            if self.tape_out.is_some() { "включена" } else { "нет" }
        )
    }

    pub fn tape_eject(&mut self) {
        self.tape_in.clear();
        self.tape_pos = 0;
        self.tape_out = None;
    }

    pub fn open_log(&mut self, path: &str) -> Result<String, String> {
        self.log = Some(std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?);
        Ok(format!("вывод консоли записывается в {path}"))
    }

    /// Сохранить область памяти: Intel HEX (.hex/.ihx) или бинарник.
    pub fn save_file(&self, path: &str, addr: u16, len: usize) -> Result<String, String> {
        if len == 0 || addr as usize + len > 0x10000 {
            return Err(format!("{path}: неверная область {addr:04X} + {len:X} (должна лежать в 0000–FFFF)"));
        }
        let data = &self.mem[addr as usize..addr as usize + len];
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".hex") || lower.ends_with(".ihx") {
            let mut s = String::new();
            for (i, ch) in data.chunks(16).enumerate() {
                let a = addr as usize + i * 16;
                let mut sum = (ch.len() as u8).wrapping_add((a >> 8) as u8).wrapping_add(a as u8);
                s += &format!(":{:02X}{:04X}00", ch.len(), a);
                for &b in ch {
                    s += &format!("{b:02X}");
                    sum = sum.wrapping_add(b);
                }
                s += &format!("{:02X}\n", sum.wrapping_neg());
            }
            s += ":00000001FF\n";
            std::fs::write(path, s)
        } else {
            std::fs::write(path, data)
        }
        .map_err(|e| format!("{path}: {e}"))?;
        Ok(format!("{path}: сохранено {len} байт ({addr:04X}–{:04X})", addr as usize + len - 1))
    }
}

impl Bus for System {
    fn read(&mut self, addr: u16) -> u8 {
        self.mem[addr as usize]
    }
    fn write(&mut self, addr: u16, val: u8) {
        self.mem[addr as usize] = val;
    }
    fn port_in(&mut self, port: u8) -> u8 {
        match port {
            // 88-SIO: бит0 = 0 — есть символ, бит7 = 0 — передатчик готов
            0x00 => {
                0x7E | self.input.is_empty() as u8
            }
            0x01 | 0x11 => self.input.pop_front().unwrap_or(0),
            // 88-2SIO (MC6850): бит0 RDRF, бит1 TDRE
            0x10 => 0x02 | (!self.input.is_empty() as u8),
            // кассета (MC6850): бит0 RDRF — есть данные, бит1 TDRE — готов к записи
            0x06 | 0x12 => 0x02 | (self.tape_pos < self.tape_in.len()) as u8,
            0x07 | 0x13 => match self.tape_in.get(self.tape_pos) {
                Some(&b) => {
                    self.tape_pos += 1;
                    b
                }
                None => 0,
            },
            0xFF => self.switches,
            _ => 0x00,
        }
    }
    fn port_out(&mut self, port: u8, val: u8) {
        match port {
            0x01 | 0x11 => self.emit(val),
            0x07 | 0x13 => {
                if let Some(f) = self.tape_out.as_mut() {
                    let _ = f.write_all(&[val]);
                }
            }
            _ => {}
        }
    }
}

/// Разбор Intel HEX. Возвращает (число байт, наименьший адрес).
pub fn parse_ihex(text: &str, mem: &mut [u8]) -> Result<(usize, u16), String> {
    let mut base: u32 = 0;
    let mut count = 0usize;
    let mut lowest = u32::MAX;
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let err = |m: &str| format!("строка {}: {m}", ln + 1);
        let body = line.strip_prefix(':').ok_or_else(|| err("нет ':'"))?;
        if body.len() % 2 != 0 || body.len() < 10 {
            return Err(err("неверная длина"));
        }
        let bytes: Vec<u8> = (0..body.len() / 2)
            .map(|i| u8::from_str_radix(&body[2 * i..2 * i + 2], 16))
            .collect::<Result<_, _>>()
            .map_err(|_| err("не hex-символы"))?;
        if bytes.iter().fold(0u8, |a, &b| a.wrapping_add(b)) != 0 {
            return Err(err("ошибка контрольной суммы"));
        }
        let len = bytes[0] as usize;
        if bytes.len() != len + 5 {
            return Err(err("несовпадение длины записи"));
        }
        let addr = (bytes[1] as u32) << 8 | bytes[2] as u32;
        let data = &bytes[4..4 + len];
        match bytes[3] {
            0x00 => {
                for (i, &b) in data.iter().enumerate() {
                    let a = base + addr + i as u32;
                    if a > 0xFFFF {
                        return Err(err("адрес выходит за 64K"));
                    }
                    mem[a as usize] = b;
                    lowest = lowest.min(a);
                    count += 1;
                }
            }
            0x01 => break,
            0x02 if len == 2 => base = ((data[0] as u32) << 8 | data[1] as u32) << 4,
            0x04 if len == 2 => base = ((data[0] as u32) << 8 | data[1] as u32) << 16,
            _ => {}
        }
    }
    Ok((count, if count == 0 { 0 } else { lowest as u16 }))
}

/// Встроенная демонстрационная программа: печатает приветствие и работает как эхо.
pub fn load_demo(mem: &mut [u8]) {
    let put = |mem: &mut [u8], a: usize, b: &[u8]| mem[a..a + b.len()].copy_from_slice(b);
    // 0000: JMP 0060
    put(mem, 0x0000, &[0xC3, 0x60, 0x00]);
    // 0010: вывод символа из C на 88-2SIO
    put(
        mem,
        0x0010,
        &[
            0xDB, 0x10, //       IN   10h
            0xE6, 0x02, //       ANI  02h
            0xCA, 0x10, 0x00, // JZ   0010h
            0x79, //             MOV  A,C
            0xD3, 0x11, //       OUT  11h
            0xC9, //             RET
        ],
    );
    // 0020: сообщение
    put(mem, 0x0020, b"Hello from Altair 8800!\r\nType something (Ctrl-] = monitor):\r\n\0");
    // 0060: основная программа
    put(
        mem,
        0x0060,
        &[
            0x31, 0x00, 0x01, // LXI  SP,0100h
            0x21, 0x20, 0x00, // LXI  H,0020h
            0x7E, //             loop: MOV A,M
            0xB7, //             ORA  A
            0xCA, 0x73, 0x00, // JZ   echo
            0x4F, //             MOV  C,A
            0xCD, 0x10, 0x00, // CALL 0010h
            0x23, //             INX  H
            0xC3, 0x66, 0x00, // JMP  loop
            // echo (0073h)
            0xDB, 0x10, //       IN   10h
            0xE6, 0x01, //       ANI  01h
            0xCA, 0x73, 0x00, // JZ   echo
            0xDB, 0x11, //       IN   11h
            0x4F, //             MOV  C,A
            0xCD, 0x10, 0x00, // CALL 0010h
            0xC3, 0x73, 0x00, // JMP  echo
        ],
    );
}
