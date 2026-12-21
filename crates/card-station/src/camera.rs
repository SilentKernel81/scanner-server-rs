use card_cv::img::ImgRgb;
use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, ImageEncoder};
use std::io::Cursor;
use std::path::Path;
use v4l::buffer::Type as BufType;
use v4l::control::{Control, Value as CtrlValue};
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;
use v4l::{Device, FourCC};

// Standard Linux V4L2 camera class control IDs (linux/v4l2-controls.h)
const V4L2_CID_FOCUS_ABSOLUTE: u32 = 0x009a090a;
const V4L2_CID_FOCUS_AUTO: u32 = 0x009a090c;
const V4L2_CID_ZOOM_ABSOLUTE: u32 = 0x009a090d;
const V4L2_CID_SHARPNESS: u32 = 0x0098091b;

pub struct UsbCamera {
    dev: Device,
    stream: Stream<'static>,
    pub width: u32,
    pub height: u32,
    pub is_mjpg: bool,
    pub focus_range: Option<(i64, i64)>,
}

impl UsbCamera {
    pub fn open(index: u32, req_w: u32, req_h: u32, req_fps: u32) -> Result<Self, String> {
        let path = format!("/dev/video{index}");
        if !Path::new(&path).exists() {
            return Err(format!("{path} does not exist"));
        }
        let dev = Device::with_path(&path).map_err(|e| format!("cannot open {path}: {e}"))?;

        let mut fmt = dev
            .format()
            .map_err(|e| format!("cannot query format on {path}: {e}"))?;
        fmt.fourcc = FourCC::new(b"MJPG");
        fmt.width = req_w;
        fmt.height = req_h;
        let actual = dev.set_format(&fmt).unwrap_or(fmt);
        let is_mjpg = actual.fourcc == FourCC::new(b"MJPG");

        if let Ok(mut params) = dev.params() {
            params.interval = v4l::Fraction::new(1, req_fps.max(1));
            let _ = dev.set_params(&params);
        }

        let focus_range = query_focus_range(&dev);
        let stream = Stream::with_buffers(&dev, BufType::VideoCapture, 4)
            .map_err(|e| format!("cannot start V4L2 stream on {path}: {e}"))?;

        Ok(Self {
            dev,
            stream,
            width: actual.width,
            height: actual.height,
            is_mjpg,
            focus_range,
        })
    }

    pub fn next_raw(&mut self) -> Result<Vec<u8>, String> {
        let (buf, _meta) = self.stream.next().map_err(|e| e.to_string())?;
        Ok(buf.to_vec())
    }

    /// The next frame, copied out only if `want` (asked once it arrived) says so: most frames are
    /// skipped by the pacing, about a megabyte each
    pub fn next_raw_if(&mut self, want: impl FnOnce() -> bool) -> Result<Option<Vec<u8>>, String> {
        let (buf, _meta) = self.stream.next().map_err(|e| e.to_string())?;
        Ok(want().then(|| buf.to_vec()))
    }

    pub fn drain_one(&mut self) -> Result<(), String> {
        let _ = self.stream.next().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_autofocus(&self, on: bool) -> bool {
        self.dev
            .set_control(Control {
                id: V4L2_CID_FOCUS_AUTO,
                value: CtrlValue::Boolean(on),
            })
            .is_ok()
    }

    pub fn set_focus_absolute(&self, pos: i64) -> bool {
        self.dev
            .set_control(Control {
                id: V4L2_CID_FOCUS_ABSOLUTE,
                value: CtrlValue::Integer(pos),
            })
            .is_ok()
    }

    #[allow(dead_code)]
    pub fn set_sharpness(&self, val: i64) -> bool {
        self.dev
            .set_control(Control {
                id: V4L2_CID_SHARPNESS,
                value: CtrlValue::Integer(val),
            })
            .is_ok()
    }

    #[allow(dead_code)]
    pub fn set_zoom(&self, val: i64) -> bool {
        self.dev
            .set_control(Control {
                id: V4L2_CID_ZOOM_ABSOLUTE,
                value: CtrlValue::Integer(val),
            })
            .is_ok()
    }
}

fn query_focus_range(dev: &Device) -> Option<(i64, i64)> {
    // The v4l crate panics on a control of a type it does not know (a laptop's built-in camera
    // has one): that is no focus range, never a dead camera thread
    let ctrls = card_log::catch_expected_panic(|| dev.query_controls())
        .map_err(|_| tracing::warn!("The camera lists a control this program cannot read: no focus control"))
        .ok()?
        .ok()?;
    for c in ctrls {
        if c.id == V4L2_CID_FOCUS_ABSOLUTE && c.maximum > c.minimum {
            return Some((c.minimum, c.maximum));
        }
    }
    None
}

pub fn decode_frame(raw: &[u8], w: u32, h: u32, is_mjpg: bool) -> Option<ImgRgb> {
    if is_mjpg {
        let img = image::load_from_memory_with_format(raw, image::ImageFormat::Jpeg).ok()?;
        // Taken, not copied: an 11 MB second buffer a frame (to_rgb8 converted it pixel by pixel)
        let rgb = img.into_rgb8();
        Some(ImgRgb::from_raw(
            rgb.width() as usize,
            rgb.height() as usize,
            rgb.into_raw(),
        ))
    } else {
        // YUYV 4:2:2 fallback
        let expected = (w * h * 2) as usize;
        if raw.len() < expected {
            return None;
        }
        let mut out = vec![0u8; (w * h * 3) as usize];
        let clamp = |v: f32| v.clamp(0.0, 255.0) as u8;
        for (i, chunk) in raw[..expected].chunks_exact(4).enumerate() {
            let y0 = chunk[0] as f32;
            let u = chunk[1] as f32 - 128.0;
            let y1 = chunk[2] as f32;
            let v = chunk[3] as f32 - 128.0;
            let p0 = i * 6;
            out[p0] = clamp(y0 + 1.402 * v);
            out[p0 + 1] = clamp(y0 - 0.344136 * u - 0.714136 * v);
            out[p0 + 2] = clamp(y0 + 1.772 * u);
            out[p0 + 3] = clamp(y1 + 1.402 * v);
            out[p0 + 4] = clamp(y1 - 0.344136 * u - 0.714136 * v);
            out[p0 + 5] = clamp(y1 + 1.772 * u);
        }
        Some(ImgRgb::from_raw(w as usize, h as usize, out))
    }
}

pub fn encode_jpeg(rgb: &ImgRgb, quality: u8) -> Option<Vec<u8>> {
    let mut buf = Cursor::new(Vec::with_capacity(rgb.w * rgb.h / 4));
    let enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.write_image(&rgb.data, rgb.w as u32, rgb.h as u32, ColorType::Rgb8.into())
        .ok()?;
    Some(buf.into_inner())
}

/// Open a USB camera briefly, grab a few warmup frames, and return one JPEG for the setup page.
pub fn take_usb_picture(index: u32) -> Result<Vec<u8>, String> {
    let mut cam = UsbCamera::open(index, 1280, 720, 20)?;
    let mut last: Option<Vec<u8>> = None;
    for _ in 0..8 {
        if let Ok(raw) = cam.next_raw() {
            last = Some(raw);
        }
    }
    let raw = last.ok_or_else(|| format!("/dev/video{index} opened but sends no pictures"))?;
    if cam.is_mjpg {
        Ok(raw)
    } else {
        let rgb = decode_frame(&raw, cam.width, cam.height, false)
            .ok_or_else(|| "could not decode camera frame".to_string())?;
        encode_jpeg(&rgb, 80).ok_or_else(|| "could not encode JPEG".to_string())
    }
}
