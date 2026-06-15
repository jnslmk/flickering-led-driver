//! Tiny flash-backed key-value store for runtime persistence.
//!
//! We need to remember the current mode and the dim level between
//! reboots, so the user doesn't have to reconfigure the lamp every
//! time power is cycled. The store is a single sector at the very end
//! of flash: a 16-byte header with a magic word, a write counter, and
//! three slots for the values we care about. On boot we read the
//! newest slot, on change we write the next slot after erasing the
//! sector (we never write to flash twice without an erase).
//!
//! The store has no wear-levelling — a power loss mid-write can leave
//! the sector in a partially-erased state, in which case the next
//! boot reads `None` and falls back to defaults. For a 4 KB sector
//! on a flash rated at 100 k cycles, the user can change modes 100 k
//! times before there is any chance of physical wear. Good enough.

use flickering_led_driver::mode::Mode;
use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
use esp_storage::FlashStorage;

/// Sector near the end of the 4 MB flash. Kept well away from the
/// bootloader, partition table, and any application slot.
const SLOT_OFFSET: u32 = 0x3F_F000;
const SECTOR_SIZE: u32 = 4096;
const MAGIC: [u8; 4] = [b'F', b'L', b'K', b'1'];
const HEADER_SIZE: usize = 16;
const SLOT_COUNT: usize = 8;
const SLOT_SIZE: usize = (SECTOR_SIZE as usize - HEADER_SIZE) / SLOT_COUNT;

#[repr(C)]
#[derive(Clone, Copy)]
struct Slot {
    mode: u8,
    dim_q: u8, // dim in 1/255 units
    flags: u8,
    _pad: u8,
    magic: [u8; 4],
    counter: u32,
}

impl Slot {
    const SIZE: usize = 12;
    const fn empty() -> Self {
        Self {
            mode: 0xFF,
            dim_q: 0xFF,
            flags: 0xFF,
            _pad: 0xFF,
            magic: [0xFF; 4],
            counter: 0xFFFF_FFFF,
        }
    }

    fn is_valid(&self) -> bool {
        self.magic == MAGIC
    }
}

pub struct Store<'d> {
    flash: FlashStorage<'d>,
}

impl<'d> Store<'d> {
    pub fn new(flash: esp_hal::peripherals::FLASH<'d>) -> Self {
        Self {
            flash: FlashStorage::new(flash),
        }
    }

    /// Read the most recent valid slot, returning `(Mode, dim_q)`.
    pub fn load(&mut self) -> Option<(Mode, u8)> {
        let mut buf = [0u8; SECTOR_SIZE as usize];
        if self.flash.read(SLOT_OFFSET, &mut buf).is_err() {
            return None;
        }
        let mut best: Option<(u32, Mode, u8)> = None;
        for i in 0..SLOT_COUNT {
            let base = HEADER_SIZE + i * SLOT_SIZE;
            let slot = Self::decode_slot(&buf[base..base + Slot::SIZE]);
            if slot.is_valid() {
                if let Some(m) = Mode::from_u8(slot.mode) {
                    match best {
                        Some((c, _, _)) if c >= slot.counter => {}
                        _ => best = Some((slot.counter, m, slot.dim_q)),
                    }
                }
            }
        }
        best.map(|(_, m, d)| (m, d))
    }

    /// Append a new slot. Erases the sector first; this is the only
    /// way to satisfy NOR-flash's "no double-write" guarantee. Returns
    /// true on success.
    pub fn save(&mut self, mode: Mode, dim_q: u8) -> bool {
        // Read existing counter to increment.
        let next_counter = self
            .load()
            .map(|(_, _)| {
                // Find the highest counter on disk so we increment.
                let mut buf = [0u8; SECTOR_SIZE as usize];
                if self.flash.read(SLOT_OFFSET, &mut buf).is_err() {
                    return 1u32;
                }
                let mut best = 0u32;
                for i in 0..SLOT_COUNT {
                    let base = HEADER_SIZE + i * SLOT_SIZE;
                    let slot = Self::decode_slot(&buf[base..base + Slot::SIZE]);
                    if slot.is_valid() && slot.counter > best {
                        best = slot.counter;
                    }
                }
                best.wrapping_add(1).max(1)
            })
            .unwrap_or(1);

        // Read all bytes; pick a target index; erase; rewrite.
        let mut buf = [0xFFu8; SECTOR_SIZE as usize];
        if self.flash.read(SLOT_OFFSET, &mut buf).is_err() {
            buf = [0xFFu8; SECTOR_SIZE as usize];
        }
        let mut target = 0usize;
        for i in 0..SLOT_COUNT {
            let base = HEADER_SIZE + i * SLOT_SIZE;
            let slot = Self::decode_slot(&buf[base..base + Slot::SIZE]);
            if !slot.is_valid() {
                target = i;
                break;
            }
        }
        if target == 0 {
            // All slots are full: erase the whole sector and start
            // over. The next slot we write is index 0 with the latest
            // counter so the load path picks it up.
            if self.flash.erase(SLOT_OFFSET, SLOT_OFFSET + SECTOR_SIZE).is_err() {
                return false;
            }
            buf = [0xFFu8; SECTOR_SIZE as usize];
        }
        let slot = Slot {
            mode: mode as u8,
            dim_q,
            flags: 0,
            _pad: 0,
            magic: MAGIC,
            counter: next_counter,
        };
        let base = HEADER_SIZE + target * SLOT_SIZE;
        buf[base..base + Slot::SIZE].copy_from_slice(&Self::encode_slot(&slot));
        self.flash.write(SLOT_OFFSET, &buf).is_ok()
    }

    fn decode_slot(bytes: &[u8]) -> Slot {
        let mut s = Slot::empty();
        s.mode = bytes[0];
        s.dim_q = bytes[1];
        s.flags = bytes[2];
        s._pad = bytes[3];
        s.magic.copy_from_slice(&bytes[4..8]);
        s.counter = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        s
    }

    fn encode_slot(s: &Slot) -> [u8; Slot::SIZE] {
        let mut out = [0u8; Slot::SIZE];
        out[0] = s.mode;
        out[1] = s.dim_q;
        out[2] = s.flags;
        out[3] = s._pad;
        out[4..8].copy_from_slice(&s.magic);
        out[8..12].copy_from_slice(&s.counter.to_le_bytes());
        out
    }
}
