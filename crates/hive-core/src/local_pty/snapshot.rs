//! Draws an owner's screen on a fresh terminal of the same size: scrollback, both screens,
//! cursors, colors and modes. Built from the grid, so no query, clipboard write or ring of the
//! program is ever played again.
//!
// shortcut: the scroll region, tab stops, title stack and the outer entries of the kitty
// keyboard stack are private to `alacritty_terminal` and are not restored; a fullscreen program
// sets its own again when the attach tells it to redraw.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Charsets, Cursor, Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{
    CharsetIndex, Color, CursorShape, CursorStyle, Handler as _, KeyboardModes,
    KeyboardModesApplyBehavior, NamedColor, StandardCharset,
};
use std::io::Write as _;

#[cfg(test)]
mod tests;

/// The cell flags an SGR sequence sets; the others follow from what is printed where.
const STYLES: [(Flags, &str); 11] = [
    (Flags::BOLD, "1"),
    (Flags::DIM, "2"),
    (Flags::ITALIC, "3"),
    (Flags::UNDERLINE, "4"),
    (Flags::DOUBLE_UNDERLINE, "4:2"),
    (Flags::UNDERCURL, "4:3"),
    (Flags::DOTTED_UNDERLINE, "4:4"),
    (Flags::DASHED_UNDERLINE, "4:5"),
    (Flags::INVERSE, "7"),
    (Flags::HIDDEN, "8"),
    (Flags::STRIKEOUT, "9"),
];

/// Modes as `(flag, number, on in a fresh terminal)`.
const MODES: [(TermMode, &str, bool); 15] = [
    (TermMode::SHOW_CURSOR, "?25", true),
    (TermMode::APP_CURSOR, "?1", false),
    (TermMode::MOUSE_REPORT_CLICK, "?1000", false),
    (TermMode::MOUSE_DRAG, "?1002", false),
    (TermMode::MOUSE_MOTION, "?1003", false),
    (TermMode::SGR_MOUSE, "?1006", false),
    (TermMode::UTF8_MOUSE, "?1005", false),
    (TermMode::BRACKETED_PASTE, "?2004", false),
    (TermMode::FOCUS_IN_OUT, "?1004", false),
    (TermMode::ALTERNATE_SCROLL, "?1007", true),
    (TermMode::LINE_WRAP, "?7", true),
    (TermMode::URGENCY_HINTS, "?1042", true),
    (TermMode::INSERT, "4", false),
    (TermMode::LINE_FEED_NEW_LINE, "20", false),
    // Sends the cursor home, so it comes before the cursor is put in place.
    (TermMode::ORIGIN, "?6", false),
];

const CHARSETS: [(CharsetIndex, char); 4] = [
    (CharsetIndex::G0, '('),
    (CharsetIndex::G1, ')'),
    (CharsetIndex::G2, '*'),
    (CharsetIndex::G3, '+'),
];

/// Escape sequences that make a fresh terminal show what `term` shows. `term` is borrowed
/// mutably to reach the screen under a fullscreen program, and is left as it was.
pub(super) fn draw<T: EventListener>(term: &mut Term<T>, title: Option<&str>) -> Vec<u8> {
    let mut pen = Pen::default();
    pen.colors(term);
    if let Some(title) = title {
        let title: String = title.chars().filter(|c| !c.is_control()).collect();
        pen.put(format_args!("\x1b]2;{title}\x1b\\"));
    }
    let mode = *term.mode();
    if mode.contains(TermMode::ALT_SCREEN) {
        let shown = term.grid().clone();
        term.swap_alt();
        pen.history(term.grid());
        pen.cursor(term.grid());
        pen.keyboard(*term.mode());
        // Coming back empties the alternate screen, so its copy goes back in place.
        term.swap_alt();
        *term.grid_mut() = shown;
        // And the keyboard mode follows the stack, which `CSI = u` does not fill.
        let kitty = KeyboardModes::from_bits_truncate(kitty_flags(mode));
        term.set_keyboard_mode(kitty, KeyboardModesApplyBehavior::Replace);
        pen.put(format_args!("\x1b[?1049h"));
        // The new screen starts with the other one's attributes and character sets.
        pen.reset();
        pen.charsets(&Charsets::default(), true);
        pen.screen(term.grid());
    } else {
        pen.history(term.grid());
    }
    pen.modes(mode);
    pen.keyboard(mode);
    pen.cursor_style(term.cursor_style());
    pen.cursor(term.grid());
    pen.out
}

/// The attributes and hyperlink a sequence gives `cell`.
fn look(cell: &Cell) -> (Style, Option<Hyperlink>) {
    let flags = STYLES
        .iter()
        .fold(Flags::empty(), |all, (flag, _)| all | (cell.flags & *flag));
    let style = Style {
        fg: cell.fg,
        bg: cell.bg,
        underline: cell.underline_color(),
        flags,
    };
    (style, cell.hyperlink())
}

