use serde::{Deserialize, Serialize};

pub const F12: u16 = 69;
pub const VOLUME_MUTE: u16 = 127;
pub const VOLUME_UP: u16 = 128;
pub const VOLUME_DOWN: u16 = 129;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Position {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum Event {
    Enter {
        #[serde(flatten)]
        position: Position,
        // The choice is latched for subsequent motion datagrams. Standalone
        // swaps and older senders use coordinates relative to the captured panel.
        #[serde(default)]
        desktop: bool,
    },
    Leave,
    Move(Position),
    Key {
        code: u16,
        down: bool,
    },
    Button {
        button: Button,
        down: bool,
    },
    Scroll {
        x: i16,
        y: i16,
    },
    Wake,
    Heartbeat,
    // Both corners are normalized to the outgoing picture, without its
    // letterbox. Only send this to peers advertising region_capture.
    Capture {
        start: Position,
        end: Position,
        clipboard: bool,
    },
}

impl Event {
    pub fn enter(position: Position) -> Self {
        Self::Enter {
            position,
            desktop: false,
        }
    }

    pub fn enter_desktop(position: Position) -> Self {
        Self::Enter {
            position,
            desktop: true,
        }
    }
}

pub enum Physical {
    Motion { x: i32, y: i32, dx: i32, dy: i32 },
    Key { code: u16, down: bool },
    UnmappedKey { down: bool },
    Button { button: Button, down: bool },
    Scroll { x: i16, y: i16 },
    CaptureLost,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn intersects(self, other: Self) -> bool {
        self.x < other.x.saturating_add(other.width)
            && other.x < self.x.saturating_add(self.width)
            && self.y < other.y.saturating_add(other.height)
            && other.y < self.y.saturating_add(self.height)
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    pub fn clamp(self, x: i32, y: i32) -> (i32, i32) {
        (
            x.clamp(self.x, self.x + self.width - 1),
            y.clamp(self.y, self.y + self.height - 1),
        )
    }

    pub fn normalize(self, x: i32, y: i32) -> Position {
        let (x, y) = self.clamp(x, y);
        let scale = |delta: i32, size: i32| {
            (i64::from(delta) * 65_535 / i64::from((size - 1).max(1))) as u16
        };
        Position {
            x: scale(x - self.x, self.width),
            y: scale(y - self.y, self.height),
        }
    }

    pub fn project(self, position: Position) -> (i32, i32) {
        let scale = |value: u16, size: i32| {
            ((i64::from(value) * i64::from(size - 1) + 32_767) / 65_535) as i32
        };
        (
            self.x + scale(position.x, self.width),
            self.y + scale(position.y, self.height),
        )
    }
}
