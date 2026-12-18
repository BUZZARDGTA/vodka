//! Reflex (NVIDIA's low latency mode): the driver holds the title's update
//! thread at the start of a game tick until the card can take the frame that
//! tick makes, so the frame's input is read as late as it can be and no
//! frame waits in the queue behind another.
//!
//! The driver needs two things from an application: a call in which it may
//! sleep, just before a frame's simulation reads its input, and markers that
//! say where a frame's simulation, its submission and its present begin and
//! end, each with the frame's number. The title has neither (a console has
//! no such driver), so the layer gives both from what it knows of the
//! title's frame:
//!
//! - The sleep and the simulation's markers stand around the title's
//!   in-game tick (`larp_game::hooks::Hooks::ingame_tick`), on its update
//!   thread: the tick runs the job graph that reads the pads, updates the
//!   game, then waits for the render thread and builds the frame's draws.
//! - The submission begins where the title's submit thread begins a frame
//!   (the origin event, [`crate::frame`]) and ends before pacing or, for an
//!   unpaced frame, at present preparation. Only the title's actual swap
//!   chain call for this frame gets present markers. Generated pictures and
//!   delayed pictures of a previous frame do not.
//!
//! A frame's number is given at its tick and has to stand on its present,
//! which another thread makes a tick or two later. It goes there with the
//! frame, by the three places where the title hands a frame on:
//!
//! - The update thread flips the frame heaps once in the tick, when the
//!   render thread has finished the frame before and before it is let into
//!   this one ([`frame_built`]): the tick's number waits there for the
//!   render thread. A number still waiting from an earlier flip is of a
//!   frame the render thread never began.
//! - The render thread begins a frame by posting its token item to the
//!   submit thread ([`frame_posted`], `Hooks::post_frame_token`): the
//!   number joins a queue in the items' order, or with no number waiting
//!   (a frame no tick built: the loading screen) a new one does.
//! - The submit thread runs that item as the origin event and takes the
//!   queue's oldest number; the present that follows carries it.
//!
//! A tick that builds no frame (a change of the game's state) marks a
//! simulation whose number no present takes.
//!
//! The calls are NVAPI's (`nvapi64.dll`): the driver's own on Windows, and
//! under Proton dxvk-nvapi's, which hands them to vkd3d-proton's low latency
//! device (`VK_NV_low_latency2`). dxvk-nvapi numbers the frames anew in the
//! order it first sees each; vkd3d-proton takes the number 0 as none,
//! expects the presents' numbers to rise, and gives each submission the
//! lowest number of a simulation start above the last present's end. Numbers
//! from one counter, first marked at their ticks and presented in the ticks'
//! order, meet all of it; where frames of ticks and frames of none mix (into
//! and out of the loading screen) a present can come out of order, and
//! vkd3d-proton then leaves it without a number.
//!
//! While the processor limits the frame rate there is no queue in front of
//! the card to keep short, and the driver's sleep only delays the next
//! frame. [`CpuBound`] tells such stretches by the card's idle time, and
//! the tick then goes without the sleep. The mode and the markers stay.
//! Only NVAPI allows that: its driver falls back by itself when a frame
//! brings no sleep. Streamline asks for the sleep and the markers on every
//! frame, so nothing of this applies to it ([`sl_sleep_now`]).
//!
//! The mode is asked for ([`set`]: off, on, or on with boost, which also
//! holds the card at its highest clock whatever the load) by the layer's
//! settings, at the start and from its menu while the title runs. What is
//! asked for is given to the driver by the title's thread that next comes
//! to a tick, an origin event or a present, so these calls are first made
//! where the host device is sure to be there. Under Proton NVAPI is not
//! loaded at all while the mode stays off; on Windows the driver profile
//! has loaded it before the device (`crate::nvprofile`).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use windows::core::Interface;

/// NVAPI's functions, by their numbers for `nvapi_QueryInterface`.
const INITIALIZE: u32 = 0x0150_E828;
const SET_SLEEP_MODE: u32 = 0xAC1C_A9E0;
const SLEEP: u32 = 0x852C_D1D2;
const SET_LATENCY_MARKER: u32 = 0xD998_4C05;

/// `NV_SET_SLEEP_MODE_PARAMS_V1`.
#[repr(C)]
struct SleepMode {
    version: u32,
    low_latency: u8,
    boost: u8,
    /// The shortest frame the driver's sleep allows, 0 for no limit.
    minimum_interval_us: u32,
    use_markers: u8,
    use_min_queue_time: u8,
    reserved: [u8; 30],
}

/// `NV_LATENCY_MARKER_PARAMS_V1`.
#[repr(C)]
struct Marker {
    version: u32,
    frame: u64,
    kind: u32,
    reserved0: u64,
    reserved: [u8; 56],
}

const _: () = assert!(size_of::<SleepMode>() == 44 && size_of::<Marker>() == 88);

/// A structure's version word: its size, and version 1 above it.
pub(crate) const fn version<T>() -> u32 {
    size_of::<T>() as u32 | 1 << 16
}

/// `NV_LATENCY_MARKER_TYPE`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
enum Kind {
    SimulationStart = 0,
    SimulationEnd = 1,
    SubmitStart = 2,
    SubmitEnd = 3,
    PresentStart = 4,
    PresentEnd = 5,
}

struct Api {
    /// The host device (it lives as long as the process), as NVAPI takes it.
    device: usize,
    set_sleep_mode: unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32,
    sleep: unsafe extern "C" fn(*mut c_void) -> i32,
    marker: unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32,
}

/// What the driver's low latency mode is asked to be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Mode {
    Off = 0,
    On = 1,
    /// On, and the card held at its highest clock.
    Boost = 2,
}

/// NVAPI's calls, or why there are none; looked for when the mode is first
/// asked to be on.
static API: OnceLock<Result<Api, String>> = OnceLock::new();
/// The mode asked for, the one last given to the driver (`NONE` before the
/// first), and whether the driver has the mode on.
static WANTED: AtomicU8 = AtomicU8::new(Mode::On as u8);
static GIVEN: AtomicU8 = AtomicU8::new(NONE);
static GIVEN_LIMIT: AtomicU32 = AtomicU32::new(u32::MAX);
static ACTIVE: AtomicBool = AtomicBool::new(false);
const NONE: u8 = u8::MAX;

/// Asks for `mode`, from any thread at any time.
pub fn set(mode: Mode) {
    WANTED.store(mode as u8, Relaxed);
}

/// For the settings menu: how the mode stands now.
pub fn status() -> String {
    let (wanted, paused) = effective_now();
    if paused {
        return if WANTED.load(Relaxed) != Mode::Off as u8 {
            "Paused while XeSS frame generation uses Intel XeLL.".to_owned()
        } else {
            String::new()
        };
    }
    if GIVEN.load(Relaxed) != wanted {
        return "Given to the driver at the title's next frame.".to_owned();
    }
    match API.get() {
        Some(Err(why)) if wanted != Mode::Off as u8 => format!("Not there: {why}."),
        _ if wanted != Mode::Off as u8 && !ACTIVE.load(Relaxed) => "The driver refused the mode.".to_owned(),
        _ => String::new(),
    }
}

/// `LARP_REFLEX_WITH_XEFG=1` overrides the automatic pause of NVAPI Reflex while
/// Intel XeSS Frame Generation (which runs its own XeLL pacer and doubles DXGI
/// presents) is active.
fn reflex_with_xefg() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_REFLEX_WITH_XEFG").is_some_and(|v| v == "1"))
}

