//! Эмулятор MITS Altair 8800 для командной строки Linux.

mod cpu;
mod disasm;
mod system;
mod term;

use cpu::{Cpu, FA, FC, FP, FS, FZ};
use disasm::disasm;
use std::io::{self, Write};
use std::time::{Duration, Instant};
use system::System;
use term::Term;

const HELP: &str = "\
Использование: altair8800 [ОПЦИИ] [ФАЙЛ[@АДРЕС]]...

  ФАЙЛ[@АДРЕС]      загрузить файл (.hex — Intel HEX, иначе бинарник по АДРЕСУ, по умолчанию 0)
  -l, --load Ф[@А]  то же самое, явно
  -t, --type ФАЙЛ   подать текстовый файл на последовательный порт как набранный на клавиатуре
  -s, --start АДРЕС начальный PC, hex (по умолчанию 0)
  -w, --switches Н  значение тумблеров A8–A15 (порт FFh), hex
  -S, --speed МГЦ   тактовая частота, МГц (по умолчанию 2.0; 0 — без ограничения)
  -u, --upper       переводить ввод в верхний регистр (нужно для Altair BASIC)
  -m, --monitor     сразу открыть монитор (фронт-панель)
  -c, --cycles N    остановиться после N тактов (для скриптов и тестов)
  -d, --demo        загрузить встроенную демо-программу
      --tape-in Ф   кассета для чтения (порты 06h/07h и 12h/13h)
      --tape-out Ф  кассета для записи (файл создаётся заново)
      --log ФАЙЛ    записывать весь вывод консоли в файл
      --save Ф@А:Д  при выходе сохранить Д байт памяти с адреса А в файл Ф (.hex — Intel HEX), всё в hex
      --console ТТУ  вывести консоль Altair в другой терминал (например /dev/pts/3);
                    монитор остаётся в этом окне, вызов — Ctrl-C
  -h, --help        эта справка

Консоль: 88-SIO (порты 00h/01h) и 88-2SIO (10h/11h). Ctrl-] — вызов монитора.
";

const MON_HELP: &str = "\
Команды монитора (числа — в hex):
  r                   регистры и текущая команда
  d [адр [длина]]     дамп памяти
  u [адр [кол-во]]    дизассемблер
  e адр б1 б2 ...     записать байты в память (deposit)
  s [n]               выполнить n команд (по умолчанию 1)
  g [адр]             продолжить выполнение (с адреса, если указан)
  b адр | bl | bc [адр]   поставить / показать / снять точки останова
  l файл [адр]        загрузить файл (.hex или бинарник)
  w файл адр длина    сохранить область памяти в файл (.hex — Intel HEX, иначе бинарник)
  tape in Ф | out Ф | rewind | eject   кассета: вставить для чтения / записи, перемотать, вынуть
  tape                состояние кассеты
  log Ф | log off     записывать вывод консоли в файл / прекратить
  type Ф              «набрать» текстовый файл на клавиатуре Altair
  sw значение         тумблеры sense switches (порт FFh)
  reset               сброс процессора (PC=0, память сохраняется)
  clear               обнулить память
  q                   выход
";

struct Opts {
    loads: Vec<(String, u16)>,
    types: Vec<String>,
    start: u16,
    switches: u8,
    mhz: f64,
    upper: bool,
    monitor: bool,
    cycles: Option<u64>,
    demo: bool,
    saves: Vec<(String, u16, usize)>,
    console: Option<String>,
    tape_in: Option<String>,
    tape_out: Option<String>,
    log: Option<String>,
}

fn parse_hex(s: &str) -> Option<u32> {
    let t = s.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let t = t.strip_suffix('h').or_else(|| t.strip_suffix('H')).unwrap_or(t);
    u32::from_str_radix(t, 16).ok()
}

fn parse_addr(s: &str) -> Option<u16> {
    parse_hex(s).filter(|&v| v <= 0xFFFF).map(|v| v as u16)
}

