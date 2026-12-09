#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

use super::{Latest, Source, Spectrum};
use crate::macos::{
    cls, id, msg_0, msg_1, msg_2, ns_string, ns_string_to_rust, pids_by_name, sel, AutoreleasePool,
    CFRelease, YES,
};
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

type AudioObjectID = u32;
type AudioDeviceIOProcID = *mut c_void;
type OSStatus = i32;

const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT: u32 = u32::from_be_bytes(*b"inpt");
const K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_PID: u32 = u32::from_be_bytes(*b"id2p");
const K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT: u32 = u32::from_be_bytes(*b"sfmt");
const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
const K_AUDIO_FORMAT_FLAG_IS_FLOAT: u32 = 1;
const MAX_RING_SAMPLES: usize = 48_000 * 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct AudioObjectPropertyAddress {
    mSelector: u32,
    mScope: u32,
    mElement: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AudioStreamBasicDescription {
    mSampleRate: f64,
    mFormatID: u32,
    mFormatFlags: u32,
    mBytesPerPacket: u32,
    mFramesPerPacket: u32,
    mBytesPerFrame: u32,
    mChannelsPerFrame: u32,
    mBitsPerChannel: u32,
    mReserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    mNumberChannels: u32,
    mDataByteSize: u32,
    mData: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    mNumberBuffers: u32,
    mBuffers: [AudioBuffer; 1],
}

extern "C" {
    fn AudioHardwareCreateAggregateDevice(
        inDescription: id,
        outDeviceID: *mut AudioObjectID,
    ) -> OSStatus;
    fn AudioHardwareDestroyAggregateDevice(inDeviceID: AudioObjectID) -> OSStatus;
    fn AudioObjectGetPropertyData(
        inObjectID: AudioObjectID,
        inAddress: *const AudioObjectPropertyAddress,
        inQualifierDataSize: u32,
        inQualifierData: *const c_void,
        ioDataSize: *mut u32,
        outData: *mut c_void,
    ) -> OSStatus;
    fn AudioDeviceCreateIOProcID(
        inDevice: AudioObjectID,
        inProc: extern "C" fn(
            AudioObjectID,
            *const c_void,
            *const AudioBufferList,
            *const c_void,
            *mut AudioBufferList,
            *const c_void,
            *mut c_void,
        ) -> OSStatus,
        inClientData: *mut c_void,
        outIOProcID: *mut AudioDeviceIOProcID,
    ) -> OSStatus;
    fn AudioDeviceDestroyIOProcID(
        inDevice: AudioObjectID,
        inIOProcID: AudioDeviceIOProcID,
    ) -> OSStatus;
    fn AudioDeviceStart(inDevice: AudioObjectID, inProcID: AudioDeviceIOProcID) -> OSStatus;
    fn AudioDeviceStop(inDevice: AudioObjectID, inProcID: AudioDeviceIOProcID) -> OSStatus;
}

type CreateProcessTapFn = unsafe extern "C" fn(id, *mut AudioObjectID) -> OSStatus;
type DestroyProcessTapFn = unsafe extern "C" fn(AudioObjectID) -> OSStatus;

unsafe fn resolve_process_tap_api() -> Option<(CreateProcessTapFn, DestroyProcessTapFn)> {
    let create_ptr = libc::dlsym(libc::RTLD_DEFAULT, c"AudioHardwareCreateProcessTap".as_ptr());
    let destroy_ptr = libc::dlsym(libc::RTLD_DEFAULT, c"AudioHardwareDestroyProcessTap".as_ptr());
    if create_ptr.is_null() || destroy_ptr.is_null() {
        return None;
    }
    Some((
        std::mem::transmute::<*mut c_void, CreateProcessTapFn>(create_ptr),
        std::mem::transmute::<*mut c_void, DestroyProcessTapFn>(destroy_ptr),
    ))
}

unsafe fn destroy_process_tap(tap_id: AudioObjectID) {
    if tap_id == 0 {
        return;
    }
    if let Some((_, destroy)) = resolve_process_tap_api() {
        let _ = destroy(tap_id);
    }
}

struct Ring {
    samples: Mutex<Vec<f32>>,
    channels: usize,
    sample_rate: f64,
}

extern "C" fn tap_io_proc(
    _device: AudioObjectID,
    _now: *const c_void,
    in_data: *const AudioBufferList,
    _in_time: *const c_void,
    _out_data: *mut AudioBufferList,
    _out_time: *const c_void,
    client_data: *mut c_void,
) -> OSStatus {
    if in_data.is_null() || client_data.is_null() {
        return 0;
    }
    let ring = unsafe { &*(client_data as *const Ring) };
    let buf_list = unsafe { &*in_data };
    if buf_list.mNumberBuffers == 0 {
        return 0;
    }
    let buf = &buf_list.mBuffers[0];
    if buf.mData.is_null() || buf.mDataByteSize == 0 {
        return 0;
    }
    let count = (buf.mDataByteSize as usize) / std::mem::size_of::<f32>();
    if count == 0 {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts(buf.mData as *const f32, count) };
    if let Ok(mut guard) = ring.samples.try_lock() {
        let room = MAX_RING_SAMPLES.saturating_sub(guard.len());
        if room > 0 {
            let take = slice.len().min(room);
            guard.extend_from_slice(&slice[..take]);
        }
    }
    0
}

fn process_objects(source: Source) -> Vec<AudioObjectID> {
    let name = match source {
        Source::Spotify => "Spotify",
        Source::Music => "Music",
        Source::Chrome => "Google Chrome",
        Source::Edge => "Microsoft Edge",
        Source::Firefox => "firefox",
        _ => return Vec::new(),
    };
    let pids = pids_by_name(name);
    let mut out = Vec::with_capacity(pids.len());
    let addr = AudioObjectPropertyAddress {
        mSelector: K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_PID,
        mScope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        mElement: 0,
    };
    for pid in pids {
        let pid_i32 = pid as libc::pid_t;
        let mut obj: AudioObjectID = 0;
        let mut size = std::mem::size_of::<AudioObjectID>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                std::mem::size_of::<libc::pid_t>() as u32,
                (&pid_i32 as *const libc::pid_t).cast(),
                &mut size,
                (&mut obj as *mut AudioObjectID).cast(),
            )
        };
        if status == 0 && obj != 0 {
            out.push(obj);
        }
    }
    out
}