/// Where the calls go: Streamline's where it is set up
/// (`crate::streamline`: DLSS frame generation needs Reflex to go through
/// it), else NVAPI's.
#[derive(Clone, Copy)]
enum Backend {
    Nvapi(&'static Api),
    Streamline,
}

/// Effective Reflex mode:
/// - While Intel XeSS FG is active (running its own XeLL pacer on a proxy swap
///   chain), pause raw NVAPI Reflex so the two sleepers do not fight over
///   mismatched DXGI present counts (#224).
/// - While NVIDIA DLSS Frame Generation through Streamline is enabled, promote
///   `Off` to `On` because DLSS-G requires Reflex.
fn effective(wanted: u8, reserved: bool, force: bool, dlss: bool) -> (u8, bool) {
    if reserved && !force {
        (Mode::Off as u8, true)
    } else if wanted == Mode::Off as u8 && dlss {
        (Mode::On as u8, false)
    } else {
        (wanted, false)
    }
}

fn effective_now() -> (u8, bool) {
    let wanted = WANTED.load(Relaxed);
    effective(wanted, crate::xefg::reserves_latency(), reflex_with_xefg(),
        wanted == Mode::Off as u8 && crate::streamline::active() && crate::dlssfg::dlss_wanted())
}

fn wanted_now() -> u8 {
    effective_now().0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    Off,
    Base,
    Output,
    Fixed(u32),
}

fn parse_limit(value: &str) -> Limit {
    match value.trim() {
        "" | "0" | "off" => Limit::Off,
        "base" => Limit::Base,
        "output" => Limit::Output,
        other => match other.parse::<u32>() {
            Ok(us @ 1_000..=200_000) => Limit::Fixed(us),
            _ => {
                tracing::warn!(value, "Invalid LARP_SL_REFLEX_LIMIT, leaving the Streamline limit off");
                Limit::Off
            }
        },
    }
}

fn sl_limit_us(limit: Limit, on: bool, interval_us: u32, generated_each: u32) -> u32 {
    if !on || interval_us == 0 {
        return 0;
    }
    match limit {
        Limit::Off => 0,
        Limit::Base => interval_us,
        Limit::Output => interval_us.div_ceil(generated_each.saturating_add(1)),
        Limit::Fixed(us) => us,
    }
}

fn limit_now(wanted: u8) -> u32 {
    static LIMIT: OnceLock<Limit> = OnceLock::new();
    let limit = *LIMIT.get_or_init(|| parse_limit(&std::env::var("LARP_SL_REFLEX_LIMIT").unwrap_or_default()));
    if limit == Limit::Off {
        return 0;
    }
    let generated_each = if limit == Limit::Output
        && matches!(crate::dlssfg::running(), Some(crate::dlssfg::Generator::Dlss))
    {
        crate::dlssfg::generated_each()
    } else {
        0
    };
    sl_limit_us(limit, wanted != Mode::Off as u8, crate::frame::interval_us(), generated_each)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlSleep {
    /// Call `slReflexSleep` normally on native RTX 40/50 DLSS-G (and whenever
    /// DLSS-G is off or `LARP_SL_REFLEX_LIMIT` is active), and skip
    /// `slReflexSleep` only while a non-native DLSS-G unlocker (MFG Unlocker or
    /// DLSS INT8 FG proxy) owns presentation. Keeps `slReflexSetOptions` and
    /// every Reflex frame marker in all cases.
    ///
    /// The RTX 4090 native 2x ABBA test measured 17-20 stutters per lap
    /// without sleep and 3.5-4 with sleep. In the RTX 3070 unlocker VIrage
    /// A/B, skipping sleep improved frame pacing.
    Auto,
    Always,
    Off,
}

fn parse_sl_sleep(value: &str) -> SlSleep {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => SlSleep::Auto,
        "1" | "on" | "true" | "always" => SlSleep::Always,
        "0" | "off" | "false" => SlSleep::Off,
        _ => {
            tracing::warn!(value, "Invalid LARP_SL_REFLEX_SLEEP, using auto");
            SlSleep::Auto
        }
    }
}

const fn should_sl_sleep(
    policy: SlSleep,
    dlss_fg_running: bool,
    dlss_fg_unlocker: bool,
    limit_active: bool,
) -> bool {
    match policy {
        SlSleep::Auto => !(dlss_fg_running && dlss_fg_unlocker) || limit_active,
        SlSleep::Always => true,
        SlSleep::Off => false,
    }
}

fn sl_sleep_policy() -> SlSleep {
    static POLICY: OnceLock<SlSleep> = OnceLock::new();
    *POLICY.get_or_init(|| {
        let policy = parse_sl_sleep(&std::env::var("LARP_SL_REFLEX_SLEEP").unwrap_or_default());
        match policy {
            SlSleep::Auto => {}
            SlSleep::Always => {
                tracing::info!("LARP_SL_REFLEX_SLEEP=1 forces slReflexSleep even while an unlocked DLSS Frame Generation stack is active");
            }
            SlSleep::Off => {
                tracing::info!("LARP_SL_REFLEX_SLEEP=0 disables slReflexSleep through Streamline, keeping frame markers");
            }
        }
        policy
    })
}

fn sl_sleep_now() -> bool {
    should_sl_sleep(
        sl_sleep_policy(),
        matches!(crate::dlssfg::running(), Some(crate::dlssfg::Generator::Dlss)),
        crate::streamline::dlss_fg_unlocker_active(),
        GIVEN_LIMIT.load(Relaxed) != 0,
    )
}

/// `LARP_REFLEX_CPU_SLEEP`: the driver's sleep while the processor limits
/// the frame rate, through NVAPI only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CpuSleep {
    /// None while [`CpuBound`] says so.
    Auto,
    /// Before every tick.
    Always,
    /// None, whatever the limit.
    Never,
}

fn parse_cpu_sleep(value: &str) -> CpuSleep {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => CpuSleep::Auto,
        "always" => CpuSleep::Always,
        "never" => CpuSleep::Never,
        _ => {
            tracing::warn!(value, "Invalid LARP_REFLEX_CPU_SLEEP, using auto");
            CpuSleep::Auto
        }
    }
}

fn cpu_sleep_policy() -> CpuSleep {
    static POLICY: OnceLock<CpuSleep> = OnceLock::new();
    *POLICY.get_or_init(|| parse_cpu_sleep(&std::env::var("LARP_REFLEX_CPU_SLEEP").unwrap_or_default()))
}

/// Whether a tick sleeps through NVAPI. `held`: frame generation or a limit
/// paces the frames by this sleep, so it stays in every policy.
const fn should_sleep(policy: CpuSleep, cpu_bound: bool, held: bool) -> bool {
    held || match policy {
        CpuSleep::Auto => !cpu_bound,
        CpuSleep::Always => true,
        CpuSleep::Never => false,
    }
}

/// What needs the sleep for its own pacing.
#[derive(Clone, Copy, Default)]
struct Pacing {
    /// A limit was given to the driver.
    limit: bool,
    /// Frames are generated now.
    generating: bool,
    /// The generator is asked for, also before the present that starts it.
    dlss: bool,
    fsr: bool,
    xess: bool,
}

impl Pacing {
    const fn holds(self) -> bool {
        self.limit || self.generating || self.dlss || self.fsr || self.xess
    }
}

fn sleep_held() -> bool {
    Pacing {
        limit: GIVEN_LIMIT.load(Relaxed) != 0,
        generating: crate::dlssfg::running().is_some(),
        dlss: crate::streamline::active() && crate::dlssfg::dlss_wanted(),
        fsr: crate::dlssfg::fsr_wanted(),
        xess: crate::xefg::reserves_latency(),
    }
    .holds()
}

/// One presented frame, in microseconds.
#[derive(Clone, Copy, Default)]
pub(crate) struct Load {
    /// From the present before to this one.
    pub(crate) frame_us: u64,
    /// The card had nothing of ours to run. 0 with the clock off, which
    /// reads as a busy card.
    pub(crate) idle_us: u64,
    /// The submitting thread stood waiting for the card.
    pub(crate) gpu_wait_us: u64,
    /// Inside the swap chain's `Present`, which blocks on a full queue.
    pub(crate) present_us: u64,
    /// The frame cap's waits.
    pub(crate) paced_us: u64,
}

/// Tells the stretches in which the processor limits the frame rate.
///
/// The waits for the card alone cannot: the title waits for its frame fence
/// by reading its memory, and the driver's sleep keeps the queue short, so
/// the submitting thread seldom waits even with the card at its limit. The
/// card's idle time tells the two apart, and the waits only end a stretch
/// early. Going without the sleep takes [`CpuBound::need`] frames in a row;
/// the sleep is back at the first frame that waits, or once the last
/// [`WINDOW`] frames leave the card no idle time.
struct CpuBound {
    recent: [Load; WINDOW],
    at: usize,
    /// Frames in a row that let a stretch begin, and how many it takes.
    calm: u32,
    need: u32,
    /// Frames of the stretch under way, `None` while the tick sleeps.
    without: Option<u32>,
}

