//! The dark theme: mIRC colours, nick colours and yap's accents.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, rgb};
use yap_core::casemap::CaseMapping;
use yap_core::format::IrcColor;

/// Switches to the dark theme. yap has no light mode.
pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let theme = Theme::global_mut(cx);
    theme.background = hex(0x16161a);
    theme.accent = hex(0x2a2740);
    theme.primary = hex(0x7c6cf2);
    theme.primary_hover = hex(0x8f81f5);
    theme.primary_active = hex(0x6a5ae0);
    theme.link = hex(0x8fb4ff);
    if cfg!(target_family = "wasm") {
        theme.font_family = "IBM Plex Sans".into();
        theme.mono_font_family = "IBM Plex Mono".into();
    }
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// The 99 mIRC colours: 0–15 base, 16–98 extended.
const MIRC: [u32; 99] = [
    0xffffff, 0x000000, 0x00007f, 0x009300, 0xff0000, 0x7f0000, 0x9c009c, 0xfc7f00, 0xffff00,
    0x00fc00, 0x009393, 0x00ffff, 0x0000fc, 0xff00ff, 0x7f7f7f, 0xd2d2d2, 0x470000, 0x472100,
    0x474700, 0x324700, 0x004700, 0x00472c, 0x004747, 0x002747, 0x000047, 0x2e0047, 0x470047,
    0x47002a, 0x740000, 0x743a00, 0x747400, 0x517400, 0x007400, 0x007449, 0x007474, 0x004074,
    0x000074, 0x4b0074, 0x740074, 0x740045, 0xb50000, 0xb56300, 0xb5b500, 0x7db500, 0x00b500,
    0x00b571, 0x00b5b5, 0x0063b5, 0x0000b5, 0x7500b5, 0xb500b5, 0xb5006b, 0xff0000, 0xff8c00,
    0xffff00, 0xb2ff00, 0x00ff00, 0x00ffa0, 0x00ffff, 0x008cff, 0x0000ff, 0xa500ff, 0xff00ff,
    0xff0098, 0xff5959, 0xffb459, 0xffff71, 0xcfff60, 0x6fff6f, 0x65ffc9, 0x6dffff, 0x59b4ff,
    0x5959ff, 0xc459ff, 0xff66ff, 0xff59bc, 0xff9c9c, 0xffd39c, 0xffff9c, 0xe2ff9c, 0x9cff9c,
    0x9cffdb, 0x9cffff, 0x9cd3ff, 0x9c9cff, 0xdc9cff, 0xff9cff, 0xff94d3, 0x000000, 0x131313,
    0x282828, 0x363636, 0x4d4d4d, 0x656565, 0x818181, 0x9f9f9f, 0xbcbcbc, 0xe2e2e2, 0xffffff,
];

pub fn irc_color(color: IrcColor) -> Option<Hsla> {
    match color {
        IrcColor::Index(ix) => MIRC.get(ix as usize).map(|&c| hex(c)),
        IrcColor::Rgb(r, g, b) => Some(
            Rgba {
                r: r as f32 / 255.,
                g: g as f32 / 255.,
                b: b as f32 / 255.,
                a: 1.,
            }
            .into(),
        ),
    }
}

/// Readable on the dark background.
const NICKS: [u32; 16] = [
    0xf2777a, 0xf99157, 0xffcc66, 0x99cc99, 0x66cccc, 0x6699cc, 0xcc99cc, 0xd27b53, 0x8abeb7,
    0xb5bd68, 0xde935f, 0x81a2be, 0xb294bb, 0x70c0b1, 0xe78c45, 0xc397d8,
];

pub fn nick_color(nick: &str, casemap: CaseMapping) -> Hsla {
    let mut hash: u32 = 0x811c9dc5;
    for byte in casemap.fold(nick).bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x01000193);
    }
    hex(NICKS[(hash % NICKS.len() as u32) as usize])
}

/// Background of a line that mentions you.
pub fn highlight_bg() -> Hsla {
    Hsla {
        a: 0.18,
        ..hex(0x7c6cf2)
    }
}

pub fn status_ok() -> Hsla {
    hex(0x4cc76a)
}

pub fn status_pending() -> Hsla {
    hex(0xe5c04b)
}

pub fn status_off() -> Hsla {
    hex(0x6b6b78)
}

pub fn warning() -> Hsla {
    hex(0xe5a04b)
}