struct TapSession {
    tap_id: AudioObjectID,
    agg_id: AudioObjectID,
    io_proc_id: AudioDeviceIOProcID,
    ring_raw: *mut Ring,
}

impl Drop for TapSession {
    fn drop(&mut self) {
        unsafe {
            if self.agg_id != 0 && !self.io_proc_id.is_null() {
                let _ = AudioDeviceStop(self.agg_id, self.io_proc_id);
                let _ = AudioDeviceDestroyIOProcID(self.agg_id, self.io_proc_id);
            }
            if self.agg_id != 0 {
                let _ = AudioHardwareDestroyAggregateDevice(self.agg_id);
            }
            if self.tap_id != 0 {
                destroy_process_tap(self.tap_id);
            }
            if !self.ring_raw.is_null() {
                drop(Box::from_raw(self.ring_raw));
            }
        }
    }
}

fn open_tap(source: Source) -> Result<TapSession, String> {
    let _pool = AutoreleasePool::new();
    unsafe {
        let Some((create_tap, _)) = resolve_process_tap_api() else {
            return Err("CoreAudio Process Tap requires macOS 14.2 or later.".into());
        };
        let tap_cls = cls("CATapDescription");
        if tap_cls.is_null() {
            return Err("CoreAudio Process Tap requires macOS 14.2 or later.".into());
        }
        let desc: id = if source == Source::System {
            let empty_arr: id = msg_0(cls("NSArray"), sel("array"));
            msg_1(
                msg_0(tap_cls, sel("alloc")),
                sel("initStereoGlobalTapButExcludeProcesses:"),
                empty_arr,
            )
        } else {
            let objs = process_objects(source);
            if objs.is_empty() {
                return Err(format!("Open {} and start playback.", source.label()));
            }
            let arr: id = msg_0(cls("NSMutableArray"), sel("array"));
            for obj_id in objs {
                let num: id = msg_1(cls("NSNumber"), sel("numberWithUnsignedInt:"), obj_id);
                let _: () = msg_1(arr, sel("addObject:"), num);
            }
            msg_1(
                msg_0(tap_cls, sel("alloc")),
                sel("initStereoMixdownOfProcesses:"),
                arr,
            )
        };
        if desc.is_null() {
            return Err(format!("Open {} and start playback.", source.label()));
        }
        let _: () = msg_1(desc, sel("setMuteBehavior:"), 0_usize);
        let _: () = msg_1(desc, sel("setPrivate:"), YES);
        let _: () = msg_1(desc, sel("setName:"), ns_string("Ultratone Audio Tap"));

        let mut tap_id: AudioObjectID = 0;
        let status = create_tap(desc, &mut tap_id);
        let _: () = msg_0(desc, sel("release"));
        if status != 0 || tap_id == 0 {
            if status == 0x7768_6f3f {
                return Err(
                    "Grant System Audio Recording permission to Ultratone in System Settings -> Privacy & Security."
                        .into(),
                );
            }
            return Err(format!(
                "Could not capture audio (CoreAudio status {status}). Check Privacy & Security -> System Audio Recording."
            ));
        }

        // Query tap UUID from the aggregate/subtap properties cleanly via NSUUID / AudioObject.
        let uuid_obj: id = msg_0(cls("NSUUID"), sel("UUID"));
        let agg_uid: id = msg_0(uuid_obj, sel("UUIDString"));
        let tap_uid_addr = AudioObjectPropertyAddress {
            mSelector: u32::from_be_bytes(*b"tuid"),
            mScope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            mElement: 0,
        };
        let mut tap_uid_ref: id = std::ptr::null_mut();
        let mut sz = std::mem::size_of::<id>() as u32;
        let uid_status = AudioObjectGetPropertyData(
            tap_id,
            &tap_uid_addr,
            0,
            std::ptr::null(),
            &mut sz,
            (&mut tap_uid_ref as *mut id).cast(),
        );
        let tap_uid_ns = if uid_status == 0 && !tap_uid_ref.is_null() {
            let s = ns_string_to_rust(tap_uid_ref);
            CFRelease(tap_uid_ref.cast());
            ns_string(&s)
        } else {
            destroy_process_tap(tap_id);
            return Err("Could not read CoreAudio tap identifier.".into());
        };

        let dict: id = msg_0(cls("NSMutableDictionary"), sel("dictionary"));
        let yes_num: id = msg_1(cls("NSNumber"), sel("numberWithBool:"), YES);
        let _: () = msg_2(dict, sel("setObject:forKey:"), agg_uid, ns_string("uid"));
        let _: () = msg_2(
            dict,
            sel("setObject:forKey:"),
            ns_string("Ultratone Tap Aggregate"),
            ns_string("name"),
        );
        let _: () = msg_2(dict, sel("setObject:forKey:"), yes_num, ns_string("private"));
        let _: () = msg_2(
            dict,
            sel("setObject:forKey:"),
            yes_num,
            ns_string("tapautostart"),
        );

        let tap_entry: id = msg_0(cls("NSMutableDictionary"), sel("dictionary"));
        let _: () = msg_2(
            tap_entry,
            sel("setObject:forKey:"),
            tap_uid_ns,
            ns_string("uid"),
        );
        let _: () = msg_2(tap_entry, sel("setObject:forKey:"), yes_num, ns_string("drift"));
        let taps_arr: id = msg_1(cls("NSArray"), sel("arrayWithObject:"), tap_entry);
        let _: () = msg_2(dict, sel("setObject:forKey:"), taps_arr, ns_string("taps"));

        let mut agg_id: AudioObjectID = 0;
        let agg_status = AudioHardwareCreateAggregateDevice(dict, &mut agg_id);
        if agg_status != 0 || agg_id == 0 {
            destroy_process_tap(tap_id);
            return Err(format!("Could not create CoreAudio aggregate tap ({agg_status})."));
        }

        let fmt_addr = AudioObjectPropertyAddress {
            mSelector: K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT,
            mScope: K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
            mElement: 0,
        };
        let mut asbd = AudioStreamBasicDescription::default();
        let mut asbd_sz = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
        let fmt_status = AudioObjectGetPropertyData(
            agg_id,
            &fmt_addr,
            0,
            std::ptr::null(),
            &mut asbd_sz,
            (&mut asbd as *mut AudioStreamBasicDescription).cast(),
        );
        let sample_rate = if fmt_status == 0 && asbd.mSampleRate >= 8_000.0 {
            asbd.mSampleRate
        } else {
            48_000.0
        };
        let channels = if fmt_status == 0
            && asbd.mChannelsPerFrame > 0
            && asbd.mFormatID == K_AUDIO_FORMAT_LINEAR_PCM
            && (asbd.mFormatFlags & K_AUDIO_FORMAT_FLAG_IS_FLOAT) != 0
        {
            asbd.mChannelsPerFrame as usize
        } else {
            2
        };

        let ring = Box::new(Ring {
            samples: Mutex::new(Vec::with_capacity(4096 * 4)),
            channels,
            sample_rate,
        });
        let ring_raw = Box::into_raw(ring);

        let mut io_proc_id: AudioDeviceIOProcID = std::ptr::null_mut();
        let mut session = TapSession {
            tap_id,
            agg_id,
            io_proc_id: std::ptr::null_mut(),
            ring_raw,
        };
        let io_status = AudioDeviceCreateIOProcID(agg_id, tap_io_proc, ring_raw.cast(), &mut io_proc_id);
        if io_status != 0 || io_proc_id.is_null() {
            return Err(format!("Could not bind CoreAudio tap IO callback ({io_status})."));
        }
        session.io_proc_id = io_proc_id;
        let start_status = AudioDeviceStart(agg_id, io_proc_id);
        if start_status != 0 {
            return Err(format!(
                "Could not start audio capture ({start_status}). Check System Settings -> Privacy & Security."
            ));
        }
        Ok(session)
    }
}

