//! The LEDs of the PC follow the screen, through the SDK server of OpenRGB (127.0.0.1, port 6742):
//! the color of the album cover with the music screen (`leds_music`), colors of your own with the
//! gaming screen (`leds_gaming`), one color while the CPU or the GPU is too hot (`leds_hot`).
//!
//! OpenRGB stays in charge of the LEDs: when one of these begins, the effects that its Effects
//! plugin is running are paused and every LED fades to the color; when it ends, the same effects are
//! started again (or, if there were none, the modes and colors of before are put back). Which effects are
//! paused is also written to a small file, so that a program that was killed meanwhile starts
//! them again the next time.
//!
//! Everything runs on a thread of its own: a slow or missing OpenRGB never holds up the screen.
//! Nothing is saved to the devices.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::media::CoverArt;
use crate::music_screen::accent_from_rgb;
use crate::spectrum::Rgb;

/// The file with the paused effects, in the folder of the configuration file.
pub const PAUSED_FILE: &str = "trofeo_leds.paused";
pub const DEFAULT_PORT: u16 = 6742;

/// The newest protocol this client speaks (4 = OpenRGB 0.9: plugins and segments).
const PROTOCOL: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(3);
const FADE: Duration = Duration::from_millis(1200);
const FADE_STEP: Duration = Duration::from_millis(40);
/// How often to look whether OpenRGB is still there and nothing started an effect.
const CHECK: Duration = Duration::from_secs(5);
/// How long to keep looking for OpenRGB to start again the effects of a run that was killed.
const RECOVER: Duration = Duration::from_secs(120);

const REQUEST_COUNT: u32 = 0;
const REQUEST_CONTROLLER: u32 = 1;
const PROTOCOL_VERSION: u32 = 40;
const CLIENT_NAME: u32 = 50;
const LIST_UPDATED: u32 = 100;
const PLUGIN_LIST: u32 = 200;
const PLUGIN_SPECIFIC: u32 = 201;
const UPDATE_LEDS: u32 = 1050;
const SET_CUSTOM_MODE: u32 = 1100;
const UPDATE_MODE: u32 = 1101;
// Packets of the Effects plugin, inside PLUGIN_SPECIFIC.
const EFFECT_LIST: u32 = 0;
const EFFECT_START: u32 = 20;
const EFFECT_STOP: u32 = 21;

/// The color for the LEDs: they wash colors out, so the weaker channels are lowered; then the
/// brightness (0-100).
pub fn led_shade(c: Rgb, brightness: u32) -> Rgb {
    let f = |v: f32| (v * brightness.min(100) as f32 / 100.0).round() as u8;
    let [r, g, b] = deepen(c, 1.8);
    (f(r), f(g), f(b))
}

/// Lowers the channels weaker than the strongest one; greys stay as they are.
fn deepen(c: Rgb, depth: f32) -> [f32; 3] {
    let max = c.0.max(c.1).max(c.2).max(1) as f32;
    [c.0, c.1, c.2].map(|v| (v as f32 / max).powf(depth) * max)
}

/// How one kind of LEDs has to be driven to look like the others: a part of the name of the device
/// (small letters), how much of its red, green and blue to use (0-100 %) and how much to deepen
/// the weaker channels of a color (1 = not at all; LEDs that show them too bright need 2 or so, below 1 = lighter).
#[derive(Debug, Clone, PartialEq)]
pub struct Tune {
    device: String,
    rgb: [u32; 3],
    depth: f32,
}

/// `leds_tune = vengeance: 100/80/100, msi: 100/90/100/2.2`.
pub fn parse_tune(text: &str) -> Result<Vec<Tune>, String> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let wrong = || format!("leds_tune: '{part}' not valid (part of the name: red/green/blue, 0-100 each, and if needed /depth, 0.4-4)");
        let (device, rgb) = part.rsplit_once(':').ok_or_else(wrong)?;
        let device = device.trim().to_lowercase();
        let mut v: Vec<&str> = rgb.split('/').map(str::trim).collect();
        let depth = match v.len() {
            4 => v.pop().and_then(|d| d.parse::<f32>().ok()).filter(|d| (0.4..=4.0).contains(d)).ok_or_else(wrong)?,
            _ => 1.0,
        };
        let v: Vec<u32> = v.iter().map(|n| n.parse().ok().filter(|n| *n <= 100)).collect::<Option<_>>().ok_or_else(wrong)?;
        let rgb = v.try_into().map_err(|_| wrong())?;
        if device.is_empty() {
            return Err(wrong());
        }
        out.push(Tune { device, rgb, depth });
    }
    Ok(out)
}