fn parse_file_spec(s: &str) -> Result<(String, u16), String> {
    match s.rsplit_once('@') {
        Some((f, a)) => Ok((f.to_string(), parse_addr(a).ok_or(format!("неверный адрес: {a}"))?)),
        None => Ok((s.to_string(), 0)),
    }
}

fn parse_args() -> Result<Opts, String> {
    let mut o = Opts {
        loads: vec![],
        types: vec![],
        start: 0,
        switches: 0,
        mhz: 2.0,
        upper: false,
        monitor: false,
        cycles: None,
        demo: false,
        saves: vec![],
        console: None,
        tape_in: None,
        tape_out: None,
        log: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = |name: &str| args.next().ok_or(format!("{name}: нужен аргумент"));
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "-l" | "--load" => o.loads.push(parse_file_spec(&val("--load")?)?),
            "-t" | "--type" => o.types.push(val("--type")?),
            "-s" | "--start" => {
                let v = val("--start")?;
                o.start = parse_addr(&v).ok_or(format!("неверный адрес: {v}"))?;
            }
            "-w" | "--switches" => {
                let v = val("--switches")?;
                o.switches = parse_hex(&v).filter(|&x| x <= 0xFF).ok_or(format!("неверное значение: {v}"))? as u8;
            }
            "-S" | "--speed" => {
                let v = val("--speed")?;
                o.mhz = v.parse().map_err(|_| format!("неверная частота: {v}"))?;
            }
            "-c" | "--cycles" => {
                let v = val("--cycles")?;
                o.cycles = Some(v.parse().map_err(|_| format!("неверное число: {v}"))?);
            }
            "-u" | "--upper" => o.upper = true,
            "-m" | "--monitor" => o.monitor = true,
            "-d" | "--demo" => o.demo = true,
            "--tape-in" => o.tape_in = Some(val("--tape-in")?),
            "--tape-out" => o.tape_out = Some(val("--tape-out")?),
            "--log" => o.log = Some(val("--log")?),
            "--console" => o.console = Some(val("--console")?),
            "--save" => {
                let v = val("--save")?;
                let bad = || format!("--save: ожидается ФАЙЛ@АДРЕС:ДЛИНА, получено {v}");
                let (f, rest) = v.rsplit_once('@').ok_or_else(bad)?;
                let (a, l) = rest.split_once(':').ok_or_else(bad)?;
                let a = parse_addr(a).ok_or_else(bad)?;
                let l = parse_hex(l).ok_or_else(bad)? as usize;
                o.saves.push((f.to_string(), a, l));
            }
            s if s.starts_with('-') && s.len() > 1 => return Err(format!("неизвестная опция {s} (см. --help)")),
            _ => o.loads.push(parse_file_spec(&a)?),
        }
    }
    Ok(o)
}

enum Stop {
    Halt,
    Break,
    Bp(u16),
    Cycles,
}

struct Altair {
    cpu: Cpu,
    sys: System,
    bps: Vec<u16>,
    hz: u64,
}

impl Altair {
    fn new(hz: u64) -> Self {
        Altair { cpu: Cpu::new(), sys: System::new(), bps: vec![], hz }
    }

    fn run(&mut self, limit: Option<u64>) -> Stop {
        let chunk: u64 = if self.hz == 0 { 50_000 } else { (self.hz / 1000).max(1) };
        let stop_at = limit.map(|l| self.cpu.cycles + l).unwrap_or(u64::MAX);
        let mut first = true;
        let mut deadline = Instant::now();
        loop {
            let mut n = 0u64;
            while n < chunk {
                if self.cpu.cycles >= stop_at {
                    self.sys.flush();
                    return Stop::Cycles;
                }
                if !first && !self.bps.is_empty() && self.bps.contains(&self.cpu.pc) {
                    self.sys.flush();
                    return Stop::Bp(self.cpu.pc);
                }
                first = false;
                n += self.cpu.step(&mut self.sys) as u64;
                if self.cpu.halted {
                    self.sys.flush();
                    return Stop::Halt;
                }
            }
            self.sys.poll_input();
            self.sys.flush();
            if self.sys.break_req {
                self.sys.break_req = false;
                return Stop::Break;
            }
            if self.hz != 0 {
                deadline += Duration::from_millis(1);
                let now = Instant::now();
                if deadline > now {
                    std::thread::sleep(deadline - now);
                } else if now - deadline > Duration::from_millis(100) {
                    deadline = now;
                }
            }
        }
    }

