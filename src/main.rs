use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    os::unix::io::AsRawFd,
};

const MEMORY_MAX: usize = 1 << 16;
const PC_START: u16 = 0x3000;

#[derive(Clone, Copy)]
enum R {
    R0 = 0,
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    R7,
    PC,
    COND,
    COUNT,
}

const REG_COUNT: usize = R::COUNT as usize;

struct Regs([u16; REG_COUNT]);

impl std::ops::Index<R> for Regs {
    type Output = u16;
    fn index(&self, r: R) -> &u16 {
        &self.0[r as usize]
    }
}

impl std::ops::IndexMut<R> for Regs {
    fn index_mut(&mut self, r: R) -> &mut u16 {
        &mut self.0[r as usize]
    }
}

impl std::ops::Index<usize> for Regs {
    type Output = u16;
    fn index(&self, i: usize) -> &u16 {
        &self.0[i]
    }
}

impl std::ops::IndexMut<usize> for Regs {
    fn index_mut(&mut self, i: usize) -> &mut u16 {
        &mut self.0[i]
    }
}

mod OP {
    pub const BR: u16 = 0;
    pub const ADD: u16 = 1;
    pub const LD: u16 = 2;
    pub const ST: u16 = 3;
    pub const JSR: u16 = 4;
    pub const AND: u16 = 5;
    pub const LDR: u16 = 6;
    pub const STR: u16 = 7;
    pub const RTI: u16 = 8;
    pub const NOT: u16 = 9;
    pub const LDI: u16 = 10;
    pub const STI: u16 = 11;
    pub const JMP: u16 = 12;
    pub const RET: u16 = 13;
    pub const LEA: u16 = 14;
    pub const TRAP: u16 = 15;
}

enum FL {
    POS = 1 << 0,
    ZRO = 1 << 1,
    NEG = 1 << 2,
}

mod TRAP {
    pub const GETC: u16 = 0x20; /* get character from keyboard, not echoed onto the terminal */
    pub const OUT: u16 = 0x21; /* output a character */
    pub const PUTS: u16 = 0x22; /* output a word string */
    pub const IN: u16 = 0x23; /* get character from keyboard, echoed onto the terminal */
    pub const PUTSP: u16 = 0x24; /* output a byte string */
    pub const HALT: u16 = 0x25; /* halt the program */
}

enum MR {
    KBSR = 0xFE00, /* status */
    KBDR = 0xFE02, /* data */
}

struct LC3 {
    memory: [u16; MEMORY_MAX],
    reg: Regs,
}

fn sign_extend(mut x: u16, bit_count: u16) -> u16 {
    if (x >> (bit_count - 1)) & 1 != 0 {
        x |= 0xFFFF << bit_count;
    }
    x
}

fn getchar() -> u8 {
    io::stdin().bytes().next().unwrap().unwrap()
}

fn check_key() -> bool {
    let stdin_fd = io::stdin().as_raw_fd();
    let mut readfds = unsafe { std::mem::zeroed::<libc::fd_set>() };
    unsafe {
        libc::FD_ZERO(&mut readfds);
        libc::FD_SET(stdin_fd, &mut readfds);
    }

    let mut timeout = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    unsafe {
        libc::select(
            stdin_fd + 1,
            &mut readfds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut timeout,
        ) != 0
    }
}

fn disable_input_buffering() -> libc::termios {
    let stdin_fd = io::stdin().as_raw_fd();
    let mut original_tio = unsafe { std::mem::zeroed::<libc::termios>() };
    unsafe { libc::tcgetattr(stdin_fd, &mut original_tio) };

    let mut new_tio = original_tio;
    new_tio.c_lflag &= !(libc::ICANON | libc::ECHO);
    unsafe { libc::tcsetattr(stdin_fd, libc::TCSANOW, &new_tio) };

    original_tio
}

fn restore_input_buffering(original_tio: &libc::termios) {
    let stdin_fd = io::stdin().as_raw_fd();
    unsafe { libc::tcsetattr(stdin_fd, libc::TCSANOW, original_tio) };
}

impl LC3 {
    fn update_flags(&mut self, r: usize) {
        self.reg[R::COND] = if self.reg[r] == 0 {
            FL::ZRO as u16
        } else if (self.reg[r] >> 15) != 0 {
            FL::NEG as u16
        } else {
            FL::POS as u16
        };
    }

    fn mem_write(&mut self, address: u16, val: u16) {
        self.memory[address as usize] = val;
    }

    fn mem_read(&mut self, address: u16) -> u16 {
        if address == MR::KBSR as u16 {
            if check_key() {
                self.memory[MR::KBSR as usize] = 1 << 15;
                self.memory[MR::KBDR as usize] = getchar() as u16;
            } else {
                self.memory[MR::KBSR as usize] = 0;
            }
        }
        self.memory[address as usize]
    }

    fn read_image(&mut self, path: &str) -> io::Result<()> {
        let file = File::open(path)?;
        let mut reader = BufReader::new(file);

        let mut buf = [0u8; 2];
        reader.read_exact(&mut buf)?;
        let origin = u16::from_be_bytes(buf);

        let mut address = origin as usize;
        while reader.read_exact(&mut buf).is_ok() {
            if address >= MEMORY_MAX {break;}
            self.memory[address] = u16::from_be_bytes(buf);
            address += 1;
        }
        Ok(())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: lc3 [image-file1] ...");
        std::process::exit(2);
    }

