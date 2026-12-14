//! Hardware video encoding through Media Foundation (NVENC, Quick Sync, AMF...).
//!
//! Hardware encoder MFTs are asynchronous: they announce `METransformNeedInput` and
//! `METransformHaveOutput` events. This wraps one in the synchronous [`VideoEncoder`] interface:
//! each `encode` call feeds one frame when the MFT asks for input and collects whatever output
//! is ready (low-latency mode gives one output per input with no reordering).
use super::yuv::{bgra_to_i420, I420};
use super::{Encoded, EncoderParams, VideoEncoder};
use crate::desktop::capture::Frame;
use crate::desktop::proto::Codec;
use anyhow::{anyhow, bail, Context, Result};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

fn startup() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    com_init();
    *OK.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok() })
}

fn com_init() {
    thread_local!(static INIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    INIT.with(|i| {
        if !i.get() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            i.set(true);
        }
    });
}

fn subtype(c: Codec) -> Option<GUID> {
    Some(match c {
        Codec::H264 => MFVideoFormat_H264,
        Codec::H265 => MFVideoFormat_HEVC,
        Codec::Av1 => MFVideoFormat_AV1,
        _ => return None,
    })
}

fn enum_hw(sub: GUID) -> Vec<IMFActivate> {
    unsafe {
        let out = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: sub };
        let mut arr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        if MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&out), &mut arr, &mut n).is_err() || arr.is_null() {
            return vec![];
        }
        let v: Vec<IMFActivate> = std::slice::from_raw_parts_mut(arr, n as usize).iter_mut().filter_map(|a| a.take()).collect();
        CoTaskMemFree(Some(arr as *const _));
        v
    }
}

/// Hardware codecs present: any of "h264", "h265", "av1".
pub fn available() -> Vec<String> {
    static V: OnceLock<Vec<String>> = OnceLock::new();
    V.get_or_init(|| {
        if !startup() {
            return vec![];
        }
        [(Codec::Av1, "av1"), (Codec::H265, "h265"), (Codec::H264, "h264")]
            .into_iter()
            .filter(|(c, _)| !enum_hw(subtype(*c).unwrap()).is_empty())
            .map(|(_, n)| n.to_string())
            .collect()
    })
    .clone()
}

pub struct MfEncoder {
    codec: Codec,
    name: String,
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    api: Option<ICodecAPI>,
    dims: (u32, u32),
    fps: u32,
    bitrate: u32,
    need_input: u32,
    pending_key: bool,
    provides_samples: bool,
    out_size: u32,
    frame_no: i64,
    i420: I420,
    nv12: Vec<u8>,
    params: (u32, u32),
}

// The MFT is only touched from the encoding thread that owns this value.
unsafe impl Send for MfEncoder {}

