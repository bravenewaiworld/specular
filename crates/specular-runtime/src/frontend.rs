//! Specular's side of the libretro API: the callbacks a core calls. libretro passes them no
//! context, so the running game's state lives in a thread-local on the game's thread, where
//! every call into the core is made.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char, c_uint, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering::Relaxed};

use specular_core::device::{Motors, Sticks};
use specular_core::rumble::RumbleLine;

use crate::FrameSlot;
use crate::core::*;
use crate::select_start::SelectStart;
use crate::options::{self, Options};

/// What the callbacks work with.
pub struct Frontend {
    pub buttons: Arc<AtomicU16>,
    pub frames: Arc<FrameSlot>,
    pub on_frame: Box<dyn Fn() + Send>,
    pub pixel_format: c_uint,
    /// Samples made by the core during the current `retro_run`.
    pub samples: Vec<[i16; 2]>,
    pub options: Options,
    /// The folders the core is told of. For an empty one (as when a core is loaded only for its
    /// options), it is told there is none.
    pub system_dir: CString,
    pub save_dir: CString,
    /// Set when the core makes the `ENV_SAVE_RAM_WRITTEN` call; the game's thread clears it after
    /// each `retro_run`.
    pub save_ram_written: bool,
    /// Set when the core makes the `ENV_BIOS_HALTED` call; the game's thread clears it after each
    /// `retro_run`.
    pub bios_halted: bool,
    /// The environment calls refused so far, each logged once.
    pub refused: HashSet<c_uint>,
    /// Where the game's rumble goes; None offers the core none.
    pub rumble: Option<RumbleLine>,
    /// The rumble the game last asked for. While the game is paused the line is told `STILL`, and
    /// this is kept to restore on resuming.
    pub motors: Motors,
    pub paused: bool,
    /// The core's disk control interface, if it gave one. Called outside `with`, through a copy
    /// (`disks()` in lib.rs): the core may make environment calls from it.
    pub disks: Option<DiskControl>,
    /// The device's analog sticks, and their positions as read at the frame's input poll.
    pub sticks: Option<Box<dyn Sticks>>,
    pub stick_positions: [i16; 4],
    /// See `LaunchSpec::select_start`.
    pub select_start: Option<SelectStart>,
    /// With `select_start`, the buttons the game gets this frame, worked out at its input poll.
    pub polled: u16,
}

impl Frontend {
    /// Pauses or resumes the game's rumble.
    pub fn pause_rumble(&mut self, paused: bool) {
        self.paused = paused;
        if let Some(line) = &self.rumble { line.set_game(if paused { Motors::STILL } else { self.motors }); }
    }
}

impl Default for Frontend {
    fn default() -> Self {
        Self {
            buttons: Arc::default(), frames: Arc::default(), on_frame: Box::new(|| {}),
            pixel_format: PIXEL_0RGB1555, // libretro's default
            samples: Vec::new(), options: Options::default(), system_dir: CString::default(), save_dir: CString::default(),
            save_ram_written: false, bios_halted: false, refused: HashSet::new(), rumble: None, motors: Motors::STILL, paused: false, disks: None, sticks: None, stick_positions: [0; 4], select_start: None, polled: 0,
        }
    }
}

thread_local! {
    static FRONTEND: RefCell<Option<Frontend>> = const { RefCell::new(None) };
}

/// Makes `f` the state the callbacks on this thread use (None removes it). The rumble of the one
/// it replaces stops.
pub fn install(f: Option<Frontend>) {
    let old = FRONTEND.with(|s| s.replace(f));
    if let Some(line) = old.and_then(|o| o.rumble) { line.set_game(Motors::STILL); }
}

/// Runs `f` on the installed state; does nothing without one.
pub fn with<R>(f: impl FnOnce(&mut Frontend) -> R) -> Option<R> {
    FRONTEND.with(|s| s.borrow_mut().as_mut().map(f))
}

/// Gives a core all of the callbacks.
pub fn connect(core: &Core) {
    unsafe {
        (core.set_environment)(environment);
        (core.set_video_refresh)(video_refresh);
        (core.set_audio_sample)(audio_sample);
        (core.set_audio_sample_batch)(audio_batch);
        (core.set_input_poll)(input_poll);
        (core.set_input_state)(input_state);
    }
}

unsafe extern "C" fn environment(cmd: c_uint, data: *mut c_void) -> bool {
    with(|f| unsafe { f.environment(cmd, data) }).unwrap_or(false)
}

