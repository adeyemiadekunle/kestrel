//! Keys, pasted text and the mouse, for the full-screen interface.
//!
//! crossterm reads keys on Windows one by one and never says that text was pasted. A line break in
//! it was then an Enter: it sent the message, ran a `!command` or allowed what Kestrel had asked.
//! So this reads the console of Windows itself, and has it mark where pasted text begins and ends.

#[cfg(windows)]
pub(crate) use console::{has_text, poll, read, start, stop};
#[cfg(not(windows))]
pub(crate) use crossterm::event::{poll, read};

/// Reads what the user types up to Enter. Lines that come together were pasted, and are one message.
/// It keeps an empty first line, which tells it from a line that was typed. `None` at the end of
/// the input.
pub(crate) fn read_message() -> std::io::Result<Option<String>> {
    use std::io::{BufRead, IsTerminal};
    const TOGETHER: std::time::Duration = std::time::Duration::from_millis(50);
    #[cfg(unix)]
    use crate::process::line_ready as has_text;
    // Bytes, because pasted text that is not valid UTF-8 should not end the session.
    let mut raw = Vec::new();
    // Locked only while reading, because questions during a turn read answers too.
    while std::io::stdin().lock().read_until(b'\n', &mut raw)? > 0 {
        if !(std::io::stdin().is_terminal() && has_text(TOGETHER)) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw);
    Ok((!raw.is_empty()).then(|| {
        let text = text.trim_end().trim_start_matches([' ', '\t']);
        text.replace("\r\n", "\n")
    }))
}

