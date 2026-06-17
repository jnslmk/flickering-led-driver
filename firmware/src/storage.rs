//! Flash-backed runtime configuration store.
//!
//! The newest valid slot in the last flash sector wins. Slots are fixed-size and
//! versioned so WiFi identity, hostname, effect parameters, curve points, mode,
//! and dim level survive reboots.

use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
use esp_storage::FlashStorage;
use flickering_led_driver::config::{copy_ascii, CurvePoint, LampConfig, SyncRole};
use flickering_led_driver::mode::{Mode, ModeParams};

const SLOT_OFFSET: u32 = 0x3F_F000;
const SECTOR_SIZE: u32 = 4096;
const MAGIC: [u8; 4] = [b'F', b'L', b'K', b'2'];
const LEGACY_MAGIC: [u8; 4] = [b'F', b'L', b'K', b'1'];
const SLOT_COUNT: usize = 8;
const SLOT_SIZE: usize = SECTOR_SIZE as usize / SLOT_COUNT;
const HEADER_SIZE: usize = 16;

pub struct Store<'d> {
    flash: FlashStorage<'d>,
}

impl<'d> Store<'d> {
    pub fn new(flash: esp_hal::peripherals::FLASH<'d>) -> Self {
        Self {
            flash: FlashStorage::new(flash),
        }
    }

    pub fn flash_mut(&mut self) -> &mut FlashStorage<'d> {
        &mut self.flash
    }

    pub fn load_config(&mut self) -> Option<(LampConfig, u8)> {
        let mut buf = [0u8; SECTOR_SIZE as usize];
        if self.flash.read(SLOT_OFFSET, &mut buf).is_err() {
            return None;
        }
        let mut best: Option<(u32, LampConfig, u8)> = None;
        for i in 0..SLOT_COUNT {
            let base = i * SLOT_SIZE;
            if let Some((counter, cfg, dim_q)) = decode_config_slot(&buf[base..base + SLOT_SIZE]) {
                match best {
                    Some((c, _, _)) if c >= counter => {}
                    _ => best = Some((counter, cfg, dim_q)),
                }
            }
        }
        best.map(|(_, cfg, dim_q)| (cfg, dim_q)).or_else(|| {
            self.load_legacy().map(|(mode, dim_q)| {
                let mut cfg = LampConfig::default();
                cfg.effect.mode = mode;
                cfg.effect.params = ModeParams::for_mode(mode);
                (cfg, dim_q)
            })
        })
    }

    pub fn save_config(&mut self, cfg: &LampConfig, dim_q: u8) -> bool {
        let next_counter = self.highest_counter().wrapping_add(1).max(1);
        let mut sector = [0xFFu8; SECTOR_SIZE as usize];
        let _ = self.flash.read(SLOT_OFFSET, &mut sector);

        let mut target = None;
        for i in 0..SLOT_COUNT {
            let base = i * SLOT_SIZE;
            if decode_config_slot(&sector[base..base + SLOT_SIZE]).is_none() {
                target = Some(i);
                break;
            }
        }

        if target.is_none() {
            if self
                .flash
                .erase(SLOT_OFFSET, SLOT_OFFSET + SECTOR_SIZE)
                .is_err()
            {
                return false;
            }
            sector = [0xFFu8; SECTOR_SIZE as usize];
            target = Some(0);
        }

        let base = target.unwrap_or(0) * SLOT_SIZE;
        encode_config_slot(
            &mut sector[base..base + SLOT_SIZE],
            next_counter,
            cfg,
            dim_q,
        );
        self.flash
            .erase(SLOT_OFFSET, SLOT_OFFSET + SECTOR_SIZE)
            .is_ok()
            && self.flash.write(SLOT_OFFSET, &sector).is_ok()
    }

    // Compatibility wrappers kept for older tests/tools.
    #[allow(dead_code)]
    pub fn load(&mut self) -> Option<(Mode, u8)> {
        self.load_config()
            .map(|(cfg, dim_q)| (cfg.effect.mode, dim_q))
    }

    #[allow(dead_code)]
    pub fn save(&mut self, mode: Mode, dim_q: u8) -> bool {
        let mut cfg = self
            .load_config()
            .map(|(cfg, _)| cfg)
            .unwrap_or_else(LampConfig::default);
        cfg.effect.mode = mode;
        cfg.effect.params = ModeParams::for_mode(mode);
        self.save_config(&cfg, dim_q)
    }

    fn highest_counter(&mut self) -> u32 {
        let mut buf = [0u8; SECTOR_SIZE as usize];
        if self.flash.read(SLOT_OFFSET, &mut buf).is_err() {
            return 0;
        }
        let mut best = 0;
        for i in 0..SLOT_COUNT {
            let base = i * SLOT_SIZE;
            if let Some((counter, _, _)) = decode_config_slot(&buf[base..base + SLOT_SIZE]) {
                best = best.max(counter);
            }
        }
        best
    }

    fn load_legacy(&mut self) -> Option<(Mode, u8)> {
        let mut buf = [0u8; SECTOR_SIZE as usize];
        if self.flash.read(SLOT_OFFSET, &mut buf).is_err() {
            return None;
        }
        let mut best: Option<(u32, Mode, u8)> = None;
        for i in 0..8 {
            let base = 16 + i * ((SECTOR_SIZE as usize - 16) / 8);
            if base + 12 > buf.len() || buf[base + 4..base + 8] != LEGACY_MAGIC {
                continue;
            }
            if let Some(mode) = Mode::from_u8(buf[base]) {
                let dim_q = buf[base + 1];
                let counter = u32::from_le_bytes([
                    buf[base + 8],
                    buf[base + 9],
                    buf[base + 10],
                    buf[base + 11],
                ]);
                match best {
                    Some((c, _, _)) if c >= counter => {}
                    _ => best = Some((counter, mode, dim_q)),
                }
            }
        }
        best.map(|(_, mode, dim_q)| (mode, dim_q))
    }
}

