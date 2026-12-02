// Linux XKB's evdev letter positions (including the XKB offset of eight).
// Only used when there is no Latin symbol for this key in the configured groups.
fn physical_letter(code: u16, uppercase: bool) -> Option<u32> {
    let (row, column) = match code {
        24..=33 => (b"qwertyuiop".as_slice(), code - 24),
        38..=46 => (b"asdfghjkl".as_slice(), code - 38),
        52..=58 => (b"zxcvbnm".as_slice(), code - 52),
        _ => return None,
    };
    let letter = row[usize::from(column)];
    Some(u32::from(if uppercase {
        letter.to_ascii_uppercase()
    } else {
        letter
    }))
}

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    SelectAll,
    Copy,
    Paste,
    Cut,
}

impl Edit {
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "KeyA" => Some(Self::SelectAll),
            "KeyC" => Some(Self::Copy),
            "KeyV" => Some(Self::Paste),
            "KeyX" => Some(Self::Cut),
            _ => None,
        }
    }

    fn from_letter(letter: u32) -> Option<Self> {
        match char::from_u32(letter)?.to_ascii_lowercase() {
            'a' => Some(Self::SelectAll),
            'c' => Some(Self::Copy),
            'v' => Some(Self::Paste),
            'x' => Some(Self::Cut),
            _ => None,
        }
    }

    #[cfg(feature = "desktop")]
    pub fn command(self) -> &'static str {
        match self {
            Self::SelectAll => "SelectAll",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Cut => "Cut",
        }
    }
}

#[derive(Clone, Default)]
pub struct Gestures(Arc<Mutex<Option<(Edit, Instant)>>>);

impl Gestures {
    fn record(&self, edit: Edit, now: Instant) {
        if let Ok(mut pending) = self.0.lock() {
            *pending = Some((edit, now));
        }
    }

    pub fn clear(&self) {
        if let Ok(mut pending) = self.0.lock() {
            *pending = None;
        }
    }

    #[cfg(feature = "desktop")]
    pub fn consume(&self, edit: Edit) -> bool {
        self.take(edit, Instant::now())
    }

    fn take(&self, edit: Edit, now: Instant) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .is_some_and(|(key, then)| {
                key == edit && now.saturating_duration_since(then) <= Duration::from_millis(500)
            })
    }
}

#[cfg(feature = "desktop")]
pub fn install(view: &webkit2gtk::WebView, gestures: Gestures) {
    use gtk::prelude::WidgetExt;
    let press = gestures.clone();
    view.connect_key_press_event(move |view, event| {
        press.clear();
        normalize(view, event, Some(&press))
    });
    view.connect_key_release_event(|view, event| normalize(view, event, None));
    view.connect_focus_out_event(move |_, _| {
        gestures.clear();
        gtk::glib::Propagation::Proceed
    });
}

#[cfg(feature = "desktop")]
fn normalize(
    view: &webkit2gtk::WebView,
    event: &gtk::gdk::EventKey,
    press: Option<&Gestures>,
) -> gtk::glib::Propagation {
    use gtk::gdk::{self, ModifierType as Mod};
    use gtk::glib::{translate::ToGlibPtr, Propagation::Proceed};
    use gtk::prelude::WidgetExt;

    let state = event.state();
    if !state.contains(Mod::CONTROL_MASK)
        || state.intersects(
            Mod::MOD1_MASK
                | Mod::MOD4_MASK
                | Mod::MOD5_MASK
                | Mod::SUPER_MASK
                | Mod::META_MASK
                | Mod::HYPER_MASK,
        )
        || !event.keyval().to_unicode().is_some_and(|c| !c.is_ascii())
    {
        return Proceed;
    }
    let code = event.hardware_keycode();
    let Some(keymap) = gdk::Keymap::for_display(&view.display()) else {
        return Proceed;
    };
    let letter = |val: u32| u8::try_from(val).is_ok_and(|byte| byte.is_ascii_alphabetic());
    let latin = keymap
        .entries_for_keycode(u32::from(code))
        .into_iter()
        .filter(|(key, val)| key.level() == 0 && letter(*val))
        .filter_map(|(key, _)| {
            let (val, group, _, _) =
                keymap.translate_keyboard_state(u32::from(code), state, key.group())?;
            letter(val).then_some((val, u8::try_from(group).ok()?))
        })
        .min_by_key(|&(_, group)| group);
    let symbol = latin.or_else(|| {
        let shifted = state.contains(Mod::SHIFT_MASK);
        let uppercase = shifted ^ state.contains(Mod::LOCK_MASK);
        let val = physical_letter(code, uppercase)?;
        // With no Latin group, changing keyval alone gives the DOM a Latin key,
        // but GTK still cannot match the original keycode for these bindings.
        // Leave the key alone and allow one focused-field WebKit editing command.
        if let (false, Some(edit)) = (shifted, Edit::from_letter(val)) {
            if let Some(press) = press {
                press.record(edit, Instant::now());
            }
            return None;
        }
        Some((val, event.group()))
    });
    if let Some((val, group)) = symbol {
        // GTK3 supplies a mutable GdkEventKey to this main-thread signal.
        // gtk-rs wraps that pointer; no reference to the C fields is retained
        // here. Change the symbol before WebKit's class handler and let normal
        // GTK/DOM dispatch proceed, including xterm and native paste.
        let ptr = event.to_glib_none().0.cast_mut();
        unsafe {
            (*ptr).keyval = val;
            (*ptr).group = group;
        }
    }
    Proceed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_edit_gesture_is_matched_once_and_expires() {
        let keys = Gestures::default();
        let now = Instant::now();
        let paste = Edit::from_code("KeyV").unwrap();
        assert!(Edit::from_code("Paste").is_none());
        assert!(!keys.take(paste, now));
        keys.record(Edit::from_letter(u32::from(b'v')).unwrap(), now);
        assert!(keys.take(paste, now));
        assert!(!keys.take(paste, now));
        keys.record(paste, now);
        assert!(!keys.take(Edit::Cut, now));
        keys.record(paste, now);
        assert!(!keys.take(paste, now + Duration::from_millis(501)));
        keys.record(paste, now);
        keys.clear();
        assert!(!keys.take(paste, now));
    }

    #[test]
    fn physical_fallback_maps_editing_shortcuts_and_respects_shift() {
        for (code, letter) in [
            (38, b'a'),
            (54, b'c'),
            (55, b'v'),
            (53, b'x'),
            (29, b'y'),
            (52, b'z'),
        ] {
            assert_eq!(physical_letter(code, false), Some(u32::from(letter)));
            assert_eq!(
                physical_letter(code, true),
                Some(u32::from(letter.to_ascii_uppercase()))
            );
        }
        assert_eq!(physical_letter(37, false), None);
        assert_eq!(physical_letter(65, false), None);
    }
}