pub fn start(selected: Arc<AtomicU8>, latest: Latest, status: Arc<Mutex<String>>) {
    thread::spawn(move || {
        let mut spectrum = Spectrum::new();
        loop {
            let index = selected.load(Ordering::Relaxed);
            let source = Source::from_u8(index);
            if source == Source::Sample {
                thread::sleep(Duration::from_millis(40));
                continue;
            }
            match open_tap(source) {
                Ok(session) => {
                    *status.lock().unwrap() = String::new();
                    let ring = unsafe { &*session.ring_raw };
                    let mut published = Instant::now();
                    let mut last_pid_check = published;
                    let mut prev_objs = if source == Source::System {
                        Vec::new()
                    } else {
                        process_objects(source)
                    };
                    loop {
                        if selected.load(Ordering::Relaxed) != index {
                            break;
                        }
                        let drained: Vec<f32> = {
                            let mut guard = ring.samples.lock().unwrap();
                            std::mem::take(&mut *guard)
                        };
                        if !drained.is_empty() {
                            spectrum.push_interleaved(&drained, ring.channels, ring.sample_rate);
                            let now = Instant::now();
                            if now.duration_since(published).as_millis() >= 15 {
                                *latest.lock().unwrap() = (spectrum.signal(), now);
                                published = now;
                            }
                        } else {
                            thread::sleep(Duration::from_millis(12));
                        }
                        if source != Source::System && last_pid_check.elapsed().as_secs() >= 2 {
                            last_pid_check = Instant::now();
                            let now_objs = process_objects(source);
                            if now_objs != prev_objs {
                                prev_objs = now_objs;
                                break;
                            }
                        }
                    }
                }
                Err(msg) => {
                    *status.lock().unwrap() = msg;
                    for _ in 0..8 {
                        if selected.load(Ordering::Relaxed) != index {
                            break;
                        }
                        thread::sleep(Duration::from_millis(120));
                    }
                }
            }
        }
    });
}