impl Frontend {
    /// Answers one environment call. Calls not listed are refused (false), which libretro cores
    /// must cope with; those accepted without doing anything only tell us things we don't use
    /// (but for input bitmasks, which `input_state` answers). That includes a change of timing or
    /// picture size while running: frames carry their own size, and the pacing and sound keep the
    /// timing the game started with.
    unsafe fn environment(&mut self, cmd: c_uint, data: *mut c_void) -> bool {
        unsafe {
            match cmd {
                ENV_SET_PIXEL_FORMAT => {
                    let format = *(data as *const c_uint);
                    let ok = matches!(format, PIXEL_0RGB1555 | PIXEL_XRGB8888 | PIXEL_RGB565);
                    if ok { self.pixel_format = format; }
                    ok
                }
                ENV_GET_SYSTEM_DIRECTORY if !self.system_dir.is_empty() => { *(data as *mut *const c_char) = self.system_dir.as_ptr(); true }
                ENV_GET_SAVE_DIRECTORY if !self.save_dir.is_empty() => { *(data as *mut *const c_char) = self.save_dir.as_ptr(); true }
                ENV_GET_CAN_DUPE => { *(data as *mut bool) = true; true }
                ENV_GET_LANGUAGE => { *(data as *mut c_uint) = 0; true } // English
                // Version 2 of the core options interface, the newest: its options have categories
                // and info text, which go into the settings' schemas (cores/<core>.schema.json). Only
                // the English options are read (GET_LANGUAGE says English).
                ENV_GET_CORE_OPTIONS_VERSION => { *(data as *mut c_uint) = 2; true }
                ENV_SET_VARIABLES => { self.options.declare(options::from_variables(data as *const Variable)); true }
                ENV_SET_CORE_OPTIONS => { self.options.declare(options::from_v1(data as *const OptionDefinition)); true }
                ENV_SET_CORE_OPTIONS_INTL => { self.options.declare(options::from_v1((*(data as *const OptionsIntl)).us)); true }
                // Returning true tells the core that categories are understood (libretro.h).
                ENV_SET_CORE_OPTIONS_V2 => { self.options.declare(options::from_v2(data as *const OptionsV2)); true }
                ENV_SET_CORE_OPTIONS_V2_INTL => { self.options.declare(options::from_v2((*(data as *const OptionsV2Intl)).us)); true }
                ENV_GET_VARIABLE => {
                    let v = data as *mut Variable;
                    let key = CStr::from_ptr((*v).key).to_string_lossy();
                    match self.options.get(key.as_ref()) {
                        Some(value) => { (*v).value = value.as_ptr(); true }
                        None => { (*v).value = std::ptr::null(); false }
                    }
                }
                ENV_GET_VARIABLE_UPDATE => { *(data as *mut bool) = std::mem::take(&mut self.options.updated); true }
                ENV_SET_MESSAGE => {
                    let m = &*(data as *const Message);
                    if !m.msg.is_null() { eprintln!("core: {}", CStr::from_ptr(m.msg).to_string_lossy()); }
                    true
                }
                ENV_GET_LOG_INTERFACE => { (*(data as *mut LogCallback)).log = crate::log::specular_log; true }
                ENV_SAVE_RAM_WRITTEN => { self.save_ram_written = true; true }
                ENV_BIOS_HALTED => { self.bios_halted = true; true }
                // Version 1: the extended interface, with disc labels and the disc to start on.
                ENV_GET_DISK_CONTROL_INTERFACE_VERSION => { *(data as *mut c_uint) = 1; true }
                ENV_SET_DISK_CONTROL_INTERFACE => {
                    let basic = (data as *const DiskControlBasic).as_ref().copied();
                    self.disks = basic.map(|basic| DiskControl { basic, ..Default::default() });
                    true
                }
                ENV_SET_DISK_CONTROL_EXT_INTERFACE => { self.disks = (data as *const DiskControl).as_ref().copied(); true }
                ENV_GET_RUMBLE_INTERFACE if self.rumble.is_some() => {
                    eprintln!("game: the core uses rumble");
                    (*(data as *mut RumbleInterface)).set_rumble_state = set_rumble_state;
                    true
                }
                ENV_GET_INPUT_BITMASKS | ENV_SET_INPUT_DESCRIPTORS | ENV_SET_CONTROLLER_INFO | ENV_SET_MEMORY_MAPS
                | ENV_SET_SUPPORT_ACHIEVEMENTS | ENV_SET_SUPPORT_NO_GAME | ENV_SET_PERFORMANCE_LEVEL
                | ENV_SET_CORE_OPTIONS_DISPLAY | ENV_SET_MINIMUM_AUDIO_LATENCY | ENV_SET_SYSTEM_AV_INFO
                | ENV_SET_GEOMETRY => true,
                _ => {
                    // Logged as its number in libretro.h (without the RETRO_ENVIRONMENT_EXPERIMENTAL
                    // bit, 0x10000) and as the core passed it.
                    if self.refused.insert(cmd) { eprintln!("game: refused the core's environment call {} ({cmd:#x})", cmd & 0xffff); }
                    false
                }
            }
        }
    }
}

