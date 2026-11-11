//! Runs a flat little-endian image on the standard machine.

use arch::SysReg;
use emu_core::{Machine, Stop};
use emu_devices::{Console, RAM_BASE};
use emu_fast::{run, standard_machine, RunOptions};
use std::process::ExitCode;

const USAGE: &str = "usage: emu-fast image.bin [--ram-mib N] [--max-insns N] [--trace]";
const DEFAULT_RAM_MIB: u64 = 64;

struct Args {
    image: String,
    ram_mib: u64,
    options: RunOptions,
}

fn parse_args() -> Result<Args, String> {
    let mut image = None;
    let mut ram_mib = DEFAULT_RAM_MIB;
    let mut options = RunOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = |flag: &str| -> Result<u64, String> {
            let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
            value.parse().map_err(|_| format!("{flag}: not a number: {value}"))
        };
        match arg.as_str() {
            "--ram-mib" => ram_mib = number("--ram-mib")?,
            "--max-insns" => options.max_insns = Some(number("--max-insns")?),
            "--trace" => options.trace = true,
            flag if flag.starts_with("--") => return Err(format!("unknown flag {flag}")),
            path if image.is_none() => image = Some(path.to_string()),
            extra => return Err(format!("unexpected argument {extra}")),
        }
    }
    Ok(Args { image: image.ok_or("no image given")?, ram_mib, options })
}

fn dump_state(machine: &Machine) {
    eprintln!("pc {:#018x}  cycle {}  instret {}", machine.pcc.addr, machine.cycle, machine.instret);
    eprintln!("CAUSE {}  TVAL {:#x}", machine.sys_reg(SysReg::Cause).addr, machine.sys_reg(SysReg::Tval).addr);
    for (index, value) in machine.x.iter().enumerate().filter(|(_, value)| value.addr != 0 || value.tag) {
        eprintln!("x{index:<2} {:#018x} tag {} meta {:#018x}", value.addr, value.tag as u8, value.meta);
    }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("emu-fast: {message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let image = match std::fs::read(&args.image) {
        Ok(image) => image,
        Err(error) => {
            eprintln!("emu-fast: can't read {}: {error}", args.image);
            return ExitCode::from(2);
        }
    };
    let mut machine = standard_machine(args.ram_mib * 1024 * 1024, Console::stdio());
    if let Err(message) = machine.bus.load_image(RAM_BASE, &image) {
        eprintln!("emu-fast: {message}");
        return ExitCode::from(2);
    }
    match run(&mut machine, args.options) {
        Stop::Exit(code) => ExitCode::from(code as u8),
        stop => {
            eprintln!("emu-fast: stopped: {stop:?}");
            dump_state(&machine);
            ExitCode::FAILURE
        }
    }
}
