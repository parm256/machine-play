//! RAM with capability tags, and memory-mapped devices.

use crate::cap::Cap;

const GRANULE: u64 = 16;

/// What a device write did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceWrite {
    Done,
    /// The guest asked to stop the machine with this code.
    Exit(u64),
}

pub trait Device {
    /// Reads at an offset, or `None` if the offset doesn't exist. `now` is the
    /// current cycle.
    fn read(&mut self, offset: u64, size: u64, now: u64) -> Option<u64>;

    /// Writes at an offset, or `None` if the offset doesn't exist.
    fn write(&mut self, offset: u64, size: u64, value: u64, now: u64) -> Option<DeviceWrite>;

    /// True while this device's interrupt line is high.
    fn irq(&mut self, _now: u64) -> bool {
        false
    }

    /// The next cycle at which `irq` will change by itself.
    fn next_event(&self, _now: u64) -> Option<u64> {
        None
    }

    /// True if this device can raise an interrupt from outside the machine, as
    /// console input can.
    fn wakes_async(&self) -> bool {
        false
    }
}

struct Mapped {
    base: u64,
    len: u64,
    device: Box<dyn Device>,
}

pub struct Bus {
    ram_base: u64,
    ram: Vec<u8>,
    tags: Vec<bool>,
    devices: Vec<Mapped>,
    /// Current cycle, passed to devices.
    pub now: u64,
    /// Set by device writes, since they can change when the next event is.
    pub devices_dirty: bool,
    /// Set when a device asks to stop the machine.
    pub exit: Option<u64>,
}

impl Bus {
    pub fn new(ram_base: u64, ram_bytes: u64) -> Bus {
        Bus {
            ram_base,
            ram: vec![0; ram_bytes as usize],
            tags: vec![false; ram_bytes.div_ceil(GRANULE) as usize],
            devices: Vec::new(),
            now: 0,
            devices_dirty: false,
            exit: None,
        }
    }

    /// Maps a device. Its interrupt bit is the order it was added in.
    pub fn add_device(&mut self, base: u64, len: u64, device: Box<dyn Device>) {
        self.devices.push(Mapped { base, len, device });
    }

    pub fn ram_base(&self) -> u64 {
        self.ram_base
    }

    /// Copies an image into RAM, clearing the tags it overwrites.
    pub fn load_image(&mut self, addr: u64, image: &[u8]) -> Result<(), String> {
        let start = self
            .ram_offset(addr, image.len() as u64)
            .ok_or_else(|| format!("image of {} bytes doesn't fit at {addr:#x}", image.len()))?;
        self.ram[start..start + image.len()].copy_from_slice(image);
        for granule in start / GRANULE as usize..(start + image.len()).div_ceil(GRANULE as usize) {
            self.tags[granule] = false;
        }
        Ok(())
    }

    fn ram_offset(&self, addr: u64, len: u64) -> Option<usize> {
        let offset = addr.checked_sub(self.ram_base)?;
        let end = offset.checked_add(len)?;
        (end <= self.ram.len() as u64).then_some(offset as usize)
    }

    pub fn is_ram(&self, addr: u64, len: u64) -> bool {
        self.ram_offset(addr, len).is_some()
    }

    fn device_at(&mut self, addr: u64, size: u64) -> Option<(&mut Mapped, u64)> {
        self.devices.iter_mut().find_map(|mapped| {
            let offset = addr.checked_sub(mapped.base)?;
            (offset.checked_add(size)? <= mapped.len).then_some((mapped, offset))
        })
    }

    /// Reads up to 8 bytes from RAM or a device, zero-extended.
    pub fn read(&mut self, addr: u64, size: u64) -> Option<u64> {
        if let Some(offset) = self.ram_offset(addr, size) {
            let mut bytes = [0; 8];
            bytes[..size as usize].copy_from_slice(&self.ram[offset..offset + size as usize]);
            return Some(u64::from_le_bytes(bytes));
        }
        let now = self.now;
        let (mapped, offset) = self.device_at(addr, size)?;
        mapped.device.read(offset, size, now)
    }

    /// Writes up to 8 bytes to RAM or a device. A RAM write clears the tag of
    /// the granule it touches. Callers have already checked alignment, so a
    /// write never spans two granules.
    pub fn write(&mut self, addr: u64, size: u64, value: u64) -> Option<()> {
        if let Some(offset) = self.ram_offset(addr, size) {
            self.ram[offset..offset + size as usize]
                .copy_from_slice(&value.to_le_bytes()[..size as usize]);
            self.tags[offset / GRANULE as usize] = false;
            return Some(());
        }
        let now = self.now;
        let (mapped, offset) = self.device_at(addr, size)?;
        match mapped.device.write(offset, size, value, now)? {
            DeviceWrite::Done => {}
            DeviceWrite::Exit(code) => self.exit = Some(code),
        }
        self.devices_dirty = true;
        Some(())
    }

    /// Reads a 16-byte value and its tag as one unit. RAM only.
    pub fn read_cap(&self, addr: u64) -> Option<Cap> {
        let offset = self.ram_offset(addr, GRANULE)?;
        let word = |at: usize| {
            let bytes: [u8; 8] = self.ram[at..at + 8].try_into().expect("slice is 8 bytes");
            u64::from_le_bytes(bytes)
        };
        Some(Cap {
            addr: word(offset),
            meta: word(offset + 8),
            tag: self.tags[offset / GRANULE as usize],
        })
    }

    /// Writes a 16-byte value and its tag as one unit. RAM only.
    pub fn write_cap(&mut self, addr: u64, value: Cap) -> Option<()> {
        let offset = self.ram_offset(addr, GRANULE)?;
        self.ram[offset..offset + 8].copy_from_slice(&value.addr.to_le_bytes());
        self.ram[offset + 8..offset + 16].copy_from_slice(&value.meta.to_le_bytes());
        self.tags[offset / GRANULE as usize] = value.tag;
        Some(())
    }

    /// The level of every device's interrupt line, by device order.
    pub fn poll_irqs(&mut self, now: u64) -> u64 {
        let mut pending = 0;
        for (bit, mapped) in self.devices.iter_mut().enumerate() {
            if mapped.device.irq(now) {
                pending |= 1 << bit;
            }
        }
        pending
    }

    /// The earliest cycle at which a device's interrupt line will change.
    pub fn next_event(&self, now: u64) -> Option<u64> {
        self.devices.iter().filter_map(|mapped| mapped.device.next_event(now)).min()
    }

    pub fn wakes_async(&self) -> bool {
        self.devices.iter().any(|mapped| mapped.device.wakes_async())
    }
}