/// The color for the device `name`: the first entry that fits counts.
fn tuned(c: Rgb, name: &str, tune: &[Tune]) -> Rgb {
    let name = name.to_lowercase();
    let Some(t) = tune.iter().find(|t| name.contains(&t.device)) else { return c };
    let [r, g, b] = deepen(c, t.depth);
    let f = |v: f32, p: u32| (v * p as f32 / 100.0).round() as u8;
    (f(r, t.rgb[0]), f(g, t.rgb[1]), f(b, t.rgb[2]))
}

/// A new track has no cover for a moment: how long the color of the one before stays.
const COVER_WAIT: Duration = Duration::from_secs(8);

/// Which color the LEDs should have: that of the cover on the music screen.
#[derive(Default)]
pub struct LedCover {
    last: Option<(Arc<CoverArt>, Rgb, Instant)>,
}

impl LedCover {
    /// `on` = the music screen is shown and `leds_music` is on.
    pub fn color(&mut self, on: bool, cover: Option<&Arc<CoverArt>>, brightness: u32) -> Option<Rgb> {
        match (cover, &mut self.last) {
            _ if !on => self.last = None,
            (Some(c), Some((old, _, seen))) if Arc::ptr_eq(c, old) => *seen = Instant::now(),
            (Some(c), _) => self.last = Some((c.clone(), accent_from_rgb(&c.rgb), Instant::now())),
            (None, Some((_, _, seen))) if seen.elapsed() > COVER_WAIT => self.last = None,
            (None, _) => {}
        }
        self.last.as_ref().map(|(_, c, _)| led_shade(*c, brightness))
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

// ---------------------------------------------------------------------------
// The protocol
// ---------------------------------------------------------------------------

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// Reads the fields of a packet, never past its end.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Cursor { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|e| *e <= self.data.len()).ok_or_else(|| bad("packet cut short"))?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn text(&mut self) -> io::Result<String> {
        let n = self.u16()? as usize;
        let raw = self.take(n)?;
        Ok(String::from_utf8_lossy(raw.split(|b| *b == 0).next().unwrap_or(&[])).into_owned())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Device {
    name: String,
    mode_index: u32,
    mode_name: String,
    /// The active mode as it came, to put it back.
    mode_raw: Vec<u8>,
    colors: Vec<Rgb>,
}

/// One controller, as the server describes it (`ver` = the protocol agreed on).
fn parse_controller(data: &[u8], ver: u32) -> io::Result<Device> {
    let mut c = Cursor::new(data);
    c.u32()?; // size
    c.u32()?; // type
    let name = c.text()?;
    if ver >= 1 {
        c.text()?; // vendor
    }
    for _ in 0..4 {
        c.text()?; // description, version, serial, location
    }
    let modes = c.u16()?;
    let mode_index = c.u32()?;
    let (mut mode_name, mut mode_raw) = (String::new(), Vec::new());
    for i in 0..modes as u32 {
        let start = c.pos;
        let n = c.text()?;
        // value, flags, speed min/max, (brightness min/max), colors min/max, speed, (brightness), direction, color mode
        c.take(4 * if ver >= 3 { 12 } else { 9 })?;
        let colors = c.u16()? as usize;
        c.take(4 * colors)?;
        if i == mode_index {
            mode_name = n;
            mode_raw = data[start..c.pos].to_vec();
        }
    }
    for _ in 0..c.u16()? {
        c.text()?;
        c.take(16)?; // type, min, max, count
        let matrix = c.u16()? as usize;
        c.take(matrix)?;
        if ver >= 4 {
            for _ in 0..c.u16()? {
                c.text()?;
                c.take(12)?; // type, start, count
            }
        }
    }
    for _ in 0..c.u16()? {
        c.text()?;
        c.u32()?;
    }
    let n = c.u16()? as usize;
    let colors = c.take(4 * n)?.chunks_exact(4).map(|p| (p[0], p[1], p[2])).collect();
    Ok(Device { name, mode_index, mode_name, mode_raw, colors })
}

/// The names and states of the effects of the plugin.
fn parse_effects(data: &[u8]) -> io::Result<Vec<(String, bool)>> {
    let mut c = Cursor::new(data);
    c.u32()?; // the packet type again
    c.u32()?; // size
    let n = c.u16()?;
    let mut out = Vec::new();
    for _ in 0..n {
        let name = c.text()?;
        c.text()?; // description
        out.push((name, c.u8()? != 0));
    }
    Ok(out)
}

fn parse_effects_plugin(data: &[u8]) -> io::Result<Option<u32>> {
    let mut c = Cursor::new(data);
    c.u32()?; // size
    for _ in 0..c.u16()? {
        let name = c.text()?;
        c.text()?;
        c.text()?;
        let index = c.u32()?;
        c.u32()?;
        if name.contains("Effects Plugin") {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn colors_packet(colors: &[Rgb]) -> Vec<u8> {
    let size = 6 + 4 * colors.len();
    let mut d = Vec::with_capacity(size);
    d.extend((size as u32).to_le_bytes());
    d.extend((colors.len() as u16).to_le_bytes());
    for c in colors {
        d.extend([c.0, c.1, c.2, 0]);
    }
    d
}

struct Client {
    stream: TcpStream,
    ver: u32,
    plugin: Option<u32>,
    /// The server said that its list of devices changed.
    stale: bool,
}

impl Client {
    fn connect(addr: SocketAddr) -> io::Result<Client> {
        let stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut c = Client { stream, ver: 0, plugin: None, stale: false };
        let server = c.ask(0, PROTOCOL_VERSION, &PROTOCOL.to_le_bytes())?;
        c.ver = Cursor::new(&server).u32()?.min(PROTOCOL);
        c.send(0, CLIENT_NAME, b"trofeo-lcd-rs\0")?;
        if c.ver >= 4 {
            let list = c.ask(0, PLUGIN_LIST, &[])?;
            c.plugin = parse_effects_plugin(&list)?;
        }
        Ok(c)
    }

    fn send(&mut self, device: u32, id: u32, data: &[u8]) -> io::Result<()> {
        let mut p = Vec::with_capacity(16 + data.len());
        p.extend(b"ORGB");
        p.extend(device.to_le_bytes());
        p.extend(id.to_le_bytes());
        p.extend((data.len() as u32).to_le_bytes());
        p.extend(data);
        self.stream.write_all(&p)
    }

    /// Sends a request and waits for its answer; what the server says on its own meanwhile is skipped.
    fn ask(&mut self, device: u32, id: u32, data: &[u8]) -> io::Result<Vec<u8>> {
        self.send(device, id, data)?;
        let until = Instant::now() + TIMEOUT;
        while Instant::now() < until {
            let mut head = [0u8; 16];
            self.stream.read_exact(&mut head)?;
            if &head[..4] != b"ORGB" {
                return Err(bad("not an OpenRGB packet"));
            }
            let mut h = Cursor::new(&head[4..]);
            let (_, got, size) = (h.u32()?, h.u32()?, h.u32()? as usize);
            if size > 16 * 1024 * 1024 {
                return Err(bad("packet too big"));
            }
            let mut body = vec![0u8; size];
            self.stream.read_exact(&mut body)?;
            if got == id {
                return Ok(body);
            }
            self.stale |= got == LIST_UPDATED;
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "no answer from OpenRGB"))
    }

    fn devices(&mut self) -> io::Result<Vec<Device>> {
        self.stale = false;
        let n = Cursor::new(&self.ask(0, REQUEST_COUNT, &[])?).u32()?;
        let ver = self.ver;
        (0..n.min(256)).map(|i| parse_controller(&self.ask(i, REQUEST_CONTROLLER, &ver.to_le_bytes())?, ver)).collect()
    }

    fn effects(&mut self) -> io::Result<Vec<(String, bool)>> {
        match self.plugin {
            Some(p) => parse_effects(&self.ask(p, PLUGIN_SPECIFIC, &EFFECT_LIST.to_le_bytes())?),
            None => Ok(Vec::new()),
        }
    }

    fn set_effect(&mut self, name: &str, on: bool) -> io::Result<()> {
        let Some(p) = self.plugin else { return Ok(()) };
        let mut d = Vec::new();
        d.extend(if on { EFFECT_START } else { EFFECT_STOP }.to_le_bytes());
        d.extend((name.len() as u16 + 1).to_le_bytes());
        d.extend(name.as_bytes());
        d.push(0);
        self.send(p, PLUGIN_SPECIFIC, &d)
    }

    /// Stops the effects that run; returns their names.
    fn pause_effects(&mut self) -> io::Result<Vec<String>> {
        let running: Vec<String> = self.effects()?.into_iter().filter(|e| e.1).map(|e| e.0).collect();
        for name in &running {
            self.set_effect(name, false)?;
        }
        Ok(running)
    }

    /// Starts the effects of `names` that are there and stand still.
    fn resume_effects(&mut self, names: &[String]) -> io::Result<()> {
        for (name, on) in self.effects()? {
            if !on && names.contains(&name) {
                self.set_effect(&name, true)?;
            }
        }
        // an answer: what was sent has been read
        self.ask(0, REQUEST_COUNT, &[]).map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// The thread
// ---------------------------------------------------------------------------

/// After how many LEDs the colors of a look begin again (a fan has 8-16).
const LOOK_LEDS: f32 = 12.0;

/// How often moving colors take a step.
const FLOW_STEP: Duration = Duration::from_millis(50);

/// How far along colors that go round in `turn` seconds are, 0-1 (0 = they stand still).
fn turned(turn: u32, since: Instant) -> f32 {
    if turn == 0 { 0.0 } else { (since.elapsed().as_secs_f64() / turn as f64).fract() as f32 }
}

/// The color of LED `i` with the colors of `look` one after the other, flowing into each other;
/// `shift` (0-1) moves them along by that part of a turn.
fn look_at(look: &[Rgb], i: usize, shift: f32) -> Rgb {
    if look.len() < 2 {
        return look.first().copied().unwrap_or((0, 0, 0));
    }
    let p = (i as f32 / LOOK_LEDS - shift).rem_euclid(1.0) * look.len() as f32;
    let k = p as usize % look.len();
    mix(look[k], look[(k + 1) % look.len()], p.fract())
}

#[derive(Default)]
struct Wish {
    /// The colors wanted; none = OpenRGB does as it likes.
    look: Vec<Rgb>,
    /// Seconds several colors take to go round along the LEDs (0 = they stand still).
    turn: u32,
    tune: Vec<Tune>,
    stop: bool,
}

type Shared = Arc<(Mutex<Wish>, Condvar)>;

/// The link to the LEDs. Dropping it gives them back to OpenRGB (waits a moment for that).
pub struct LedLink {
    shared: Shared,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LedLink {
    /// `dir`: where the file with the paused effects goes.
    pub fn start(addr: SocketAddr, dir: Option<&Path>) -> io::Result<LedLink> {
        let shared: Shared = Default::default();
        let theirs = shared.clone();
        let file = dir.map(|d| d.join(PAUSED_FILE));
        let thread = std::thread::Builder::new().name("leds".into()).spawn(move || Worker::new(addr, file).run(&theirs))?;
        Ok(LedLink { shared, thread: Some(thread) })
    }

    /// The colors wanted now (one for all the LEDs, or several along them; none = OpenRGB does as it
    /// likes), the seconds several of them take to go round (0 = still) and the corrections of the
    /// devices.
    pub fn set(&self, look: &[Rgb], turn: u32, tune: &[Tune]) {
        if let Ok(mut w) = self.shared.0.lock() {
            if w.look != look || w.turn != turn || w.tune != tune {
                w.look = look.to_vec();
                w.turn = turn;
                w.tune = tune.to_vec();
                self.shared.1.notify_all();
            }
        }
    }
}

impl Drop for LedLink {
    fn drop(&mut self) {
        if let Ok(mut w) = self.shared.0.lock() {
            w.stop = true;
            self.shared.1.notify_all();
        }
        let until = Instant::now() + Duration::from_secs(2);
        if let Some(t) = self.thread.take() {
            while !t.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// The LEDs while they are ours.
struct Held {
    client: Client,
    /// As they were, to put them back if no effect was running.
    before: Vec<Device>,
    /// What the LEDs show now.
    now: Vec<Vec<Rgb>>,
    checked: Instant,
}

struct Worker {
    addr: SocketAddr,
    file: Option<PathBuf>,
    /// The effects to start again.
    paused: Vec<String>,
    held: Option<Held>,
    retry_at: Instant,
    recover_until: Instant,
}

impl Worker {
    fn new(addr: SocketAddr, file: Option<PathBuf>) -> Worker {
        let paused = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let paused = paused.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
        Worker { addr, file, paused, held: None, retry_at: Instant::now(), recover_until: Instant::now() + RECOVER }
    }

    fn remember(&mut self, more: Vec<String>) {
        for n in more {
            if !self.paused.contains(&n) {
                self.paused.push(n);
            }
        }
        if let Some(f) = self.file.as_ref().filter(|_| !self.paused.is_empty()) {
            let _ = std::fs::write(f, self.paused.join("\n"));
        }
    }

    fn forget(&mut self) {
        self.paused.clear();
        if let Some(f) = &self.file {
            let _ = std::fs::remove_file(f);
        }
    }

    fn run(mut self, shared: &Shared) {
        let mut target: Vec<Rgb> = Vec::new();
        let mut tune: Vec<Tune> = Vec::new();
        let mut turn = 0;
        let started = Instant::now();
        // (the colors at the start of the fade, when it started)
        let mut fade: Option<(Vec<Vec<Rgb>>, Instant)> = None;
        loop {
            let moving = turn > 0 && target.len() > 1 && self.held.is_some();
            let wait = if fade.is_some() { FADE_STEP } else if moving { FLOW_STEP } else { Duration::from_millis(500) };
            let (look, new_turn, new_tune, stop) = {
                let Ok(w) = shared.0.lock() else { return };
                let same = w.look == target && w.turn == turn && w.tune == tune && !w.stop;
                let w = if same { shared.1.wait_timeout(w, wait).map(|r| r.0) } else { Ok(w) };
                let Ok(w) = w else { return };
                (w.look.clone(), w.turn, w.tune.clone(), w.stop)
            };
            let retuned = new_tune != tune || (new_turn != turn && look.len() > 1);
            (tune, turn) = (new_tune, new_turn);
            if stop {
                self.release();
                return;
            }
            if look.is_empty() {
                target.clear();
                fade = None;
                self.release();
                continue;
            }
            if self.held.is_none() {
                if Instant::now() < self.retry_at {
                    target = look; // wait, do not spin
                    continue;
                }
                if self.take().is_err() {
                    self.held = None;
                    self.retry_at = Instant::now() + CHECK;
                    target = look;
                    continue;
                }
                target.clear();
            }
            if target != look || retuned {
                target = look;
                fade = self.held.as_ref().map(|h| (h.now.clone(), Instant::now()));
            }
            let shift = turned(turn, started);
            let result = match &fade {
                Some((from, since)) => {
                    let t = (since.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0);
                    let to = self.targets(&target, shift, &tune);
                    let frame = from.iter().zip(to).map(|(d, to)| d.iter().zip(to).map(|(c, to)| mix(*c, to, t)).collect()).collect();
                    let r = self.show(frame);
                    if t >= 1.0 {
                        fade = None;
                    }
                    r
                }
                None => {
                    let r = self.check(&target, shift, &tune);
                    if r.is_ok() && turn > 0 && target.len() > 1 {
                        self.show(self.targets(&target, shift, &tune))
                    } else {
                        r
                    }
                }
            };
            if result.is_err() {
                // OpenRGB was closed: try again later
                self.held = None;
                fade = None;
                self.retry_at = Instant::now() + CHECK;
            }
        }
    }

    /// Pauses the effects and gets the LEDs ready for our colors.
    fn take(&mut self) -> io::Result<()> {
        let mut client = Client::connect(self.addr)?;
        let running = client.pause_effects()?;
        if !running.is_empty() {
            self.remember(running);
            // the last picture of the effect is on its way to the LEDs
            std::thread::sleep(Duration::from_millis(150));
        }
        let before = client.devices()?;
        for (i, d) in before.iter().enumerate() {
            if !d.mode_name.eq_ignore_ascii_case("direct") && !d.colors.is_empty() {
                client.send(i as u32, SET_CUSTOM_MODE, &[])?;
            }
        }
        let now = before.iter().map(|d| d.colors.clone()).collect();
        self.held = Some(Held { client, before, now, checked: Instant::now() });
        Ok(())
    }

    /// The colors of each device.
    fn targets(&self, look: &[Rgb], shift: f32, tune: &[Tune]) -> Vec<Vec<Rgb>> {
        let device = |d: &Device| (0..d.colors.len()).map(|i| tuned(look_at(look, i, shift), &d.name, tune)).collect();
        self.held.iter().flat_map(|h| &h.before).map(device).collect()
    }

    fn show(&mut self, frame: Vec<Vec<Rgb>>) -> io::Result<()> {
        let Some(h) = &mut self.held else { return Ok(()) };
        for (i, colors) in frame.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
            h.client.send(i as u32, UPDATE_LEDS, &colors_packet(colors))?;
        }
        h.now = frame;
        Ok(())
    }

    /// Now and then: is OpenRGB there, are the devices the same, did an effect start (a profile
    /// loaded after a suspension does that)?
    fn check(&mut self, look: &[Rgb], shift: f32, tune: &[Tune]) -> io::Result<()> {
        let Some(h) = &mut self.held else { return Ok(()) };
        if h.checked.elapsed() < CHECK {
            return Ok(());
        }
        h.checked = Instant::now();
        let running = h.client.pause_effects()?;
        h.client.ask(0, REQUEST_COUNT, &[])?;
        if running.is_empty() && !h.client.stale {
            return Ok(());
        }
        if h.client.stale {
            // the numbers of the devices may have moved
            return Err(bad("the devices changed"));
        }
        self.remember(running);
        std::thread::sleep(Duration::from_millis(150));
        let frame = self.targets(look, shift, tune);
        self.show(frame)
    }

    /// Gives the LEDs back to OpenRGB.
    fn release(&mut self) {
        if let Some(mut h) = self.held.take() {
            let done = if self.paused.is_empty() { put_back(&mut h) } else { h.client.resume_effects(&self.paused) };
            if done.is_ok() {
                self.forget();
                return;
            }
        }
        // The effects of a run that was killed, or of a connection that was lost.
        if self.paused.is_empty() || Instant::now() < self.retry_at {
            return;
        }
        let paused = self.paused.clone();
        match Client::connect(self.addr).and_then(|mut c| c.resume_effects(&paused)) {
            Ok(()) => self.forget(),
            Err(_) if Instant::now() > self.recover_until => self.forget(),
            Err(_) => self.retry_at = Instant::now() + CHECK,
        }
    }
}

/// The modes and the colors of before.
fn put_back(h: &mut Held) -> io::Result<()> {
    for (i, d) in h.before.iter().enumerate().filter(|(_, d)| !d.colors.is_empty()) {
        if !d.mode_name.eq_ignore_ascii_case("direct") {
            let mut p = ((8 + d.mode_raw.len()) as u32).to_le_bytes().to_vec();
            p.extend(d.mode_index.to_le_bytes());
            p.extend(&d.mode_raw);
            h.client.send(i as u32, UPDATE_MODE, &p)?;
        }
        h.client.send(i as u32, UPDATE_LEDS, &colors_packet(&d.colors))?;
    }
    h.client.ask(0, REQUEST_COUNT, &[]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn text(s: &str) -> Vec<u8> {
        let mut d = (s.len() as u16 + 1).to_le_bytes().to_vec();
        d.extend(s.as_bytes());
        d.push(0);
        d
    }

    fn controller(name: &str, mode: &str, colors: &[Rgb]) -> Vec<u8> {
        let mut d = vec![0; 8];
        for s in [name, "vendor", "description", "1.0", "", "place"] {
            d.extend(text(s));
        }
        d.extend(2u16.to_le_bytes());
        d.extend(1u32.to_le_bytes());
        for m in ["Off", mode] {
            d.extend(text(m));
            d.extend([7u8; 48]);
            d.extend(1u16.to_le_bytes());
            d.extend([9u8; 4]);
        }
        d.extend(1u16.to_le_bytes()); // a zone with a matrix and a segment
        d.extend(text("zone"));
        d.extend([0u8; 16]);
        d.extend(12u16.to_le_bytes());
        d.extend([0u8; 12]);
        d.extend(1u16.to_le_bytes());
        d.extend(text("segment"));
        d.extend([0u8; 12]);
        d.extend((colors.len() as u16).to_le_bytes());
        for i in 0..colors.len() {
            d.extend(text(&format!("LED {i}")));
            d.extend([0u8; 4]);
        }
        d.extend((colors.len() as u16).to_le_bytes());
        for c in colors {
            d.extend([c.0, c.1, c.2, 0]);
        }
        d
    }

    #[test]
    fn a_controller_is_read_to_its_last_color() {
        let raw = controller("Fan", "Direct", &[(1, 0, 0), (2, 3, 4)]);
        let d = parse_controller(&raw, 4).unwrap();
        assert_eq!((d.name.as_str(), d.mode_name.as_str(), d.mode_index), ("Fan", "Direct", 1));
        assert_eq!(d.colors, [(1, 0, 0), (2, 3, 4)]);
        assert_eq!(d.mode_raw.len(), 2 + 7 + 48 + 2 + 4);
        for cut in 0..raw.len() {
            assert!(parse_controller(&raw[..cut], 4).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn the_shade_deepens_a_color_and_keeps_grey_grey() {
        assert_eq!(led_shade((230, 37, 31), 100), (230, 9, 6));
        assert_eq!(led_shade((200, 200, 200), 50), (100, 100, 100));
        assert_eq!(led_shade((0, 0, 0), 100), (0, 0, 0));
    }

    #[test]
    fn the_color_is_that_of_the_cover_and_survives_a_change_of_track() {
        let cover = |c: [u8; 3]| Arc::new(CoverArt { width: 8, height: 8, rgb: c.repeat(64) });
        let (red, blue) = (cover([200, 20, 20]), cover([20, 20, 200]));
        let mut l = LedCover::default();
        assert_eq!(l.color(true, None, 100), None); // no cover: OpenRGB keeps its effect
        let r = l.color(true, Some(&red), 100).unwrap();
        assert!(r.0 > 200 && r.1 < 40 && r.2 < 40, "{r:?}");
        assert_eq!(l.color(true, None, 100), Some(r)); // the next cover is on its way
        let b = l.color(true, Some(&blue), 100).unwrap();
        assert!(b.2 > 200 && b.0 < 40, "{b:?}");
        assert!(l.color(true, Some(&blue), 50).unwrap().2 < b.2);
        assert_eq!(l.color(false, Some(&blue), 100), None);
        assert_eq!(l.color(true, None, 100), None);
    }

    #[test]
    fn each_device_has_its_own_correction() {
        let t = parse_tune(" Vengeance : 100/80/100, MSI MAG: 90/70/60,, ").unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(tuned((230, 131, 54), "Corsair Vengeance RGB Pro DDR4", &t), (230, 105, 54));
        assert_eq!(tuned((230, 131, 54), "MSI MAG B660M", &t), (207, 92, 32));
        assert_eq!(tuned((230, 131, 54), "Corsair iCUE Link System Hub", &t), (230, 131, 54));
        let t = parse_tune("msi: 100/100/50/2").unwrap();
        assert_eq!(tuned((230, 131, 54), "MSI MAG B660M", &t), (230, 75, 6));
        assert_eq!(tuned((200, 200, 200), "MSI MAG B660M", &t), (200, 200, 100));
        assert_eq!(tuned((0, 0, 0), "MSI MAG B660M", &t), (0, 0, 0));
        assert_eq!(tuned((230, 131, 54), "G502", &parse_tune("g502: 100/100/100/0.8").unwrap()), (230, 147, 72));
        assert!(parse_tune("").unwrap().is_empty());
        for bad in ["ram", "ram: 1/2", "ram: 1/2/3/0.3", "ram: 1/2/3/9", "ram: 1/2/3/2/2", "ram: 1/2/101", "ram: a/b/c", ": 1/2/3"] {
            assert!(parse_tune(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn several_colors_flow_along_the_leds() {
        let (a, b) = ((200, 0, 0), (0, 0, 200));
        let still = |look: &[Rgb], i| look_at(look, i, 0.0);
        assert_eq!(still(&[a], 7), a);
        assert_eq!((still(&[a, b], 0), still(&[a, b], 6), still(&[a, b], 12)), (a, b, a));
        assert_eq!((still(&[a, b], 3), still(&[a, b], 9)), ((100, 0, 100), (100, 0, 100)));
        // half a turn later the colors have changed places, after a whole one they are back
        assert_eq!((look_at(&[a, b], 0, 0.5), look_at(&[a, b], 6, 0.5), look_at(&[a, b], 0, 1.0)), (b, a, a));
        assert_eq!(look_at(&[a], 3, 0.4), a);
        let (addr, state) = fake_server(true, "Direct");
        let link = LedLink::start(addr, None).unwrap();
        link.set(&[a, b], 0, &[]);
        let want: Vec<Rgb> = (0..3).map(|i| still(&[a, b], i)).collect();
        wait(&state, "both colors", |f| f.leds == want);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(state.lock().unwrap().leds, want, "they stand still");
        // going round in a second, the first LED gets to be both
        link.set(&[a, b], 1, &[]);
        wait(&state, "mostly blue", |f| f.leds[0].2 > 180);
        wait(&state, "mostly red", |f| f.leds[0].0 > 180);
        wait(&state, "mostly blue again", |f| f.leds[0].2 > 180);
        link.set(&[(255, 0, 0)], 0, &[]); // too hot
        wait(&state, "one color", |f| f.leds == [(255, 0, 0); 3]);
        link.set(&[], 0, &[]);
        wait(&state, "the effect again", |f| f.effect_on);
    }

    #[test]
    fn a_new_correction_is_shown_at_once() {
        let (addr, state) = fake_server(true, "Direct");
        let link = LedLink::start(addr, None).unwrap();
        link.set(&[(200, 100, 0)], 0, &[]);
        wait(&state, "the color", |f| f.leds == [(200, 100, 0); 3]);
        link.set(&[(200, 100, 0)], 0, &parse_tune("fan: 100/50/100").unwrap());
        wait(&state, "the corrected color", |f| f.leds == [(200, 50, 0); 3]);
        drop(link);
        assert!(state.lock().unwrap().effect_on);
    }

    #[derive(Default)]
    struct Fake {
        effect_on: bool,
        /// What happened: "stop", "start", "mode N", "custom N", or the last color of a device.
        log: Vec<String>,
        leds: Vec<Rgb>,
    }

    /// A small OpenRGB with one device; `effect` = with the plugin and an effect that runs.
    fn fake_server(effect: bool, mode: &'static str) -> (SocketAddr, Arc<Mutex<Fake>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(Fake { effect_on: effect, log: vec![], leds: vec![(10, 20, 30); 3] }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let (mut s, state) = (s.unwrap(), shared.clone());
                std::thread::spawn(move || loop {
                    let mut h = [0u8; 16];
                    if s.read_exact(&mut h).is_err() {
                        return;
                    }
                    let n = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap());
                    let (id, mut body) = (n(8), vec![0u8; n(12) as usize]);
                    s.read_exact(&mut body).unwrap();
                    let mut f = state.lock().unwrap();
                    let answer = match id {
                        PROTOCOL_VERSION => Some(6u32.to_le_bytes().to_vec()),
                        REQUEST_COUNT => Some(1u32.to_le_bytes().to_vec()),
                        REQUEST_CONTROLLER => Some(controller("Fan", mode, &f.leds)),
                        PLUGIN_LIST => {
                            let mut d = vec![0; 4];
                            d.extend((effect as u16).to_le_bytes());
                            if effect {
                                d.extend([text("OpenRGB Effects Plugin"), text("x"), text("1.1")].concat());
                                d.extend([0u8; 8]);
                            }
                            Some(d)
                        }
                        PLUGIN_SPECIFIC => match u32::from_le_bytes(body[..4].try_into().unwrap()) {
                            EFFECT_LIST => {
                                let mut d = vec![0; 8];
                                d.extend(1u16.to_le_bytes());
                                d.extend([text("Gradient Wave"), text("two colors")].concat());
                                d.push(f.effect_on as u8);
                                Some(d)
                            }
                            what => {
                                assert_eq!(&body[4..], text("Gradient Wave"));
                                f.effect_on = what == EFFECT_START;
                                f.log.push(if what == EFFECT_START { "start" } else { "stop" }.into());
                                None
                            }
                        },
                        UPDATE_LEDS => {
                            assert!(!f.effect_on, "painted over a running effect");
                            f.leds = body[6..].chunks_exact(4).map(|c| (c[0], c[1], c[2])).collect();
                            None
                        }
                        SET_CUSTOM_MODE => {
                            f.log.push("custom".into());
                            None
                        }
                        UPDATE_MODE => {
                            f.log.push(format!("mode {}", body[4]));
                            None
                        }
                        _ => None,
                    };
                    if let Some(a) = answer {
                        // something the server says on its own comes first
                        for (id, a) in [(999, vec![1, 2, 3]), (id, a)] {
                            let mut p = b"ORGB".to_vec();
                            p.extend([0u8; 4]);
                            p.extend((id as u32).to_le_bytes());
                            p.extend((a.len() as u32).to_le_bytes());
                            p.extend(a);
                            s.write_all(&p).unwrap();
                        }
                    }
                });
            }
        });
        (addr, state)
    }

    fn wait(state: &Arc<Mutex<Fake>>, what: &str, ok: impl Fn(&Fake) -> bool) {
        let until = Instant::now() + Duration::from_secs(8);
        while !ok(&state.lock().unwrap()) {
            assert!(Instant::now() < until, "never happened: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trofeo-leds-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_effect_is_paused_for_the_color_and_started_again() {
        let (addr, state) = fake_server(true, "Direct");
        let dir = folder("effect");
        let link = LedLink::start(addr, Some(&dir)).unwrap();
        link.set(&[(200, 0, 0)], 0, &[]);
        wait(&state, "the color", |f| f.leds == [(200, 0, 0); 3]);
        assert_eq!(std::fs::read_to_string(dir.join(PAUSED_FILE)).unwrap(), "Gradient Wave");
        link.set(&[(0, 0, 200)], 0, &[]);
        wait(&state, "the next cover", |f| f.leds == [(0, 0, 200); 3]);
        link.set(&[], 0, &[]);
        wait(&state, "the effect again", |f| f.effect_on);
        assert_eq!(state.lock().unwrap().log, ["stop", "start"]);
        // closing the program gives the LEDs back, too
        link.set(&[(0, 200, 0)], 0, &[]);
        wait(&state, "the color again", |f| f.leds == [(0, 200, 0); 3]);
        drop(link);
        assert!(state.lock().unwrap().effect_on);
        assert!(!dir.join(PAUSED_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_effects_the_mode_and_the_colors_come_back() {
        let (addr, state) = fake_server(false, "Rainbow");
        let link = LedLink::start(addr, None).unwrap();
        link.set(&[(200, 0, 0)], 0, &[]);
        wait(&state, "the color", |f| f.leds == [(200, 0, 0); 3]);
        link.set(&[], 0, &[]);
        wait(&state, "the old colors", |f| f.leds == [(10, 20, 30); 3]);
        assert_eq!(state.lock().unwrap().log, ["custom", "mode 1"]);
    }

    #[test]
    fn a_run_that_was_killed_starts_its_effects_again() {
        let (addr, state) = fake_server(true, "Direct");
        state.lock().unwrap().effect_on = false;
        let dir = folder("killed");
        std::fs::write(dir.join(PAUSED_FILE), "Gradient Wave\n").unwrap();
        let link = LedLink::start(addr, Some(&dir)).unwrap();
        wait(&state, "the effect again", |f| f.effect_on);
        drop(link);
        assert!(!dir.join(PAUSED_FILE).exists());
        assert_eq!(state.lock().unwrap().log, ["start"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_openrgb_holds_nothing_up() {
        // a port nobody listens on
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let link = LedLink::start(addr, None).unwrap();
        link.set(&[(1, 2, 3)], 0, &[]);
        std::thread::sleep(Duration::from_millis(100));
        link.set(&[], 0, &[]);
    }
}