fn video_type(sub: GUID, w: u32, h: u32, fps: u32) -> windows::core::Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, ((fps.max(1) as u64) << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

impl MfEncoder {
    pub fn new(codec: Codec, p: &EncoderParams) -> Result<Self> {
        if !startup() {
            bail!("Media Foundation is not available");
        }
        let sub = subtype(codec).ok_or_else(|| anyhow!("{codec:?} is not a video codec MF can encode"))?;
        let w = p.width.max(16) & !1;
        let h = p.height.max(16) & !1;
        let mut last_err = anyhow!("no hardware {codec:?} encoder");
        for act in enum_hw(sub) {
            match Self::open(&act, codec, sub, w, h, p.fps, p.bitrate) {
                Ok(e) => return Ok(e),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn open(act: &IMFActivate, codec: Codec, sub: GUID, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Self> {
        unsafe {
            let name = {
                let mut p = windows::core::PWSTR::null();
                let mut len = 0u32;
                if act.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut len).is_ok() {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                } else {
                    "hardware encoder".into()
                }
            };
            let mft: IMFTransform = act.ActivateObject().context("activate MFT")?;
            let attrs = mft.GetAttributes().context("MFT attributes")?;
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).context("async unlock")?;
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let events: IMFMediaEventGenerator = mft.cast().context("MFT is not asynchronous")?;
            let api: Option<ICodecAPI> = mft.cast().ok();
            if let Some(a) = &api {
                let _ = a.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
                let _ = a.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_LowDelayVBR.0 as u32));
                let _ = a.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate));
                // Long GOP: key frames are requested explicitly (new viewer, loss, resize).
                let _ = a.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps.max(1) * 60));
                let _ = a.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
            }
            let out = video_type(sub, w, h, fps)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            if codec == Codec::H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            mft.SetOutputType(0, &out, 0).context("set output type")?;
            let inp = video_type(MFVideoFormat_NV12, w, h, fps)?;
            mft.SetInputType(0, &inp, 0).context("set NV12 input type")?;
            let info = mft.GetOutputStreamInfo(0)?;
            mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            tracing::info!("hardware {codec:?} encoder: {name} ({w}x{h})");
            Ok(MfEncoder {
                codec,
                name,
                mft,
                events,
                api,
                dims: (w, h),
                fps,
                bitrate,
                need_input: 0,
                pending_key: true,
                provides_samples: info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0,
                out_size: info.cbSize.max(1 << 20),
                frame_no: 0,
                i420: I420 { width: 0, height: 0, y: vec![], u: vec![], v: vec![] },
                nv12: vec![],
                params: (w, h),
            })
        }
    }

    /// Handle events until `want` arrives or the deadline passes. Output is appended to `out`.
    fn pump(&mut self, until_input: bool, deadline: Instant, out: &mut Vec<Encoded>) -> Result<()> {
        loop {
            if until_input && self.need_input > 0 {
                return Ok(());
            }
            let ev = unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) };
            match ev {
                Ok(ev) => {
                    let t = unsafe { ev.GetType()? };
                    if t == METransformNeedInput.0 as u32 {
                        self.need_input += 1;
                    } else if t == METransformHaveOutput.0 as u32 {
                        if let Some(e) = self.take_output()? {
                            out.push(e);
                        }
                        if !until_input {
                            return Ok(());
                        }
                    } else if t == METransformDrainComplete.0 as u32 {
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if Instant::now() >= deadline {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(anyhow!("encoder event: {e}")),
            }
        }
    }

    fn take_output(&mut self) -> Result<Option<Encoded>> {
        unsafe {
            let sample = if self.provides_samples {
                None
            } else {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(self.out_size)?)?;
                Some(s)
            };
            let mut buf = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: std::mem::ManuallyDrop::new(sample), dwStatus: 0, pEvents: std::mem::ManuallyDrop::new(None) }];
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, &mut buf, &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut buf[0].pSample);
            drop(std::mem::ManuallyDrop::take(&mut buf[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let t = self.mft.GetOutputAvailableType(0, 0)?;
                    self.mft.SetOutputType(0, &t, 0)?;
                    return Ok(None);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) => return Err(anyhow!("ProcessOutput: {e}")),
            }
            let Some(sample) = sample else { return Ok(None) };
            let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let mb = sample.ConvertToContiguousBuffer()?;
            let mut p: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            mb.Lock(&mut p, None, Some(&mut len))?;
            let data = std::slice::from_raw_parts(p, len as usize).to_vec();
            mb.Unlock()?;
            if data.is_empty() {
                return Ok(None);
            }
            Ok(Some(Encoded { data, key }))
        }
    }

    fn feed(&mut self, f: &Frame) -> Result<()> {
        let (w, h) = self.dims;
        bgra_to_i420(&f.data, f.stride, w as usize, h as usize, &mut self.i420);
        // I420 -> NV12 (interleave U and V)
        let (w, h) = (w as usize, h as usize);
        self.nv12.resize(w * h * 3 / 2, 0);
        self.nv12[..w * h].copy_from_slice(&self.i420.y);
        let uv = &mut self.nv12[w * h..];
        for (i, (u, v)) in self.i420.u.iter().zip(&self.i420.v).enumerate() {
            uv[i * 2] = *u;
            uv[i * 2 + 1] = *v;
        }
        unsafe {
            if self.pending_key {
                if let Some(a) = &self.api {
                    let _ = a.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
                }
                self.pending_key = false;
            }
            let mb = MFCreateMemoryBuffer(self.nv12.len() as u32)?;
            let mut p: *mut u8 = std::ptr::null_mut();
            mb.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(self.nv12.as_ptr(), p, self.nv12.len());
            mb.Unlock()?;
            mb.SetCurrentLength(self.nv12.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&mb)?;
            let dur = 10_000_000 / self.fps.max(1) as i64;
            s.SetSampleTime(self.frame_no * dur)?;
            s.SetSampleDuration(dur)?;
            self.frame_no += 1;
            self.mft.ProcessInput(0, &s, 0).context("ProcessInput")?;
        }
        self.need_input -= 1;
        Ok(())
    }
}

impl VideoEncoder for MfEncoder {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn encode(&mut self, f: &Frame, force_key: bool) -> Result<Option<Encoded>> {
        com_init();
        let (w, h) = (f.width & !1, f.height & !1);
        if w < 16 || h < 16 {
            return Ok(None);
        }
        if (w, h) != self.params {
            // New size: a fresh encoder is the most reliable way across vendors.
            let p = EncoderParams { width: w, height: h, fps: self.fps, bitrate: self.bitrate, jpeg_quality: 80 };
            *self = MfEncoder::new(self.codec, &p)?;
        }
        if force_key {
            self.pending_key = true;
        }
        let mut out = vec![];
        self.pump(true, Instant::now() + Duration::from_millis(200), &mut out)?;
        if self.need_input == 0 {
            bail!("hardware encoder stalled");
        }
        self.feed(f)?;
        if out.is_empty() {
            self.pump(false, Instant::now() + Duration::from_millis(100), &mut out)?;
        }
        if out.is_empty() {
            return Ok(None);
        }
        // Several pending outputs: send them as one access-unit chain (Annex B / OBUs concatenate).
        let key = out.iter().any(|e| e.key);
        let data = out.into_iter().flat_map(|e| e.data).collect();
        Ok(Some(Encoded { data, key }))
    }

    fn set_bitrate(&mut self, bps: u32) {
        if (bps as i64 - self.bitrate as i64).unsigned_abs() * 10 < self.bitrate as u64 {
            return;
        }
        self.bitrate = bps;
        if let Some(a) = &self.api {
            unsafe {
                let _ = a.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps));
            }
        }
    }

    fn name(&self) -> String {
        format!("mf:{}", self.name)
    }
}

impl Drop for MfEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }
}
