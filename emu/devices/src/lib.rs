//! Memory-mapped devices and the standard machine map.

use emu_core::{Device, DeviceWrite};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

pub const RAM_BASE: u64 = 0x8000_0000;
pub const CONSOLE_BASE: u64 = 0x1000_0000;
pub const TIMER_BASE: u64 = 0x1000_1000;
pub const EXIT_BASE: u64 = 0x1000_2000;
pub const DEVICE_LEN: u64 = 0x1000;

/// Interrupt bits, by device order in the standard machine.
pub const CONSOLE_IRQ: u64 = 1 << 0;
pub const TIMER_IRQ: u64 = 1 << 1;

/// A byte console. Offset 0 writes a byte or reads the next received byte, or
/// 0 if none. Offset 8 reads a status word, with bit 0 set when a byte is
/// ready. Its interrupt line is high while a byte is ready.
pub struct Console {
    output: Box<dyn Write + Send>,
    input: Option<Receiver<u8>>,
    received: VecDeque<u8>,
}

/// Console output captured for tests.
#[derive(Clone, Default)]
pub struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().expect("console lock").clone()
    }
}

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("console lock").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Console {
    /// A console on the host's stdin and stdout. A background thread reads
    /// stdin, so the machine never blocks on it.
    pub fn stdio() -> Console {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut byte = [0];
            while let Ok(1) = std::io::stdin().read(&mut byte) {
                if sender.send(byte[0]).is_err() {
                    break;
                }
            }
        });
        Console {
            output: Box::new(std::io::stdout()),
            input: Some(receiver),
            received: VecDeque::new(),
        }
    }

    /// A console with fixed input, and output captured in memory.
    pub fn captured(input: &[u8]) -> (Console, Captured) {
        let captured = Captured::default();
        let console = Console {
            output: Box::new(captured.clone()),
            input: None,
            received: input.iter().copied().collect(),
        };
        (console, captured)
    }

    fn drain_input(&mut self) {
        while let Some(receiver) = &self.input {
            match receiver.try_recv() {
                Ok(byte) => self.received.push_back(byte),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.input = None,
            }
        }
    }
}

impl Device for Console {
    fn read(&mut self, offset: u64, _size: u64, _now: u64) -> Option<u64> {
        self.drain_input();
        match offset {
            0 => Some(self.received.pop_front().unwrap_or(0) as u64),
            8 => Some(!self.received.is_empty() as u64),
            _ => None,
        }
    }

    fn write(&mut self, offset: u64, _size: u64, value: u64, _now: u64) -> Option<DeviceWrite> {
        if offset != 0 {
            return None;
        }
        // A closed host stdout shouldn't change what the guest computes.
        let _ = self.output.write_all(&[value as u8]);
        let _ = self.output.flush();
        Some(DeviceWrite::Done)
    }

    fn irq(&mut self, _now: u64) -> bool {
        self.drain_input();
        !self.received.is_empty()
    }

    fn wakes_async(&self) -> bool {
        self.input.is_some()
    }
}

/// A cycle timer. Offset 0 reads the time, and offset 8 holds the compare
/// value. Its interrupt line is high while time >= compare.
pub struct Timer {
    compare: u64,
}

impl Timer {
    pub fn new() -> Timer {
        Timer { compare: u64::MAX }
    }
}

impl Default for Timer {
    fn default() -> Timer {
        Timer::new()
    }
}

impl Device for Timer {
    fn read(&mut self, offset: u64, _size: u64, now: u64) -> Option<u64> {
        match offset {
            0 => Some(now),
            8 => Some(self.compare),
            _ => None,
        }
    }

    fn write(&mut self, offset: u64, _size: u64, value: u64, _now: u64) -> Option<DeviceWrite> {
        if offset != 8 {
            return None;
        }
        self.compare = value;
        Some(DeviceWrite::Done)
    }

    fn irq(&mut self, now: u64) -> bool {
        now >= self.compare
    }

    fn next_event(&self, now: u64) -> Option<u64> {
        (self.compare != u64::MAX && self.compare > now).then_some(self.compare)
    }
}

/// Stops the machine. Writing to offset 0 halts with that code.
pub struct Exit;

impl Device for Exit {
    fn read(&mut self, _offset: u64, _size: u64, _now: u64) -> Option<u64> {
        None
    }

    fn write(&mut self, offset: u64, _size: u64, value: u64, _now: u64) -> Option<DeviceWrite> {
        (offset == 0).then_some(DeviceWrite::Exit(value))
    }
}
