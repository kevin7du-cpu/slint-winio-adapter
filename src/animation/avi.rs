use crate::Result;
use image::RgbaImage;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) struct ClipFile(PathBuf);

impl ClipFile {
    pub(super) fn new(frames: &[RgbaImage], delay_ms: u32) -> Result<Self> {
        let data = encode(frames, delay_ms)?;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir();
        loop {
            let ordinal = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(
                "paperdesk-clip-{}-{ordinal}.avi",
                std::process::id()
            ));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let clip = Self(path);
                    let result = file.write_all(&data);
                    drop(file);
                    result?;
                    return Ok(clip);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ClipFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn encode(frames: &[RgbaImage], delay_ms: u32) -> Result<Vec<u8>> {
    let (width, height) = frames[0].dimensions();
    let stride = (width * 3 + 3) & !3;
    let frame_bytes = stride.checked_mul(height).ok_or("AVI frame is too large")?;
    let count = frames.len() as u32;
    let capacity = (frame_bytes + 24)
        .checked_mul(count)
        .and_then(|size| size.checked_add(256))
        .ok_or("Animation exceeds the AVI size limit")?;
    let mut avi = Vec::new();
    avi.try_reserve_exact(capacity as usize)?;
    let riff = chunk(&mut avi, b"RIFF");
    avi.extend_from_slice(b"AVI ");
    let headers = list(&mut avi, b"hdrl");
    let main = chunk(&mut avi, b"avih");
    fields(
        &mut avi,
        &[
            delay_ms * 1000,
            (u64::from(frame_bytes) * 1000 / u64::from(delay_ms)).min(u64::from(u32::MAX)) as u32,
            0,
            0x10,
            count,
            0,
            1,
            frame_bytes,
            width,
            height,
            0,
            0,
            0,
            0,
        ],
    );
    finish(&mut avi, main);

    let stream = list(&mut avi, b"strl");
    let header = chunk(&mut avi, b"strh");
    avi.extend_from_slice(b"vidsDIB ");
    // The second field includes the zero priority and language words.
    fields(
        &mut avi,
        &[0, 0, 0, delay_ms, 1000, 0, count, frame_bytes, u32::MAX, 0],
    );
    for value in [0, 0, width as i16, height as i16] {
        avi.extend_from_slice(&value.to_le_bytes());
    }
    finish(&mut avi, header);
    let format = chunk(&mut avi, b"strf");
    fields(&mut avi, &[40, width, height]);
    avi.extend_from_slice(&1_u16.to_le_bytes());
    avi.extend_from_slice(&24_u16.to_le_bytes());
    fields(&mut avi, &[0, frame_bytes, 0, 0, 0, 0]);
    finish(&mut avi, format);
    finish(&mut avi, stream);
    finish(&mut avi, headers);

    let frames_list = list(&mut avi, b"movi");
    let row_length = (width * 4) as usize;
    let padding = (stride - width * 3) as usize;
    for frame in frames {
        let bitmap = chunk(&mut avi, b"00db");
        for row in frame.as_raw().chunks_exact(row_length).rev() {
            for pixel in row.as_chunks::<4>().0 {
                avi.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
            avi.extend_from_slice(&[0; 3][..padding]);
        }
        finish(&mut avi, bitmap);
    }
    finish(&mut avi, frames_list);

    let index = chunk(&mut avi, b"idx1");
    for index in 0..count {
        avi.extend_from_slice(b"00db");
        fields(
            &mut avi,
            &[0x10, 4 + index * (frame_bytes + 8), frame_bytes],
        );
    }
    finish(&mut avi, index);
    finish(&mut avi, riff);
    Ok(avi)
}

fn fields(bytes: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
}

fn chunk(bytes: &mut Vec<u8>, kind: &[u8; 4]) -> usize {
    bytes.extend_from_slice(kind);
    let offset = bytes.len();
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    offset
}

fn list(bytes: &mut Vec<u8>, kind: &[u8; 4]) -> usize {
    let offset = chunk(bytes, b"LIST");
    bytes.extend_from_slice(kind);
    offset
}

fn finish(bytes: &mut Vec<u8>, offset: usize) {
    let size = bytes.len() - offset - 4;
    bytes[offset..offset + 4].copy_from_slice(&(size as u32).to_le_bytes());
    if !size.is_multiple_of(2) {
        bytes.push(0);
    }
}
