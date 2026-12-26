//! Keeps a program from crashing the terminal through the kitty keyboard protocol.
//!
//! `alacritty_terminal` 0.26.0 holds 4096 keyboard modes per screen. A push onto a full stack
//! evicts from the title stack instead (`Term::push_keyboard_mode` calls
//! `title_stack.remove(0)`), which panics in the PTY reader thread when no title was pushed and
//! lets the keyboard stack grow without bound when one was. Only the parser reaches that code,
//! so the reader runs every chunk through a second `vte` parser first: the same state machine
//! on the same bytes dispatches the same sequences, which lets it count the stack depth `Term`
//! is about to have and cancel the push that would overflow it.
//!
// shortcut: a second parse of all PTY output, and a push onto a full stack is dropped where the
// protocol says to evict the oldest entry; delete this module once `alacritty_terminal` evicts
// from the right stack (the `the_crate_still_panics_without_the_guard` test fails then).

use alacritty_terminal::vte::{Params, Parser, Perform};
use std::mem;

/// `KEYBOARD_MODE_STACK_MAX_DEPTH` in `alacritty_terminal::term`.
const MAX_DEPTH: usize = 4096;
/// DECSET/DECRST 1049, the only mode `Term` swaps screens (and keyboard stacks) for.
const ALT_SCREEN: u16 = 1049;
/// Ends a control sequence without running it, in every parser state.
const CANCEL: u8 = 0x18;

#[derive(Default)]
pub(crate) struct KeyboardStackGuard {
    parser: Parser,
    depths: Depths,
}

impl KeyboardStackGuard {
    /// Replaces the final byte of every push the stack has no room for, so the parser behind
    /// this one drops the sequence. Everything else passes through untouched.
    pub(crate) fn filter(&mut self, bytes: &mut [u8]) {
        let mut done = 0;
        while done < bytes.len() {
            let parsed = self
                .parser
                .advance_until_terminated(&mut self.depths, &bytes[done..]);
            // `max(1)`: a parser that made no progress must not hang the reader thread.
            done += parsed.max(1);
            if mem::take(&mut self.depths.overflow) {
                bytes[done - 1] = CANCEL;
            }
        }
    }
}

/// How deep `Term`'s keyboard mode stacks are once it has parsed the same bytes.
#[derive(Default)]
struct Depths {
    /// The stack of the screen in use.
    active: usize,
    /// The stack of the other screen: they trade places with the screens.
    inactive: usize,
    alt_screen: bool,
    /// The sequence that just ended is a push onto a full stack; stops the parser there.
    overflow: bool,
}

impl Depths {
    fn set_alt_screen(&mut self, alt_screen: bool) {
        if self.alt_screen != alt_screen {
            mem::swap(&mut self.active, &mut self.inactive);
            self.alt_screen = alt_screen;
        }
    }
}

/// Follows `vte::ansi`'s dispatch rule for rule: a pop counted here that `Term` never ran
/// would leave room in this count that its stack does not have.
impl Perform for Depths {
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        let mut params = params.iter().filter_map(|param| param.first().copied());
        match (action, intermediates) {
            ('u', [b'>']) if self.active >= MAX_DEPTH => self.overflow = true,
            ('u', [b'>']) => self.active += 1,
            ('u', [b'<']) => {
                let count = params.next().filter(|&count| count != 0).unwrap_or(1);
                self.active = self.active.saturating_sub(count.into());
            }
            ('h', [b'?']) if params.any(|mode| mode == ALT_SCREEN) => self.set_alt_screen(true),
            ('l', [b'?']) if params.any(|mode| mode == ALT_SCREEN) => self.set_alt_screen(false),
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        // RIS: `Term` empties both stacks and returns to the primary screen.
        if byte == b'c' && intermediates.is_empty() {
            *self = Self::default();
        }
    }