    fn flags_str(&self) -> String {
        [(FS, 'S'), (FZ, 'Z'), (FA, 'A'), (FP, 'P'), (FC, 'C')]
            .iter()
            .map(|&(m, c)| if self.cpu.f & m != 0 { c } else { '-' })
            .collect()
    }

    fn show_state(&self) {
        let c = &self.cpu;
        println!(
            "A={:02X} B={:02X} C={:02X} D={:02X} E={:02X} H={:02X} L={:02X}  SP={:04X} PC={:04X}  [{}] INTE={}{}",
            c.r[7], c.r[0], c.r[1], c.r[2], c.r[3], c.r[4], c.r[5], c.sp, c.pc,
            self.flags_str(), c.inte as u8, if c.halted { "  HALT" } else { "" }
        );
        let (t, _) = disasm(&|a| self.sys.mem[a as usize], c.pc);
        println!("{:04X}: {}", c.pc, t);
    }

    fn dump(&self, addr: u16, len: usize) {
        let mut a = addr as usize;
        let end = a + len;
        while a < end {
            let n = 16.min(end - a);
            let mut hex = String::new();
            let mut asc = String::new();
            for i in 0..16 {
                if i < n {
                    let b = self.sys.mem[(a + i) & 0xFFFF];
                    hex += &format!("{b:02X} ");
                    asc.push(if (0x20..0x7F).contains(&b) { b as char } else { '.' });
                } else {
                    hex += "   ";
                }
            }
            println!("{:04X}: {hex} {asc}", a & 0xFFFF);
            a += 16;
        }
    }

    fn unasm(&self, addr: u16, count: usize) -> u16 {
        let mut a = addr;
        for _ in 0..count {
            let (t, len) = disasm(&|x| self.sys.mem[x as usize], a);
            let bytes: String = (0..len).map(|i| format!("{:02X} ", self.sys.mem[a.wrapping_add(i) as usize])).collect();
            let mark = if a == self.cpu.pc { '>' } else { ' ' };
            println!("{mark}{a:04X}: {bytes:<9} {t}");
            a = a.wrapping_add(len);
        }
        a
    }