/// Converts the core's frame to RGBA and hands it to the UI. A null frame repeats the last one
/// (GET_CAN_DUPE), so nothing new is shown.
unsafe extern "C" fn video_refresh(data: *const c_void, width: c_uint, height: c_uint, pitch: usize) {
    if data.is_null() || width == 0 || height == 0 { return; }
    with(|f| {
        let mut frame = f.frames.spare();
        frame.width = width;
        frame.height = height;
        frame.rgba.clear();
        frame.rgba.reserve(width as usize * height as usize * 4);
        for y in 0..height as usize {
            let row = unsafe { (data as *const u8).add(y * pitch) };
            match f.pixel_format {
                PIXEL_XRGB8888 => {
                    let px = unsafe { std::slice::from_raw_parts(row as *const u32, width as usize) };
                    frame.rgba.extend(px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]));
                }
                format => {
                    let px = unsafe { std::slice::from_raw_parts(row as *const u16, width as usize) };
                    frame.rgba.extend(px.iter().flat_map(|&p| rgb16(p, format == PIXEL_RGB565)));
                }
            }
        }
        f.frames.publish(frame);
        (f.on_frame)();
    });
}

/// A 16-bit pixel (RGB565, or 0RGB1555 when `!rgb565`) as RGBA, scaling each channel to 8 bits.
fn rgb16(p: u16, rgb565: bool) -> [u8; 4] {
    // Each channel's top bits repeat into the low bits, so full scale maps to 255.
    let five = |c: u16| ((c << 3) | (c >> 2)) as u8;
    let six = |c: u16| ((c << 2) | (c >> 4)) as u8;
    if rgb565 { [five(p >> 11), six((p >> 5) & 0x3f), five(p & 0x1f), 255] }
    else { [five((p >> 10) & 0x1f), five((p >> 5) & 0x1f), five(p & 0x1f), 255] }
}

unsafe extern "C" fn audio_sample(left: i16, right: i16) { with(|f| f.samples.push([left, right])); }

unsafe extern "C" fn audio_batch(data: *const i16, frames: usize) -> usize {
    if data.is_null() { return 0; }
    with(|f| {
        let s = unsafe { std::slice::from_raw_parts(data as *const [i16; 2], frames) };
        f.samples.extend_from_slice(s);
    });
    frames
}

/// The game's rumble, for the first player only. While paused (a reset or a state loaded from the
/// menu runs the core then) it is only kept, for resuming.
unsafe extern "C" fn set_rumble_state(port: c_uint, effect: c_uint, strength: u16) -> bool {
    with(|f| {
        let Some(line) = f.rumble.as_ref().filter(|_| port == 0) else { return false };
        match effect {
            RUMBLE_STRONG => f.motors.strong = strength,
            RUMBLE_WEAK => f.motors.weak = strength,
            _ => return false,
        }
        if !f.paused { line.set_game(f.motors); }
        true
    }).unwrap_or(false)
}

/// Buttons are read when the core asks (`input_state`), so as late as possible; the sticks, and
/// the buttons with `Frontend::select_start` (which counts frames), once a frame, here.
unsafe extern "C" fn input_poll() {
    with(|f| {
        if let Some(s) = f.sticks.as_mut() { f.stick_positions = s.read(); }
        if let Some(s) = f.select_start.as_mut() { f.polled = s.frame(f.buttons.load(Relaxed)); }
    });
}

unsafe extern "C" fn input_state(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16 {
    if port != 0 { return 0; }
    if device == DEVICE_ANALOG {
        // index 0 the left stick, 1 the right; id 0 X, 1 Y.
        if index > 1 || id > 1 { return 0; }
        return with(|f| f.stick_positions[(index * 2 + id) as usize]).unwrap_or(0);
    }
    if device != DEVICE_JOYPAD { return 0; }
    let bits = with(|f| if f.select_start.is_some() { f.polled } else { f.buttons.load(Relaxed) }).unwrap_or(0);
    match id {
        DEVICE_ID_JOYPAD_MASK => bits as i16,
        id if id < 16 => ((bits >> id) & 1) as i16,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sixteen_bit_pixels_scale_to_full_range() {
        assert_eq!(super::rgb16(0xffff, true), [255, 255, 255, 255]);
        assert_eq!(super::rgb16(0xf800, true), [255, 0, 0, 255]);
        assert_eq!(super::rgb16(0x7c00, false), [255, 0, 0, 255]);
        assert_eq!(super::rgb16(0, true), [0, 0, 0, 255]);
        assert_eq!(super::rgb16(0, false), [0, 0, 0, 255]);
    }
}