    fn terminated(&self) -> bool {
        self.overflow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{Config, Term, TermMode};
    use alacritty_terminal::vte::ansi::Processor;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    const PUSH: &[u8] = b"\x1b[>1u";

    fn term() -> Term<VoidListener> {
        let config = Config {
            kitty_keyboard: true,
            ..Default::default()
        };
        Term::new(
            config,
            &crate::terminal::TerminalSize::new(80, 24),
            VoidListener,
        )
    }

    /// A terminal fed the way the PTY reader feeds it: through the guard, `chunk` bytes a read.
    struct Guarded {
        guard: KeyboardStackGuard,
        parser: Processor,
        term: Term<VoidListener>,
        chunk: usize,
    }

    impl Guarded {
        fn new(chunk: usize) -> Self {
            Self {
                guard: KeyboardStackGuard::default(),
                parser: Processor::new(),
                term: term(),
                chunk,
            }
        }

        fn feed(&mut self, bytes: &[u8]) -> &mut Self {
            for chunk in bytes.chunks(self.chunk) {
                let mut chunk = chunk.to_vec();
                self.guard.filter(&mut chunk);
                self.parser.advance(&mut self.term, &chunk);
            }
            self
        }

        /// Asserts the stack in use has room for exactly `free` more modes, and fills it: the
        /// fill ends on a mode of its own, and one more push of a third mode must not land.
        /// With no room left the stack has to be one this filled before.
        fn assert_room(&mut self, free: usize) -> &mut Self {
            if free > 0 {
                self.feed(&b"\x1b[>2u".repeat(free - 1)).feed(PUSH);
            }
            self.feed(b"\x1b[>4u");
            let kitty = *self.term.mode() & TermMode::KITTY_KEYBOARD_PROTOCOL;
            assert_eq!(kitty, TermMode::DISAMBIGUATE_ESC_CODES, "room for {free}");
            self
        }
    }

    #[test]
    fn the_crate_still_panics_without_the_guard() {
        let overflow = PUSH.repeat(MAX_DEPTH + 1);
        let unguarded = catch_unwind(AssertUnwindSafe(|| {
            let mut parser: Processor = Processor::new();
            parser.advance(&mut term(), &overflow);
        }));
        assert!(
            unguarded.is_err(),
            "alacritty_terminal survives a full keyboard mode stack now: delete keyboard_stack.rs"
        );
    }

    #[test]
    fn a_push_onto_a_full_stack_is_cancelled_and_the_rest_passes_untouched() {
        let mut guard = KeyboardStackGuard::default();
        let mut full = PUSH.repeat(MAX_DEPTH);
        guard.filter(&mut full);
        assert_eq!(full, PUSH.repeat(MAX_DEPTH));

        let mut output = "text \x1b[>1u\x1b[31mбільше\x1b[>3u\x1b[?u"
            .as_bytes()
            .to_vec();
        guard.filter(&mut output);
        assert_eq!(
            output,
            "text \x1b[>1\x18\x1b[31mбільше\x1b[>3\x18\x1b[?u".as_bytes()
        );
    }

    #[test]
    fn a_program_cannot_overflow_the_stack_of_either_screen() {
        // Every read size splits the sequences at different bytes.
        for chunk in [1, 2, 3, 5, 4096, usize::MAX] {
            let mut terminal = Guarded::new(chunk);
            terminal.assert_room(MAX_DEPTH).feed(&PUSH.repeat(100));
            terminal.feed(b"\x1b[?1049h").assert_room(MAX_DEPTH);
            terminal.feed(b"\x1b[?1049l").assert_room(0);
        }
    }

    #[test]
    fn pops_resets_and_screen_swaps_free_exactly_the_room_the_crate_frees() {
        let mut terminal = Guarded::new(usize::MAX);
        terminal.assert_room(MAX_DEPTH);
        // Parameters as `vte` reads them: absent and zero mean one, a sub-parameter is ignored.
        terminal.feed(b"\x1b[<u\x1b[<0u\x1b[<2:9u").assert_room(4);
        // A sequence with more parameters than `vte` keeps does nothing at all.
        let ignored = format!("\x1b[<{}u", "1;".repeat(40));
        terminal.feed(ignored.as_bytes()).assert_room(0);
        // An overlong number saturates and empties the stack.
        terminal.feed(b"\x1b[<99999999u").assert_room(MAX_DEPTH);

        // The alternate screen has a stack of its own. A second 1049 does not swap again, and
        // other modes in the same sequence do not hide it.
        terminal.feed(b"\x1b[?25;1049;1049h").assert_room(MAX_DEPTH);
        terminal
            .feed(b"\x1b[?1049h\x1b[<2u\x1b[?1049;25l")
            .assert_room(0);
        terminal.feed(b"\x1b[?1049l").assert_room(0);
        terminal.feed(b"\x1b[?1049h").assert_room(2);

        // RIS empties both stacks and returns to the primary screen.
        terminal.feed(b"\x1bc").assert_room(MAX_DEPTH);
        terminal.feed(b"\x1b[?1049h").assert_room(MAX_DEPTH);

        // Inside a synchronized update the crate parses later, but in the same order.
        terminal.feed(b"\x1bc\x1b[?2026h");
        terminal
            .feed(&PUSH.repeat(MAX_DEPTH + 1))
            .feed(b"\x1b[?2026l");
        terminal.feed(b"\x1b[<u").assert_room(1);
    }
}