#[cfg(any(windows, test))]
mod decode {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind::*};
    use std::time::{Duration, Instant};

    const SHIFT: u32 = 0x10;
    const CTRL: u32 = 0x08 | 0x04;
    const ALT: u32 = 0x02 | 0x01;
    const CAPS_LOCK: u32 = 0x80;
    const ENHANCED: u32 = 0x100;
    const ALT_KEY: u16 = 0x12;

    /// The rest of a sequence comes at once, unless the key was only Esc.
    pub(super) const PAUSE: Duration = Duration::from_millis(25);
    /// Longer than any part of a paste takes.
    const LOST: Duration = Duration::from_secs(1);

    /// A key as Windows reports it.
    #[derive(Clone, Copy, Debug)]
    pub(super) struct Key {
        pub down: bool,
        pub times: u16,
        /// 0 for text that no key stands for, such as pasted text.
        pub code: u16,
        pub unit: u16,
        pub state: u32,
    }

    /// Something that happened, and whether it can be from a paste that nothing marks.
    struct Seen {
        event: Event,
        is_loose: bool,
    }

    #[derive(Default)]
    pub(super) struct Decoder {
        /// Sequences that are not complete. In the second are those that come as single keys.
        open: [String; 2],
        paste: Option<String>,
        halves: [Option<u16>; 2],
        seen: Vec<Seen>,
        last: Option<Instant>,
    }

    impl Decoder {
        pub(super) fn key(&mut self, key: Key) {
            self.last = Some(Instant::now());
            self.key_at(key, 0);
        }

        fn key_at(&mut self, key: Key, depth: usize) {
            if key.code != 0 {
                self.pressed(key, depth);
            } else if key.down {
                if let Some(c) = self.whole(key.unit, depth) {
                    self.text(c, depth);
                }
            }
        }

        pub(super) fn event(&mut self, event: Event) {
            let is_loose = false;
            self.seen.push(Seen { event, is_loose });
        }

        /// Whether more is about to come that belongs to what came.
        pub(super) fn expects_more(&self) -> bool {
            let loose = self.seen.iter().filter(|seen| seen.is_loose).count();
            loose > 1 || self.open.iter().any(|open| !open.is_empty())
        }

        /// What has happened, once nothing more is there to read. After a time in which nobody
        /// looked, a last key and Enter can be there together, although they were typed.
        pub(super) fn take(&mut self, was_away: bool) -> Vec<Event> {
            let quiet = self.last.map_or(LOST, |last| last.elapsed());
            for depth in 0..2 {
                if self.open[depth] == "\x1b" && quiet >= PAUSE {
                    self.press(KeyCode::Esc, KeyModifiers::NONE);
                    self.open[depth].clear();
                } else if quiet >= LOST {
                    self.open[depth].clear();
                }
            }
            if quiet >= LOST {
                self.end_paste();
            }
            let seen = std::mem::take(&mut self.seen);
            let is = |seen: &Seen, wanted: fn(KeyCode) -> bool| {
                seen.is_loose && matches!(&seen.event, Event::Key(key) if wanted(key.code))
            };
            // Nobody types so fast: it is from a terminal that does not mark what is pasted.
            let is_pasted = seen.iter().any(|s| is(s, |code| code == KeyCode::Enter))
                && seen
                    .iter()
                    .any(|s| is(s, |code| matches!(code, KeyCode::Char(_))));
            let is_typed = was_away
                && seen.len() <= 3
                && seen[..seen.len().saturating_sub(1)]
                    .iter()
                    .all(|s| is(s, |code| matches!(code, KeyCode::Char(_))));
            let is_pasted = is_pasted && !is_typed;
            let mut events = Vec::new();
            let mut pasted = String::new();
            for Seen { event, is_loose } in seen {
                let c = match &event {
                    Event::Key(key) if is_loose && is_pasted => match key.code {
                        KeyCode::Char(c) => Some(c),
                        KeyCode::Enter => Some('\n'),
                        KeyCode::Tab => Some('\t'),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(c) = c {
                    pasted.push(c);
                    continue;
                }
                if !pasted.is_empty() {
                    events.push(Event::Paste(std::mem::take(&mut pasted)));
                }
                events.push(event);
            }
            if !pasted.is_empty() {
                events.push(Event::Paste(pasted));
            }
            events
        }

        /// Characters such as emoji come in two halves.
        fn whole(&mut self, unit: u16, depth: usize) -> Option<char> {
            if (0xD800..0xDC00).contains(&unit) {
                self.halves[depth] = Some(unit);
                return None;
            }
            let units = self.halves[depth].take().into_iter().chain([unit]);
            char::decode_utf16(units).last()?.ok()
        }

        fn end_paste(&mut self) {
            if let Some(text) = self.paste.take().filter(|text| !text.is_empty()) {
                self.event(Event::Paste(text));
            }
        }

        fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) {
            self.seen.push(Seen {
                event: Event::Key(KeyEvent::new(code, modifiers)),
                is_loose: (modifiers - KeyModifiers::SHIFT).is_empty(),
            });
        }

        fn pressed(&mut self, key: Key, depth: usize) {
            // An Alt code, such as Alt+0233, is there once Alt is let go.
            let is_alt_code = key.code == ALT_KEY && !key.down && key.unit != 0;
            if !key.down && !is_alt_code {
                return;
            }
            let c = match key.unit {
                0 => None,
                unit => self.whole(unit, depth),
            };
            if let Some(text) = &mut self.paste {
                text.extend(c);
                return;
            }
            let has = |bits: u32| key.state & bits != 0;
            let mut modifiers = KeyModifiers::NONE;
            modifiers.set(KeyModifiers::SHIFT, has(SHIFT));
            modifiers.set(KeyModifiers::CONTROL, has(CTRL));
            modifiers.set(KeyModifiers::ALT, has(ALT));
            // The number pad, while it writes an Alt code. Without Num Lock, its keys are arrows.
            let on_pad = matches!(key.code, 0x60..=0x69)
                || matches!(key.code, 0x0C | 0x21..=0x28 | 0x2D) && !has(ENHANCED);
            if on_pad && modifiers == KeyModifiers::ALT {
                return;
            }
            let code = match (key.code, c) {
                (ALT_KEY, Some(c)) => {
                    modifiers = KeyModifiers::NONE;
                    KeyCode::Char(c)
                }
                (0x08, _) => KeyCode::Backspace,
                (0x09, _) if has(SHIFT) => KeyCode::BackTab,
                (0x09, _) => KeyCode::Tab,
                (0x0D, _) => KeyCode::Enter,
                (0x1B, _) => KeyCode::Esc,
                (0x21, _) => KeyCode::PageUp,
                (0x22, _) => KeyCode::PageDown,
                (0x23, _) => KeyCode::End,
                (0x24, _) => KeyCode::Home,
                (0x25, _) => KeyCode::Left,
                (0x26, _) => KeyCode::Up,
                (0x27, _) => KeyCode::Right,
                (0x28, _) => KeyCode::Down,
                (0x2D, _) => KeyCode::Insert,
                (0x2E, _) => KeyCode::Delete,
                (n @ 0x70..=0x87, _) => KeyCode::F((n - 0x6F) as u8),
                (_, Some(c)) if !c.is_control() => KeyCode::Char(c),
                // With Ctrl, it has no character, or a control character.
                (n @ (0x30..=0x39 | 0x41..=0x5A), _) if has(CTRL | ALT) => {
                    let c = char::from(n as u8);
                    let is_upper = has(SHIFT) != has(CAPS_LOCK);
                    KeyCode::Char(if is_upper { c } else { c.to_ascii_lowercase() })
                }
                _ => return,
            };
            for _ in 0..key.times.clamp(1, 100) {
                self.press(code, modifiers);
            }
        }

        /// Text that comes without a key: what is pasted, or what a terminal sends for a key.
        fn text(&mut self, c: char, depth: usize) {
            let open = &mut self.open[depth];
            if open.is_empty() && c != '\x1b' {
                self.plain(c);
                return;
            }
            open.push(c);
            let is_complete = match open.as_bytes() {
                [_] => false,
                [_, b'['] | [_, b'O'] => false,
                [_, b'[', .., last] => (0x40..=0x7E).contains(last),
                _ => true,
            };
            if is_complete {
                let sequence = std::mem::take(open);
                self.sequence(&sequence[1..], depth);
            }
        }

        fn plain(&mut self, c: char) {
            if let Some(text) = &mut self.paste {
                text.push(c);
                return;
            }
            let (code, modifiers) = match c {
                '\r' => (KeyCode::Enter, KeyModifiers::NONE),
                '\t' => (KeyCode::Tab, KeyModifiers::NONE),
                '\x08' | '\x7f' => (KeyCode::Backspace, KeyModifiers::NONE),
                '\x01'..='\x1a' => {
                    let letter = char::from(c as u8 + b'a' - 1);
                    (KeyCode::Char(letter), KeyModifiers::CONTROL)
                }
                c if c.is_control() => return,
                c => (KeyCode::Char(c), KeyModifiers::NONE),
            };
            self.press(code, modifiers);
        }

        /// A sequence, without the Esc in front of it.
        fn sequence(&mut self, sequence: &str, depth: usize) {
            let last = sequence.chars().last().unwrap_or_default();
            let Some(inner) = sequence.strip_prefix('[') else {
                if last == '\x1b' {
                    self.press(KeyCode::Esc, KeyModifiers::NONE);
                    self.text(last, depth);
                } else if let Some(key) = sequence.strip_prefix('O') {
                    self.named_key(key, 0, KeyModifiers::NONE);
                } else if !last.is_control() {
                    self.press(KeyCode::Char(last), KeyModifiers::ALT);
                } else if last == '\r' {
                    self.press(KeyCode::Enter, KeyModifiers::ALT);
                }
                return;
            };
            let inner = &inner[..inner.len() - last.len_utf8()];
            let is_mouse = inner.starts_with('<');
            let numbers: Vec<u32> = inner
                .trim_start_matches('<')
                .split(';')
                .map(|n| n.parse().unwrap_or(0))
                .collect();
            let number = |at: usize| numbers.get(at).copied().unwrap_or(0);
            match (last, numbers[0]) {
                // The code of the key, its place, its character, whether it is down, the state of
                // Shift and the like, and how often.
                ('_', code) if depth == 0 => {
                    let key = Key {
                        down: number(3) != 0,
                        times: number(5) as u16,
                        code: code as u16,
                        unit: number(2) as u16,
                        state: number(4),
                    };
                    self.key_at(key, 1);
                }
                ('~', 200) => self.paste = Some(String::new()),
                ('~', 201) => self.end_paste(),
                _ if self.paste.is_some() => {}
                ('I', _) => self.event(Event::FocusGained),
                ('O', _) => self.event(Event::FocusLost),
                ('M', button) if is_mouse => {
                    let kind = match button & !0x1C {
                        64 => ScrollUp,
                        65 => ScrollDown,
                        _ => return,
                    };
                    self.event(Event::Mouse(MouseEvent {
                        kind,
                        column: number(1).saturating_sub(1) as u16,
                        row: number(2).saturating_sub(1) as u16,
                        modifiers: KeyModifiers::NONE,
                    }));
                }
                (_, first) => {
                    let held = number(1).saturating_sub(1);
                    let mut modifiers = KeyModifiers::NONE;
                    modifiers.set(KeyModifiers::SHIFT, held & 1 != 0);
                    modifiers.set(KeyModifiers::ALT, held & 2 != 0);
                    modifiers.set(KeyModifiers::CONTROL, held & 4 != 0);
                    self.named_key(&last.to_string(), first, modifiers);
                }
            }
        }

        fn named_key(&mut self, name: &str, number: u32, modifiers: KeyModifiers) {
            let code = match (name, number) {
                ("A", _) => KeyCode::Up,
                ("B", _) => KeyCode::Down,
                ("C", _) => KeyCode::Right,
                ("D", _) => KeyCode::Left,
                ("H", _) | ("~", 1 | 7) => KeyCode::Home,
                ("F", _) | ("~", 4 | 8) => KeyCode::End,
                ("Z", _) => KeyCode::BackTab,
                ("P" | "Q" | "R" | "S", _) => KeyCode::F(name.as_bytes()[0] - b'O'),
                ("~", 2) => KeyCode::Insert,
                ("~", 3) => KeyCode::Delete,
                ("~", 5) => KeyCode::PageUp,
                ("~", 6) => KeyCode::PageDown,
                ("~", n @ 11..=15) => KeyCode::F(n as u8 - 10),
                ("~", n @ 17..=21) => KeyCode::F(n as u8 - 11),
                ("~", n @ 23..=24) => KeyCode::F(n as u8 - 12),
                _ => return,
            };
            self.press(code, modifiers);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn typed(code: u16, c: char, state: u32) -> [Key; 2] {
            [true, false].map(|down| Key {
                down,
                times: 1,
                code,
                unit: c as u16,
                state,
            })
        }

        /// Text as it comes from a terminal, without keys.
        fn sent(text: &str) -> Vec<Key> {
            let units = text.encode_utf16();
            units
                .map(|unit| Key {
                    unit,
                    ..typed(0, ' ', 0)[0]
                })
                .collect()
        }

        /// As the console that comes with Windows 11 passes on what is not a key.
        fn wrapped(text: &str) -> Vec<Key> {
            let each = text.encode_utf16().map(|unit| match unit {
                13 => "\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_".to_string(),
                unit => format!("\x1b[0;0;{unit};1;0;1_"),
            });
            sent(&each.collect::<String>())
        }

        fn events(keys: impl IntoIterator<Item = Key>) -> Vec<Event> {
            let mut decoder = Decoder::default();
            keys.into_iter().for_each(|key| decoder.key(key));
            decoder.take(false)
        }

        fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
            Event::Key(KeyEvent::new(code, modifiers))
        }

        fn char(c: char) -> Event {
            key(KeyCode::Char(c), KeyModifiers::NONE)
        }

        #[test]
        fn what_is_pasted_stays_in_one_piece() {
            let text = "My notes:\r!rm -r build\r“é” € 👍🏽\r";
            let marked = format!("\x1b[200~{text}\x1b[201~");
            let pasted = [Event::Paste(text.into())];
            assert_eq!(events(sent(&marked)), pasted);
            assert_eq!(events(wrapped(&marked)), pasted);

            // An older console writes a sign that the keyboard does not have as an Alt code.
            let mut old = sent("\x1b[200~");
            old.extend(sent(
                "\x1b[18;56;0;1;2;1_\x1b[99;81;0;1;2;1_\x1b[99;81;0;0;2;1_",
            ));
            old.extend(sent("\x1b[18;56;8364;0;0;1_\x1b[201~"));
            assert_eq!(events(old), [Event::Paste("€".into())]);
        }

        #[test]
        fn a_paste_that_nothing_marks_is_no_enter_either() {
            let pasted = |text: &str| [Event::Paste(text.into())];
            assert_eq!(events(sent("\r1\r")), pasted("\n1\n"));
            let keys = [typed(0x0D, '\r', 0), typed(0x41, 'a', 0)].concat();
            assert_eq!(events(keys), pasted("\na"));
            let pressed = [key(KeyCode::Enter, KeyModifiers::NONE)];
            assert_eq!(events(typed(0x0D, '\r', 0)), pressed);

            // The last key of a message and Enter, both pressed while the screen was drawn.
            let take = |text: &str| {
                let mut decoder = Decoder::default();
                sent(text).into_iter().for_each(|key| decoder.key(key));
                decoder.take(true)
            };
            assert_eq!(take("y\r"), [&[char('y')], &pressed[..]].concat());
            assert_eq!(take("\r1\r"), pasted("\n1\n"));
            assert_eq!(take("notes\r"), pasted("notes\n"));
        }

        #[test]
        fn a_paste_comes_in_parts_and_may_lose_its_end() {
            let mut decoder = Decoder::default();
            let mut feed = |text: &str| {
                sent(text).into_iter().for_each(|key| decoder.key(key));
                decoder.take(false)
            };
            assert_eq!(feed("\x1b[200~one\r"), []);
            assert_eq!(feed("\rtwo\x1b[20"), []);
            assert_eq!(feed("1~"), [Event::Paste("one\r\rtwo".into())]);
            assert_eq!(feed("\x1b[200~lost"), []);
            decoder.last = Instant::now().checked_sub(LOST);
            assert_eq!(decoder.take(false), [Event::Paste("lost".into())]);
        }

        #[test]
        fn alt_codes_and_other_signs_are_typed() {
            let mut keys = vec![typed(ALT_KEY, '\0', 2)[0]];
            for digit in [0x60, 0x62, 0x63, 0x63, 0x23] {
                keys.extend(typed(digit, '\0', 2));
            }
            keys.push(typed(ALT_KEY, 'é', 0)[1]);
            assert_eq!(events(keys), [char('é')]);
            let at = events(typed(0x51, '@', 0x09));
            assert_eq!(
                at,
                [key(
                    KeyCode::Char('@'),
                    KeyModifiers::CONTROL | KeyModifiers::ALT
                )]
            );
            assert_eq!(events(sent("👍")), [char('👍')]);
        }

        #[test]
        fn keys_are_known_however_they_come() {
            let (none, ctrl) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
            for (keys, code, modifiers) in [
                (typed(0x43, '\x03', 8).to_vec(), KeyCode::Char('c'), ctrl),
                (
                    typed(0x0D, '\r', 0x10).to_vec(),
                    KeyCode::Enter,
                    KeyModifiers::SHIFT,
                ),
                (typed(0x25, '\0', 0x108).to_vec(), KeyCode::Left, ctrl),
                (typed(0x71, '\0', 0).to_vec(), KeyCode::F(2), none),
                (sent("\x03"), KeyCode::Char('c'), ctrl),
                (sent("\x1b[1;5D"), KeyCode::Left, ctrl),
                (sent("\x1bOQ"), KeyCode::F(2), none),
                (sent("\x1b[12~"), KeyCode::F(2), none),
                (sent("\x1b[24~"), KeyCode::F(12), none),
                (sent("\x1bb"), KeyCode::Char('b'), KeyModifiers::ALT),
                (wrapped("\x1b[5~"), KeyCode::PageUp, none),
            ] {
                assert_eq!(events(keys), [key(code, modifiers)]);
            }
            let wheel = events(sent("\x1b[<64;3;4M"));
            assert!(matches!(&wheel[..], [Event::Mouse(m)] if m.kind == ScrollUp));
            assert_eq!(events(sent("\x1b[<0;3;4M\x1b[I")), [Event::FocusGained]);
        }

        #[test]
        fn esc_is_a_key_once_nothing_follows() {
            let mut decoder = Decoder::default();
            sent("\x1b").into_iter().for_each(|key| decoder.key(key));
            assert!(decoder.expects_more() && decoder.take(false).is_empty());
            std::thread::sleep(PAUSE);
            assert_eq!(decoder.take(false), [key(KeyCode::Esc, KeyModifiers::NONE)]);
        }
    }
}

