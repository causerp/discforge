use crate::error::{Error, Result};
use crate::image::{
    ImageMetadata, SECTOR_MODE2_2336_SIZE, SECTOR_RAW_SIZE, SECTOR_USER_SIZE, Sector, Session,
    Track, TrackMode,
};
use crate::source::ImageReader;
use crate::util::ecc;
use crate::util::sector::{write_mode1_sync_header, write_mode2_sync_header};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IsoLayout {
    /// 2048-byte cooked user data only.
    Cooked,
    /// 2352-byte raw sectors (Mode 1 or Mode 2).
    Raw,
    /// 2336-byte Mode 2 formless payload (8-byte subheader + data + EDC).
    Mode2Payload,
}

pub struct IsoReader {
    file: File,
    meta: ImageMetadata,
    layout: IsoLayout,
    mode: TrackMode,
}

impl IsoReader {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        if size == 0 {
            return Err(Error::Invalid("ISO file is empty".into()));
        }

        let layout = sniff_layout(&file, size)?;
        let sector_size = match layout {
            IsoLayout::Cooked => SECTOR_USER_SIZE as u64,
            IsoLayout::Raw => SECTOR_RAW_SIZE as u64,
            IsoLayout::Mode2Payload => SECTOR_MODE2_2336_SIZE as u64,
        };
        if size % sector_size != 0 {
            return Err(Error::Invalid(format!(
                "ISO size is not a multiple of {} bytes",
                sector_size
            )));
        }
        let sectors = (size / sector_size) as u32;

        let mode = match layout {
            IsoLayout::Cooked => TrackMode::Mode1,
            IsoLayout::Raw => peek_raw_iso_mode(&file)?,
            IsoLayout::Mode2Payload => TrackMode::Mode2,
        };

        let media_dvd = crate::optical::looks_like_dvd_image(path);
        let mut meta = ImageMetadata {
            source_format: "iso".into(),
            sessions: vec![Session::new(vec![Track::new(
                1,
                mode,
                0,
                0,
                sectors,
                sector_size as u32,
            )])],
            total_sectors: sectors,
            files: vec![path.to_path_buf()],
            subchannel_present: false,
            media_dvd,
            warnings: Vec::new(),
        };
        if layout == IsoLayout::Mode2Payload {
            meta.add_warning(
                "ISO uses 2336-byte Mode 2 sectors; normalized to raw 2352 bytes on read",
            );
        }

        Ok(Self {
            file,
            meta,
            layout,
            mode,
        })
    }
}

fn sniff_layout(file: &File, size: u64) -> Result<IsoLayout> {
    // A raw 2352-byte dump always starts with the 12-byte sync pattern.
    let mut head = [0u8; 12];
    let mut f = file.try_clone()?;
    f.seek(SeekFrom::Start(0))?;
    if f.read_exact(&mut head).is_ok()
        && head[0] == 0x00
        && head[1..11] == [0xFF; 10]
        && head[11] == 0x00
    {
        return Ok(IsoLayout::Raw);
    }

    // Prefer the layout whose LBA 16 contains an ISO 9660 primary volume
    // descriptor. This disambiguates the rare file whose size is divisible by
    // more than one sector size.
    if size.is_multiple_of(SECTOR_USER_SIZE as u64) && pvd_at(file, 16 * SECTOR_USER_SIZE as u64, 0)
    {
        return Ok(IsoLayout::Cooked);
    }
    if size.is_multiple_of(SECTOR_RAW_SIZE as u64) && pvd_at(file, 16 * SECTOR_RAW_SIZE as u64, 16)
    {
        return Ok(IsoLayout::Raw);
    }
    if size.is_multiple_of(SECTOR_MODE2_2336_SIZE as u64)
        && pvd_at(file, 16 * SECTOR_MODE2_2336_SIZE as u64, 8)
    {
        return Ok(IsoLayout::Mode2Payload);
    }

    // No volume descriptor (e.g. a bare data image). Fall back to divisibility.
    if size.is_multiple_of(SECTOR_USER_SIZE as u64) {
        Ok(IsoLayout::Cooked)
    } else if size.is_multiple_of(SECTOR_RAW_SIZE as u64) {
        Ok(IsoLayout::Raw)
    } else if size.is_multiple_of(SECTOR_MODE2_2336_SIZE as u64) {
        Ok(IsoLayout::Mode2Payload)
    } else {
        Err(Error::Invalid(
            "cannot determine ISO sector size (not 2048, 2352, or 2336 bytes)".into(),
        ))
    }
}

fn pvd_at(file: &File, offset: u64, data_offset: u64) -> bool {
    let mut f = match file.try_clone() {
        Ok(f) => f,
        Err(_) => return false,
    };
    if f.seek(SeekFrom::Start(offset + data_offset + 1)).is_err() {
        return false;
    }
    let mut id = [0u8; 5];
    f.read_exact(&mut id).is_ok() && (&id == b"CD001" || &id == b"BEA01")
}

fn peek_raw_iso_mode(file: &File) -> Result<TrackMode> {
    let mut f = file.try_clone()?;
    f.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 24];
    if f.read_exact(&mut head).is_err() {
        return Ok(TrackMode::Mode1);
    }
    match head[15] {
        0x01 => Ok(TrackMode::Mode1),
        0x02 => {
            if head[18] & 0x20 != 0 {
                Ok(TrackMode::Mode2Form2)
            } else {
                Ok(TrackMode::Mode2Form1)
            }
        }
        _ => Ok(TrackMode::Mode1),
    }
}

impl ImageReader for IsoReader {
    fn metadata(&self) -> &ImageMetadata {
        &self.meta
    }

    fn read_sectors(&mut self, lba: u32, buf: &mut [Sector]) -> Result<usize> {
        if lba >= self.meta.total_sectors {
            return Ok(0);
        }
        let remaining = (self.meta.total_sectors - lba) as usize;
        let n = buf.len().min(remaining);
        match self.layout {
            IsoLayout::Cooked => {
                self.file
                    .seek(SeekFrom::Start(lba as u64 * SECTOR_USER_SIZE as u64))?;
                for (i, s) in buf.iter_mut().enumerate().take(n) {
                    s.bytes = [0u8; SECTOR_RAW_SIZE];
                    write_mode1_sync_header(&mut s.bytes, lba + i as u32);
                    self.file
                        .read_exact(&mut s.bytes[16..16 + SECTOR_USER_SIZE])?;
                    ecc::generate_mode1(&mut s.bytes);
                }
            }
            IsoLayout::Raw => {
                self.file
                    .seek(SeekFrom::Start(lba as u64 * SECTOR_RAW_SIZE as u64))?;
                for s in buf.iter_mut().take(n) {
                    s.bytes = [0u8; SECTOR_RAW_SIZE];
                    self.file.read_exact(&mut s.bytes)?;
                }
            }
            IsoLayout::Mode2Payload => {
                self.file
                    .seek(SeekFrom::Start(lba as u64 * SECTOR_MODE2_2336_SIZE as u64))?;
                for (i, s) in buf.iter_mut().enumerate().take(n) {
                    s.bytes = [0u8; SECTOR_RAW_SIZE];
                    write_mode2_sync_header(&mut s.bytes, lba + i as u32);
                    self.file
                        .read_exact(&mut s.bytes[16..16 + SECTOR_MODE2_2336_SIZE])?;
                }
            }
        }
        let _ = self.mode;
        Ok(n)
    }
}
