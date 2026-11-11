//! The fast engine: a fetch-decode-execute loop that answers what a program
//! computes, with no timing model. One instruction is one cycle.

use emu_core::{Machine, Stop};
use emu_devices::{Console, Exit, Timer, CONSOLE_BASE, DEVICE_LEN, EXIT_BASE, RAM_BASE, TIMER_BASE};
use std::time::Duration;

/// Devices are polled at least this often, in cycles. A device's own next
/// event can bring the poll forward, so timer interrupts stay deterministic.
const POLL_INTERVAL: u64 = 4096;
const IDLE_SLEEP: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Debug, Default)]
pub struct RunOptions {
    /// Stop after this many retired instructions.
    pub max_insns: Option<u64>,
    /// Print each instruction to stderr before it runs.
    pub trace: bool,
}

/// Builds the standard machine, with its devices in interrupt-bit order.
pub fn standard_machine(ram_bytes: u64, console: Console) -> Machine {
    let mut machine = Machine::new(RAM_BASE, ram_bytes);
    machine.bus.add_device(CONSOLE_BASE, DEVICE_LEN, Box::new(console));
    machine.bus.add_device(TIMER_BASE, DEVICE_LEN, Box::new(Timer::new()));
    machine.bus.add_device(EXIT_BASE, DEVICE_LEN, Box::new(Exit));
    machine
}

fn next_poll(machine: &Machine) -> u64 {
    let periodic = machine.cycle.saturating_add(POLL_INTERVAL);
    machine.bus.next_event(machine.cycle).map_or(periodic, |event| event.min(periodic))
}

/// Advances a machine paused in `wait`, returning `Err` if it can never wake.
fn idle(machine: &mut Machine) -> Result<(), Stop> {
    if machine.pending_interrupts() != 0 {
        machine.waiting = false;
    } else if let Some(event) = machine.bus.next_event(machine.cycle) {
        // Nothing runs until then, so skip straight to it.
        machine.cycle = event;
    } else if machine.bus.wakes_async() {
        std::thread::sleep(IDLE_SLEEP);
    } else {
        return Err(Stop::Deadlock);
    }
    Ok(())
}

fn trace(machine: &mut Machine) {
    let pc = machine.pcc.addr;
    if !machine.bus.is_ram(pc, 4) {
        eprintln!("{pc:#018x}: <not in RAM>");
        return;
    }
    let word = machine.bus.read(pc, 4).unwrap_or(0) as u32;
    match arch::decode(word) {
        Some(inst) => eprintln!("{pc:#018x}: {word:08x} {inst:?}"),
        None => eprintln!("{pc:#018x}: {word:08x} <illegal>"),
    }
}

/// Runs until the machine stops.
pub fn run(machine: &mut Machine, options: RunOptions) -> Stop {
    let mut poll_at = 0;
    loop {
        if machine.cycle >= poll_at || machine.bus.devices_dirty {
            machine.poll_devices();
            poll_at = next_poll(machine);
        }
        if machine.waiting {
            if let Err(stop) = idle(machine) {
                return stop;
            }
            // Idling can move time, so the next pass must look at devices.
            poll_at = machine.cycle.min(poll_at);
            continue;
        }
        if options.max_insns.is_some_and(|max| machine.instret >= max) {
            return Stop::InsnLimit;
        }
        if options.trace {
            trace(machine);
        }
        if let Err(stop) = machine.step() {
            return stop;
        }
    }
}