fn decode_config_slot(bytes: &[u8]) -> Option<(u32, LampConfig, u8)> {
    if bytes.len() < SLOT_SIZE || bytes[0..4] != MAGIC {
        return None;
    }
    let len = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if len == 0 || HEADER_SIZE + len > SLOT_SIZE {
        return None;
    }
    let checksum = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let counter = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let payload = &bytes[HEADER_SIZE..HEADER_SIZE + len];
    if checksum32(payload) != checksum {
        return None;
    }
    let mut r = Reader {
        bytes: payload,
        pos: 0,
    };
    let mut cfg = LampConfig::default();
    let dim_q = r.u8()?;
    cfg.effect.mode = Mode::from_u8(r.u8()?)?;
    cfg.sync_role = match r.u8()? {
        1 => SyncRole::Main,
        2 => SyncRole::Follower,
        _ => SyncRole::Standalone,
    };
    r.bytes_into(&mut cfg.hostname)?;
    r.bytes_into(&mut cfg.wifi_ssid)?;
    r.bytes_into(&mut cfg.wifi_password)?;
    cfg.effect.speed = r.f32()?;
    cfg.effect.amplitude = r.f32()?;
    cfg.effect.timing_scale = r.f32()?;
    cfg.effect.params = ModeParams {
        min_brightness: r.f32()?,
        max_brightness: r.f32()?,
        slow_period_s: r.f32()?,
        med_period_s: r.f32()?,
        fast_period_s: r.f32()?,
        slow_amount: r.f32()?,
        med_amount: r.f32()?,
        fast_amount: r.f32()?,
        flare_per_s: r.f32()?,
        dip_per_s: r.f32()?,
        flare_amplitude: r.f32()?,
        dip_depth: r.f32()?,
    };
    for p in &mut cfg.effect.curve {
        *p = CurvePoint {
            t: r.f32()?,
            v: r.f32()?,
        };
    }
    cfg.effect.sanitize();
    if cfg.hostname_str().is_empty() {
        copy_ascii("filament-lamp", &mut cfg.hostname);
    }
    Some((counter, cfg, dim_q))
}

fn encode_config_slot(bytes: &mut [u8], counter: u32, cfg: &LampConfig, dim_q: u8) {
    bytes.fill(0xFF);
    let mut payload = [0u8; SLOT_SIZE - HEADER_SIZE];
    let mut w = Writer {
        bytes: &mut payload,
        pos: 0,
    };
    w.u8(dim_q);
    w.u8(cfg.effect.mode as u8);
    w.u8(match cfg.sync_role {
        SyncRole::Standalone => 0,
        SyncRole::Main => 1,
        SyncRole::Follower => 2,
    });
    w.bytes(&cfg.hostname);
    w.bytes(&cfg.wifi_ssid);
    w.bytes(&cfg.wifi_password);
    w.f32(cfg.effect.speed);
    w.f32(cfg.effect.amplitude);
    w.f32(cfg.effect.timing_scale);
    let p = cfg.effect.params;
    for v in [
        p.min_brightness,
        p.max_brightness,
        p.slow_period_s,
        p.med_period_s,
        p.fast_period_s,
        p.slow_amount,
        p.med_amount,
        p.fast_amount,
        p.flare_per_s,
        p.dip_per_s,
        p.flare_amplitude,
        p.dip_depth,
    ] {
        w.f32(v);
    }
    for p in cfg.effect.curve {
        w.f32(p.t);
        w.f32(p.v);
    }
    let len = w.pos;
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..6].copy_from_slice(&(len as u16).to_le_bytes());
    bytes[8..12].copy_from_slice(&checksum32(&payload[..len]).to_le_bytes());
    bytes[12..16].copy_from_slice(&counter.to_le_bytes());
    bytes[HEADER_SIZE..HEADER_SIZE + len].copy_from_slice(&payload[..len]);
}

fn checksum32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811C_9DC5u32, |h, b| {
        h.wrapping_mul(16_777_619) ^ *b as u32
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }
    fn f32(&mut self) -> Option<f32> {
        let b = self.take4()?;
        Some(f32::from_le_bytes(b))
    }
    fn take4(&mut self) -> Option<[u8; 4]> {
        let b = [
            *self.bytes.get(self.pos)?,
            *self.bytes.get(self.pos + 1)?,
            *self.bytes.get(self.pos + 2)?,
            *self.bytes.get(self.pos + 3)?,
        ];
        self.pos += 4;
        Some(b)
    }
    fn bytes_into(&mut self, dst: &mut [u8]) -> Option<()> {
        let end = self.pos + dst.len();
        dst.copy_from_slice(self.bytes.get(self.pos..end)?);
        self.pos = end;
        Some(())
    }
}

struct Writer<'a> {
    bytes: &'a mut [u8],
    pos: usize,
}
impl<'a> Writer<'a> {
    fn u8(&mut self, v: u8) {
        self.bytes[self.pos] = v;
        self.pos += 1;
    }
    fn f32(&mut self, v: f32) {
        self.bytes[self.pos..self.pos + 4].copy_from_slice(&v.to_le_bytes());
        self.pos += 4;
    }
    fn bytes(&mut self, src: &[u8]) {
        let end = self.pos + src.len();
        self.bytes[self.pos..end].copy_from_slice(src);
        self.pos = end;
    }
}
