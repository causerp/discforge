//! discforge core: disc image formats and conversion.

pub mod convert;
pub mod detect;
pub mod error;
pub mod extract;
pub mod image;
pub mod optical;
pub mod progress;
pub mod sink;
pub mod source;
pub mod tree;
pub mod util;

pub use convert::{ConversionReport, ConvertRequest, convert, inspect, inspect_with, plan_build};
pub use detect::{Format, detect};
pub use error::{Error, Result};
pub use extract::{ExtractRequest, extract};
pub use image::{
    ImageMetadata, LEAD_IN_SECTORS, SECTOR_MODE2_2336_SIZE, SECTOR_MODE2_2336_SIZE_U32,
    SECTOR_MODE2_FORM2_SIZE, SECTOR_MODE2_FORM2_SIZE_U32, SECTOR_RAW_SIZE, SECTOR_RAW_SIZE_U32,
    SECTOR_USER_SIZE, SECTOR_USER_SIZE_U32, SUBCHANNEL_SECTOR_SIZE, Sector, Session,
    SubchannelSector, Track, TrackMode,
};
pub use progress::{
    CancelToken, ProgressHandle, ProgressSink, ProgressStage, ProgressUnit, ProgressUpdate,
};
pub use sink::ImageWriter;
pub use source::{CueEncoding, ImageReader};
