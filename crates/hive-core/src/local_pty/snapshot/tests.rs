//! Round trips: what a fresh terminal shows after the snapshot is what the owner's one holds.

use super::super::screen::Screen;
use super::*;
use crate::pty_server::Mirror as _;
use alacritty_terminal::grid::Dimensions;

fn owner_of(rows: u16, cols: u16, output: &[u8]) -> Screen {
    let mut screen = Screen::new();
    screen.resize(rows, cols);
    screen.output(output);
    screen
}

/// Attaches a fresh terminal of the same size to `owner`.
fn attach(owner: &mut Screen) -> Screen {
    let size = (
        owner.term().screen_lines() as u16,
        owner.term().columns() as u16,
    );
    let replay = owner.snapshot();
    let pane = owner_of(size.0, size.1, &replay);
    assert_same(owner, &pane);
    pane
}

/// The cell as a snapshot can draw it: edits leave halves of wide characters and wrap marks
/// where printing cannot put them, and neither shows.
fn drawable(grid: &Grid<Cell>, line: i32, column: usize) -> Cell {
    let columns = grid.columns();
    let last_line = grid.screen_lines() as i32 - 1;
    let mut cell = grid[Line(line)][Column(column)].clone();
    let has =
        |line: i32, column: usize, flag| grid[Line(line)][Column(column)].flags.contains(flag);
    let wraps = has(line, columns - 1, Flags::WRAPLINE) && line < last_line;
    if cell.flags.contains(Flags::WIDE_CHAR)
        && !(column + 1 < columns && has(line, column + 1, Flags::WIDE_CHAR_SPACER))
    {
        cell.flags.remove(Flags::WIDE_CHAR);
        cell.c = ' ';
    }
    if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
        && !(column > 0 && has(line, column - 1, Flags::WIDE_CHAR))
    {
        cell.flags.remove(Flags::WIDE_CHAR_SPACER);
        cell.c = ' ';
    }
    // Printing the last cell again, to leave the cursor waiting there, clears its mark.
    let waiting = grid.cursor.input_needs_wrap && grid.cursor.point.line == Line(line);
    if column + 1 != columns || line == last_line || waiting {
        cell.flags.remove(Flags::WRAPLINE);
    }
    let wide_next = wraps
        && is_wide(grid, Line(line + 1), 0)
        && look(&cell) == look(&grid[Line(line + 1)][Column(0)]);
    if !(column + 1 == columns && wide_next) || waiting {
        cell.flags.remove(Flags::LEADING_WIDE_CHAR_SPACER);
    }
    // A tab may mark the second half of a wide character, which shows the character alone.
    if cell.c == '\t' && (column + 1 == columns || cell.flags.contains(Flags::WIDE_CHAR_SPACER)) {
        cell.c = ' ';
    }
    cell
}

#[track_caller]
fn assert_same(owner: &Screen, pane: &Screen) {
    let (a, b) = (owner.term(), pane.term());
    assert_eq!(a.mode(), b.mode(), "modes");
    let (a_grid, b_grid) = (a.grid(), b.grid());
    assert_eq!(a_grid.history_size(), b_grid.history_size(), "scrollback");
    for line in -(a_grid.history_size() as i32)..a_grid.screen_lines() as i32 {
        for column in 0..a_grid.columns() {
            let (want, got) = (
                drawable(a_grid, line, column),
                drawable(b_grid, line, column),
            );
            assert_eq!(seen(&want), seen(&got), "line {line} column {column}");
        }
    }
    let (want, got) = (&a_grid.cursor, &b_grid.cursor);
    assert_eq!(want.point, got.point, "cursor");
    assert_eq!(want.input_needs_wrap, got.input_needs_wrap, "cursor wrap");
    assert_eq!(
        seen(&want.template),
        seen(&got.template),
        "cursor attributes"
    );
    assert_eq!(want.charsets, got.charsets, "character sets");
    assert_eq!(
        a_grid.saved_cursor.point, b_grid.saved_cursor.point,
        "saved cursor"
    );
    assert_eq!(a.cursor_style(), b.cursor_style());
    for index in 0..alacritty_terminal::term::color::COUNT {
        assert_eq!(a.colors()[index], b.colors()[index], "color {index}");
    }
    assert_eq!(owner.title(), pane.title(), "title");
}