const WINDOW: usize = 4;
const CALM_FRAMES: u32 = 16;
/// A stretch the card ends before this many frames doubles what the next
/// one takes, up to [`CALM_MOST`]: a scene at the edge of both limits does
/// not switch back and forth.
const SHORT_STRETCH: u32 = 240;
const CALM_MOST: u32 = 512;
/// The card's busy share in percent, and a wait in microseconds: below the
/// first a stretch may begin, from the second on it ends.
const BUSY_PERCENT: [u64; 2] = [80, 88];
const WAIT_US: [u64; 2] = [500, 2_000];
const PRESENT_US: [u64; 2] = [1_000, 2_000];

impl CpuBound {
    const fn new() -> Self {
        let full = Load { frame_us: 1, idle_us: 0, gpu_wait_us: 0, present_us: 0, paced_us: 0 };
        Self { recent: [full; WINDOW], at: 0, calm: 0, need: CALM_FRAMES, without: None }
    }

    /// The busy share and the mean `Present` of the last [`WINDOW`] frames.
    fn window(&self) -> (u64, u64) {
        let sum = |of: fn(&Load) -> u64| self.recent.iter().map(of).sum::<u64>();
        let idle = sum(|l| l.idle_us.min(l.frame_us));
        (100 - idle * 100 / sum(|l| l.frame_us).max(1), sum(|l| l.present_us) / WINDOW as u64)
    }

    /// A frame was presented. Whether the stretch began or ended with it.
    fn frame(&mut self, load: Load, held: bool) -> Option<bool> {
        self.recent[self.at] = load;
        self.at = (self.at + 1) % WINDOW;
        let (busy, present) = self.window();
        let wait = load.gpu_wait_us.max(load.paced_us);
        let Some(frames) = self.without else {
            let calm = !held && busy <= BUSY_PERCENT[0] && present < PRESENT_US[0] && wait < WAIT_US[0];
            self.calm = if calm { self.calm + 1 } else { 0 };
            if self.calm < self.need {
                return None;
            }
            self.calm = 0;
            self.without = Some(0);
            return Some(true);
        };
        let card = busy >= BUSY_PERCENT[1] || present >= PRESENT_US[1] || wait >= WAIT_US[1];
        if !held && !card {
            let frames = frames.saturating_add(1);
            self.without = Some(frames);
            if frames >= SHORT_STRETCH {
                self.need = CALM_FRAMES;
            }
            return None;
        }
        if card && frames < SHORT_STRETCH {
            self.need = (self.need * 2).min(CALM_MOST);
        }
        self.without = None;
        Some(false)
    }
}

/// Whether the ticks go without the driver's sleep ([`CpuBound`]).
static CPU_BOUND: AtomicBool = AtomicBool::new(false);

/// Whether [`CpuBound`] has a say in the sleep: with the mode on, through
/// NVAPI and in the automatic policy.
const fn follows_cpu_bound(active: bool, streamline: bool, policy: CpuSleep) -> bool {
    active && !streamline && matches!(policy, CpuSleep::Auto)
}

/// Whether [`CpuBound`] needs the card's idle time.
pub(crate) fn wants_card_clock() -> bool {
    follows_cpu_bound(ACTIVE.load(Relaxed), crate::streamline::active(), cpu_sleep_policy())
}

/// A frame of the title's was presented.
pub(crate) fn frame_load(load: Load) {
    static STATE: Mutex<CpuBound> = Mutex::new(CpuBound::new());
    if cpu_sleep_policy() != CpuSleep::Auto {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if !wants_card_clock() {
        // Turned off: nothing measured before it counts after.
        if CPU_BOUND.swap(false, Relaxed) || state.calm != 0 {
            *state = CpuBound::new();
        }
        return;
    }
    let held = sleep_held();
    let Some(bound) = state.frame(load, held) else { return };
    CPU_BOUND.store(bound, Relaxed);
    let (gpu_busy, present_us) = state.window();
    let next = state.need;
    if bound {
        tracing::info!(gpu_busy, present_us, "Reflex: the processor limits the frame rate; game ticks go without the driver's sleep");
    } else {
        tracing::info!(
            gpu_busy,
            present_us,
            gpu_wait_us = load.gpu_wait_us,
            paced_us = load.paced_us,
            held,
            next,
            "Reflex: the driver's sleep is back before each game tick"
        );
    }
}

/// The calls while the mode is on. A change of what is asked for is given
/// to the driver first.
fn api() -> Option<Backend> {
    let wanted = wanted_now();
    let streamline = crate::streamline::active();
    let limit = if streamline { limit_now(wanted) } else { 0 };
    if GIVEN.load(Relaxed) != wanted || GIVEN_LIMIT.load(Relaxed) != limit {
        give(wanted, limit);
    }
    if !ACTIVE.load(Relaxed) {
        return None;
    }
    if streamline {
        return Some(Backend::Streamline);
    }
    API.get()?.as_ref().ok().map(Backend::Nvapi)
}

/// The frame the present being made carries (0: none), for its constants
/// (`crate::dlssfg`, with Streamline).
static PRESENTING: AtomicU64 = AtomicU64::new(0);

pub(crate) fn presenting_frame() -> u64 {
    PRESENTING.load(Relaxed)
}

/// Gives the mode asked for to the driver: one thread at a time. The call
/// that gives it and the change of activation are made under the
/// [`Frames`] lock, which every marker is made under: no marker goes to
/// the driver after it took off, nor before the activation it took on
/// begins. NVAPI is loaded before that lock is taken, and the driver's sleep
/// ([`tick_begin`]) never holds it. Lock order: this one, then [`Frames`].
#[cold]
fn give(wanted: u8, limit: u32) {
    static GIVING: Mutex<()> = Mutex::new(());
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if GIVEN.load(Relaxed) == wanted && GIVEN_LIMIT.load(Relaxed) == limit {
        return;
    }
    let on = wanted != Mode::Off as u8;
    if crate::streamline::active() {
        // Through Streamline. Off is given to it too, and then nothing: no
        // sleep and no markers. DLSS-G, which needs them, has the mode
        // promoted to on ([`effective`]), so its markers keep going.
        let mut frames = frames();
        let given = crate::streamline::reflex_mode(u32::from(wanted), limit);
        if !given {
            tracing::warn!(limit_us = limit, "Reflex: Streamline refused the mode; no sleep and no markers");
        } else if on {
            let unlocker = crate::streamline::dlss_fg_unlocker_active();
            let sleep = sl_sleep_policy();
            tracing::info!(
                mode = ?[Mode::Off, Mode::On, Mode::Boost][usize::from(wanted.min(2))],
                limit_us = limit,
                ?sleep,
                unlocker,
                sleep_with_dlss_fg = should_sl_sleep(sleep, true, unlocker, limit != 0),
                markers_opt = crate::streamline::markers_to_optimize(),
                "Reflex: through Streamline"
            );
        } else {
            tracing::info!(limit_us = limit, "Reflex: off through Streamline; no sleep and no markers");
        }
        set_active(&mut frames, active_after(wanted, given));
        GIVEN_LIMIT.store(limit, Relaxed);
        GIVEN.store(wanted, Relaxed);
        return;
    }
    // Off with NVAPI never loaded: nothing to tell the driver.
    let api = if on { Some(API.get_or_init(load)) } else { API.get() };
    let mut frames = frames();
    let active = match api {
        None => false,
        Some(Err(why)) => {
            if on {
                tracing::info!("Reflex: not available: {why}");
            }
            false
        }
        Some(Ok(api)) => {
            let boost = wanted == Mode::Boost as u8;
            let mut mode = SleepMode {
                version: version::<SleepMode>(),
                low_latency: u8::from(on),
                boost: u8::from(boost),
                minimum_interval_us: 0,
                use_markers: 1,
                use_min_queue_time: 0,
                reserved: [0; 30],
            };
            // SAFETY: the host device and a structure of the version it
            // names. The mode is the device's: a swap chain made later
            // takes it.
            let status = unsafe { (api.set_sleep_mode)(api.device as *mut c_void, &mut mode) };
            if status != 0 {
                tracing::warn!(status, "Reflex: NvAPI_D3D_SetSleepMode refused the low latency mode (status -3: the driver has none)");
                false
            } else if on {
                tracing::info!(
                    boost,
                    "Reflex: low latency mode on; the update thread sleeps before each game tick for as long as the driver says"
                );
                true
            } else {
                tracing::info!("Reflex: low latency mode off");
                false
            }
        }
    };
    set_active(&mut frames, active_after(wanted, active));
    GIVEN_LIMIT.store(0, Relaxed);
    GIVEN.store(wanted, Relaxed);
}

/// Whether the mode as given leaves anything to do: the driver's sleep and
/// the markers only while the mode is on and the backend took it. Off is
/// off through Streamline too: `reflex = off` must not leave
/// `slReflexSleep` called before every tick. Adapted from
/// recompdev/tequila v0.3.0 (49973e7, GPL-3.0).
fn active_after(wanted: u8, given: bool) -> bool {
    given && wanted != Mode::Off as u8
}

/// Records whether the driver has the mode on, under the [`Frames`] lock
/// [`give`] holds across its call to the driver; a change either way starts
/// a new activation and forgets every frame on its way ([`Frames::change`]).
/// [`ACTIVE`] changes only under that lock.
fn set_active(frames: &mut Frames, active: bool) {
    frames.change(active);
    ACTIVE.store(active, Relaxed);
}

/// NVAPI's one export, which takes a function's number and returns the
/// function or null.
pub(crate) type Query = unsafe extern "C" fn(u32) -> *mut c_void;

/// NVAPI (`nvapi64.dll`), loaded and initialised: its export, for this
/// module's calls and the driver profile's (`crate::nvprofile`). `Err`
/// where the library or its driver is not there.
pub(crate) fn interface() -> Result<Query, String> {
    static QUERY: OnceLock<Result<Query, String>> = OnceLock::new();
    QUERY
        .get_or_init(|| {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
            // SAFETY: a terminated name.
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return Err("no nvapi64.dll: the card's driver is not NVIDIA's".into());
            }
            // SAFETY: a loaded module and a terminated name.
            let query = unsafe { GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()) }
                .ok_or("nvapi64.dll has no nvapi_QueryInterface")?;
            // SAFETY: the export is of that signature.
            let query: Query = unsafe { std::mem::transmute(query) };
            // SAFETY: as above.
            let initialize = unsafe { query(INITIALIZE) };
            if initialize.is_null() {
                return Err("NVAPI has no NvAPI_Initialize".into());
            }
            // SAFETY: NVAPI's initialisation, which takes nothing.
            let status = unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(initialize)() };
            if status != 0 {
                return Err(format!("NvAPI_Initialize: status {status}"));
            }
            Ok(query)
        })
        .clone()
}

