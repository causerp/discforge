use crate::error::{Error, Result};
use crate::image::{ImageMetadata, SECTOR_USER_SIZE, Sector};
use crate::sink::ImageWriter;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

pub struct IsoWriter {
    out: BufWriter<File>,
    user_offset: usize,
}

impl IsoWriter {
    pub fn new(dst: &Path, meta: &ImageMetadata) -> Result<Self> {
        if !meta.is_single_track() {
            return Err(Error::Unsupported(
                "ISO target requires a single-track source".into(),
            ));
        }
        let t = &meta.sessions[0].tracks[0];
        let user_offset = t.mode.user_offset().ok_or_else(|| {
            Error::Unsupported(format!(
                "ISO target needs a data track with a 2048-byte user area; source is {:?}",
                t.mode
            ))
        })?;
        let out = BufWriter::new(File::create(dst)?);
        Ok(Self { out, user_offset })
    }
}

impl ImageWriter for IsoWriter {
    fn write_sectors(&mut self, _lba: u32, sectors: &[Sector]) -> Result<()> {
        let end = self.user_offset + SECTOR_USER_SIZE;
        for s in sectors {
            self.out.write_all(&s.bytes[self.user_offset..end])?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.out.flush()?;
        Ok(())
    }
}
