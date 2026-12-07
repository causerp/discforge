pub mod bin_cue;
pub mod ccd;
pub mod chd;
pub mod iso;
pub mod mds;
pub mod nrg;

use crate::error::Result;
use crate::image::{ImageMetadata, Sector, SubchannelSector};
use std::path::Path;

pub trait ImageWriter {
    fn write_sectors(&mut self, lba: u32, sectors: &[Sector]) -> Result<()>;
    fn finish(&mut self) -> Result<()>;
    fn write_subchannel(&mut self, _lba: u32, _buf: &[SubchannelSector]) -> Result<()> {
        Err(crate::error::Error::Unsupported(
            "subchannel not supported by this writer".into(),
        ))
    }
}

pub fn create(
    dst: &Path,
    format: crate::detect::Format,
    meta: &ImageMetadata,
    split_bin: bool,
    write_subchannel: bool,
    generate_subchannel: bool,
    progress: crate::progress::ProgressHandle,
) -> Result<Box<dyn ImageWriter>> {
    match format {
        crate::detect::Format::Iso => Ok(Box::new(iso::IsoWriter::new(dst, meta)?)),
        crate::detect::Format::BinCue => Ok(Box::new(bin_cue::BinCueWriter::new(
            dst,
            meta,
            split_bin,
            write_subchannel,
        )?)),
        crate::detect::Format::Ccd => Ok(Box::new(ccd::CcdWriter::new(
            dst,
            meta,
            write_subchannel,
            generate_subchannel,
        )?)),
        crate::detect::Format::Mds => {
            Ok(Box::new(mds::MdsWriter::new(dst, meta, write_subchannel)?))
        }
        crate::detect::Format::Nrg => {
            Ok(Box::new(nrg::NrgWriter::new(dst, meta, write_subchannel)?))
        }
        crate::detect::Format::Chd => Ok(Box::new(chd::ChdWriter::new(
            dst,
            meta,
            write_subchannel,
            progress,
        )?)),
        crate::detect::Format::Zip => Err(crate::error::Error::Unsupported(
            "ZIP uses the filesystem exporter, not the sector writer".into(),
        )),
    }
}