fn load() -> Result<Api, String> {
    let host = crate::host::host().ok_or("no host device")?;
    if crate::vendor::policy().vendor != crate::vendor::Vendor::Nvidia {
        return Err("Reflex requires an NVIDIA adapter".to_owned());
    }
    let query = interface()?;
    let find = |id: u32, name: &str| {
        // SAFETY: NVAPI's export ([`Query`]).
        let f = unsafe { query(id) };
        if f.is_null() { Err(format!("NVAPI has no {name}")) } else { Ok(f) }
    };
    // SAFETY: each is NVAPI's function of that number, with its signature
    // from NVAPI's header.
    let (set_sleep_mode, sleep, marker) = unsafe {
        (
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32>(find(
                SET_SLEEP_MODE,
                "NvAPI_D3D_SetSleepMode",
            )?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> i32>(find(SLEEP, "NvAPI_D3D_Sleep")?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32>(find(
                SET_LATENCY_MARKER,
                "NvAPI_D3D_SetLatencyMarker",
            )?),
        )
    };
    Ok(Api { device: host.device.as_raw() as usize, set_sleep_mode, sleep, marker })
}

/// The counter the frames' numbers come from (the first is 1).
static LAST: AtomicU64 = AtomicU64::new(0);

fn number() -> u64 {
    LAST.fetch_add(1, Relaxed) + 1
}

/// A frame's number, and whether a tick gave it.
type Frame = (u64, bool);

/// A frame on its way from its tick to its present, by the three places
/// where the title hands a frame on (the module's notes), for one
/// activation of the mode: a change of [`ACTIVE`] either way starts a new
/// activation and forgets all of it ([`Frames::change`]). Every write here
/// and every marker is made under its lock and only in the activation it
/// was begun in, so a thread that was overtaken by an off and an on (a
/// post, a heap flip, a tick's sleep) neither carries a number from the
/// earlier activation into the new one nor marks an end whose start the
/// driver did not see in the same activation.
#[derive(Default)]
struct Frames {
    /// Whether the driver has the mode on, as [`ACTIVE`] (which is read
    /// without the lock), and the activation's number.
    active: bool,
    activation: u64,
    /// The frame of the tick being run (only the update thread ticks), and
    /// the last one whose heaps flipped.
    tick: Option<u64>,
    flipped: u64,
    /// The frame the update thread has built and the render thread has not
    /// begun, 0 for none.
    built: u64,
    /// Frames whose token item the render thread has posted and the submit
    /// thread has not run, oldest first, and the frame the submit thread is in.
    posted: VecDeque<Frame>,
    current: Option<Frame>,
    submit_thread: Option<std::thread::ThreadId>,
    /// Submission ended before pacing. Preserve its number until presentation.
    paced: Option<Frame>,
    /// Frame available for Streamline tags, and the narrower DXGI call.
    presenting: Option<u64>,
    present_marked: Option<u64>,
    present_done: Option<u64>,
}

impl Frames {
    /// The mode turned on or off: a new activation, with nothing in it.
    fn change(&mut self, active: bool) {
        if self.active != active {
            *self = Frames { active, activation: self.activation.wrapping_add(1), ..Frames::default() };
        }
    }

    /// The activation a tick about to sleep belongs to, `None` with the
    /// mode off.
    fn tick_activation(&self) -> Option<u64> {
        self.active.then_some(self.activation)
    }

    /// A tick of `activation` has slept and begins `frame`: its
    /// simulation's start, unless the mode changed during the sleep.
    fn tick_begun(&mut self, activation: u64, frame: u64, mark: &mut impl FnMut(u64, Kind)) -> bool {
        if !self.active || self.activation != activation {
            return false;
        }
        self.tick = Some(frame);
        mark(frame, Kind::SimulationStart);
        true
    }

    /// The tick has returned: its simulation's end, if its start was in
    /// this activation.
    fn tick_ended(&mut self, mark: &mut impl FnMut(u64, Kind)) {
        if let Some(frame) = self.tick.take() {
            mark(frame, Kind::SimulationEnd);
        }
    }

    /// The update thread flipped the heaps ([`frame_built`]).
    fn built(&mut self) {
        if let Some(frame) = self.tick
            && std::mem::replace(&mut self.flipped, frame) != frame
            && std::mem::replace(&mut self.built, frame) != 0
        {
            NOT_BEGUN.fetch_add(1, Relaxed);
        }
    }

    /// The render thread posted a frame's token item ([`frame_posted`]).
    fn posted(&mut self, token: u64, number: impl FnOnce() -> u64) {
        let built = std::mem::take(&mut self.built);
        if token != 0 {
            NOT_BEGUN.fetch_add(u64::from(built != 0), Relaxed);
            return;
        }
        if !self.active {
            return;
        }
        let frame = if built != 0 { (built, true) } else { (number(), false) };
        self.posted.push_back(frame);
        while self.posted.len() > POSTED {
            self.posted.pop_front();
            NOT_RUN.fetch_add(1, Relaxed);
        }
    }

    /// The submit thread begins a frame ([`submit_begin`]).
    fn submit_begun(&mut self, number: impl FnOnce() -> u64, mark: &mut impl FnMut(u64, Kind)) {
        if !self.active {
            return;
        }
        let frame = self.posted.pop_front().unwrap_or_else(|| (number(), false));
        self.paced = None;
        self.submit_thread = Some(std::thread::current().id());
        self.current = Some(frame);
        mark(frame.0, Kind::SubmitStart);
    }

    fn submit_end_before_pace(&mut self, mark: &mut impl FnMut(u64, Kind)) {
        if self.active
            && self.submit_thread == Some(std::thread::current().id())
            && let Some(current) = self.current.take()
        {
            mark(current.0, Kind::SubmitEnd);
            self.paced = Some(current);
        }
    }

    fn present_prepare(&mut self, number: impl FnOnce() -> u64, mark: &mut impl FnMut(u64, Kind)) -> u64 {
        if !self.active {
            return 0;
        }
        let (frame, ticked) = if let Some(paced) = self.paced.take() {
            paced
        } else if let Some(current) = self.current.take() {
            mark(current.0, Kind::SubmitEnd);
            current
        } else {
            (number(), false)
        };
        if ticked { &OF_A_TICK } else { &OF_THEIR_OWN }.fetch_add(1, Relaxed);
        self.presenting = Some(frame);
        self.present_marked = None;
        self.present_done = None;
        frame
    }

    fn present_call_begin(&mut self, frame: u64, mark: &mut impl FnMut(u64, Kind)) {
        if self.active
            && self.presenting == Some(frame)
            && self.present_marked != Some(frame)
            && self.present_done != Some(frame)
        {
            mark(frame, Kind::PresentStart);
            self.present_marked = Some(frame);
        }
    }

    fn present_call_end(&mut self, frame: u64, mark: &mut impl FnMut(u64, Kind)) {
        if self.active && self.present_marked == Some(frame) {
            self.present_marked = None;
            self.present_done = Some(frame);
            mark(frame, Kind::PresentEnd);
        }
    }

    fn present_finish(&mut self, frame: u64, mark: &mut impl FnMut(u64, Kind)) {
        if frame != 0 && self.presenting == Some(frame) {
            self.present_call_end(frame, mark);
            self.presenting = None;
            self.present_marked = None;
            self.present_done = None;
        }
    }
}

/// The render thread ends a frame only when the submit thread has made the
/// present before last (one present is in flight), so more posted frames
/// than this are of items that did not come to the origin event.
const POSTED: usize = 4;

fn frames() -> std::sync::MutexGuard<'static, Frames> {
    static FRAMES: OnceLock<Mutex<Frames>> = OnceLock::new();
    FRAMES.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Since the last line: sleeps, their microseconds and the longest; presents
/// that carried a tick's number and those that carried their own; built
/// frames the render thread did not begin and posted ones the submit thread
/// did not; calls NVAPI refused.
static SLEEPS: AtomicU64 = AtomicU64::new(0);
static SLEPT_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);
static OF_A_TICK: AtomicU64 = AtomicU64::new(0);
static OF_THEIR_OWN: AtomicU64 = AtomicU64::new(0);
static NOT_BEGUN: AtomicU64 = AtomicU64::new(0);
static NOT_RUN: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Ticks since the last line that went without the sleep ([`should_sleep`],
/// [`sl_sleep_now`]).
static UNSLEPT: AtomicU64 = AtomicU64::new(0);

fn mark(api: Backend, frame: u64, kind: Kind) {
    let given = match api {
        Backend::Streamline => crate::streamline::marker(kind as u32, frame),
        Backend::Nvapi(api) => {
            let mut marker = Marker { version: version::<Marker>(), frame, kind: kind as u32, reserved0: 0, reserved: [0; 56] };
            // SAFETY: the host device and a structure of the version it names.
            unsafe { (api.marker)(api.device as *mut c_void, &mut marker) == 0 }
        }
    };
    if !given {
        REFUSED.fetch_add(1, Relaxed);
    }
}

/// The title's update thread is about to run a game tick: the driver's
/// sleep, then the simulation of a new frame begins.
pub fn tick_begin() {
    let Some(api) = api() else { return };
    let Some(activation) = frames().tick_activation() else { return };
    // Numbered first: Streamline's sleep is for the frame about to begin.
    let frame = number();
    let sleeps = match api {
        Backend::Streamline => sl_sleep_now(),
        Backend::Nvapi(_) => should_sleep(cpu_sleep_policy(), CPU_BOUND.load(Relaxed), sleep_held()),
    };
    if !sleeps {
        UNSLEPT.fetch_add(1, Relaxed);
    } else {
        let _zone = larp_tracy::zone!("Reflex: the driver's sleep before the game tick");
        let before = Instant::now();
        let slept_ok = match api {
            Backend::Streamline => crate::streamline::reflex_sleep(frame),
            // SAFETY: the host device.
            Backend::Nvapi(api) => unsafe { (api.sleep)(api.device as *mut c_void) == 0 },
        };
        if !slept_ok {
            REFUSED.fetch_add(1, Relaxed);
        }
        let slept = before.elapsed().as_micros() as u64;
        crate::host::note_hitch_us(crate::host::HITCH_REFLEX, slept);
        SLEEPS.fetch_add(1, Relaxed);
        SLEPT_US.fetch_add(slept, Relaxed);
        LONGEST_US.fetch_max(slept, Relaxed);
    }
    frames().tick_begun(activation, frame, &mut |frame, kind| mark(api, frame, kind));
}

/// The game tick [`tick_begin`] opened has returned.
pub fn tick_end() {
    // A tick begun with the mode on and ended after a change has nothing
    // left: the change forgot it.
    let Some(api) = api() else { return };
    frames().tick_ended(&mut |frame, kind| mark(api, frame, kind));
}

/// The update thread flips the frame heaps: the tick it is in has a frame
/// for the render thread. Outside a tick (the title's start and end) and at
/// a tick's second flip, nothing.
pub fn frame_built() {
    if ACTIVE.load(Relaxed) {
        frames().built();
    }
}

/// The render thread posts a frame's token item, with the token the frame's
/// record has: 0 for a new frame, whose item the submit thread runs as the
/// origin event. A record that has its token is shown again with no origin
/// event; its present takes a number of its own.
pub fn frame_posted(token: u64) {
    // With the mode off nothing is built or posted (a change forgets both).
    if ACTIVE.load(Relaxed) {
        frames().posted(token, number);
    }
}

/// The title's submit thread begins a frame at the origin event: the oldest
/// posted one, or with none posted one of its own.
pub(crate) fn submit_begin() {
    let Some(api) = api() else { return };
    frames().submit_begun(number, &mut |frame, kind| mark(api, frame, kind));
}

/// End submission before the first blocking non-origin frame wait.
pub(crate) fn submit_end_before_pace() {
    let Some(api) = api() else { return };
    frames().submit_end_before_pace(&mut |frame, kind| mark(api, frame, kind));
}

/// Publish the frame for Streamline and Frame Warp before preparing the picture.
pub(crate) fn present_prepare() -> u64 {
    let Some(api) = api() else { return 0 };
    let mut frames = frames();
    let frame = frames.present_prepare(number, &mut |frame, kind| mark(api, frame, kind));
    PRESENTING.store(frame, Relaxed);
    frame
}

pub(crate) fn present_call_begin(frame: u64) {
    if frame != 0 && let Some(api) = api() {
        frames().present_call_begin(frame, &mut |frame, kind| mark(api, frame, kind));
    }
}

pub(crate) fn present_call_end(frame: u64) {
    if frame != 0 && let Some(api) = api() {
        frames().present_call_end(frame, &mut |frame, kind| mark(api, frame, kind));
    }
}

/// Retire the frame even when preparation returned without a DXGI call.
pub(crate) fn present_finish(frame: u64) {
    PRESENTING.store(0, Relaxed);
    if frame != 0 && let Some(api) = api() {
        frames().present_finish(frame, &mut |frame, kind| mark(api, frame, kind));
    }
}

/// The log's line of what was counted since the last, while the mode is on.
pub(crate) fn line() {
    if !ACTIVE.load(Relaxed) {
        return;
    }
    let sleeps = SLEEPS.swap(0, Relaxed);
    let avg_ms = SLEPT_US.swap(0, Relaxed) as f64 / 1e3 / sleeps.max(1) as f64;
    let longest_ms = LONGEST_US.swap(0, Relaxed) as f64 / 1e3;
    let ticked = OF_A_TICK.swap(0, Relaxed);
    let own = OF_THEIR_OWN.swap(0, Relaxed);
    let not_begun = NOT_BEGUN.swap(0, Relaxed);
    let not_run = NOT_RUN.swap(0, Relaxed);
    let refused = REFUSED.swap(0, Relaxed);
    let unslept = UNSLEPT.swap(0, Relaxed);
    let limit_us = GIVEN_LIMIT.load(Relaxed);
    if (sleeps > 0 && (avg_ms >= 3.0 || longest_ms >= 10.0)) || not_begun > 0 || not_run > 0 || refused > 0 {
        tracing::info!(
            limit_us,
            "Reflex since the last line: {sleeps} sleeps before a game tick, {avg_ms:.1} ms on average, the longest {longest_ms:.1} ms; \
             presents with a tick's frame number {ticked} and with one of their own {own}; built frames the render thread did not begin {not_begun} \
             and posted ones the submit thread did not {not_run}; calls refused {refused}; ticks without a sleep {unslept}"
        );
    } else {
        tracing::debug!(
            limit_us,
            "Reflex since the last line: {sleeps} sleeps before a game tick, {avg_ms:.1} ms on average, the longest {longest_ms:.1} ms; \
             presents with a tick's frame number {ticked} and with one of their own {own}; built frames the render thread did not begin {not_begun} \
             and posted ones the submit thread did not {not_run}; calls refused {refused}; ticks without a sleep {unslept}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_limit_accepts_named_modes_and_bounded_microseconds() {
        for value in ["", "0", "off", "999", "200001", "-1000", "4294967296", "other"] {
            assert_eq!(parse_limit(value), Limit::Off, "{value}");
        }
        assert_eq!(parse_limit("base"), Limit::Base);
        assert_eq!(parse_limit("output"), Limit::Output);
        for us in [1_000, 16_667, 200_000] {
            assert_eq!(parse_limit(&us.to_string()), Limit::Fixed(us));
        }
    }

    #[test]
    fn sl_limit_us_tracks_the_base_or_rounds_up_each_output_interval() {
        for limit in [Limit::Off, Limit::Base, Limit::Output, Limit::Fixed(12_000)] {
            assert_eq!(sl_limit_us(limit, false, 33_333, 1), 0);
            assert_eq!(sl_limit_us(limit, true, 0, 1), 0);
        }
        assert_eq!(sl_limit_us(Limit::Off, true, 33_333, 1), 0);
        assert_eq!(sl_limit_us(Limit::Base, true, 33_333, 1), 33_333);
        assert_eq!(sl_limit_us(Limit::Fixed(12_000), true, 33_333, 1), 12_000);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 0), 33_333);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 1), 16_667);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 3), 8_334);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, u32::MAX), 1);
    }

    #[test]
    fn parse_sl_sleep_handles_auto_always_off_and_invalid() {
        for value in ["", "auto", " AUTO ", "invalid", "2"] {
            assert_eq!(parse_sl_sleep(value), SlSleep::Auto, "{value}");
        }
        for value in ["1", "on", "ON", "true", "always", " True "] {
            assert_eq!(parse_sl_sleep(value), SlSleep::Always, "{value}");
        }
        for value in ["0", "off", "OFF", "false", " False "] {
            assert_eq!(parse_sl_sleep(value), SlSleep::Off, "{value}");
        }
    }

    #[test]
    fn should_sl_sleep_skips_only_while_unlocked_dlss_fg_runs_in_auto_mode() {
        // Native DLSS-G (unlocker = false): sleep runs in Auto mode.
        assert!(should_sl_sleep(SlSleep::Auto, false, false, false));
        assert!(should_sl_sleep(SlSleep::Auto, true, false, false));
        // Unlocker active + DLSS-G running: sleep skipped unless limit is active.
        assert!(should_sl_sleep(SlSleep::Auto, false, true, false));
        assert!(!should_sl_sleep(SlSleep::Auto, true, true, false));
        assert!(should_sl_sleep(SlSleep::Auto, true, true, true));
        // Explicit overrides.
        assert!(should_sl_sleep(SlSleep::Always, false, false, false));
        assert!(should_sl_sleep(SlSleep::Always, true, true, false));
        assert!(!should_sl_sleep(SlSleep::Off, false, false, false));
        assert!(!should_sl_sleep(SlSleep::Off, true, false, true));
    }

    #[test]
    fn cpu_sleep_policy_never_takes_the_sleep_from_generation_or_a_limit() {
        for (value, policy) in
            [("", CpuSleep::Auto), (" AUTO ", CpuSleep::Auto), ("0", CpuSleep::Auto), ("Always", CpuSleep::Always), ("never", CpuSleep::Never)]
        {
            assert_eq!(parse_cpu_sleep(value), policy, "{value}");
        }
        for policy in [CpuSleep::Auto, CpuSleep::Always, CpuSleep::Never] {
            assert!(should_sleep(policy, true, true) && should_sleep(policy, false, true));
        }
        assert!(should_sleep(CpuSleep::Auto, false, false) && !should_sleep(CpuSleep::Auto, true, false));
        assert!(should_sleep(CpuSleep::Always, true, false) && !should_sleep(CpuSleep::Never, false, false));
    }

    #[test]
    fn only_nvapi_in_the_automatic_policy_follows_the_cpu_limit() {
        assert!(follows_cpu_bound(true, false, CpuSleep::Auto));
        for policy in [CpuSleep::Auto, CpuSleep::Always, CpuSleep::Never] {
            // Streamline needs its sleep on every frame, and no card clock.
            assert!(!follows_cpu_bound(true, true, policy));
            assert!(!follows_cpu_bound(false, false, policy));
        }
        assert!(!follows_cpu_bound(true, false, CpuSleep::Always));
        assert!(!follows_cpu_bound(true, false, CpuSleep::Never));
    }

    #[test]
    fn a_generator_asked_for_holds_the_sleep_before_its_first_present() {
        let none = Pacing::default();
        assert!(!none.holds());
        for pacing in [
            Pacing { fsr: true, ..none },
            Pacing { dlss: true, ..none },
            Pacing { xess: true, ..none },
            Pacing { generating: true, ..none },
            Pacing { limit: true, ..none },
        ] {
            assert!(pacing.holds());
            assert!(should_sleep(CpuSleep::Auto, true, pacing.holds()));
            assert!(should_sleep(CpuSleep::Never, true, pacing.holds()));
        }
    }

    /// A 25 ms frame with the card busy for `busy` percent of it.
    fn load(busy: u64) -> Load {
        Load { frame_us: 25_000, idle_us: 250 * (100 - busy), present_us: 400, ..Load::default() }
    }

    /// The frames until `state` changes, at most `most`.
    fn until(state: &mut CpuBound, load: Load, most: u32) -> Option<(u32, bool)> {
        (1..=most).find_map(|n| state.frame(load, false).map(|to| (n, to)))
    }

    #[test]
    fn cpu_bound_frames_drop_the_sleep_and_a_busy_card_returns_it() {
        let mut s = CpuBound::new();
        let (n, to) = until(&mut s, load(60), 40).unwrap();
        assert!(to && (CALM_FRAMES..CALM_FRAMES + WINDOW as u32).contains(&n));
        // Between the two thresholds it stays as it is.
        assert_eq!(until(&mut s, load(85), 1000), None);
        assert_eq!(until(&mut s, load(99), 1000).map(|(n, to)| (n <= WINDOW as u32, to)), Some((true, false)));
        assert_eq!(until(&mut s, load(85), 1000), None);
    }

    #[test]
    fn a_busy_card_keeps_the_sleep_with_no_wait_seen() {
        // A GPU-bound frame under the driver's sleep: nothing waits for it.
        let mut s = CpuBound::new();
        assert_eq!(until(&mut s, load(97), 2000), None);
        // The card's clock off or without its thread: no idle time at all.
        assert_eq!(until(&mut s, Load { idle_us: 0, ..load(50) }, 2000), None);
    }

    #[test]
    fn one_waiting_frame_returns_the_sleep_at_once_and_restarts_the_count() {
        let waits: [fn(&mut Load); 2] = [|l| l.gpu_wait_us = 2_000, |l| l.paced_us = 2_000];
        for wait in waits {
            let mut waited = load(50);
            wait(&mut waited);
            let mut s = CpuBound::new();
            assert!(until(&mut s, load(50), 40).is_some());
            assert_eq!(s.frame(waited, false), Some(false));
            // A wait every few frames never lets it go again.
            for _ in 0..200 {
                assert_eq!(until(&mut s, load(50), CALM_FRAMES - 1), None);
                assert_eq!(s.frame(waited, false), None);
            }
        }
    }

    #[test]
    fn presents_held_by_the_screen_keep_the_sleep() {
        let blocked = Load { present_us: 6_000, ..load(50) };
        let mut s = CpuBound::new();
        assert_eq!(until(&mut s, blocked, 1000), None);
        assert!(until(&mut s, load(50), 40).is_some());
        assert_eq!(until(&mut s, blocked, 10).map(|r| r.1), Some(false));
    }

    #[test]
    fn generation_or_a_limit_returns_the_sleep_without_a_penalty() {
        let mut s = CpuBound::new();
        assert!((0..1000).all(|_| s.frame(load(40), true).is_none()));
        assert_eq!(until(&mut s, load(40), 40), Some((CALM_FRAMES, true)));
        assert_eq!(s.frame(load(40), true), Some(false));
        assert_eq!(s.need, CALM_FRAMES);
    }

    #[test]
    fn a_scene_at_the_edge_of_both_limits_switches_ever_less() {
        // Idle under the sleep, busy without it: the worst case.
        let mut s = CpuBound::new();
        let mut switches = 0;
        for _ in 0..10_000 {
            let busy = if s.without.is_some() { 95 } else { 70 };
            switches += u32::from(s.frame(load(busy), false).is_some());
        }
        assert_eq!(s.need, CALM_MOST);
        assert!(switches < 60, "{switches}");
        // A long stretch clears it.
        assert!(until(&mut s, load(50), 2 * CALM_MOST).is_some() || s.without.is_some());
        until(&mut s, load(50), SHORT_STRETCH + 1);
        assert_eq!(s.need, CALM_FRAMES);
    }

    #[test]
    fn reapplying_an_active_mode_preserves_in_flight_frames() {
        let mut s = Script::run(&["sleep", "tick", "flip", "end", "post", "sleep"]);
        s.f.change(active_after(Mode::On as u8, true));
        for step in ["tick", "submit", "present_prepare", "present_call_begin", "present_call_end", "present_finish", "end"] {
            s.step(step);
        }
        assert!(s.has(1, Kind::PresentEnd));
        assert!(s.has(2, Kind::SimulationEnd));
        consistent(&s.marks, "updated limit");
    }

    #[test]
    fn fallback_applies_latest_request_and_keeps_streamline_promotion() {
        for mode in [Mode::Off, Mode::On, Mode::Boost] {
            let wanted = mode as u8;
            assert_eq!(effective(wanted, true, false, false), (Mode::Off as u8, true));
            assert_eq!(effective(wanted, true, true, false), (wanted, false));
            for force in [false, true] {
                assert_eq!(effective(wanted, false, force, false), (wanted, false));
                assert_eq!(effective(wanted, false, force, true), (wanted.max(Mode::On as u8), false));
            }
        }
    }

    /// Whether the update thread sleeps and the markers go after the mode
    /// is given: what [`give`] records for the backend's answer.
    fn runs(wanted: u8, reserved: bool, force: bool, dlss: bool, given: bool) -> bool {
        active_after(effective(wanted, reserved, force, dlss).0, given)
    }

    #[test]
    fn reflex_off_neither_sleeps_nor_marks_whatever_took_it() {
        let (off, on, boost) = (Mode::Off as u8, Mode::On as u8, Mode::Boost as u8);
        // Streamline (or NVAPI) took the mode: only on and boost leave
        // anything to do.
        assert!(!active_after(off, true));
        assert!(active_after(on, true));
        assert!(active_after(boost, true));
        // Refused: nothing, whatever was asked.
        for wanted in [off, on, boost] {
            assert!(!active_after(wanted, false));
        }
    }

    #[test]
    fn effective_off_stops_reflex_and_frame_generation_keeps_it() {
        let (off, on, boost) = (Mode::Off as u8, Mode::On as u8, Mode::Boost as u8);
        // Off from the start, before the first tick: no sleep, no markers.
        assert!(!runs(off, false, false, false, true));
        // Toggled at run time: on, off, boost, off.
        assert!(runs(on, false, false, false, true));
        assert!(!runs(off, false, false, false, true));
        assert!(runs(boost, false, false, false, true));
        assert!(!runs(off, false, false, false, true));
        // DLSS frame generation takes over with the mode off: promoted to
        // on, so its markers go; when it stops, off stops them again.
        assert!(runs(off, false, false, true, true));
        assert!(!runs(off, false, false, false, true));
        // XeSS frame generation reserves latency for XeLL: paused whatever
        // was asked, unless forced; back when it returns the reservation.
        for wanted in [off, on, boost] {
            assert!(!runs(wanted, true, false, false, true));
            assert!(!runs(wanted, true, false, true, true));
            assert_eq!(runs(wanted, true, true, false, true), wanted != off);
        }
        assert!(runs(on, false, false, false, true));
        // Refused by the backend: nothing in any case.
        for (wanted, dlss) in [(off, true), (on, false), (boost, true)] {
            assert!(!runs(wanted, false, false, dlss, false));
        }
    }

    /// The frame handoff of [`Frames`] driven step by step as the title's
    /// threads drive it, with the markers recorded by activation.
    #[derive(Default)]
    struct Script {
        f: Frames,
        last: u64,
        marks: Vec<(u64, u64, Kind)>,
        sleeping: Option<(u64, u64)>,
        presenting: u64,
    }

    impl Script {
        fn on() -> Self {
            let mut s = Script::default();
            s.f.change(true);
            s
        }

        fn step(&mut self, step: &str) {
            let activation = self.f.activation;
            let (marks, last) = (&mut self.marks, &mut self.last);
            let mut mark = |frame, kind| marks.push((activation, frame, kind));
            let mut number = || {
                *last += 1;
                *last
            };
            match step {
                // `tick_begin` before and after its sleep.
                "sleep" => self.sleeping = self.f.tick_activation().map(|a| (a, number())),
                "tick" => {
                    if let Some((a, frame)) = self.sleeping.take() {
                        self.f.tick_begun(a, frame, &mut mark);
                    }
                }
                "flip" => self.f.built(),
                "end" => self.f.tick_ended(&mut mark),
                "post" => self.f.posted(0, &mut number),
                "submit" => self.f.submit_begun(&mut number, &mut mark),
                "pace_wait" => self.f.submit_end_before_pace(&mut mark),
                "present_prepare" => self.presenting = self.f.present_prepare(&mut number, &mut mark),
                "present_call_begin" => self.f.present_call_begin(self.presenting, &mut mark),
                "present_call_end" => self.f.present_call_end(self.presenting, &mut mark),
                "present_finish" => {
                    let frame = std::mem::take(&mut self.presenting);
                    self.f.present_finish(frame, &mut mark);
                }
                "off" => self.f.change(false),
                "on" | "boost" => self.f.change(true),
                _ => unreachable!("{step}"),
            }
        }

        fn run(steps: &[&str]) -> Self {
            let mut s = Script::on();
            for step in steps {
                s.step(step);
            }
            s
        }

        fn has(&self, frame: u64, kind: Kind) -> bool {
            self.marks.iter().any(|&(_, f, k)| f == frame && k == kind)
        }
    }

    /// No end without its start in the same activation, no frame marked in
    /// two activations, no marker twice for a frame.
    fn consistent(marks: &[(u64, u64, Kind)], context: &str) {
        for (i, &(activation, frame, kind)) in marks.iter().enumerate() {
            let start = match kind {
                Kind::SimulationEnd => Some(Kind::SimulationStart),
                Kind::SubmitEnd => Some(Kind::SubmitStart),
                Kind::PresentEnd => Some(Kind::PresentStart),
                _ => None,
            };
            if let Some(start) = start {
                assert!(marks[..i].contains(&(activation, frame, start)), "{kind:?} {frame} without its start: {context}");
            }
            assert!(marks.iter().all(|&(a, f, _)| f != frame || a == activation), "{frame} in two activations: {context}");
            assert_eq!(marks.iter().filter(|m| m.1 == frame && m.2 == kind).count(), 1, "{kind:?} {frame}: {context}");
        }
    }

    /// Two frames as the title makes them: the second tick runs while the
    /// first frame is submitted.
    const TWO_FRAMES: [&str; 22] = [
        "sleep", "tick", "flip", "end", "post", "sleep", "tick", "submit", "flip", "end",
        "pace_wait", "pace_wait", "present_prepare", "post", "present_call_begin", "present_call_end", "present_finish",
        "submit", "present_prepare", "present_call_begin", "present_call_end", "present_finish",
    ];

    #[test]
    fn pacing_ends_submission_once_and_only_dxgi_marks_the_present() {
        for waits in 0..=2 {
            let mut s = Script::run(&["sleep", "tick", "flip", "end", "post", "submit"]);
            for _ in 0..waits {
                s.step("pace_wait");
                assert!(s.has(1, Kind::SubmitEnd));
                assert_eq!(s.f.paced, Some((1, true)));
            }
            s.step("present_prepare");
            assert_eq!(s.presenting, 1);
            assert_eq!(s.f.presenting, Some(1));
            assert!(s.has(1, Kind::SubmitEnd));
            assert!(!s.has(1, Kind::PresentStart));
            s.step("present_call_begin");
            s.step("present_call_begin");
            assert!(s.has(1, Kind::PresentStart));
            assert!(!s.has(1, Kind::PresentEnd));
            s.step("present_call_end");
            assert!(s.has(1, Kind::PresentEnd));
            assert_eq!(s.f.presenting, Some(1));
            s.step("present_finish");
            assert_eq!(s.f.presenting, None);
            consistent(&s.marks, "paced or uncapped");
        }
    }

    #[test]
    fn skipped_presents_do_not_leak_a_paced_frame_or_invent_dxgi_calls() {
        let mut s = Script::run(&["submit", "pace_wait", "submit", "present_prepare", "present_finish"]);
        assert!(s.has(2, Kind::SubmitEnd));
        assert!(!s.has(2, Kind::PresentStart) && !s.has(2, Kind::PresentEnd));
        assert_eq!(s.f.presenting, None);
        for step in ["submit", "pace_wait", "present_prepare", "present_call_begin", "present_finish"] {
            s.step(step);
        }
        assert!(s.has(3, Kind::PresentEnd));
        assert_eq!(s.f.present_marked, None);
        consistent(&s.marks, "aborted present");
    }

    #[test]
    fn frames_without_a_change_are_marked_from_tick_to_present() {
        let s = Script::run(&TWO_FRAMES);
        consistent(&s.marks, "no change");
        for frame in [1, 2] {
            for kind in [
                Kind::SimulationStart,
                Kind::SimulationEnd,
                Kind::SubmitStart,
                Kind::SubmitEnd,
                Kind::PresentStart,
                Kind::PresentEnd,
            ] {
                assert!(s.has(frame, kind), "{frame} {kind:?}");
            }
        }
    }

    #[test]
    fn a_post_delayed_across_off_and_on_carries_no_earlier_frame() {
        // The tick built frame 1; the render thread posts only after an off
        // and an on: its frame takes a new number, not 1.
        let mut s = Script::run(&["sleep", "tick", "flip", "end"]);
        s.step("off");
        s.step("on");
        s.step("post");
        assert_eq!(s.f.posted.iter().copied().collect::<Vec<_>>(), [(2, false)]);
        for step in ["submit", "present_prepare", "present_call_begin", "present_call_end", "present_finish"] {
            s.step(step);
        }
        assert!(!s.has(1, Kind::SubmitStart) && !s.has(1, Kind::PresentStart));
        consistent(&s.marks, "delayed post");
    }

    #[test]
    fn a_heap_flip_delayed_across_off_and_on_builds_nothing() {
        let mut s = Script::run(&["sleep", "tick"]);
        s.step("off");
        s.step("on");
        s.step("flip");
        assert_eq!(s.f.built, 0);
        s.step("end");
        assert!(!s.has(1, Kind::SimulationEnd));
        s.step("post");
        assert_eq!(s.f.posted.front(), Some(&(2, false)));
        consistent(&s.marks, "delayed flip");
    }

    #[test]
    fn a_tick_or_a_submission_across_off_and_on_marks_no_end() {
        // Slept in the earlier activation, begun after: no start at all.
        let mut s = Script::run(&["sleep"]);
        s.step("off");
        s.step("on");
        s.step("tick");
        s.step("end");
        assert!(s.marks.is_empty());
        // A submission begun before, presented after: the present takes a
        // number of its own; the earlier frame's present never ends.
        let mut s = Script::run(&["post", "submit"]);
        s.step("off");
        s.step("on");
        s.step("present_prepare");
        s.step("present_call_begin");
        assert_eq!(s.presenting, 2);
        s.step("present_call_end");
        s.step("present_finish");
        // Its submission began in no activation of its own: no end for it,
        // nor one for the earlier frame; its present is marked whole.
        assert!(!s.has(1, Kind::SubmitEnd) && !s.has(2, Kind::SubmitEnd));
        assert!(s.has(2, Kind::PresentStart) && s.has(2, Kind::PresentEnd));
        consistent(&s.marks, "mid-submit");
        // A present with no origin event at all marks its present only.
        let s = Script::run(&["present_prepare", "present_call_begin", "present_call_end", "present_finish"]);
        assert_eq!(s.marks, [(1, 1, Kind::PresentStart), (1, 1, Kind::PresentEnd)]);
        let mut s = Script::run(&["post", "submit", "present_prepare", "present_call_begin"]);
        s.step("off");
        s.step("on");
        s.step("present_call_end");
        s.step("present_finish");
        assert!(!s.has(1, Kind::PresentEnd));
        consistent(&s.marks, "mid-present");
        // Off alone: nothing more is marked until on.
        let mut s = Script::run(&["sleep", "tick", "flip"]);
        let before = s.marks.len();
        s.step("off");
        for step in ["end", "post", "submit", "present_prepare", "present_call_begin", "present_call_end", "present_finish", "sleep", "tick"] {
            s.step(step);
        }
        assert_eq!(s.marks.len(), before);
    }

    #[test]
    fn mode_changes_at_each_boundary_keep_markers_consistent() {
        for change in ["off", "on", "boost"] {
            for at in 0..=TWO_FRAMES.len() {
                let mut steps = TWO_FRAMES.to_vec();
                steps.insert(at, change);
                let s = Script::run(&steps);
                consistent(&s.marks, &format!("{change} at {at}"));
                if change != "off" {
                    assert!(s.has(1, Kind::PresentEnd) && s.has(2, Kind::PresentEnd));
                }
            }
        }
    }

    #[test]
    fn sequential_present_calls_for_one_frame_mark_only_the_first() {
        // FSR FG can present Generated(0) and then fall back to real_only on the
        // same frame; only the first title-thread DXGI Present may be marked.
        let s = Script::run(&[
            "sleep",
            "tick",
            "flip",
            "end",
            "post",
            "submit",
            "pace_wait",
            "present_prepare",
            "present_call_begin",
            "present_call_end",
            "present_call_begin",
            "present_call_end",
            "present_finish",
        ]);
        consistent(&s.marks, "sequential-present-calls");
        let starts = s.marks.iter().filter(|m| m.2 == Kind::PresentStart).count();
        let ends = s.marks.iter().filter(|m| m.2 == Kind::PresentEnd).count();
        assert_eq!((starts, ends), (1, 1));
    }

    #[test]
    fn any_off_and_on_anywhere_in_two_frames_leaves_consistent_markers() {
        for off in 0..=TWO_FRAMES.len() {
            for on in off..=TWO_FRAMES.len() {
                let mut steps: Vec<&str> = TWO_FRAMES.to_vec();
                steps.insert(on, "on");
                steps.insert(off, "off");
                let mut s = Script::on();
                for step in &steps {
                    s.step(step);
                }
                // And two whole frames after: re-enabled, they are marked
                // from tick to present.
                let after = s.last;
                for step in TWO_FRAMES {
                    s.step(step);
                }
                let context = format!("off at {off}, on at {on}");
                consistent(&s.marks, &context);
                assert!(s.has(after + 1, Kind::SimulationEnd), "{context}");
                assert!(s.has(after + 1, Kind::PresentEnd) || s.has(after + 2, Kind::PresentEnd), "{context}");
            }
        }
    }
}
