//! Where the main window was, and where to put it at the next launch.

use serde::{Deserialize, Serialize};

/// A window smaller than this is opened at this size: a saved frame shrunk to a sliver would
/// be as hard to find as one off screen.
const MIN_WIDTH: f32 = 480.;
const MIN_HEIGHT: f32 = 320.;

/// A rectangle in logical pixels, from the top-left corner of its display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Distance from the display's left edge.
    pub x: f32,
    /// Distance from the display's top edge.
    pub y: f32,
    /// Width of the rectangle.
    pub width: f32,
    /// Height of the rectangle.
    pub height: f32,
}

/// A connected display.
#[derive(Clone, Copy, Debug)]
pub struct Screen<'a> {
    /// An identifier that survives a reconnect, when the system has one.
    pub id: Option<&'a str>,
    /// The part of the display a window can use: without the menu bar and the Dock.
    pub usable: Rect,
}

/// The main window's place as it is saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowFrame {
    /// Distance from the left edge of its display.
    pub x: f32,
    /// Distance from the top edge of its display.
    pub y: f32,
    /// Window width; in full screen, the width it returns to.
    pub width: f32,
    /// Window height; in full screen, the height it returns to.
    pub height: f32,
    /// Whether the window filled its display in macOS full screen.
    #[serde(default)]
    pub fullscreen: bool,
    /// Identifier of the display it was on.
    #[serde(default)]
    pub display: Option<String>,
}

impl WindowFrame {
    /// The display to open on, as an index into `screens`, and the window's place there, moved
    /// and shrunk as far as needed to be wholly usable. `screens` lists the primary display
    /// first; a window whose display is gone is centered on it. `None` when there is no display
    /// or the saved numbers make no sense.
    pub fn placement(&self, screens: &[Screen<'_>]) -> Option<(usize, Rect)> {
        let numbers = [self.x, self.y, self.width, self.height];
        if !numbers.iter().all(|n| n.is_finite()) || self.width <= 0. || self.height <= 0. {
            return None;
        }
        let home = match self.display.as_deref() {
            Some(saved) => screens.iter().position(|screen| screen.id == Some(saved)),
            None => Some(0),
        };
        let index = home.unwrap_or(0);
        let usable = screens.get(index)?.usable;
        let width = self.width.max(MIN_WIDTH).min(usable.width);
        let height = self.height.max(MIN_HEIGHT).min(usable.height);
        let place = |saved: f32, start: f32, room: f32| match home {
            Some(_) => saved.clamp(start, start + room.max(0.)),
            None => start + room.max(0.) / 2.,
        };
        Some((
            index,
            Rect {
                x: place(self.x, usable.x, usable.width - width),
                y: place(self.y, usable.y, usable.height - height),
                width,
                height,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Screen<'static> = Screen {
        id: Some("laptop"),
        usable: Rect {
            x: 0.,
            y: 25.,
            width: 1440.,
            height: 875.,
        },
    };
    const EXTERNAL: Screen<'static> = Screen {
        id: Some("external"),
        usable: Rect {
            x: 0.,
            y: 25.,
            width: 2560.,
            height: 1415.,
        },
    };

    fn frame(x: f32, y: f32, width: f32, height: f32, display: Option<&str>) -> WindowFrame {
        WindowFrame {
            x,
            y,
            width,
            height,
            fullscreen: false,
            display: display.map(str::to_owned),
        }
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_window_returns_to_its_own_display_and_place() {
        let saved = frame(900., 200., 1200., 760., Some("external"));
        assert_eq!(
            saved.placement(&[LAPTOP, EXTERNAL]),
            Some((1, rect(900., 200., 1200., 760.)))
        );
    }

    #[test]
    fn a_window_of_a_disconnected_display_is_centered_on_the_primary_one() {
        let saved = frame(1800., 500., 2000., 700., Some("external"));
        assert_eq!(
            saved.placement(&[LAPTOP]),
            Some((0, rect(0., 112.5, 1440., 700.)))
        );
    }

    #[test]
    fn a_window_partly_off_screen_is_brought_back_inside() {
        let left = frame(-700., -90., 1000., 700., Some("laptop"));
        assert_eq!(
            left.placement(&[LAPTOP]),
            Some((0, rect(0., 25., 1000., 700.)))
        );
        let right = frame(1300., 880., 1000., 700., Some("laptop"));
        assert_eq!(
            right.placement(&[LAPTOP]),
            Some((0, rect(440., 200., 1000., 700.)))
        );
    }

    #[test]
    fn a_frame_too_small_or_too_large_is_fitted_to_the_display() {
        let sliver = frame(10., 40., 1., 1., Some("laptop"));
        assert_eq!(
            sliver.placement(&[LAPTOP]),
            Some((0, rect(10., 40., 480., 320.)))
        );
        let huge = frame(10., 40., 9000., 9000., None);
        assert_eq!(
            huge.placement(&[LAPTOP]),
            Some((0, rect(0., 25., 1440., 875.)))
        );
    }

    #[test]
    fn nonsense_and_no_display_give_no_placement() {
        assert_eq!(frame(0., 0., 0., 700., None).placement(&[LAPTOP]), None);
        assert_eq!(
            frame(f32::NAN, 0., 900., 700., None).placement(&[LAPTOP]),
            None
        );
        assert_eq!(
            frame(0., 0., f32::INFINITY, 700., None).placement(&[LAPTOP]),
            None
        );
        assert_eq!(frame(0., 0., 900., 700., None).placement(&[]), None);
    }
}
