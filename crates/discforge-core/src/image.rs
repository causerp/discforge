pub const SECTOR_RAW_SIZE: usize = 2352;
pub const SECTOR_USER_SIZE: usize = 2048;
/// User-data payload of a Mode 2 Form 2 sector (without the 8-byte subheader
/// and 4-byte EDC that a raw 2352-byte sector also carries).
pub const SECTOR_MODE2_FORM2_SIZE: usize = 2324;
/// "Formless" Mode 2 payload: 8-byte subheader + 2324 bytes of data + 4-byte
/// EDC. Stored as-is in `.bin`/`.mdf` files that use 2336-byte sectors.
pub const SECTOR_MODE2_2336_SIZE: usize = 2336;
pub const SECTOR_RAW_SIZE_U32: u32 = SECTOR_RAW_SIZE as u32;
pub const SECTOR_USER_SIZE_U32: u32 = SECTOR_USER_SIZE as u32;
pub const SECTOR_MODE2_FORM2_SIZE_U32: u32 = SECTOR_MODE2_FORM2_SIZE as u32;
pub const SECTOR_MODE2_2336_SIZE_U32: u32 = SECTOR_MODE2_2336_SIZE as u32;
pub const SUBCHANNEL_SECTOR_SIZE: usize = 96;
pub const SUBCHANNEL_SECTOR_SIZE_U32: u32 = SUBCHANNEL_SECTOR_SIZE as u32;
/// The two-second lead-in represented by many disc image formats.
pub const LEAD_IN_SECTORS: u32 = 150;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackMode {
    Audio,
    #[default]
    Mode1,
    /// Mode 2 formless (2336-byte payload) or a mixed Form 1/Form 2 raw track.
    Mode2,
    Mode2Form1,
    Mode2Form2,
}

impl TrackMode {
    pub fn is_data(self) -> bool {
        !matches!(self, TrackMode::Audio)
    }

    pub fn is_audio(self) -> bool {
        matches!(self, TrackMode::Audio)
    }

    /// Offset of the 2048-byte cooked user data inside a raw 2352-byte sector.
    pub fn user_offset(self) -> Option<usize> {
        match self {
            TrackMode::Mode1 => Some(16),
            TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2 => Some(24),
            _ => None,
        }
    }

    /// Size of the cooked user-data payload, where one exists.
    pub fn user_size(self) -> Option<usize> {
        match self {
            TrackMode::Mode1 | TrackMode::Mode2Form1 => Some(SECTOR_USER_SIZE),
            TrackMode::Mode2Form2 => Some(SECTOR_MODE2_FORM2_SIZE),
            _ => None,
        }
    }

    /// Default Q-channel control nibble for this track mode.
    pub fn default_control(self) -> u8 {
        if self.is_data() { 0x04 } else { 0x00 }
    }

    pub fn as_cue_str(self) -> &'static str {
        match self {
            TrackMode::Audio => "AUDIO",
            TrackMode::Mode1 => "MODE1/2352",
            TrackMode::Mode2 | TrackMode::Mode2Form1 => "MODE2/2352",
            TrackMode::Mode2Form2 => "MODE2/2352",
        }
    }

    pub fn as_json_str(self) -> &'static str {
        match self {
            TrackMode::Audio => "audio",
            TrackMode::Mode1 => "mode1",
            TrackMode::Mode2 => "mode2",
            TrackMode::Mode2Form1 => "mode2-form1",
            TrackMode::Mode2Form2 => "mode2-form2",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub number: u8,
    pub mode: TrackMode,
    /// LBA of the first pregap sector of this track (0-based, program area).
    pub start_lba: u32,
    pub pregap: u32,
    /// Number of sectors of track data (INDEX 01 through the end of the track).
    pub length: u32,
    pub postgap: u32,
    /// Bytes per sector in the source file for this track.
    pub file_sector_size: u32,
    /// True when the pregap sectors are present in the source sector stream
    /// (e.g. BIN/CUE INDEX 00); false when they are synthesized silence
    /// (e.g. a standalone `PREGAP` directive or an MDS extra block).
    pub pregap_is_data: bool,
    pub isrc: Option<String>,
    /// Q-channel control nibble (0x04 = data, 0x01 = pre-emphasis,
    /// 0x02 = copy permitted, 0x08 = four-channel).
    pub control: u8,
}

impl Track {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        number: u8,
        mode: TrackMode,
        start_lba: u32,
        pregap: u32,
        length: u32,
        file_sector_size: u32,
    ) -> Self {
        Self {
            number,
            mode,
            start_lba,
            pregap,
            length,
            postgap: 0,
            file_sector_size,
            pregap_is_data: false,
            isrc: None,
            control: mode.default_control(),
        }
    }

    pub fn index01_lba(&self) -> u32 {
        self.start_lba + self.pregap
    }

    pub fn data_end_lba(&self) -> u32 {
        self.index01_lba() + self.length
    }

    /// Pregap + data + postgap.
    pub fn total_sectors(&self) -> u32 {
        self.pregap + self.length + self.postgap
    }

    pub fn end_lba(&self) -> u32 {
        self.start_lba + self.total_sectors()
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub number: u8,
    pub tracks: Vec<Track>,
    /// Media catalog number (MCN), 13 decimal digits when present.
    pub catalog: Option<String>,
}

impl Session {
    pub fn new(tracks: Vec<Track>) -> Self {
        Self {
            number: 1,
            tracks,
            catalog: None,
        }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            number: 1,
            tracks: Vec::new(),
            catalog: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImageMetadata {
    pub source_format: String,
    pub sessions: Vec<Session>,
    pub total_sectors: u32,
    pub files: Vec<std::path::PathBuf>,
    pub subchannel_present: bool,
    /// True for DVD/Blu-ray-style 2048-byte flat images (CHD DVD, Wii,
    /// Xbox, PS2 DVD). Used to choose CHD DVD instead of CHD CD.
    pub media_dvd: bool,
    /// Non-fatal parser notes (unknown directives, guessed encoding, ...).
    pub warnings: Vec<String>,
}

impl ImageMetadata {
    pub fn tracks(&self) -> impl Iterator<Item = &Track> {
        self.sessions.iter().flat_map(|s| s.tracks.iter())
    }

    pub fn is_single_track(&self) -> bool {
        self.sessions.len() == 1 && self.sessions[0].tracks.len() == 1
    }

    pub fn first_track(&self) -> Option<&Track> {
        self.sessions.first().and_then(|s| s.tracks.first())
    }

    pub fn add_warning(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg);
        }
    }
}

#[derive(Clone)]
pub struct Sector {
    pub bytes: [u8; SECTOR_RAW_SIZE],
}

impl Default for Sector {
    fn default() -> Self {
        Self {
            bytes: [0u8; SECTOR_RAW_SIZE],
        }
    }
}

#[derive(Clone)]
pub struct SubchannelSector {
    pub bytes: [u8; SUBCHANNEL_SECTOR_SIZE],
}

impl Default for SubchannelSector {
    fn default() -> Self {
        Self {
            bytes: [0u8; SUBCHANNEL_SECTOR_SIZE],
        }
    }
}
