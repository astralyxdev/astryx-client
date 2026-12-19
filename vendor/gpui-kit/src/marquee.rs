//! A name that doesn't fit: cut with an ellipsis at rest; while hovered it
//! slides slowly to its end, rests, and slides back, so the whole name can
//! be read. Short names never move.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use gpui::{AnyElement, SharedString, canvas, div, prelude::*, px};

/// Pause before moving, speed, and rest at each end.
const DELAY: f32 = 0.6;
const SPEED: f32 = 34.;
const REST: f32 = 1.2;

thread_local! {
    /// How far each name overflows its box (from the last frame).
    static OVERFLOW: RefCell<HashMap<SharedString, f32>> = RefCell::new(HashMap::new());
}

fn overflow(key: &SharedString) -> f32 {
    OVERFLOW.with(|m| m.borrow().get(key).copied().unwrap_or(0.))
}

/// `key` must be unique per visible name; `since` is when hovering began
/// (`None`: not hovered).
pub fn marquee(key: impl Into<SharedString>, text: impl Into<SharedString>, since: Option<Instant>) -> AnyElement {
    let key: SharedString = key.into();
    let text: SharedString = text.into();
    let over = overflow(&key);
    let offset = match since {
        Some(start) if over > 0.5 => position(start.elapsed().as_secs_f32(), over),
        _ => 0.,
    };
    let moving = since.is_some() && over > 0.5;

    let measure = {
        let (key, text) = (key.clone(), text.clone());
        canvas(
            move |bounds, window, _| {
                // Measured with the inherited text style, against the box.
                let style = window.text_style();
                let size = style.font_size.to_pixels(window.rem_size());
                let line = window
                    .text_system()
                    .shape_line(text.clone(), size, &[style.to_run(text.len())], None);
                let over = (f32::from(line.width) - f32::from(bounds.size.width)).max(0.);
                let changed = OVERFLOW.with(|m| {
                    let mut m = m.borrow_mut();
                    let old = m.insert(key.clone(), over);
                    old.is_none_or(|o| (o - over).abs() > 0.5)
                });
                changed
            },
            move |_, changed, window, _| {
                // Keep the frames coming while it moves (or to show the
                // first measurement).
                if moving || changed {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .size_full()
    };

    div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(measure)
        .child(if moving {
            div()
                .whitespace_nowrap()
                .relative()
                .left(px(-offset))
                .child(text)
                .into_any_element()
        } else {
            div().truncate().child(text).into_any_element()
        })
        .into_any_element()
}

/// Where the text is `t` seconds into hovering: wait, slide to the end,
/// rest, slide back, rest, again.
fn position(t: f32, over: f32) -> f32 {
    let travel = over / SPEED;
    let period = 2. * (travel + REST);
    if t < DELAY {
        return 0.;
    }
    let t = (t - DELAY) % period;
    let ease = |x: f32| x * x * (3. - 2. * x);
    if t < travel {
        over * ease(t / travel)
    } else if t < travel + REST {
        over
    } else if t < 2. * travel + REST {
        over * (1. - ease((t - travel - REST) / travel))
    } else {
        0.
    }
}

#[cfg(test)]
mod tests {
    use super::position;

    #[test]
    fn slides_out_rests_and_back() {
        assert_eq!(position(0.3, 100.), 0.);
        let end = 0.6 + 100. / 34.;
        assert!((position(end + 0.5, 100.) - 100.).abs() < 0.01);
        assert!(position(0.6 + 100. / 68., 100.) > 40.);
        assert!(position(0.6 + 2. * (100. / 34.) + 1.2 + 0.1, 100.) < 1.);
    }
}
