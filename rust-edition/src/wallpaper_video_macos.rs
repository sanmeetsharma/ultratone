#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

use super::{target_dimensions, VideoFrame};
use crate::macos::{
    cls, id, msg_0, msg_1, msg_2, ns_string, sel, AutoreleasePool, CFRelease, CGFloat, CGSize,
};
use std::{ffi::c_void, path::Path};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

extern "C" {
    fn CMTimeGetSeconds(time: CMTime) -> f64;
    fn CMSampleBufferGetImageBuffer(sbuf: *const c_void) -> *const c_void;
    fn CMSampleBufferGetPresentationTimeStamp(sbuf: *const c_void) -> CMTime;
    fn CVPixelBufferLockBaseAddress(pixelBuffer: *const c_void, lockFlags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(pixelBuffer: *const c_void, unlockFlags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(pixelBuffer: *const c_void) -> *const u8;
    fn CVPixelBufferGetBytesPerRow(pixelBuffer: *const c_void) -> usize;
    fn CVPixelBufferGetWidth(pixelBuffer: *const c_void) -> usize;
    fn CVPixelBufferGetHeight(pixelBuffer: *const c_void) -> usize;

    static kCVPixelBufferPixelFormatTypeKey: *const c_void;
    static kCVPixelBufferWidthKey: *const c_void;
    static kCVPixelBufferHeightKey: *const c_void;
}

const K_CV_PIXEL_FORMAT_32_BGRA: u32 = 0x4247_5241; // 'BGRA'
const K_CV_PIXEL_BUFFER_LOCK_READ_ONLY: u64 = 1;

pub struct Api;

impl Api {
    pub fn init_thread() -> Result<(), String> {
        Ok(())
    }

    pub fn open() -> Result<Self, String> {
        Ok(Self)
    }
}

struct ReaderHandle(id);

impl Drop for ReaderHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _: () = msg_0(self.0, sel("cancelReading"));
                let _: () = msg_0(self.0, sel("release"));
            }
        }
    }
}

pub struct Video {
    path_str: String,
    width: u32,
    height: u32,
    pub duration: Option<f64>,
    last: f64,
    next: Option<(f64, VideoFrame)>,
    reader: ReaderHandle,
    output: id,
}

fn open_reader(path_str: &str) -> Result<(ReaderHandle, id, u32, u32, Option<f64>), String> {
    let _pool = AutoreleasePool::new();
    unsafe {
        let url: id = msg_1(cls("NSURL"), sel("fileURLWithPath:"), ns_string(path_str));
        if url.is_null() {
            return Err("Invalid video file path.".into());
        }
        let asset: id = msg_2(
            cls("AVURLAsset"),
            sel("URLAssetWithURL:options:"),
            url,
            std::ptr::null_mut::<c_void>(),
        );
        if asset.is_null() {
            return Err("Could not open video asset.".into());
        }
        let tracks: id = msg_1(asset, sel("tracksWithMediaType:"), ns_string("vide"));
        let count: usize = msg_0(tracks, sel("count"));
        if count == 0 {
            return Err("Selected file has no video track.".into());
        }
        let track: id = msg_1(tracks, sel("objectAtIndex:"), 0_usize);
        let natural: CGSize = msg_0(track, sel("naturalSize"));
        let w = natural.width.round().max(1.0) as u32;
        let h = natural.height.round().max(1.0) as u32;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err("Unsupported video resolution.".into());
        }
        let (tw, th) = target_dimensions(w, h);

        let dur_cm: CMTime = msg_0(asset, sel("duration"));
        let raw_dur = CMTimeGetSeconds(dur_cm);
        let duration = (raw_dur.is_finite() && (0.06..=86_400.0).contains(&raw_dur)).then_some(raw_dur);

        let mut err: id = std::ptr::null_mut();
        let reader: id = msg_2(
            msg_0(cls("AVAssetReader"), sel("alloc")),
            sel("initWithAsset:error:"),
            asset,
            (&mut err as *mut id).cast::<c_void>(),
        );
        if reader.is_null() {
            return Err("Could not initialize AVAssetReader.".into());
        }
        let reader_guard = ReaderHandle(reader);

        let settings: id = msg_0(cls("NSMutableDictionary"), sel("dictionary"));
        let fmt_num: id = msg_1(
            cls("NSNumber"),
            sel("numberWithUnsignedInt:"),
            K_CV_PIXEL_FORMAT_32_BGRA,
        );
        let w_num: id = msg_1(cls("NSNumber"), sel("numberWithDouble:"), f64::from(tw) as CGFloat);
        let h_num: id = msg_1(cls("NSNumber"), sel("numberWithDouble:"), f64::from(th) as CGFloat);
        let _: () = msg_2(
            settings,
            sel("setObject:forKey:"),
            fmt_num,
            kCVPixelBufferPixelFormatTypeKey as id,
        );
        let _: () = msg_2(
            settings,
            sel("setObject:forKey:"),
            w_num,
            kCVPixelBufferWidthKey as id,
        );
        let _: () = msg_2(
            settings,
            sel("setObject:forKey:"),
            h_num,
            kCVPixelBufferHeightKey as id,
        );

        let output: id = msg_2(
            cls("AVAssetReaderTrackOutput"),
            sel("assetReaderTrackOutputWithTrack:outputSettings:"),
            track,
            settings,
        );
        if output.is_null() {
            return Err("Could not configure AVAssetReaderTrackOutput.".into());
        }
        let _: () = msg_1(output, sel("setAlwaysCopiesSampleData:"), 0_i8);
        let can_add: i8 = msg_1(reader, sel("canAddOutput:"), output);
        if can_add == 0 {
            return Err("AVAssetReader rejected track output.".into());
        }
        let _: () = msg_1(reader, sel("addOutput:"), output);
        let started: i8 = msg_0(reader, sel("startReading"));
        if started == 0 {
            return Err("AVAssetReader failed to start reading.".into());
        }
        Ok((reader_guard, output, tw, th, duration))
    }
}