/// What of a cell shows: an empty list of marks or an absent one look the same.
fn seen(cell: &Cell) -> impl PartialEq + std::fmt::Debug {
    (
        cell.c,
        cell.fg,
        cell.bg,
        cell.flags,
        cell.zerowidth().unwrap_or_default().to_vec(),
        cell.underline_color(),
        cell.hyperlink(),
    )
}

#[test]
fn scrollback_attributes_wide_characters_and_links_come_back() {
    let mut output = String::new();
    for line in 0..40 {
        output += &format!("line {line}\r\n");
    }
    output += "\x1b[1;3;31mbold red\x1b[0m \x1b[2;4;38;5;208mdim\x1b[0m \x1b[4:3;58;2;1;2;3mcurl\x1b[0m\r\n";
    output += "\x1b[4:2ma\x1b[4:4mb\x1b[4:5mc\x1b[0;7;9;8md\x1b[0;92;104me\x1b[38;2;9;8;7;48;5;17mf\x1b[0m\r\n";
    output += "\x1b]8;id=doc;https://example.com/a;b\x1b\\link\x1b]8;;\x1b\\ \x1b]8;;file:///x\x07auto\x1b]8;;\x07\r\n";
    output += "界面 e\u{301} 🙂\u{200d}🙂 a\tb\r\n";
    // Wraps, with a wide character that does not fit the last column.
    output += &"w".repeat(45);
    output += "\r\n";
    output += &("x".repeat(19) + "界 after\r\n");
    // A full-width colored bar, erased cells with a background and a gap of blank lines.
    output += "\x1b[44m\x1b[K\x1b[0m\r\n\r\n\r\n$ ";
    let mut owner = owner_of(6, 20, output.as_bytes());
    assert!(owner.term().grid().history_size() > 30);
    let mut pane = attach(&mut owner);

    // What arrives afterwards lands alike, so the owner was left as it was.
    for screen in [&mut owner, &mut pane] {
        screen.output(b"ls\r\nfile \x1b[32mgreen\r\n$ ");
    }
    assert_same(&owner, &pane);
}

#[test]
fn a_fullscreen_program_comes_back_over_the_shell_it_covers() {
    let mut output = Vec::new();
    for line in 0..12 {
        output.extend(format!("shell {line}\r\n").into_bytes());
    }
    // The shell pushed one keyboard mode, the program another on its own screen.
    output.extend(b"$ tui\r\n\x1b[>1u\x1b]2;vim notes\x07");
    output.extend(b"\x1b[?1049h\x1b[H\x1b[2J\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[?1004h");
    output.extend(b"\x1b[?1h\x1b=\x1b[?25l\x1b[5 q\x1b[>5u\x1b[=2;2u");
    output.extend(b"\x1b]11;rgb:10/20/30\x07\x1b]4;1;#aabbcc\x07");
    output.extend(b"\x1b[2;3H\x1b[33mpane\x1b[4;1H\x1b7\x1b[5;5H\x1b[36m");
    let mut owner = owner_of(8, 30, &output);
    assert!(owner.term().mode().contains(TermMode::ALT_SCREEN));
    let mut pane = attach(&mut owner);
    attach(&mut owner);

    // Leaving it reveals the shell, its scrollback and its keyboard mode on both.
    for screen in [&mut owner, &mut pane] {
        screen.output(b"\x1b[?1049l");
    }
    assert!(!owner.term().mode().contains(TermMode::ALT_SCREEN));
    assert!(
        owner
            .term()
            .mode()
            .contains(TermMode::DISAMBIGUATE_ESC_CODES)
    );
    assert!(owner.term().grid().history_size() > 0);
    assert_same(&owner, &pane);
}