/// Whether a whole wide character starts at this cell.
fn is_wide(grid: &Grid<Cell>, line: Line, column: usize) -> bool {
    let has = |column: usize, flag| grid[line][Column(column)].flags.contains(flag);
    column + 1 < grid.columns()
        && has(column, Flags::WIDE_CHAR)
        && has(column + 1, Flags::WIDE_CHAR_SPACER)
}

fn kitty_flags(mode: TermMode) -> u8 {
    [
        TermMode::DISAMBIGUATE_ESC_CODES,
        TermMode::REPORT_EVENT_TYPES,
        TermMode::REPORT_ALTERNATE_KEYS,
        TermMode::REPORT_ALL_KEYS_AS_ESC,
        TermMode::REPORT_ASSOCIATED_TEXT,
    ]
    .into_iter()
    .enumerate()
    .filter(|(_, flag)| mode.contains(*flag))
    .map(|(bit, _)| 1 << bit)
    .sum()
}

/// The sequences written so far and the attributes the receiving terminal now has.
#[derive(Default)]
struct Pen {
    out: Vec<u8>,
    style: Style,
    link: Option<Hyperlink>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    fg: Color,
    bg: Color,
    underline: Option<Color>,
    flags: Flags,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            underline: None,
            flags: Flags::empty(),
        }
    }
}

impl Pen {
    fn put(&mut self, text: std::fmt::Arguments<'_>) {
        // Writing into a `Vec` cannot fail.
        let _ = self.out.write_fmt(text);
    }

    fn char(&mut self, c: char) {
        self.out
            .extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }

    fn move_to(&mut self, point: Point) {
        self.put(format_args!(
            "\x1b[{};{}H",
            point.line.0 + 1,
            point.column.0 + 1
        ));
    }

    fn column(&mut self, column: usize) {
        self.put(format_args!("\x1b[{}G", column + 1));
    }

    /// Back to default attributes, whatever the terminal has now.
    fn reset(&mut self) {
        self.put(format_args!("\x1b[0m\x1b]8;;\x1b\\"));
        self.style = Style::default();
        self.link = None;
    }

    /// Default attributes, for what scrolls or is erased.
    fn plain(&mut self) {
        self.style(&Cell::default());
    }

    /// The attributes and hyperlink `cell` is printed with.
    fn style(&mut self, cell: &Cell) {
        let (style, link) = look(cell);
        if style != self.style {
            self.put(format_args!("\x1b[0"));
            for (flag, code) in STYLES {
                if style.flags.contains(flag) {
                    self.put(format_args!(";{code}"));
                }
            }
            self.color(style.fg, 30);
            self.color(style.bg, 40);
            match style.underline {
                Some(Color::Spec(c)) => self.put(format_args!(";58;2;{};{};{}", c.r, c.g, c.b)),
                Some(Color::Indexed(index)) => self.put(format_args!(";58;5;{index}")),
                Some(Color::Named(_)) | None => {}
            }
            self.put(format_args!("m"));
            self.style = style;
        }
        if link != self.link {
            match &link {
                Some(link) => {
                    self.put(format_args!("\x1b]8;id={};{}\x1b\\", link.id(), link.uri()))
                }
                None => self.put(format_args!("\x1b]8;;\x1b\\")),
            }
            self.link = link;
        }
    }

    /// `base` is 30 for the text color and 40 for the background.
    fn color(&mut self, color: Color, base: u8) {
        match color {
            Color::Spec(c) => {
                self.put(format_args!(";{};2;{};{};{}", base + 8, c.r, c.g, c.b));
            }
            Color::Indexed(index) => self.put(format_args!(";{};5;{index}", base + 8)),
            Color::Named(name) => {
                let index = name as usize;
                match u8::try_from(index) {
                    Ok(normal @ 0..=7) => self.put(format_args!(";{}", base + normal)),
                    Ok(bright @ 8..=15) => self.put(format_args!(";{}", base + 60 + bright - 8)),
                    // The default color, which the reset before this already chose.
                    _ => {}
                }
            }
        }
    }

    fn colors<T>(&mut self, term: &Term<T>) {
        let colors = term.colors();
        for index in 0..=NamedColor::Cursor as usize {
            let Some(c) = colors[index] else {
                continue;
            };
            let name = match index {
                0..=255 => format!("4;{index}"),
                i if i == NamedColor::Foreground as usize => "10".into(),
                i if i == NamedColor::Background as usize => "11".into(),
                _ => "12".into(),
            };
            self.put(format_args!(
                "\x1b]{name};rgb:{:02x}/{:02x}/{:02x}\x1b\\",
                c.r, c.g, c.b
            ));
        }
    }

    fn modes(&mut self, mode: TermMode) {
        for (flag, number, fresh) in MODES {
            let on = mode.contains(flag);
            if on != fresh {
                let action = if on { 'h' } else { 'l' };
                self.put(format_args!("\x1b[{number}{action}"));
            }
        }
        if mode.contains(TermMode::APP_KEYPAD) {
            self.put(format_args!("\x1b="));
        }
    }

    fn keyboard(&mut self, mode: TermMode) {
        let flags = kitty_flags(mode);
        if flags != 0 {
            self.put(format_args!("\x1b[>{flags}u"));
        }
    }