#[cfg(windows)]
mod console {
    use super::decode::{Decoder, Key, PAUSE};
    use crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io::{self, Write};
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// `INPUT_RECORD`: what happened, and then what is known about it.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Record {
        kind: u16,
        unused: u16,
        about: [u32; 4],
    }

    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        pack: [u16; 128],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
        fn GetNumberOfConsoleInputEvents(console: *mut c_void, count: *mut u32) -> i32;
        fn ReadConsoleInputW(
            console: *mut c_void,
            to: *mut Record,
            size: u32,
            count: *mut u32,
        ) -> i32;
        fn PeekConsoleInputW(
            console: *mut c_void,
            to: *mut Record,
            size: u32,
            count: *mut u32,
        ) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(version: *mut Version) -> i32;
    }

    const AS_SEQUENCES: u32 = 0x200;

    struct Input {
        console: File,
        decoder: Decoder,
        /// When it was last known that nothing more was there.
        looked: Instant,
        ready: VecDeque<Event>,
    }

    static INPUT: Mutex<Option<Input>> = Mutex::new(None);
    /// Whether `stop` has something to undo.
    static IS_SET: AtomicBool = AtomicBool::new(false);

    fn worked(result: i32) -> io::Result<()> {
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Whether the console can say of each key which one it was. That of Windows 10 cannot, but the
    /// Windows Terminal brings its own.
    fn knows_keys() -> bool {
        // SAFETY: Windows only fills in the version, whose size it is told.
        let build = unsafe {
            let mut version: Version = std::mem::zeroed();
            version.size = size_of::<Version>() as u32;
            RtlGetVersion(&mut version);
            version.build
        };
        build >= 22000 || std::env::var_os("WT_SESSION").is_some()
    }

    /// Has the console mark what is pasted. Call it once the terminal is in raw mode.
    pub(crate) fn start() -> io::Result<()> {
        let console = OpenOptions::new().read(true).write(true).open("CONIN$")?;
        let mut mode = 0;
        // SAFETY: the console is open, and Windows writes only the mode.
        let is_set = knows_keys()
            && unsafe {
                worked(GetConsoleMode(console.as_raw_handle(), &mut mode))?;
                SetConsoleMode(console.as_raw_handle(), mode | AS_SEQUENCES) != 0
            };
        if is_set {
            IS_SET.store(true, Ordering::Relaxed);
            // Each key in full, and the mouse as sequences too.
            write!(io::stdout(), "\x1b[?9001h\x1b[?1000h\x1b[?1006h")?;
            io::stdout().flush()?;
        }
        *INPUT.lock().unwrap() = Some(Input {
            console,
            decoder: Decoder::default(),
            looked: Instant::now(),
            ready: VecDeque::new(),
        });
        Ok(())
    }

    /// Undoes `start`, for the programs that use the console next. It never waits for the input,
    /// because this thread may have it when it panics.
    pub(crate) fn stop() {
        if let Ok(mut input) = INPUT.try_lock() {
            *input = None;
        }
        if IS_SET.swap(false, Ordering::Relaxed) {
            let _ = write!(io::stdout(), "\x1b[?1006l\x1b[?1000l\x1b[?9001l");
            let _ = io::stdout().flush();
            let Ok(console) = OpenOptions::new().read(true).write(true).open("CONIN$") else {
                return;
            };
            let mut mode = 0;
            let console = console.as_raw_handle();
            // SAFETY: as in `start`.
            unsafe {
                if GetConsoleMode(console, &mut mode) != 0 {
                    SetConsoleMode(console, mode & !AS_SEQUENCES);
                }
            }
        }
    }

    impl Input {
        /// Waits until there is something to read.
        fn wait(&self, time: Duration) -> bool {
            let milliseconds = time.as_millis().min(60_000) as u32;
            // SAFETY: the console is open.
            unsafe { WaitForSingleObject(self.console.as_raw_handle(), milliseconds) == 0 }
        }

        /// Reads all that is there.
        fn take_in(&mut self) -> io::Result<()> {
            let mut records = [Record::default(); 256];
            loop {
                let mut count = 0;
                // SAFETY: Windows writes at most as many records as there is room for.
                unsafe {
                    let console = self.console.as_raw_handle();
                    worked(GetNumberOfConsoleInputEvents(console, &mut count))?;
                    if count == 0 {
                        return Ok(());
                    }
                    let room = records.len() as u32;
                    worked(ReadConsoleInputW(
                        console,
                        records.as_mut_ptr(),
                        room,
                        &mut count,
                    ))?;
                }
                for record in &records[..count as usize] {
                    self.take_record(record);
                }
            }
        }

        fn take_record(&mut self, record: &Record) {
            let about = record.about;
            let low = |n: u32| (n & 0xFFFF) as u16;
            let high = |n: u32| (n >> 16) as u16;
            match record.kind {
                1 => self.decoder.key(Key {
                    down: about[0] != 0,
                    times: low(about[1]),
                    code: high(about[1]),
                    unit: high(about[2]),
                    state: about[3],
                }),
                // The wheel. How far it was turned is in the upper half, and below 0 for down.
                2 if about[3] == 4 => self.decoder.event(Event::Mouse(MouseEvent {
                    kind: match (about[1] as i32) < 0 {
                        true => MouseEventKind::ScrollDown,
                        false => MouseEventKind::ScrollUp,
                    },
                    column: low(about[0]),
                    row: high(about[0]),
                    modifiers: KeyModifiers::NONE,
                })),
                4 => self
                    .decoder
                    .event(Event::Resize(low(about[0]), high(about[0]))),
                0x10 => self.decoder.event(match about[0] {
                    0 => Event::FocusLost,
                    _ => Event::FocusGained,
                }),
                _ => {}
            }
        }

        fn poll(&mut self, time: Duration) -> io::Result<bool> {
            let end = Instant::now() + time;
            while self.ready.is_empty() {
                let was_away = self.looked.elapsed() > PAUSE;
                self.take_in()?;
                while self.decoder.expects_more() && self.wait(PAUSE) {
                    self.take_in()?;
                }
                self.ready.extend(self.decoder.take(was_away));
                self.looked = Instant::now();
                let left = end.saturating_duration_since(Instant::now());
                if !self.ready.is_empty() || left.is_zero() {
                    break;
                }
                // An Esc on its own is known to be one only after a pause.
                let is_open = self.decoder.expects_more();
                self.wait(if is_open { left.min(PAUSE) } else { left });
                self.looked = Instant::now();
            }
            Ok(!self.ready.is_empty())
        }
    }

    fn with<T>(what: impl FnOnce(&mut Input) -> io::Result<T>) -> io::Result<T> {
        let mut input = INPUT.lock().unwrap();
        what(input.as_mut().ok_or(io::ErrorKind::NotConnected)?)
    }

    /// Whether text waits in the console, or comes within this time, while it reads whole lines.
    pub(crate) fn has_text(time: Duration) -> bool {
        let Ok(console) = OpenOptions::new().read(true).write(true).open("CONIN$") else {
            return false;
        };
        let end = Instant::now() + time;
        let mut records = [Record::default(); 256];
        loop {
            let mut count = 0;
            // SAFETY: Windows writes at most as many records as there is room for.
            let is_read = unsafe {
                let room = records.len() as u32;
                PeekConsoleInputW(
                    console.as_raw_handle(),
                    records.as_mut_ptr(),
                    room,
                    &mut count,
                ) != 0
            };
            let mut there = records[..count as usize].iter();
            if there.any(|r| r.kind == 1 && r.about[0] != 0 && r.about[2] >> 16 != 0) {
                return true;
            }
            if !is_read || Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whether something happens within this time.
    pub(crate) fn poll(time: Duration) -> io::Result<bool> {
        with(|input| input.poll(time))
    }

    /// What happened next.
    pub(crate) fn read() -> io::Result<Event> {
        with(|input| {
            while !input.poll(Duration::from_secs(60))? {}
            Ok(input.ready.pop_front().expect("something happened"))
        })
    }
}