impl Video {
    pub fn open(_api: &Api, path: &Path) -> Result<Self, String> {
        let path_str = path
            .to_str()
            .ok_or_else(|| "Unsupported non-UTF8 path.".to_owned())?
            .to_owned();
        let (reader, output, width, height, duration) = open_reader(&path_str)?;
        Ok(Self {
            path_str,
            width,
            height,
            duration,
            last: -1.0,
            next: None,
            reader,
            output,
        })
    }

    fn restart(&mut self) -> Result<(), String> {
        self.reader = ReaderHandle(std::ptr::null_mut());
        let (reader, output, width, height, duration) = open_reader(&self.path_str)?;
        self.reader = reader;
        self.output = output;
        self.width = width;
        self.height = height;
        self.duration = duration;
        self.last = -1.0;
        self.next = None;
        Ok(())
    }

    fn read_sample(&self) -> Result<(Option<(f64, VideoFrame)>, bool), String> {
        let _pool = AutoreleasePool::new();
        unsafe {
            let sbuf: *const c_void = msg_0(self.output, sel("copyNextSampleBuffer"));
            if sbuf.is_null() {
                return Ok((None, true));
            }
            let pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sbuf));
            let pb = CMSampleBufferGetImageBuffer(sbuf);
            if pb.is_null() {
                CFRelease(sbuf);
                return Ok((None, false));
            }
            if CVPixelBufferLockBaseAddress(pb, K_CV_PIXEL_BUFFER_LOCK_READ_ONLY) != 0 {
                CFRelease(sbuf);
                return Err("Could not lock decoded video pixel buffer.".into());
            }
            let base = CVPixelBufferGetBaseAddress(pb);
            let stride = CVPixelBufferGetBytesPerRow(pb);
            let pw = CVPixelBufferGetWidth(pb) as u32;
            let ph = CVPixelBufferGetHeight(pb) as u32;
            let mut pixels = vec![0_u8; pw as usize * ph as usize * 4];
            if !base.is_null() && stride >= pw as usize * 4 {
                for (row, dst) in pixels.chunks_exact_mut(pw as usize * 4).enumerate() {
                    let src = std::slice::from_raw_parts(base.add(row * stride), dst.len());
                    dst.copy_from_slice(src);
                    for px in dst.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
            }
            let _ = CVPixelBufferUnlockBaseAddress(pb, K_CV_PIXEL_BUFFER_LOCK_READ_ONLY);
            CFRelease(sbuf);
            Ok((
                Some((
                    if pts.is_finite() && pts >= 0.0 { pts } else { 0.0 },
                    VideoFrame {
                        width: pw,
                        height: ph,
                        pixels,
                    },
                )),
                false,
            ))
        }
    }

    pub fn frame(&mut self, position: f64) -> Result<(Option<VideoFrame>, bool), String> {
        let mut target = self.duration.map_or(position, |d| position.rem_euclid(d));
        if self.duration.is_some() && self.last >= 0.0 && target + 0.06 < self.last {
            self.restart()?;
        }
        let mut draw: Option<VideoFrame> = None;
        let mut wrapped = false;
        for _ in 0..80 {
            if self.next.is_none() {
                let (sample, eos) = self.read_sample()?;
                if eos && draw.is_none() {
                    self.restart()?;
                    target = 0.0;
                    wrapped = true;
                    let (restarted, _) = self.read_sample()?;
                    self.next = restarted;
                } else {
                    self.next = sample;
                }
            }
            let Some((time, _)) = self.next.as_ref() else {
                break;
            };
            if self.duration.is_some() && *time > target + 0.015 && self.last >= 0.0 {
                break;
            }
            let (time, frame) = self.next.take().unwrap();
            self.last = time;
            draw = Some(frame);
            if self.duration.is_none() || time >= target - 0.02 {
                break;
            }
        }
        Ok((draw, wrapped))
    }
}
