//! `leds`: D14 as one `ww_indication::Indication`, shown through src/led.rs. RAM only: mode and brightness are back
//! to `Normal` after a reset. The peaks and the identify bookkeeping are `bedrock_led::indication`, shared with the
//! other bedrock boards.

use super::Context;
use super::ServerState;
use crate::led::{self, DEFAULT_PEAK};
use bedrock_led::indication::{Identify, PEAKS};
use cnt::cnt;
use embassy_time::Instant;
use wire_weaver::prelude::*;
use ww_error::CommonError;
use ww_indication::{Brightness, Mode};
use ww_si::ww_numeric::NumericValue;
use ww_si::{Prefix, Second};

/// `leds.NAMES`
pub(super) const NAMES: RefVec<'static, &'static str> = RefVec::Slice { slice: &["D14"] };

/// What the API last set, src/led.rs only takes it.
pub(super) struct LedsState {
    mode: Mode,
    brightness: Brightness,
    /// The running identify, for `Busy`.
    identify: Identify<Instant>,
    /// What D14 shows without a fault: `led_on`, `led_off`, or the mode after boot.
    shown: led::Mode,
    /// Another board on the CAN bus has this board's fixed node id: D14 blinks fast instead.
    conflict: bool,
}

impl LedsState {
    pub(super) const fn new(shown: led::Mode) -> Self {
        LedsState {
            mode: Mode::Normal,
            brightness: Brightness::Normal,
            identify: Identify::new(),
            shown,
            conflict: false,
        }
    }

    /// Shows `mode` on D14, after the fault if there is one.
    pub(super) fn show(&mut self, mode: led::Mode) {
        self.shown = mode;
        if !self.conflict {
            led::set(mode);
        }
    }

    /// Whether another board has this board's fixed node id (src/chorus.rs): D14 is the fault lamp then.
    pub(super) fn set_conflict(&mut self, conflict: bool) {
        if self.conflict == conflict {
            return;
        }
        self.conflict = conflict;
        led::set(if conflict {
            led::FAULT_MODE
        } else {
            self.shown
        });
        self.update_visible();
    }

    /// `OnlyEssential` hides D14 as the user LED, not a fault it shows. The board has no other LED.
    fn update_visible(&self) {
        led::set_visible(match self.mode {
            Mode::AllOff => false,
            Mode::OnlyEssential => self.conflict,
            // also a mode from a newer host: what it means is unknown, show the LED
            _ => true,
        });
    }
}

// ww_indication::Indication at leds
impl ServerState {
    pub(super) fn set_leds_mode(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: Mode,
    ) -> SetResult<CommonError<'_>> {
        if !matches!(value, Mode::AllOff | Mode::OnlyEssential | Mode::Normal) {
            cnt!(leds_mode_unknown: u32);
        }
        self.leds.mode = value;
        self.leds.update_visible();
        Set
    }

    pub(super) fn get_leds_mode(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<Mode, CommonError<'_>> {
        Value(self.leds.mode)
    }

    pub(super) fn set_leds_brightness(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: Brightness,
    ) -> SetResult<CommonError<'_>> {
        let peak = PEAKS.peak(value).unwrap_or_else(|| {
            cnt!(leds_brightness_unknown: u32);
            DEFAULT_PEAK
        });
        led::set_peak(peak);
        self.leds.brightness = value;
        Set
    }

    pub(super) fn get_leds_brightness(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<Brightness, CommonError<'_>> {
        Value(self.leds.brightness)
    }

    /// D14 blinks at full brightness, whatever the mode; `Busy` while one runs.
    pub(super) fn leds_identify(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        duration: Second,
    ) -> RpcResult<Result<(), CommonError<'_>>> {
        let now = Instant::now();
        if self.leds.identify.busy(now) {
            return Ready(Err(CommonError::Busy));
        }
        let Some(ms) = to_ms(&duration) else {
            return Ready(Err(CommonError::InvalidArgument {
                arg: 0.into(),
                reason: Detail::text("not an integer number of s, ms or us"),
            }));
        };
        led::identify(self.leds.identify.start(now, ms));
        Ready(Ok(()))
    }
}

/// A duration in milliseconds, for the integer encodings a host sends. No float or 64-bit math (M0+).
fn to_ms(d: &Second) -> Option<u32> {
    let v = match d.value {
        NumericValue::U8(v) => v as u32,
        NumericValue::U32(v) => v,
        _ => return None,
    };
    match d.prefix {
        Prefix::Unit => Some(v.saturating_mul(1000)),
        Prefix::Milli => Some(v),
        Prefix::Micro => Some(v / 1000),
        _ => None,
    }
}