    /// Монитор / «фронт-панель». Возвращает true, если нужно выйти из эмулятора.
    fn monitor(&mut self, term: &mut Term) -> bool {
        term.cooked();
        self.sys.flush();
        term::SIGINT_FLAG.store(false, std::sync::atomic::Ordering::Relaxed);
        println!();
        self.show_state();
        let stdin = io::stdin();
        let (mut next_d, mut next_u) = (0u16, self.cpu.pc);
        loop {
            print!("altair> ");
            let _ = io::stdout().flush();
            let mut line = String::new();
            match stdin.read_line(&mut line) {
                Ok(0) | Err(_) => return true,
                _ => {}
            }
            let t: Vec<&str> = line.split_whitespace().collect();
            let Some(&cmd) = t.first() else { continue };
            let arg = |i: usize| t.get(i).copied();
            match cmd {
                "q" | "quit" | "exit" => return true,
                "h" | "help" | "?" => print!("{MON_HELP}"),
                "r" | "regs" => self.show_state(),
                "g" | "go" | "c" => {
                    if let Some(s) = arg(1) {
                        match parse_addr(s) {
                            Some(a) => self.cpu.pc = a,
                            None => {
                                println!("неверный адрес");
                                continue;
                            }
                        }
                    }
                    self.cpu.halted = false;
                    term.raw();
                    return false;
                }
                "s" | "step" => {
                    let n = arg(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
                    for _ in 0..n {
                        self.cpu.halted = false;
                        self.cpu.step(&mut self.sys);
                        if self.cpu.halted {
                            break;
                        }
                    }
                    self.sys.poll_input();
                    self.sys.flush();
                    println!();
                    self.show_state();
                }
                "d" | "dump" => {
                    let a = arg(1).and_then(parse_addr).unwrap_or(next_d);
                    let n = arg(2).and_then(parse_hex).unwrap_or(0x80) as usize;
                    self.dump(a, n);
                    next_d = a.wrapping_add(n as u16);
                }
                "u" | "dis" => {
                    let a = arg(1).and_then(parse_addr).unwrap_or(next_u);
                    let n = arg(2).and_then(|s| s.parse().ok()).unwrap_or(16);
                    next_u = self.unasm(a, n);
                }
                "e" | "dep" => match arg(1).and_then(parse_addr) {
                    Some(mut a) => {
                        let mut n = 0;
                        for s in &t[2..] {
                            match parse_hex(s).filter(|&v| v <= 0xFF) {
                                Some(b) => {
                                    self.sys.mem[a as usize] = b as u8;
                                    a = a.wrapping_add(1);
                                    n += 1;
                                }
                                None => {
                                    println!("неверный байт: {s}");
                                    break;
                                }
                            }
                        }
                        println!("записано {n} байт");
                    }
                    None => println!("использование: e адрес байт..."),
                },
                "b" => match arg(1).and_then(parse_addr) {
                    Some(a) => {
                        if !self.bps.contains(&a) {
                            self.bps.push(a);
                        }
                    }
                    None => println!("использование: b адрес"),
                },
                "bl" => {
                    for b in &self.bps {
                        println!("  {b:04X}");
                    }
                }
                "bc" => match arg(1).and_then(parse_addr) {
                    Some(a) => self.bps.retain(|&b| b != a),
                    None => self.bps.clear(),
                },
                "l" | "load" => match arg(1) {
                    Some(f) => {
                        let addr = arg(2).and_then(parse_addr).unwrap_or(0);
                        match self.sys.load_file(f, addr) {
                            Ok(m) => println!("{m}"),
                            Err(e) => println!("{e}"),
                        }
                    }
                    None => println!("использование: l файл [адрес]"),
                },
                "w" | "save" => match (arg(1), arg(2).and_then(parse_addr), arg(3).and_then(parse_hex)) {
                    (Some(f), Some(a), Some(n)) => match self.sys.save_file(f, a, n as usize) {
                        Ok(msg) => println!("{msg}"),
                        Err(e) => println!("{e}"),
                    },
                    _ => println!("использование: w файл адрес длина"),
                },
                "tape" => match (arg(1), arg(2)) {
                    (Some("in"), Some(f)) => println!("{}", self.sys.tape_load_in(f).unwrap_or_else(|e| e)),
                    (Some("out"), Some(f)) => println!("{}", self.sys.tape_open_out(f).unwrap_or_else(|e| e)),
                    (Some("rewind"), _) => {
                        self.sys.tape_pos = 0;
                        println!("перемотано");
                    }
                    (Some("eject"), _) => {
                        self.sys.tape_eject();
                        println!("кассета вынута");
                    }
                    (None, _) => println!("{}", self.sys.tape_status()),
                    _ => println!("использование: tape in Ф | out Ф | rewind | eject"),
                },
                "log" => match arg(1) {
                    Some("off") => {
                        self.sys.log = None;
                        println!("запись остановлена");
                    }
                    Some(f) => println!("{}", self.sys.open_log(f).unwrap_or_else(|e| e)),
                    None => println!("использование: log файл | log off"),
                },
                "type" => match arg(1).map(std::fs::read) {
                    Some(Ok(data)) => {
                        let n = data.len();
                        for b in data {
                            self.sys.push_key(if b == b'\n' { b'\r' } else { b });
                        }
                        println!("в буфер ввода добавлено {n} байт (появятся после g)");
                    }
                    Some(Err(e)) => println!("{e}"),
                    None => println!("использование: type файл"),
                },
                "sw" => match arg(1).and_then(parse_hex).filter(|&v| v <= 0xFF) {
                    Some(v) => self.sys.switches = v as u8,
                    None => println!("использование: sw значение (00–FF)"),
                },
                "reset" => {
                    self.cpu.reset();
                    self.sys.input.clear();
                    println!("процессор сброшен");
                }
                "clear" => {
                    self.sys.mem.iter_mut().for_each(|b| *b = 0);
                    println!("память обнулена");
                }
                _ => println!("неизвестная команда, h — справка"),
            }
        }
    }
}

fn real_main() -> Result<(), String> {
    let o = parse_args()?;
    let hz = (o.mhz * 1_000_000.0) as u64;

    // Консоль — либо этот терминал, либо отдельный (--console).
    // Файл объявлен раньше Term, чтобы закрыться после восстановления настроек.
    let console = match &o.console {
        Some(p) => Some(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(p)
                .map_err(|e| format!("--console {p}: {e}"))?,
        ),
        None => None,
    };
    let fd = console.as_ref().map_or(0, |f| std::os::unix::io::AsRawFd::as_raw_fd(f));
    let mut term = Term::new(fd, console.is_some());
    let tty = term.is_tty;
    // Есть ли интерактивный терминал для монитора (основное окно)
    let monitor_tty = if console.is_some() { unsafe { libc::isatty(0) == 1 } } else { tty };

    let mut m = Altair::new(hz);
    m.sys.upper = o.upper;
    m.sys.switches = o.switches;
    m.sys.tty_in = tty;
    m.sys.live_stdin = true;
    m.sys.fd = fd;
    if let Some(f) = &console {
        m.sys.out_file = Some(f.try_clone().map_err(|e| format!("--console: {e}"))?);
        term::install_sigint();
    }
    m.cpu.pc = o.start;

    if let Some(f) = &o.tape_in {
        eprintln!("{}", m.sys.tape_load_in(f)?);
    }
    if let Some(f) = &o.tape_out {
        eprintln!("{}", m.sys.tape_open_out(f)?);
    }
    if let Some(f) = &o.log {
        eprintln!("{}", m.sys.open_log(f)?);
    }
    if o.demo {
        system::load_demo(&mut m.sys.mem);
    }
    for (f, a) in &o.loads {
        eprintln!("{}", m.sys.load_file(f, *a)?);
    }
    for f in &o.types {
        let data = std::fs::read(f).map_err(|e| format!("{f}: {e}"))?;
        for b in data {
            m.sys.push_key(if b == b'\n' { b'\r' } else { b });
        }
    }
    if !o.demo && o.loads.is_empty() && !o.monitor {
        eprintln!("Нечего запускать: укажите файл или --demo (см. --help)");
        return Ok(());
    }

    if monitor_tty {
        let brk = if console.is_some() { "Ctrl-C в этом окне или Ctrl-] в окне консоли" } else { "Ctrl-]" };
        eprintln!("Altair 8800 (Intel 8080 @ {} МГц). Монитор: {brk}.\r", o.mhz);
    }

    let mut quit = false;
    if o.monitor && monitor_tty {
        quit = m.monitor(&mut term);
    } else {
        term.raw();
    }

    while !quit {
        match m.run(o.cycles) {
            Stop::Cycles => break,
            Stop::Halt => {
                term.cooked();
                println!("\nHLT, PC={:04X}", m.cpu.pc);
                quit = !monitor_tty || m.monitor(&mut term);
            }
            Stop::Break => quit = !monitor_tty || m.monitor(&mut term),
            Stop::Bp(a) => {
                term.cooked();
                println!("\nТочка останова {a:04X}");
                quit = !monitor_tty || m.monitor(&mut term);
            }
        }
    }
    term.cooked();
    println!();
    for (f, a, n) in &o.saves {
        println!("{}", m.sys.save_file(f, *a, *n)?);
    }
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("altair8800: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(prog: &[u8]) -> Altair {
        let mut m = Altair::new(0);
        m.sys.capture = Some(vec![]);
        m.sys.mem[..prog.len()].copy_from_slice(prog);
        m
    }

    fn out(m: &Altair) -> String {
        String::from_utf8_lossy(m.sys.capture.as_ref().unwrap()).into_owned()
    }

    #[test]
    fn demo_prints_hello_and_echoes() {
        let mut m = Altair::new(0);
        m.sys.capture = Some(vec![]);
        system::load_demo(&mut m.sys.mem);
        for &b in b"ab\r" {
            m.sys.push_key(b);
        }
        m.run(Some(20_000));
        assert!(out(&m).starts_with("Hello from Altair 8800!\r\nType something"), "{:?}", out(&m));
        assert!(out(&m).ends_with("ab\r"), "{:?}", out(&m));
    }

    #[test]
    fn daa_adds_bcd() {
        // MVI A,15h; ADI 27h; DAA; HLT
        let mut m = machine(&[0x3E, 0x15, 0xC6, 0x27, 0x27, 0x76]);
        assert!(matches!(m.run(Some(1000)), Stop::Halt));
        assert_eq!(m.cpu.r[7], 0x42);
        assert_eq!(m.cpu.f & FC, 0);
        // 99h + 01h = 100 BCD → A=00, CY=1
        let mut m = machine(&[0x3E, 0x99, 0xC6, 0x01, 0x27, 0x76]);
        m.run(Some(1000));
        assert_eq!((m.cpu.r[7], m.cpu.f & FC), (0x00, FC));
    }

    #[test]
    fn sub_cmp_flags() {
        // MVI A,5; SUI 3 ; HLT  → A=2, без заёма
        let mut m = machine(&[0x3E, 0x05, 0xD6, 0x03, 0x76]);
        m.run(Some(1000));
        assert_eq!((m.cpu.r[7], m.cpu.f & (FC | FZ)), (2, 0));
        // MVI A,3; CPI 5 → CY=1, A не меняется
        let mut m = machine(&[0x3E, 0x03, 0xFE, 0x05, 0x76]);
        m.run(Some(1000));
        assert_eq!((m.cpu.r[7], m.cpu.f & FC), (3, FC));
        // CPI с равным → Z=1
        let mut m = machine(&[0x3E, 0x05, 0xFE, 0x05, 0x76]);
        m.run(Some(1000));
        assert_ne!(m.cpu.f & FZ, 0);
    }

    #[test]
    fn loop_stack_and_psw() {
        // LXI SP,0100h; MVI B,5; XRA A; loop: ADD B; DCR B; JNZ loop;
        // PUSH PSW; POP D; HLT   → A = 5+4+3+2+1 = 15
        let mut m = machine(&[
            0x31, 0x00, 0x01, 0x06, 0x05, 0xAF, 0x80, 0x05, 0xC2, 0x06, 0x00, 0xF5, 0xD1, 0x76,
        ]);
        m.run(Some(10_000));
        assert_eq!(m.cpu.r[7], 15);
        assert_eq!(m.cpu.r[2], 15); // D = A
        assert_eq!(m.cpu.sp, 0x0100);
    }

    #[test]
    fn dad_xchg_call_ret() {
        // LXI H,8000h; LXI D,8000h; DAD D; (CY=1, HL=0) ; XCHG; CALL 0010; HLT
        // 0010: MVI A,77h; RET
        let mut m = machine(&[
            0x31, 0x00, 0x01, 0x21, 0x00, 0x80, 0x11, 0x00, 0x80, 0x19, 0xEB, 0xCD, 0x10, 0x00, 0x76,
        ]);
        m.sys.mem[0x10..0x13].copy_from_slice(&[0x3E, 0x77, 0xC9]);
        m.run(Some(10_000));
        assert_eq!(m.cpu.hl(), 0x8000);
        assert_eq!(m.cpu.de(), 0x0000);
        assert_ne!(m.cpu.f & FC, 0);
        assert_eq!(m.cpu.r[7], 0x77);
    }

    #[test]
    fn ihex_loader() {
        let mut mem = vec![0u8; 0x10000];
        let hex = ":0300100001020 3E7\n:00000001FF\n".replace(' ', "");
        let (n, lo) = system::parse_ihex(&hex, &mut mem).unwrap();
        assert_eq!((n, lo), (3, 0x10));
        assert_eq!(&mem[0x10..0x13], &[1, 2, 3]);
        assert!(system::parse_ihex(":0300100001020300\n", &mut mem).is_err());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir();
        let mut s = System::new();
        for i in 0..40u8 {
            s.mem[0x0100 + i as usize] = i.wrapping_mul(7);
        }
        for name in ["altair_test.bin", "altair_test.hex"] {
            let p = dir.join(name);
            let p = p.to_str().unwrap();
            s.save_file(p, 0x0100, 40).unwrap();
            let mut t = System::new();
            t.load_file(p, 0x0100).unwrap();
            assert_eq!(&t.mem[0x0100..0x0128], &s.mem[0x0100..0x0128], "{name}");
            assert!(t.mem[0x0128] == 0 && t.mem[0x00FF] == 0);
            let _ = std::fs::remove_file(p);
        }
        assert!(s.save_file("/tmp/x.bin", 0xFFF0, 0x20).is_err());
        assert!(s.save_file("/tmp/x.bin", 0, 0).is_err());
    }

    #[test]
    fn tape_roundtrip_through_cpu() {
        use crate::cpu::Bus;
        let p = std::env::temp_dir().join("altair_test.tape");
        let p = p.to_str().unwrap();
        // MVI A,5Ah; OUT 13h; MVI A,42h; OUT 07h; HLT — запись на кассету
        let mut w = machine(&[0x3E, 0x5A, 0xD3, 0x13, 0x3E, 0x42, 0xD3, 0x07, 0x76]);
        w.sys.tape_open_out(p).unwrap();
        w.run(Some(1000));
        drop(w);
        assert_eq!(std::fs::read(p).unwrap(), [0x5A, 0x42]);
        // IN 12h; ANI 1; MOV B,A; IN 13h; MOV C,A; IN 07h; MOV D,A; IN 06h; MOV E,A; HLT
        let mut r = machine(&[0xDB, 0x12, 0xE6, 0x01, 0x47, 0xDB, 0x13, 0x4F, 0xDB, 0x07, 0x57, 0xDB, 0x06, 0x5F, 0x76]);
        r.sys.tape_load_in(p).unwrap();
        r.run(Some(1000));
        assert_eq!((r.cpu.r[0], r.cpu.r[1], r.cpu.r[2]), (1, 0x5A, 0x42));
        assert_eq!(r.cpu.r[3] & 1, 0); // лента закончилась
        assert_eq!(r.sys.port_in(0x13), 0);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn console_log() {
        let p = std::env::temp_dir().join("altair_test.log");
        let p = p.to_str().unwrap();
        // MVI A,'H'+80h; OUT 11h; HLT  (бит 7 маскируется)
        let mut m = machine(&[0x3E, 0xC8, 0xD3, 0x11, 0x76]);
        m.sys.open_log(p).unwrap();
        m.run(Some(1000));
        assert_eq!(std::fs::read(p).unwrap(), b"H");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn disassembler() {
        let mem = [0xC3u8, 0x34, 0x12, 0x78, 0x3E, 0x41];
        let rd = |a: u16| mem[a as usize % 6];
        assert_eq!(disasm(&rd, 0).0, "JMP   1234H");
        assert_eq!(disasm(&rd, 3).0, "MOV   A,B");
        assert_eq!(disasm(&rd, 4).0, "MVI   A,41H");
    }
}