    fn cursor_style(&mut self, style: CursorStyle) {
        let shape = match style.shape {
            CursorShape::Underline => 3,
            CursorShape::Beam => 5,
            _ => 1,
        };
        let code = shape + u8::from(!style.blinking);
        // A blinking block is what the pane's terminal shows unasked.
        if code != 1 {
            self.put(format_args!("\x1b[{code} q"));
        }
    }

    /// The sets that are not ASCII, or all of them when `ascii` too.
    fn charsets(&mut self, charsets: &Charsets, ascii: bool) {
        for (index, designation) in CHARSETS {
            match charsets[index] {
                StandardCharset::SpecialCharacterAndLineDrawing => {
                    self.put(format_args!("\x1b{designation}0"));
                }
                StandardCharset::Ascii if ascii => self.put(format_args!("\x1b{designation}B")),
                StandardCharset::Ascii => {}
            }
        }
    }

    /// Prints the scrollback and the screen under it, so that the lines scroll into history.
    fn history(&mut self, grid: &Grid<Cell>) {
        let top = -(grid.history_size() as i32);
        let mut flows = false;
        for line in top..grid.screen_lines() as i32 {
            if line != top && !flows {
                self.plain();
                self.put(format_args!("\r\n"));
            }
            flows = self.row(grid, Line(line), flows);
        }
    }

    /// Prints a screen that has no scrollback, row by row.
    fn screen(&mut self, grid: &Grid<Cell>) {
        let lines = grid.screen_lines() as i32;
        let mut flows = false;
        for line in 0..lines {
            if !flows {
                self.plain();
                self.move_to(Point::new(Line(line), Column(0)));
            }
            // Wrapping on the last row would scroll the screen.
            flows = self.row(grid, Line(line), flows) && line + 1 < lines;
        }
    }

    /// Prints one row where the cursor is and says whether it flows into the next one.
    /// `flowing` says the row before flows into this one.
    fn row(&mut self, grid: &Grid<Cell>, line: Line, flowing: bool) -> bool {
        let row = &grid[line];
        let columns = grid.columns();
        let wraps = row[Column(columns - 1)].flags.contains(Flags::WRAPLINE);
        let blank = Cell::default();
        let used = (0..columns)
            .rev()
            .find(|&column| row[Column(column)] != blank)
            .map_or(0, |column| column + 1);
        // A row reached by wrapping needs a character to wrap with.
        let printed = if flowing { used.max(1) } else { used };
        for column in 0..printed {
            self.cell(grid, line, column, wraps);
        }
        if printed < columns {
            self.plain();
            self.put(format_args!("\x1b[K"));
        }
        wraps
    }

    fn cell(&mut self, grid: &Grid<Cell>, line: Line, column: usize, wraps: bool) {
        let row = &grid[line];
        let columns = grid.columns();
        let cell = &row[Column(column)];
        let spacer = cell.flags.contains(Flags::WIDE_CHAR_SPACER);
        if spacer && column > 0 && row[Column(column - 1)].flags.contains(Flags::WIDE_CHAR) {
            return;
        }
        // The wide character that did not fit puts this back as it wraps, in its own
        // attributes; a spacer that differs from it is drawn as a space instead.
        if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
            && wraps
            && line.0 + 1 < grid.screen_lines() as i32
            && is_wide(grid, line + 1i32, 0)
            && look(cell) == look(&grid[line + 1i32][Column(0)])
        {
            return;
        }
        self.style(cell);
        // A wide character an edit cut in half is drawn as a space.
        let halved = cell.flags.contains(Flags::WIDE_CHAR) && !is_wide(grid, line, column);
        if halved || spacer {
            self.char(' ');
        } else if cell.c == '\t' && column + 1 < columns {
            // A tab marks the cell it starts in and moves on, so it is brought back.
            self.char(' ');
            self.column(column);
            self.char('\t');
            self.column(column + 1);
        } else if cell.c.is_control() {
            self.char(' ');
        } else {
            self.char(cell.c);
        }
        for &mark in cell.zerowidth().into_iter().flatten() {
            self.char(mark);
        }
    }

    /// Restores the saved cursor, then the cursor itself with its attributes.
    fn cursor(&mut self, grid: &Grid<Cell>) {
        let saved = &grid.saved_cursor;
        if *saved != Cursor::default() {
            self.move_to(saved.point);
            self.style(&saved.template);
            self.charsets(&saved.charsets, false);
            self.put(format_args!("\x1b7"));
            self.charsets(&Charsets::default(), true);
        }
        let cursor = &grid.cursor;
        let point = cursor.point;
        if cursor.input_needs_wrap {
            // Only printing the last cell again leaves a terminal waiting to wrap.
            let wide = grid[point.line][point.column]
                .flags
                .contains(Flags::WIDE_CHAR_SPACER);
            let column = point.column.0.saturating_sub(usize::from(wide));
            self.move_to(Point::new(point.line, Column(column)));
            self.cell(grid, point.line, column, false);
        } else {
            self.move_to(point);
        }
        self.style(&cursor.template);
        self.charsets(&cursor.charsets, false);
    }
}