#[test]
fn a_cursor_waiting_to_wrap_still_waits() {
    for text in ["0123456789", "01234567界", "012345678e\u{301}"] {
        let mut owner = owner_of(4, 10, text.as_bytes());
        assert!(owner.term().grid().cursor.input_needs_wrap, "{text:?}");
        let mut pane = attach(&mut owner);
        for screen in [&mut owner, &mut pane] {
            screen.output(b"next");
        }
        assert_same(&owner, &pane);
    }
}

#[test]
fn saved_cursor_modes_and_line_drawing_come_back() {
    let output = b"\x1b[3;4H\x1b[35m\x1b7\x1b[0m\x1b[H\x1b)0\x1b(0lqk\x1b[4h\x1b[20h\x1b[?7l\x1b[?1007l\x1b[?1042l\x1b[?6h";
    let mut owner = owner_of(6, 20, output);
    let mut pane = attach(&mut owner);
    for screen in [&mut owner, &mut pane] {
        screen.output(b"qq\x1b8restored\x0emore");
    }
    assert_same(&owner, &pane);
}

#[test]
fn a_synchronized_update_that_has_not_ended_is_drawn_as_far_as_it_got() {
    let mut owner = owner_of(4, 20, b"before\r\n\x1b[?2026hinside");
    let replay = String::from_utf8(owner.snapshot()).unwrap();
    assert!(replay.contains("inside"), "{replay:?}");
}

/// A small deterministic generator, so a failure names the seed that reproduces it.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        // Xorshift; the seeds are never zero.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    fn output(&mut self) -> String {
        let n = |random: &mut Self, limit| random.below(limit) + 1;
        match self.below(20) {
            0..=4 => ["a", "bc", "界", "🙂", "e\u{301}", "\t", " ", "─"][self.below(8) as usize]
                .repeat(n(self, 6) as usize),
            5 => "z".repeat(n(self, 30) as usize),
            6 => "\r\n".repeat(n(self, 3) as usize),
            7 => format!("\x1b[{};{}H", n(self, 7), n(self, 13)),
            8 => format!("\x1b[{}K", self.below(3)),
            9 => format!("\x1b[{}J", self.below(3)),
            10 => format!(
                "\x1b[{}{}",
                n(self, 3),
                ["L", "M", "@", "P", "X", "S", "T"][self.below(7) as usize]
            ),
            11 => format!(
                "\x1b[{}m",
                ["0", "1", "2", "3", "4", "4:3", "7", "9", "22"][self.below(9) as usize]
            ),
            12 => format!(
                "\x1b[{}m",
                [31, 44, 39, 49, 97, 102][self.below(6) as usize]
            ),
            13 => format!(
                "\x1b[{};5;{}m",
                [38, 48, 58][self.below(3) as usize],
                self.below(256)
            ),
            14 => [
                "\x1b]8;;https://a.test\x1b\\",
                "\x1b]8;id=k;b:c\x1b\\",
                "\x1b]8;;\x1b\\",
            ][self.below(3) as usize]
                .into(),
            15 => ["\x1b7", "\x1b8", "\x1bM", "\x08"][self.below(4) as usize].into(),
            16 => ["\x1b[?1049h", "\x1b[?1049l"][self.below(2) as usize].into(),
            17 => ["\x1b[?7l", "\x1b[?7h"][self.below(2) as usize].into(),
            _ => "\r".into(),
        }
    }
}

#[test]
fn any_mix_of_output_comes_back_the_same() {
    for seed in 1..=600_u64 {
        let mut random = Random(seed);
        let (rows, cols) = (2 + random.below(5) as u16, 3 + random.below(10) as u16);
        let mut owner = owner_of(rows, cols, b"");
        let mut written = String::new();
        for _ in 0..random.below(120) {
            written += &random.output();
        }
        owner.output(written.as_bytes());
        let replay = owner.snapshot();
        let pane = owner_of(rows, cols, &replay);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_same(&owner, &pane);
        }));
        assert!(
            outcome.is_ok(),
            "seed {seed} at {rows}x{cols}: {written:?}\nreplayed {:?}",
            String::from_utf8_lossy(&replay)
        );
    }
}