    let original_tio = disable_input_buffering();
    ctrlc::set_handler(move || {
        restore_input_buffering(&original_tio);
        println!();
        std::process::exit(-2);
    })
    .expect("Error setting Ctrl-C handler");

    let mut vm = LC3 {
        memory: [0; MEMORY_MAX],
        reg: Regs([0; REG_COUNT]),
    };

    for path in &args[1..] {
        vm.read_image(path).unwrap_or_else(|e| {
            eprintln!("Failed to load image {}: {}", path, e);
            std::process::exit(1);
        });
    }

    vm.reg[R::COND] = FL::ZRO as u16;
    vm.reg[R::PC] = PC_START;

    let mut running = true;
    while running {
        let instr = vm.mem_read(vm.reg[R::PC]);
        vm.reg[R::PC] += 1;
        let op = instr >> 12;

        let r0 = ((instr >> 9) & 0x7) as usize;
        let r1 = ((instr >> 6) & 0x7) as usize;
        let imm_flag = (instr >> 5) & 0x1;

        let pc = vm.reg[R::PC];
        let pc_plus_off = pc.wrapping_add(sign_extend(instr & 0x1FF, 9));
        let base_plus_off = vm.reg[r1].wrapping_add(sign_extend(instr & 0x3F, 6));

        match op {
            OP::ADD => {
                if imm_flag != 0 {
                    let imm5 = sign_extend(instr & 0x1F, 5);
                    vm.reg[r0] = vm.reg[r1].wrapping_add(imm5);
                } else {
                    let r2 = (instr & 0x7) as usize;
                    vm.reg[r0] = vm.reg[r1].wrapping_add(vm.reg[r2]);
                }
                vm.update_flags(r0);
            }
            OP::AND => {
                if imm_flag != 0 {
                    let imm5 = sign_extend(instr & 0x1f, 5);
                    vm.reg[r0] = vm.reg[r1] & imm5;
                } else {
                    let r2 = (instr & 0x7) as usize;
                    vm.reg[r0] = vm.reg[r1] & vm.reg[r2];
                }
                vm.update_flags(r0);
            }
            OP::NOT => {
                vm.reg[r0] = !vm.reg[r1];
                vm.update_flags(r0);
            }
            OP::BR => {
                if (r0 as u16) & vm.reg[R::COND] != 0 {
                    vm.reg[R::PC] = pc_plus_off;
                }
            }
            OP::JMP => {
                vm.reg[R::PC] = vm.reg[r1];
            }
            OP::JSR => {
                vm.reg[R::R7] = vm.reg[R::PC];
                if (instr >> 11) & 1 != 0 {
                    vm.reg[R::PC] = pc.wrapping_add(sign_extend(instr & 0x7FF, 11));
                } else {
                    vm.reg[R::PC] = vm.reg[r1];
                }
            }
            OP::LD => {
                vm.reg[r0] = vm.mem_read(pc_plus_off);
                vm.update_flags(r0);
            }
            OP::LDR => {
                vm.reg[r0] = vm.mem_read(base_plus_off);
                vm.update_flags(r0);
            }
            OP::LEA => {
                vm.reg[r0] = pc_plus_off;
                vm.update_flags(r0);
            }
            OP::LDI => {
                let addr = vm.mem_read(pc_plus_off);
                vm.reg[r0] = vm.mem_read(addr);
                vm.update_flags(r0);
            }
            OP::ST => {
                vm.mem_write(pc_plus_off, vm.reg[r0]);
            }
            OP::STI => {
                let addr = vm.mem_read(pc_plus_off);
                vm.mem_write(addr, vm.reg[r0]);
            }
            OP::STR => {
                vm.mem_write(base_plus_off, vm.reg[r0]);
            }
            OP::TRAP => {
                vm.reg[R::R7] = vm.reg[R::PC];
                match instr & 0xFF {
                    TRAP::GETC => {
                        vm.reg[R::R0] = getchar() as u16;
                        vm.update_flags(R::R0 as usize);
                    }
                    TRAP::OUT => {
                        let c = vm.reg[R::R0] as u8 as char;
                        print!("{}", c);
                        io::stdout().flush().unwrap();
                    }
                    TRAP::PUTS => {
                        let mut addr = vm.reg[R::R0];
                        while vm.memory[addr as usize] != 0 {
                            let c = vm.memory[addr as usize] as u8 as char;
                            print!("{}", c);
                            addr += 1;
                        }
                        io::stdout().flush().unwrap();
                    }
                    TRAP::IN => {
                        print!("Enter a character: ");
                        io::stdout().flush().unwrap();
                        let c = getchar() as char;
                        print!("{}", c);
                        io::stdout().flush().unwrap();
                        vm.reg[R::R0] = c as u16;
                        vm.update_flags(R::R0 as usize);
                    }
                    TRAP::PUTSP => {
                        let mut addr = vm.reg[R::R0];
                        while vm.memory[addr as usize] != 0 {
                            let word = vm.memory[addr as usize];
                            let c1 = (word & 0xFF) as u8 as char;
                            print!("{}", c1);
                            let c2 = (word >> 8) as u8;
                            if c2 != 0 {
                                print!("{}", c2 as char);
                            }
                            addr += 1;
                        }
                        io::stdout().flush().unwrap();
                    }
                    TRAP::HALT => {
                        print!("HALT");
                        io::stdout().flush().unwrap();
                        running = false;
                    }
                    _ => unreachable!(),
                }
            }
            OP::RTI | OP::RET => {}

            _ => unreachable!(),
        }
    }
    restore_input_buffering(&original_tio);
}
