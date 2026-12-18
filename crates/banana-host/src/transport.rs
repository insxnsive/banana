use banana_ipc::{MAX_FRAME_BYTES, Outbound, Sender};
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

const UI: u8 = 0x01;
const PLAYER: u8 = 0x02;
const SHELL: u8 = 0x03;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TransportError {
    Protocol,
    Io,
}

pub(super) struct Frame {
    pub sender: Sender,
    pub bytes: Zeroizing<Vec<u8>>,
}

pub(super) fn read_frame(input: &mut impl Read) -> Result<Option<Frame>, TransportError> {
    let mut tag = [0];
    loop {
        match input.read(&mut tag) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(TransportError::Io),
        }
    }
    let sender = match tag[0] {
        UI => Sender::Ui,
        PLAYER => Sender::Player,
        SHELL => Sender::Shell,
        _ => return Err(TransportError::Protocol),
    };
    let mut length = [0; 4];
    read_exact(input, &mut length)?;
    let body_len = u32::from_le_bytes(length) as usize;
    if body_len > MAX_FRAME_BYTES {
        return Err(TransportError::Protocol);
    }
    let mut bytes = Zeroizing::new(vec![0; length.len() + body_len]);
    bytes[..4].copy_from_slice(&length);
    read_exact(input, &mut bytes[4..])?;
    Ok(Some(Frame { sender, bytes }))
}

fn read_exact(input: &mut impl Read, bytes: &mut [u8]) -> Result<(), TransportError> {
    input.read_exact(bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            TransportError::Protocol
        } else {
            TransportError::Io
        }
    })
}

pub(super) fn write_message(
    output: &mut impl Write,
    message: &Outbound,
) -> Result<(), TransportError> {
    let tag = match message {
        Outbound::Player(_) => PLAYER,
        Outbound::Snapshot(_)
        | Outbound::Notice(_)
        | Outbound::Prompt(_)
        | Outbound::SearchResults { .. }
        | Outbound::Library(_)
        | Outbound::LibraryBegin { .. }
        | Outbound::LibraryPage { .. }
        | Outbound::Settings(_)
        | Outbound::SettingsSaveFailed
        | Outbound::AppleStatus { .. }
        | Outbound::AppleSearchResults { .. }
        | Outbound::AppleSearchArt { .. }
        | Outbound::AppleSearchFailed { .. }
        | Outbound::AppleArtistPage { .. }
        | Outbound::AppleArtistArt { .. }
        | Outbound::AppleArtistFailed { .. }
        | Outbound::AppleMix { .. }
        | Outbound::AppleMixFailed { .. }
        | Outbound::AppleTrackArtists { .. }
        | Outbound::AppleBrowseState { .. }
        | Outbound::AppleBrowsePage { .. }
        | Outbound::AppleBrowseFailed { .. }
        | Outbound::AppleBrowseArt { .. }
        | Outbound::AppleBrowseMeta { .. }
        | Outbound::AppleHiResArt { .. }
        | Outbound::Error { .. } => UI,
    };
    let frame = banana_ipc::encode(message).map_err(|_| TransportError::Protocol)?;
    output
        .write_all(&[tag])
        .and_then(|()| output.write_all(&frame))
        .and_then(|()| output.flush())
        .map_err(|_| TransportError::Io)
}
